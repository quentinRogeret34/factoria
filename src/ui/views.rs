use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{
    Align, Align2, Color32, ComboBox, CornerRadius, FontId, Frame, Id, Layout, Margin, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, WidgetInfo, WidgetType,
};

use crate::db::{BenchResultRecord, GateRecord, ImproveProposalRecord, RunRecord, ScoreRecord};
use crate::harness;
use crate::improve::{ChangedFileStat, TaskDelta};
use crate::ofs::{BlueprintConfig, Factory, StageConfig, DEFAULT_BLUEPRINT};
use crate::runner;
use crate::scorers::Violation;
use crate::ui::app::{
    aggregate_run_score, ordered_blueprint_stages, short_id, Completion, FolderPickerTarget,
    LocalFactoryApp, NavTab, RunMode, TreeEdit,
};
use crate::ui::editor;
use crate::ui::i18n::{tr, trf};
use crate::ui::settings::Profile;
use crate::ui::{fx, github, terminal_widget, theme};

const SIDEBAR_WIDTH: f32 = 240.0;
const RIGHT_COLUMN: f32 = 330.0;
const GAP: f32 = 16.0;
const CONTROL_H: f32 = 32.0;
const RUN_FILTERS: [(&str, Option<&str>); 5] = [
    ("All", None),
    ("Working", Some("working")),
    ("Blocked", Some("blocked")),
    ("Done", Some("done")),
    ("Failed", Some("failed")),
];

// Sidebar

pub fn render_sidebar(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let pending_gates = app.pending_gate_count();
    let active_ptys = app.terminal_manager.ids().len();

    egui::SidePanel::left("nav_sidebar")
        .resizable(false)
        .exact_width(SIDEBAR_WIDTH)
        .frame(
            Frame::new()
                .fill(theme::bg_sidebar())
                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                .inner_margin(Margin::symmetric(16, 20)),
        )
        .show(ctx, |ui| {
            #[cfg(target_os = "macos")]
            ui.add_space(28.0);
            brand(ui, app.daemon_alive);
            ui.add_space(18.0);
            let mut archive_req: Option<String> = None;
            ScrollArea::vertical()
                .id_salt("sidebar_menu")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(theme::muted("Main menu"));

                    let nav = [
                        (NavTab::Runs, "house", "Dashboard", None),
                        (NavTab::Projects, "folder", "Projects", None),
                        (
                            NavTab::Terminal,
                            "monitor",
                            "Sessions",
                            (active_ptys > 0).then_some((active_ptys, theme::sky())),
                        ),
                        (NavTab::Blueprint, "map", "Blueprint", None),
                        (
                            NavTab::Gates,
                            "octagon-alert",
                            "Gates",
                            (pending_gates > 0).then_some((pending_gates, theme::amber())),
                        ),
                        (NavTab::Scores, "chart-column", "Scores", None),
                        (NavTab::Bench, "flag", "Benchmarks", None),
                        (NavTab::Improve, "sparkles", "Improve", None),
                        (NavTab::GitHub, "github", "GitHub", None),
                        (NavTab::Editor, "file-pen", "Factory files", None),
                    ];
                    for (tab, icon, label, badge) in nav {
                        if nav_item(ui, app.selected_tab == tab, icon, label, badge) {
                            app.selected_tab = tab;
                        }
                    }

                    divider(ui);
                    ui.horizontal(|ui| {
                        ui.label(theme::muted("Projects"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(egui::Button::new(theme::muted("+ add")).frame(false))
                                .clicked()
                            {
                                app.open_new_project();
                            }
                            let sync = ui
                                .add(
                                    egui::Button::image(icon_image(
                                        "refresh-cw",
                                        12.0,
                                        theme::text_muted(),
                                    ))
                                    .frame(false),
                                )
                                .on_hover_text(tr("Sync workspace factories"));
                            sync.widget_info(|| {
                                WidgetInfo::labeled(
                                    WidgetType::Button,
                                    true,
                                    tr("Sync workspace factories"),
                                )
                            });
                            if sync.clicked() {
                                app.sync_workspaces();
                            }
                        });
                    });

                    let all_selected = app.selected_factory_name.is_none();
                    if factory_row(ui, None, all_selected, app.runs.len(), None) {
                        app.selected_factory_name = None;
                    }
                    let factories: Vec<(String, Option<String>)> = app
                        .factories
                        .iter()
                        .map(|f| (f.name.clone(), f.client.clone()))
                        .collect();
                    let has_clients = factories.iter().any(|(_, c)| c.is_some());
                    let mut last_client: Option<Option<String>> = None;
                    for (name, client) in factories {
                        if has_clients && last_client.as_ref() != Some(&client) {
                            let label = client.as_deref().unwrap_or(tr("Unassigned"));
                            ui.add_space(6.0);
                            ui.label(theme::muted(label));
                            last_client = Some(client);
                        }
                        let runs = app.runs.iter().filter(|r| r.factory_name == name).count();
                        let avg = factory_average(app, &name);
                        let selected = app.selected_factory_name.as_deref() == Some(name.as_str());
                        let (clicked, archive) =
                            factory_row_with_menu(ui, &name, selected, runs, avg);
                        if clicked {
                            app.selected_factory_name = Some(name.clone());
                            app.new_run_factory = name.clone();
                            app.new_run_repo.clear();
                            if let Some(p) = app
                                .get_loaded_factory(&name)
                                .and_then(|f| f.default_profile())
                                .map(str::to_string)
                            {
                                if app.settings.profile(&p).is_some() {
                                    app.new_run_profile = p;
                                }
                            }
                        }
                        if archive {
                            archive_req = Some(name);
                        }
                    }
                });
            if let Some(name) = archive_req {
                app.archive_factory(&name);
            }
        });
}

fn brand(ui: &mut Ui, daemon_alive: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
        egui::Image::new(egui::include_image!("../../assets/logo/factoria-mark.svg"))
            .tint(theme::text_primary())
            .paint_at(ui, rect);
        let painter = ui.painter();
        let status = tr(if daemon_alive {
            "Daemon online"
        } else {
            "Daemon offline"
        });
        let dot = rect.min + Vec2::new(31.5, 34.5);
        painter.circle(
            dot,
            5.5,
            if daemon_alive {
                theme::status_done()
            } else {
                theme::status_failed()
            },
            Stroke::new(2.5_f32, theme::bg_sidebar()),
        );
        resp.on_hover_text(status)
            .widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, status));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(
                RichText::new("Factoria")
                    .size(16.5)
                    .color(theme::text_primary()),
            );
            ui.label(theme::muted("Open Factory Spec v0.1"));
        });
    });
}

fn nav_item(
    ui: &mut Ui,
    selected: bool,
    icon: &str,
    label: &str,
    badge: Option<(usize, Color32)>,
) -> bool {
    let label = tr(label);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
    let hover = fx::tween(
        ui.ctx(),
        resp.id.with("hover"),
        if resp.hovered() || selected { 1.0 } else { 0.0 },
        0.18,
    );
    let painter = ui.painter();
    if hover > 0.01 {
        let fill = if selected {
            theme::bg_elevated()
        } else {
            theme::alpha(theme::bg_elevated(), (hover * 160.0) as u8)
        };
        painter.rect_filled(rect, theme::RADIUS_CONTROL, fill);
    }
    if selected {
        painter.rect_stroke(
            rect,
            10,
            Stroke::new(1.0_f32, theme::border()),
            egui::StrokeKind::Inside,
        );
    }
    let fg = if selected {
        theme::text_primary()
    } else {
        theme::lerp_color(theme::text_secondary(), theme::text_primary(), hover)
    };
    let icon_pos = Pos2::new(rect.left() + 14.0 + hover * 2.0, rect.center().y);
    paint_icon(
        ui,
        icon,
        Rect::from_min_size(icon_pos - Vec2::new(0.0, 8.0), Vec2::splat(16.0)),
        theme::text_secondary(),
    );
    painter.text(
        Pos2::new(rect.left() + 40.0 + hover * 2.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.5),
        fg,
    );
    if let Some((count, color)) = badge {
        let text = count.to_string();
        let center = Pos2::new(rect.right() - 20.0, rect.center().y);
        let pill = Rect::from_center_size(center, Vec2::new(10.0 + 7.0 * text.len() as f32, 20.0));
        painter.rect_filled(pill, theme::RADIUS_CONTROL, theme::alpha(color, 40));
        painter.text(
            center,
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(11.5),
            color,
        );
    }
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| {
        let name = match badge {
            Some((count, _)) => format!("{label}, {count}"),
            None => label.to_string(),
        };
        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, name)
    });
    resp.clicked()
}

fn factory_row(
    ui: &mut Ui,
    name: Option<&str>,
    selected: bool,
    runs: usize,
    avg: Option<f32>,
) -> bool {
    factory_row_resp(ui, name, selected, runs, avg).clicked()
}

fn factory_row_with_menu(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    runs: usize,
    avg: Option<f32>,
) -> (bool, bool) {
    let resp = factory_row_resp(ui, Some(name), selected, runs, avg);
    let mut archive = false;
    resp.context_menu(|ui| {
        if ui
            .button(RichText::new(tr("Archive factory")).color(theme::amber()))
            .clicked()
        {
            archive = true;
            ui.close_menu();
        }
    });
    (resp.clicked(), archive)
}

fn factory_row_resp(
    ui: &mut Ui,
    name: Option<&str>,
    selected: bool,
    runs: usize,
    avg: Option<f32>,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 42.0), Sense::click());
    let hover = fx::tween(
        ui.ctx(),
        resp.id.with("hover"),
        if resp.hovered() || selected { 1.0 } else { 0.0 },
        0.18,
    );
    let painter = ui.painter();
    if hover > 0.01 {
        painter.rect_filled(
            rect,
            theme::RADIUS_CONTROL,
            theme::alpha(theme::bg_elevated(), (hover * 200.0) as u8),
        );
    }
    let avatar_center = Pos2::new(rect.left() + 22.0, rect.center().y);
    match name {
        Some(n) => avatar(painter, avatar_center, 13.0, n),
        None => {
            painter.rect_filled(
                Rect::from_center_size(avatar_center, Vec2::splat(26.0)),
                theme::RADIUS_CONTROL,
                theme::bg_elevated(),
            );
            paint_icon(
                ui,
                "layout-grid",
                Rect::from_center_size(avatar_center, Vec2::splat(16.0)),
                theme::text_secondary(),
            );
        }
    }
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y - 7.0),
        Align2::LEFT_CENTER,
        name.unwrap_or(tr("All factories")),
        FontId::proportional(13.0),
        if selected {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        format!("{runs} run{}", if runs == 1 { "" } else { "s" }),
        FontId::proportional(11.0),
        theme::text_muted(),
    );
    if let Some(a) = avg {
        painter.text(
            Pos2::new(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            format!("{:.0}%", a * 100.0),
            FontId::proportional(13.0),
            theme::score_color(a as f64, 1.0),
        );
    }
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            selected,
            format!("{}, {runs} runs", name.unwrap_or(tr("All factories"))),
        )
    });
    resp
}

// Top bar

pub fn render_top_bar(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    egui::TopBottomPanel::top("top_bar")
        .exact_height(64.0)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(theme::bg_base())
                .inner_margin(Margin::symmetric(24, 13)),
        )
        .show(ctx, |ui| {
            // Without system decorations (and under the transparent macOS title bar), the empty part of this bar moves the window.
            let bar = ui.interact(
                ui.max_rect().expand(14.0),
                Id::new("title_drag"),
                Sense::click_and_drag(),
            );
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            if bar.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if bar.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            let bar_rect = ui.max_rect().expand2(Vec2::new(24.0, 13.0));
            ui.painter().hline(
                bar_rect.x_range(),
                bar_rect.bottom() - 0.5,
                Stroke::new(1.0_f32, theme::border_subtle()),
            );
            ui.horizontal_centered(|ui| {
                Frame::new()
                    .fill(theme::bg_card())
                    .stroke(Stroke::new(1.0_f32, theme::border_control()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .inner_margin(Margin::symmetric(12, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            icon(ui, "search", 16.0, theme::text_secondary());
                            ui.add(
                                TextEdit::singleline(&mut app.search_query)
                                    .frame(false)
                                    .margin(Margin::ZERO)
                                    .hint_text(
                                        RichText::new(tr("Search runs, tasks, stages..."))
                                            .color(theme::text_secondary()),
                                    )
                                    .desired_width(304.0),
                            );
                        });
                    });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    #[cfg(not(target_os = "macos"))]
                    {
                        window_controls(ui, maximized);
                        ui.add_space(12.0);
                    }
                    if ui.add(theme::ghost_button("+  Add factory")).clicked() {
                        app.add_factory_open = true;
                    }
                    if ui.add(theme::ghost_button("+  New project")).clicked() {
                        app.open_new_project();
                    }
                    settings_popover(ui, app);
                    for (label, french) in [("EN", false), ("FR", true)] {
                        if chip(ui, None, label, app.settings.french == french)
                            && app.settings.french != french
                        {
                            app.settings_draft = app.settings.clone();
                            app.settings_draft.french = french;
                            app.save_settings();
                        }
                    }
                    ui.add_space(14.0);
                    let live = app
                        .runs
                        .iter()
                        .filter(|r| theme::is_live_status(&r.status))
                        .count();
                    let text = match live {
                        0 => tr("Idle").to_string(),
                        1 => trf("{} live run", &[&live]),
                        _ => trf("{} live runs", &[&live]),
                    };
                    ui.label(
                        RichText::new(text)
                            .size(12.5)
                            .color(theme::text_secondary()),
                    );
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    let color = if live > 0 {
                        theme::sky()
                    } else {
                        theme::status_idle()
                    };
                    fx::status_dot(ui.ctx(), ui.painter(), rect.center(), color, live > 0);
                });
            });
        });
}

fn settings_popover(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let id = Id::new("settings_popover");
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let button = egui::Button::image(icon_image("settings", 16.0, theme::text_secondary()))
        .fill(if open {
            theme::bg_hover()
        } else {
            theme::bg_elevated()
        })
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::splat(34.0));
    let resp = ui.add(button).on_hover_text(tr("Settings"));
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr("Settings")));
    if resp.clicked() {
        open = !open;
    }
    if open {
        let area = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(
                resp.rect.right() - 280.0,
                resp.rect.bottom() + 8.0,
            ))
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(theme::bg_elevated())
                    .stroke(Stroke::new(1.0_f32, theme::border()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                    .inner_margin(Margin::same(16))
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 32,
                        spread: 0,
                        color: Color32::from_black_alpha(77),
                    })
                    .show(ui, |ui| {
                        ui.set_width(248.0);
                        ui.spacing_mut().item_spacing.y = 14.0;
                        ui.label(
                            RichText::new(tr("Appearance").to_uppercase())
                                .font(theme::semibold(11.0))
                                .color(theme::text_muted()),
                        );
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(tr("Reduce motion"))
                                        .size(12.5)
                                        .color(theme::text_primary()),
                                );
                                ui.label(
                                    RichText::new(tr("Follows the system setting"))
                                        .size(11.0)
                                        .color(theme::text_muted()),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let mut reduced = fx::reduced_motion();
                                if toggle(ui, &mut reduced, tr("Reduce motion")).changed() {
                                    fx::set_reduced_motion(reduced);
                                }
                            });
                        });
                        divider(ui);
                        if ui
                            .add_sized(
                                Vec2::new(ui.available_width(), 30.0),
                                compact_button(tr("All settings")),
                            )
                            .clicked()
                        {
                            app.settings_draft = app.settings.clone();
                            app.settings_open = true;
                            open = false;
                        }
                    });
            });
        if area.response.clicked_elsewhere() && !resp.clicked() {
            open = false;
        }
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, open));
}

fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(34.0, 18.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = fx::tween(
        ui.ctx(),
        resp.id.with("on"),
        if *on { 1.0 } else { 0.0 },
        0.15,
    );
    let painter = ui.painter();
    painter.rect(
        rect,
        theme::RADIUS_CONTROL,
        theme::lerp_color(theme::bg_hover(), theme::accent_strong(), t),
        Stroke::new(
            1.0_f32,
            theme::lerp_color(theme::border_control(), theme::accent_strong(), t),
        ),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_min_size(rect.min + Vec2::new(2.0 + 16.0 * t, 2.0), Vec2::splat(14.0)),
        1,
        theme::lerp_color(theme::text_secondary(), theme::text_on_accent(), t),
    );
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    let checked = *on;
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, checked, label));
    resp
}

#[cfg(not(target_os = "macos"))]
fn window_controls(ui: &mut Ui, maximized: bool) {
    let ctx = ui.ctx().clone();
    for kind in 0..3 {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
        let close = kind == 0;
        if resp.hovered() {
            let fill = if close {
                theme::alpha(theme::rose(), 200)
            } else {
                theme::bg_hover()
            };
            ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
        }
        let c = rect.center();
        let stroke = Stroke::new(
            1.3,
            if resp.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        let p = ui.painter();
        let (label, cmd) = match kind {
            0 => {
                p.line_segment([c + Vec2::splat(-4.5), c + Vec2::splat(4.5)], stroke);
                p.line_segment([c + Vec2::new(-4.5, 4.5), c + Vec2::new(4.5, -4.5)], stroke);
                ("Close", egui::ViewportCommand::Close)
            }
            1 => {
                p.rect_stroke(
                    Rect::from_center_size(c, Vec2::splat(9.0)),
                    1,
                    stroke,
                    egui::StrokeKind::Middle,
                );
                ("Maximize", egui::ViewportCommand::Maximized(!maximized))
            }
            _ => {
                p.line_segment([c + Vec2::new(-4.5, 0.0), c + Vec2::new(4.5, 0.0)], stroke);
                ("Minimize", egui::ViewportCommand::Minimized(true))
            }
        };
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr(label)));
        if resp.clicked() {
            ctx.send_viewport_cmd(cmd);
        }
    }
}

/// Resize zones on the window edges, since the window has no system decorations.
pub fn window_resize_edges(ctx: &egui::Context) {
    if cfg!(target_os = "macos") {
        return;
    }
    use egui::viewport::ResizeDirection as D;
    use egui::CursorIcon as C;
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let screen = ctx.screen_rect();
    egui::Area::new(Id::new("window_border"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(false)
        .show(ctx, |ui| {
            ui.painter().rect_stroke(
                screen,
                0,
                Stroke::new(1.0_f32, theme::border()),
                egui::StrokeKind::Inside,
            );
        });
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let m = 6.0;
    let (l, r) = (pos.x < screen.left() + m, pos.x > screen.right() - m);
    let (t, b) = (pos.y < screen.top() + m, pos.y > screen.bottom() - m);
    let hit = match (l, r, t, b) {
        (true, _, true, _) => Some((D::NorthWest, C::ResizeNorthWest)),
        (_, true, true, _) => Some((D::NorthEast, C::ResizeNorthEast)),
        (true, _, _, true) => Some((D::SouthWest, C::ResizeSouthWest)),
        (_, true, _, true) => Some((D::SouthEast, C::ResizeSouthEast)),
        (true, ..) => Some((D::West, C::ResizeWest)),
        (_, true, ..) => Some((D::East, C::ResizeEast)),
        (_, _, true, _) => Some((D::North, C::ResizeNorth)),
        (.., true) => Some((D::South, C::ResizeSouth)),
        _ => None,
    };
    if let Some((dir, cursor)) = hit {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
        }
    }
}

// Central router

pub fn render_central_panel(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::bg_base()).inner_margin(Margin {
            left: 24,
            right: 24,
            top: 4,
            bottom: 20,
        }))
        .show(ctx, |ui| {
            let fade = fx::tween(
                ctx,
                Id::new(("view_fade", app.selected_tab as u8)),
                1.0,
                0.35,
            );
            ui.multiply_opacity(fade);
            match app.selected_tab {
                NavTab::Runs => render_dashboard(ui, app),
                NavTab::Projects => render_projects_view(ui, app),
                NavTab::Terminal => render_sessions_view(ui, app),
                NavTab::Blueprint => render_blueprint_view(ui, app),
                NavTab::Gates => render_gates_view(ui, app),
                NavTab::Scores => render_scores_view(ui, app),
                NavTab::Bench => render_bench_view(ui, app),
                NavTab::Improve => render_improve_view(ui, app),
                NavTab::GitHub => render_github_view(ui, app),
                NavTab::Editor => render_editor_view(ui, app),
            }
        });
}

// Modals and toast

fn open_new_run(app: &mut LocalFactoryApp) {
    if app.new_run_factory.is_empty() {
        if let Some(f) = app.active_factory_record() {
            app.new_run_factory = f.name.clone();
        }
    }
    app.new_run_open = true;
}

