use egui::{
    Align2, Color32, CornerRadius, Event, EventFilter, FontId, Key, Modifiers, Pos2, Rect,
    RichText, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
};

use crate::pty::{egui_key_to_bytes, TerminalSession, TerminalSnapshot};
use crate::ui::i18n::{tr, trf};
use crate::ui::theme;

const TERMINAL_FONT_SIZE: f32 = 13.5;
const TERMINAL_PADDING: f32 = 8.0;
pub const RELEASE_FOCUS_HINT: &str = "Ctrl+Shift+Tab leaves the terminal";

/// Standard 16-color ANSI palette tuned for dark backgrounds.
const ANSI_16: [Color32; 16] = [
    Color32::from_rgb(24, 28, 36),    // 0: Black
    Color32::from_rgb(248, 81, 73),   // 1: Red
    Color32::from_rgb(63, 185, 80),   // 2: Green
    Color32::from_rgb(210, 153, 34),  // 3: Yellow
    Color32::from_rgb(88, 166, 255),  // 4: Blue
    Color32::from_rgb(188, 140, 255), // 5: Magenta
    Color32::from_rgb(57, 197, 207),  // 6: Cyan
    Color32::from_rgb(201, 209, 217), // 7: White
    Color32::from_rgb(110, 118, 129), // 8: Bright Black
    Color32::from_rgb(255, 123, 114), // 9: Bright Red
    Color32::from_rgb(86, 211, 100),  // 10: Bright Green
    Color32::from_rgb(227, 179, 65),  // 11: Bright Yellow
    Color32::from_rgb(121, 192, 255), // 12: Bright Blue
    Color32::from_rgb(210, 168, 255), // 13: Bright Magenta
    Color32::from_rgb(86, 212, 221),  // 14: Bright Cyan
    Color32::from_rgb(240, 246, 252), // 15: Bright White
];

/// Map a `vt100::Color` (default, 16/256-indexed, or 24-bit RGB) to an `egui::Color32`.
pub fn vt100_color_to_egui(color: vt100::Color, is_fg: bool, bold: bool) -> Color32 {
    match color {
        vt100::Color::Default => {
            if is_fg {
                if bold && !theme::is_light() {
                    Color32::from_rgb(245, 249, 255)
                } else {
                    theme::text_primary()
                }
            } else {
                theme::bg_terminal()
            }
        }
        vt100::Color::Idx(idx) => {
            let effective_idx = if is_fg && bold && idx < 8 {
                idx + 8
            } else {
                idx
            };
            ansi_256_color(effective_idx)
        }
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// Convert a 0..=255 xterm color index to `Color32`.
pub fn ansi_256_color(idx: u8) -> Color32 {
    if idx < 16 {
        return ANSI_16[idx as usize];
    }
    if idx < 232 {
        let v = idx - 16;
        let r = v / 36;
        let g = (v % 36) / 6;
        let b = v % 6;
        let level = |c: u8| if c == 0 { 0 } else { 55 + c * 40 };
        return Color32::from_rgb(level(r), level(g), level(b));
    }
    let gray = 8 + (idx - 232) * 10;
    Color32::from_rgb(gray, gray, gray)
}

/// Compute target `(cols, rows)` for a given pixel area and cell size.
pub fn compute_grid_size(avail: Vec2, cell_w: f32, cell_h: f32) -> (u16, u16) {
    let inner_w = (avail.x - TERMINAL_PADDING * 2.0).max(cell_w * 20.0);
    let inner_h = (avail.y - TERMINAL_PADDING * 2.0).max(cell_h * 5.0);
    let cols = ((inner_w / cell_w.max(1.0)).floor() as u16).clamp(20, 400);
    let rows = ((inner_h / cell_h.max(1.0)).floor() as u16).clamp(5, 200);
    (cols, rows)
}

/// Render an interactive embedded PTY terminal widget for `session`.
pub fn render_terminal(ui: &mut Ui, session: &TerminalSession, auto_focus: bool) {
    let font_id = FontId::monospace(TERMINAL_FONT_SIZE);
    let (cell_w, cell_h) = ui.fonts_mut(|f| {
        let w = f.glyph_width(&font_id, 'M').max(7.0);
        let h = f.row_height(&font_id).max(15.0);
        (w, h)
    });

    let avail = ui.available_size();
    let desired = Vec2::new(avail.x.max(240.0), avail.y.max(160.0));
    let (target_cols, target_rows) = compute_grid_size(desired, cell_w, cell_h);

    let mut snapshot = session.snapshot();
    if snapshot.cols != target_cols || snapshot.rows != target_rows {
        let _ = session.resize(target_cols, target_rows);
        snapshot = session.snapshot();
    }

    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
    let released_id = response.id.with("released");
    let released = ui.data(|d| d.get_temp::<bool>(released_id).unwrap_or(false));
    if response.clicked() {
        ui.data_mut(|d| d.remove::<bool>(released_id));
        response.request_focus();
    } else if auto_focus && !released && !ui.memory(|m| m.focused().is_some()) {
        response.request_focus();
    }
    response.widget_info(|| {
        WidgetInfo::labeled(
            Role::Unknown,
            true,
            format!("Terminal. {}", tr(RELEASE_FOCUS_HINT)),
        )
    });

    // Tab, Escape and arrows belong to the shell, so leaving needs its own chord (WCAG 2.1.2).
    if response.has_focus()
        && ui.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab))
    {
        response.surrender_focus();
        ui.data_mut(|d| d.insert_temp(released_id, true));
    }

    let focused = response.has_focus();

    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
        handle_keyboard_input(ui, session);
    }

    if response.hovered() {
        let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll_y.abs() >= 1.0 {
            let lines = (scroll_y / cell_h).round() as isize;
            if lines != 0 {
                let pos = ui.input(|i| i.pointer.hover_pos()).unwrap_or(rect.min)
                    - rect.min
                    - Vec2::splat(TERMINAL_PADDING);
                let col = ((pos.x / cell_w).max(0.0) as u16).min(snapshot.cols.saturating_sub(1));
                let row = ((pos.y / cell_h).max(0.0) as u16).min(snapshot.rows.saturating_sub(1));
                session.wheel(lines, col, row);
                snapshot = session.snapshot();
            }
        }
    }

    let pointer_over = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|p| rect.contains(p));
    let dropped: Vec<String> = ui.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_string_lossy().to_string())
            .filter(|p| !p.is_empty())
            .collect()
    });
    if snapshot.alive && pointer_over && !dropped.is_empty() {
        insert_paths(session, &dropped);
        response.request_focus();
    }
    let slot = attach_slot(ui, response.id);
    if snapshot.alive {
        if let Some(paths) = slot.paths.lock().ok().and_then(|mut s| s.take()) {
            insert_paths(session, &paths);
            response.request_focus();
        }
    }

    paint_snapshot(
        ui,
        rect,
        &snapshot,
        &font_id,
        cell_w,
        cell_h,
        focused,
        session,
        response.id,
    );
}

