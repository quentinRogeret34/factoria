use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, RichText,
    Shadow, Stroke, TextStyle, Ui, Visuals,
};

use crate::ui::i18n::{tr, trf};

static LIGHT: AtomicBool = AtomicBool::new(false);

pub fn set_light(light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
}

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

macro_rules! palette {
    ($($name:ident: $dark:expr, $light:expr;)*) => {
        $(pub fn $name() -> Color32 {
            if is_light() { $light } else { $dark }
        })*
    };
}

palette! {
    bg_base: Color32::from_rgb(10, 10, 11), Color32::from_rgb(255, 255, 255);
    bg_sidebar: Color32::from_rgb(14, 14, 16), Color32::from_rgb(250, 250, 250);
    bg_card: Color32::from_rgb(17, 17, 19), Color32::from_rgb(255, 255, 255);
    bg_card_hover: Color32::from_rgb(24, 24, 27), Color32::from_rgb(250, 250, 250);
    bg_elevated: Color32::from_rgb(24, 24, 27), Color32::from_rgb(244, 244, 245);
    bg_terminal: Color32::from_rgb(9, 9, 11), Color32::from_rgb(250, 250, 250);
    bg_hover: Color32::from_rgb(39, 39, 42), Color32::from_rgb(235, 235, 237);

    border: Color32::from_rgb(39, 39, 42), Color32::from_rgb(228, 228, 231);
    border_subtle: Color32::from_rgb(31, 31, 35), Color32::from_rgb(239, 239, 241);
    border_control: Color32::from_rgb(63, 63, 70), Color32::from_rgb(212, 212, 216);

    text_primary: Color32::from_rgb(250, 250, 250), Color32::from_rgb(9, 9, 11);
    text_secondary: Color32::from_rgb(161, 161, 170), Color32::from_rgb(82, 82, 91);
    text_muted: Color32::from_rgb(113, 113, 122), Color32::from_rgb(113, 113, 122);
    text_on_accent: Color32::from_rgb(9, 9, 11), Color32::from_rgb(255, 255, 255);

    accent: Color32::from_rgb(228, 228, 231), Color32::from_rgb(24, 24, 27);
    accent_strong: Color32::from_rgb(250, 250, 250), Color32::from_rgb(24, 24, 27);
    accent_subtle: Color32::from_rgba_premultiplied(20, 20, 20, 20), alpha(Color32::from_rgb(24, 24, 27), 13);
    accent_border: Color32::from_rgba_premultiplied(51, 51, 51, 51), alpha(Color32::from_rgb(24, 24, 27), 51);
    sky: Color32::from_rgb(148, 163, 184), Color32::from_rgb(71, 85, 105);
    amber: Color32::from_rgb(212, 180, 131), Color32::from_rgb(161, 98, 7);
    emerald: Color32::from_rgb(134, 197, 155), Color32::from_rgb(21, 128, 61);
    rose: Color32::from_rgb(224, 152, 155), Color32::from_rgb(185, 28, 28);
    teal: Color32::from_rgb(143, 191, 184), Color32::from_rgb(15, 118, 110);
    status_idle: Color32::from_rgb(113, 113, 122), Color32::from_rgb(161, 161, 170);
}

pub fn status_working() -> Color32 {
    emerald()
}

pub fn status_blocked() -> Color32 {
    amber()
}

pub fn status_done() -> Color32 {
    emerald()
}

pub fn status_failed() -> Color32 {
    rose()
}

pub const RADIUS_CARD: u8 = 4;
pub const RADIUS_CONTROL: u8 = 2;

pub fn apply_theme(ctx: &egui::Context) {
    install_fonts(ctx);
    apply_visuals(ctx);
}

/// Repaints egui's own widgets after `set_light`; the app's colors are read on every frame.
pub fn apply_visuals(ctx: &egui::Context) {
    let light = is_light();
    let shadow = if light { 0.35 } else { 1.0 };
    // set_visuals and set_style only touch the active theme: pin it so the system appearance does not override the choice.
    ctx.set_theme(if light {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    });

    let mut visuals = if light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    visuals.panel_fill = bg_base();
    visuals.window_fill = bg_card();
    visuals.extreme_bg_color = bg_elevated();
    visuals.faint_bg_color = bg_card_hover();
    visuals.code.bg_color = bg_elevated();
    visuals.override_text_color = Some(text_primary());
    visuals.hyperlink_color = accent();
    visuals.selection.bg_fill = alpha(accent(), 60);
    visuals.selection.stroke = Stroke::new(1.0_f32, accent());
    visuals.window_stroke = Stroke::new(1.0_f32, border());
    visuals.window_corner_radius = CornerRadius::same(RADIUS_CARD);
    visuals.window_shadow = Shadow {
        offset: [0, 18],
        blur: 48,
        spread: 0,
        color: Color32::from_black_alpha((160.0 * shadow) as u8),
    };
    visuals.popup_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha((140.0 * shadow) as u8),
    };
    visuals.menu_corner_radius = CornerRadius::same(RADIUS_CARD);

    let radius = CornerRadius::same(RADIUS_CONTROL);
    visuals.widgets.noninteractive.bg_fill = bg_card();
    visuals.widgets.noninteractive.weak_bg_fill = bg_card();
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border_subtle());
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, text_secondary());
    visuals.widgets.noninteractive.corner_radius = radius;

    visuals.widgets.inactive.bg_fill = bg_elevated();
    visuals.widgets.inactive.weak_bg_fill = bg_elevated();
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, border_control());
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, text_primary());
    visuals.widgets.inactive.corner_radius = radius;

    visuals.widgets.hovered.bg_fill = bg_hover();
    visuals.widgets.hovered.weak_bg_fill = bg_hover();
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, accent_border());
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, text_primary());
    visuals.widgets.hovered.corner_radius = radius;

    visuals.widgets.active.bg_fill = bg_hover();
    visuals.widgets.active.weak_bg_fill = bg_hover();
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, accent());
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, text_primary());
    visuals.widgets.active.corner_radius = radius;

    visuals.widgets.open = visuals.widgets.hovered;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.window_margin = Margin::same(20);
    style.spacing.interact_size.y = 32.0;
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Body, FontId::proportional(13.5)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Heading, FontId::proportional(20.0)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    ctx.set_global_style(style);
}