pub fn render_modals(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    if app.settings_open {
        render_settings_modal(ctx, app);
    }
    if app.new_project_open {
        render_new_project_modal(ctx, app);
    }
    if app.add_factory_open {
        let mut register = false;
        let mut browse = false;
        let resp = egui::Modal::new(Id::new("add_factory_modal"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(modal_frame())
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.label(RichText::new(tr("Add a factory")).size(18.0));
                ui.label(theme::caption(
                    "Path to an Open Factory Spec directory (the one holding factory.yaml).",
                ));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        TextEdit::singleline(&mut app.add_factory_path)
                            .hint_text("~/Developer/factories/<project>")
                            .desired_width(410.0)
                            .min_size(Vec2::new(410.0, CONTROL_H))
                            .margin(Margin::symmetric(10, 6)),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        register = true;
                    }
                    if browse_button(ui).clicked() {
                        browse = true;
                    }
                });
                ui.add_space(16.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can = !app.add_factory_path.trim().is_empty();
                    if ui
                        .add_enabled(can, theme::primary_button("Register"))
                        .clicked()
                    {
                        register = true;
                    }
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        app.add_factory_open = false;
                    }
                });
            });
        if browse {
            app.pick_folder(
                FolderPickerTarget::AddFactoryDir,
                tr("Add a factory"),
                &app.add_factory_path,
            );
        }
        if register {
            let raw = app.add_factory_path.trim().to_string();
            let expanded = match (raw.strip_prefix("~/"), std::env::var("HOME")) {
                (Some(rest), Ok(home)) => format!("{home}/{rest}"),
                _ => raw,
            };
            app.register_factory(&expanded);
        } else if resp.should_close() {
            app.add_factory_open = false;
        }
    }

    if !app.new_run_open {
        return;
    }
    let mut launch = false;
    let resp = egui::Modal::new(Id::new("new_run_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new(tr("New run")).size(18.0));
            ui.label(theme::caption(
                "Start a blueprint run on one of your factories.",
            ));
            ui.add_space(14.0);

            if app.factories.is_empty() {
                ui.label(
                    RichText::new(tr("No factory registered yet. Add one first."))
                        .color(theme::amber()),
                );
            } else {
                ui.label(theme::muted("Factory"));
                ui.horizontal_wrapped(|ui| {
                    let names: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
                    for name in names {
                        let selected = app.new_run_factory == name;
                        if chip(ui, Some(&name), &name, selected) {
                            app.new_run_factory = name.clone();
                            app.new_run_repo.clear();
                            if let Some(p) = app
                                .get_loaded_factory(&name)
                                .and_then(|f| f.default_profile())
                                .map(str::to_string)
                            {
                                if app.settings.profile(&p).is_some() {
                                    app.new_run_profile = p;
                                }
                            }
                        }
                    }
                });

                let repo_names: Vec<String> = app
                    .get_loaded_factory(&app.new_run_factory)
                    .map(|f| f.repo_names().into_iter().map(str::to_string).collect())
                    .unwrap_or_default();
                if !app.new_run_repo.is_empty() && !repo_names.contains(&app.new_run_repo) {
                    app.new_run_repo.clear();
                }
                if repo_names.len() > 1 {
                    ui.add_space(10.0);
                    ui.label(theme::muted("Repository"));
                    ui.horizontal_wrapped(|ui| {
                        let active_repo = if app.new_run_repo.is_empty() {
                            repo_names[0].clone()
                        } else {
                            app.new_run_repo.clone()
                        };
                        for rname in &repo_names {
                            let selected = active_repo == *rname;
                            if chip(ui, None, rname, selected) {
                                app.new_run_repo = rname.clone();
                            }
                        }
                    });
                }
            }

            ui.add_space(10.0);
            ui.label(theme::muted("Task"));
            ui.add(
                TextEdit::multiline(&mut app.new_run_task)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 8))
                    .hint_text(tr("Describe the task or paste a ticket URL...")),
            );

            let bp_names = app
                .get_loaded_factory(&app.new_run_factory)
                .map(|f| f.blueprint_names())
                .unwrap_or_default();
            if !app.new_run_blueprint.is_empty() && !bp_names.contains(&app.new_run_blueprint) {
                app.new_run_blueprint.clear();
            }
            if bp_names.len() > 1 {
                ui.add_space(10.0);
                ui.label(theme::muted("Blueprint"));
                ui.horizontal_wrapped(|ui| {
                    for n in bp_names {
                        let selected = if app.new_run_blueprint.is_empty() {
                            n == DEFAULT_BLUEPRINT
                        } else {
                            app.new_run_blueprint == n
                        };
                        if chip(ui, None, &n, selected) {
                            app.new_run_blueprint = if n == DEFAULT_BLUEPRINT {
                                String::new()
                            } else {
                                n
                            };
                        }
                    }
                });
            }

            ui.add_space(10.0);
            ui.label(theme::muted("Branch"));
            let branch_kinds: Vec<String> = app
                .get_loaded_factory(&app.new_run_factory)
                .map(|f| f.branch_kinds())
                .unwrap_or_else(|| runner::BRANCH_KINDS.iter().map(|s| s.to_string()).collect());
            if !branch_kinds.contains(&app.new_run_kind) {
                if let Some(first) = branch_kinds.first() {
                    app.new_run_kind = first.clone();
                }
            }
            ui.horizontal(|ui| {
                for kind in &branch_kinds {
                    if chip(ui, None, kind, app.new_run_kind == *kind) {
                        app.new_run_kind = kind.clone();
                    }
                }
                // The suggestion is real text, not a hint, so it can be edited in place.
                if !app.new_run_branch_edited {
                    app.new_run_branch = runner::slugify_branch(&runner::branch_source(&app.new_run_task));
                }
                ui.label(theme::muted(&format!("{}/", app.new_run_kind)));
                let resp = ui.add(
                    TextEdit::singleline(&mut app.new_run_branch)
                        .desired_width(f32::INFINITY)
                        .min_size(Vec2::new(0.0, CONTROL_H))
                        .margin(Margin::symmetric(10, 6)),
                );
                if resp.changed() {
                    app.new_run_branch_edited = true;
                }
            });

            ui.add_space(10.0);
            ui.label(theme::muted(tr("Base branch")));
            let selected_repo = Some(app.new_run_repo.as_str()).filter(|s| !s.is_empty());
            let default_base = app
                .get_loaded_factory(&app.new_run_factory)
                .and_then(|f| f.repo_default_branch(selected_repo).map(str::to_string))
                .unwrap_or_else(|| "HEAD".to_string());
            ui.add(
                TextEdit::singleline(&mut app.new_run_base)
                    .desired_width(f32::INFINITY)
                    .min_size(Vec2::new(0.0, CONTROL_H))
                    .margin(Margin::symmetric(10, 6))
                    .hint_text(default_base),
            );

            ui.add_space(10.0);
            ui.label(theme::muted("Mode"));
            ui.horizontal(|ui| {
                if chip(
                    ui,
                    None,
                    "Interactive terminal",
                    app.new_run_mode == RunMode::InteractivePty,
                ) {
                    app.new_run_mode = RunMode::InteractivePty;
                }
                if chip(ui, None, "Headless", app.new_run_mode == RunMode::Headless) {
                    app.new_run_mode = RunMode::Headless;
                }
            });

            if !app.settings.profiles.is_empty() {
                ui.add_space(10.0);
                ui.label(theme::muted("Claude profile"));
                ui.horizontal_wrapped(|ui| {
                    let profiles = app.settings.profiles.clone();
                    for p in profiles {
                        if logo_chip(
                            ui,
                            p.logo(),
                            &profile_label(&p),
                            app.new_run_profile == p.name,
                        ) {
                            app.new_run_profile = p.name;
                        }
                    }
                });
            }

            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !app.factories.is_empty() && !app.new_run_task.trim().is_empty();
                if ui
                    .add_enabled(can, theme::primary_button("Launch run"))
                    .clicked()
                {
                    launch = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    app.new_run_open = false;
                }
            });
        });

    if launch {
        let factory = app.new_run_factory.clone();
        let task = app.new_run_task.clone();
        let mode = app.new_run_mode;
        app.launch_new_run(&factory, &task, mode);
    } else if resp.should_close() {
        app.new_run_open = false;
    }
}

fn modal_frame() -> Frame {
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(24))
        .shadow(egui::Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: Color32::from_black_alpha(160),
        })
}

pub fn render_toast(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some((msg, is_error)) = app.status_banner.clone() else {
        return;
    };
    let now = ctx.input(|i| i.time);
    let born_id = Id::new(("toast_born", &msg));
    let born = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(born_id, || now));
    let age = (now - born) as f32;
    // Errors stay until dismissed: the user may be away when a background job fails.
    let ttl = if is_error { f32::INFINITY } else { 5.0 };
    if age > ttl {
        app.status_banner = None;
        ctx.data_mut(|d| d.remove::<f64>(born_id));
        return;
    }
    if age < 0.35 || ttl - age < 0.4 {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    } else if ttl.is_finite() {
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(ttl - age - 0.4));
    }
    let enter = fx::ease_out_cubic(age / 0.35);
    let leave = fx::ease_out_cubic((ttl - age) / 0.35);
    let k = enter.min(leave);
    let color = if is_error {
        theme::rose()
    } else {
        theme::emerald()
    };

    let area = egui::Area::new(Id::new("toast"))
        .anchor(
            Align2::RIGHT_BOTTOM,
            Vec2::new(-24.0, -24.0 + (1.0 - k) * 30.0),
        )
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.multiply_opacity(k);
            Frame::new()
                .fill(theme::bg_elevated())
                .stroke(Stroke::new(1.0_f32, theme::alpha(color, 120)))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .inner_margin(Margin::symmetric(14, 10))
                .shadow(egui::Shadow {
                    offset: [0, 10],
                    blur: 30,
                    spread: 0,
                    color: Color32::from_black_alpha(150),
                })
                .show(ui, |ui| {
                    ui.set_max_width(420.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if is_error { "⚠" } else { "✔" }).color(color));
                        ui.label(RichText::new(&msg).size(13.0));
                        let close = ui.add(egui::Button::new(theme::muted("✕")).frame(false));
                        close.widget_info(|| {
                            WidgetInfo::labeled(WidgetType::Button, true, tr("Dismiss"))
                        });
                        if close.clicked() {
                            app.status_banner = None;
                        }
                    });
                });
        });
    if area.response.contains_pointer() {
        ctx.data_mut(|d| d.insert_temp(born_id, now - age.min(0.35) as f64));
    }
}

// Dashboard

fn render_dashboard(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let runs = visible_runs(app);
    let total_w = ui.available_width();
    let wide = total_w > 980.0;
    let left_w = if wide {
        total_w - RIGHT_COLUMN - GAP
    } else {
        total_w
    };

    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(left_w);
                        hero_card(ui, app);
                        ui.add_space(GAP + 6.0);
                        section_header(ui, "Live runs", |ui| {
                            if ui
                                .add(egui::Button::new(theme::caption("View all")).frame(false))
                                .clicked()
                            {
                                app.run_filter = None;
                            }
                        });
                        live_run_cards(ui, app, &runs);
                        ui.add_space(GAP + 6.0);
                        recent_runs_table(ui, app, &runs);
                    },
                );
                if wide {
                    ui.allocate_ui_with_layout(
                        Vec2::new(RIGHT_COLUMN, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(RIGHT_COLUMN);
                            pending_gates_card(ui, app);
                            ui.add_space(GAP);
                            top_factories_card(ui, app);
                        },
                    );
                }
            });
            if !wide {
                ui.add_space(GAP);
                pending_gates_card(ui, app);
                ui.add_space(GAP);
                top_factories_card(ui, app);
            }
        });
}

// Projects view

fn render_projects_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let mut open_new = false;
    let mut do_sync = false;
    ui.horizontal(|ui| {
        page_title(
            ui,
            "Projects",
            "Projects overview: runs, spend, scores and repositories",
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(theme::primary_button("+  New project")).clicked() {
                open_new = true;
            }
            if ui.add(theme::ghost_button("Sync")).clicked() {
                do_sync = true;
            }
        });
    });
    if open_new {
        app.open_new_project();
    }
    if do_sync {
        app.sync_workspaces();
    }

    if app.factories.is_empty() {
        empty_state(
            ui,
            "No project yet",
            "Create a new project or click Sync to discover existing factories.",
        );
        return;
    }

    let mut action_open: Option<String> = None;
    let mut action_run: Option<String> = None;
    let mut action_files: Option<String> = None;

    let factories = app.factories.clone();
    let avail = ui.available_width();
    let cols = if avail > 920.0 { 2 } else { 1 };
    let card_w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;

    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for row in factories.chunks(cols) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for f in row {
                        ui.allocate_ui_with_layout(
                            Vec2::new(card_w, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(card_w);
                                let runs: Vec<&RunRecord> = app
                                    .runs
                                    .iter()
                                    .filter(|r| r.factory_name == f.name)
                                    .collect();
                                let live = runs
                                    .iter()
                                    .filter(|r| theme::is_live_status(&r.status))
                                    .count();
                                let pending_gates = app
                                    .gates
                                    .iter()
                                    .filter(|g| g.decision.is_none() && g.factory_name == f.name)
                                    .count();
                                let spend: f64 = runs.iter().map(|r| r.cost_usd).sum();
                                let tokens: i64 =
                                    runs.iter().map(|r| r.tokens_in + r.tokens_out).sum();
                                let avg = factory_average(app, &f.name);
                                let loaded = app.get_loaded_factory(&f.name);
                                let repos: Vec<String> = loaded
                                    .map(|lf| {
                                        lf.repo_names().into_iter().map(str::to_string).collect()
                                    })
                                    .unwrap_or_default();
                                let profile_name = loaded
                                    .and_then(|lf| lf.default_profile())
                                    .map(str::to_string);

                                theme::card_frame().show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let (rect, _) = ui
                                            .allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                                        avatar(ui.painter(), rect.center(), 14.0, &f.name);
                                        ui.vertical(|ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(&f.name)
                                                        .size(16.0)
                                                        .color(theme::text_primary()),
                                                );
                                                if let Some(group) = &f.client {
                                                    theme::badge_pill(
                                                        ui,
                                                        group,
                                                        theme::text_secondary(),
                                                        theme::bg_elevated(),
                                                    );
                                                }
                                                if let Some(prof) = &profile_name {
                                                    theme::badge_pill(
                                                        ui,
                                                        prof,
                                                        theme::text_primary(),
                                                        theme::accent_subtle(),
                                                    );
                                                }
                                            });
                                            let subtitle = if repos.is_empty() {
                                                f.path.clone()
                                            } else {
                                                repos.join(" · ")
                                            };
                                            ui.label(theme::muted(&truncate(&subtitle, 60)));
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if let Some(a) = avg {
                                                    ui.label(
                                                        RichText::new(format!("{:.0}%", a * 100.0))
                                                            .size(18.0)
                                                            .color(theme::score_color(
                                                                a as f64, 1.0,
                                                            )),
                                                    );
                                                }
                                            },
                                        );
                                    });

                                    ui.add_space(10.0);
                                    ui.horizontal_wrapped(|ui| {
                                        theme::metric_badge(
                                            ui,
                                            "Runs",
                                            &runs.len().to_string(),
                                            None,
                                        );
                                        if live > 0 {
                                            theme::metric_badge(
                                                ui,
                                                "Live",
                                                &live.to_string(),
                                                Some(theme::sky()),
                                            );
                                        }
                                        if pending_gates > 0 {
                                            theme::metric_badge(
                                                ui,
                                                "Gates",
                                                &pending_gates.to_string(),
                                                Some(theme::amber()),
                                            );
                                        }
                                        theme::metric_badge(
                                            ui,
                                            "Spend",
                                            &theme::format_cost(spend),
                                            Some(theme::accent()),
                                        );
                                        theme::metric_badge(
                                            ui,
                                            "Tokens",
                                            &theme::format_compact_int(tokens),
                                            None,
                                        );
                                    });

                                    ui.add_space(12.0);
                                    divider(ui);
                                    ui.add_space(10.0);

                                    ui.horizontal(|ui| {
                                        if ui.add(theme::ghost_button("Open")).clicked() {
                                            action_open = Some(f.name.clone());
                                        }
                                        if ui.add(theme::ghost_button("Files")).clicked() {
                                            action_files = Some(f.name.clone());
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(theme::primary_button("+  New run"))
                                                    .clicked()
                                                {
                                                    action_run = Some(f.name.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            },
                        );
                    }
                });
                ui.add_space(GAP);
            }
        });

    if let Some(name) = action_open {
        app.selected_factory_name = Some(name.clone());
        app.new_run_factory = name;
        app.selected_tab = NavTab::Runs;
    }
    if let Some(name) = action_files {
        app.selected_factory_name = Some(name.clone());
        app.new_run_factory = name;
        app.selected_tab = NavTab::Editor;
    }
    if let Some(name) = action_run {
        app.selected_factory_name = Some(name.clone());
        app.new_run_factory = name;
        app.new_run_repo.clear();
        open_new_run(app);
    }
}

fn hero_card(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let ctx = ui.ctx().clone();
    let scoped: Vec<RunRecord> = scoped_runs(app);
    let ratios: Vec<f32> = scoped
        .iter()
        .rev()
        .filter_map(|r| run_ratio(app, &r.id))
        .collect();
    let avg = mean(&ratios);
    let recent = mean(&ratios[ratios.len().saturating_sub(5)..]);
    let previous = mean(&ratios[..ratios.len().saturating_sub(5)]);

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.label(theme::caption(&trf(
                    "Average score · {}",
                    &[&app
                        .selected_factory_name
                        .as_deref()
                        .unwrap_or(tr("all factories"))],
                )));
                let shown = fx::tween(&ctx, Id::new("hero_avg"), avg.unwrap_or(0.0), 1.2);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(
                        RichText::new(match avg {
                            Some(_) => format!("{:.0}", shown * 100.0),
                            None => "--".to_string(),
                        })
                        .size(44.0)
                        .color(theme::text_primary()),
                    );
                    ui.label(RichText::new("/ 100").size(16.0).color(theme::text_muted()));
                });
                match (recent, previous) {
                    (Some(r), Some(p)) => {
                        let d = (r - p) * 100.0;
                        ui.label(
                            RichText::new(trf(
                                "{} pts  last 5 runs vs before",
                                &[&format!("{d:+.1}")],
                            ))
                            .size(12.0)
                            .color(delta_color(d as f64, true)),
                        );
                    }
                    _ => {
                        ui.label(theme::muted(&trf("{} scored run(s)", &[&ratios.len()])));
                    }
                }
            });
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), 34.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if ui.add(icon_button("flag", "Benchmark", false)).clicked() {
                        app.selected_tab = NavTab::Bench;
                    }
                    if ui.add(theme::primary_button("+  New run")).clicked() {
                        open_new_run(app);
                    }
                },
            );
        });

        ui.add_space(14.0);
        divider(ui);
        ui.add_space(14.0);

        let live = scoped
            .iter()
            .filter(|r| theme::is_live_status(&r.status))
            .count();
        let spend: f64 = scoped.iter().map(|r| r.cost_usd).sum();
        let tokens: i64 = scoped.iter().map(|r| r.tokens_in + r.tokens_out).sum();
        let gates = app.pending_gate_count();
        let w = (ui.available_width() - 3.0 * GAP) / 4.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            kpi(
                ui,
                w,
                "Live runs",
                fx::tween(&ctx, Id::new("kpi_live"), live as f32, 0.8),
                |v| format!("{:.0}", v),
                theme::text_primary(),
            );
            kpi(
                ui,
                w,
                "Pending gates",
                fx::tween(&ctx, Id::new("kpi_gates"), gates as f32, 0.8),
                |v| format!("{:.0}", v),
                theme::text_secondary(),
            );
            kpi(
                ui,
                w,
                "Spend",
                fx::tween(&ctx, Id::new("kpi_spend"), spend as f32, 1.0),
                |v| format!("${v:.2}"),
                theme::text_muted(),
            );
            kpi(
                ui,
                w,
                "Tokens",
                fx::tween(&ctx, Id::new("kpi_tokens"), tokens as f32, 1.0),
                |v| theme::format_compact_int(v as i64),
                theme::border_control(),
            );
        });

        if !app.factories.is_empty() {
            ui.add_space(14.0);
            divider(ui);
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::muted("Factories"));
                ui.add_space(6.0);
                let names: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
                for name in names {
                    let selected = app.selected_factory_name.as_deref() == Some(name.as_str());
                    if chip(ui, Some(&name), &name, selected) {
                        app.selected_factory_name = if selected { None } else { Some(name) };
                    }
                }
            });
        }
    });
}

fn kpi(
    ui: &mut Ui,
    width: f32,
    label: &str,
    value: f32,
    fmt: impl Fn(f32) -> String,
    color: Color32,
) {
    ui.allocate_ui_with_layout(Vec2::new(width, 52.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(6.0, 14.0), Sense::hover());
            ui.painter()
                .rect_filled(rect.shrink2(Vec2::new(0.0, 2.0)), 2, color);
            ui.label(theme::caption(label));
        });
        ui.label(
            RichText::new(fmt(value))
                .size(22.0)
                .color(theme::text_primary()),
        );
    });
}

fn live_run_cards(ui: &mut Ui, app: &mut LocalFactoryApp, runs: &[RunRecord]) {
    let mut cards: Vec<&RunRecord> = runs
        .iter()
        .filter(|r| theme::is_live_status(&r.status))
        .collect();
    if cards.is_empty() {
        cards = runs.iter().take(3).collect();
    }
    if cards.is_empty() {
        empty_state(
            ui,
            "No runs yet",
            "Register a factory, then launch a run to see it here.",
        );
        return;
    }

    let avail = ui.available_width();
    let cols = ((avail + GAP) / 290.0).floor().clamp(1.0, 4.0) as usize;
    let card_w = (avail - GAP * (cols as f32 - 1.0)) / cols as f32;
    let mut clicked: Option<String> = None;

    for row in cards.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for run in row {
                if run_card(ui, app, run, card_w) {
                    clicked = Some(run.id.clone());
                }
            }
        });
        ui.add_space(GAP);
    }
    if let Some(id) = clicked {
        app.selected_run_id = Some(id);
        app.blueprint_stage = None;
        app.selected_tab = NavTab::Blueprint;
    }
}