#[derive(Default)]
struct AttachState {
    paths: std::sync::Mutex<Option<Vec<String>>>,
    #[cfg(target_os = "macos")]
    open: std::sync::atomic::AtomicBool,
}

type AttachSlot = std::sync::Arc<AttachState>;

/// Where the file picker thread leaves the chosen paths for the next frame.
fn attach_slot(ui: &Ui, id: egui::Id) -> AttachSlot {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<AttachSlot>(id.with("attach"))
            .clone()
    })
}

/// Types file paths at the prompt, escaped like a terminal does for a dropped file, so the CLI
/// attaches them (Claude Code reads an image from its path).
fn insert_paths(session: &TerminalSession, paths: &[String]) {
    let escaped: Vec<String> = paths.iter().map(|p| shell_escape(p)).collect();
    let _ = session.write_bytes(format!("{} ", escaped.join(" ")).as_bytes());
    session.set_scrollback(0);
}

fn shell_escape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        if !(ch.is_alphanumeric() || "/._-+,@%:=~".contains(ch)) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(target_os = "macos")]
fn pick_files(slot: AttachSlot, ctx: egui::Context) {
    use std::sync::atomic::Ordering;
    if slot
        .open
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    std::thread::spawn(move || {
        let script = "set fs to choose file with multiple selections allowed\n\
            set out to \"\"\n\
            repeat with f in fs\n\
            set out to out & POSIX path of f & linefeed\n\
            end repeat\n\
            return out";
        let out = std::process::Command::new("osascript")
            .args(["-e", script])
            .output();
        slot.open.store(false, Ordering::Release);
        let Ok(out) = out else {
            return;
        };
        let paths: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        if out.status.success() && !paths.is_empty() {
            if let Ok(mut s) = slot.paths.lock() {
                *s = Some(paths);
            }
            ctx.request_repaint();
        }
    });
}

fn handle_keyboard_input(ui: &mut Ui, session: &TerminalSession) {
    let events = ui.input(|i| i.events.clone());
    for event in events {
        match event {
            // Only an image on the clipboard: Ctrl+V lets Claude Code read it from the clipboard itself.
            Event::PasteImage(_) => {
                let _ = session.write_bytes(&[0x16]);
                session.set_scrollback(0);
            }
            Event::Paste(text) => {
                if !text.is_empty() {
                    let _ = session.write_bytes(text.as_bytes());
                    session.set_scrollback(0);
                }
            }
            Event::Text(text) => {
                // Control characters are handled via Event::Key below.
                if !text.is_empty() && !text.chars().all(|c| c.is_control()) {
                    let _ = session.write_bytes(text.as_bytes());
                    session.set_scrollback(0);
                }
            }
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                if let Some(bytes) = egui_key_to_bytes(key, modifiers) {
                    let _ = session.write_bytes(&bytes);
                    session.set_scrollback(0);
                }
            }
            _ => {}
        }
    }
}