/// Geist ships in the binary so the UI reads the same on every machine; JetBrains Mono is used when
/// fontconfig finds it, egui's bundled monospace otherwise.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "Geist".to_string(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../assets/fonts/Geist-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "Geist SemiBold".to_string(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../assets/fonts/Geist-SemiBold.ttf"
        ))),
    );
    let fallbacks = fonts.families[&FontFamily::Proportional].clone();
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "Geist".to_string());
    let mut semibold = vec!["Geist SemiBold".to_string()];
    semibold.extend(fallbacks);
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), semibold);
    if let Some(bytes) = find_font("JetBrains Mono", "jetbrains") {
        fonts.font_data.insert(
            "JetBrains Mono".to_string(),
            Arc::new(FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "JetBrains Mono".to_string());
    }
    ctx.set_fonts(fonts);
}

#[cfg(target_os = "macos")]
fn find_font(_query: &str, needle: &str) -> Option<Vec<u8>> {
    let mut dirs = vec![std::path::PathBuf::from("/Library/Fonts")];
    if let Ok(home) = std::env::var("HOME") {
        dirs.insert(0, std::path::PathBuf::from(home).join("Library/Fonts"));
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.contains(needle)
                && name.contains("regular")
                && (name.ends_with(".ttf") || name.ends_with(".otf"))
            {
                if let Ok(bytes) = std::fs::read(&path) {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
fn find_font(query: &str, needle: &str) -> Option<Vec<u8>> {
    let out = std::process::Command::new("fc-match")
        .args(["--format=%{file}", query])
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).to_string();
    if !path.to_ascii_lowercase().contains(needle) {
        return None;
    }
    std::fs::read(path).ok()
}

pub const SEMIBOLD: &str = "semibold";

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Premultiplies in gamma space, as the design tool blends: egui's `from_rgba_unmultiplied` works in
/// linear space and makes low-alpha tints much lighter.
pub fn alpha(c: Color32, a: u8) -> Color32 {
    let m = |x: u8| ((x as u16 * a as u16 + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(m(c.r()), m(c.g()), m(c.b()), a)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Stable color for a factory or series name.
pub fn series_color(name: &str) -> Color32 {
    let hash = name
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    let series = [accent(), sky(), amber(), emerald(), rose(), teal()];
    series[(hash as usize) % series.len()]
}

pub fn status_color(status: &str) -> Color32 {
    match status.to_ascii_lowercase().as_str() {
        "working" | "running" | "active" | "idle" => status_working(),
        "blocked" | "pending" | "revise" => status_blocked(),
        "done" | "approved" | "passed" | "ok" => status_done(),
        "failed" | "error" | "killed" => status_failed(),
        _ => status_idle(),
    }
}

pub fn status_bg_color(status: &str) -> Color32 {
    alpha(status_color(status), 32)
}

pub fn is_live_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "working" | "running" | "active" | "idle" | "blocked" | "pending"
    )
}

pub fn score_color(score: f64, max: f64) -> Color32 {
    if max <= 0.0 {
        return status_idle();
    }
    let ratio = (score / max).clamp(0.0, 1.0);
    if ratio >= 0.8 {
        status_done()
    } else if ratio >= 0.5 {
        status_blocked()
    } else {
        status_failed()
    }
}

pub fn card_frame() -> Frame {
    Frame::new()
        .fill(bg_card())
        .stroke(Stroke::new(1.0_f32, border_subtle()))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::same(18))
}

pub fn inset_frame() -> Frame {
    Frame::new()
        .fill(bg_elevated())
        .stroke(Stroke::new(1.0_f32, border_subtle()))
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(12, 10))
}

pub fn section_card<R>(
    ui: &mut Ui,
    title: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    card_frame()
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if let Some(heading) = title {
                ui.label(card_title(heading));
                ui.add_space(8.0);
            }
            add_contents(ui)
        })
        .inner
}