fn run_card(ui: &mut Ui, app: &LocalFactoryApp, run: &RunRecord, width: f32) -> bool {
    let ctx = ui.ctx().clone();
    let color = theme::series_color(&run.factory_name);
    let history = factory_history(app, &run.factory_name);
    let marker = history.iter().position(|(id, _)| id == &run.id);
    let values: Vec<f32> = history.iter().map(|(_, v)| *v).collect();
    let stages = stage_names(app, &run.factory_name);
    let entered = entered_stages(app, &run.id);

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 236.0), Sense::click());
    let hover = fx::tween(
        &ctx,
        resp.id.with("hover"),
        if resp.hovered() { 1.0 } else { 0.0 },
        0.2,
    );
    let painter = ui.painter_at(rect.expand(16.0));
    let lift = hover * 3.0;
    let card = rect.translate(Vec2::new(0.0, -lift));

    if theme::is_live_status(&run.status) {
        let p = fx::pulse(&ctx, 2.4);
        fx::glow(
            &painter,
            card,
            theme::RADIUS_CARD,
            theme::status_color(&run.status),
            0.25 + 0.35 * p,
        );
    }
    painter.rect_filled(
        card,
        theme::RADIUS_CARD,
        theme::lerp_color(theme::bg_card(), theme::bg_card_hover(), hover),
    );
    painter.rect_stroke(
        card,
        theme::RADIUS_CARD,
        Stroke::new(
            1.0_f32,
            theme::lerp_color(theme::border_subtle(), theme::alpha(color, 120), hover),
        ),
        egui::StrokeKind::Inside,
    );

    let inner = card.shrink(16.0);
    avatar(
        &painter,
        Pos2::new(inner.left() + 11.0, inner.top() + 11.0),
        11.0,
        &run.factory_name,
    );
    painter.text(
        Pos2::new(inner.left() + 30.0, inner.top() + 11.0),
        Align2::LEFT_CENTER,
        fit_text(
            ui,
            &run.task,
            &FontId::proportional(13.5),
            inner.width() - 110.0,
        ),
        FontId::proportional(13.5),
        theme::text_primary(),
    );
    let status_color = theme::status_color(&run.status);
    let status_pos = Pos2::new(inner.right(), inner.top() + 11.0);
    let status_rect = painter.text(
        status_pos,
        Align2::RIGHT_CENTER,
        tr(&run.status),
        FontId::proportional(12.0),
        status_color,
    );
    fx::status_dot(
        &ctx,
        &painter,
        Pos2::new(status_rect.left() - 10.0, status_pos.y),
        status_color,
        theme::is_live_status(&run.status),
    );

    painter.text(
        Pos2::new(inner.left(), inner.top() + 44.0),
        Align2::LEFT_CENTER,
        tr("Stage"),
        FontId::proportional(12.0),
        theme::text_muted(),
    );
    painter.text(
        Pos2::new(inner.left(), inner.top() + 70.0),
        Align2::LEFT_CENTER,
        run.current_stage.as_deref().unwrap_or(tr("not started")),
        FontId::proportional(22.0),
        theme::text_primary(),
    );
    let score_text = match run_ratio(app, &run.id) {
        Some(r) => (
            format!("{:.0} / 100", r * 100.0),
            theme::score_color(r as f64, 1.0),
        ),
        None => (theme::format_cost(run.cost_usd), theme::text_secondary()),
    };
    painter.text(
        Pos2::new(inner.right(), inner.top() + 70.0),
        Align2::RIGHT_CENTER,
        score_text.0,
        FontId::proportional(13.0),
        score_text.1,
    );

    let chart = Rect::from_min_max(
        Pos2::new(card.left(), inner.top() + 92.0),
        Pos2::new(card.right(), card.bottom() - 34.0),
    );
    if values.is_empty() {
        painter.text(
            chart.center(),
            Align2::CENTER_CENTER,
            tr("no scores yet"),
            FontId::proportional(11.5),
            theme::text_muted(),
        );
    } else {
        let progress = fx::reveal(&ctx, Id::new(("card_chart", &run.id, values.len())), 1.1);
        fx::area_chart(&painter, chart, &values, color, progress, marker);
    }

    stage_progress(
        &ctx,
        &painter,
        Rect::from_min_max(
            Pos2::new(inner.left(), card.bottom() - 22.0),
            Pos2::new(inner.right(), card.bottom() - 16.0),
        ),
        &stages,
        &entered,
        run,
    );

    if resp.has_focus() {
        painter.rect_stroke(
            card,
            theme::RADIUS_CARD,
            Stroke::new(2.0_f32, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    resp.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            true,
            format!("{}, {}", run.task, run.status),
        )
    });
    resp.on_hover_text(format!("{}\n{}", run.task, short_id(&run.id)))
        .clicked()
}

fn stage_progress(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    stages: &[String],
    entered: &HashSet<String>,
    run: &RunRecord,
) {
    if stages.is_empty() {
        return;
    }
    let gap = 4.0;
    let w = (rect.width() - gap * (stages.len() as f32 - 1.0)) / stages.len() as f32;
    let done_run = run.status == "done";
    for (i, stage) in stages.iter().enumerate() {
        let seg = Rect::from_min_size(
            Pos2::new(rect.left() + i as f32 * (w + gap), rect.top()),
            Vec2::new(w, rect.height()),
        );
        let is_current = run.current_stage.as_deref() == Some(stage.as_str()) && !done_run;
        let color = if is_current {
            let p = fx::pulse(ctx, 1.4);
            theme::lerp_color(theme::alpha(theme::accent(), 120), theme::accent(), p)
        } else if entered.contains(stage) || done_run {
            theme::emerald()
        } else {
            theme::bg_elevated()
        };
        painter.rect_filled(seg, theme::RADIUS_CONTROL, color);
    }
}

fn recent_runs_table(ui: &mut Ui, app: &mut LocalFactoryApp, runs: &[RunRecord]) {
    let rows: Vec<&RunRecord> = runs
        .iter()
        .filter(|r| app.run_filter.is_none_or(|f| r.status == f))
        .collect();
    let mut open: Option<(String, NavTab)> = None;

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(theme::card_title("Recent runs"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                segmented(ui, &mut app.run_filter);
            });
        });
        ui.add_space(10.0);

        let cols = [0.30, 0.13, 0.14, 0.11, 0.14, 0.08, 0.10];
        let headers = [
            "Run", "Factory", "Stage", "Status", "Score", "Cost", "Started",
        ];
        let width = ui.available_width();
        let (head, _) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::hover());
        let mut x = head.left();
        for (h, c) in headers.iter().zip(cols) {
            ui.painter().text(
                Pos2::new(x + 6.0, head.center().y),
                Align2::LEFT_CENTER,
                tr(h),
                FontId::proportional(12.0),
                theme::text_muted(),
            );
            x += width * c;
        }
        ui.painter().line_segment(
            [head.left_bottom(), head.right_bottom()],
            Stroke::new(1.0_f32, theme::border_subtle()),
        );

        if rows.is_empty() {
            ui.add_space(18.0);
            ui.vertical_centered(|ui| ui.label(theme::caption("No run matches this filter.")));
            ui.add_space(10.0);
            return;
        }

        for run in rows.iter().take(25) {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::click());
            let hover = fx::tween(
                ui.ctx(),
                resp.id.with("hover"),
                if resp.hovered() { 1.0 } else { 0.0 },
                0.15,
            );
            let painter = ui.painter();
            if hover > 0.01 {
                painter.rect_filled(
                    rect,
                    theme::RADIUS_CONTROL,
                    theme::alpha(theme::bg_elevated(), (hover * 200.0) as u8),
                );
            }
            let y = rect.center().y;
            let mut x = rect.left();
            let col = |i: usize| width * cols[i];

            avatar(painter, Pos2::new(x + 20.0, y), 13.0, &run.factory_name);
            painter.text(
                Pos2::new(x + 42.0, y - 8.0),
                Align2::LEFT_CENTER,
                fit_text(ui, &run.task, &FontId::proportional(13.0), col(0) - 50.0),
                FontId::proportional(13.0),
                theme::text_primary(),
            );
            painter.text(
                Pos2::new(x + 42.0, y + 9.0),
                Align2::LEFT_CENTER,
                format!("#{} · {}", short_id(&run.id), run.mode),
                FontId::proportional(11.0),
                theme::text_muted(),
            );
            x += col(0);
            painter.text(
                Pos2::new(x + 6.0, y),
                Align2::LEFT_CENTER,
                &run.factory_name,
                FontId::proportional(12.5),
                theme::text_secondary(),
            );
            x += col(1);
            painter.text(
                Pos2::new(x + 6.0, y),
                Align2::LEFT_CENTER,
                truncate(run.current_stage.as_deref().unwrap_or("-"), 16),
                FontId::proportional(12.5),
                theme::text_primary(),
            );
            x += col(2);
            let sc = theme::status_color(&run.status);
            fx::status_dot(
                ui.ctx(),
                painter,
                Pos2::new(x + 10.0, y),
                sc,
                theme::is_live_status(&run.status),
            );
            painter.text(
                Pos2::new(x + 20.0, y),
                Align2::LEFT_CENTER,
                tr(&run.status),
                FontId::proportional(12.5),
                sc,
            );
            x += col(3);
            match run_ratio(app, &run.id) {
                Some(r) => {
                    let shown = fx::tween(ui.ctx(), Id::new(("row_score", &run.id)), r, 0.9);
                    fx::bar(
                        painter,
                        Rect::from_min_size(
                            Pos2::new(x + 6.0, y - 3.0),
                            Vec2::new(col(4) - 52.0, 6.0),
                        ),
                        shown,
                        theme::score_color(r as f64, 1.0),
                    );
                    painter.text(
                        Pos2::new(x + col(4) - 8.0, y),
                        Align2::RIGHT_CENTER,
                        format!("{:.0}", r * 100.0),
                        FontId::proportional(12.5),
                        theme::text_primary(),
                    );
                }
                None => {
                    painter.text(
                        Pos2::new(x + 6.0, y),
                        Align2::LEFT_CENTER,
                        "-",
                        FontId::proportional(12.5),
                        theme::text_muted(),
                    );
                }
            }
            x += col(4);
            painter.text(
                Pos2::new(x + 6.0, y),
                Align2::LEFT_CENTER,
                theme::format_cost(run.cost_usd),
                FontId::proportional(12.5),
                theme::text_secondary(),
            );
            x += col(5);
            painter.text(
                Pos2::new(x + 6.0, y),
                Align2::LEFT_CENTER,
                theme::time_ago(&run.started_at),
                FontId::proportional(12.0),
                theme::text_muted(),
            );

            if resp.clicked() {
                let tab = if app.terminal_manager.get(&run.id).is_some() {
                    NavTab::Terminal
                } else {
                    NavTab::Blueprint
                };
                open = Some((run.id.clone(), tab));
            }
        }
    });

    if let Some((id, tab)) = open {
        if tab == NavTab::Terminal {
            app.active_terminal_run_id = Some(id.clone());
        }
        app.selected_run_id = Some(id);
        app.blueprint_stage = None;
        app.selected_tab = tab;
    }
}

fn segmented(ui: &mut Ui, value: &mut Option<&'static str>) {
    Frame::new()
        .fill(theme::bg_elevated())
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (label, f) in RUN_FILTERS.iter().rev() {
                let selected = *value == *f;
                let text = RichText::new(tr(label)).size(12.0).color(if selected {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                });
                let btn = egui::Button::new(text)
                    .fill(if selected {
                        theme::bg_card_hover()
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if selected {
                        Stroke::new(1.0_f32, theme::border())
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(0.0, 26.0));
                if ui.add(btn).clicked() {
                    *value = *f;
                }
            }
        });
}

fn pending_gates_card(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let pending: Vec<GateRecord> = app
        .filtered_gates()
        .into_iter()
        .filter(|g| g.decision.is_none())
        .cloned()
        .collect();
    let mut approve: Option<String> = None;
    let mut review = false;

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(theme::card_title("Pending gates"));
            if !pending.is_empty() {
                theme::badge_pill(
                    ui,
                    &pending.len().to_string(),
                    theme::amber(),
                    theme::alpha(theme::amber(), 36),
                );
            }
        });
        ui.add_space(10.0);
        if pending.is_empty() {
            ui.horizontal(|ui| {
                icon(ui, "check", 14.0, theme::status_done());
                ui.label(theme::caption("Nothing is waiting on you."));
            });
            return;
        }
        let p = fx::pulse(ui.ctx(), 2.0);
        for gate in pending.iter().take(4) {
            Frame::new()
                .fill(theme::lerp_color(theme::bg_card(), theme::amber(), 0.06))
                .stroke(Stroke::new(
                    1.0_f32,
                    theme::alpha(theme::amber(), (70.0 + 90.0 * p) as u8),
                ))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        diamond_icon(ui, theme::amber());
                        ui.label(
                            RichText::new(format!("{} · {}", gate.stage, gate.gate)).size(13.0),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(theme::muted(&theme::time_ago(&gate.requested_at)));
                        });
                    });
                    ui.label(theme::muted(&format!(
                        "{} · {}",
                        gate.factory_name,
                        truncate(&gate.task, 40)
                    )));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(theme::tinted_button("✔ Approve", theme::emerald()))
                            .clicked()
                        {
                            approve = Some(gate.id.clone());
                        }
                        if ui.add(theme::ghost_button("Review")).clicked() {
                            review = true;
                        }
                    });
                });
            ui.add_space(8.0);
        }
    });

    if let Some(id) = approve {
        app.resolve_gate(id, "approved", None);
    }
    if review {
        app.selected_tab = NavTab::Gates;
    }
}

fn top_factories_card(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let mut select: Option<String> = None;
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(theme::card_title("Factories"));
        ui.label(theme::muted("Score trend over runs"));
        ui.add_space(8.0);
        if app.factories.is_empty() {
            ui.label(theme::caption("No factory registered."));
            return;
        }
        for f in &app.factories {
            let history: Vec<f32> = factory_history(app, &f.name)
                .into_iter()
                .map(|(_, v)| v)
                .collect();
            let runs = app.runs.iter().filter(|r| r.factory_name == f.name).count();
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
            let hover = fx::tween(
                ui.ctx(),
                resp.id.with("hover"),
                if resp.hovered() { 1.0 } else { 0.0 },
                0.15,
            );
            let painter = ui.painter();
            if hover > 0.01 {
                painter.rect_filled(
                    rect,
                    theme::RADIUS_CONTROL,
                    theme::alpha(theme::bg_elevated(), (hover * 200.0) as u8),
                );
            }
            avatar(
                painter,
                Pos2::new(rect.left() + 20.0, rect.center().y),
                14.0,
                &f.name,
            );
            painter.text(
                Pos2::new(rect.left() + 44.0, rect.center().y - 8.0),
                Align2::LEFT_CENTER,
                &f.name,
                FontId::proportional(13.5),
                theme::text_primary(),
            );
            painter.text(
                Pos2::new(rect.left() + 44.0, rect.center().y + 9.0),
                Align2::LEFT_CENTER,
                format!("{runs} run{}", if runs == 1 { "" } else { "s" }),
                FontId::proportional(11.0),
                theme::text_muted(),
            );
            let spark = Rect::from_min_size(
                Pos2::new(rect.right() - 140.0, rect.top() + 10.0),
                Vec2::new(70.0, 32.0),
            );
            if !history.is_empty() {
                let progress =
                    fx::reveal(ui.ctx(), Id::new(("spark", &f.name, history.len())), 1.0);
                fx::area_chart(
                    painter,
                    spark,
                    &history,
                    theme::series_color(&f.name),
                    progress,
                    None,
                );
            }
            let avg = mean(&history);
            painter.text(
                Pos2::new(rect.right() - 10.0, rect.center().y),
                Align2::RIGHT_CENTER,
                avg.map(|a| format!("{:.0}", a * 100.0))
                    .unwrap_or_else(|| "--".into()),
                FontId::proportional(14.0),
                avg.map(|a| theme::score_color(a as f64, 1.0))
                    .unwrap_or(theme::text_muted()),
            );
            if resp.clicked() {
                select = Some(f.name.clone());
            }
        }
    });
    if let Some(name) = select {
        app.new_run_factory = name.clone();
        app.selected_factory_name = Some(name);
    }
}

// Sessions (embedded terminals)

fn render_sessions_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    page_title(ui, "Sessions", "Interactive Claude Code terminals");
    let pty_ids = app.terminal_manager.ids();
    if pty_ids.is_empty() {
        empty_state(
            ui,
            "No active session",
            "Launch an interactive run to drive Claude Code from here.",
        );
        ui.vertical_centered(|ui| {
            if ui
                .add(theme::primary_button("+  New interactive run"))
                .clicked()
            {
                app.new_run_mode = RunMode::InteractivePty;
                open_new_run(app);
            }
        });
        return;
    }

    let active_id = match &app.active_terminal_run_id {
        Some(id) if pty_ids.contains(id) => id.clone(),
        _ => {
            app.active_terminal_run_id = Some(pty_ids[0].clone());
            pty_ids[0].clone()
        }
    };

    let mut switch_to = None;
    let mut close = None;
    ui.horizontal_wrapped(|ui| {
        for id in &pty_ids {
            let run = app.run_by_id(id).cloned();
            let alive = app
                .terminal_manager
                .get(id)
                .map(|s| s.is_alive())
                .unwrap_or(false);
            let status = run.as_ref().map(|r| r.status.clone()).unwrap_or_default();
            let color = if status == "blocked" {
                theme::amber()
            } else if alive {
                theme::emerald()
            } else {
                theme::status_idle()
            };
            let active = id == &active_id;
            Frame::new()
                .fill(if active {
                    theme::bg_elevated()
                } else {
                    theme::bg_card()
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if active {
                        theme::border()
                    } else {
                        theme::border_subtle()
                    },
                ))
                .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                        fx::status_dot(ui.ctx(), ui.painter(), rect.center(), color, alive);
                        let title = match &run {
                            Some(r) => format!("{} · {}", r.factory_name, truncate(&r.task, 28)),
                            None => format!("session #{}", short_id(id)),
                        };
                        if ui
                            .add(egui::Button::new(RichText::new(title).size(12.5)).frame(false))
                            .clicked()
                        {
                            switch_to = Some(id.clone());
                        }
                        if ui
                            .add(egui::Button::new(theme::muted("✕")).frame(false))
                            .clicked()
                        {
                            close = Some(id.clone());
                        }
                    });
                });
        }
    });

    if let Some(id) = switch_to {
        app.active_terminal_run_id = Some(id.clone());
        app.selected_run_id = Some(id);
    }
    if let Some(id) = close {
        app.close_pty_session(&id, true);
        return;
    }

    ui.add_space(10.0);
    let run = app.run_by_id(&active_id).cloned();
    let mut kill = false;
    let mut review = false;
    if let Some(r) = &run {
        theme::card_frame()
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::status_pill(ui, &r.status);
                    theme::metric_badge(
                        ui,
                        "Stage",
                        r.current_stage.as_deref().unwrap_or("-"),
                        Some(theme::accent()),
                    );
                    theme::metric_badge(ui, "Cost", &theme::format_cost(r.cost_usd), None);
                    theme::metric_badge(
                        ui,
                        "Tokens",
                        &theme::format_tokens(r.tokens_in, r.tokens_out),
                        None,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(theme::tinted_button("Kill", theme::rose()))
                            .clicked()
                        {
                            kill = true;
                        }
                        if r.status == "blocked"
                            && ui
                                .add(theme::tinted_button("Review gate", theme::amber()))
                                .clicked()
                        {
                            review = true;
                        }
                    });
                });
                stage_progress(
                    ui.ctx(),
                    ui.painter(),
                    Rect::from_min_size(
                        Pos2::new(ui.min_rect().left(), ui.min_rect().bottom() + 6.0),
                        Vec2::new(ui.available_width(), 4.0),
                    ),
                    &stage_names(app, &r.factory_name),
                    &entered_stages(app, &r.id),
                    r,
                );
                ui.add_space(10.0);
            });
    }
    if kill {
        app.close_pty_session(&active_id, true);
        app.set_status(trf("Killed session {}", &[&short_id(&active_id)]), false);
        return;
    }
    if review {
        app.selected_tab = NavTab::Gates;
        return;
    }
    ui.add_space(10.0);
    ui.label(theme::muted(terminal_widget::RELEASE_FOCUS_HINT));
    if let Some(session) = app.terminal_manager.get(&active_id) {
        terminal_widget::render_terminal(ui, session, true);
    }
}

// Blueprint

struct NodeLayout {
    rects: HashMap<String, Rect>,
    start: Pos2,
    end: Pos2,
}