// `focus_id` only feeds the macOS file picker.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
#[allow(clippy::too_many_arguments)]
fn paint_snapshot(
    ui: &mut Ui,
    rect: Rect,
    snapshot: &TerminalSnapshot,
    font_id: &FontId,
    cell_w: f32,
    cell_h: f32,
    focused: bool,
    session: &TerminalSession,
    focus_id: egui::Id,
) {
    let painter = ui.painter_at(rect);

    // Terminal background & focus border
    painter.rect_filled(
        rect,
        CornerRadius::same(theme::RADIUS_CARD),
        theme::bg_terminal(),
    );
    let border_color = if focused {
        theme::accent()
    } else {
        theme::border()
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::RADIUS_CARD),
        Stroke::new(1.0_f32, border_color),
        StrokeKind::Inside,
    );

    let origin = Pos2::new(rect.min.x + TERMINAL_PADDING, rect.min.y + TERMINAL_PADDING);

    for (row_idx, row) in snapshot.cells.iter().enumerate() {
        let y = origin.y + row_idx as f32 * cell_h;
        if y > rect.max.y {
            break;
        }

        // Batch runs of identical styling within a row for crisp, fast painting.
        let mut col_idx = 0usize;
        while col_idx < row.len() {
            let cell = &row[col_idx];
            let (fg, bg) = resolve_cell_colors(cell.fg, cell.bg, cell.bold, cell.inverse);
            let underline = cell.underline;

            let start_col = col_idx;
            let mut text_run = String::new();
            text_run.push(normalize_char(cell.ch));
            col_idx += 1;

            while col_idx < row.len() {
                let next = &row[col_idx];
                let (nfg, nbg) = resolve_cell_colors(next.fg, next.bg, next.bold, next.inverse);
                if nfg == fg && nbg == bg && next.underline == underline {
                    text_run.push(normalize_char(next.ch));
                    col_idx += 1;
                } else {
                    break;
                }
            }

            let run_len = col_idx - start_col;
            let x = origin.x + start_col as f32 * cell_w;
            let run_w = run_len as f32 * cell_w;

            if bg != theme::bg_terminal() {
                let bg_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(run_w, cell_h));
                painter.rect_filled(bg_rect, CornerRadius::ZERO, bg);
            }

            if text_run.bytes().any(|b| b != b' ') {
                painter.text(
                    Pos2::new(x, y),
                    Align2::LEFT_TOP,
                    &text_run,
                    font_id.clone(),
                    fg,
                );
            }

            if underline {
                let uy = y + cell_h - 1.5;
                painter.line_segment(
                    [Pos2::new(x, uy), Pos2::new(x + run_w, uy)],
                    Stroke::new(1.0_f32, fg),
                );
            }
        }
    }

    // Cursor block
    if snapshot.cursor_visible && snapshot.scrollback_offset == 0 && snapshot.alive {
        let cx = origin.x + snapshot.cursor_col as f32 * cell_w;
        let cy = origin.y + snapshot.cursor_row as f32 * cell_h;
        let cursor_rect = Rect::from_min_size(Pos2::new(cx, cy), Vec2::new(cell_w, cell_h));
        if focused {
            painter.rect_filled(
                cursor_rect,
                CornerRadius::same(1),
                Color32::from_rgba_unmultiplied(88, 166, 255, 165),
            );
        } else {
            painter.rect_stroke(
                cursor_rect,
                CornerRadius::same(1),
                Stroke::new(1.0_f32, theme::text_secondary()),
                StrokeKind::Inside,
            );
        }
    }

    // Scrollback indicator overlay
    if snapshot.scrollback_offset > 0 {
        let badge_rect = Rect::from_min_size(
            Pos2::new(rect.max.x - 165.0, rect.min.y + 8.0),
            Vec2::new(155.0, 24.0),
        );
        let badge_resp = ui.interact(
            badge_rect,
            ui.scope_id().with("scrollback_reset"),
            Sense::click(),
        );
        painter.rect_filled(
            badge_rect,
            CornerRadius::same(theme::RADIUS_CARD),
            Color32::from_rgba_unmultiplied(30, 36, 46, 235),
        );
        painter.rect_stroke(
            badge_rect,
            CornerRadius::same(theme::RADIUS_CARD),
            Stroke::new(1.0_f32, theme::status_blocked()),
            StrokeKind::Inside,
        );
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            trf("Scroll +{} (jump ↓)", &[&snapshot.scrollback_offset]),
            FontId::proportional(11.5),
            theme::status_blocked(),
        );
        if badge_resp.clicked() {
            session.set_scrollback(0);
        }
    }

    if snapshot.alive {
        let hovering_files = ui.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            painter.rect_filled(
                rect.shrink(2.0),
                CornerRadius::same(theme::RADIUS_CARD),
                Color32::from_black_alpha(140),
            );
            painter.rect_stroke(
                rect.shrink(2.0),
                CornerRadius::same(theme::RADIUS_CARD),
                Stroke::new(1.5_f32, theme::accent()),
                StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                tr("Drop to attach"),
                FontId::proportional(15.0),
                Color32::WHITE,
            );
        }
        #[cfg(target_os = "macos")]
        {
            let attach_rect = Rect::from_min_size(
                Pos2::new(rect.max.x - 92.0, rect.max.y - 32.0),
                Vec2::new(84.0, 24.0),
            );
            let attach = ui
                .put(
                    attach_rect,
                    egui::Button::new(RichText::new(tr("Attach…")).size(11.5)),
                )
                .on_hover_text(tr("Insert file paths, or drop files on the terminal"));
            if attach.clicked() {
                pick_files(attach_slot(ui, focus_id), ui.ctx().clone());
            }
        }
    }

    // Exit banner overlay
    if !snapshot.alive {
        let exit_text = match snapshot.exit_code {
            Some(code) => trf("Process exited with code {}", &[&code]),
            None => tr("Process exited").to_string(),
        };
        let bar_rect = Rect::from_min_max(
            Pos2::new(rect.min.x + 1.0, rect.max.y - 28.0),
            Pos2::new(rect.max.x - 1.0, rect.max.y - 1.0),
        );
        painter.rect_filled(
            bar_rect,
            CornerRadius::same(4),
            Color32::from_rgba_unmultiplied(30, 36, 46, 235),
        );
        painter.text(
            bar_rect.center(),
            Align2::CENTER_CENTER,
            RichText::new(exit_text).text().to_string(),
            FontId::proportional(12.0),
            theme::text_secondary(),
        );
    }
}