pub fn card_title(text: &str) -> RichText {
    RichText::new(tr(text)).size(15.0).color(text_primary())
}

pub fn caption(text: &str) -> RichText {
    RichText::new(tr(text)).size(12.0).color(text_secondary())
}

pub fn muted(text: &str) -> RichText {
    RichText::new(tr(text)).size(11.5).color(text_muted())
}

pub fn badge_pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(tr(text)).size(11.5).color(fg));
        });
}

pub fn status_pill(ui: &mut Ui, status: &str) {
    let color = status_color(status);
    Frame::new()
        .fill(bg_elevated())
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 14.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.0, color);
                ui.label(RichText::new(tr(status)).size(11.5).color(color));
            });
        });
}

pub fn metric_badge(ui: &mut Ui, label: &str, value: &str, accent: Option<Color32>) {
    Frame::new()
        .fill(bg_elevated())
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(9, 4))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 16.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(tr(label)).size(11.5).color(text_muted()));
                ui.label(
                    RichText::new(value)
                        .size(12.0)
                        .color(accent.unwrap_or(text_primary())),
                );
            });
        });
}

pub fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(tr(text).to_string())
            .color(text_on_accent())
            .size(13.0),
    )
    .fill(accent_strong())
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(RADIUS_CONTROL))
    .min_size(egui::vec2(0.0, 34.0))
}

pub fn ghost_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(tr(text).to_string())
            .color(text_primary())
            .size(13.0),
    )
    .fill(bg_elevated())
    .stroke(Stroke::new(1.0_f32, border_control()))
    .corner_radius(CornerRadius::same(RADIUS_CONTROL))
    .min_size(egui::vec2(0.0, 34.0))
}

pub fn tinted_button(text: &str, color: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(tr(text).to_string()).color(color).size(13.0))
        .fill(alpha(color, 30))
        .stroke(Stroke::new(1.0_f32, alpha(color, 90)))
        .corner_radius(CornerRadius::same(RADIUS_CONTROL))
        .min_size(egui::vec2(0.0, 34.0))
}

/// A run's cost; interactive runs show an estimate read from the transcript, marked with ≈.
pub fn format_run_cost(run: &crate::db::RunRecord) -> String {
    let cost = format_cost(run.cost_usd);
    if run.mode == "interactive" && run.cost_usd > 0.0 {
        format!("≈{cost}")
    } else {
        cost
    }
}

pub fn format_cost(cost_usd: f64) -> String {
    if cost_usd.abs() < 0.0001 {
        "$0.00".to_string()
    } else if cost_usd.abs() < 0.1 {
        format!("${cost_usd:.4}")
    } else {
        format!("${cost_usd:.2}")
    }
}

pub fn format_tokens(tokens_in: i64, tokens_out: i64) -> String {
    trf(
        "{} in / {} out",
        &[
            &format_compact_int(tokens_in),
            &format_compact_int(tokens_out),
        ],
    )
}

pub fn format_compact_int(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// "3m ago" style relative time for RFC 3339 timestamps; falls back to the raw string.
pub fn time_ago(ts: &str) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(ts) else {
        return ts.to_string();
    };
    let secs = (chrono::Utc::now() - at.with_timezone(&chrono::Utc)).num_seconds();
    match secs {
        s if s < 60 => tr("just now").to_string(),
        s if s < 3600 => trf("{}m ago", &[&(s / 60)]),
        s if s < 86_400 => trf("{}h ago", &[&(s / 3600)]),
        s => trf("{}d ago", &[&(s / 86_400)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_semantic_status_colors() {
        assert_eq!(status_color("working"), status_working());
        assert_eq!(status_color("blocked"), status_blocked());
        assert_eq!(status_color("done"), status_done());
        assert_eq!(status_color("failed"), status_failed());
        assert_eq!(status_color("idle"), status_working());
        assert_eq!(status_color("unknown"), status_idle());
    }

    #[test]
    fn maps_score_ratio_colors() {
        assert_eq!(score_color(0.9, 1.0), status_done());
        assert_eq!(score_color(0.6, 1.0), status_blocked());
        assert_eq!(score_color(0.2, 1.0), status_failed());
        assert_eq!(score_color(0.0, 0.0), status_idle());
    }

    #[test]
    fn formats_cost_and_tokens() {
        assert_eq!(format_cost(0.0), "$0.00");
        assert_eq!(format_cost(0.0125), "$0.0125");
        assert_eq!(format_cost(1.25), "$1.25");
        assert_eq!(format_tokens(500, 120), "500 in / 120 out");
        assert_eq!(format_tokens(12_500, 3_400), "12.5k in / 3.4k out");
        assert_eq!(format_tokens(1_500_000, 200), "1.5M in / 200 out");
    }

    #[test]
    fn series_color_is_stable() {
        assert_eq!(series_color("lamy"), series_color("lamy"));
    }

    #[test]
    fn lerp_color_hits_endpoints() {
        assert_eq!(lerp_color(accent(), sky(), 0.0), accent());
        assert_eq!(lerp_color(accent(), sky(), 1.0), sky());
    }
}