fn render_blueprint_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    ui.horizontal(|ui| {
        page_title(ui, "Blueprint", "How work flows through the factory");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            run_selector(ui, app, "bp_run")
        });
    });
    ui.add_space(6.0);

    let run = app
        .selected_run_id
        .as_deref()
        .and_then(|id| app.run_by_id(id))
        .cloned();
    let factory_name = run
        .as_ref()
        .map(|r| r.factory_name.clone())
        .or_else(|| app.active_factory_record().map(|f| f.name.clone()));
    let Some(factory_name) = factory_name else {
        empty_state(ui, "No factory", "Register a factory to see its blueprint.");
        return;
    };
    let Some(factory) = app.load_factory_on_demand(&factory_name).cloned() else {
        empty_state(
            ui,
            "Factory not loaded",
            &trf("Could not load '{}'.", &[&factory_name]),
        );
        return;
    };
    let names = factory.blueprint_names();
    let run_bp = run.as_ref().map(|r| {
        r.blueprint
            .clone()
            .unwrap_or_else(|| DEFAULT_BLUEPRINT.to_string())
    });
    let shown = app
        .blueprint_view
        .as_ref()
        .filter(|(rid, n)| *rid == app.selected_run_id && names.contains(n))
        .map(|(_, n)| n.clone())
        .or_else(|| run_bp.clone())
        .or_else(|| names.first().cloned());
    if names.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::muted("Blueprint"));
            for n in &names {
                let label = if run_bp.as_ref() == Some(n) {
                    format!("{n}  •")
                } else {
                    n.clone()
                };
                if chip(ui, None, &label, shown.as_ref() == Some(n)) {
                    app.blueprint_view = Some((app.selected_run_id.clone(), n.clone()));
                }
            }
        });
        ui.add_space(6.0);
    }
    let run = run.filter(|_| run_bp == shown);
    let Some(bp) = factory.blueprint_named(shown.as_deref()).cloned() else {
        empty_state(
            ui,
            "No blueprint",
            &trf("'{}' does not define a blueprint.", &[&factory_name]),
        );
        return;
    };

    let stages: Vec<StageConfig> = flow_order(&bp).into_iter().cloned().collect();
    let entered = run
        .as_ref()
        .map(|r| entered_stages(app, &r.id))
        .unwrap_or_default();
    let pending_gate_stages: HashSet<String> = run
        .as_ref()
        .map(|r| {
            app.gates
                .iter()
                .filter(|g| g.run_id == r.id && g.decision.is_none())
                .map(|g| g.stage.clone())
                .collect()
        })
        .unwrap_or_default();
    let current = run
        .as_ref()
        .filter(|r| r.status != "done")
        .and_then(|r| r.current_stage.clone());
    let run_done = run.as_ref().is_some_and(|r| r.status == "done");

    if app
        .blueprint_stage
        .as_ref()
        .is_none_or(|s| !bp.stages.contains_key(s))
    {
        app.blueprint_stage = current
            .clone()
            .or_else(|| stages.first().map(|s| s.name.clone()));
    }

    let mut clicked_stage: Option<String> = None;
    theme::card_frame()
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            legend(ui, &factory_name, run.as_ref());
            divider(ui);
            let key = format!(
                "{factory_name}/{}",
                shown.as_deref().unwrap_or(DEFAULT_BLUEPRINT)
            );
            let mut scene_rect = app.bp_scene.get(&key).copied().unwrap_or(Rect::ZERO);
            Frame::new()
                .inner_margin(Margin::symmetric(18, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::caption(
                            "Drag to pan, Ctrl+scroll to zoom, drag a node to move it.",
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(compact_button(tr("Reset layout"))).clicked() {
                                app.bp_node_offsets.remove(&key);
                                scene_rect = Rect::ZERO;
                            }
                            if ui.add(compact_button(tr("Fit"))).clicked() {
                                scene_rect = Rect::ZERO;
                            }
                            for (label, factor) in [("+", 0.8), ("−", 1.25)] {
                                if ui.add(compact_button(label)).clicked()
                                    && scene_rect != Rect::ZERO
                                {
                                    scene_rect = Rect::from_center_size(
                                        scene_rect.center(),
                                        scene_rect.size() * factor,
                                    );
                                }
                            }
                        });
                    });
                });
            divider(ui);
            let offsets = app.bp_node_offsets.get(&key).cloned().unwrap_or_default();
            let mut dragged: Vec<(String, Vec2)> = Vec::new();
            ui.allocate_ui(Vec2::new(ui.available_width(), 380.0), |ui| {
                egui::Scene::new()
                    .zoom_range(0.2..=2.0)
                    .show(ui, &mut scene_rect, |ui| {
                        let node = Vec2::new(176.0, 96.0);
                        let gap = 96.0;
                        let n = stages.len().max(1) as f32;
                        let canvas = Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(150.0 + n * (node.x + gap), 360.0),
                        );
                        let painter = ui.painter().clone();
                        dotted_grid(&painter, ui.clip_rect());

                        let mut layout = layout_nodes(canvas, &stages, node, gap);
                        for (name, off) in &offsets {
                            if let Some(r) = layout.rects.get_mut(name) {
                                *r = r.translate(*off);
                            }
                        }
                        let bounds = layout
                            .rects
                            .values()
                            .fold(Rect::from_two_pos(layout.start, layout.end), |acc, r| {
                                acc.union(*r)
                            })
                            .expand(40.0);
                        ui.allocate_rect(bounds, Sense::hover());
                        draw_edges(
                            ui.ctx(),
                            &painter,
                            &bp,
                            &stages,
                            &layout,
                            &entered,
                            current.as_deref(),
                            run_done,
                        );
                        for (i, stage) in stages.iter().enumerate() {
                            let rect = layout.rects[&stage.name];
                            let state = NodeState {
                                current: current.as_deref() == Some(stage.name.as_str()),
                                done: run_done
                                    || (entered.contains(&stage.name)
                                        && current.as_deref() != Some(stage.name.as_str())),
                                selected: app.blueprint_stage.as_deref()
                                    == Some(stage.name.as_str()),
                                gate_pending: pending_gate_stages.contains(&stage.name),
                            };
                            let resp = ui.interact(
                                rect,
                                Id::new(("bp_node", &stage.name)),
                                Sense::click_and_drag(),
                            );
                            if resp.dragged() {
                                dragged.push((stage.name.clone(), resp.drag_delta()));
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            }
                            draw_node(
                                ui.ctx(),
                                &painter,
                                rect,
                                stage,
                                &bp,
                                i,
                                &state,
                                resp.hovered(),
                            );
                            if resp.has_focus() {
                                painter.rect_stroke(
                                    rect,
                                    theme::RADIUS_CARD,
                                    Stroke::new(2.0_f32, theme::accent()),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            resp.widget_info(|| {
                                WidgetInfo::selected(
                                    WidgetType::SelectableLabel,
                                    true,
                                    state.selected,
                                    stage.display_name.as_deref().unwrap_or(&stage.name),
                                )
                            });
                            if resp.clicked() {
                                clicked_stage = Some(stage.name.clone());
                            }
                        }
                    });
            });
            app.bp_scene.insert(key.clone(), scene_rect);
            if !dragged.is_empty() {
                let entry = app.bp_node_offsets.entry(key).or_default();
                for (name, delta) in dragged {
                    *entry.entry(name).or_default() += delta;
                }
            }
        });
    if let Some(s) = clicked_stage {
        app.blueprint_stage = Some(s);
    }

    ui.add_space(GAP);
    if let Some(stage) = app
        .blueprint_stage
        .as_ref()
        .and_then(|s| bp.stages.get(s))
        .cloned()
    {
        let edit = ScrollArea::vertical()
            .id_salt("bp_details")
            .auto_shrink([false; 2])
            .show(ui, |ui| stage_details(ui, &stage, &bp, &factory))
            .inner;
        if let Some(model) = edit.model {
            let key = match shown.as_deref() {
                None | Some(DEFAULT_BLUEPRINT) => "blueprint".to_string(),
                Some(n) => format!("x-blueprints.{n}"),
            };
            app.set_stage_model(
                &factory_name,
                &format!("{key}.stages.{}", stage.name),
                &stage,
                &model,
            );
        }
        if edit.open {
            let rel = stage
                .prompt_file
                .clone()
                .unwrap_or_else(|| stage.source_file.clone());
            app.selected_factory_name = Some(factory_name.clone());
            app.selected_tab = NavTab::Editor;
            app.editor_sync_root(&factory.root);
            app.editor_open(factory.root.join(rel));
        }
    }
}

fn legend(ui: &mut Ui, factory: &str, run: Option<&RunRecord>) {
    Frame::new()
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                avatar(ui.painter(), rect.center(), 11.0, factory);
                ui.label(RichText::new(factory).size(14.0));
                if let Some(r) = run {
                    ui.label(theme::muted(&format!("· {}", truncate(&r.task, 60))));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (label, color) in [
                        ("pending", theme::status_idle()),
                        ("gate", theme::amber()),
                        ("done", theme::emerald()),
                        ("active", theme::accent()),
                    ] {
                        ui.label(theme::muted(label));
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 4.0, color);
                        ui.add_space(6.0);
                    }
                });
            });
        });
}

/// Dots are anchored to the scene origin so they pan with the content; the step doubles
/// when zoomed far out to keep the dot count bounded.
fn dotted_grid(painter: &egui::Painter, rect: Rect) {
    let mut step = 22.0;
    while (rect.width() / step) * (rect.height() / step) > 12_000.0 {
        step *= 2.0;
    }
    let mut y = (rect.top() / step).ceil() * step;
    while y < rect.bottom() {
        let mut x = (rect.left() / step).ceil() * step;
        while x < rect.right() {
            painter.circle_filled(
                Pos2::new(x, y),
                0.9,
                theme::alpha(theme::text_primary(), 14),
            );
            x += step;
        }
        y += step;
    }
}

fn layout_nodes(canvas: Rect, stages: &[StageConfig], node: Vec2, gap: f32) -> NodeLayout {
    let cy = canvas.top() + 160.0;
    let start = Pos2::new(canvas.left() + 36.0, cy);
    let mut rects = HashMap::new();
    let mut x = start.x + 46.0;
    for s in stages {
        rects.insert(
            s.name.clone(),
            Rect::from_min_size(Pos2::new(x, cy - node.y / 2.0), node),
        );
        x += node.x + gap;
    }
    let end = Pos2::new(x - gap + 46.0, cy);
    NodeLayout { rects, start, end }
}

#[allow(clippy::too_many_arguments)]
fn draw_edges(
    ctx: &egui::Context,
    painter: &egui::Painter,
    bp: &BlueprintConfig,
    stages: &[StageConfig],
    layout: &NodeLayout,
    entered: &HashSet<String>,
    current: Option<&str>,
    run_done: bool,
) {
    let t = fx::time(ctx);
    let index: HashMap<&str, usize> = stages
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.as_str(), i))
        .collect();
    let reached = |s: &str| entered.contains(s) || current == Some(s);

    painter.circle_filled(layout.start, 9.0, theme::bg_elevated());
    painter.circle_stroke(layout.start, 9.0, Stroke::new(1.5_f32, theme::text_muted()));
    painter.text(
        layout.start + Vec2::new(0.0, 22.0),
        Align2::CENTER_CENTER,
        tr("start"),
        FontId::proportional(11.0),
        theme::text_muted(),
    );
    let end_color = if run_done {
        theme::emerald()
    } else {
        theme::text_muted()
    };
    painter.circle_filled(layout.end, 9.0, theme::bg_elevated());
    painter.circle_stroke(layout.end, 9.0, Stroke::new(1.5_f32, end_color));
    painter.circle_filled(layout.end, 4.0, end_color);
    painter.text(
        layout.end + Vec2::new(0.0, 22.0),
        Align2::CENTER_CENTER,
        tr("end"),
        FontId::proportional(11.0),
        theme::text_muted(),
    );

    if let Some(first) = bp.start.as_deref().and_then(|s| layout.rects.get(s)) {
        let from = layout.start + Vec2::new(10.0, 0.0);
        let to = first.left_center();
        let active = current == bp.start.as_deref() && !run_done;
        let traversed = bp.start.as_deref().is_some_and(reached) || run_done;
        let color = if active || traversed {
            theme::accent()
        } else {
            theme::border()
        };
        fx::edge(painter, straight(from, to), color, 1.6, active.then_some(t));
    }

    for (i, stage) in stages.iter().enumerate() {
        let from_rect = layout.rects[&stage.name];
        for tr in &stage.transitions {
            let target_idx = index.get(tr.stage.as_str()).copied();
            let to_rect = target_idx.map(|j| layout.rects[&stages[j].name]);
            let into_current = current == Some(tr.stage.as_str())
                && reached(&stage.name)
                && tr.stage != stage.name;
            let traversed = reached(&stage.name)
                && (tr.stage == "end" && run_done
                    || target_idx.is_some_and(|_| entered.contains(&tr.stage)));
            let color = if into_current || traversed {
                theme::accent()
            } else {
                theme::alpha(theme::text_muted(), 120)
            };
            let flow = into_current.then_some(t);

            let points = match (target_idx, to_rect) {
                (Some(j), Some(to)) if j == i + 1 => {
                    straight(from_rect.right_center(), to.left_center())
                }
                (Some(j), Some(to)) if j > i => arc(
                    from_rect.center_top(),
                    to.center_top(),
                    -60.0 - 14.0 * (j - i) as f32,
                ),
                (Some(j), Some(_)) if j == i => {
                    let b = from_rect.center_bottom();
                    [
                        b + Vec2::new(-26.0, 0.0),
                        b + Vec2::new(-46.0, 64.0),
                        b + Vec2::new(46.0, 64.0),
                        b + Vec2::new(26.0, 2.0),
                    ]
                }
                (Some(j), Some(to)) => arc(
                    from_rect.center_bottom() + Vec2::new(-14.0, 0.0),
                    to.center_bottom() + Vec2::new(14.0, 2.0),
                    54.0 + 16.0 * (i - j) as f32,
                ),
                _ if i + 1 == stages.len() => {
                    straight(from_rect.right_center(), layout.end - Vec2::new(10.0, 0.0))
                }
                _ => arc(
                    from_rect.center_top(),
                    layout.end - Vec2::new(0.0, 10.0),
                    -70.0,
                ),
            };
            fx::edge(painter, points, color, 1.6, flow);
        }
    }
}

/// Stages in flow order: reverse DFS post-order from the start stage, so loops and early exits
/// do not pull later stages forward. Unreachable stages are appended.
fn flow_order(bp: &BlueprintConfig) -> Vec<&StageConfig> {
    fn visit<'a>(
        bp: &'a BlueprintConfig,
        name: &str,
        seen: &mut HashSet<String>,
        out: &mut Vec<&'a StageConfig>,
    ) {
        let Some(stage) = bp.stages.get(name) else {
            return;
        };
        if !seen.insert(name.to_string()) {
            return;
        }
        for tr in stage.transitions.iter().rev() {
            visit(bp, &tr.stage, seen, out);
        }
        out.push(stage);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if let Some(start) = bp.start.as_deref() {
        visit(bp, start, &mut seen, &mut out);
    }
    out.reverse();
    let rest: Vec<&StageConfig> = ordered_blueprint_stages(bp)
        .into_iter()
        .filter(|s| !seen.contains(&s.name))
        .collect();
    out.extend(rest);
    out
}

fn straight(a: Pos2, b: Pos2) -> [Pos2; 4] {
    let dx = (b.x - a.x) * 0.45;
    [a, a + Vec2::new(dx, 0.0), b - Vec2::new(dx, 0.0), b]
}

fn arc(a: Pos2, b: Pos2, lift: f32) -> [Pos2; 4] {
    [a, a + Vec2::new(0.0, lift), b + Vec2::new(0.0, lift), b]
}

struct NodeState {
    current: bool,
    done: bool,
    selected: bool,
    gate_pending: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_node(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    stage: &StageConfig,
    bp: &BlueprintConfig,
    index: usize,
    state: &NodeState,
    hovered: bool,
) {
    let appear = fx::reveal(
        ctx,
        Id::new(("bp_node_in", &stage.name)),
        0.45 + 0.12 * index as f32,
    );
    let rect = rect.translate(Vec2::new(0.0, (1.0 - appear) * 14.0));
    let hover = fx::tween(
        ctx,
        Id::new(("bp_node_hover", &stage.name)),
        if hovered { 1.0 } else { 0.0 },
        0.18,
    );

    let accent = if state.current {
        theme::accent()
    } else if state.done {
        theme::emerald()
    } else {
        theme::border()
    };
    if state.gate_pending {
        fx::glow(
            painter,
            rect,
            14,
            theme::amber(),
            0.3 + 0.5 * fx::pulse(ctx, 1.2),
        );
    } else if state.current {
        fx::glow(
            painter,
            rect,
            14,
            theme::accent(),
            0.3 + 0.5 * fx::pulse(ctx, 1.8),
        );
    }
    let fill = if state.current {
        theme::lerp_color(theme::bg_card(), theme::accent(), 0.10)
    } else {
        theme::lerp_color(theme::bg_elevated(), theme::bg_card_hover(), hover)
    };
    painter.rect_filled(
        rect,
        theme::RADIUS_CARD,
        theme::alpha(fill, (255.0 * appear) as u8),
    );
    let border = if state.selected {
        theme::text_secondary()
    } else {
        accent
    };
    painter.rect_stroke(
        rect,
        theme::RADIUS_CARD,
        Stroke::new(
            if state.current || state.selected {
                1.5_f32
            } else {
                1.0_f32
            },
            border,
        ),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(14.0);
    painter.text(
        inner.left_top(),
        Align2::LEFT_TOP,
        format!("{:02}", index + 1),
        FontId::monospace(11.0),
        theme::text_muted(),
    );
    let badge_center = Pos2::new(inner.right() - 8.0, inner.top() + 7.0);
    if state.done {
        painter.circle_filled(badge_center, 9.0, theme::alpha(theme::emerald(), 40));
        painter.text(
            badge_center,
            Align2::CENTER_CENTER,
            "✔",
            FontId::proportional(11.0),
            theme::emerald(),
        );
    } else if state.current {
        fx::status_dot(ctx, painter, badge_center, theme::accent(), true);
    }
    painter.text(
        Pos2::new(inner.left(), inner.top() + 22.0),
        Align2::LEFT_TOP,
        truncate(stage.display_name.as_deref().unwrap_or(&stage.name), 18),
        FontId::proportional(15.5),
        theme::text_primary(),
    );
    let worker = stage
        .worker
        .as_deref()
        .or(bp.worker.as_deref())
        .unwrap_or("-");
    painter.circle_stroke(
        Pos2::new(inner.left() + 4.0, inner.bottom() - 7.0),
        3.5,
        Stroke::new(1.2_f32, theme::text_muted()),
    );
    painter.text(
        Pos2::new(inner.left() + 13.0, inner.bottom()),
        Align2::LEFT_BOTTOM,
        worker,
        FontId::proportional(11.5),
        theme::text_secondary(),
    );
    if !stage.gates.is_empty() {
        let c = Pos2::new(inner.right() - 6.0, inner.bottom() - 6.0);
        diamond(painter, c, 6.0, theme::amber());
        if stage.gates.len() > 1 {
            painter.text(
                c - Vec2::new(12.0, 0.0),
                Align2::RIGHT_CENTER,
                stage.gates.len().to_string(),
                FontId::proportional(11.0),
                theme::amber(),
            );
        }
    }
}

struct StageEdit {
    open: bool,
    /// New `x-model`; empty removes it.
    model: Option<String>,
}

fn stage_details(
    ui: &mut Ui,
    stage: &StageConfig,
    bp: &BlueprintConfig,
    factory: &Factory,
) -> StageEdit {
    let mut edit = StageEdit {
        open: false,
        model: None,
    };
    let w = ui.available_width();
    let left = (w - GAP) * 0.58;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.allocate_ui_with_layout(Vec2::new(left, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(left);
            theme::section_card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::card_title(
                        stage.display_name.as_deref().unwrap_or(&stage.name),
                    ));
                    ui.label(theme::muted(&stage.name));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        edit.open = ui.add(theme::ghost_button("Edit")).clicked();
                    });
                });
                if let Some(d) = &stage.description {
                    ui.label(theme::caption(d));
                }
                ui.add_space(8.0);
                ui.label(theme::muted("Prompt"));
                theme::inset_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(stage.prompt.as_deref().unwrap_or(tr("(no prompt)")))
                            .font(FontId::monospace(13.0))
                            .color(theme::text_primary()),
                    );
                });
            });
        });
        ui.allocate_ui_with_layout(
            Vec2::new(w - left - GAP, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(w - left - GAP);
                theme::section_card(ui, None, |ui| {
                    let worker = stage.worker.as_deref().or(bp.worker.as_deref());
                    detail_row(ui, "Worker", worker.unwrap_or("-"));
                    ui.label(theme::muted("Model"));
                    let inherited = worker
                        .and_then(|w| factory.workers.get(w))
                        .and_then(|w| w.model.as_deref())
                        .or_else(|| {
                            factory
                                .worker_defaults
                                .as_ref()
                                .and_then(|d| d.model.as_deref())
                        })
                        .unwrap_or(tr("CLI default"))
                        .to_string();
                    let current = stage.model().unwrap_or("").to_string();
                    let inherit_label = trf("Inherited ({})", &[&inherited]);
                    ComboBox::from_id_salt(("stage_model", &stage.name))
                        .selected_text(if current.is_empty() {
                            inherit_label.clone()
                        } else {
                            current.clone()
                        })
                        .width(ui.available_width().min(260.0))
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(current.is_empty(), &inherit_label)
                                .clicked()
                                && !current.is_empty()
                            {
                                edit.model = Some(String::new());
                            }
                            for (id, label) in harness::CLAUDE_MODELS {
                                if ui.selectable_label(current == id, tr(label)).clicked()
                                    && current != id
                                {
                                    edit.model = Some(id.to_string());
                                }
                            }
                        });
                    ui.label(theme::caption(
                        "A launch profile with its own model still takes precedence.",
                    ));
                    ui.add_space(4.0);
                    if let Some(i) = &stage.inputs {
                        detail_row(ui, "Inputs", &i.as_vec().join("\n"));
                    }
                    if let Some(o) = &stage.outputs {
                        detail_row(ui, "Outputs", &o.as_vec().join("\n"));
                    }
                    if !stage.gates.is_empty() {
                        ui.add_space(4.0);
                        ui.label(theme::muted("Gates"));
                        for (name, g) in &stage.gates {
                            ui.horizontal_wrapped(|ui| {
                                diamond_icon(ui, theme::amber());
                                ui.label(RichText::new(name).size(12.5).color(theme::amber()));
                            });
                            if let Some(w) = &g.when {
                                ui.label(theme::caption(w));
                            }
                        }
                    }
                    if !stage.transitions.is_empty() {
                        ui.add_space(4.0);
                        ui.label(theme::muted("Transitions"));
                        for tr in &stage.transitions {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("→ {}", tr.stage))
                                        .size(12.5)
                                        .color(theme::accent()),
                                );
                            });
                            if let Some(w) = &tr.when {
                                ui.label(theme::caption(w));
                            }
                        }
                    }
                });
            },
        );
    });
    edit
}

fn detail_row(ui: &mut Ui, label: &str, value: &str) {
    ui.label(theme::muted(label));
    ui.label(RichText::new(value).size(12.5));
    ui.add_space(4.0);
}

// Gates