fn resolve_cell_colors(
    fg: vt100::Color,
    bg: vt100::Color,
    bold: bool,
    inverse: bool,
) -> (Color32, Color32) {
    let f = vt100_color_to_egui(fg, true, bold);
    let b = vt100_color_to_egui(bg, false, false);
    if inverse {
        (b, f)
    } else {
        (f, b)
    }
}

fn normalize_char(ch: char) -> char {
    if ch == '\0' || ch == '\n' || ch == '\r' || ch == '\t' {
        ' '
    } else {
        ch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_vt100_colors_correctly() {
        assert_eq!(
            vt100_color_to_egui(vt100::Color::Default, true, false),
            theme::text_primary()
        );
        assert_eq!(
            vt100_color_to_egui(vt100::Color::Default, false, false),
            theme::bg_terminal()
        );
        assert_eq!(
            vt100_color_to_egui(vt100::Color::Idx(2), true, false),
            ANSI_16[2]
        );
        // Bold brightens standard ANSI 0..7 foreground colors to 8..15
        assert_eq!(
            vt100_color_to_egui(vt100::Color::Idx(2), true, true),
            ANSI_16[10]
        );
        assert_eq!(
            vt100_color_to_egui(vt100::Color::Rgb(10, 20, 30), true, false),
            Color32::from_rgb(10, 20, 30)
        );
        // 216-color cube corner (idx 196 = bright red r=5, g=0, b=0)
        assert_eq!(ansi_256_color(196), Color32::from_rgb(255, 0, 0));
        // Grayscale ramp (idx 232 = darkest gray 8)
        assert_eq!(ansi_256_color(232), Color32::from_rgb(8, 8, 8));
    }

    #[test]
    fn computes_clamped_grid_size() {
        let (cols, rows) = compute_grid_size(Vec2::new(800.0, 500.0), 8.0, 16.0);
        assert_eq!(cols, 98);
        assert_eq!(rows, 30);

        let (min_cols, min_rows) = compute_grid_size(Vec2::new(20.0, 20.0), 8.0, 16.0);
        assert_eq!(min_cols, 20);
        assert_eq!(min_rows, 5);
    }

    #[test]
    fn dropped_paths_are_escaped_like_a_terminal_does() {
        assert_eq!(shell_escape("/tmp/a.png"), "/tmp/a.png");
        assert_eq!(
            shell_escape("/Users/q/Capture d'écran (1).png"),
            "/Users/q/Capture\\ d\\'écran\\ \\(1\\).png"
        );
    }
}