fn render_gates_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let scoped = app.filtered_gates();
    let pending: Vec<GateRecord> = scoped
        .iter()
        .filter(|g| g.decision.is_none())
        .cloned()
        .cloned()
        .collect();
    let resolved: Vec<GateRecord> = scoped
        .iter()
        .filter(|g| g.decision.is_some())
        .cloned()
        .cloned()
        .collect();
    page_title(ui, "Gates", "Human checkpoints waiting for a decision");

    let mut actions: Vec<(String, &'static str, Option<String>)> = Vec::new();
    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if pending.is_empty() {
                empty_state(ui, "All clear", "No gate is waiting on you.");
            }
            let p = fx::pulse(ui.ctx(), 2.2);
            for (i, gate) in pending.iter().enumerate() {
                let appear = fx::reveal(
                    ui.ctx(),
                    Id::new(("gate_in", &gate.id)),
                    0.4 + 0.1 * i as f32,
                );
                ui.add_space((1.0 - appear) * 12.0);
                let resp = theme::card_frame()
                    .stroke(Stroke::new(
                        1.0_f32,
                        theme::alpha(theme::amber(), (80.0 + 110.0 * p) as u8),
                    ))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                            ui.painter().circle_filled(
                                rect.center(),
                                15.0,
                                theme::alpha(theme::amber(), 30),
                            );
                            diamond(ui.painter(), rect.center(), 6.0, theme::amber());
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(format!("{} · {}", gate.stage, gate.gate))
                                        .size(15.0),
                                );
                                ui.label(theme::muted(&format!(
                                    "{} · run #{} · {}",
                                    gate.factory_name,
                                    short_id(&gate.run_id),
                                    theme::time_ago(&gate.requested_at)
                                )));
                            });
                        });
                        ui.add_space(6.0);
                        ui.label(theme::caption(&gate.task));
                        ui.add_space(6.0);
                        theme::inset_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(&gate.summary).size(13.0));
                        });
                        ui.add_space(10.0);
                        let fb = app.gate_feedback.entry(gate.id.clone()).or_default();
                        ui.add(
                            TextEdit::singleline(fb)
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(10, 8))
                                .hint_text(tr("Feedback for the agent (required to revise)")),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(theme::tinted_button("✔  Approve", theme::emerald()))
                                .clicked()
                            {
                                actions.push((gate.id.clone(), "approved", Some(fb.clone())));
                            }
                            if ui
                                .add(theme::tinted_button("↺  Revise", theme::amber()))
                                .clicked()
                            {
                                actions.push((gate.id.clone(), "revise", Some(fb.clone())));
                            }
                        });
                    });
                ui.multiply_opacity(1.0);
                let _ = resp;
                ui.add_space(GAP);
            }

            if !resolved.is_empty() {
                ui.add_space(6.0);
                theme::section_card(ui, Some("History"), |ui| {
                    for gate in &resolved {
                        ui.horizontal(|ui| {
                            let decision = gate.decision.as_deref().unwrap_or("resolved");
                            theme::status_pill(ui, decision);
                            ui.label(
                                RichText::new(format!("{} · {}", gate.stage, gate.gate)).size(13.0),
                            );
                            ui.label(theme::muted(&gate.factory_name));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(ts) = &gate.decided_at {
                                    ui.label(theme::muted(&theme::time_ago(ts)));
                                }
                            });
                        });
                        if let Some(fb) = gate.feedback.as_deref().filter(|f| !f.trim().is_empty())
                        {
                            ui.label(theme::caption(&format!("“{fb}”")));
                        }
                        ui.add_space(4.0);
                        divider(ui);
                        ui.add_space(4.0);
                    }
                });
            }
        });

    for (gate_id, decision, feedback) in actions {
        app.gate_feedback.remove(&gate_id);
        app.resolve_gate(gate_id, decision, feedback);
    }
}

// Scores

fn render_scores_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let mut rescore: Option<String> = None;
    ui.horizontal(|ui| {
        page_title(ui, "Scores", "Scorer results for a run");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(rid) = app.selected_run_id.clone() {
                let busy = app.rescoring_runs.contains(&rid);
                let label = if busy {
                    let dots = ".".repeat(1 + (fx::time(ui.ctx()) * 3.0) as usize % 3);
                    trf("Scoring{}", &[&dots])
                } else {
                    "↻  Re-score".to_string()
                };
                if ui.add_enabled(!busy, theme::ghost_button(&label)).clicked() {
                    rescore = Some(rid);
                }
            }
            run_selector(ui, app, "scores_run");
        });
    });
    if let Some(rid) = rescore {
        app.rescore_run(rid);
    }
    ui.add_space(6.0);

    let Some(run) = app
        .selected_run_id
        .as_deref()
        .and_then(|id| app.run_by_id(id))
        .cloned()
    else {
        empty_state(ui, "No run selected", "Pick a run to inspect its scores.");
        return;
    };
    let scores: Vec<ScoreRecord> = app.scores_for_run(&run.id).into_iter().cloned().collect();
    let ratio = run_ratio(app, &run.id);
    let history = factory_history(app, &run.factory_name);
    let values: Vec<f32> = history.iter().map(|(_, v)| *v).collect();
    let marker = history.iter().position(|(id, _)| id == &run.id);

    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let w = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                ui.allocate_ui_with_layout(
                    Vec2::new(280.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(280.0);
                        theme::card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(theme::caption("Aggregate"));
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 170.0),
                                Sense::hover(),
                            );
                            let target = ratio.unwrap_or(0.0);
                            let shown =
                                fx::tween(ui.ctx(), Id::new(("ring", &run.id)), target, 1.3);
                            let color = theme::score_color(target as f64, 1.0);
                            fx::ring(ui.painter(), rect.center(), 66.0, 12.0, shown, color);
                            ui.painter().text(
                                rect.center() - Vec2::new(0.0, 6.0),
                                Align2::CENTER_CENTER,
                                ratio
                                    .map(|_| format!("{:.0}", shown * 100.0))
                                    .unwrap_or_else(|| "--".into()),
                                FontId::proportional(36.0),
                                theme::text_primary(),
                            );
                            ui.painter().text(
                                rect.center() + Vec2::new(0.0, 22.0),
                                Align2::CENTER_CENTER,
                                format!(
                                    "{} scorer{}",
                                    scores.len(),
                                    if scores.len() == 1 { "" } else { "s" }
                                ),
                                FontId::proportional(11.5),
                                theme::text_muted(),
                            );
                        });
                    },
                );
                let chart_w = w - 280.0 - GAP;
                ui.allocate_ui_with_layout(
                    Vec2::new(chart_w, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(chart_w);
                        theme::card_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(theme::caption(&trf(
                                    "Score history · {}",
                                    &[&run.factory_name],
                                )));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(theme::muted(&format!("{} runs", values.len())));
                                });
                            });
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 170.0),
                                Sense::hover(),
                            );
                            for k in 0..=4 {
                                let y =
                                    rect.bottom() - 6.0 - (rect.height() - 12.0) * k as f32 / 4.0;
                                ui.painter().line_segment(
                                    [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                                    Stroke::new(1.0_f32, theme::alpha(theme::text_primary(), 8)),
                                );
                            }
                            if values.is_empty() {
                                ui.painter().text(
                                    rect.center(),
                                    Align2::CENTER_CENTER,
                                    tr("no scored runs yet"),
                                    FontId::proportional(12.0),
                                    theme::text_muted(),
                                );
                            } else {
                                let progress = fx::reveal(
                                    ui.ctx(),
                                    Id::new(("history", &run.factory_name, values.len())),
                                    1.3,
                                );
                                fx::area_chart(
                                    ui.painter(),
                                    rect,
                                    &values,
                                    theme::series_color(&run.factory_name),
                                    progress,
                                    marker,
                                );
                            }
                        });
                    },
                );
            });
            ui.add_space(GAP);

            if scores.is_empty() {
                empty_state(ui, "No scores yet", "Re-score the run to evaluate it.");
                return;
            }
            let cols = if w > 900.0 { 2 } else { 1 };
            let card_w = (w - GAP * (cols as f32 - 1.0)) / cols as f32;
            for row in scores.chunks(cols) {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for sc in row {
                        ui.allocate_ui_with_layout(
                            Vec2::new(card_w, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(card_w);
                                scorer_card(ui, sc);
                            },
                        );
                    }
                });
                ui.add_space(GAP);
            }
        });
}

fn scorer_card(ui: &mut Ui, sc: &ScoreRecord) {
    let ratio = if sc.max > 0.0 {
        (sc.score / sc.max).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let color = theme::score_color(sc.score, sc.max);
    let violations: Vec<Violation> = serde_json::from_str(&sc.violations_json).unwrap_or_default();
    theme::section_card(ui, None, |ui| {
        ui.horizontal(|ui| {
            ui.label(theme::card_title(&sc.scorer));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{:.2} / {:.2}", sc.score, sc.max))
                        .size(14.0)
                        .color(color),
                );
            });
        });
        ui.add_space(6.0);
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
        let shown = fx::tween(ui.ctx(), Id::new(("scorer_bar", sc.id)), ratio, 1.0);
        fx::bar(ui.painter(), rect, shown, color);
        if !sc.rationale.trim().is_empty() {
            ui.add_space(8.0);
            ui.label(theme::caption(&sc.rationale));
        }
        if !violations.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("{} violation(s)", violations.len()))
                    .size(12.0)
                    .color(theme::rose()),
            );
            for v in &violations {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{}:{}", v.file, v.line))
                            .font(FontId::monospace(11.5))
                            .color(theme::amber()),
                    );
                    ui.label(RichText::new(&v.rule).size(12.0));
                });
            }
        }
        ui.add_space(2.0);
        ui.label(theme::muted(&theme::time_ago(&sc.at)));
    });
}

// Benchmarks

fn render_bench_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    page_title(
        ui,
        "Benchmarks",
        "Replay real tasks to compare factory versions",
    );
    let factory_name = app
        .active_factory_record()
        .map(|f| f.name.clone())
        .unwrap_or_default();
    let suites_available: Vec<String> = app
        .get_loaded_factory(&factory_name)
        .map(|f| f.benchmarks.keys().cloned().collect())
        .unwrap_or_default();
    if app.bench_suite.is_empty()
        || (!suites_available.is_empty() && !suites_available.contains(&app.bench_suite))
    {
        app.bench_suite = suites_available.first().cloned().unwrap_or_default();
    }

    let mut start: Option<(String, String, String, String)> = None;
    theme::section_card(ui, Some("Run a suite"), |ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 0.0),
            Layout::left_to_right(Align::Max),
            |ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                labeled(ui, "Factory", |ui| {
                    Frame::new()
                        .fill(theme::bg_elevated())
                        .stroke(Stroke::new(1.0_f32, theme::border()))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.set_min_height(CONTROL_H - 12.0);
                            ui.label(
                                RichText::new(if factory_name.is_empty() {
                                    tr("(none)")
                                } else {
                                    &factory_name
                                })
                                .size(13.0)
                                .color(theme::text_primary()),
                            );
                        });
                });
                labeled(ui, "Suite", |ui| {
                    ComboBox::from_id_salt("bench_suite_pick")
                        .selected_text(if app.bench_suite.is_empty() {
                            "-"
                        } else {
                            &app.bench_suite
                        })
                        .width(190.0)
                        .height(220.0)
                        .show_ui(ui, |ui| {
                            for s in &suites_available {
                                ui.selectable_value(&mut app.bench_suite, s.clone(), s);
                            }
                        });
                });
                labeled(ui, "Ref A", |ui| {
                    styled_input(ui, &mut app.bench_ref_a, 140.0, "HEAD");
                });
                labeled(ui, "Ref B (optional)", |ui| {
                    styled_input(ui, &mut app.bench_ref_b, 160.0, "improve/...");
                });
                ui.with_layout(Layout::right_to_left(Align::Max), |ui| {
                    let running = app.bench_running.contains(&factory_name);
                    let can =
                        !running && !factory_name.is_empty() && !app.bench_suite.trim().is_empty();
                    let label = if running {
                        trf(
                            "Running{}",
                            &[&".".repeat(1 + (fx::time(ui.ctx()) * 3.0) as usize % 3)],
                        )
                    } else {
                        "▶  Run suite".to_string()
                    };
                    if ui
                        .add_enabled(
                            can,
                            theme::primary_button(&label).min_size(Vec2::new(0.0, CONTROL_H)),
                        )
                        .clicked()
                    {
                        start = Some((
                            factory_name.clone(),
                            app.bench_suite.clone(),
                            app.bench_ref_a.clone(),
                            app.bench_ref_b.clone(),
                        ));
                    }
                });
            },
        );
    });
    if let Some((f, s, a, b)) = start {
        app.start_benchmark(f, s, a, b);
    }
    ui.add_space(GAP);

    let rows: Vec<BenchResultRecord> = app
        .bench_results
        .iter()
        .filter(|b| {
            app.selected_factory_name
                .as_ref()
                .is_none_or(|n| &b.factory_name == n)
        })
        .cloned()
        .collect();
    if rows.is_empty() {
        empty_state(
            ui,
            "No benchmark results",
            "Run a suite to compare two factory refs.",
        );
        return;
    }
    let suites: Vec<String> = rows
        .iter()
        .map(|b| b.suite.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !suites.contains(&app.bench_compare_suite) {
        app.bench_compare_suite = suites[0].clone();
    }
    let suite_rows: Vec<&BenchResultRecord> = rows
        .iter()
        .filter(|b| b.suite == app.bench_compare_suite)
        .collect();
    let refs: Vec<String> = suite_rows
        .iter()
        .map(|b| b.factory_ref.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if !refs.contains(&app.bench_compare_ref_a) {
        app.bench_compare_ref_a = refs
            .iter()
            .find(|r| matches!(r.as_str(), "main" | "master" | "HEAD"))
            .or(refs.first())
            .cloned()
            .unwrap_or_default();
    }
    if !refs.contains(&app.bench_compare_ref_b)
        || app.bench_compare_ref_b == app.bench_compare_ref_a
    {
        app.bench_compare_ref_b = refs
            .iter()
            .find(|r| **r != app.bench_compare_ref_a)
            .or(refs.first())
            .cloned()
            .unwrap_or_default();
    }

    let mut map_a: BTreeMap<String, &BenchResultRecord> = BTreeMap::new();
    let mut map_b: BTreeMap<String, &BenchResultRecord> = BTreeMap::new();
    let mut tasks = BTreeSet::new();
    for r in &suite_rows {
        tasks.insert(r.task.clone());
        if r.factory_ref == app.bench_compare_ref_a {
            map_a.entry(r.task.clone()).or_insert(r);
        }
        if r.factory_ref == app.bench_compare_ref_b {
            map_b.entry(r.task.clone()).or_insert(r);
        }
    }

    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            theme::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::card_title("Comparison"));
                    ui.add_space(10.0);
                    for (id, value, options) in [
                        ("cmp_suite", &mut app.bench_compare_suite, &suites),
                        ("cmp_a", &mut app.bench_compare_ref_a, &refs),
                        ("cmp_b", &mut app.bench_compare_ref_b, &refs),
                    ] {
                        ComboBox::from_id_salt(id)
                            .selected_text(value.as_str())
                            .show_ui(ui, |ui| {
                                for o in options {
                                    ui.selectable_value(value, o.clone(), o);
                                }
                            });
                    }
                });
                ui.add_space(12.0);

                let ref_a = app.bench_compare_ref_a.clone();
                let ref_b = app.bench_compare_ref_b.clone();
                ui.horizontal(|ui| {
                    legend_dot(ui, theme::accent(), &ref_a);
                    ui.add_space(10.0);
                    legend_dot(ui, theme::sky(), &ref_b);
                });
                ui.add_space(8.0);

                let label_w = 180.0;
                for task in &tasks {
                    let a = map_a
                        .get(task)
                        .map(|r| ratio_of(r.score, r.max))
                        .unwrap_or(0.0);
                    let b = map_b
                        .get(task)
                        .map(|r| ratio_of(r.score, r.max))
                        .unwrap_or(0.0);
                    let (rect, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::hover());
                    let painter = ui.painter();
                    painter.text(
                        Pos2::new(rect.left(), rect.center().y),
                        Align2::LEFT_CENTER,
                        truncate(task, 24),
                        FontId::proportional(12.5),
                        theme::text_primary(),
                    );
                    let bar_w = rect.width() - label_w - 60.0;
                    let a_shown = fx::tween(ui.ctx(), Id::new(("bench_a", task, &ref_a)), a, 1.0);
                    let b_shown = fx::tween(ui.ctx(), Id::new(("bench_b", task, &ref_b)), b, 1.2);
                    fx::bar(
                        painter,
                        Rect::from_min_size(
                            Pos2::new(rect.left() + label_w, rect.top() + 9.0),
                            Vec2::new(bar_w, 9.0),
                        ),
                        a_shown,
                        theme::accent(),
                    );
                    fx::bar(
                        painter,
                        Rect::from_min_size(
                            Pos2::new(rect.left() + label_w, rect.top() + 22.0),
                            Vec2::new(bar_w, 9.0),
                        ),
                        b_shown,
                        theme::sky(),
                    );
                    let d = (b - a) as f64 * 100.0;
                    painter.text(
                        Pos2::new(rect.right(), rect.center().y),
                        Align2::RIGHT_CENTER,
                        format!("{d:+.0}"),
                        FontId::proportional(13.0),
                        delta_color(d, true),
                    );
                }

                ui.add_space(12.0);
                divider(ui);
                ui.add_space(8.0);
                egui::Grid::new("bench_table")
                    .num_columns(7)
                    .spacing(Vec2::new(22.0, 10.0))
                    .show(ui, |ui| {
                        for h in [
                            "Task", "Score A", "Score B", "Δ score", "Cost A", "Cost B", "Δ cost",
                        ] {
                            ui.label(theme::muted(h));
                        }
                        ui.end_row();
                        let (mut sa, mut sb, mut ca, mut cb, mut ma, mut mb) =
                            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                        for task in &tasks {
                            let (s1, m1, c1) = map_a
                                .get(task)
                                .map(|r| (r.score, r.max, r.cost_usd))
                                .unwrap_or_default();
                            let (s2, m2, c2) = map_b
                                .get(task)
                                .map(|r| (r.score, r.max, r.cost_usd))
                                .unwrap_or_default();
                            sa += s1;
                            ma += m1;
                            ca += c1;
                            sb += s2;
                            mb += m2;
                            cb += c2;
                            ui.label(task);
                            ui.label(format!("{s1:.2}/{m1:.2}"));
                            ui.label(format!("{s2:.2}/{m2:.2}"));
                            ui.label(
                                RichText::new(format!("{:+.2}", s2 - s1))
                                    .color(delta_color(s2 - s1, true)),
                            );
                            ui.label(theme::format_cost(c1));
                            ui.label(theme::format_cost(c2));
                            ui.label(
                                RichText::new(format_signed_cost(c2 - c1))
                                    .color(delta_color(c2 - c1, false)),
                            );
                            ui.end_row();
                        }
                        ui.label(RichText::new("Total").color(theme::accent()));
                        ui.label(format!("{sa:.2}/{ma:.2}"));
                        ui.label(format!("{sb:.2}/{mb:.2}"));
                        ui.label(
                            RichText::new(format!("{:+.2}", sb - sa))
                                .color(delta_color(sb - sa, true)),
                        );
                        ui.label(theme::format_cost(ca));
                        ui.label(theme::format_cost(cb));
                        ui.label(
                            RichText::new(format_signed_cost(cb - ca))
                                .color(delta_color(cb - ca, false)),
                        );
                        ui.end_row();
                    });
            });
        });
}

// Improve

fn render_improve_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let factory_name = app
        .active_factory_record()
        .map(|f| f.name.clone())
        .unwrap_or_default();
    let mut run_req: Option<(String, Option<String>)> = None;
    ui.horizontal(|ui| {
        page_title(ui, "Improve", "Proposals learned from low-scoring runs");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let running = app.improve_running.contains(&factory_name);
            let can = !running && !factory_name.is_empty();
            let label = if running {
                trf(
                    "Analyzing{}",
                    &[&".".repeat(1 + (fx::time(ui.ctx()) * 3.0) as usize % 3)],
                )
            } else {
                "Run improve".to_string()
            };
            if ui
                .add_enabled(
                    can,
                    icon_button("sparkles", &label, true).min_size(Vec2::new(0.0, CONTROL_H)),
                )
                .clicked()
            {
                let suite = (!app.improve_suite.trim().is_empty())
                    .then(|| app.improve_suite.trim().to_string());
                run_req = Some((factory_name.clone(), suite));
            }
            styled_input(ui, &mut app.improve_suite, 180.0, tr("benchmark suite"));
        });
    });
    if let Some((f, s)) = run_req {
        app.start_improve(f, s);
    }

    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(tr("Proposals only touch skills/, workers/ and stages/ on an improve/<date> branch. Nothing is merged for you."))
                    .size(12.5)
                    .color(theme::accent()),
            );
        });
    ui.add_space(GAP);

    let proposals: Vec<ImproveProposalRecord> = app
        .improve_proposals
        .iter()
        .filter(|p| {
            app.selected_factory_name
                .as_ref()
                .is_none_or(|n| &p.factory_name == n)
        })
        .cloned()
        .collect();
    if proposals.is_empty() {
        empty_state(
            ui,
            "No proposal yet",
            "Run improve to analyze the lowest-scoring runs.",
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        for p in &proposals {
            let selected = app.selected_proposal_id.as_deref() == Some(p.id.as_str());
            if chip(ui, Some(&p.factory_name), &p.branch, selected) {
                app.selected_proposal_id = Some(p.id.clone());
            }
        }
    });
    let Some(prop) = app
        .selected_proposal_id
        .as_deref()
        .and_then(|id| proposals.iter().find(|p| p.id == id))
        .or(proposals.first())
        .cloned()
    else {
        return;
    };
    let files: Vec<ChangedFileStat> =
        serde_json::from_str(&prop.changed_files_json).unwrap_or_default();
    let deltas: Vec<TaskDelta> = serde_json::from_str(&prop.task_deltas_json).unwrap_or_default();
    ui.add_space(10.0);

    ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            theme::card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(&prop.branch)
                        .size(17.0)
                        .color(theme::accent()),
                );
                ui.label(theme::muted(&trf(
                    "from {} · {}",
                    &[&prop.base_ref, &theme::time_ago(&prop.created_at)],
                )));
                ui.add_space(10.0);
                ui.horizontal_top(|ui| {
                    let ds = fx::tween(
                        ui.ctx(),
                        Id::new(("imp_score", &prop.id)),
                        prop.score_delta as f32,
                        1.0,
                    );
                    big_delta(
                        ui,
                        "Score Δ",
                        format!("{ds:+.2} / {:.0}", prop.max_score),
                        delta_color(prop.score_delta, true),
                    );
                    let dc = fx::tween(
                        ui.ctx(),
                        Id::new(("imp_cost", &prop.id)),
                        prop.cost_delta_usd as f32,
                        1.0,
                    );
                    big_delta(
                        ui,
                        "Cost Δ",
                        format_signed_cost(dc as f64),
                        delta_color(prop.cost_delta_usd, false),
                    );
                });
                ui.add_space(10.0);
                ui.label(RichText::new(&prop.summary).size(13.0));
                ui.add_space(8.0);
                theme::inset_frame().show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("git merge {}", prop.branch))
                            .font(FontId::monospace(12.0))
                            .color(theme::amber()),
                    );
                });
            });
            ui.add_space(GAP);

            theme::section_card(ui, Some("Changed files"), |ui| {
                let max = files
                    .iter()
                    .map(|f| f.insertions + f.deletions)
                    .max()
                    .unwrap_or(1)
                    .max(1) as f32;
                for f in &files {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&f.path).font(FontId::monospace(12.5)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::new(120.0, 8.0), Sense::hover());
                            let ins = rect.width() * f.insertions as f32 / max;
                            let del = rect.width() * f.deletions as f32 / max;
                            ui.painter().rect_filled(
                                Rect::from_min_size(rect.min, Vec2::new(ins, 8.0)),
                                theme::RADIUS_CONTROL,
                                theme::emerald(),
                            );
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    rect.min + Vec2::new(ins, 0.0),
                                    Vec2::new(del, 8.0),
                                ),
                                theme::RADIUS_CONTROL,
                                theme::rose(),
                            );
                            ui.label(
                                RichText::new(format!("-{}", f.deletions))
                                    .font(FontId::monospace(12.0))
                                    .color(theme::rose()),
                            );
                            ui.label(
                                RichText::new(format!("+{}", f.insertions))
                                    .font(FontId::monospace(12.0))
                                    .color(theme::emerald()),
                            );
                        });
                    });
                }
                if files.is_empty() {
                    ui.label(theme::caption("No file changes recorded."));
                }
            });

            if !deltas.is_empty() {
                ui.add_space(GAP);
                theme::section_card(ui, Some("Benchmark deltas"), |ui| {
                    egui::Grid::new("improve_deltas")
                        .num_columns(5)
                        .spacing(Vec2::new(22.0, 10.0))
                        .show(ui, |ui| {
                            for h in ["Task", "Base", "New", "Δ score", "Δ cost"] {
                                ui.label(theme::muted(h));
                            }
                            ui.end_row();
                            for d in &deltas {
                                let ds = d.new_score - d.base_score;
                                let dc = d.new_cost_usd - d.base_cost_usd;
                                ui.label(&d.task);
                                ui.label(format!("{:.2}/{:.2}", d.base_score, d.max));
                                ui.label(format!("{:.2}/{:.2}", d.new_score, d.max));
                                ui.label(
                                    RichText::new(format!("{ds:+.2}")).color(delta_color(ds, true)),
                                );
                                ui.label(
                                    RichText::new(format_signed_cost(dc))
                                        .color(delta_color(dc, false)),
                                );
                                ui.end_row();
                            }
                        });
                });
            }

            ui.add_space(GAP);
            theme::section_card(ui, Some("Diff"), |ui| {
                theme::inset_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::both()
                        .max_height(360.0)
                        .id_salt("improve_diff")
                        .show(ui, |ui| {
                            for line in prop
                                .diff
                                .as_deref()
                                .unwrap_or(tr("(no diff available)"))
                                .lines()
                            {
                                ui.label(
                                    RichText::new(line)
                                        .font(FontId::monospace(12.0))
                                        .color(diff_line_color(line)),
                                );
                            }
                        });
                });
            });
        });
}

// Shared pieces

fn page_title(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(tr(title))
                .size(22.0)
                .color(theme::text_primary()),
        );
        ui.label(theme::caption(subtitle));
    });
    ui.add_space(8.0);
}

fn section_header(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr(title))
                .size(16.0)
                .color(theme::text_primary()),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
    ui.add_space(8.0);
}

fn empty_state(ui: &mut Ui, title: &str, body: &str) {
    theme::card_frame()
        .inner_margin(Margin::symmetric(18, 22))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                let p = fx::pulse(ui.ctx(), 3.0);
                ui.painter()
                    .circle_filled(rect.center(), 20.0 + 2.0 * p, theme::bg_elevated());
                ui.painter()
                    .circle_filled(rect.center(), 6.0, theme::accent());
                ui.add_space(8.0);
                ui.label(RichText::new(tr(title)).size(15.0));
                ui.label(theme::caption(body));
            });
        });
}

fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, theme::border_subtle());
}

fn chip(ui: &mut Ui, avatar_name: Option<&str>, label: &str, selected: bool) -> bool {
    chip_inner(ui, avatar_name.map(|n| (n, false)), label, selected)
}

fn logo_chip(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> bool {
    chip_inner(ui, Some((icon, true)), label, selected)
}

/// `lead` is an avatar name, or a logo name when its flag is set.
fn chip_inner(ui: &mut Ui, lead: Option<(&str, bool)>, label: &str, selected: bool) -> bool {
    let label = tr(label);
    let resp = Frame::new()
        .fill(if selected {
            theme::accent_subtle()
        } else {
            theme::bg_elevated()
        })
        .stroke(Stroke::new(
            1.0_f32,
            if selected {
                theme::accent_border()
            } else {
                theme::border_subtle()
            },
        ))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin {
            left: if lead.is_some() { 5 } else { 12 },
            right: 12,
            top: 5,
            bottom: 5,
        })
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 18.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                match lead {
                    Some((icon, true)) => logo(ui, icon, 18.0),
                    Some((n, false)) => {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                        avatar(ui.painter(), rect.center(), 9.0, n);
                    }
                    None => {}
                }
                // Not selectable: a selectable label takes the click and the chip never sees it.
                ui.add(
                    egui::Label::new(RichText::new(label).size(12.5).color(if selected {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    }))
                    .selectable(false),
                );
            });
        })
        .response
        .interact(Sense::click());
    focus_ring(ui, &resp, resp.rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, label));
    resp.clicked()
}

fn focus_ring(ui: &Ui, resp: &egui::Response, rect: Rect, radius: u8) {
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect,
            radius,
            Stroke::new(2.0_f32, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
}

/// Cuts `s` with an ellipsis so it fits `max_width` once laid out in `font`.
fn fit_text(ui: &Ui, s: &str, font: &FontId, max_width: f32) -> String {
    let width = |t: &str| {
        ui.fonts(|f| {
            f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE)
                .size()
                .x
        })
    };
    if width(s) <= max_width {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>() + "…";
        if width(&candidate) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

fn avatar(painter: &egui::Painter, center: Pos2, radius: f32, name: &str) {
    painter.rect(
        Rect::from_center_size(center, Vec2::splat(radius * 2.0)),
        theme::RADIUS_CONTROL,
        theme::bg_elevated(),
        Stroke::new(1.0_f32, theme::border_control()),
        egui::StrokeKind::Inside,
    );
    let initial = name
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase())
        .unwrap_or('?');
    painter.text(
        center,
        Align2::CENTER_CENTER,
        initial,
        theme::semibold(radius * 1.05),
        theme::text_primary(),
    );
}

fn diamond(painter: &egui::Painter, c: Pos2, d: f32, color: Color32) {
    painter.add(egui::Shape::convex_polygon(
        vec![
            c + Vec2::new(0.0, -d),
            c + Vec2::new(d, 0.0),
            c + Vec2::new(0.0, d),
            c + Vec2::new(-d, 0.0),
        ],
        color,
        Stroke::NONE,
    ));
}

fn diamond_icon(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    diamond(ui.painter(), rect.center(), 4.5, color);
}

fn legend_dot(ui: &mut Ui, color: Color32, label: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
    ui.label(theme::caption(label));
}

fn styled_input(ui: &mut Ui, value: &mut String, width: f32, hint: &str) -> egui::Response {
    ui.add(
        TextEdit::singleline(value)
            .desired_width(width)
            .min_size(Vec2::new(width, CONTROL_H))
            .margin(Margin::symmetric(10, 6))
            .hint_text(RichText::new(hint).color(theme::text_muted())),
    )
}

fn compact_button(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).size(12.5).color(theme::text_primary()))
        .fill(theme::bg_elevated())
        .stroke(Stroke::new(1.0_f32, theme::border_control()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::new(28.0, 26.0))
}

fn browse_button(ui: &mut Ui) -> egui::Response {
    ui.add(
        egui::Button::image_and_text(
            icon_image("folder", 14.0, theme::text_secondary()),
            RichText::new(tr("Browse"))
                .size(12.0)
                .color(theme::text_primary()),
        )
        .fill(theme::bg_elevated())
        .stroke(Stroke::new(1.0_f32, theme::border_control()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::new(0.0, CONTROL_H)),
    )
}

fn labeled(ui: &mut Ui, label: &str, content: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.label(theme::muted(label));
        content(ui);
    });
}

fn big_delta(ui: &mut Ui, label: &str, value: String, color: Color32) {
    theme::inset_frame().show(ui, |ui| {
        ui.set_min_width(150.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(theme::muted(label));
            ui.label(RichText::new(value).size(20.0).color(color));
        });
    });
}

fn run_selector(ui: &mut Ui, app: &mut LocalFactoryApp, id: &str) {
    let label = app
        .selected_run_id
        .as_deref()
        .and_then(|rid| app.run_by_id(rid))
        .map(|r| format!("{} · {}", r.factory_name, truncate(&r.task, 34)))
        .unwrap_or_else(|| tr("Select a run").to_string());
    let runs: Vec<RunRecord> = app.filtered_runs().into_iter().cloned().collect();
    ComboBox::from_id_salt(id)
        .selected_text(label)
        .width(320.0)
        .show_ui(ui, |ui| {
            for r in runs {
                let selected = app.selected_run_id.as_deref() == Some(r.id.as_str());
                let text = format!(
                    "{} · {} · #{}",
                    r.factory_name,
                    truncate(&r.task, 34),
                    short_id(&r.id)
                );
                if ui.selectable_label(selected, text).clicked() {
                    app.selected_run_id = Some(r.id.clone());
                    app.blueprint_stage = None;
                }
            }
        });
}

// New project modal

fn render_new_project_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let mut create = false;
    let mut pick_dir = false;
    let mut pick_repo = false;
    let profile_names: Vec<String> = app
        .settings
        .profiles
        .iter()
        .map(|p| p.name.clone())
        .collect();

    let resp = egui::Modal::new(Id::new("new_project_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(580.0);
            ui.label(RichText::new(tr("New project")).size(18.0));
            ui.label(theme::caption(
                "Create a minimal Open Factory Spec project directory.",
            ));
            ui.add_space(14.0);

            let half = 278.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                labeled(ui, "Project name", |ui| {
                    styled_input(ui, &mut app.new_project_name, half, "mon-projet");
                });
                labeled(ui, "Group (optional)", |ui| {
                    styled_input(ui, &mut app.new_project_group, half, "acme / perso...");
                });
            });

            ui.add_space(12.0);
            labeled(ui, "Factory folder", |ui| {
                ui.horizontal(|ui| {
                    styled_input(ui, &mut app.new_project_dir, 468.0, "~/Developer/factories");
                    if browse_button(ui).clicked() {
                        pick_dir = true;
                    }
                });
            });
            let preview_slug = if app.new_project_name.trim().is_empty() {
                "<nom>".to_string()
            } else {
                runner::slugify_branch(&app.new_project_name)
            };
            let preview_base = app.new_project_dir.trim().trim_end_matches('/');
            ui.label(theme::muted(&format!(
                "→ {preview_base}/{preview_slug}/factory.yaml"
            )));

            ui.add_space(12.0);
            ui.label(theme::card_title("Target git repository"));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                labeled(ui, "Repository name", |ui| {
                    styled_input(ui, &mut app.new_project_repo_name, 160.0, "app-backend");
                });
                ui.add_space(8.0);
                labeled(ui, "Repository local path", |ui| {
                    ui.horizontal(|ui| {
                        styled_input(
                            ui,
                            &mut app.new_project_repo_path,
                            292.0,
                            "/home/.../mon-repo",
                        );
                        if browse_button(ui).clicked() {
                            pick_repo = true;
                        }
                    });
                });
            });

            ui.add_space(12.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                labeled(ui, "Default profile", |ui| {
                    ComboBox::from_id_salt("new_proj_profile")
                        .selected_text(if app.new_project_profile.is_empty() {
                            tr("Default")
                        } else {
                            app.new_project_profile.as_str()
                        })
                        .width(half)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut app.new_project_profile,
                                String::new(),
                                tr("Default"),
                            );
                            for name in &profile_names {
                                ui.selectable_value(
                                    &mut app.new_project_profile,
                                    name.clone(),
                                    name,
                                );
                            }
                        });
                });
                labeled(ui, "Template to copy (optional)", |ui| {
                    styled_input(
                        ui,
                        &mut app.new_project_template,
                        half,
                        "../_templates/base",
                    );
                });
            });

            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !app.new_project_name.trim().is_empty();
                if ui
                    .add_enabled(can, theme::primary_button("Create project"))
                    .clicked()
                {
                    create = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    app.new_project_open = false;
                }
            });
        });

    if pick_dir {
        app.pick_folder(
            FolderPickerTarget::NewProjectDir,
            tr("Factory folder"),
            &app.new_project_dir,
        );
    }
    if pick_repo {
        app.pick_folder(
            FolderPickerTarget::NewProjectRepoDir,
            tr("Repository local path"),
            &app.new_project_repo_path,
        );
    }
    if create {
        app.create_new_project();
    } else if resp.should_close() {
        app.new_project_open = false;
    }
}

// Settings

fn render_settings_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let mut save = false;
    let mut cancel = false;
    let mut pick_req: Option<(FolderPickerTarget, String, String)> = None;
    let mut fetch_req: Vec<(Profile, bool)> = Vec::new();
    let mut rescan = false;
    let mut create_for: Option<&'static str> = None;
    let detected = app.harnesses.as_deref();
    let (models, models_loading) = (&app.models, &app.models_loading);

    let resp = egui::Modal::new(Id::new("settings_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(780.0);
            let d = &mut app.settings_draft;
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Settings")).size(19.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chip(ui, None, "English", !d.french) {
                        d.french = false;
                    }
                    if chip(ui, None, "Français", d.french) {
                        d.french = true;
                    }
                    ui.label(theme::muted("Language"));
                    ui.add_space(16.0);
                    let was_light = d.light;
                    if chip(ui, None, "Light", d.light) {
                        d.light = true;
                    }
                    if chip(ui, None, "Dark", !d.light) {
                        d.light = false;
                    }
                    if d.light != was_light {
                        theme::set_light(d.light);
                        theme::apply_visuals(ui.ctx());
                    }
                    ui.label(theme::muted("Theme"));
                });
            });
            ui.add_space(12.0);
            divider(ui);
            ui.add_space(12.0);

            ScrollArea::vertical()
                .id_salt("settings_scroll")
                .max_height(560.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::card_title("Agent CLIs"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add_enabled(detected.is_some(), theme::ghost_button("Rescan")).clicked() {
                                rescan = true;
                            }
                        });
                    });
                    ui.label(theme::caption("Detected on this machine. Create a profile for an installed CLI in one click."));
                    ui.add_space(8.0);
                    theme::inset_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for (n, h) in harness::HARNESSES.iter().enumerate() {
                            if n > 0 {
                                ui.add_space(4.0);
                                divider(ui);
                                ui.add_space(4.0);
                            }
                            let found = detected.and_then(|list| list.iter().find(|d| d.id == h.id));
                            ui.horizontal(|ui| {
                                ui.set_min_height(CONTROL_H);
                                logo(ui, h.logo, 18.0);
                                ui.label(RichText::new(h.label).size(13.5));
                                match (detected, found) {
                                    (None, _) => {
                                        ui.label(theme::caption("Scanning..."));
                                    }
                                    (Some(_), Some(f)) => {
                                        theme::badge_pill(ui, tr("installed"), theme::emerald(), theme::alpha(theme::emerald(), 32));
                                        let detail = match &f.version {
                                            Some(v) => format!("{v}  ·  {}", crate::ui::app::collapse_home_path(&f.path.to_string_lossy())),
                                            None => crate::ui::app::collapse_home_path(&f.path.to_string_lossy()),
                                        };
                                        ui.label(theme::caption(&detail));
                                    }
                                    (Some(_), None) => {
                                        ui.label(theme::caption("not installed"));
                                    }
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if found.is_some() {
                                        let count = d.profiles.iter().filter(|p| harness::info(&p.harness).id == h.id).count();
                                        if ui.add(theme::ghost_button("+  Create profile")).clicked() {
                                            create_for = Some(h.id);
                                        }
                                        if count > 0 {
                                            ui.label(theme::caption(&trf("{} profile(s)", &[&count])));
                                        }
                                    } else if !h.install.is_empty() {
                                        if ui.add(theme::ghost_button("Copy")).on_hover_text(h.install).clicked() {
                                            ui.ctx().copy_text(h.install.to_string());
                                        }
                                        ui.label(RichText::new(h.install).font(FontId::monospace(12.0)).color(theme::text_secondary()));
                                    }
                                });
                            });
                        }
                    });
                    if let Some(id) = create_for {
                        let h = harness::info(id);
                        let mut name = h.label.to_string();
                        let mut n = 2;
                        while d.profiles.iter().any(|p| p.name == name) {
                            name = format!("{} {n}", h.label);
                            n += 1;
                        }
                        ui.ctx().data_mut(|data| data.insert_temp(Id::new(("profile_open", d.profiles.len())), true));
                        d.profiles.push(Profile {
                            name,
                            icon: h.logo.to_string(),
                            harness: h.id.to_string(),
                            ..Default::default()
                        });
                    }

                    ui.add_space(18.0);
                    divider(ui);
                    ui.add_space(14.0);
                    ui.label(theme::card_title("Profiles"));
                    ui.label(theme::caption(
                        "Each run launches the profile's agent CLI and `gh` with its model and folders.",
                    ));
                    ui.add_space(10.0);

                    let mut remove = None;
                    let col_w = 344.0;
                    for (i, p) in d.profiles.iter_mut().enumerate() {
                        theme::inset_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let open_id = Id::new(("profile_open", i));
                            let mut open = ui.ctx().data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);

                            ui.horizontal(|ui| {
                                let toggle = ui
                                    .add(
                                        egui::Button::image(icon_image(
                                            if open { "chevron-down" } else { "chevron-right" },
                                            14.0,
                                            theme::text_secondary(),
                                        ))
                                        .frame(false),
                                    )
                                    .on_hover_text(tr(if open { "Collapse" } else { "Expand" }));
                                toggle.widget_info(|| {
                                    WidgetInfo::labeled(WidgetType::Button, true, tr(if open { "Collapse" } else { "Expand" }))
                                });
                                if toggle.clicked() {
                                    open = !open;
                                    ui.ctx().data_mut(|d| d.insert_temp(open_id, open));
                                }
                                ui.radio_value(
                                    &mut d.default_profile,
                                    p.name.clone(),
                                    tr("Default"),
                                );
                                ui.add_space(8.0);
                                logo(ui, p.logo(), 18.0);
                                let current = harness::info(&p.harness);
                                ComboBox::from_id_salt(("profile_harness", i))
                                    .selected_text(current.label)
                                    .width(150.0)
                                    .show_ui(ui, |ui| {
                                        for h in harness::HARNESSES {
                                            let found = detected.map(|list| list.iter().find(|d| d.id == h.id));
                                            let note = match found {
                                                Some(Some(d)) => d.version.clone().unwrap_or_else(|| tr("installed").to_string()),
                                                Some(None) => tr("not installed").to_string(),
                                                None => String::new(),
                                            };
                                            ui.horizontal(|ui| {
                                                logo(ui, h.logo, 16.0);
                                                let label = if note.is_empty() {
                                                    h.label.to_string()
                                                } else {
                                                    format!("{}  ·  {note}", h.label)
                                                };
                                                if ui.selectable_label(current.id == h.id, label).clicked() && current.id != h.id {
                                                    p.harness = h.id.to_string();
                                                    p.icon = h.logo.to_string();
                                                    p.model.clear();
                                                    p.config_dir.clear();
                                                    if h.id != harness::CLAUDE {
                                                        p.provider.clear();
                                                    }
                                                }
                                            });
                                        }
                                    });
                                styled_input(ui, &mut p.name, 170.0, tr("Name"));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let del = ui.add(
                                        egui::Button::new(
                                            RichText::new(tr("Remove"))
                                                .size(12.0)
                                                .color(theme::rose()),
                                        )
                                        .frame(false),
                                    );
                                    if del.clicked() {
                                        remove = Some(i);
                                    }
                                });
                            });
                            let current = harness::info(&p.harness);
                            let is_claude = current.id == harness::CLAUDE;
                            if let Some(list) = detected {
                                if !list.iter().any(|d| d.id == current.id) {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(trf("`{}` was not found on this machine.", &[&current.program]))
                                            .size(12.0)
                                            .color(theme::amber()),
                                    );
                                }
                            }
                            if !open {
                                return;
                            }

                            ui.add_space(10.0);
                            divider(ui);
                            ui.add_space(10.0);

                            // Row 1: provider (Claude Code only) + the harness config folder
                            if is_claude || !current.config_env.is_empty() {
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = 18.0;
                                    if is_claude {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(col_w, 0.0),
                                            Layout::top_down(Align::Min),
                                            |ui| {
                                                ui.set_width(col_w);
                                                ui.label(theme::muted("Model provider"));
                                                ui.add_space(3.0);
                                                let prov = harness::provider(&p.provider);
                                                ComboBox::from_id_salt(("profile_provider", i))
                                                    .selected_text(tr(prov.label))
                                                    .width(col_w)
                                                    .show_ui(ui, |ui| {
                                                        for pr in harness::PROVIDERS {
                                                            if ui.selectable_label(prov.id == pr.id, tr(pr.label)).clicked()
                                                                && prov.id != pr.id
                                                            {
                                                                p.provider = pr.id.to_string();
                                                                p.base_url.clear();
                                                                p.model.clear();
                                                            }
                                                        }
                                                    });
                                                ui.add_space(2.0);
                                                ui.label(theme::caption(match prov.id {
                                                    "" => "Uses the Claude account of the config folder.",
                                                    "openrouter" => "Any OpenRouter model through its Anthropic-compatible API.",
                                                    "ollama" => "Local models served by Ollama.",
                                                    _ => "Any gateway that speaks the Anthropic Messages API (LiteLLM...).",
                                                }));
                                            },
                                        );
                                    }
                                    if !current.config_env.is_empty() {
                                        let folder_label = if is_claude { "Claude config folder" } else { "Config folder" };
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(col_w, 0.0),
                                            Layout::top_down(Align::Min),
                                            |ui| {
                                                ui.set_width(col_w);
                                                ui.label(theme::muted(folder_label));
                                                ui.add_space(3.0);
                                                ui.horizontal(|ui| {
                                                    styled_input(
                                                        ui,
                                                        &mut p.config_dir,
                                                        col_w - 106.0,
                                                        current.config_hint,
                                                    );
                                                    if browse_button(ui).clicked() {
                                                        pick_req = Some((
                                                            FolderPickerTarget::ProfileClaudeDir(i),
                                                            tr(folder_label).to_string(),
                                                            p.config_dir.clone(),
                                                        ));
                                                    }
                                                });
                                                ui.add_space(2.0);
                                                ui.label(theme::caption(&trf(
                                                    "Sets `{}`. Leave empty to use {}.",
                                                    &[&current.config_env, &current.config_hint],
                                                )));
                                            },
                                        );
                                    }
                                });
                                ui.add_space(10.0);
                            }

                            // Row 2: model + gateway access
                            let prov = harness::provider(&p.provider);
                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = 18.0;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(col_w, 0.0),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(col_w);
                                        ui.label(theme::muted("Model override"));
                                        ui.add_space(3.0);
                                        let key = LocalFactoryApp::models_key(p);
                                        let loading = models_loading.contains(&key);
                                        let list: &[(String, String)] = match models.get(&key) {
                                            Some(Ok(list)) => list,
                                            _ => &[],
                                        };
                                        if !models.contains_key(&key) && !loading {
                                            fetch_req.push((p.clone(), false));
                                        }
                                        let model = p.model.trim().to_string();
                                        let known = model.is_empty() || list.iter().any(|(id, _)| *id == model);
                                        let custom_open = Id::new(("profile_model_custom", i));
                                        let mut picked_custom = ui.ctx().data(|d| d.get_temp::<bool>(custom_open)).unwrap_or(false);
                                        let custom = picked_custom || (!known && !loading);
                                        let selected_label = if model.is_empty() {
                                            tr("Factory default").to_string()
                                        } else {
                                            list.iter()
                                                .find(|(id, _)| *id == model)
                                                .map(|(_, l)| tr(l).to_string())
                                                .unwrap_or_else(|| format!("{} ({model})", tr("Custom...")))
                                        };
                                        ui.horizontal(|ui| {
                                            ComboBox::from_id_salt(("profile_model", i))
                                                .selected_text(selected_label)
                                                .width(col_w - 42.0)
                                                .height(320.0)
                                                .show_ui(ui, |ui| {
                                                    if ui.selectable_label(model.is_empty() && !custom, tr("Factory default")).clicked() {
                                                        p.model.clear();
                                                        picked_custom = false;
                                                    }
                                                    for (id, lbl) in list {
                                                        if ui.selectable_label(model == *id && !picked_custom, tr(lbl)).clicked() {
                                                            p.model = id.clone();
                                                            picked_custom = false;
                                                        }
                                                    }
                                                    if ui.selectable_label(custom, tr("Custom...")).clicked() {
                                                        picked_custom = true;
                                                    }
                                                });
                                            let refresh = ui
                                                .add_enabled(
                                                    !loading,
                                                    egui::Button::image(icon_image("refresh-cw", 14.0, theme::text_secondary()))
                                                        .fill(theme::bg_elevated())
                                                        .stroke(Stroke::new(1.0_f32, theme::border_control()))
                                                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                                        .min_size(Vec2::splat(CONTROL_H)),
                                                )
                                                .on_hover_text(tr("Reload the model list"));
                                            refresh.widget_info(|| {
                                                WidgetInfo::labeled(WidgetType::Button, true, tr("Reload the model list"))
                                            });
                                            if refresh.clicked() {
                                                fetch_req.push((p.clone(), true));
                                            }
                                        });
                                        ui.ctx().data_mut(|d| d.insert_temp(custom_open, picked_custom));
                                        if picked_custom || (!known && !loading) {
                                            ui.add_space(6.0);
                                            styled_input(ui, &mut p.model, col_w, tr("Custom model ID"));
                                        }
                                        ui.add_space(2.0);
                                        match models.get(&key) {
                                            _ if loading => {
                                                ui.label(theme::caption("Loading models..."));
                                            }
                                            Some(Err(e)) => {
                                                ui.label(RichText::new(truncate(e, 90)).size(12.0).color(theme::amber()));
                                            }
                                            _ => {
                                                ui.label(theme::caption(
                                                    "Overrides the factory model for every session using this profile.",
                                                ));
                                            }
                                        }
                                    },
                                );

                                if is_claude && !prov.id.is_empty() {
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(col_w, 0.0),
                                        Layout::top_down(Align::Min),
                                        |ui| {
                                            ui.set_width(col_w);
                                            ui.label(theme::muted("API gateway URL"));
                                            ui.add_space(3.0);
                                            let hint = if prov.default_base_url.is_empty() { "https://..." } else { prov.default_base_url };
                                            styled_input(ui, &mut p.base_url, col_w, hint);
                                            if prov.needs_key {
                                                ui.add_space(8.0);
                                                ui.label(theme::muted("API key"));
                                                ui.add_space(3.0);
                                                ui.add(
                                                    TextEdit::singleline(&mut p.api_key)
                                                        .password(true)
                                                        .desired_width(col_w)
                                                        .min_size(Vec2::new(col_w, CONTROL_H))
                                                        .margin(Margin::symmetric(10, 6))
                                                        .hint_text(RichText::new("sk-...").color(theme::text_muted())),
                                                );
                                                ui.add_space(2.0);
                                                ui.label(theme::caption("Stored in the settings file, readable by your user only."));
                                            }
                                        },
                                    );
                                }
                            });

                            ui.add_space(10.0);

                            // Row 3: GitHub config folder
                            ui.allocate_ui_with_layout(
                                Vec2::new(col_w, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(col_w);
                                    ui.label(theme::muted("GitHub CLI config folder"));
                                    ui.add_space(3.0);
                                    ui.horizontal(|ui| {
                                        styled_input(
                                            ui,
                                            &mut p.gh_config_dir,
                                            col_w - 106.0,
                                            "~/.config/gh",
                                        );
                                        if browse_button(ui).clicked() {
                                            pick_req = Some((
                                                FolderPickerTarget::ProfileGhDir(i),
                                                tr("GitHub CLI config folder").to_string(),
                                                p.gh_config_dir.clone(),
                                            ));
                                        }
                                    });
                                    ui.add_space(2.0);
                                    ui.label(theme::caption(
                                        "Optional — separate GitHub accounts per project",
                                    ));
                                },
                            );
                        });
                        ui.add_space(10.0);
                    }
                    if let Some(i) = remove {
                        d.profiles.remove(i);
                    }
                    if ui.add(theme::ghost_button("+  Add profile")).clicked() {
                        ui.ctx().data_mut(|data| data.insert_temp(Id::new(("profile_open", d.profiles.len())), true));
                        d.profiles.push(Profile {
                            name: format!("profile-{}", d.profiles.len() + 1),
                            icon: "claude".to_string(),
                            ..Default::default()
                        });
                    }

                    ui.add_space(18.0);
                    divider(ui);
                    ui.add_space(14.0);
                    ui.label(theme::card_title("Project folders"));
                    ui.label(theme::caption(
                        "Root folders scanned by Sync to auto-discover factories (e.g. ~/Developer/factories).",
                    ));
                    ui.add_space(8.0);
                    let mut remove_ws = None;
                    for (i, ws) in d.workspaces.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            styled_input(ui, ws, 595.0, "~/Developer/factories");
                            if browse_button(ui).clicked() {
                                pick_req = Some((
                                    FolderPickerTarget::WorkspaceDir(i),
                                    tr("Project folders").to_string(),
                                    ws.clone(),
                                ));
                            }
                            if ui
                                .add(egui::Button::new(theme::muted("×")).frame(false))
                                .clicked()
                            {
                                remove_ws = Some(i);
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if let Some(i) = remove_ws {
                        d.workspaces.remove(i);
                    }
                    if ui.add(theme::ghost_button("+  Add folder")).clicked() {
                        d.workspaces.push("~/Developer/factories".to_string());
                    }
                });

            ui.add_space(14.0);
            divider(ui);
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(theme::primary_button("Save")).clicked() {
                    save = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    cancel = true;
                }
            });
        });

    if let Some((target, title, start)) = pick_req {
        app.pick_folder(target, &title, &start);
    }
    for (p, force) in fetch_req {
        app.fetch_models(&p, force);
    }
    if rescan {
        app.harnesses = None;
        app.detect_harnesses();
    }
    if save {
        app.save_settings();
        theme::apply_visuals(ctx);
    } else if cancel || resp.should_close() {
        app.settings_open = false;
        theme::set_light(app.settings.light);
        theme::apply_visuals(ctx);
    }
}

fn profile_label(p: &Profile) -> String {
    match p.model() {
        Some(m) => format!("{} · {m}", p.name),
        None => p.name.clone(),
    }
}

// GitHub

const GITHUB_REFRESH: std::time::Duration = std::time::Duration::from_secs(60);

fn render_editor_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let mut open_new_proj = false;
    ui.horizontal(|ui| {
        page_title(
            ui,
            "Factory files",
            "Read and edit stages, workers, skills and config",
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(theme::primary_button("+  New project")).clicked() {
                open_new_proj = true;
            }
        });
    });
    if open_new_proj {
        app.open_new_project();
    }
    let Some(rec) = app.active_factory_record().cloned() else {
        empty_state(ui, "No factory", "Register a factory to edit its files.");
        return;
    };
    ui.horizontal_wrapped(|ui| {
        let names: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
        for n in names {
            if chip(ui, Some(&n), &n, n == rec.name) {
                app.selected_factory_name = Some(n);
            }
        }
        ui.add_space(8.0);
        ui.label(theme::muted(&rec.path));
    });
    ui.add_space(8.0);
    let root = PathBuf::from(&rec.path);
    app.editor_sync_root(&root);
    let dirty = app.editor_text != app.editor_saved;

    let w = ui.available_width();
    let left = 270.0_f32.min(w * 0.3);
    let h = ui.available_height();
    let mut open: Option<PathBuf> = None;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.allocate_ui_with_layout(Vec2::new(left, h), Layout::top_down(Align::Min), |ui| {
            ui.set_width(left);
            theme::section_card(ui, None, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::card_title(&rec.name));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(compact_button(tr("+ Folder"))).clicked() {
                            app.editor_start(TreeEdit::NewFolder(root.clone()));
                        }
                        if ui.add(compact_button(tr("+ File"))).clicked() {
                            app.editor_start(TreeEdit::NewFile(root.clone()));
                        }
                    });
                });
                ui.add_space(8.0);
                let mut actions = Vec::new();
                ScrollArea::vertical()
                    .id_salt("editor_files")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        file_tree(ui, app, &root, 0, &mut actions);
                    });
                for action in actions {
                    match action {
                        TreeAction::Toggle(p) => {
                            if !app.editor_expanded.remove(&p) {
                                app.editor_expanded.insert(p);
                            }
                        }
                        TreeAction::Open(p) => open = Some(p),
                        TreeAction::Start(e) => app.editor_start(e),
                        TreeAction::Delete(p) => app.editor_confirm_delete = Some(p),
                        TreeAction::Commit => app.editor_commit_pending(),
                        TreeAction::Cancel => app.editor_pending = None,
                    }
                }
            });
        });
        ui.allocate_ui_with_layout(
            Vec2::new(w - left - GAP, h),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(w - left - GAP);
                let Some(path) = app.editor_file.clone() else {
                    theme::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height((h - 40.0).max(240.0));
                        ui.vertical_centered(|ui| {
                            ui.add_space(((h - 180.0) * 0.4).max(32.0));
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                            let p = fx::pulse(ui.ctx(), 3.0);
                            ui.painter().circle_filled(
                                rect.center(),
                                20.0 + 2.0 * p,
                                theme::bg_elevated(),
                            );
                            ui.painter()
                                .circle_filled(rect.center(), 6.0, theme::accent());
                            ui.add_space(8.0);
                            ui.label(RichText::new(tr("No file open")).size(15.0));
                            ui.label(theme::caption("Pick a file on the left."));
                        });
                    });
                    return;
                };
                ui.horizontal(|ui| {
                    let rel = path
                        .strip_prefix(&root)
                        .unwrap_or(&path)
                        .display()
                        .to_string();
                    ui.label(theme::card_title(&rel));
                    if dirty {
                        ui.label(RichText::new("•").color(theme::amber()));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let save = ui
                            .add_enabled(dirty, theme::primary_button("Save"))
                            .clicked()
                            || (dirty
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)
                                }));
                        if ui
                            .add_enabled(dirty, theme::ghost_button("Revert"))
                            .clicked()
                        {
                            app.editor_text = app.editor_saved.clone();
                        }
                        if save {
                            app.editor_save(&rec.name);
                        }
                    });
                });
                ui.add_space(8.0);
                code_editor(ui, app, &root, &path, &rec.name);
            },
        );
    });
    if let Some(p) = open {
        if dirty {
            app.set_status(tr("Unsaved changes: save or revert first."), true);
        } else {
            app.editor_open(p);
        }
    }

    if let Some(target) = app.editor_confirm_delete.clone() {
        let rel = target
            .strip_prefix(&root)
            .unwrap_or(&target)
            .display()
            .to_string();
        let mut confirmed = false;
        let resp = egui::Modal::new(Id::new("editor_delete_modal"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(modal_frame())
            .show(ui.ctx(), |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(trf("Delete {}?", &[&rel])).size(16.0));
                ui.label(theme::caption(
                    "The file is removed from disk. This factory folder is not a git repository unless you made it one, so it may not be recoverable.",
                ));
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(theme::primary_button("Delete")).clicked() {
                        confirmed = true;
                    }
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        app.editor_confirm_delete = None;
                    }
                });
            });
        if confirmed {
            app.editor_confirm_delete = None;
            app.editor_delete(&target);
        } else if resp.should_close() {
            app.editor_confirm_delete = None;
        }
    }
}

const EDITOR_ID: &str = "factory_editor";
const DIAG_PANEL_H: f32 = 132.0;

fn line_start_char(text: &str, line: usize) -> usize {
    text.split('\n')
        .take(line.saturating_sub(1))
        .map(|l| l.chars().count() + 1)
        .sum()
}

fn set_editor_cursor(ctx: &egui::Context, char_idx: usize) {
    let id = Id::new(EDITOR_ID);
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(
            egui::text::CCursor::new(char_idx),
        )));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

fn apply_completion(ctx: &egui::Context, app: &mut LocalFactoryApp, item: &str) {
    let Some(c) = app.editor_completion.take() else {
        return;
    };
    let cursor = egui::TextEdit::load_state(ctx, Id::new(EDITOR_ID))
        .and_then(|s| s.cursor.char_range())
        .map_or(c.start, |r| r.primary.index)
        .max(c.start);
    let (b0, b1) = (
        editor::byte_at(&app.editor_text, c.start),
        editor::byte_at(&app.editor_text, cursor),
    );
    app.editor_text.replace_range(b0..b1, item);
    set_editor_cursor(ctx, c.start + item.chars().count());
    app.editor_lint_due = Some(std::time::Instant::now() + std::time::Duration::from_millis(400));
}

/// Text editor with YAML/Markdown colouring, line numbers, live factory validation and
/// Ctrl+Space completion of OFS keys and the factory's own names.
fn code_editor(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    root: &Path,
    path: &Path,
    factory_name: &str,
) {
    let ctx = ui.ctx().clone();
    let now = std::time::Instant::now();
    if let Some(due) = app.editor_lint_due {
        if now >= due {
            app.editor_lint();
        } else {
            ctx.request_repaint_after(due - now);
        }
    }

    let rel = path.strip_prefix(root).unwrap_or(path).to_path_buf();
    let error_lines: HashSet<usize> = app
        .editor_diagnostics
        .iter()
        .filter(|e| e.file == rel)
        .map(|e| e.line)
        .collect();
    let markdown = path.extension().is_some_and(|e| e == "md");
    let font = FontId::monospace(editor::FONT_SIZE);
    let row_h = ui.fonts(|f| f.row_height(&font));

    let mut trigger = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space));
    let mut accept: Option<String> = None;
    if let Some(c) = &mut app.editor_completion {
        let n = c.items.len();
        let (down, up, ok, esc) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
            )
        });
        if down {
            c.selected = (c.selected + 1) % n;
        }
        if up {
            c.selected = (c.selected + n - 1) % n;
        }
        if ok {
            accept = Some(c.items[c.selected].clone());
        }
        if esc {
            app.editor_completion = None;
        }
    }
    if let Some(item) = accept {
        apply_completion(&ctx, app, &item);
        trigger = false;
    }

    let mut scroll = ScrollArea::both()
        .id_salt("editor_text")
        .auto_shrink([false; 2])
        .max_height((ui.available_height() - DIAG_PANEL_H).max(160.0));
    if let Some(line) = app.editor_jump_line.take() {
        scroll = scroll.vertical_scroll_offset((line as f32 - 5.0).max(0.0) * row_h);
        set_editor_cursor(&ctx, line_start_char(&app.editor_text, line));
    }
    let output = scroll
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let mut gutter = egui::text::LayoutJob::default();
                for n in 1..=app.editor_text.split('\n').count() {
                    let color = if error_lines.contains(&n) {
                        theme::rose()
                    } else {
                        theme::text_muted()
                    };
                    gutter.append(
                        &format!("{n:>4}\n"),
                        0.0,
                        egui::text::TextFormat {
                            font_id: font.clone(),
                            color,
                            ..Default::default()
                        },
                    );
                }
                Frame::new()
                    .inner_margin(Margin {
                        left: 0,
                        right: 4,
                        top: 10,
                        bottom: 10,
                    })
                    .show(ui, |ui| ui.add(egui::Label::new(gutter).selectable(false)));
                let mut layouter = |ui: &Ui, text: &str, _wrap: f32| {
                    ui.fonts(|f| f.layout_job(editor::highlight(text, markdown, &error_lines)))
                };
                TextEdit::multiline(&mut app.editor_text)
                    .id(Id::new(EDITOR_ID))
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(30)
                    .margin(Margin::symmetric(12, 10))
                    .layouter(&mut layouter)
                    .show(ui)
            })
            .inner
        })
        .inner;

    let changed = output.response.changed();
    if changed {
        app.editor_lint_due = Some(now + std::time::Duration::from_millis(400));
    }
    if let Some(cursor) = output.cursor_range.map(|r| r.primary.ccursor.index) {
        let (start, word) = editor::word_before(&app.editor_text, cursor);
        let auto = changed
            && editor::in_yaml(&app.editor_text, cursor, markdown)
            && (app.editor_completion.is_some() || word.chars().count() >= 2);
        if trigger || auto {
            let factory = app.get_loaded_factory(factory_name);
            let items = editor::completions(factory, &word);
            app.editor_completion = (!items.is_empty()).then_some(Completion {
                items,
                selected: 0,
                start,
            });
        } else if app
            .editor_completion
            .as_ref()
            .is_some_and(|c| c.start != start)
        {
            app.editor_completion = None;
        }
        if let Some(c) = &app.editor_completion {
            let caret = output
                .galley
                .pos_from_ccursor(egui::text::CCursor::new(cursor));
            let pos = output.galley_pos + caret.left_bottom().to_vec2() + Vec2::new(0.0, 2.0);
            let mut clicked = None;
            egui::Area::new(Id::new("editor_completion"))
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .show(&ctx, |ui| {
                    Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(200.0);
                        for (i, item) in c.items.iter().enumerate() {
                            let label = RichText::new(item).font(font.clone());
                            if ui.selectable_label(i == c.selected, label).clicked() {
                                clicked = Some(item.clone());
                            }
                        }
                    });
                });
            if let Some(item) = clicked {
                apply_completion(&ctx, app, &item);
            }
        }
    }

    diagnostics_panel(ui, app, root, &rel);
}

fn diagnostics_panel(ui: &mut Ui, app: &mut LocalFactoryApp, root: &Path, rel: &Path) {
    ui.add_space(8.0);
    let mut jump: Option<(PathBuf, usize)> = None;
    theme::inset_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        if app.editor_lint_generation > 0 && app.editor_diagnostics.is_empty() {
            ui.label(RichText::new(tr("✓ Factory is valid")).color(theme::emerald()));
            return;
        }
        ui.label(theme::muted(&trf(
            "Problems ({})",
            &[&app.editor_diagnostics.len()],
        )));
        ScrollArea::vertical()
            .id_salt("editor_diags")
            .max_height(DIAG_PANEL_H - 44.0)
            .show(ui, |ui| {
                let mut diags: Vec<&crate::ofs::ValidationError> =
                    app.editor_diagnostics.iter().collect();
                diags.sort_by_key(|e| (e.file != rel, e.file.clone(), e.line));
                for e in diags {
                    let place = if e.file == rel {
                        trf("line {}", &[&e.line])
                    } else {
                        format!("{}:{}", e.file.display(), e.line)
                    };
                    let text = RichText::new(format!("•  {place}  {}", e.message))
                        .font(FontId::monospace(12.0))
                        .color(if e.file == rel {
                            theme::rose()
                        } else {
                            theme::text_secondary()
                        });
                    if ui
                        .add(egui::Label::new(text).sense(Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        jump = Some((e.file.clone(), e.line));
                    }
                }
            });
    });
    if let Some((file, line)) = jump {
        if file.as_path() != rel {
            if app.editor_text != app.editor_saved {
                app.set_status(tr("Unsaved changes: save or revert first."), true);
                return;
            }
            app.editor_open(root.join(&file));
        }
        app.editor_jump_line = Some(line.max(1));
    }
}

enum TreeAction {
    Toggle(PathBuf),
    Open(PathBuf),
    Start(TreeEdit),
    Delete(PathBuf),
    Commit,
    Cancel,
}

const TREE_ROW: f32 = 24.0;
const TREE_INDENT: f32 = 14.0;

fn file_tree(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    dir: &Path,
    depth: usize,
    actions: &mut Vec<TreeAction>,
) {
    if matches!(&app.editor_pending, Some(TreeEdit::NewFile(d) | TreeEdit::NewFolder(d)) if d == dir)
    {
        let is_dir = matches!(app.editor_pending, Some(TreeEdit::NewFolder(_)));
        tree_name_input(ui, app, depth, is_dir, actions);
    }
    let children: Vec<(PathBuf, bool)> = app
        .editor_entries
        .iter()
        .filter(|(p, _)| p.parent() == Some(dir))
        .cloned()
        .collect();
    for (path, is_dir) in children {
        if app.editor_pending.as_ref() == Some(&TreeEdit::Rename(path.clone())) {
            tree_name_input(ui, app, depth, is_dir, actions);
        } else {
            let expanded = app.editor_expanded.contains(&path);
            let selected = app.editor_file.as_ref() == Some(&path);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let resp = tree_row(ui, depth, is_dir, expanded, &name, selected);
            if resp.clicked() {
                actions.push(if is_dir {
                    TreeAction::Toggle(path.clone())
                } else {
                    TreeAction::Open(path.clone())
                });
            }
            resp.context_menu(|ui| {
                if is_dir {
                    if ui.button(tr("New file")).clicked() {
                        actions.push(TreeAction::Start(TreeEdit::NewFile(path.clone())));
                        ui.close_menu();
                    }
                    if ui.button(tr("New folder")).clicked() {
                        actions.push(TreeAction::Start(TreeEdit::NewFolder(path.clone())));
                        ui.close_menu();
                    }
                    ui.separator();
                }
                if ui.button(tr("Rename")).clicked() {
                    actions.push(TreeAction::Start(TreeEdit::Rename(path.clone())));
                    ui.close_menu();
                }
                if ui
                    .button(RichText::new(tr("Delete")).color(theme::rose()))
                    .clicked()
                {
                    actions.push(TreeAction::Delete(path.clone()));
                    ui.close_menu();
                }
            });
        }
        if is_dir && app.editor_expanded.contains(&path) {
            file_tree(ui, app, &path, depth + 1, actions);
        }
    }
}

fn tree_guides(ui: &Ui, rect: Rect, depth: usize) {
    for level in 0..depth {
        let x = rect.left() + 10.0 + level as f32 * TREE_INDENT;
        ui.painter().line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0_f32, theme::border()),
        );
    }
}

fn tree_icon(painter: &egui::Painter, center: Pos2, is_dir: bool, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    if is_dir {
        let body = Rect::from_center_size(center + Vec2::new(0.0, 1.0), Vec2::new(13.0, 9.0));
        painter.rect_stroke(body, 2, stroke, egui::StrokeKind::Middle);
        painter.line_segment(
            [
                body.left_top() + Vec2::new(1.0, 0.0),
                body.left_top() + Vec2::new(2.0, -2.5),
            ],
            stroke,
        );
        painter.line_segment(
            [
                body.left_top() + Vec2::new(2.0, -2.5),
                body.left_top() + Vec2::new(5.5, -2.5),
            ],
            stroke,
        );
        painter.line_segment(
            [
                body.left_top() + Vec2::new(5.5, -2.5),
                body.left_top() + Vec2::new(6.5, 0.0),
            ],
            stroke,
        );
    } else {
        let body = Rect::from_center_size(center, Vec2::new(10.0, 13.0));
        painter.rect_stroke(body, 2, stroke, egui::StrokeKind::Middle);
        for dy in [-1.5, 1.5] {
            painter.line_segment(
                [
                    Pos2::new(body.left() + 2.5, center.y + dy),
                    Pos2::new(body.right() - 2.5, center.y + dy),
                ],
                Stroke::new(1.0_f32, color),
            );
        }
    }
}

fn tree_row(
    ui: &mut Ui,
    depth: usize,
    is_dir: bool,
    expanded: bool,
    name: &str,
    selected: bool,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), TREE_ROW), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(
            rect,
            theme::RADIUS_CONTROL,
            theme::accent().gamma_multiply(0.16),
        );
    } else if resp.hovered() {
        painter.rect_filled(rect, theme::RADIUS_CONTROL, theme::bg_hover());
    }
    tree_guides(ui, rect, depth);
    let mut x = rect.left() + 4.0 + depth as f32 * TREE_INDENT;
    let cy = rect.center().y;
    if is_dir {
        let c = Pos2::new(x + 6.0, cy);
        let pts = if expanded {
            vec![
                c + Vec2::new(-3.5, -2.0),
                c + Vec2::new(3.5, -2.0),
                c + Vec2::new(0.0, 2.5),
            ]
        } else {
            vec![
                c + Vec2::new(-2.0, -3.5),
                c + Vec2::new(2.5, 0.0),
                c + Vec2::new(-2.0, 3.5),
            ]
        };
        painter.add(egui::Shape::convex_polygon(
            pts,
            theme::text_muted(),
            Stroke::NONE,
        ));
    }
    x += 14.0;
    let color = if selected {
        theme::accent()
    } else {
        theme::text_muted()
    };
    tree_icon(painter, Pos2::new(x + 7.0, cy), is_dir, color);
    x += 20.0;
    let text_color = if selected {
        theme::accent()
    } else if resp.hovered() {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    painter.text(
        Pos2::new(x, cy),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.0),
        text_color,
    );
    resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, name));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn tree_name_input(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    depth: usize,
    is_dir: bool,
    actions: &mut Vec<TreeAction>,
) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), TREE_ROW + 2.0),
        Sense::hover(),
    );
    tree_guides(ui, rect, depth);
    let left = rect.left() + 18.0 + depth as f32 * TREE_INDENT;
    tree_icon(
        ui.painter(),
        Pos2::new(left + 7.0, rect.center().y),
        is_dir,
        theme::accent(),
    );
    let field = Rect::from_min_max(
        Pos2::new(left + 18.0, rect.top() + 1.0),
        Pos2::new(rect.right(), rect.bottom() - 1.0),
    );
    let resp = ui.put(
        field,
        TextEdit::singleline(&mut app.editor_pending_name)
            .font(FontId::proportional(13.0))
            .margin(Margin::symmetric(6, 2))
            .hint_text(tr(if is_dir {
                "folder name"
            } else {
                "file-name.md"
            })),
    );
    if resp.lost_focus() {
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        actions.push(if enter {
            TreeAction::Commit
        } else {
            TreeAction::Cancel
        });
    } else {
        resp.request_focus();
    }
}

fn render_github_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let factory_name = app.active_factory_record().map(|f| f.name.clone());
    let repo_names: Vec<String> = factory_name
        .as_deref()
        .and_then(|n| app.get_loaded_factory(n))
        .map(|f| f.repo_names().into_iter().map(str::to_string).collect())
        .unwrap_or_default();
    let selected_repo: Option<String> = factory_name.as_ref().and_then(|n| {
        let picked = app.github_repo.get(n).cloned();
        match picked {
            Some(r) if repo_names.is_empty() || repo_names.contains(&r) => Some(r),
            _ => repo_names.first().cloned(),
        }
    });
    let cache_key = factory_name
        .as_deref()
        .map(|n| LocalFactoryApp::github_key(n, selected_repo.as_deref()));
    let loading = cache_key
        .as_ref()
        .is_some_and(|k| app.github_loading.contains(k));
    let mut refresh = false;
    ui.horizontal(|ui| {
        page_title(ui, "GitHub", "Pull requests and branch health");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if loading {
                trf(
                    "Loading{}",
                    &[&".".repeat(1 + (fx::time(ui.ctx()) * 3.0) as usize % 3)],
                )
            } else {
                format!("↻  {}", tr("Refresh"))
            };
            if ui
                .add_enabled(
                    !loading && factory_name.is_some(),
                    theme::ghost_button(&label),
                )
                .clicked()
            {
                refresh = true;
            }
        });
    });
    let Some(name) = factory_name else {
        empty_state(
            ui,
            "No factory",
            "Register a factory, then launch a run to see it here.",
        );
        return;
    };
    if app.factories.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            let names: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
            for n in names {
                if chip(ui, Some(&n), &n, n == name) {
                    app.selected_factory_name = Some(n);
                }
            }
        });
        ui.add_space(8.0);
    }
    if repo_names.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::muted("Repository"));
            for r in &repo_names {
                if chip(ui, None, r, selected_repo.as_deref() == Some(r.as_str())) {
                    app.github_repo.insert(name.clone(), r.clone());
                }
            }
        });
        ui.add_space(8.0);
    }
    let key = cache_key.unwrap_or_else(|| name.clone());
    let stale = app
        .github_fetched
        .get(&key)
        .is_none_or(|t| t.elapsed() > GITHUB_REFRESH);
    if refresh || (stale && !loading) {
        app.refresh_github(&name, selected_repo.as_deref());
    }

    let snap = match app.github.get(&key) {
        None => {
            ui.label(theme::caption(&trf("Loading{}", &[&"..."])));
            return;
        }
        Some(Err(e)) => {
            empty_state(ui, "GitHub unavailable", e);
            return;
        }
        Some(Ok(snap)) => snap.clone(),
    };

    ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
        ui.horizontal(|ui| {
            logo(ui, "github", 20.0);
            if ui.link(RichText::new(&snap.repo).size(15.0)).clicked() {
                open_url(&format!("https://github.com/{}", snap.repo));
            }
        });
        ui.add_space(GAP);

        theme::section_card(ui, Some("Branches"), |ui| {
            for b in &snap.branches {
                branch_row(ui, b);
                ui.add_space(4.0);
                divider(ui);
                ui.add_space(4.0);
            }
            ui.label(theme::muted("Track more branches (main, staging...) with x-github.branches in factory.yaml."));
        });
        ui.add_space(GAP);

        theme::section_card(ui, Some("Open pull requests"), |ui| {
            if snap.prs.is_empty() {
                ui.label(theme::caption("No open pull request."));
            }
            for pr in &snap.prs {
                pr_row(ui, pr);
                ui.add_space(4.0);
                divider(ui);
                ui.add_space(4.0);
            }
        });
    });
}

fn branch_row(ui: &mut Ui, b: &github::BranchState) {
    let state = b.ci.as_ref().map(|r| r.state.as_str()).unwrap_or("");
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        let color = if b.commit.is_none() {
            theme::status_idle()
        } else {
            ci_color(state)
        };
        fx::status_dot(
            ui.ctx(),
            ui.painter(),
            rect.center(),
            color,
            matches!(state, "in_progress" | "queued"),
        );
        ui.label(
            RichText::new(&b.name)
                .font(FontId::monospace(13.5))
                .color(theme::text_primary()),
        );
        let Some(c) = &b.commit else {
            ui.label(theme::caption("Branch not found"));
            return;
        };
        if ui
            .link(RichText::new(&c.sha).font(FontId::monospace(12.0)))
            .clicked()
        {
            open_url(&c.url);
        }
        ui.label(RichText::new(truncate(&c.message, 60)).size(12.5));
        ui.label(theme::muted(&format!(
            "{} · {}",
            c.author,
            theme::time_ago(&c.date)
        )));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &b.ci {
            Some(run) => {
                if ui
                    .link(
                        RichText::new(tr(&run.state))
                            .size(12.5)
                            .color(ci_color(&run.state)),
                    )
                    .clicked()
                {
                    open_url(&run.url);
                }
                ui.label(theme::muted(&run.workflow));
            }
            None => {
                ui.label(theme::muted("No workflow run"));
            }
        });
    });
}

fn pr_row(ui: &mut Ui, pr: &github::PullRequest) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
        fx::status_dot(
            ui.ctx(),
            ui.painter(),
            rect.center(),
            ci_color(pr.checks),
            pr.checks == "pending",
        );
        ui.label(theme::muted(&format!("#{}", pr.number)));
        if ui
            .link(RichText::new(truncate(&pr.title, 70)).size(13.0))
            .clicked()
        {
            open_url(&pr.url);
        }
        if pr.draft {
            theme::badge_pill(ui, "draft", theme::text_muted(), theme::bg_elevated());
        }
        if !pr.review.is_empty() {
            let color = match pr.review.as_str() {
                "APPROVED" => theme::emerald(),
                "CHANGES_REQUESTED" => theme::rose(),
                _ => theme::amber(),
            };
            theme::badge_pill(ui, &pr.review, color, theme::alpha(color, 32));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(theme::muted(&trf(
                "updated {}",
                &[&theme::time_ago(&pr.updated_at)],
            )));
            ui.label(theme::muted(&pr.author));
            ui.label(
                RichText::new(truncate(&pr.head, 28))
                    .font(FontId::monospace(11.5))
                    .color(theme::text_secondary()),
            );
            if !pr.checks.is_empty() {
                ui.label(
                    RichText::new(tr(pr.checks))
                        .size(12.0)
                        .color(ci_color(pr.checks)),
                );
            }
        });
    });
}

fn ci_color(state: &str) -> Color32 {
    match state {
        "success" | "passing" => theme::emerald(),
        "failure" | "failing" | "cancelled" | "timed_out" | "startup_failure" => theme::rose(),
        "in_progress" | "queued" | "pending" | "waiting" | "requested" => theme::amber(),
        _ => theme::status_idle(),
    }
}

fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(target_os = "macos"))]
    let program = "xdg-open";
    let _ = std::process::Command::new(program).arg(url).spawn();
}

fn icon_source(name: &str) -> egui::ImageSource<'static> {
    match name {
        "house" => egui::include_image!("../../assets/icons/lucide/house.svg"),
        "folder" => egui::include_image!("../../assets/icons/lucide/folder.svg"),
        "monitor" => egui::include_image!("../../assets/icons/lucide/monitor.svg"),
        "map" => egui::include_image!("../../assets/icons/lucide/map.svg"),
        "octagon-alert" => egui::include_image!("../../assets/icons/lucide/octagon-alert.svg"),
        "chart-column" => egui::include_image!("../../assets/icons/lucide/chart-column.svg"),
        "flag" => egui::include_image!("../../assets/icons/lucide/flag.svg"),
        "sparkles" => egui::include_image!("../../assets/icons/lucide/sparkles.svg"),
        "file-pen" => egui::include_image!("../../assets/icons/lucide/file-pen.svg"),
        "search" => egui::include_image!("../../assets/icons/lucide/search.svg"),
        "plus" => egui::include_image!("../../assets/icons/lucide/plus.svg"),
        "settings" => egui::include_image!("../../assets/icons/lucide/settings.svg"),
        "check" => egui::include_image!("../../assets/icons/lucide/check.svg"),
        "refresh-cw" => egui::include_image!("../../assets/icons/lucide/refresh-cw.svg"),
        "play" => egui::include_image!("../../assets/icons/lucide/play.svg"),
        "chevron-down" => egui::include_image!("../../assets/icons/lucide/chevron-down.svg"),
        "chevron-right" => egui::include_image!("../../assets/icons/lucide/chevron-right.svg"),
        "layout-grid" => egui::include_image!("../../assets/icons/lucide/layout-grid.svg"),
        "github" => egui::include_image!("../../assets/icons/github.svg"),
        _ => egui::include_image!("../../assets/icons/lucide/file.svg"),
    }
}

/// `theme::primary_button` or `theme::ghost_button` with a 14 px icon before the label.
fn icon_button(name: &str, text: &str, primary: bool) -> egui::Button<'static> {
    let (fg, fill, stroke) = if primary {
        (
            theme::text_on_accent(),
            theme::accent_strong(),
            Stroke::NONE,
        )
    } else {
        (
            theme::text_primary(),
            theme::bg_elevated(),
            Stroke::new(1.0_f32, theme::border_control()),
        )
    };
    egui::Button::image_and_text(
        icon_image(name, 14.0, theme::text_secondary()),
        RichText::new(tr(text).to_string()).color(fg).size(13.0),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
    .min_size(Vec2::new(0.0, 34.0))
}

/// Lucide icons are drawn white, so the tint gives them their color.
fn icon_image(name: &str, size: f32, color: Color32) -> egui::Image<'static> {
    egui::Image::new(icon_source(name))
        .tint(color)
        .fit_to_exact_size(Vec2::splat(size))
}

fn paint_icon(ui: &Ui, name: &str, rect: Rect, color: Color32) {
    egui::Image::new(icon_source(name))
        .tint(color)
        .paint_at(ui, rect);
}

fn icon(ui: &mut Ui, name: &str, size: f32, color: Color32) {
    ui.add(icon_image(name, size, color));
}

fn logo_source(name: &str) -> Option<egui::ImageSource<'static>> {
    Some(match name {
        "claude" => egui::include_image!("../../assets/icons/claude.svg"),
        "antigravity" => egui::include_image!("../../assets/icons/antigravity.svg"),
        "gemini" => egui::include_image!("../../assets/icons/gemini.svg"),
        "openai" => egui::include_image!("../../assets/icons/openai.svg"),
        "ollama" => egui::include_image!("../../assets/icons/ollama.svg"),
        "github" => egui::include_image!("../../assets/icons/github.svg"),
        _ => return None,
    })
}

fn logo(ui: &mut Ui, name: &str, size: f32) {
    match logo_source(name) {
        Some(src) => {
            ui.add(egui::Image::new(src).fit_to_exact_size(Vec2::splat(size)));
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
            avatar(ui.painter(), rect.center(), size / 2.0, name);
        }
    }
}

fn scoped_runs(app: &LocalFactoryApp) -> Vec<RunRecord> {
    app.filtered_runs().into_iter().cloned().collect()
}

fn visible_runs(app: &LocalFactoryApp) -> Vec<RunRecord> {
    let q = app.search_query.trim().to_lowercase();
    scoped_runs(app)
        .into_iter()
        .filter(|r| {
            q.is_empty()
                || r.task.to_lowercase().contains(&q)
                || r.factory_name.to_lowercase().contains(&q)
                || r.current_stage
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&q)
                || r.id.starts_with(&q)
        })
        .collect()
}

fn run_ratio(app: &LocalFactoryApp, run_id: &str) -> Option<f32> {
    let scores: Vec<&ScoreRecord> = app.scores.iter().filter(|s| s.run_id == run_id).collect();
    aggregate_run_score(&scores).and_then(|(s, m)| (m > 0.0).then(|| (s / m) as f32))
}

/// Chronological (oldest first) score ratios of a factory's scored runs.
fn factory_history(app: &LocalFactoryApp, factory: &str) -> Vec<(String, f32)> {
    app.runs
        .iter()
        .rev()
        .filter(|r| r.factory_name == factory)
        .filter_map(|r| run_ratio(app, &r.id).map(|v| (r.id.clone(), v)))
        .collect()
}

fn factory_average(app: &LocalFactoryApp, factory: &str) -> Option<f32> {
    let values: Vec<f32> = factory_history(app, factory)
        .into_iter()
        .map(|(_, v)| v)
        .collect();
    mean(&values)
}

fn stage_names(app: &LocalFactoryApp, factory: &str) -> Vec<String> {
    app.get_loaded_factory(factory)
        .and_then(|f| f.blueprint.as_ref())
        .map(|bp| flow_order(bp).into_iter().map(|s| s.name.clone()).collect())
        .unwrap_or_default()
}

fn entered_stages(app: &LocalFactoryApp, run_id: &str) -> HashSet<String> {
    let mut set: HashSet<String> = app
        .stage_events
        .get(run_id)
        .map(|events| {
            events
                .iter()
                .filter(|e| e.kind == "enter")
                .map(|e| e.stage.clone())
                .collect()
        })
        .unwrap_or_default();
    if let Some(stage) = app.run_by_id(run_id).and_then(|r| r.current_stage.clone()) {
        set.insert(stage);
    }
    set
}

fn mean(values: &[f32]) -> Option<f32> {
    (!values.is_empty()).then(|| values.iter().sum::<f32>() / values.len() as f32)
}

fn ratio_of(score: f64, max: f64) -> f32 {
    if max > 0.0 {
        (score / max).clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

pub fn delta_color(delta: f64, higher_is_better: bool) -> Color32 {
    if delta.abs() < 1e-9 {
        return theme::text_secondary();
    }
    if (delta > 0.0) == higher_is_better {
        theme::status_done()
    } else {
        theme::status_failed()
    }
}

pub fn format_signed_cost(delta: f64) -> String {
    if delta < 0.0 {
        format!("-${:.4}", delta.abs())
    } else {
        format!("+${delta:.4}")
    }
}

pub fn diff_line_color(line: &str) -> Color32 {
    if line.starts_with('+') && !line.starts_with("+++") {
        theme::status_done()
    } else if line.starts_with('-') && !line.starts_with("---") {
        theme::status_failed()
    } else if line.starts_with("@@") {
        theme::teal()
    } else if line.starts_with("diff --git") || line.starts_with("+++") || line.starts_with("---") {
        theme::accent()
    } else {
        theme::text_secondary()
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_color_respects_direction() {
        assert_eq!(delta_color(0.5, true), theme::status_done());
        assert_eq!(delta_color(-0.5, true), theme::status_failed());
        assert_eq!(delta_color(-0.02, false), theme::status_done());
        assert_eq!(delta_color(0.02, false), theme::status_failed());
        assert_eq!(delta_color(0.0, true), theme::text_secondary());
    }

    #[test]
    fn diff_line_colors_classify_unified_diff() {
        assert_eq!(diff_line_color("+added line"), theme::status_done());
        assert_eq!(diff_line_color("-removed line"), theme::status_failed());
        assert_eq!(diff_line_color("diff --git a/x b/x"), theme::accent());
        assert_eq!(diff_line_color(" context"), theme::text_secondary());
    }

    #[test]
    fn truncates_long_labels_cleanly() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("hello world", 5), "hello…");
    }

    #[test]
    fn every_logo_is_embedded_and_parses() {
        for name in harness::HARNESSES
            .iter()
            .map(|h| h.logo)
            .filter(|l| !l.is_empty())
            .chain(["ollama", "github"])
        {
            let Some(egui::ImageSource::Bytes { bytes, .. }) = logo_source(name) else {
                panic!("no embedded logo for {name}");
            };
            let img = egui_extras::image::load_svg_bytes(&bytes).unwrap();
            assert!(img.pixels.iter().any(|p| p.a() > 0), "{name} renders blank");
        }
    }

    #[test]
    fn mean_handles_empty() {
        assert_eq!(mean(&[]), None);
        assert_eq!(mean(&[0.5, 1.0]), Some(0.75));
    }
}
