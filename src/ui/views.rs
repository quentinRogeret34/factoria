use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{
    Align, Align2, Color32, ComboBox, CornerRadius, FontId, Frame, Id, Layout, Margin, Pos2, Rect,
    RichText, Role, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, WidgetInfo,
};

use crate::bench::BenchSide;
use crate::db::LocalScheduleRecord;
use crate::db::{BenchResultRecord, GateRecord, ImproveProposalRecord, RunRecord, ScoreRecord};
use crate::harness;
use crate::improve::{ChangedFileStat, TaskDelta};
use crate::ofs::{
    BenchmarkSuite, BenchmarkTask, BlueprintConfig, CronExpr, Factory, StageConfig,
    StartingRepoRef, WorktreeCleanup, DEFAULT_BLUEPRINT,
};
use crate::runner;
use crate::scorers::{ScoreOutput, Violation};
use crate::ui::app::{
    aggregate_run_score, ordered_blueprint_stages, short_id, BenchLiveState, Completion,
    DiscoverFilter, FolderPickerTarget, LocalFactoryApp, NavTab, RunHubTab, RunMode, TreeEdit,
    UpdateState, VersioningTab,
};
use crate::ui::editor;
use crate::ui::i18n::{tr, trf};
use crate::ui::settings::{ForgeAuthMode, ForgeKind, Profile};
use crate::ui::{fx, github, terminal_widget, theme};

const SIDEBAR_WIDTH: f32 = 240.0;
const SIDEBAR_COLLAPSED_WIDTH: f32 = 72.0;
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

type NavEntry = (NavTab, &'static str, &'static str, Option<(usize, Color32)>);

const PROJECTS_MIN_HEIGHT: f32 = 90.0;

pub fn render_sidebar(root: &mut Ui, app: &mut LocalFactoryApp) {
    let ctx = &root.ctx().clone();
    let terminal_shown = app.selected_tab == NavTab::Terminal
        || (app.selected_tab == NavTab::Run && app.run_hub_tab == RunHubTab::Terminal);
    let allow_shortcut =
        !ctx.egui_wants_keyboard_input() && (cfg!(target_os = "macos") || !terminal_shown);
    if allow_shortcut && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B)) {
        app.toggle_sidebar();
    }

    let collapsed = app.settings.sidebar_collapsed;
    let pending_gates = app.pending_gate_count();
    let active_sessions = active_session_ids(app).len();
    let groups: [(&str, Vec<NavEntry>); 3] = [
        (
            "Execution",
            vec![
                (NavTab::Runs, "house", "Dashboard", None),
                (
                    NavTab::Terminal,
                    "square-terminal",
                    "Sessions",
                    (active_sessions > 0).then_some((active_sessions, theme::text_secondary())),
                ),
                (
                    NavTab::Gates,
                    "shield-check",
                    "Gates",
                    (pending_gates > 0).then_some((pending_gates, theme::amber())),
                ),
                (NavTab::Scheduler, "calendar-clock", "Scheduler", None),
            ],
        ),
        (
            "Design",
            vec![
                (NavTab::Blueprint, "workflow", "Plans", None),
                (NavTab::Editor, "file", "Files", None),
                (NavTab::GitHub, "git-branch", "Versioning", None),
            ],
        ),
        (
            "Quality",
            vec![
                (NavTab::Scores, "chart-column", "Scores", None),
                (NavTab::Bench, "flag", "Benchmarks", None),
                (NavTab::Improve, "sparkles", "Improve", None),
            ],
        ),
    ];

    let mut archive_req: Option<String> = None;

    egui::Panel::left("nav_sidebar")
        .resizable(false)
        .exact_size(if collapsed {
            SIDEBAR_COLLAPSED_WIDTH
        } else {
            SIDEBAR_WIDTH
        })
        .frame(
            Frame::new()
                .fill(theme::bg_sidebar())
                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                .inner_margin(Margin::symmetric(12, 20)),
        )
        .show(root, |ui| {
            #[cfg(target_os = "macos")]
            ui.add_space(28.0);
            if collapsed {
                brand_compact(ui, app.daemon_alive);
                ui.add_space(14.0);

                let proj_rows = app.factories.len().clamp(1, 4) as f32;
                let projects_h = 16.0 + 38.0 * proj_rows + 38.0;
                let menu_h = (ui.available_height() - projects_h - 12.0).max(80.0);
                ScrollArea::vertical()
                    .id_salt("sidebar_menu_collapsed")
                    .max_height(menu_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (idx, (_, items)) in groups.iter().enumerate() {
                            if idx > 0 {
                                ui.add_space(5.0);
                                let y = ui.cursor().top();
                                let cx = ui.max_rect().center().x;
                                ui.painter().hline(
                                    (cx - 12.0)..=(cx + 12.0),
                                    y,
                                    Stroke::new(1.0_f32, theme::border_subtle()),
                                );
                                ui.add_space(6.0);
                            }
                            for (tab, icon, label, badge) in items {
                                let selected = app.selected_tab == *tab
                                    || (*tab == NavTab::Runs && app.selected_tab == NavTab::Run);
                                if nav_item_compact(ui, selected, icon, label, *badge) {
                                    app.selected_tab = *tab;
                                }
                            }
                        }
                    });

                let rest = ui.available_height() - projects_h;
                if rest > 0.0 {
                    ui.add_space(rest);
                }
                let line = ui.cursor().top();
                ui.painter().hline(
                    ui.max_rect().x_range().expand(12.0),
                    line,
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                ui.add_space(10.0);

                let proj_scroll_h = (ui.available_height() - 40.0).max(36.0);
                ScrollArea::vertical()
                    .id_salt("sidebar_projects_collapsed")
                    .max_height(proj_scroll_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let names: Vec<String> =
                            app.factories.iter().map(|f| f.name.clone()).collect();
                        for name in names {
                            let plans = app
                                .get_loaded_factory(&name)
                                .map(|f| f.blueprint_names().len())
                                .unwrap_or(0);
                            let live = app
                                .runs
                                .iter()
                                .filter(|r| {
                                    r.factory_name == name && theme::is_live_status(&r.status)
                                })
                                .count();
                            let avg = factory_average(app, &name);
                            let selected =
                                app.selected_factory_name.as_deref() == Some(name.as_str());
                            let (clicked, archive) =
                                project_row_compact(ui, &name, selected, plans, live, avg);
                            if clicked {
                                if selected {
                                    app.selected_factory_name = None;
                                } else {
                                    select_project(app, &name);
                                }
                            }
                            if archive {
                                archive_req = Some(name);
                            }
                        }
                    });
                ui.add_space(2.0);
                if nav_item_compact(
                    ui,
                    app.selected_tab == NavTab::Projects,
                    "folder",
                    "Manage projects",
                    None,
                ) {
                    app.selected_tab = NavTab::Projects;
                }
                return;
            }

            brand(ui, app.daemon_alive);
            ui.add_space(14.0);

            let default_projects_h = 30.0 + 46.0 * app.factories.len().clamp(1, 4) as f32;
            let max_projects_h = (ui.available_height() * 0.7).max(PROJECTS_MIN_HEIGHT);
            let projects_h = app
                .settings
                .sidebar_projects_height
                .unwrap_or(default_projects_h)
                .clamp(PROJECTS_MIN_HEIGHT, max_projects_h);
            let menu_h = (ui.available_height() - projects_h - 16.0).max(80.0);
            ScrollArea::vertical()
                .id_salt("sidebar_menu")
                .max_height(menu_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (title, items) in groups {
                        ui.add_space(8.0);
                        nav_group_label(ui, title);
                        for (tab, icon, label, badge) in items {
                            let selected = app.selected_tab == tab
                                || (tab == NavTab::Runs && app.selected_tab == NavTab::Run);
                            if nav_item(ui, selected, icon, label, badge) {
                                app.selected_tab = tab;
                            }
                        }
                    }
                });

            let rest = ui.available_height() - projects_h;
            if rest > 0.0 {
                ui.add_space(rest);
            }
            let line = ui.cursor().top();
            let x_range = ui.max_rect().x_range().expand(12.0);
            let handle = ui
                .interact(
                    egui::Rect::from_x_y_ranges(x_range, (line - 4.0)..=(line + 4.0)),
                    ui.scope_id().with("projects_resize"),
                    Sense::click_and_drag(),
                )
                .on_hover_cursor(egui::CursorIcon::ResizeVertical)
                .on_hover_text(tr("Drag to resize, double-click to reset"));
            if handle.dragged() {
                app.settings.sidebar_projects_height = Some(
                    (projects_h - handle.drag_delta().y).clamp(PROJECTS_MIN_HEIGHT, max_projects_h),
                );
            }
            if handle.drag_stopped() {
                app.set_sidebar_projects_height(app.settings.sidebar_projects_height);
            }
            if handle.double_clicked() {
                app.set_sidebar_projects_height(None);
            }
            let active = handle.hovered() || handle.dragged();
            ui.painter().hline(
                x_range,
                line,
                Stroke::new(
                    if active { 2.0_f32 } else { 1.0_f32 },
                    if active {
                        theme::border_control()
                    } else {
                        theme::border_subtle()
                    },
                ),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                nav_group_label(ui, "Projects");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if ui
                        .add(egui::Button::new(theme::muted("Manage")).frame(false))
                        .clicked()
                    {
                        app.selected_tab = NavTab::Projects;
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
                        WidgetInfo::labeled(Role::Button, true, tr("Sync workspace factories"))
                    });
                    if sync.clicked() {
                        app.sync_workspaces();
                    }
                });
            });
            ScrollArea::vertical()
                .id_salt("sidebar_projects")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let names: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
                    for name in names {
                        let plans = app
                            .get_loaded_factory(&name)
                            .map(|f| f.blueprint_names().len())
                            .unwrap_or(0);
                        let live = app
                            .runs
                            .iter()
                            .filter(|r| r.factory_name == name && theme::is_live_status(&r.status))
                            .count();
                        let avg = factory_average(app, &name);
                        let selected = app.selected_factory_name.as_deref() == Some(name.as_str());
                        let (clicked, archive) = project_row(ui, &name, selected, plans, live, avg);
                        if clicked {
                            if selected {
                                app.selected_factory_name = None;
                            } else {
                                select_project(app, &name);
                            }
                        }
                        if archive {
                            archive_req = Some(name);
                        }
                    }
                });
        });

    if let Some(name) = archive_req {
        app.open_archive_factory(&name);
    }
}

fn sidebar_toggle_button(ui: &mut Ui, collapsed: bool, size: Vec2) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = fx::tween(
        ui.ctx(),
        resp.id.with("hover"),
        if resp.hovered() { 1.0 } else { 0.0 },
        0.16,
    );
    let painter = ui.painter();
    let fill = theme::alpha(theme::bg_elevated(), (hover * 230.0) as u8);
    let stroke_color = theme::lerp_color(theme::border_subtle(), theme::border_control(), hover);
    painter.rect(
        rect,
        theme::RADIUS_CONTROL,
        fill,
        Stroke::new(1.0_f32, stroke_color),
        egui::StrokeKind::Inside,
    );
    let icon_name = if collapsed {
        "panel-left-open"
    } else {
        "panel-left-close"
    };
    let icon_color = theme::lerp_color(theme::text_secondary(), theme::text_primary(), hover);
    paint_icon(
        ui,
        icon_name,
        Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
        icon_color,
    );
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    let shortcut = if cfg!(target_os = "macos") {
        "⌘B"
    } else {
        "Ctrl+B"
    };
    let label = if collapsed {
        tr("Expand sidebar")
    } else {
        tr("Collapse sidebar")
    };
    let tip = if collapsed {
        trf("Expand sidebar ({})", &[&shortcut])
    } else {
        trf("Collapse sidebar ({})", &[&shortcut])
    };
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    resp.on_hover_text(tip).clicked()
}

fn brand_compact(ui: &mut Ui, daemon_alive: bool) {
    let (row, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
    let rect = Rect::from_center_size(row.center(), Vec2::splat(34.0));
    egui::Image::new(egui::include_image!("../../assets/logo/factoria-mark.svg"))
        .tint(theme::text_primary())
        .paint_at(ui, rect);
    let status = tr(if daemon_alive {
        "Daemon online"
    } else {
        "Daemon offline"
    });
    let dot = rect.min + Vec2::new(31.5, 34.5);
    ui.painter().circle(
        dot,
        5.5,
        if daemon_alive {
            theme::status_done()
        } else {
            theme::status_failed()
        },
        Stroke::new(2.5_f32, theme::bg_sidebar()),
    );
    resp.on_hover_text(format!("Factoria · {status}"))
        .widget_info(|| WidgetInfo::labeled(Role::Label, true, status));
}

fn nav_item_compact(
    ui: &mut Ui,
    selected: bool,
    icon: &str,
    label: &str,
    badge: Option<(usize, Color32)>,
) -> bool {
    let label = tr(label);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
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
            theme::RADIUS_CONTROL,
            Stroke::new(1.0_f32, theme::border()),
            egui::StrokeKind::Inside,
        );
    }
    let icon_color = if selected {
        theme::text_primary()
    } else {
        theme::lerp_color(theme::text_secondary(), theme::text_primary(), hover)
    };
    paint_icon(
        ui,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
        icon_color,
    );
    if let Some((_, color)) = badge {
        painter.circle(
            Pos2::new(rect.right() - 10.0, rect.top() + 9.0),
            4.0,
            color,
            Stroke::new(1.5_f32, theme::bg_sidebar()),
        );
    }
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    let tip = match badge {
        Some((count, _)) => format!("{label} ({count})"),
        None => label.to_string(),
    };
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &tip));
    resp.on_hover_text(tip).clicked()
}

fn project_row_compact(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    plans: usize,
    live: usize,
    avg: Option<f32>,
) -> (bool, bool) {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::click());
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
            theme::alpha(theme::bg_elevated(), (hover * 255.0) as u8),
        );
    }
    if selected {
        painter.rect_stroke(
            rect,
            theme::RADIUS_CONTROL,
            Stroke::new(1.0_f32, theme::border()),
            egui::StrokeKind::Inside,
        );
    }
    avatar(painter, rect.center(), 12.0, name);
    if live > 0 {
        fx::status_dot(
            ui.ctx(),
            painter,
            Pos2::new(rect.right() - 9.0, rect.top() + 9.0),
            theme::text_secondary(),
            true,
        );
    }
    let mut sub = plan_count_label(plans);
    if live > 0 {
        sub.push_str(&format!(" · {}", active_label(live)));
    } else if let Some(a) = avg {
        sub.push_str(&format!(" · {:.0}%", a * 100.0));
    }
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, format!("{name}, {sub}"))
    });
    let tip = if selected {
        format!("{name} ({sub})\n{}", tr("Click again to show all projects"))
    } else {
        format!("{name} ({sub})")
    };
    let mut archive = false;
    let resp = resp.on_hover_text(tip);
    resp.context_menu(|ui| {
        if ui
            .button(RichText::new(tr("Archive project…")).color(theme::rose()))
            .clicked()
        {
            archive = true;
            ui.close();
        }
    });
    (resp.clicked(), archive)
}

fn select_project(app: &mut LocalFactoryApp, name: &str) {
    app.selected_factory_name = Some(name.to_string());
    app.new_run_factory = name.to_string();
    app.new_run_repo.clear();
    if let Some(p) = app
        .get_loaded_factory(name)
        .and_then(|f| f.default_profile())
        .map(str::to_string)
    {
        if app.settings.profile(&p).is_some() {
            app.new_run_profile = p;
        }
    }
}

fn nav_group_label(ui: &mut Ui, title: &str) {
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(
            RichText::new(tr(title).to_uppercase())
                .font(theme::semibold(10.5))
                .color(theme::text_muted()),
        );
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
            .widget_info(|| WidgetInfo::labeled(Role::Label, true, status));
        ui.label(
            RichText::new("Factoria")
                .size(16.5)
                .color(theme::text_primary()),
        );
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
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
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
            theme::RADIUS_CONTROL,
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
        let pill = Rect::from_center_size(center, Vec2::new(10.0 + 7.0 * text.len() as f32, 18.0));
        painter.rect(
            pill,
            theme::RADIUS_CONTROL,
            theme::alpha(color, 24),
            Stroke::new(1.0_f32, theme::alpha(color, 140)),
            egui::StrokeKind::Inside,
        );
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
        WidgetInfo::selected(Role::Button, true, selected, name)
    });
    resp.clicked()
}

fn project_row(
    ui: &mut Ui,
    name: &str,
    selected: bool,
    plans: usize,
    live: usize,
    avg: Option<f32>,
) -> (bool, bool) {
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
            theme::alpha(theme::bg_elevated(), (hover * 255.0) as u8),
        );
    }
    if selected {
        painter.rect_stroke(
            rect,
            theme::RADIUS_CONTROL,
            Stroke::new(1.0_f32, theme::border()),
            egui::StrokeKind::Inside,
        );
    }
    avatar(
        painter,
        Pos2::new(rect.left() + 19.0, rect.center().y),
        11.0,
        name,
    );
    painter.text(
        Pos2::new(rect.left() + 39.0, rect.center().y - 7.0),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(13.0),
        if selected {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    let mut sub = plan_count_label(plans);
    if live > 0 {
        sub.push_str(&format!(" · {}", active_label(live)));
    } else if let Some(a) = avg {
        sub.push_str(&format!(" · {:.0}%", a * 100.0));
    }
    painter.text(
        Pos2::new(rect.left() + 39.0, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        &sub,
        FontId::proportional(11.0),
        theme::text_muted(),
    );
    if live > 0 {
        fx::status_dot(
            ui.ctx(),
            painter,
            Pos2::new(rect.right() - 14.0, rect.center().y),
            theme::text_secondary(),
            true,
        );
    }
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, format!("{name}, {sub}"))
    });
    let mut archive = false;
    let resp = resp.on_hover_text(if selected {
        tr("Click again to show all projects")
    } else {
        name
    });
    resp.context_menu(|ui| {
        if ui
            .button(RichText::new(tr("Archive project…")).color(theme::rose()))
            .clicked()
        {
            archive = true;
            ui.close();
        }
    });
    (resp.clicked(), archive)
}

fn active_label(n: usize) -> String {
    if n == 1 {
        tr("1 active").to_string()
    } else {
        trf("{} active", &[&n])
    }
}

fn plan_count_label(n: usize) -> String {
    if n == 1 {
        tr("1 plan").to_string()
    } else {
        trf("{} plans", &[&n])
    }
}

// Top bar

pub fn render_top_bar(root: &mut Ui, app: &mut LocalFactoryApp) {
    let ctx = &root.ctx().clone();
    egui::Panel::top("top_bar")
        .exact_size(52.0)
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(theme::bg_base())
                .inner_margin(Margin::symmetric(18, 9)),
        )
        .show(root, |ui| {
            // Without system decorations (and under the transparent macOS title bar), the empty part of this bar moves the window.
            let bar = ui.interact(
                ui.max_rect().expand(9.0),
                Id::unique("title_drag"),
                Sense::click_and_drag(),
            );
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            if bar.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if bar.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            let bar_rect = ui.max_rect().expand2(Vec2::new(18.0, 9.0));
            ui.painter().hline(
                bar_rect.x_range(),
                bar_rect.bottom() - 0.5,
                Stroke::new(1.0_f32, theme::border_subtle()),
            );
            ui.horizontal_centered(|ui| {
                if sidebar_toggle_button(ui, app.settings.sidebar_collapsed, Vec2::splat(34.0)) {
                    app.toggle_sidebar();
                }
                ui.add_space(4.0);
                palette_trigger(ui, app);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    #[cfg(not(target_os = "macos"))]
                    {
                        window_controls(ui, maximized);
                        ui.add_space(12.0);
                    }
                    if ui.add(icon_button("plus", "New run", true)).clicked() {
                        let shown_plan = app
                            .active_factory_record()
                            .map(|f| f.name.clone())
                            .and_then(|f| app.plan_by_factory.get(&f).map(|p| (f, p.clone())));
                        match shown_plan {
                            Some((f, p)) if app.selected_tab == NavTab::Blueprint => {
                                new_run_for_plan(app, &f, &p)
                            }
                            _ => open_new_run(app),
                        }
                    }
                    settings_popover(ui, app);
                    activity_indicator(ui, app);
                    update_button(ui, app);
                });
            });
        });
}

enum Jump {
    Project(String),
    Plan(String, String),
    Stage(String, String, String),
    Run(String),
}

/// Top bar field that opens the command palette; Cmd+K opens it too.
fn palette_trigger(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let shortcut = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K));
    let resp = Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_control()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                icon(ui, "search", 14.0, theme::text_muted());
                ui.add_sized(
                    Vec2::new(236.0, 34.0),
                    egui::Label::new(
                        RichText::new(tr("Go to a project, plan, run or stage..."))
                            .color(theme::text_muted()),
                    )
                    .truncate()
                    .selectable(false),
                );
                ui.allocate_ui(Vec2::new(48.0, 22.0), |ui| kbd(ui, palette_shortcut()));
            });
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr("Command palette")));
    if shortcut || resp.clicked() {
        app.palette_open = !app.palette_open || resp.clicked();
        app.palette_query.clear();
        app.palette_selected = 0;
    }
}

fn palette_shortcut() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘K"
    } else {
        "Ctrl K"
    }
}

enum Command {
    Jump(Jump),
    NewRun,
    NewProject,
    AddFactory,
    Tab(NavTab),
    ToggleSidebar,
    ToggleTheme,
    Settings,
}

struct PaletteItem {
    section: &'static str,
    icon: &'static str,
    label: String,
    detail: String,
    shortcut: Option<&'static str>,
    command: Command,
}

fn palette_items(app: &LocalFactoryApp, query: &str) -> Vec<PaletteItem> {
    let q = query.trim().to_lowercase();
    let mut items = Vec::new();
    if q.is_empty() {
        if let Some(f) = app.active_factory_record() {
            items.push(PaletteItem {
                section: "Recent",
                icon: "folder",
                label: f.name.clone(),
                detail: tr("Project").to_string(),
                shortcut: None,
                command: Command::Jump(Jump::Project(f.name.clone())),
            });
        }
        for r in app.runs.iter().take(3) {
            items.push(PaletteItem {
                section: "Recent",
                icon: "square-terminal",
                label: format!("#{} {}", short_id(&r.id), truncate(&r.task, 40)),
                detail: r.factory_name.clone(),
                shortcut: None,
                command: Command::Jump(Jump::Run(r.id.clone())),
            });
        }
    }
    let pending = app.pending_gate_count();
    let sidebar_shortcut = if cfg!(target_os = "macos") {
        "⌘B"
    } else {
        "Ctrl B"
    };
    let actions = [
        ("plus", "New run", String::new(), None, Command::NewRun),
        (
            "plus",
            "New project",
            String::new(),
            None,
            Command::NewProject,
        ),
        (
            "folder",
            "Add factory",
            String::new(),
            None,
            Command::AddFactory,
        ),
        (
            "shield-check",
            "Open gates",
            if pending > 0 {
                trf("{} pending", &[&pending])
            } else {
                String::new()
            },
            None,
            Command::Tab(NavTab::Gates),
        ),
        (
            "workflow",
            "Open plans",
            String::new(),
            None,
            Command::Tab(NavTab::Blueprint),
        ),
        (
            "flag",
            "Open benchmarks",
            String::new(),
            None,
            Command::Tab(NavTab::Bench),
        ),
        (
            if app.settings.sidebar_collapsed {
                "panel-left-open"
            } else {
                "panel-left-close"
            },
            if app.settings.sidebar_collapsed {
                "Expand sidebar"
            } else {
                "Collapse sidebar"
            },
            String::new(),
            Some(sidebar_shortcut),
            Command::ToggleSidebar,
        ),
        (
            "settings",
            if app.settings.light {
                "Switch to dark theme"
            } else {
                "Switch to light theme"
            },
            String::new(),
            None,
            Command::ToggleTheme,
        ),
        (
            "settings",
            "All settings",
            String::new(),
            None,
            Command::Settings,
        ),
    ];
    for (icon, label, detail, shortcut, command) in actions {
        let label = tr(label).to_string();
        if q.is_empty() || label.to_lowercase().contains(&q) {
            items.push(PaletteItem {
                section: "Actions",
                icon,
                label,
                detail,
                shortcut,
                command,
            });
        }
    }
    if !q.is_empty() {
        for (kind, label, detail, jump) in jump_results(app, &q) {
            items.push(PaletteItem {
                section: "Go to",
                icon: match kind {
                    "Project" => "folder",
                    "Plan" => "workflow",
                    "Run" => "square-terminal",
                    _ => "map",
                },
                label,
                detail: format!("{} · {detail}", tr(kind)),
                shortcut: None,
                command: Command::Jump(jump),
            });
        }
    }
    items
}

fn render_palette(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let mut items = palette_items(app, &app.palette_query);
    let (down, up, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
        )
    });
    let count = items.len();
    if count > 0 {
        if down {
            app.palette_selected = (app.palette_selected + 1) % count;
        }
        if up {
            app.palette_selected = (app.palette_selected + count - 1) % count;
        }
    }
    app.palette_selected = app.palette_selected.min(count.saturating_sub(1));
    let mut picked = enter.then_some(app.palette_selected).filter(|_| count > 0);
    let card = |stroke: Color32| {
        Frame::new()
            .fill(theme::bg_elevated())
            .stroke(Stroke::new(1.0_f32, stroke))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .shadow(egui::Shadow {
                offset: [0, 16],
                blur: 40,
                spread: 0,
                color: Color32::from_black_alpha(110),
            })
    };
    let resp = egui::Modal::new(Id::unique("command_palette"))
        .area(
            egui::Modal::default_area(Id::unique("command_palette"))
                .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 88.0)),
        )
        .backdrop_color(Color32::from_black_alpha(150))
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            ui.set_width(640.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            card(theme::border_control())
                .inner_margin(Margin::symmetric(16, 0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(52.0);
                        ui.spacing_mut().item_spacing.x = 12.0;
                        icon(ui, "search", 18.0, theme::text_muted());
                        let edit = ui.add(
                            TextEdit::singleline(&mut app.palette_query)
                                .frame(Frame::NONE)
                                .margin(Margin::ZERO)
                                .font(FontId::proportional(15.0))
                                .align(Align2::LEFT_CENTER)
                                .min_size(Vec2::new(0.0, 52.0))
                                .hint_text(
                                    RichText::new(tr("Type a command or search..."))
                                        .color(theme::text_muted()),
                                )
                                .desired_width(ui.available_width() - 48.0),
                        );
                        if !edit.has_focus() {
                            edit.request_focus();
                        }
                        if edit.changed() {
                            app.palette_selected = 0;
                        }
                        ui.allocate_ui(Vec2::new(48.0, 22.0), |ui| kbd(ui, tr("Esc")));
                    });
                });
            card(theme::border())
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if items.is_empty() {
                        ui.add_space(8.0);
                        ui.label(theme::caption("No match."));
                        ui.add_space(8.0);
                    }
                    ScrollArea::vertical()
                        .max_height((ui.ctx().content_rect().height() - 260.0).max(200.0))
                        .show(ui, |ui| {
                            let mut section = "";
                            for (i, item) in items.iter().enumerate() {
                                if item.section != section {
                                    if !section.is_empty() {
                                        ui.add_space(4.0);
                                        divider(ui);
                                    }
                                    section = item.section;
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        ui.label(
                                            RichText::new(tr(section))
                                                .font(theme::semibold(11.5))
                                                .color(theme::text_muted()),
                                        );
                                    });
                                }
                                let on = i == app.palette_selected;
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 40.0),
                                    Sense::click(),
                                );
                                resp.widget_info(|| {
                                    WidgetInfo::labeled(Role::Button, true, &item.label)
                                });
                                let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
                                if resp.hovered() && moved {
                                    app.palette_selected = i;
                                }
                                if on && (up || down) {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    picked = Some(i);
                                }
                                let (fg, sub) = if on {
                                    (theme::text_on_accent(), theme::text_on_accent())
                                } else {
                                    (theme::text_primary(), theme::text_muted())
                                };
                                let p = ui.painter();
                                if on {
                                    p.rect_filled(rect, theme::RADIUS_CARD, theme::accent());
                                } else if resp.hovered() {
                                    p.rect_filled(rect, theme::RADIUS_CARD, theme::bg_hover());
                                }
                                paint_icon(
                                    ui,
                                    item.icon,
                                    Rect::from_center_size(
                                        rect.left_center() + Vec2::new(20.0, 0.0),
                                        Vec2::splat(16.0),
                                    ),
                                    if on { fg } else { theme::text_secondary() },
                                );
                                let label = p.text(
                                    rect.left_center() + Vec2::new(40.0, 0.0),
                                    Align2::LEFT_CENTER,
                                    truncate(&item.label, 56),
                                    if on {
                                        theme::semibold(13.5)
                                    } else {
                                        FontId::proportional(13.5)
                                    },
                                    fg,
                                );
                                if !item.detail.is_empty() {
                                    p.text(
                                        label.right_center() + Vec2::new(10.0, 0.0),
                                        Align2::LEFT_CENTER,
                                        truncate(&item.detail, 36),
                                        FontId::proportional(12.0),
                                        sub,
                                    );
                                }
                                if let Some(keys) = item.shortcut {
                                    let galley = p.layout_no_wrap(
                                        keys.to_string(),
                                        FontId::monospace(11.0),
                                        fg,
                                    );
                                    let chip = Rect::from_min_size(
                                        Pos2::new(
                                            rect.right() - 12.0 - galley.size().x - 12.0,
                                            rect.center().y - 11.0,
                                        ),
                                        Vec2::new(galley.size().x + 12.0, 22.0),
                                    );
                                    p.rect_stroke(
                                        chip,
                                        theme::RADIUS_CONTROL,
                                        Stroke::new(
                                            1.0_f32,
                                            if on { fg } else { theme::border_control() },
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                    p.galley(
                                        chip.center() - galley.size() / 2.0,
                                        galley,
                                        if on { fg } else { theme::text_secondary() },
                                    );
                                }
                            }
                        });
                    ui.add_space(4.0);
                    divider(ui);
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for (keys, label) in
                            [("↑ ↓", "Navigate"), ("↵", "Run command"), ("Esc", "Close")]
                        {
                            ui.allocate_ui(Vec2::new(48.0, 22.0), |ui| kbd(ui, tr(keys)));
                            ui.label(theme::caption(label));
                            ui.add_space(10.0);
                        }
                    });
                });
        });
    if resp.should_close() {
        app.palette_open = false;
        return;
    }
    let Some(i) = picked else {
        return;
    };
    app.palette_open = false;
    match items.swap_remove(i).command {
        Command::Jump(Jump::Project(f)) => {
            select_project(app, &f);
            app.selected_tab = NavTab::Runs;
        }
        Command::Jump(Jump::Plan(f, plan)) => open_plan(app, &f, &plan, None),
        Command::Jump(Jump::Stage(f, plan, stage)) => open_plan(app, &f, &plan, Some(stage)),
        Command::Jump(Jump::Run(id)) => open_run_hub(app, &id),
        Command::NewRun => open_new_run(app),
        Command::NewProject => app.open_new_project(),
        Command::AddFactory => app.add_factory_open = true,
        Command::Tab(tab) => app.selected_tab = tab,
        Command::ToggleSidebar => app.toggle_sidebar(),
        Command::ToggleTheme => {
            app.settings.light = !app.settings.light;
            app.settings_draft.light = app.settings.light;
            theme::set_light(app.settings.light);
            theme::apply_visuals(ctx);
            let _ = app.settings.save(&app.cfg.data_dir);
        }
        Command::Settings => {
            app.settings_draft = app.settings.clone();
            app.settings_open = true;
        }
    }
}

fn jump_results(app: &LocalFactoryApp, q: &str) -> Vec<(&'static str, String, String, Jump)> {
    let mut out = Vec::new();
    for f in &app.factories {
        if f.name.to_lowercase().contains(q) {
            out.push((
                "Project",
                f.name.clone(),
                f.path.clone(),
                Jump::Project(f.name.clone()),
            ));
        }
    }
    let mut stages = Vec::new();
    for f in &app.factories {
        let Some(factory) = app.get_loaded_factory(&f.name) else {
            continue;
        };
        for plan in factory.blueprint_names() {
            if plan.to_lowercase().contains(q) {
                out.push((
                    "Plan",
                    plan.clone(),
                    f.name.clone(),
                    Jump::Plan(f.name.clone(), plan.clone()),
                ));
            }
            let Some(bp) = factory.blueprint_named(Some(&plan)) else {
                continue;
            };
            for s in bp.stages.keys() {
                if s.to_lowercase().contains(q) {
                    stages.push((
                        "Stage",
                        s.clone(),
                        format!("{} / {plan}", f.name),
                        Jump::Stage(f.name.clone(), plan.clone(), s.clone()),
                    ));
                }
            }
        }
    }
    for r in &app.runs {
        let branch = r.branch.as_deref().unwrap_or("");
        if r.task.to_lowercase().contains(q)
            || branch.to_lowercase().contains(q)
            || r.id.starts_with(q)
            || short_id(&r.id).starts_with(q.trim_start_matches('#'))
        {
            out.push((
                "Run",
                format!("#{} {}", short_id(&r.id), truncate(&r.task, 30)),
                r.factory_name.clone(),
                Jump::Run(r.id.clone()),
            ));
        }
    }
    out.extend(stages);
    out.truncate(8);
    out
}

fn kbd(ui: &mut Ui, text: &str) {
    Frame::new()
        .stroke(Stroke::new(1.0_f32, theme::border_control()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::monospace(10.5))
                    .color(theme::text_muted()),
            );
        });
}

/// Shows a plan of a project in the Plans view, optionally with one of its stages selected.
fn open_plan(app: &mut LocalFactoryApp, factory: &str, plan: &str, stage: Option<String>) {
    select_project(app, factory);
    app.plan_by_factory
        .insert(factory.to_string(), plan.to_string());
    app.plans_follow = false;
    app.blueprint_stage = stage;
    app.selected_tab = NavTab::Blueprint;
}

fn open_run_hub(app: &mut LocalFactoryApp, run_id: &str) {
    if app.selected_run_id.as_deref() != Some(run_id) {
        app.blueprint_stage = None;
    }
    app.selected_run_id = Some(run_id.to_string());
    if let Some(f) = app.run_by_id(run_id).map(|r| r.factory_name.clone()) {
        select_project(app, &f);
    }
    let pending_gate = app
        .gates
        .iter()
        .any(|g| g.run_id == run_id && g.decision.is_none());
    app.run_hub_tab = if pending_gate {
        RunHubTab::Gates
    } else if app.terminal_manager.get(run_id).is_some() {
        RunHubTab::Terminal
    } else {
        RunHubTab::Graph
    };
    app.selected_tab = NavTab::Run;
}

/// Logo that turns while runs are live, amber with a dot when a gate waits for a decision.
fn activity_indicator(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let bench_active = app.bench_live.values().next().cloned();
    let first_live = app
        .runs
        .iter()
        .find(|r| theme::is_live_status(&r.status))
        .map(|r| r.id.clone());
    let (live, pending, base_text) = app.activity();
    let (text, tint, stroke_color, label_color, spinning) = if let Some(b) = &bench_active {
        (
            trf("Benchmark {}/{}", &[&b.done_runs, &b.total_runs]),
            theme::status_working(),
            theme::status_working(),
            theme::status_working(),
            true,
        )
    } else if pending > 0 {
        (
            base_text,
            theme::amber(),
            theme::border(),
            theme::amber(),
            live > 0,
        )
    } else if live > 0 {
        (
            base_text,
            theme::text_primary(),
            theme::border(),
            theme::text_secondary(),
            true,
        )
    } else {
        (
            base_text,
            theme::text_muted(),
            theme::border(),
            theme::text_secondary(),
            false,
        )
    };
    let resp = Frame::new()
        .fill(theme::bg_elevated())
        .stroke(Stroke::new(1.0_f32, stroke_color))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            // The top bar lays out right to left: the label goes first so the logo sits on its left.
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.spacing_mut().item_spacing.x = 7.0;
                ui.label(RichText::new(&text).size(12.0).color(label_color));
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                let angle = if spinning && !fx::reduced_motion() {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(33));
                    fx::time(ui.ctx()) * std::f32::consts::TAU / 2.4
                } else {
                    0.0
                };
                egui::Image::new(egui::include_image!("../../assets/logo/factoria-mark.svg"))
                    .tint(tint)
                    .rotate(angle, Vec2::splat(0.5))
                    .paint_at(ui, rect);
                if pending > 0 && bench_active.is_none() {
                    ui.painter().circle(
                        rect.right_top() + Vec2::new(1.0, -1.0),
                        3.5,
                        theme::amber(),
                        Stroke::new(1.5_f32, theme::bg_elevated()),
                    );
                }
            });
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &text));
    if resp.clicked() {
        if bench_active.is_some() {
            app.selected_tab = NavTab::Bench;
        } else if pending > 0 {
            app.selected_tab = NavTab::Gates;
        } else if let Some(id) = first_live {
            open_run_hub(app, &id);
        } else {
            app.selected_tab = NavTab::Runs;
        }
    }
}

/// Shown only once a newer release is found: install it, then restart on it.
fn update_button(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let Some(state) = app.update.clone() else {
        return;
    };
    let live = app.runs.iter().any(|r| theme::is_live_status(&r.status));
    let (label, enabled, tip) = match &state {
        UpdateState::Available(v) => (
            trf("Update to {}", &[v]),
            true,
            tr("Download, verify and install the new version"),
        ),
        UpdateState::Installing(v) => (trf("Installing {}...", &[v]), false, ""),
        UpdateState::Installed(_) => (
            tr("Restart to update").to_string(),
            !live,
            if live {
                tr("Wait for the live runs to finish: restarting stops them")
            } else {
                tr("Quit and reopen Factoria on the new version")
            },
        ),
    };
    let resp = ui.add_enabled(enabled, icon_button("refresh-cw", &label, false));
    let resp = if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip).on_disabled_hover_text(tip)
    };
    if resp.clicked() {
        match state {
            UpdateState::Available(_) => app.install_update(),
            UpdateState::Installed(_) => {
                if app.restart_for_update() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            UpdateState::Installing(_) => {}
        }
    }
}

fn settings_popover(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let id = Id::unique("settings_popover");
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let button = egui::Button::image(icon_image("settings", 16.0, theme::text_secondary()))
        .fill(if open {
            theme::bg_hover()
        } else {
            theme::bg_elevated()
        })
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .min_size(Vec2::splat(32.0));
    let resp = ui.add(button).on_hover_text(tr("Settings"));
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr("Settings")));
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
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new(format!("Factoria v{}", env!("CARGO_PKG_VERSION")))
                                    .size(11.0)
                                    .color(theme::text_muted()),
                            );
                        });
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
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, checked, label));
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
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr(label)));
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
    let screen = ctx.content_rect();
    egui::Area::new(Id::unique("window_border"))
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

pub fn render_central_panel(root: &mut Ui, app: &mut LocalFactoryApp) {
    let ctx = &root.ctx().clone();
    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::bg_base()).inner_margin(
            if matches!(
                app.selected_tab,
                NavTab::Blueprint | NavTab::Bench | NavTab::GitHub
            ) {
                Margin::ZERO
            } else {
                Margin {
                    left: 24,
                    right: 24,
                    top: 18,
                    bottom: 20,
                }
            },
        ))
        .show(root, |ui| {
            let fade = fx::tween(
                ctx,
                Id::unique(("view_fade", app.selected_tab as u8)),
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
                NavTab::Run => render_run_hub(ui, app),
                NavTab::Scheduler => render_scheduler_view(ui, app),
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
    if app.palette_open {
        render_palette(ctx, app);
    }
    if app.settings_open {
        render_settings_modal(ctx, app);
    }
    if app.new_project_open {
        render_new_project_modal(ctx, app);
    }
    if app.archive_confirm_factory.is_some() {
        render_archive_factory_modal(ctx, app);
    }
    if app.bench_new_suite_open {
        render_bench_new_suite_modal(ctx, app);
    }
    if app.bench_task_modal.is_some() {
        render_bench_task_modal(ctx, app);
    }
    if app.forge_connect_modal.is_some() {
        render_forge_connect_modal(ctx, app);
    }
    if app.new_pr_modal.is_some() {
        render_new_pr_modal(ctx, app);
    }
    if app.new_issue_modal.is_some() {
        render_new_issue_modal(ctx, app);
    }
    if app.discover_repos_modal.is_some() {
        render_discover_repos_modal(ctx, app);
    }
    if app.edit_repo_modal.is_some() {
        render_edit_repo_modal(ctx, app);
    }
    if app.add_factory_open {
        let mut register = false;
        let mut browse = false;
        let resp = egui::Modal::new(Id::unique("add_factory_modal"))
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
    let resp = egui::Modal::new(Id::unique("new_run_modal"))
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
                    ui.label(theme::muted("Primary target repository"));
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

                    app.sync_new_run_repo_modes();
                    if let Some(factory) = app.get_loaded_factory(&app.new_run_factory).cloned() {
                        let active_repo = if app.new_run_repo.is_empty() {
                            repo_names[0].clone()
                        } else {
                            app.new_run_repo.clone()
                        };
                        let direct_deps: std::collections::HashSet<String> = factory
                            .repo_config(&active_repo)
                            .map(|r| r.depends_on().into_iter().collect())
                            .unwrap_or_default();
                        let transitive_deps: std::collections::HashSet<String> = factory
                            .transitive_dependencies(&active_repo)
                            .into_iter()
                            .collect();
                        let writable_count = app
                            .new_run_repo_modes
                            .values()
                            .filter(|m| **m == crate::ofs::RepoAccessMode::Writable)
                            .count();
                        let ro_count = app
                            .new_run_repo_modes
                            .values()
                            .filter(|m| **m == crate::ofs::RepoAccessMode::ReadOnly)
                            .count();
                        let writable_names: Vec<String> = app
                            .new_run_repo_modes
                            .iter()
                            .filter(|(_, m)| **m == crate::ofs::RepoAccessMode::Writable)
                            .map(|(n, _)| n.clone())
                            .collect();
                        let mr_order = factory
                            .topological_repo_order(&writable_names)
                            .unwrap_or(writable_names);

                        ui.add_space(8.0);
                        Frame::new()
                            .fill(theme::bg_base())
                            .stroke(Stroke::new(1.0_f32, theme::border()))
                            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                Frame::new()
                                    .fill(theme::bg_elevated())
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            icon(ui, "workflow", 13.0, theme::teal());
                                            ui.label(
                                                RichText::new(tr("Workspace repositories"))
                                                    .font(theme::semibold(11.5))
                                                    .color(theme::text_primary()),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(theme::muted(&trf(
                                                        "{} writable · {} read-only",
                                                        &[&writable_count, &ro_count],
                                                    )));
                                                },
                                            );
                                        });
                                    });

                                for rname in &repo_names {
                                    ui.painter().hline(
                                        ui.max_rect().x_range(),
                                        ui.cursor().top(),
                                        Stroke::new(1.0_f32, theme::border_subtle()),
                                    );
                                    let mode = app
                                        .new_run_repo_modes
                                        .get(rname)
                                        .copied()
                                        .unwrap_or(crate::ofs::RepoAccessMode::Excluded);
                                    let base_br = factory
                                        .repo_default_branch(Some(rname))
                                        .unwrap_or("main");
                                    let (tag, tag_col) = if *rname == active_repo {
                                        (tr("Target"), theme::status_done())
                                    } else if direct_deps.contains(rname) {
                                        (tr("Dependency"), theme::teal())
                                    } else if transitive_deps.contains(rname) {
                                        (tr("Transitive"), theme::text_muted())
                                    } else {
                                        (tr("Sibling"), theme::text_muted())
                                    };
                                    Frame::new()
                                        .inner_margin(Margin::symmetric(12, 8))
                                        .show(ui, |ui| {
                                            let row_w = ui.available_width();
                                            let right_w = 264.0_f32;
                                            let left_w = (row_w - right_w - 12.0).max(160.0);
                                            ui.set_width(row_w);
                                            ui.horizontal(|ui| {
                                                ui.allocate_ui_with_layout(
                                                    Vec2::new(left_w, 0.0),
                                                    Layout::top_down(Align::Min),
                                                    |ui| {
                                                        ui.set_width(left_w);
                                                        ui.spacing_mut().item_spacing.y = 2.0;
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.label(
                                                                RichText::new(rname)
                                                                    .font(FontId::monospace(12.0))
                                                                    .color(theme::text_primary()),
                                                            );
                                                            theme::badge_pill(
                                                                ui,
                                                                tag,
                                                                tag_col,
                                                                theme::bg_elevated(),
                                                            );
                                                        });
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(format!(
                                                                    "base: {base_br}"
                                                                ))
                                                                .font(FontId::monospace(10.5))
                                                                .color(theme::text_muted()),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        let idx = match mode {
                                                            crate::ofs::RepoAccessMode::Writable => 0,
                                                            crate::ofs::RepoAccessMode::ReadOnly => 1,
                                                            crate::ofs::RepoAccessMode::Excluded => 2,
                                                        };
                                                        if let Some(next_i) = segment_n(
                                                            ui,
                                                            &[
                                                                tr("Writable"),
                                                                tr("Read-only"),
                                                                tr("Excluded"),
                                                            ],
                                                            idx,
                                                        ) {
                                                            let next_mode = match next_i {
                                                                0 => crate::ofs::RepoAccessMode::Writable,
                                                                1 => crate::ofs::RepoAccessMode::ReadOnly,
                                                                _ => crate::ofs::RepoAccessMode::Excluded,
                                                            };
                                                            app.new_run_repo_modes
                                                                .insert(rname.clone(), next_mode);
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                }

                                if mr_order.len() > 1 {
                                    ui.painter().hline(
                                        ui.max_rect().x_range(),
                                        ui.cursor().top(),
                                        Stroke::new(1.0_f32, theme::border_subtle()),
                                    );
                                    Frame::new()
                                        .fill(theme::bg_elevated())
                                        .inner_margin(Margin::symmetric(12, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(theme::muted("Chained MR order:"));
                                                ui.label(
                                                    RichText::new(mr_order.join(" → "))
                                                        .font(FontId::monospace(11.0))
                                                        .color(theme::teal()),
                                                );
                                            });
                                        });
                                }
                            });
                    }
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
                ui.label(theme::muted("Plan"));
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
            let plan =
                (!app.new_run_blueprint.is_empty()).then_some(app.new_run_blueprint.as_str());
            if let Some(bp) = app
                .get_loaded_factory(&app.new_run_factory)
                .and_then(|f| f.blueprint_named(plan))
            {
                let gates: usize = bp.stages.values().map(|s| s.gates.len()).sum();
                let order: Vec<String> = flow_order(bp).iter().map(|s| s.name.clone()).collect();
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {}",
                        stage_count_label(bp.stages.len()),
                        gate_count_label(gates),
                        order.join(" → ")
                    ))
                    .font(FontId::monospace(11.0))
                    .color(theme::text_muted()),
                );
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
                    app.new_run_branch =
                        runner::slugify_branch(&runner::branch_source(&app.new_run_task));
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

            ui.add_space(10.0);
            ui.label(theme::muted("End of run"));
            let factory_policy = app
                .get_loaded_factory(&app.new_run_factory)
                .and_then(|f| f.run_end_policy().ok().flatten());
            match factory_policy {
                Some(p) => {
                    let mut steps: Vec<&str> = Vec::new();
                    if p.commit {
                        steps.push(tr("commit"));
                    }
                    if p.push || p.pr {
                        steps.push(tr("push"));
                    }
                    if p.pr {
                        steps.push(tr("open a pull request"));
                    }
                    steps.push(tr(cleanup_label(p.cleanup)));
                    ui.label(theme::caption(&trf(
                        "{} (set by x-run in factory.yaml)",
                        &[&steps.join(" · ")],
                    )));
                }
                None => {
                    ui.horizontal_wrapped(|ui| {
                        let end = &mut app.new_run_end;
                        ui.checkbox(&mut end.commit, tr("Commit leftovers"));
                        ui.checkbox(&mut end.push, tr("Push the branch"));
                        if ui
                            .checkbox(&mut end.pr, tr("Open a pull request"))
                            .changed()
                            && end.pr
                        {
                            end.push = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(theme::muted("Worktree"));
                        for c in WorktreeCleanup::ALL {
                            if chip(ui, None, cleanup_label(c), app.new_run_end.cleanup == c) {
                                app.new_run_end.cleanup = c;
                            }
                        }
                    });
                }
            }

            if !app.settings.profiles.is_empty() {
                ui.add_space(10.0);
                ui.label(theme::muted("Agent profile"));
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

fn cleanup_label(cleanup: WorktreeCleanup) -> &'static str {
    match cleanup {
        WorktreeCleanup::Keep => "keep worktree",
        WorktreeCleanup::Remove => "remove worktree",
        WorktreeCleanup::RemoveIfClean => "remove if clean",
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

fn sharp_modal_frame() -> Frame {
    let shadow_alpha = if theme::is_light() { 56 } else { 160 };
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::same(24))
        .shadow(egui::Shadow {
            offset: [0, 18],
            blur: 48,
            spread: 0,
            color: Color32::from_black_alpha(shadow_alpha),
        })
}

fn render_archive_factory_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(name) = app.archive_confirm_factory.clone() else {
        return;
    };
    let mut confirmed = false;
    let mut cancelled = false;
    let resp = egui::Modal::new(Id::unique("archive_factory_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(sharp_modal_frame())
        .show(ctx, |ui| {
            ui.set_width(432.0);
            ui.spacing_mut().item_spacing.y = 14.0;

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                ui.painter().rect_filled(
                    icon_rect,
                    CornerRadius::same(theme::RADIUS_CONTROL),
                    theme::alpha(theme::rose(), 38),
                );
                let img_rect = Rect::from_center_size(icon_rect.center(), Vec2::splat(16.0));
                icon_image("archive", 16.0, theme::rose()).paint_at(ui, img_rect);

                ui.label(
                    RichText::new(trf("Archive « {} »?", &[&name]))
                        .size(18.0)
                        .color(theme::text_primary()),
                );
            });

            ui.label(
                RichText::new(tr(
                    "The project disappears from the list, the dashboard and the scheduler. Its files, run history and scores are kept: importing it brings it back.",
                ))
                .size(13.0)
                .color(theme::text_secondary()),
            );

            let matches = app.archive_confirm_input.trim() == name;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(
                    RichText::new(trf("To confirm, type the project name: {}", &[&name]))
                        .size(12.0)
                        .color(theme::text_muted()),
                );
                let edit = ui
                    .scope(|ui| {
                        ui.visuals_mut().extreme_bg_color = theme::bg_base();
                        if matches {
                            let stroke = Stroke::new(1.0_f32, theme::rose());
                            ui.visuals_mut().widgets.inactive.bg_stroke = stroke;
                            ui.visuals_mut().widgets.hovered.bg_stroke = stroke;
                            ui.visuals_mut().widgets.active.bg_stroke = stroke;
                        }
                        ui.add(
                            TextEdit::singleline(&mut app.archive_confirm_input)
                                .hint_text(tr("Project name"))
                                .desired_width(f32::INFINITY)
                                .min_size(Vec2::new(0.0, CONTROL_H))
                                .margin(Margin::symmetric(10, 6)),
                        )
                    })
                    .inner;
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                if matches && edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    confirmed = true;
                }
                if matches {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(icon_image("check", 12.0, theme::text_secondary()));
                        ui.label(
                            RichText::new(tr("Name matches."))
                                .size(11.5)
                                .color(theme::text_secondary()),
                        );
                    });
                }
            });

            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (fill, fg) = if matches {
                    (theme::rose(), theme::text_on_accent())
                } else {
                    (
                        theme::alpha(theme::rose(), 90),
                        theme::alpha(theme::text_on_accent(), 160),
                    )
                };
                let danger = egui::Button::image_and_text(
                    icon_image("archive", 14.0, fg),
                    RichText::new(tr("Archive project")).color(fg).size(13.0),
                )
                .fill(fill)
                .stroke(Stroke::NONE)
                .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                .min_size(Vec2::new(0.0, 34.0));
                if ui.add_enabled(matches, danger).clicked() {
                    confirmed = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    cancelled = true;
                }
            });
        });

    if confirmed {
        app.archive_factory(&name);
    } else if cancelled || resp.should_close() {
        app.archive_confirm_factory = None;
        app.archive_confirm_input.clear();
    }
}

pub fn render_toast(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some((msg, is_error)) = app.status_banner.clone() else {
        return;
    };
    let now = ctx.input(|i| i.time);
    let born_id = Id::unique(("toast_born", &msg));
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

    let area = egui::Area::new(Id::unique("toast"))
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
                    ui.set_max_width(480.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        icon(
                            ui,
                            if is_error { "octagon-alert" } else { "check" },
                            14.0,
                            color,
                        );
                        ui.label(RichText::new(&msg).size(13.0));
                        let close = ui
                            .add(
                                egui::Button::image(icon_image("x", 13.0, theme::text_muted()))
                                    .frame(false),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        close
                            .widget_info(|| WidgetInfo::labeled(Role::Button, true, tr("Dismiss")));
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
    if app.factories.is_empty() {
        empty_state(
            ui,
            "No project yet",
            "Add a first project to see its runs, gates and scores here.",
        );
        ui.add_space(GAP);
        let (mut open_new, mut import, mut do_sync) = (false, false, false);
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                let w = 3.0 * 150.0 + 2.0 * ui.spacing().item_spacing.x;
                ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                open_new = ui
                    .add_sized([150.0, 32.0], theme::primary_button("+  New project"))
                    .clicked();
                import = ui
                    .add_sized([150.0, 32.0], theme::ghost_button("+  Add factory"))
                    .clicked();
                do_sync = ui
                    .add_sized([150.0, 32.0], theme::ghost_button("Sync"))
                    .clicked();
            });
        });
        if open_new {
            app.open_new_project();
        }
        if import {
            app.add_factory_open = true;
        }
        if do_sync {
            app.sync_workspaces();
        }
        return;
    }
    let runs = scoped_runs(app);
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
                        let any_live = runs.iter().any(|r| theme::is_live_status(&r.status));
                        let title = if any_live || runs.is_empty() {
                            "Live runs"
                        } else {
                            "Latest runs"
                        };
                        section_header(ui, title, |ui| {
                            if ui
                                .add(egui::Button::new(theme::caption("View all")).frame(false))
                                .clicked()
                            {
                                app.selected_tab = NavTab::Terminal;
                                app.sessions_history = !any_live;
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
    let mut import = false;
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
            if ui.add(theme::ghost_button("+  Add factory")).clicked() {
                import = true;
            }
            if ui.add(theme::ghost_button("Sync")).clicked() {
                do_sync = true;
            }
        });
    });
    if open_new {
        app.open_new_project();
    }
    if import {
        app.add_factory_open = true;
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

    let mut action_select: Option<String> = None;
    let mut action_open: Option<String> = None;
    let mut action_plans: Option<(String, Option<String>)> = None;
    let mut action_run: Option<String> = None;
    let mut action_files: Option<String> = None;
    let mut action_archive: Option<String> = None;
    let active_project_name = app.active_factory_record().map(|f| f.name.clone());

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
                                let pending_gates = app
                                    .gates
                                    .iter()
                                    .filter(|g| g.decision.is_none() && g.factory_name == f.name)
                                    .count();
                                let spend: f64 = runs.iter().map(|r| r.cost_usd).sum();
                                let avg = factory_average(app, &f.name);
                                let loaded = app.get_loaded_factory(&f.name);
                                let repos: Vec<String> = loaded
                                    .map(|lf| {
                                        lf.repo_names().into_iter().map(str::to_string).collect()
                                    })
                                    .unwrap_or_default();
                                let plans: Vec<(String, String)> = loaded
                                    .map(|lf| {
                                        lf.blueprint_names()
                                            .into_iter()
                                            .filter_map(|n| {
                                                lf.blueprint_named(Some(&n))
                                                    .map(|bp| (plan_label(bp, &n), n.clone()))
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();

                                let is_active_project =
                                    active_project_name.as_deref() == Some(f.name.as_str());
                                let card_frame = if is_active_project {
                                    theme::card_frame().stroke(Stroke::new(1.0_f32, theme::teal()))
                                } else {
                                    theme::card_frame()
                                };
                                card_frame.show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            let (rect, _) = ui.allocate_exact_size(
                                                Vec2::splat(30.0),
                                                Sense::hover(),
                                            );
                                            avatar(ui.painter(), rect.center(), 14.0, &f.name);
                                            ui.vertical(|ui| {
                                                ui.spacing_mut().item_spacing.y = 2.0;
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(&f.name)
                                                            .size(15.0)
                                                            .color(theme::text_primary()),
                                                    );
                                                    let subtitle = if repos.is_empty() {
                                                        f.path.clone()
                                                    } else {
                                                        repos.join(" · ")
                                                    };
                                                    ui.label(
                                                        RichText::new(truncate(&subtitle, 40))
                                                            .font(FontId::monospace(11.0))
                                                            .color(theme::text_muted()),
                                                    );
                                                });
                                                let mut stats = vec![
                                                    format!("{} runs", runs.len()),
                                                    theme::format_cost(spend),
                                                ];
                                                if let Some(a) = avg {
                                                    stats.push(trf(
                                                        "average {}%",
                                                        &[&format!("{:.0}", a * 100.0)],
                                                    ));
                                                }
                                                ui.label(theme::muted(&stats.join(" · ")));
                                            });
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if pending_gates > 0 {
                                                        let text = if pending_gates == 1 {
                                                            tr("1 gate").to_string()
                                                        } else {
                                                            trf("{} gates", &[&pending_gates])
                                                        };
                                                        mono_badge(ui, &text, theme::amber());
                                                    }
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if hdr_resp.clicked() {
                                        action_select = Some(f.name.clone());
                                    }

                                    if !plans.is_empty() {
                                        ui.add_space(10.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(theme::muted("Plans:"));
                                            for (label, key) in &plans {
                                                let default = key == DEFAULT_BLUEPRINT;
                                                let text = RichText::new(label)
                                                    .font(FontId::monospace(11.0))
                                                    .color(if default {
                                                        theme::text_primary()
                                                    } else {
                                                        theme::text_secondary()
                                                    });
                                                let b = egui::Button::new(text)
                                                    .fill(if default {
                                                        theme::bg_hover()
                                                    } else {
                                                        theme::bg_elevated()
                                                    })
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        theme::border_control(),
                                                    ))
                                                    .corner_radius(CornerRadius::same(
                                                        theme::RADIUS_CONTROL,
                                                    ))
                                                    .min_size(Vec2::new(0.0, 22.0));
                                                if ui.add(b).clicked() {
                                                    action_plans =
                                                        Some((f.name.clone(), Some(key.clone())));
                                                }
                                            }
                                        });
                                    }

                                    ui.add_space(12.0);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(theme::ghost_button(&format!(
                                                "{} ({})",
                                                tr("Plans"),
                                                plans.len()
                                            )))
                                            .clicked()
                                        {
                                            action_plans = Some((f.name.clone(), None));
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
                                                let more = ui
                                                    .add(
                                                        egui::Button::image(icon_image(
                                                            "ellipsis",
                                                            16.0,
                                                            theme::text_secondary(),
                                                        ))
                                                        .fill(theme::bg_elevated())
                                                        .stroke(Stroke::new(
                                                            1.0_f32,
                                                            theme::border_control(),
                                                        ))
                                                        .corner_radius(CornerRadius::same(
                                                            theme::RADIUS_CONTROL,
                                                        ))
                                                        .min_size(Vec2::splat(34.0)),
                                                    )
                                                    .on_hover_text(tr("Project actions"));
                                                more.widget_info(|| {
                                                    WidgetInfo::labeled(
                                                        Role::Button,
                                                        true,
                                                        tr("Project actions"),
                                                    )
                                                });
                                                let shadow_alpha =
                                                    if theme::is_light() { 36 } else { 102 };
                                                let menu_frame = Frame::new()
                                                    .fill(theme::bg_card())
                                                    .stroke(Stroke::new(1.0_f32, theme::border()))
                                                    .corner_radius(CornerRadius::same(
                                                        theme::RADIUS_CONTROL,
                                                    ))
                                                    .inner_margin(Margin::same(4))
                                                    .shadow(egui::Shadow {
                                                        offset: [0, 8],
                                                        blur: 20,
                                                        spread: 0,
                                                        color: Color32::from_black_alpha(
                                                            shadow_alpha,
                                                        ),
                                                    });
                                                egui::Popup::menu(&more).frame(menu_frame).show(
                                                    |ui| {
                                                        ui.set_width(212.0);
                                                        ui.spacing_mut().item_spacing.y = 2.0;
                                                        if project_menu_item(
                                                            ui,
                                                            "folder-open",
                                                            "Open",
                                                            theme::text_primary(),
                                                            theme::text_secondary(),
                                                        ) {
                                                            action_open = Some(f.name.clone());
                                                            ui.close();
                                                        }
                                                        if project_menu_item(
                                                            ui,
                                                            "file-text",
                                                            "Files",
                                                            theme::text_primary(),
                                                            theme::text_secondary(),
                                                        ) {
                                                            action_files = Some(f.name.clone());
                                                            ui.close();
                                                        }
                                                        let (sep_rect, _) = ui.allocate_exact_size(
                                                            Vec2::new(ui.available_width(), 5.0),
                                                            Sense::hover(),
                                                        );
                                                        ui.painter().hline(
                                                            sep_rect.x_range(),
                                                            sep_rect.center().y,
                                                            Stroke::new(
                                                                1.0_f32,
                                                                theme::border_subtle(),
                                                            ),
                                                        );
                                                        if project_menu_item(
                                                            ui,
                                                            "archive",
                                                            "Archive project…",
                                                            theme::rose(),
                                                            theme::rose(),
                                                        ) {
                                                            action_archive = Some(f.name.clone());
                                                            ui.close();
                                                        }
                                                    },
                                                );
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

            if let Some(active_name) = app.active_factory_record().map(|f| f.name.clone()) {
                ui.add_space(6.0);
                render_project_repos_panel(ui, app, &active_name);
            }
        });

    if let Some(name) = action_select {
        select_project(app, &name);
    }
    if let Some(name) = action_open {
        select_project(app, &name);
        app.selected_tab = NavTab::Runs;
    }
    if let Some((name, plan)) = action_plans {
        let plan = plan
            .or_else(|| app.plan_by_factory.get(&name).cloned())
            .unwrap_or_else(|| DEFAULT_BLUEPRINT.to_string());
        open_plan(app, &name, &plan, None);
    }
    if let Some(name) = action_files {
        select_project(app, &name);
        app.selected_tab = NavTab::Editor;
    }
    if let Some(name) = action_run {
        select_project(app, &name);
        app.new_run_blueprint.clear();
        open_new_run(app);
    }
    if let Some(name) = action_archive {
        app.open_archive_factory(&name);
    }
}

fn project_menu_item(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    text_color: Color32,
    icon_color: Color32,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(theme::RADIUS_CONTROL),
            theme::bg_hover(),
        );
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 17.0, rect.center().y),
        Vec2::splat(14.0),
    );
    icon_image(icon, 14.0, icon_color).paint_at(ui, icon_rect);
    ui.painter().text(
        Pos2::new(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        tr(label),
        FontId::proportional(13.0),
        text_color,
    );
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr(label)));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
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
                let shown = fx::tween(&ctx, Id::unique("hero_avg"), avg.unwrap_or(0.0), 1.2);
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
        let estimated = scoped
            .iter()
            .any(|r| r.mode == "interactive" && r.cost_usd > 0.0);
        let tokens: i64 = scoped.iter().map(|r| r.tokens_in + r.tokens_out).sum();
        let gates = app.pending_gate_count();
        let w = (ui.available_width() - 3.0 * GAP) / 4.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            kpi(
                ui,
                w,
                "Live runs",
                fx::tween(&ctx, Id::unique("kpi_live"), live as f32, 0.8),
                |v| format!("{:.0}", v),
                theme::text_primary(),
            );
            kpi(
                ui,
                w,
                "Pending gates",
                fx::tween(&ctx, Id::unique("kpi_gates"), gates as f32, 0.8),
                |v| format!("{:.0}", v),
                theme::text_secondary(),
            );
            kpi(
                ui,
                w,
                "Spend",
                fx::tween(&ctx, Id::unique("kpi_spend"), spend as f32, 1.0),
                |v| {
                    if estimated {
                        format!("≈${v:.2}")
                    } else {
                        format!("${v:.2}")
                    }
                },
                theme::text_muted(),
            );
            kpi(
                ui,
                w,
                "Tokens",
                fx::tween(&ctx, Id::unique("kpi_tokens"), tokens as f32, 1.0),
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
        open_run_hub(app, &id);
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
        None => (theme::format_run_cost(run), theme::text_secondary()),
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
        let progress = fx::reveal(&ctx, Id::unique(("card_chart", &run.id, values.len())), 1.1);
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
        WidgetInfo::labeled(Role::Button, true, format!("{}, {}", run.task, run.status))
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
    let mut open: Option<String> = None;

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
                    let shown = fx::tween(ui.ctx(), Id::unique(("row_score", &run.id)), r, 0.9);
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
                theme::format_run_cost(run),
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
                open = Some(run.id.clone());
            }
        }
    });

    if let Some(id) = open {
        open_run_hub(app, &id);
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
                    fx::reveal(ui.ctx(), Id::unique(("spark", &f.name, history.len())), 1.0);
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

/// Open PTY sessions followed by live runs that have no PTY (headless or from a prior session),
/// newest first.
fn active_session_ids(app: &LocalFactoryApp) -> Vec<String> {
    let pty_ids = app.terminal_manager.ids();
    let mut headless: Vec<&RunRecord> = app
        .runs
        .iter()
        .filter(|r| theme::is_live_status(&r.status) && !pty_ids.contains(&r.id))
        .collect();
    headless.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    pty_ids
        .into_iter()
        .chain(headless.into_iter().map(|r| r.id.clone()))
        .collect()
}

fn render_sessions_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    page_title(ui, "Sessions", "Interactive Claude Code terminals");
    let pty_ids = app.terminal_manager.ids();
    let session_ids = active_session_ids(app);
    let past = history_runs(app).len();
    let labels = [
        trf("Active ({})", &[&session_ids.len()]),
        trf("History ({})", &[&past]),
    ];
    if let Some(i) = segment(
        ui,
        [labels[0].as_str(), labels[1].as_str()],
        app.sessions_history as usize,
    ) {
        app.sessions_history = i == 1;
    }
    ui.add_space(12.0);
    if app.sessions_history {
        render_session_history(ui, app);
        return;
    }
    if session_ids.is_empty() {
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
        Some(id) if session_ids.contains(id) => id.clone(),
        _ => {
            app.active_terminal_run_id = Some(session_ids[0].clone());
            session_ids[0].clone()
        }
    };

    let mut switch_to = None;
    let mut close = None;
    ui.horizontal_wrapped(|ui| {
        for id in &session_ids {
            let run = app.run_by_id(id).cloned();
            let has_pty = pty_ids.contains(id);
            let alive = !has_pty
                || app
                    .terminal_manager
                    .get(id)
                    .map(|s| s.is_alive())
                    .unwrap_or(false);
            let status = run.as_ref().map(|r| r.status.clone()).unwrap_or_default();
            let color = if matches!(status.as_str(), "blocked" | "pending") {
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
                        if has_pty
                            && ui
                                .add(
                                    egui::Button::image(icon_image("x", 12.0, theme::text_muted()))
                                        .frame(false),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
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
    let active_has_pty = pty_ids.contains(&active_id);
    let mut kill = false;
    let mut review = false;
    let mut open = false;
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
                    theme::metric_badge(ui, "Cost", &theme::format_run_cost(r), None);
                    theme::metric_badge(
                        ui,
                        "Tokens",
                        &theme::format_tokens(r.tokens_in, r.tokens_out),
                        None,
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if active_has_pty
                            && ui
                                .add(theme::tinted_button("Kill", theme::rose()))
                                .clicked()
                        {
                            kill = true;
                        }
                        if !active_has_pty && ui.add(theme::ghost_button("Open")).clicked() {
                            open = true;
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
    if open {
        open_run_hub(app, &active_id);
        return;
    }
    ui.add_space(10.0);
    if !active_has_pty {
        empty_state(
            ui,
            "No terminal for this run",
            "Headless runs and runs from a previous session have no live terminal. Follow the graph instead.",
        );
        return;
    }
    ui.label(theme::muted(terminal_widget::RELEASE_FOCUS_HINT));
    if let Some(session) = app.terminal_manager.get(&active_id) {
        terminal_widget::render_terminal(ui, session, true);
    }
}

/// Every ended run of the selected project (or all projects), newest first.
fn history_runs(app: &LocalFactoryApp) -> Vec<RunRecord> {
    let factory = app.selected_factory_name.as_deref();
    let mut runs: Vec<RunRecord> = app
        .runs
        .iter()
        .filter(|r| factory.is_none_or(|f| r.factory_name == f))
        .filter(|r| !theme::is_live_status(&r.status))
        .cloned()
        .collect();
    runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    runs
}

fn run_duration(run: &RunRecord) -> Option<i64> {
    let parse = |ts: &str| chrono::DateTime::parse_from_rfc3339(ts).ok();
    let start = parse(&run.started_at)?;
    let end = parse(run.ended_at.as_deref()?)?;
    Some((end - start).num_seconds().max(0))
}

fn render_session_history(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let runs = history_runs(app);
    if runs.is_empty() {
        empty_state(
            ui,
            "No past run",
            "Finished runs of this project show up here.",
        );
        return;
    }
    app.history_selected
        .retain(|id| runs.iter().any(|r| &r.id == id));

    ui.horizontal(|ui| {
        let mut all = app.history_selected.len() == runs.len();
        if ui.checkbox(&mut all, tr("Select all")).changed() {
            app.history_selected = if all {
                runs.iter().map(|r| r.id.clone()).collect()
            } else {
                HashSet::new()
            };
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let n = app.history_selected.len();
            if ui
                .add_enabled(
                    n > 0,
                    theme::tinted_button(&trf("Delete selected ({})", &[&n]), theme::rose()),
                )
                .clicked()
            {
                app.history_confirm_delete = Some(app.history_selected.iter().cloned().collect());
            }
        });
    });
    ui.add_space(8.0);

    let mut open = None;
    let mut resume = None;
    let mut promote: Option<RunRecord> = None;
    ScrollArea::vertical()
        .id_salt("session_history")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for run in &runs {
                theme::card_frame()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut checked = app.history_selected.contains(&run.id);
                            if ui.add(egui::Checkbox::without_text(&mut checked)).changed() {
                                if checked {
                                    app.history_selected.insert(run.id.clone());
                                } else {
                                    app.history_selected.remove(&run.id);
                                }
                            }
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                            fx::status_dot(
                                ui.ctx(),
                                ui.painter(),
                                rect.center(),
                                theme::status_color(&run.status),
                                false,
                            );
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}",
                                        run.factory_name,
                                        truncate(&run.task, 70)
                                    ))
                                    .size(13.0),
                                );
                                let mut meta = vec![
                                    tr(&run.status).to_string(),
                                    tr(&run.mode).to_string(),
                                    theme::time_ago(&run.started_at),
                                ];
                                if let Some(d) = run_duration(run) {
                                    meta.push(format_duration(d));
                                }
                                meta.push(theme::format_run_cost(run));
                                if let Some(p) = &run.profile {
                                    meta.push(p.clone());
                                }
                                ui.label(theme::caption(&meta.join(" · ")));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(theme::ghost_button("Open")).clicked() {
                                    open = Some(run.id.clone());
                                }
                                if ui
                                    .add(icon_button("flag", "Benchmark", false))
                                    .on_hover_text(tr("Add this run as a benchmark task"))
                                    .clicked()
                                {
                                    promote = Some(run.clone());
                                }
                                let resumable = run.mode == "interactive"
                                    && run
                                        .worktree
                                        .as_deref()
                                        .is_some_and(|w| Path::new(w).is_dir());
                                if resumable
                                    && ui.add(icon_button("play", "Resume", false)).clicked()
                                {
                                    resume = Some(run.id.clone());
                                }
                                if ui.add(theme::ghost_button("Delete")).clicked() {
                                    app.history_confirm_delete = Some(vec![run.id.clone()]);
                                }
                            });
                        });
                    });
            }
        });

    if let Some(id) = open {
        open_run_hub(app, &id);
    }
    if let Some(id) = resume {
        app.resume_interactive_run(&id);
    }
    if let Some(run) = promote {
        app.open_promote_run_to_benchmark(&run);
    }

    let Some(ids) = app.history_confirm_delete.clone() else {
        return;
    };
    let mut confirmed = false;
    let resp = egui::Modal::new(Id::unique("history_delete_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ui.ctx(), |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new(trf("Delete {} run(s)?", &[&ids.len()])).size(16.0));
            ui.label(theme::caption(
                "Their stages, gates and scores are removed from history. Branches are kept.",
            ));
            ui.add_space(8.0);
            ui.checkbox(
                &mut app.history_delete_worktrees,
                tr("Also remove their worktrees"),
            );
            ui.add_space(14.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(theme::primary_button("Delete")).clicked() {
                    confirmed = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    app.history_confirm_delete = None;
                }
            });
        });
    if confirmed {
        app.history_confirm_delete = None;
        app.history_selected.clear();
        let remove = app.history_delete_worktrees;
        app.delete_runs(&ids, remove);
    } else if resp.should_close() {
        app.history_confirm_delete = None;
    }
}

// Scheduler

fn render_scheduler_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    ui.horizontal(|ui| {
        page_title(
            ui,
            "Scheduler",
            "Recurring headless runs, from x-schedules in factory.yaml or made here",
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can = !app.factories.is_empty() && app.schedule_draft.is_none();
            if ui
                .add_enabled(can, icon_button("plus", "New schedule", true))
                .clicked()
            {
                let factory_name = app
                    .active_factory_record()
                    .map(|f| f.name.clone())
                    .or_else(|| app.factories.first().map(|f| f.name.clone()))
                    .unwrap_or_default();
                app.schedule_draft = Some((
                    LocalScheduleRecord {
                        factory_name,
                        name: String::new(),
                        cron: "0 9 * * 1".to_string(),
                        task: String::new(),
                        blueprint: None,
                        profile: None,
                        repository: None,
                        enabled: true,
                        created_at: crate::db::now_iso(),
                    },
                    None,
                ));
            }
        });
    });
    ui.label(theme::caption(
        "They run while Factoria is open, even minimized to the menu bar. A run missed while it was closed starts once on the next launch.",
    ));
    ui.add_space(GAP);

    if app.schedule_draft.is_some() {
        schedule_form(ui, app);
        ui.add_space(GAP);
    }

    let scope = app.selected_factory_name.clone();
    let rows: Vec<_> = app
        .all_schedules()
        .into_iter()
        .filter(|r| scope.as_deref().is_none_or(|f| r.factory == f))
        .collect();
    if rows.is_empty() {
        empty_state(
            ui,
            "No schedule",
            "Add one here, or under x-schedules in factory.yaml.",
        );
        return;
    }

    enum Action {
        RunNow(String, crate::ofs::ScheduleSpec),
        Toggle(String, String, bool),
        Edit(String, String),
        Delete(String, String),
        Promote(String, String),
    }
    let mut action = None;
    let now = chrono::Local::now().naive_local();
    ScrollArea::vertical()
        .id_salt("schedules")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for row in &rows {
                theme::card_frame()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let Some(spec) = &row.spec else {
                            ui.label(RichText::new(&row.factory).size(13.0));
                            ui.label(
                                RichText::new(row.error.as_deref().unwrap_or_default())
                                    .size(12.0)
                                    .color(theme::status_failed()),
                            );
                            return;
                        };
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("{} · {}", row.factory, spec.name))
                                            .size(13.5),
                                    );
                                    let (label, color) = if row.local {
                                        ("local", theme::text_muted())
                                    } else {
                                        ("factory.yaml", theme::accent())
                                    };
                                    theme::badge_pill(ui, label, color, theme::bg_elevated());
                                    if !spec.enabled {
                                        theme::badge_pill(
                                            ui,
                                            "paused",
                                            theme::amber(),
                                            theme::bg_elevated(),
                                        );
                                    }
                                });
                                ui.label(theme::caption(&truncate(&spec.task, 110)));
                                let mut meta = vec![if spec.utc {
                                    format!("{} UTC", spec.cron)
                                } else {
                                    spec.cron.clone()
                                }];
                                let ref_now = if spec.utc {
                                    chrono::Utc::now().naive_utc()
                                } else {
                                    now
                                };
                                if let Some(next) = CronExpr::parse(&spec.cron)
                                    .ok()
                                    .and_then(|c| c.next_after(&ref_now))
                                    .filter(|_| spec.enabled)
                                {
                                    let display_next = if spec.utc {
                                        next.and_utc().with_timezone(&chrono::Local).naive_local()
                                    } else {
                                        next
                                    };
                                    meta.push(trf(
                                        "next {}",
                                        &[&display_next.format("%a %d %b %H:%M")],
                                    ));
                                }
                                let state = app.schedule_state_of(&row.factory, &spec.name);
                                match state.and_then(|s| s.last_run_id.clone()) {
                                    Some(id) => {
                                        let status = app
                                            .run_by_id(&id)
                                            .map(|r| tr(&r.status).to_string())
                                            .unwrap_or_else(|| tr("deleted").to_string());
                                        let when = state
                                            .and_then(|s| s.last_run_at.as_deref())
                                            .map(theme::time_ago)
                                            .unwrap_or_default();
                                        meta.push(trf("last run {} ({})", &[&when, &status]));
                                    }
                                    None => meta.push(tr("never run").to_string()),
                                }
                                ui.label(theme::caption(&meta.join(" · ")));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let key = (row.factory.clone(), spec.name.clone());
                                if row.local {
                                    if ui.add(theme::ghost_button("Delete")).clicked() {
                                        action = Some(Action::Delete(key.0.clone(), key.1.clone()));
                                    }
                                    if ui.add(theme::ghost_button("Edit")).clicked() {
                                        action = Some(Action::Edit(key.0.clone(), key.1.clone()));
                                    }
                                    if ui
                                        .add(theme::ghost_button("Save to factory.yaml"))
                                        .clicked()
                                    {
                                        action =
                                            Some(Action::Promote(key.0.clone(), key.1.clone()));
                                    }
                                    let label = if spec.enabled { "Pause" } else { "Resume" };
                                    if ui.add(theme::ghost_button(label)).clicked() {
                                        action = Some(Action::Toggle(
                                            key.0.clone(),
                                            key.1,
                                            !spec.enabled,
                                        ));
                                    }
                                }
                                if ui.add(icon_button("play", "Run now", false)).clicked() {
                                    action =
                                        Some(Action::RunNow(row.factory.clone(), spec.clone()));
                                }
                            });
                        });
                    });
            }
        });

    match action {
        Some(Action::RunNow(factory, spec)) => app.launch_schedule(&factory, &spec),
        Some(Action::Toggle(factory, name, enabled)) => {
            app.set_local_schedule_enabled(&factory, &name, enabled)
        }
        Some(Action::Edit(factory, name)) => {
            app.schedule_draft = app
                .local_schedules
                .iter()
                .find(|l| l.factory_name == factory && l.name == name)
                .cloned()
                .map(|rec| (rec, Some((factory, name))));
        }
        Some(Action::Delete(factory, name)) => app.delete_local_schedule(&factory, &name),
        Some(Action::Promote(factory, name)) => app.promote_schedule(&factory, &name),
        None => {}
    }
}

fn schedule_form(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let factories: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
    let profiles: Vec<String> = app
        .settings
        .profiles
        .iter()
        .map(|p| p.name.clone())
        .collect();
    let factory_name = app
        .schedule_draft
        .as_ref()
        .map(|(d, _)| d.factory_name.clone())
        .unwrap_or_default();
    let plans: Vec<String> = app
        .get_loaded_factory(&factory_name)
        .map(|f| f.blueprint_names())
        .unwrap_or_default();
    let taken: Vec<String> = app
        .all_schedules()
        .into_iter()
        .filter(|r| r.factory == factory_name)
        .filter_map(|r| r.spec.map(|s| s.name))
        .collect();
    let Some((draft, old_key)) = app.schedule_draft.as_mut() else {
        return;
    };
    let mut save = false;
    let mut cancel = false;
    theme::section_card(
        ui,
        Some(if old_key.is_some() {
            "Edit schedule"
        } else {
            "New schedule"
        }),
        |ui| {
            ui.horizontal(|ui| {
                labeled(ui, "Project", |ui| {
                    ComboBox::from_id_salt("schedule_factory")
                        .icon(combo_chevron)
                        .selected_text(&draft.factory_name)
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for f in &factories {
                                ui.selectable_value(&mut draft.factory_name, f.clone(), f);
                            }
                        });
                });
                labeled(ui, "Name", |ui| {
                    styled_input(ui, &mut draft.name, 160.0, "deps-weekly");
                });
                labeled(ui, "Cron", |ui| {
                    styled_input(ui, &mut draft.cron, 140.0, "0 9 * * 1");
                });
            });
            ui.add_space(8.0);
            ui.label(theme::muted("Task"));
            ui.add(
                TextEdit::multiline(&mut draft.task)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(tr("Update the dependencies and open a pull request")),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                labeled(ui, "Plan", |ui| {
                    let mut plan = draft.blueprint.clone().unwrap_or_default();
                    ComboBox::from_id_salt("schedule_plan")
                        .icon(combo_chevron)
                        .selected_text(if plan.is_empty() {
                            tr(DEFAULT_BLUEPRINT)
                        } else {
                            plan.as_str()
                        })
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            for p in &plans {
                                let value = if p == DEFAULT_BLUEPRINT {
                                    String::new()
                                } else {
                                    p.clone()
                                };
                                ui.selectable_value(&mut plan, value, p);
                            }
                        });
                    draft.blueprint = Some(plan).filter(|p| !p.is_empty());
                });
                labeled(ui, "Agent profile", |ui| {
                    let mut profile = draft.profile.clone().unwrap_or_default();
                    ComboBox::from_id_salt("schedule_profile")
                        .icon(combo_chevron)
                        .selected_text(if profile.is_empty() {
                            tr("default")
                        } else {
                            profile.as_str()
                        })
                        .width(160.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut profile, String::new(), tr("default"));
                            for p in &profiles {
                                ui.selectable_value(&mut profile, p.clone(), p);
                            }
                        });
                    draft.profile = Some(profile).filter(|p| !p.is_empty());
                });
                labeled(ui, "Repository", |ui| {
                    let mut repo = draft.repository.clone().unwrap_or_default();
                    styled_input(ui, &mut repo, 140.0, tr("main one"));
                    draft.repository = Some(repo.trim().to_string()).filter(|r| !r.is_empty());
                });
                ui.checkbox(&mut draft.enabled, tr("Enabled"));
            });
            ui.add_space(8.0);
            let cron = CronExpr::parse(&draft.cron);
            let name = draft.name.trim().to_string();
            let clash = old_key
                .as_ref()
                .is_none_or(|(of, on)| of != &draft.factory_name || on != &name)
                && taken.contains(&name);
            let problem = if name.is_empty() {
                Some(tr("Give the schedule a name").to_string())
            } else if clash {
                Some(tr("This project already has a schedule with that name").to_string())
            } else if draft.task.trim().is_empty() {
                Some(tr("Describe the task to run").to_string())
            } else {
                cron.as_ref().err().cloned()
            };
            match (&problem, &cron) {
                (Some(p), _) => {
                    ui.label(RichText::new(p).size(12.0).color(theme::status_failed()));
                }
                (None, Ok(c)) => {
                    if let Some(next) = c.next_after(&chrono::Local::now().naive_local()) {
                        ui.label(theme::caption(&trf(
                            "First run {}",
                            &[&next.format("%a %d %b %Y %H:%M")],
                        )));
                    }
                }
                _ => {}
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(problem.is_none(), theme::primary_button("Save"))
                    .clicked()
                {
                    draft.name = name.clone();
                    save = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    cancel = true;
                }
            });
        },
    );
    if save {
        app.save_schedule_draft();
    } else if cancel {
        app.schedule_draft = None;
    }
}

// Plans

const PLANS_LIST_W: f32 = 216.0;
const INSPECTOR_W: f32 = 300.0;
const PLAN_NODE: Vec2 = Vec2::new(256.0, 76.0);
const PLAN_GAP: f32 = 52.0;
const PILL_H: f32 = 22.0;

fn render_blueprint_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    render_plans(ui, app, None);
}

/// Where a plan comes from in factory.yaml, used to edit it.
fn plan_yaml_key(plan: &str) -> String {
    if plan == DEFAULT_BLUEPRINT {
        "blueprint".to_string()
    } else {
        format!("x-blueprints.{plan}")
    }
}

fn plan_label(bp: &BlueprintConfig, plan: &str) -> String {
    bp.extensions
        .get("x-name")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if plan == DEFAULT_BLUEPRINT {
                tr("main").to_string()
            } else {
                plan.to_string()
            }
        })
}

fn run_plan(run: &RunRecord) -> String {
    run.blueprint
        .clone()
        .unwrap_or_else(|| DEFAULT_BLUEPRINT.to_string())
}

fn stage_model_label(stage: &StageConfig, bp: &BlueprintConfig, factory: &Factory) -> String {
    stage
        .model()
        .map(str::to_string)
        .or_else(|| {
            let worker = stage.worker.as_deref().or(bp.worker.as_deref());
            factory.effective_worker_model(worker).map(str::to_string)
        })
        .unwrap_or_else(|| tr("inherited").to_string())
}

fn open_factory_file(app: &mut LocalFactoryApp, factory: &Factory, rel: &Path) {
    app.selected_factory_name = Some(factory.name.clone());
    app.selected_tab = NavTab::Editor;
    app.editor_sync_root(&factory.root);
    app.editor_open(factory.root.join(rel));
}

fn new_run_for_plan(app: &mut LocalFactoryApp, factory: &str, plan: &str) {
    app.new_run_factory = factory.to_string();
    app.new_run_repo.clear();
    app.new_run_blueprint = if plan == DEFAULT_BLUEPRINT {
        String::new()
    } else {
        plan.to_string()
    };
    open_new_run(app);
}

/// Seconds spent in each entered stage of a run: from its first `enter` to the next stage's,
/// or to now for the stage still running.
fn stage_durations(app: &LocalFactoryApp, run: &RunRecord) -> HashMap<String, i64> {
    let parse = |ts: &str| chrono::DateTime::parse_from_rfc3339(ts).ok();
    let mut enters: Vec<(String, chrono::DateTime<chrono::FixedOffset>)> = app
        .stage_events
        .get(&run.id)
        .into_iter()
        .flatten()
        .filter(|e| e.kind == "enter")
        .filter_map(|e| parse(&e.at).map(|t| (e.stage.clone(), t)))
        .collect();
    enters.sort_by_key(|(_, t)| *t);
    let end = run
        .ended_at
        .as_deref()
        .and_then(parse)
        .unwrap_or_else(|| chrono::Utc::now().fixed_offset());
    let mut out: HashMap<String, i64> = HashMap::new();
    for (i, (stage, t)) in enters.iter().enumerate() {
        let next = enters.get(i + 1).map(|(_, n)| *n).unwrap_or(end);
        *out.entry(stage.clone()).or_default() += (next - *t).num_seconds().max(0);
    }
    out
}

fn format_duration(secs: i64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// The Plans view, or with `hub_run` the run hub's graph: it follows that run and drops the
/// plans column.
fn render_plans(ui: &mut Ui, app: &mut LocalFactoryApp, hub_run: Option<RunRecord>) {
    let in_hub = hub_run.is_some();
    let factory_name = hub_run
        .as_ref()
        .map(|r| r.factory_name.clone())
        .or_else(|| app.active_factory_record().map(|f| f.name.clone()));
    let Some(factory_name) = factory_name else {
        padded(ui, |ui| {
            empty_state(ui, "No project", "Register a project to see its plans.")
        });
        return;
    };
    let Some(factory) = app.load_factory_on_demand(&factory_name).cloned() else {
        padded(ui, |ui| {
            empty_state(
                ui,
                "Project not loaded",
                &trf("Could not load '{}'.", &[&factory_name]),
            )
        });
        return;
    };
    let names = factory.blueprint_names();
    let shown = match &hub_run {
        Some(r) => run_plan(r),
        None => app
            .plan_by_factory
            .get(&factory_name)
            .filter(|n| names.contains(n))
            .cloned()
            .or_else(|| names.first().cloned())
            .unwrap_or_else(|| DEFAULT_BLUEPRINT.to_string()),
    };
    let follow = in_hub || app.plans_follow;
    let plan_runs: Vec<RunRecord> = app
        .runs
        .iter()
        .filter(|r| r.factory_name == factory_name && run_plan(r) == shown)
        .cloned()
        .collect();
    let run = match hub_run {
        Some(r) => Some(r),
        None if follow => {
            let picked = plan_runs
                .iter()
                .find(|r| app.selected_run_id.as_deref() == Some(r.id.as_str()))
                .or_else(|| plan_runs.iter().find(|r| theme::is_live_status(&r.status)))
                .or_else(|| plan_runs.first())
                .cloned();
            if let Some(r) = &picked {
                if app.selected_run_id.as_deref() != Some(r.id.as_str()) {
                    app.selected_run_id = Some(r.id.clone());
                    app.blueprint_stage = None;
                }
            }
            picked
        }
        None => None,
    };

    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let left_w = if in_hub { 0.0 } else { PLANS_LIST_W };
    let right = Rect::from_min_max(Pos2::new(full.right() - INSPECTOR_W, full.top()), full.max);
    let left = Rect::from_min_size(full.min, Vec2::new(left_w, full.height()));
    let center = Rect::from_min_max(Pos2::new(left.right(), full.top()), right.left_bottom());
    let line = Stroke::new(1.0_f32, theme::border_subtle());
    if !in_hub {
        ui.painter().vline(left.right() - 0.5, full.y_range(), line);
    }
    ui.painter().vline(right.left() + 0.5, full.y_range(), line);

    if !in_hub {
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
            plans_column(ui, app, &factory, &names, &shown);
        });
    }
    let Some(bp) = factory.blueprint_named(Some(&shown)).cloned() else {
        ui.scope_builder(egui::UiBuilder::new().max_rect(center.shrink(24.0)), |ui| {
            empty_state(
                ui,
                "No plan",
                &trf("'{}' does not define a plan.", &[&factory_name]),
            )
        });
        return;
    };
    let stages: Vec<StageConfig> = flow_order(&bp).into_iter().cloned().collect();
    if app
        .blueprint_stage
        .as_ref()
        .is_none_or(|s| !bp.stages.contains_key(s))
    {
        app.blueprint_stage = run
            .as_ref()
            .and_then(|r| r.current_stage.clone())
            .filter(|s| bp.stages.contains_key(s))
            .or_else(|| stages.first().map(|s| s.name.clone()));
    }
    let ctx_run = run.filter(|_| follow);
    ui.scope_builder(egui::UiBuilder::new().max_rect(center), |ui| {
        plans_canvas(
            ui,
            app,
            &factory,
            &shown,
            &bp,
            &stages,
            ctx_run.as_ref(),
            &plan_runs,
            in_hub,
        );
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
        plans_inspector(
            ui,
            app,
            &factory,
            &shown,
            &bp,
            &stages,
            ctx_run.as_ref(),
            follow,
        );
    });
}

fn padded<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .inner_margin(Margin::same(24))
        .show(ui, add)
        .inner
}

fn column_header(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let rect = Rect::from_min_size(ui.max_rect().min, Vec2::new(ui.max_rect().width(), 44.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(14.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
        add,
    );
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, theme::border_subtle()),
    );
    ui.advance_cursor_after_rect(rect);
}

fn section_label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(tr(text).to_uppercase())
            .font(theme::semibold(10.5))
            .color(theme::text_muted()),
    );
}

fn plans_column(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    names: &[String],
    shown: &str,
) {
    let mut add_plan = false;
    column_header(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        avatar(ui.painter(), rect.center(), 10.0, &factory.name);
        let all: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
        let mut pick: Option<String> = None;
        let trigger = ui
            .add(
                egui::Button::new((
                    RichText::new(&factory.name)
                        .font(theme::semibold(13.0))
                        .color(theme::text_primary()),
                    icon_image("chevron-down", 14.0, theme::text_muted()),
                ))
                .frame(false)
                .min_size(Vec2::new(0.0, 26.0)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        trigger.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr("Switch project")));
        egui::Popup::menu(&trigger).show(|ui| {
            for n in &all {
                if ui.selectable_label(*n == factory.name, n).clicked() {
                    pick = Some(n.clone());
                }
            }
        });
        if let Some(n) = pick {
            select_project(app, &n);
            app.blueprint_stage = None;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let b = ui
                .add(
                    egui::Button::image(icon_image("plus", 14.0, theme::text_secondary()))
                        .fill(theme::bg_elevated())
                        .stroke(Stroke::new(1.0_f32, theme::border_control()))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                        .min_size(Vec2::splat(26.0)),
                )
                .on_hover_text(tr("Add a plan (x-blueprints in factory.yaml)"));
            b.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr("Add a plan")));
            add_plan = b.clicked();
        });
    });
    if add_plan {
        open_factory_file(app, factory, Path::new("factory.yaml"));
        return;
    }

    let footer_h = 86.0;
    let body = Rect::from_min_max(
        ui.cursor().min,
        Pos2::new(ui.max_rect().right(), ui.max_rect().bottom() - footer_h),
    );
    let mut picked: Option<String> = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(body.shrink(8.0)), |ui| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            section_label(ui, &trf("Project plans ({})", &[&names.len()]));
        });
        ui.add_space(4.0);
        ScrollArea::vertical()
            .id_salt("plans_list")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for n in names {
                    let Some(bp) = factory.blueprint_named(Some(n)) else {
                        continue;
                    };
                    let live = app
                        .runs
                        .iter()
                        .filter(|r| {
                            r.factory_name == factory.name
                                && run_plan(r) == *n
                                && theme::is_live_status(&r.status)
                        })
                        .count();
                    if plan_card(ui, bp, n, n == shown, live) {
                        picked = Some(n.clone());
                    }
                }
            });
    });
    if let Some(n) = picked {
        app.plan_by_factory.insert(factory.name.clone(), n);
        app.blueprint_stage = None;
    }

    let footer = Rect::from_min_max(
        Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - footer_h),
        ui.max_rect().max,
    );
    ui.painter().hline(
        footer.x_range(),
        footer.top() + 0.5,
        Stroke::new(1.0_f32, theme::border_subtle()),
    );
    let mut open_yaml = false;
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(footer.shrink2(Vec2::new(12.0, 10.0))),
        |ui| {
            ui.horizontal(|ui| {
                ui.label(theme::muted("Project workers"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(trf("{} defined", &[&factory.workers.len()]))
                            .size(11.5)
                            .color(theme::text_secondary()),
                    );
                });
            });
            ui.add_space(2.0);
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::click());
            let p = ui.painter();
            p.rect(
                rect,
                theme::RADIUS_CONTROL,
                if resp.hovered() {
                    theme::bg_hover()
                } else {
                    theme::bg_elevated()
                },
                Stroke::new(1.0_f32, theme::border()),
                egui::StrokeKind::Inside,
            );
            paint_icon(
                ui,
                "file",
                Rect::from_center_size(
                    rect.left_center() + Vec2::new(16.0, 0.0),
                    Vec2::splat(13.0),
                ),
                theme::text_secondary(),
            );
            p.text(
                rect.left_center() + Vec2::new(30.0, 0.0),
                Align2::LEFT_CENTER,
                "factory.yaml",
                FontId::monospace(11.5),
                theme::text_primary(),
            );
            paint_icon(
                ui,
                "arrow-up-right",
                Rect::from_center_size(
                    rect.right_center() - Vec2::new(14.0, 0.0),
                    Vec2::splat(12.0),
                ),
                theme::text_muted(),
            );
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "factory.yaml"));
            open_yaml = resp.clicked();
        },
    );
    if open_yaml {
        open_factory_file(app, factory, Path::new("factory.yaml"));
    }
}

fn plan_card(ui: &mut Ui, bp: &BlueprintConfig, plan: &str, selected: bool, live: usize) -> bool {
    let description = bp
        .extensions
        .get("x-description")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let h = if description.is_some() { 66.0 } else { 48.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click());
    let hover = fx::tween(
        ui.ctx(),
        resp.id.with("hover"),
        if resp.hovered() || selected { 1.0 } else { 0.0 },
        0.15,
    );
    let p = ui.painter();
    if hover > 0.01 {
        p.rect_filled(
            rect,
            theme::RADIUS_CONTROL,
            theme::alpha(theme::bg_elevated(), (hover * 255.0) as u8),
        );
    }
    if selected {
        p.rect_stroke(
            rect,
            theme::RADIUS_CONTROL,
            Stroke::new(1.0_f32, theme::border()),
            egui::StrokeKind::Inside,
        );
    }
    let inner = rect.shrink2(Vec2::new(10.0, 9.0));
    let label = plan_label(bp, plan);
    let name = p.text(
        inner.left_top(),
        Align2::LEFT_TOP,
        &label,
        FontId::proportional(13.5),
        if selected {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    if plan == DEFAULT_BLUEPRINT {
        let text = tr("default");
        let galley = p.layout_no_wrap(
            text.to_string(),
            FontId::monospace(10.0),
            theme::text_secondary(),
        );
        let badge = Rect::from_min_size(
            Pos2::new(name.right() + 6.0, name.center().y - 8.0),
            galley.size() + Vec2::new(10.0, 4.0),
        );
        p.rect_stroke(
            badge,
            theme::RADIUS_CONTROL,
            Stroke::new(1.0_f32, theme::border_control()),
            egui::StrokeKind::Inside,
        );
        p.galley(
            badge.min + Vec2::new(5.0, 2.0),
            galley,
            theme::text_secondary(),
        );
    }
    if live > 0 {
        let text = active_label(live);
        let r = p.text(
            Pos2::new(inner.right(), name.center().y),
            Align2::RIGHT_CENTER,
            text,
            FontId::monospace(10.5),
            theme::text_secondary(),
        );
        fx::status_dot(
            ui.ctx(),
            p,
            Pos2::new(r.left() - 7.0, r.center().y),
            theme::text_secondary(),
            true,
        );
    }
    let mut y = inner.top() + 22.0;
    if let Some(d) = &description {
        p.text(
            Pos2::new(inner.left(), y),
            Align2::LEFT_TOP,
            truncate(d, 28),
            FontId::proportional(11.5),
            theme::text_muted(),
        );
        y += 18.0;
    }
    let gates: usize = bp.stages.values().map(|s| s.gates.len()).sum();
    p.text(
        Pos2::new(inner.left(), y),
        Align2::LEFT_TOP,
        format!(
            "{} · {}",
            stage_count_label(bp.stages.len()),
            gate_count_label(gates)
        ),
        FontId::monospace(10.5),
        theme::text_muted(),
    );
    focus_ring(ui, &resp, rect, theme::RADIUS_CONTROL);
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &label));
    resp.clicked()
}

fn stage_count_label(n: usize) -> String {
    if n == 1 {
        tr("1 stage").to_string()
    } else {
        trf("{} stages", &[&n])
    }
}

fn gate_count_label(n: usize) -> String {
    if n == 1 {
        tr("1 gate").to_string()
    } else {
        trf("{} gates", &[&n])
    }
}

fn mono_badge(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::monospace(10.5), color);
    let (rect, _) = ui.allocate_exact_size(galley.size() + Vec2::new(12.0, 6.0), Sense::hover());
    let p = ui.painter();
    p.rect(
        rect,
        theme::RADIUS_CONTROL,
        theme::bg_elevated(),
        Stroke::new(1.0_f32, theme::border_control()),
        egui::StrokeKind::Inside,
    );
    p.galley(rect.min + Vec2::new(6.0, 3.0), galley, color);
}

/// N-option segmented control laid out left to right; returns the index clicked, if any.
fn segment_n(ui: &mut Ui, labels: &[&str], active: usize) -> Option<usize> {
    let mut clicked = None;
    let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            let mut render = |ui: &mut Ui, order: Vec<usize>| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().interact_size.y = 28.0;
                ui.spacing_mut().button_padding = Vec2::new(11.0, 0.0);
                ui.set_height(28.0);
                for i in order {
                    let on = i == active;
                    let b = egui::Button::new(RichText::new(labels[i]).size(12.0).color(if on {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    }))
                    .fill(if on {
                        theme::bg_elevated()
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if on {
                        Stroke::new(1.0_f32, theme::border_control())
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(b).clicked() && !on {
                        clicked = Some(i);
                    }
                }
            };
            if rtl {
                render(ui, (0..labels.len()).rev().collect());
            } else {
                ui.horizontal(|ui| render(ui, (0..labels.len()).collect()));
            }
        });
    clicked
}

/// Two-option segmented control laid out left to right; returns the index clicked, if any.
fn segment(ui: &mut Ui, labels: [&str; 2], active: usize) -> Option<usize> {
    let mut clicked = None;
    let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            let mut render = |ui: &mut Ui, order: [usize; 2]| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().interact_size.y = 28.0;
                ui.spacing_mut().button_padding = Vec2::new(12.0, 0.0);
                ui.set_height(28.0);
                for i in order {
                    let on = i == active;
                    let b = egui::Button::new(RichText::new(labels[i]).size(12.5).color(if on {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    }))
                    .fill(if on {
                        theme::bg_elevated()
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(if on {
                        Stroke::new(1.0_f32, theme::border_control())
                    } else {
                        Stroke::NONE
                    })
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .min_size(Vec2::new(0.0, 28.0));
                    if ui.add(b).clicked() && !on {
                        clicked = Some(i);
                    }
                }
            };
            if rtl {
                render(ui, [1, 0]);
            } else {
                ui.horizontal(|ui| render(ui, [0, 1]));
            }
        });
    clicked
}

struct PlanEdge {
    points: Vec<Pos2>,
    label: Option<(Pos2, String)>,
    lit: bool,
}

struct PlanLayout {
    rects: HashMap<String, Rect>,
    start: Rect,
    end: Rect,
    edges: Vec<PlanEdge>,
}

/// Stages top to bottom; loops back run on the right, skips and early exits on the left.
fn layout_plan(
    bp: &BlueprintConfig,
    stages: &[StageConfig],
    offsets: &HashMap<String, Vec2>,
    reached: &dyn Fn(&str) -> bool,
    run_done: bool,
) -> PlanLayout {
    let cx = PLAN_NODE.x / 2.0;
    let start = Rect::from_center_size(Pos2::new(cx, PILL_H / 2.0), Vec2::new(64.0, PILL_H));
    let mut rects = HashMap::new();
    let mut y = PILL_H + PLAN_GAP;
    for s in stages {
        let r = Rect::from_min_size(Pos2::new(0.0, y), PLAN_NODE)
            .translate(offsets.get(&s.name).copied().unwrap_or_default());
        rects.insert(s.name.clone(), r);
        y += PLAN_NODE.y + PLAN_GAP;
    }
    let end = Rect::from_center_size(
        Pos2::new(cx, y - PLAN_GAP + PLAN_GAP + PILL_H / 2.0),
        Vec2::new(56.0, PILL_H),
    );
    let index: HashMap<&str, usize> = stages
        .iter()
        .enumerate()
        .map(|(i, s)| (s.name.as_str(), i))
        .collect();
    let short = |w: &Option<String>| w.as_deref().map(|t| truncate(t, 22));
    // Between stacked stages the label has a whole node width; side lanes would overlap the nodes.
    let long = |w: &Option<String>| w.as_deref().map(|t| truncate(t, 38));
    let mut edges = Vec::new();
    if let Some(first) = bp.start.as_deref().and_then(|s| rects.get(s)) {
        edges.push(PlanEdge {
            points: vec![
                start.center_bottom(),
                Pos2::new(start.center().x, first.top()),
            ],
            label: None,
            lit: bp.start.as_deref().is_some_and(reached) || run_done,
        });
    }
    let (mut right_lane, mut left_lane) = (0.0_f32, 0.0_f32);
    for (i, stage) in stages.iter().enumerate() {
        let from = rects[&stage.name];
        for t in &stage.transitions {
            let target = index.get(t.stage.as_str()).copied();
            let lit = reached(&stage.name)
                && (t.stage == "end" && run_done
                    || target.is_some_and(|j| reached(&stages[j].name) && j != i));
            let edge = match target {
                Some(j) if j == i + 1 => {
                    let to = rects[&stages[j].name];
                    let a = from.center_bottom();
                    let b = Pos2::new(a.x, to.top());
                    let b = if (to.center().x - a.x).abs() > 1.0 {
                        to.center_top()
                    } else {
                        b
                    };
                    PlanEdge {
                        label: long(&t.when).map(|l| (a.lerp(b, 0.5), l)),
                        points: vec![
                            a,
                            Pos2::new(a.x, (a.y + b.y) / 2.0),
                            Pos2::new(b.x, (a.y + b.y) / 2.0),
                            b,
                        ],
                        lit,
                    }
                }
                Some(j) if j == i => {
                    let a = from.left_center() + Vec2::new(0.0, 10.0);
                    let b = from.left_center() - Vec2::new(0.0, 10.0);
                    let x = from.left() - 28.0;
                    PlanEdge {
                        points: vec![a, Pos2::new(x, a.y), Pos2::new(x, b.y), b],
                        label: short(&t.when).map(|l| {
                            (
                                Pos2::new(
                                    x - 10.0 - 3.0 * l.chars().count() as f32,
                                    from.center().y,
                                ),
                                l,
                            )
                        }),
                        lit: false,
                    }
                }
                Some(j) if j < i => {
                    let to = rects[&stages[j].name];
                    right_lane += 1.0;
                    let x = from.right().max(to.right()) + 30.0 + 26.0 * (right_lane - 1.0);
                    let a = from.right_center();
                    let b = to.right_center();
                    PlanEdge {
                        points: vec![a, Pos2::new(x, a.y), Pos2::new(x, b.y), b],
                        label: short(&t.when).map(|l| (Pos2::new(x, (a.y + b.y) / 2.0), l)),
                        lit: false,
                    }
                }
                Some(j) => {
                    let to = rects[&stages[j].name];
                    left_lane += 1.0;
                    let x = from.left().min(to.left()) - 30.0 - 26.0 * (left_lane - 1.0);
                    let a = from.left_center() + Vec2::new(0.0, 12.0);
                    let b = to.left_center();
                    PlanEdge {
                        points: vec![a, Pos2::new(x, a.y), Pos2::new(x, b.y), b],
                        label: short(&t.when).map(|l| (Pos2::new(x, (a.y + b.y) / 2.0), l)),
                        lit,
                    }
                }
                None if t.stage == "end" && i + 1 == stages.len() => {
                    let a = from.center_bottom();
                    let b = Pos2::new(end.center().x, end.top());
                    PlanEdge {
                        label: long(&t.when).map(|l| (a.lerp(b, 0.5), l)),
                        points: vec![
                            a,
                            Pos2::new(a.x, (a.y + b.y) / 2.0),
                            Pos2::new(b.x, (a.y + b.y) / 2.0),
                            b,
                        ],
                        lit,
                    }
                }
                None => {
                    left_lane += 1.0;
                    let x = from.left() - 30.0 - 26.0 * (left_lane - 1.0);
                    let a = from.left_center() + Vec2::new(0.0, 12.0);
                    let b = end.left_center();
                    PlanEdge {
                        points: vec![a, Pos2::new(x, a.y), Pos2::new(x, b.y), b],
                        label: short(&t.when).map(|l| (Pos2::new(x, (a.y + b.y) / 2.0), l)),
                        lit,
                    }
                }
            };
            edges.push(edge);
        }
    }
    PlanLayout {
        rects,
        start,
        end,
        edges,
    }
}

fn draw_arrow_path(painter: &egui::Painter, points: &[Pos2], color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    painter.add(egui::Shape::line(points.to_vec(), stroke));
    if let [.., a, b] = points {
        let dir = (*b - *a).normalized();
        let n = Vec2::new(-dir.y, dir.x);
        painter.add(egui::Shape::convex_polygon(
            vec![*b, *b - dir * 6.0 + n * 3.5, *b - dir * 6.0 - n * 3.5],
            color,
            Stroke::NONE,
        ));
    }
}

fn label_pill(painter: &egui::Painter, center: Pos2, text: &str, fg: Color32) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::monospace(10.0), fg);
    let rect = Rect::from_center_size(center, galley.size() + Vec2::new(12.0, 6.0));
    painter.rect(
        rect,
        theme::RADIUS_CONTROL,
        theme::bg_base(),
        Stroke::new(1.0_f32, theme::border_control()),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + Vec2::new(6.0, 3.0), galley, fg);
}

#[derive(Clone, Copy, PartialEq)]
enum StageRun {
    Structure,
    Done,
    Current,
    Gate,
    Waiting,
}

#[allow(clippy::too_many_arguments)]
fn plans_canvas(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    plan: &str,
    bp: &BlueprintConfig,
    stages: &[StageConfig],
    run: Option<&RunRecord>,
    plan_runs: &[RunRecord],
    in_hub: bool,
) {
    let follow = in_hub || app.plans_follow;
    let mut launch = false;
    column_header(ui, |ui| {
        ui.label(
            RichText::new(plan_label(bp, plan))
                .size(15.0)
                .color(theme::text_primary()),
        );
        mono_badge(
            ui,
            if plan == DEFAULT_BLUEPRINT {
                tr("default")
            } else {
                "x-blueprints"
            },
            theme::text_secondary(),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if in_hub {
                return;
            }
            launch = ui.add(icon_button("play", "Launch", false)).clicked();
            let live = plan_runs.iter().any(|r| theme::is_live_status(&r.status));
            let follow_label = if live {
                format!("{}  ●", tr("Follow a run"))
            } else {
                format!("{} ({})", tr("Follow a run"), plan_runs.len())
            };
            if let Some(i) = segment(
                ui,
                [tr("Structure"), &follow_label],
                if follow { 1 } else { 0 },
            ) {
                app.plans_follow = i == 1;
                app.blueprint_stage = None;
            }
        });
    });
    if launch {
        new_run_for_plan(app, &factory.name, plan);
    }

    let entered = run.map(|r| entered_stages(app, &r.id)).unwrap_or_default();
    let pending_gates: HashMap<String, GateRecord> = run
        .map(|r| {
            app.gates
                .iter()
                .filter(|g| g.run_id == r.id && g.decision.is_none())
                .map(|g| (g.stage.clone(), g.clone()))
                .collect()
        })
        .unwrap_or_default();
    let run_done = run.is_some_and(|r| r.status == "done");
    let current = run
        .filter(|r| r.status != "done")
        .and_then(|r| r.current_stage.clone());
    let durations = run.map(|r| stage_durations(app, r)).unwrap_or_default();
    let state_of = |name: &str| -> StageRun {
        if !follow {
            StageRun::Structure
        } else if pending_gates.contains_key(name) {
            StageRun::Gate
        } else if current.as_deref() == Some(name) {
            StageRun::Current
        } else if run_done || entered.contains(name) {
            StageRun::Done
        } else {
            StageRun::Waiting
        }
    };

    if follow {
        let rect = Rect::from_min_size(ui.cursor().min, Vec2::new(ui.max_rect().width(), 40.0));
        let mut pick: Option<String> = None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(Vec2::new(14.0, 0.0)))
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                let label = |r: &RunRecord| {
                    format!(
                        "#{}  {}",
                        short_id(&r.id),
                        r.branch.as_deref().unwrap_or(&truncate(&r.task, 30))
                    )
                };
                match run {
                    Some(r) if in_hub => {
                        ui.label(
                            RichText::new(label(r))
                                .font(FontId::monospace(11.5))
                                .color(theme::text_primary()),
                        );
                    }
                    _ if plan_runs.is_empty() => {
                        ui.label(theme::caption("No run on this plan yet."));
                    }
                    _ => {
                        ComboBox::from_id_salt("plans_run")
                            .icon(combo_chevron)
                            .selected_text(
                                RichText::new(run.map(label).unwrap_or_default())
                                    .font(FontId::monospace(11.5)),
                            )
                            .width(280.0)
                            .show_ui(ui, |ui| {
                                for r in plan_runs {
                                    let on = run.is_some_and(|x| x.id == r.id);
                                    let text = format!("{}  · {}", label(r), tr(&r.status));
                                    if ui.selectable_label(on, text).clicked() {
                                        pick = Some(r.id.clone());
                                    }
                                }
                            });
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (label, color) in [
                        ("waiting", theme::status_idle()),
                        ("gate", theme::amber()),
                        ("active", theme::text_secondary()),
                        ("finished", theme::emerald()),
                    ] {
                        ui.label(theme::muted(label));
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.0, color);
                        ui.add_space(6.0);
                    }
                });
            },
        );
        ui.advance_cursor_after_rect(rect);
        if let Some(id) = pick {
            app.selected_run_id = Some(id);
            app.blueprint_stage = None;
        }
    }

    let canvas = Rect::from_min_max(ui.cursor().min, ui.max_rect().max);
    let key = format!("{}/{plan}", factory.name);
    let mut scene_rect = app.bp_scene.get(&key).copied().unwrap_or(Rect::ZERO);
    let offsets = app.bp_node_offsets.get(&key).cloned().unwrap_or_default();
    let reached = |s: &str| entered.contains(s) || current.as_deref() == Some(s);
    let layout = layout_plan(bp, stages, &offsets, &reached, run_done);
    let mut dragged: Vec<(String, Vec2)> = Vec::new();
    let mut clicked_stage: Option<String> = None;
    let selected = app.blueprint_stage.clone();
    ui.scope_builder(egui::UiBuilder::new().max_rect(canvas), |ui| {
        ui.set_clip_rect(canvas);
        dotted_grid(ui.painter(), canvas);
        // egui scales the scene layer after rasterising its text, so going past 100% blurs it.
        egui::Scene::new()
            .zoom_range(0.3..=1.0)
            .show(ui, &mut scene_rect, |ui| {
                let painter = ui.painter().clone();
                let bounds = layout
                    .rects
                    .values()
                    .fold(layout.start.union(layout.end), |acc, r| acc.union(*r))
                    .expand2(Vec2::new(210.0, 40.0));
                ui.allocate_rect(bounds, Sense::hover());
                let edge_color = |lit: bool| {
                    if follow && lit {
                        theme::text_primary()
                    } else if follow {
                        theme::alpha(theme::text_muted(), 110)
                    } else {
                        theme::border_control()
                    }
                };
                for e in &layout.edges {
                    draw_arrow_path(&painter, &e.points, edge_color(e.lit));
                }
                for e in &layout.edges {
                    if let Some((pos, text)) = &e.label {
                        label_pill(&painter, *pos, text, theme::text_secondary());
                    }
                }
                for (rect, text, filled) in [
                    (layout.start, tr("start"), false),
                    (layout.end, tr("end"), true),
                ] {
                    painter.rect(
                        rect,
                        theme::RADIUS_CONTROL,
                        theme::bg_base(),
                        Stroke::new(1.0_f32, theme::border_control()),
                        egui::StrokeKind::Inside,
                    );
                    let dot = rect.left_center() + Vec2::new(11.0, 0.0);
                    if filled {
                        painter.circle_stroke(dot, 2.5, Stroke::new(1.2_f32, theme::text_muted()));
                    } else {
                        painter.circle_filled(dot, 2.5, theme::text_muted());
                    }
                    painter.text(
                        dot + Vec2::new(8.0, 0.0),
                        Align2::LEFT_CENTER,
                        text,
                        FontId::monospace(10.5),
                        theme::text_secondary(),
                    );
                }
                for (i, stage) in stages.iter().enumerate() {
                    let rect = layout.rects[&stage.name];
                    let resp = ui.interact(
                        rect,
                        Id::unique(("plan_node", &key, &stage.name)),
                        Sense::click_and_drag(),
                    );
                    if resp.dragged() {
                        dragged.push((stage.name.clone(), resp.drag_delta()));
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    }
                    let state = state_of(&stage.name);
                    draw_plan_node(
                        ui,
                        rect,
                        stage,
                        bp,
                        factory,
                        i,
                        state,
                        selected.as_deref() == Some(stage.name.as_str()),
                        resp.hovered(),
                        durations.get(&stage.name).copied(),
                        pending_gates.get(&stage.name),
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
                            Role::Button,
                            true,
                            selected.as_deref() == Some(stage.name.as_str()),
                            stage.display_name.as_deref().unwrap_or(&stage.name),
                        )
                    });
                    if resp.clicked() {
                        clicked_stage = Some(stage.name.clone());
                    }
                }
            });
    });
    if let Some(s) = clicked_stage {
        app.blueprint_stage = Some(s);
    }
    if !dragged.is_empty() {
        let entry = app.bp_node_offsets.entry(key.clone()).or_default();
        for (name, delta) in dragged {
            *entry.entry(name).or_default() += delta;
        }
    }

    let zoom = if scene_rect.width() > 0.0 {
        canvas.width() / scene_rect.width()
    } else {
        1.0
    };
    let bar = Rect::from_min_size(
        canvas.left_bottom() + Vec2::new(14.0, -44.0),
        Vec2::new(209.0, 30.0),
    );
    // An area above the scene's layer, which would otherwise take the clicks meant for the bar.
    egui::Area::new(ui.scope_id().with(("plan_zoom_bar", &key)))
        .order(egui::Order::Middle)
        .fixed_pos(bar.min)
        .show(ui.ctx(), |ui| match plan_zoom_bar(ui, zoom) {
            Some(PlanZoomAction::Scale(factor)) if scene_rect != Rect::ZERO => {
                scene_rect =
                    Rect::from_center_size(scene_rect.center(), scene_rect.size() * factor);
            }
            Some(PlanZoomAction::Fit) => {
                scene_rect = Rect::ZERO;
            }
            Some(PlanZoomAction::Reset) => {
                app.bp_node_offsets.remove(&key);
                scene_rect = Rect::ZERO;
            }
            _ => {}
        });
    app.bp_scene.insert(key, scene_rect);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PlanZoomAction {
    Scale(f32),
    Fit,
    Reset,
}

fn plan_zoom_bar(ui: &mut Ui, zoom: f32) -> Option<PlanZoomAction> {
    let mut action = None;
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(4, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().interact_size.y = 22.0;
                ui.spacing_mut().button_padding = Vec2::new(6.0, 0.0);
                ui.set_height(22.0);
                let flat = |t: &str| {
                    egui::Button::new(RichText::new(t).size(12.0).color(theme::text_secondary()))
                        .frame(false)
                        .min_size(Vec2::new(22.0, 22.0))
                };
                for (label, factor) in [("−", 1.25), ("", 0.0), ("+", 0.8)] {
                    if label.is_empty() {
                        ui.label(
                            RichText::new(format!("{:.0}%", zoom * 100.0))
                                .font(FontId::monospace(11.0))
                                .color(theme::text_muted()),
                        );
                        continue;
                    }
                    let enabled = label != "+" || zoom < 0.999;
                    if ui.add_enabled(enabled, flat(label)).clicked() {
                        action = Some(PlanZoomAction::Scale(factor));
                    }
                }
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);
                if ui.add(flat(tr("Fit"))).clicked() {
                    action = Some(PlanZoomAction::Fit);
                }
                ui.add_space(6.0);
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(tr("Reset"))
                                .size(12.0)
                                .color(theme::text_muted()),
                        )
                        .frame(false)
                        .min_size(Vec2::new(22.0, 22.0)),
                    )
                    .clicked()
                {
                    action = Some(PlanZoomAction::Reset);
                }
            });
        });
    action
}

#[allow(clippy::too_many_arguments)]
fn draw_plan_node(
    ui: &Ui,
    rect: Rect,
    stage: &StageConfig,
    bp: &BlueprintConfig,
    factory: &Factory,
    index: usize,
    state: StageRun,
    selected: bool,
    hovered: bool,
    duration: Option<i64>,
    gate: Option<&GateRecord>,
) {
    let ctx = ui.ctx();
    let painter = ui.painter();
    let hover = fx::tween(
        ctx,
        Id::unique(("plan_node_hover", &stage.name)),
        if hovered { 1.0 } else { 0.0 },
        0.15,
    );
    let dim = if state == StageRun::Waiting {
        0.45
    } else {
        1.0
    };
    let fade = |c: Color32| theme::alpha(c, (255.0 * dim) as u8);
    let gate_state = state == StageRun::Gate;
    let fill = if gate_state {
        theme::lerp_color(theme::bg_card(), theme::amber(), 0.08)
    } else if selected && state == StageRun::Structure {
        theme::bg_elevated()
    } else {
        theme::lerp_color(theme::bg_card(), theme::bg_card_hover(), hover)
    };
    if gate_state {
        fx::glow(
            painter,
            rect,
            theme::RADIUS_CARD,
            theme::amber(),
            0.2 + 0.3 * fx::pulse(ctx, 1.4),
        );
    }
    painter.rect_filled(rect, theme::RADIUS_CARD, fill);
    let (width, border) = if gate_state {
        (1.5_f32, theme::amber())
    } else if selected {
        (1.5_f32, theme::text_primary())
    } else if state == StageRun::Current {
        (1.2_f32, theme::text_secondary())
    } else {
        (1.0_f32, fade(theme::border_control()))
    };
    painter.rect_stroke(
        rect,
        theme::RADIUS_CARD,
        Stroke::new(width, border),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink2(Vec2::new(13.0, 11.0));
    painter.text(
        inner.left_top(),
        Align2::LEFT_TOP,
        format!("{:02}", index + 1),
        FontId::monospace(10.5),
        fade(theme::text_muted()),
    );
    let right_top = Pos2::new(inner.right(), inner.top() + 6.0);
    match state {
        StageRun::Done | StageRun::Current => {
            let mut x = inner.right();
            if state == StageRun::Done {
                let b = Rect::from_center_size(Pos2::new(x - 8.0, right_top.y), Vec2::splat(16.0));
                painter.rect_stroke(
                    b,
                    theme::RADIUS_CONTROL,
                    Stroke::new(1.0_f32, theme::emerald()),
                    egui::StrokeKind::Inside,
                );
                paint_icon(
                    ui,
                    "check",
                    Rect::from_center_size(b.center(), Vec2::splat(11.0)),
                    theme::emerald(),
                );
                x -= 24.0;
            } else {
                fx::status_dot(
                    ctx,
                    painter,
                    Pos2::new(x - 5.0, right_top.y),
                    theme::text_secondary(),
                    true,
                );
                x -= 16.0;
            }
            if let Some(d) = duration {
                painter.text(
                    Pos2::new(x, right_top.y),
                    Align2::RIGHT_CENTER,
                    format_duration(d),
                    FontId::monospace(10.5),
                    theme::text_secondary(),
                );
            }
        }
        StageRun::Gate => {
            let name = gate.map(|g| g.gate.as_str()).unwrap_or("gate");
            let text = match duration {
                Some(d) => format!(
                    "{name} · {}",
                    format_duration(d).split(' ').next().unwrap_or("")
                ),
                None => name.to_string(),
            };
            gate_badge(painter, right_top, &text, true);
        }
        StageRun::Structure | StageRun::Waiting => {
            if let Some(g) = stage.gates.keys().next() {
                gate_badge(painter, right_top, g, false);
            } else {
                let source = match &stage.prompt_file {
                    Some(p) => p.to_string_lossy().to_string(),
                    None => "inline".to_string(),
                };
                painter.text(
                    right_top,
                    Align2::RIGHT_CENTER,
                    truncate(&source, 22),
                    FontId::monospace(10.0),
                    fade(theme::text_muted()),
                );
            }
        }
    }
    painter.text(
        Pos2::new(inner.left(), inner.top() + 18.0),
        Align2::LEFT_TOP,
        truncate(stage.display_name.as_deref().unwrap_or(&stage.name), 24),
        FontId::proportional(14.5),
        fade(theme::text_primary()),
    );
    let worker = stage
        .worker
        .as_deref()
        .or(bp.worker.as_deref())
        .unwrap_or("-");
    let bottom = inner.bottom() - 6.0;
    let icon_rect =
        Rect::from_center_size(Pos2::new(inner.left() + 6.0, bottom), Vec2::splat(12.0));
    paint_icon(ui, "bot", icon_rect, fade(theme::text_muted()));
    painter.text(
        Pos2::new(inner.left() + 17.0, bottom),
        Align2::LEFT_CENTER,
        worker,
        FontId::proportional(11.5),
        fade(theme::text_secondary()),
    );
    painter.text(
        Pos2::new(inner.right(), bottom),
        Align2::RIGHT_CENTER,
        stage_model_label(stage, bp, factory),
        FontId::monospace(10.5),
        fade(theme::text_muted()),
    );
}

fn gate_badge(painter: &egui::Painter, right_center: Pos2, text: &str, strong: bool) {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::monospace(10.0), theme::amber());
    let rect = Rect::from_min_size(
        Pos2::new(
            right_center.x - galley.size().x - 24.0,
            right_center.y - 9.0,
        ),
        Vec2::new(galley.size().x + 24.0, 18.0),
    );
    painter.rect(
        rect,
        theme::RADIUS_CONTROL,
        theme::alpha(theme::amber(), if strong { 30 } else { 16 }),
        Stroke::new(
            1.0_f32,
            theme::alpha(theme::amber(), if strong { 200 } else { 90 }),
        ),
        egui::StrokeKind::Inside,
    );
    diamond(
        painter,
        rect.left_center() + Vec2::new(9.0, 0.0),
        3.5,
        theme::amber(),
    );
    painter.galley(
        rect.min + Vec2::new(17.0, 9.0 - galley.size().y / 2.0),
        galley,
        theme::amber(),
    );
}

fn inspector_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn kv_row(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr(label))
                .size(12.0)
                .color(theme::text_secondary()),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(value)
                    .font(FontId::monospace(11.5))
                    .color(theme::text_primary()),
            );
        });
    });
}

/// A full-width row button: icon, label, right detail. Returns true when clicked.
fn link_row(ui: &mut Ui, icon_name: &str, label: &str, detail: &str, mono: bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    let p = ui.painter();
    p.rect(
        rect,
        theme::RADIUS_CONTROL,
        if resp.hovered() {
            theme::bg_elevated()
        } else {
            theme::bg_card()
        },
        Stroke::new(1.0_f32, theme::border()),
        egui::StrokeKind::Inside,
    );
    paint_icon(
        ui,
        icon_name,
        Rect::from_center_size(rect.left_center() + Vec2::new(16.0, 0.0), Vec2::splat(13.0)),
        theme::text_secondary(),
    );
    p.text(
        rect.left_center() + Vec2::new(30.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        if mono {
            FontId::monospace(11.5)
        } else {
            FontId::proportional(12.5)
        },
        theme::text_primary(),
    );
    p.text(
        rect.right_center() - Vec2::new(10.0, 0.0),
        Align2::RIGHT_CENTER,
        detail,
        FontId::proportional(11.0),
        theme::text_muted(),
    );
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    resp.clicked()
}

#[allow(clippy::too_many_arguments)]
fn plans_inspector(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    plan: &str,
    bp: &BlueprintConfig,
    stages: &[StageConfig],
    run: Option<&RunRecord>,
    follow: bool,
) {
    let Some(stage) = app
        .blueprint_stage
        .as_ref()
        .and_then(|s| bp.stages.get(s))
        .cloned()
    else {
        return;
    };
    let index = stages
        .iter()
        .position(|s| s.name == stage.name)
        .unwrap_or(0);
    let gate = run.and_then(|r| {
        app.gates
            .iter()
            .find(|g| g.run_id == r.id && g.stage == stage.name && g.decision.is_none())
            .cloned()
    });
    let state = match run {
        _ if !follow => StageRun::Structure,
        None => StageRun::Waiting,
        Some(r) => {
            if gate.is_some() {
                StageRun::Gate
            } else if r.status != "done" && r.current_stage.as_deref() == Some(stage.name.as_str())
            {
                StageRun::Current
            } else if r.status == "done" || entered_stages(app, &r.id).contains(&stage.name) {
                StageRun::Done
            } else {
                StageRun::Waiting
            }
        }
    };

    let mut open_editor = false;
    column_header(ui, |ui| {
        ui.label(
            RichText::new(format!("{:02}", index + 1))
                .font(FontId::monospace(11.0))
                .color(theme::text_muted()),
        );
        ui.label(
            RichText::new(stage.display_name.as_deref().unwrap_or(&stage.name))
                .size(15.0)
                .color(theme::text_primary()),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match state {
            StageRun::Structure => {
                open_editor = ui
                    .add(icon_button("pencil", "Edit", false).min_size(Vec2::new(0.0, 26.0)))
                    .clicked();
            }
            StageRun::Gate => theme::badge_pill(
                ui,
                &format!("◆ {}", tr("Pending")),
                theme::amber(),
                theme::alpha(theme::amber(), 28),
            ),
            StageRun::Current => theme::status_pill(ui, "working"),
            StageRun::Done => theme::status_pill(ui, "done"),
            StageRun::Waiting => theme::status_pill(ui, "pending"),
        });
    });
    if open_editor {
        let rel = stage
            .prompt_file
            .clone()
            .unwrap_or_else(|| stage.source_file.clone());
        open_factory_file(app, factory, &rel);
        return;
    }

    let mut model_edit: Option<String> = None;
    let mut gate_action: Option<(String, &'static str, Option<String>)> = None;
    let mut goto: Option<RunHubTab> = None;
    let body = Rect::from_min_max(ui.cursor().min, ui.max_rect().max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ScrollArea::vertical()
            .id_salt("plan_inspector")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    if follow {
                        if let (Some(g), Some(r)) = (&gate, run) {
                            gate_action = gate_card(ui, app, g, r);
                            ui.add_space(4.0);
                        }
                        if let Some(r) = run {
                            run_stage_section(ui, &stage, bp, factory, r);
                            ui.add_space(4.0);
                            section_label(ui, "Quick run access");
                            if link_row(
                                ui,
                                "square-terminal",
                                tr("Open the terminal session"),
                                "↗",
                                false,
                            ) {
                                goto = Some(RunHubTab::Terminal);
                            }
                            if link_row(
                                ui,
                                "git-compare",
                                tr("Inspect the branch on GitHub"),
                                "↗",
                                false,
                            ) {
                                goto = Some(RunHubTab::Pr);
                            }
                            ui.add_space(4.0);
                        }
                        transitions_section(ui, &stage, stages, index, "Possible next steps");
                        return;
                    }
                    structure_sections(ui, &stage, bp, factory, plan, &mut model_edit);
                    transitions_section(ui, &stage, stages, index, "Transitions");
                });
            });
    });

    if let Some(model) = model_edit {
        app.set_stage_model(
            &factory.name,
            &format!("{}.stages.{}", plan_yaml_key(plan), stage.name),
            &stage,
            &model,
        );
    }
    if let Some((id, decision, feedback)) = gate_action {
        app.gate_feedback.remove(&id);
        app.resolve_gate(id, decision, feedback);
    }
    if let (Some(tab), Some(r)) = (goto, run) {
        let id = r.id.clone();
        open_run_hub(app, &id);
        app.run_hub_tab = tab;
    }
}

fn structure_sections(
    ui: &mut Ui,
    stage: &StageConfig,
    bp: &BlueprintConfig,
    factory: &Factory,
    plan: &str,
    model_edit: &mut Option<String>,
) {
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width(), 22.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            if let Some(file) = &stage.prompt_file {
                mono_badge(ui, &file.to_string_lossy(), theme::text_secondary());
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{}.stages.{}", plan_yaml_key(plan), stage.name))
                            .font(FontId::monospace(10.5))
                            .color(theme::text_muted()),
                    )
                    .truncate(),
                );
            });
        },
    );
    inspector_card(ui, |ui| {
        let worker = stage.worker.as_deref().or(bp.worker.as_deref());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr("Worker"))
                    .size(12.0)
                    .color(theme::text_secondary()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(worker.unwrap_or("-"))
                        .size(12.5)
                        .color(theme::text_primary()),
                );
                icon(ui, "bot", 13.0, theme::text_secondary());
            });
        });
        divider(ui);
        let inherited = factory
            .effective_worker_model(worker)
            .unwrap_or(tr("CLI default"))
            .to_string();
        let current = stage.model().unwrap_or("").to_string();
        let inherit_label = trf("Inherited ({})", &[&inherited]);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr("Model"))
                    .size(12.0)
                    .color(theme::text_secondary()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ComboBox::from_id_salt(("stage_model", &stage.name))
                    .icon(combo_chevron)
                    .selected_text(
                        RichText::new(truncate(
                            if current.is_empty() {
                                &inherited
                            } else {
                                &current
                            },
                            16,
                        ))
                        .font(FontId::monospace(11.5)),
                    )
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(current.is_empty(), &inherit_label)
                            .clicked()
                            && !current.is_empty()
                        {
                            *model_edit = Some(String::new());
                        }
                        for (id, label) in harness::CLAUDE_MODELS {
                            if ui.selectable_label(current == id, tr(label)).clicked()
                                && current != id
                            {
                                *model_edit = Some(id.to_string());
                            }
                        }
                    });
            });
        });
        ui.label(
            RichText::new(tr(
                "A launch profile with its own model still takes precedence.",
            ))
            .size(11.0)
            .color(theme::text_muted()),
        );
    });

    ui.add_space(4.0);
    let prompt = stage.prompt.as_deref().unwrap_or(tr("(no prompt)"));
    ui.horizontal(|ui| {
        section_label(ui, "Prompt");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let detail = if stage.prompt_file.is_some() {
                trf("{} lines", &[&prompt.lines().count()])
            } else {
                "inline".to_string()
            };
            ui.label(
                RichText::new(detail)
                    .font(FontId::monospace(10.5))
                    .color(theme::text_muted()),
            );
        });
    });
    inspector_card(ui, |ui| {
        let shown: String = prompt.lines().take(14).collect::<Vec<_>>().join("\n");
        ui.label(
            RichText::new(shown)
                .font(FontId::monospace(11.5))
                .color(theme::text_primary()),
        );
    });

    ui.add_space(4.0);
    if stage.gates.is_empty() {
        section_label(ui, "Gates");
        ui.label(theme::caption("No gate on this stage."));
    } else {
        section_label(ui, "Gate");
        for (name, g) in &stage.gates {
            inspector_card(ui, |ui| {
                ui.horizontal(|ui| {
                    diamond_icon(ui, theme::amber());
                    ui.label(
                        RichText::new(name)
                            .font(FontId::monospace(11.5))
                            .color(theme::amber()),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(theme::muted(
                            g.when
                                .as_deref()
                                .map(|w| truncate(w, 24))
                                .as_deref()
                                .unwrap_or(tr("Always")),
                        ));
                    });
                });
                if let Some(p) = &g.prompt {
                    ui.label(
                        RichText::new(truncate(p, 160))
                            .size(12.0)
                            .color(theme::text_secondary()),
                    );
                }
            });
        }
    }

    match (&stage.inputs, &stage.outputs) {
        (Some(i), Some(o)) => {
            ui.add_space(4.0);
            section_label(ui, "Inputs / outputs");
            inspector_card(ui, |ui| {
                ui.label(theme::muted("Input"));
                ui.label(RichText::new(i).size(12.0));
                divider(ui);
                ui.label(theme::muted("Output"));
                ui.label(RichText::new(o).size(12.0));
            });
        }
        (Some(v), None) | (None, Some(v)) => {
            ui.add_space(4.0);
            section_label(
                ui,
                if stage.inputs.is_some() {
                    "Inputs"
                } else {
                    "Outputs"
                },
            );
            ui.label(RichText::new(v).size(12.0).color(theme::text_secondary()));
        }
        (None, None) => {}
    }
    ui.add_space(4.0);
}

fn transitions_section(
    ui: &mut Ui,
    stage: &StageConfig,
    stages: &[StageConfig],
    index: usize,
    title: &str,
) {
    if stage.transitions.is_empty() {
        return;
    }
    section_label(ui, title);
    for t in &stage.transitions {
        let back = stages
            .iter()
            .position(|s| s.name == t.stage)
            .is_some_and(|j| j <= index);
        let when = t
            .when
            .as_deref()
            .map(|w| truncate(w, 26))
            .unwrap_or_else(|| tr("Always").to_string());
        link_row(
            ui,
            if back { "rotate-ccw" } else { "arrow-right" },
            &t.stage,
            &when,
            true,
        );
    }
}

fn gate_card(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    gate: &GateRecord,
    run: &RunRecord,
) -> Option<(String, &'static str, Option<String>)> {
    let mut action = None;
    Frame::new()
        .fill(theme::lerp_color(theme::bg_card(), theme::amber(), 0.05))
        .stroke(Stroke::new(1.0_f32, theme::alpha(theme::amber(), 200)))
        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                diamond_icon(ui, theme::amber());
                ui.label(
                    RichText::new(&gate.gate)
                        .font(FontId::monospace(11.5))
                        .color(theme::amber()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(theme::muted(&theme::time_ago(&gate.requested_at)));
                });
            });
            ui.label(
                RichText::new(&gate.summary)
                    .size(12.5)
                    .color(theme::text_primary()),
            );
            let fb = app.gate_feedback.entry(gate.id.clone()).or_default();
            ui.add(
                TextEdit::multiline(fb)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(8, 6))
                    .hint_text(tr("Note or revision request (optional)...")),
            );
            let fb = fb.clone();
            ui.columns(2, |cols| {
                let w = cols[0].available_width();
                if cols[0]
                    .add_sized(Vec2::new(w, 30.0), icon_button("check", "Approve", true))
                    .clicked()
                {
                    action = Some((gate.id.clone(), "approved", Some(fb.clone())));
                }
                let w = cols[1].available_width();
                if cols[1]
                    .add_sized(Vec2::new(w, 30.0), theme::ghost_button("Revise"))
                    .clicked()
                {
                    action = Some((gate.id.clone(), "revise", Some(fb.clone())));
                }
            });
        });
    let _ = run;
    action
}

fn run_stage_section(
    ui: &mut Ui,
    stage: &StageConfig,
    bp: &BlueprintConfig,
    factory: &Factory,
    run: &RunRecord,
) {
    inspector_card(ui, |ui| {
        section_label(ui, "Stage execution");
        kv_row(
            ui,
            "Worker",
            stage
                .worker
                .as_deref()
                .or(bp.worker.as_deref())
                .unwrap_or("-"),
        );
        kv_row(ui, "Model", &stage_model_label(stage, bp, factory));
        kv_row(
            ui,
            "Tokens / cost",
            &format!(
                "{} · {}",
                theme::format_compact_int(run.tokens_in + run.tokens_out),
                theme::format_run_cost(run)
            ),
        );
        kv_row(
            ui,
            "Branch",
            &truncate(run.branch.as_deref().unwrap_or("-"), 22),
        );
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

// Run hub

const EMBEDDED: &str = "embedded_view";

fn is_embedded(ui: &Ui) -> bool {
    ui.ctx()
        .data(|d| d.get_temp::<bool>(Id::unique(EMBEDDED)))
        .unwrap_or(false)
}

fn render_run_hub(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let Some(run) = app
        .selected_run_id
        .as_deref()
        .and_then(|id| app.run_by_id(id))
        .cloned()
    else {
        empty_state(ui, "No run selected", "Pick a run on the dashboard.");
        return;
    };
    let plan = run_plan(&run);
    let bp = app
        .load_factory_on_demand(&run.factory_name)
        .and_then(|f| f.blueprint_named(Some(&plan)).cloned());
    let stage_total = bp.as_ref().map(|b| b.stages.len()).unwrap_or(0);
    let reached = entered_stages(app, &run.id)
        .iter()
        .filter(|s| bp.as_ref().is_some_and(|b| b.stages.contains_key(*s)))
        .count();
    let plan_name = bp
        .as_ref()
        .map(|b| plan_label(b, &plan))
        .unwrap_or_else(|| plan.clone());
    let pending: Vec<GateRecord> = app
        .gates
        .iter()
        .filter(|g| g.run_id == run.id && g.decision.is_none())
        .cloned()
        .collect();
    let pr = run.branch.as_deref().and_then(|b| {
        app.github
            .iter()
            .filter(|(k, _)| k.starts_with(&run.factory_name))
            .filter_map(|(_, s)| s.as_ref().ok())
            .filter_map(|s| s.remote.as_ref().ok())
            .flat_map(|r| r.prs.iter())
            .find(|p| p.head == b)
            .map(|p| p.number)
    });
    let has_scores = !app.scores_for_run(&run.id).is_empty();

    let mut back = false;
    theme::card_frame()
        .inner_margin(Margin::same(0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("#{}", short_id(&run.id)))
                                .font(FontId::monospace(13.0))
                                .color(theme::text_primary()),
                        );
                        ui.label(
                            RichText::new(
                                run.branch.as_deref().unwrap_or(&truncate(&run.task, 40)),
                            )
                            .size(13.0)
                            .color(theme::text_primary()),
                        );
                        mono_badge(
                            ui,
                            &format!("{} / {plan_name}", run.factory_name),
                            theme::text_muted(),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(g) = pending.first() {
                                theme::badge_pill(
                                    ui,
                                    &format!("◆ Gate · {}", g.stage),
                                    theme::amber(),
                                    theme::alpha(theme::amber(), 28),
                                );
                            } else {
                                theme::status_pill(ui, &run.status);
                            }
                        });
                    });
                });
            divider(ui);
            Frame::new()
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let graph = format!("{} ({reached}/{stage_total})", tr("Graph"));
                        let gates = format!("{} ({})", tr("Gates"), pending.len());
                        let pr_label = pr
                            .map(|n| format!("PR #{n}"))
                            .unwrap_or_else(|| tr("Versioning").to_string());
                        let tabs = [
                            (RunHubTab::Terminal, tr("Terminal").to_string(), None),
                            (RunHubTab::Graph, graph, None),
                            (
                                RunHubTab::Gates,
                                gates,
                                (!pending.is_empty()).then_some(theme::amber()),
                            ),
                            (
                                RunHubTab::Scores,
                                tr("Scores").to_string(),
                                (!has_scores).then_some(theme::text_muted()),
                            ),
                            (RunHubTab::Pr, pr_label, None),
                        ];
                        for (tab, label, color) in tabs {
                            let on = app.run_hub_tab == tab;
                            let b = egui::Button::new(RichText::new(label).size(12.5).color(
                                color.unwrap_or(if on {
                                    theme::text_primary()
                                } else {
                                    theme::text_secondary()
                                }),
                            ))
                            .fill(if on {
                                theme::bg_elevated()
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(if on {
                                Stroke::new(1.0_f32, theme::border_control())
                            } else {
                                Stroke::NONE
                            })
                            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                            .min_size(Vec2::new(0.0, 26.0));
                            if ui.add(b).clicked() {
                                app.run_hub_tab = tab;
                            }
                        }
                    });
                });
            divider(ui);
            Frame::new()
                .inner_margin(Margin::symmetric(14, 7))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let model = run.profile.as_deref().unwrap_or("-");
                        let worktree = if run
                            .worktree
                            .as_deref()
                            .is_some_and(|w| Path::new(w).exists())
                        {
                            tr("worktree active")
                        } else {
                            tr("no worktree")
                        };
                        ui.label(
                            RichText::new(format!(
                                "{model} · {} tok · {} · {worktree}",
                                theme::format_compact_int(run.tokens_in + run.tokens_out),
                                theme::format_run_cost(&run),
                            ))
                            .font(FontId::monospace(11.0))
                            .color(theme::text_muted()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            back = ui
                                .add(
                                    egui::Button::new(theme::caption("Back to dashboard"))
                                        .frame(false),
                                )
                                .clicked();
                        });
                    });
                });
        });
    if back {
        app.selected_tab = NavTab::Runs;
        return;
    }
    ui.add_space(12.0);

    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::unique(EMBEDDED), true));
    match app.run_hub_tab {
        RunHubTab::Terminal => hub_terminal(ui, app, &run),
        RunHubTab::Graph => {
            theme::card_frame()
                .inner_margin(Margin::same(0))
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    render_plans(ui, app, Some(run.clone()));
                });
        }
        RunHubTab::Gates => render_gates_view(ui, app),
        RunHubTab::Scores => render_scores_view(ui, app),
        RunHubTab::Pr => {
            if let Some(manifest) = run
                .worktree
                .as_deref()
                .map(Path::new)
                .and_then(runner::load_workspace_manifest)
            {
                render_multi_repo_run_pr(ui, app, &run, &manifest);
            } else {
                run_finish_card(ui, app, &run);
                render_github_view(ui, app);
            }
        }
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::unique(EMBEDDED), false));
}

/// What the end-of-run steps did (commit, push, pull request, worktree), when they ran.
fn run_finish_card(ui: &mut Ui, app: &LocalFactoryApp, run: &RunRecord) {
    let Some(event) = app
        .stage_events
        .get(&run.id)
        .and_then(|evs| evs.iter().rev().find(|e| e.kind == "finish"))
    else {
        return;
    };
    let payload: serde_json::Value = serde_json::from_str(&event.payload_json).unwrap_or_default();
    theme::card_frame()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(tr("End of run")).size(13.5));
            if let Some(err) = payload["error"].as_str() {
                ui.label(RichText::new(err).size(12.0).color(theme::status_failed()));
            }
            for step in payload["done"].as_array().into_iter().flatten() {
                let text = step.as_str().unwrap_or_default();
                match text.split_whitespace().find(|w| w.contains("://")) {
                    Some(url) => {
                        ui.hyperlink_to(text, url);
                    }
                    None => {
                        ui.label(theme::caption(text));
                    }
                }
            }
        });
    ui.add_space(12.0);
}

fn hub_terminal(ui: &mut Ui, app: &mut LocalFactoryApp, run: &RunRecord) {
    if app.terminal_manager.get(&run.id).is_none() {
        empty_state(
            ui,
            "No terminal for this run",
            "Headless runs and runs from a previous session have no live terminal. Follow the graph instead.",
        );
        return;
    }
    app.active_terminal_run_id = Some(run.id.clone());
    let mut kill = false;
    ui.horizontal(|ui| {
        ui.label(theme::muted(terminal_widget::RELEASE_FOCUS_HINT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            kill = ui
                .add(theme::tinted_button("Kill", theme::rose()).min_size(Vec2::new(0.0, 26.0)))
                .clicked();
        });
    });
    if kill {
        app.close_pty_session(&run.id, true);
        app.set_status(trf("Killed session {}", &[&short_id(&run.id)]), false);
        return;
    }
    ui.add_space(6.0);
    if let Some(session) = app.terminal_manager.get(&run.id) {
        terminal_widget::render_terminal(ui, session, true);
    }
}

// Gates

fn render_gates_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let hub_run = is_embedded(ui)
        .then(|| app.selected_run_id.clone())
        .flatten();
    let scoped: Vec<&GateRecord> = app
        .filtered_gates()
        .into_iter()
        .filter(|g| hub_run.as_ref().is_none_or(|r| &g.run_id == r))
        .collect();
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
                    Id::unique(("gate_in", &gate.id)),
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
        scores_overview(ui, app);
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
                                fx::tween(ui.ctx(), Id::unique(("ring", &run.id)), target, 1.3);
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
                                    Id::unique(("history", &run.factory_name, values.len())),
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

/// Without a selected run: the latest scored runs of the active project and the average per scorer.
fn scores_overview(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let runs: Vec<RunRecord> = scoped_runs(app)
        .into_iter()
        .filter(|r| run_ratio(app, &r.id).is_some())
        .take(12)
        .collect();
    if runs.is_empty() {
        empty_state(ui, "No scores yet", "Re-score the run to evaluate it.");
        return;
    }
    let mut per_scorer: BTreeMap<String, Vec<f32>> = BTreeMap::new();
    for r in &runs {
        for sc in app.scores_for_run(&r.id) {
            per_scorer
                .entry(sc.scorer.clone())
                .or_default()
                .push(ratio_of(sc.score, sc.max));
        }
    }
    let mut pick: Option<String> = None;
    theme::section_card(ui, Some("Average per scorer"), |ui| {
        ui.horizontal_wrapped(|ui| {
            for (name, values) in &per_scorer {
                if let Some(m) = mean(values) {
                    theme::metric_badge(
                        ui,
                        name,
                        &format!("{:.0}%", m * 100.0),
                        Some(theme::score_color(m as f64, 1.0)),
                    );
                }
            }
        });
    });
    ui.add_space(GAP);
    theme::section_card(ui, Some("Latest scored runs"), |ui| {
        for r in &runs {
            let ratio = run_ratio(app, &r.id).unwrap_or(0.0);
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
            if resp.hovered() {
                ui.painter()
                    .rect_filled(rect, theme::RADIUS_CONTROL, theme::bg_elevated());
            }
            let p = ui.painter();
            p.text(
                rect.left_center() + Vec2::new(8.0, 0.0),
                Align2::LEFT_CENTER,
                format!("#{}", short_id(&r.id)),
                FontId::monospace(11.5),
                theme::text_muted(),
            );
            p.text(
                rect.left_center() + Vec2::new(70.0, 0.0),
                Align2::LEFT_CENTER,
                truncate(&r.task, 60),
                FontId::proportional(13.0),
                theme::text_primary(),
            );
            p.text(
                rect.right_center() - Vec2::new(8.0, 0.0),
                Align2::RIGHT_CENTER,
                format!("{:.0}%", ratio * 100.0),
                FontId::proportional(13.0),
                theme::score_color(ratio as f64, 1.0),
            );
            if resp.clicked() {
                pick = Some(r.id.clone());
            }
        }
    });
    if let Some(id) = pick {
        app.selected_run_id = Some(id);
    }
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
        let shown = fx::tween(ui.ctx(), Id::unique(("scorer_bar", sc.id)), ratio, 1.0);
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

const BENCH_LEFT_W: f32 = 304.0;

fn task_short_sha(task: &BenchmarkTask) -> Option<String> {
    let raw = match task.starting_repo_refs.first()? {
        StartingRepoRef::Object { git_ref, .. } => git_ref.as_str(),
        StartingRepoRef::Shorthand(s) => s.rsplit_once('@').map(|(_, r)| r)?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(format!("@{}", &trimmed[..trimmed.len().min(7)]))
    }
}

fn task_starting_ref_display(task: &BenchmarkTask) -> Option<String> {
    match task.starting_repo_refs.first()? {
        StartingRepoRef::Shorthand(s) => Some(s.clone()),
        StartingRepoRef::Object {
            code_forge,
            owner,
            repo,
            git_ref,
        } => Some(format!(
            "{code_forge}:{owner}/{repo}@{}",
            &git_ref[..git_ref.len().min(12)]
        )),
    }
}

fn suite_task_slugs(suite: &BenchmarkSuite) -> Vec<String> {
    if !suite.task_order.is_empty() {
        suite.task_order.clone()
    } else {
        suite.tasks.keys().cloned().collect()
    }
}

fn suite_applied_scorers(factory: &Factory, suite: &BenchmarkSuite) -> Vec<String> {
    if let Some(slugs) = &suite.x_scorers {
        if !slugs.is_empty() {
            return slugs.clone();
        }
    }
    let mut names: Vec<String> = factory.scorers.keys().cloned().collect();
    if suite.correctness_scorer.is_some() || names.is_empty() {
        names.push("correctness".to_string());
    }
    names
}

/// Latest benchmark record per task for a given `(factory, suite, ref)` (ordered by newest `id`).
fn latest_bench_by_task<'a>(
    rows: &'a [&'a BenchResultRecord],
    factory_ref: &str,
) -> BTreeMap<String, &'a BenchResultRecord> {
    let mut map = BTreeMap::new();
    for r in rows {
        if r.factory_ref == factory_ref {
            // `list_bench_results` is sorted `id ASC`, so inserting overwrites older runs with newer ones.
            map.insert(r.task.clone(), *r);
        }
    }
    map
}

/// Refs present in `suite_rows`, ordered newest-first by latest recorded `id`.
fn bench_refs_newest_first(suite_rows: &[&BenchResultRecord]) -> Vec<(String, i64, String)> {
    let mut latest: HashMap<&str, (i64, &str)> = HashMap::new();
    for r in suite_rows {
        let entry = latest
            .entry(r.factory_ref.as_str())
            .or_insert((r.id, r.at.as_str()));
        if r.id >= entry.0 {
            *entry = (r.id, r.at.as_str());
        }
    }
    let mut list: Vec<(String, i64, String)> = latest
        .into_iter()
        .map(|(k, (id, at))| (k.to_string(), id, at.to_string()))
        .collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.1));
    list
}

/// Summary badge for a suite card in the left column: `(delta_pts_opt, latest_at_opt)`.
fn suite_sidebar_summary(
    all_rows: &[BenchResultRecord],
    factory_name: &str,
    suite_slug: &str,
) -> (Option<f64>, Option<String>) {
    let suite_rows: Vec<&BenchResultRecord> = all_rows
        .iter()
        .filter(|r| r.factory_name == factory_name && r.suite == suite_slug)
        .collect();
    if suite_rows.is_empty() {
        return (None, None);
    }
    let refs = bench_refs_newest_first(&suite_rows);
    let latest_at = refs.first().map(|r| r.2.clone());
    if refs.len() < 2 {
        return (None, latest_at);
    }
    let map_b = latest_bench_by_task(&suite_rows, &refs[0].0);
    let map_a = latest_bench_by_task(&suite_rows, &refs[1].0);
    let mut sum_a = 0.0;
    let mut sum_b = 0.0;
    let mut n = 0usize;
    for (task, rb) in &map_b {
        if let Some(ra) = map_a.get(task) {
            sum_a += ratio_of(ra.score, ra.max) as f64;
            sum_b += ratio_of(rb.score, rb.max) as f64;
            n += 1;
        }
    }
    let delta = (n > 0).then(|| (sum_b - sum_a) / n as f64 * 100.0);
    (delta, latest_at)
}

fn render_bench_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let Some(factory_name) = app.active_factory_record().map(|f| f.name.clone()) else {
        padded(ui, |ui| {
            empty_state(
                ui,
                "No project",
                "Register a project to manage and run benchmarks.",
            );
        });
        return;
    };
    let Some(factory) = app.load_factory_on_demand(&factory_name).cloned() else {
        padded(ui, |ui| {
            empty_state(
                ui,
                "Project not loaded",
                &trf("Could not load '{}'.", &[&factory_name]),
            );
        });
        return;
    };

    let suites_available: Vec<String> = factory.benchmarks.keys().cloned().collect();
    if app.bench_suite.is_empty()
        || (!suites_available.is_empty() && !suites_available.contains(&app.bench_suite))
    {
        app.bench_suite = suites_available.first().cloned().unwrap_or_default();
    }
    if app.bench_compare_suite != app.bench_suite && !app.bench_suite.is_empty() {
        app.bench_compare_suite = app.bench_suite.clone();
    }

    let git_refs = app.bench_refs_for(&factory_name);
    if app.bench_ref_a.trim().is_empty() {
        app.bench_ref_a = git_refs
            .first()
            .cloned()
            .unwrap_or_else(|| "HEAD".to_string());
    }
    if app.bench_ref_b.trim().is_empty() {
        app.bench_ref_b = git_refs
            .iter()
            .find(|r| r.starts_with("improve/"))
            .or_else(|| git_refs.iter().find(|r| **r != app.bench_ref_a))
            .or_else(|| git_refs.first())
            .cloned()
            .unwrap_or_else(|| app.bench_ref_a.clone());
    }

    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let left_w = BENCH_LEFT_W.min((full.width() * 0.34).max(240.0));
    let left = Rect::from_min_size(full.min, Vec2::new(left_w, full.height()));
    let right = Rect::from_min_max(Pos2::new(left.right(), full.top()), full.max);
    ui.painter().vline(
        left.right() - 0.5,
        full.y_range(),
        Stroke::new(1.0_f32, theme::border_subtle()),
    );

    let active_suite = factory.benchmarks.get(&app.bench_suite).cloned();

    ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
        bench_left_column(ui, app, &factory, &suites_available, active_suite.as_ref());
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
        bench_right_column(ui, app, &factory, active_suite.as_ref(), &git_refs);
    });
}

fn bench_left_column(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    suites_available: &[String],
    active_suite: Option<&BenchmarkSuite>,
) {
    let mut new_suite = false;
    column_header(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        avatar(ui.painter(), rect.center(), 10.0, &factory.name);
        let all: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
        let mut pick: Option<String> = None;
        let trigger = ui
            .add(
                egui::Button::new((
                    RichText::new(&factory.name)
                        .font(theme::semibold(13.0))
                        .color(theme::text_primary()),
                    icon_image("chevron-down", 14.0, theme::text_muted()),
                ))
                .frame(false)
                .min_size(Vec2::new(0.0, 26.0)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        trigger.widget_info(|| WidgetInfo::labeled(Role::Button, true, tr("Switch project")));
        egui::Popup::menu(&trigger).show(|ui| {
            for n in &all {
                if ui.selectable_label(*n == factory.name, n).clicked() {
                    pick = Some(n.clone());
                }
            }
        });
        if let Some(n) = pick {
            select_project(app, &n);
            app.bench_expanded_task = None;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let b = ui
                .add(icon_button("plus", "Suite", false).min_size(Vec2::new(0.0, 26.0)))
                .on_hover_text(tr("Create a new benchmark suite"));
            new_suite = b.clicked();
        });
    });
    if new_suite {
        app.open_new_bench_suite();
    }

    let footer_h = if active_suite.is_some() { 112.0 } else { 0.0 };
    let body = Rect::from_min_max(
        ui.cursor().min,
        Pos2::new(ui.max_rect().right(), ui.max_rect().bottom() - footer_h),
    );
    let mut open_new_task = false;
    let mut clicked_suite: Option<String> = None;
    let mut clicked_task: Option<String> = None;

    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ScrollArea::vertical()
            .id_salt("bench_left_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(14, 14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 8.0;

                        section_label(
                            ui,
                            &trf("Project suites ({})", &[&suites_available.len()]),
                        );

                        if suites_available.is_empty() {
                            Frame::new()
                                .fill(theme::bg_card())
                                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(tr("No benchmark suite yet"))
                                            .font(theme::semibold(12.5))
                                            .color(theme::text_primary()),
                                    );
                                    ui.label(theme::muted(
                                        "Create a suite or promote a finished run from Sessions.",
                                    ));
                                    ui.add_space(6.0);
                                    if ui
                                        .add(
                                            icon_button("plus", "Create suite", true)
                                                .min_size(Vec2::new(ui.available_width(), 30.0)),
                                        )
                                        .clicked()
                                    {
                                        app.open_new_bench_suite();
                                    }
                                });
                        } else {
                            for slug in suites_available {
                                let Some(s) = factory.benchmarks.get(slug) else {
                                    continue;
                                };
                                let selected = app.bench_suite == *slug;
                                let task_count = suite_task_slugs(s).len();
                                let (delta_pts, latest_at) = suite_sidebar_summary(
                                    &app.bench_results,
                                    &factory.name,
                                    slug,
                                );
                                let fill = if selected {
                                    theme::bg_elevated()
                                } else {
                                    Color32::TRANSPARENT
                                };
                                let stroke = if selected {
                                    Stroke::new(1.0_f32, theme::border_control())
                                } else {
                                    Stroke::NONE
                                };
                                let resp = Frame::new()
                                    .fill(fill)
                                    .stroke(stroke)
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.spacing_mut().item_spacing.y = 4.0;
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(slug)
                                                    .font(if selected {
                                                        theme::semibold(13.0)
                                                    } else {
                                                        FontId::proportional(13.0)
                                                    })
                                                    .color(if selected {
                                                        theme::text_primary()
                                                    } else {
                                                        theme::text_secondary()
                                                    }),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    Frame::new()
                                                        .fill(theme::bg_card())
                                                        .stroke(Stroke::new(
                                                            1.0_f32,
                                                            theme::border(),
                                                        ))
                                                        .corner_radius(CornerRadius::same(
                                                            theme::RADIUS_CONTROL,
                                                        ))
                                                        .inner_margin(Margin::symmetric(6, 1))
                                                        .show(ui, |ui| {
                                                            ui.label(
                                                                RichText::new(trf(
                                                                    "{} task(s)",
                                                                    &[&task_count],
                                                                ))
                                                                .font(FontId::monospace(10.0))
                                                                .color(theme::text_secondary()),
                                                            );
                                                        });
                                                },
                                            );
                                        });
                                        if let Some(desc) = s.description.as_deref() {
                                            if !desc.trim().is_empty() {
                                                ui.label(
                                                    RichText::new(truncate(desc.trim(), 52))
                                                        .size(11.5)
                                                        .color(if selected {
                                                            theme::text_secondary()
                                                        } else {
                                                            theme::text_muted()
                                                        }),
                                                );
                                            }
                                        }
                                        ui.horizontal(|ui| {
                                            if let Some(d) = delta_pts {
                                                let col = delta_color(d, true);
                                                let (dr, _) = ui.allocate_exact_size(
                                                    Vec2::splat(8.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().circle_filled(dr.center(), 3.0, col);
                                                ui.label(
                                                    RichText::new(format!("{d:+.0} pts"))
                                                        .font(FontId::monospace(10.5))
                                                        .color(col),
                                                );
                                            } else if latest_at.is_some() {
                                                ui.label(
                                                    RichText::new(tr("Evaluated"))
                                                        .size(10.5)
                                                        .color(theme::text_muted()),
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new(tr("Never run"))
                                                        .size(10.5)
                                                        .color(theme::text_muted()),
                                                );
                                            }
                                            if let Some(at) = &latest_at {
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(theme::time_ago(at))
                                                                .size(10.5)
                                                                .color(theme::text_muted()),
                                                        );
                                                    },
                                                );
                                            }
                                        });
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    clicked_suite = Some(slug.clone());
                                }
                            }
                        }

                        if let Some(suite) = active_suite {
                            ui.add_space(4.0);
                            divider(ui);
                            ui.add_space(4.0);
                            let slugs = suite_task_slugs(suite);
                            ui.horizontal(|ui| {
                                section_label(ui, &trf("Suite tasks ({})", &[&slugs.len()]));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            icon_button("plus", "Task", false)
                                                .min_size(Vec2::new(0.0, 24.0)),
                                        )
                                        .clicked()
                                    {
                                        open_new_task = true;
                                    }
                                });
                            });

                            if slugs.is_empty() {
                                ui.label(theme::muted(
                                    "No task in this suite yet. Click + Task or promote a run from Sessions.",
                                ));
                            } else {
                                for slug in &slugs {
                                    let Some(task) = suite.tasks.get(slug) else {
                                        continue;
                                    };
                                    let selected =
                                        app.bench_expanded_task.as_deref() == Some(slug.as_str());
                                    let resp = Frame::new()
                                        .fill(if selected {
                                            theme::bg_card()
                                        } else {
                                            Color32::TRANSPARENT
                                        })
                                        .stroke(if selected {
                                            Stroke::new(1.0_f32, theme::border())
                                        } else {
                                            Stroke::NONE
                                        })
                                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                        .inner_margin(Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing.y = 3.0;
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(slug)
                                                        .font(if selected {
                                                            theme::semibold(12.5)
                                                        } else {
                                                            FontId::proportional(12.5)
                                                        })
                                                        .color(if selected {
                                                            theme::text_primary()
                                                        } else {
                                                            theme::text_secondary()
                                                        }),
                                                );
                                                if let Some(sha) = task_short_sha(task) {
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.label(
                                                                RichText::new(sha)
                                                                    .font(FontId::monospace(10.5))
                                                                    .color(theme::text_muted()),
                                                            );
                                                        },
                                                    );
                                                }
                                            });
                                            ui.label(
                                                RichText::new(truncate(&task.title, 48))
                                                    .size(11.0)
                                                    .color(theme::text_muted()),
                                            );
                                        })
                                        .response
                                        .interact(Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if resp.clicked() {
                                        clicked_task = Some(slug.clone());
                                    }
                                }
                            }

                            ui.add_space(4.0);
                            Frame::new()
                                .fill(theme::bg_card())
                                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_top(|ui| {
                                        icon(ui, "sparkles", 13.0, theme::text_muted());
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(tr(
                                                    "Tip: promote any finished run from Sessions as a benchmark task here.",
                                                ))
                                                .size(11.0)
                                                .color(theme::text_muted()),
                                            )
                                            .wrap(),
                                        );
                                    });
                                });
                        }
                    });
            });
    });

    if let Some(s) = clicked_suite {
        app.bench_suite = s.clone();
        app.bench_compare_suite = s;
        app.bench_expanded_task = None;
    }
    if let Some(t) = clicked_task {
        if app.bench_expanded_task.as_deref() == Some(t.as_str()) {
            app.bench_expanded_task = None;
        } else {
            app.bench_expanded_task = Some(t);
        }
    }
    if open_new_task {
        app.open_new_bench_task(&factory.name, &app.bench_suite.clone());
    }

    if let Some(suite) = active_suite {
        let footer = Rect::from_min_max(
            Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - footer_h),
            ui.max_rect().max,
        );
        ui.painter().hline(
            footer.x_range(),
            footer.top() + 0.5,
            Stroke::new(1.0_f32, theme::border_subtle()),
        );
        let mut open_suite_yaml = false;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(footer.shrink2(Vec2::new(14.0, 10.0))),
            |ui| {
                ui.spacing_mut().item_spacing.y = 7.0;
                let scorers = suite_applied_scorers(factory, suite);
                ui.horizontal(|ui| {
                    ui.label(theme::muted("Applied scorers"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(trf("{} active", &[&scorers.len()]))
                                .font(FontId::monospace(10.5))
                                .color(theme::text_secondary()),
                        );
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                    for s in scorers.iter().take(4) {
                        Frame::new()
                            .fill(theme::bg_elevated())
                            .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(s)
                                        .font(FontId::monospace(10.5))
                                        .color(theme::text_secondary()),
                                );
                            });
                    }
                });
                let rel_display = format!("benchmarks/{}/suite.yaml", suite.slug);
                let resp = Frame::new()
                    .fill(theme::bg_card())
                    .stroke(Stroke::new(1.0_f32, theme::border()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .inner_margin(Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            icon(ui, "file-text", 12.0, theme::text_muted());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(truncate(&rel_display, 30))
                                        .font(FontId::monospace(11.0))
                                        .color(theme::text_secondary()),
                                )
                                .truncate(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                icon(ui, "arrow-up-right", 12.0, theme::text_muted());
                            });
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                open_suite_yaml = resp.clicked();
            },
        );
        if open_suite_yaml {
            open_factory_file(app, factory, &suite.source_file);
        }
    }
}

fn bench_right_column(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    active_suite: Option<&BenchmarkSuite>,
    git_refs: &[String],
) {
    let Some(suite) = active_suite else {
        padded(ui, |ui| {
            empty_state(
                ui,
                "No benchmark suite selected",
                "Create a suite on the left or promote a finished run from Sessions to start comparing factory versions and models.",
            );
        });
        return;
    };

    let task_slugs = suite_task_slugs(suite);
    let live = app.bench_live.get(&factory.name).cloned();
    let running = live.is_some() || app.bench_running.contains(&factory.name);

    let suite_rows_owned: Vec<BenchResultRecord> = app
        .bench_results
        .iter()
        .filter(|b| b.factory_name == factory.name && b.suite == suite.slug)
        .cloned()
        .collect();
    let suite_rows: Vec<&BenchResultRecord> = suite_rows_owned.iter().collect();
    let recorded_refs = bench_refs_newest_first(&suite_rows);
    let latest_campaign_at = recorded_refs.first().map(|r| r.2.clone());

    // Keep comparison ref selection valid against recorded refs.
    let ref_names: Vec<String> = recorded_refs.iter().map(|r| r.0.clone()).collect();
    if !ref_names.is_empty() {
        if !ref_names.contains(&app.bench_compare_ref_b) {
            app.bench_compare_ref_b = ref_names[0].clone();
        }
        if !ref_names.contains(&app.bench_compare_ref_a)
            || (ref_names.len() > 1 && app.bench_compare_ref_a == app.bench_compare_ref_b)
        {
            app.bench_compare_ref_a = ref_names
                .iter()
                .find(|r| matches!(r.as_str(), "main" | "master" | "HEAD"))
                .filter(|r| **r != app.bench_compare_ref_b || ref_names.len() == 1)
                .or_else(|| ref_names.iter().find(|r| **r != app.bench_compare_ref_b))
                .or_else(|| ref_names.first())
                .cloned()
                .unwrap_or_default();
        }
    }

    let mut launch_req = false;
    let mut stop_req = false;

    // Sub-header bar
    column_header(ui, |ui| {
        ui.label(
            RichText::new(&suite.slug)
                .font(theme::semibold(15.0))
                .color(theme::text_primary()),
        );
        Frame::new()
            .fill(theme::bg_elevated())
            .stroke(Stroke::new(1.0_f32, theme::border()))
            .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
            .inner_margin(Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(trf("{} task(s)", &[&task_slugs.len()]))
                        .font(FontId::monospace(11.0))
                        .color(theme::text_secondary()),
                );
            });
        if let Some(l) = &live {
            let (dr, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            fx::status_dot(
                ui.ctx(),
                ui.painter(),
                dr.center(),
                theme::status_working(),
                true,
            );
            ui.label(
                RichText::new(trf("Running · {}/{} runs", &[&l.done_runs, &l.total_runs]))
                    .size(12.0)
                    .color(theme::status_working()),
            );
        } else if let Some(at) = &latest_campaign_at {
            ui.label(theme::muted(&trf("Last run {}", &[&theme::time_ago(at)])));
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if running {
                let stopping = live.as_ref().is_some_and(|l| l.stopping);
                let label = if stopping {
                    tr("Stopping...")
                } else {
                    tr("Stop")
                };
                if ui
                    .add_enabled(
                        !stopping,
                        theme::tinted_button(label, theme::rose()).min_size(Vec2::new(0.0, 30.0)),
                    )
                    .clicked()
                {
                    stop_req = true;
                }
            } else {
                let can_run = !task_slugs.is_empty();
                let cta_label = if app.bench_enable_b {
                    "Run comparison"
                } else {
                    "Run evaluation"
                };
                let btn = ui.add_enabled(
                    can_run,
                    icon_button("play", cta_label, true).min_size(Vec2::new(0.0, 30.0)),
                );
                if !can_run {
                    btn.on_disabled_hover_text(tr("Add at least one task to run this suite."));
                } else if btn.clicked() {
                    launch_req = true;
                }
            }

            if !recorded_refs.is_empty() {
                let hist_label = trf("History ({})", &[&recorded_refs.len()]);
                let trigger = ui.add(
                    icon_button("rotate-ccw", &hist_label, false).min_size(Vec2::new(0.0, 30.0)),
                );
                egui::Popup::menu(&trigger).show(|ui| {
                    ui.set_min_width(280.0);
                    ui.label(theme::muted("Select recorded A and B runs"));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("A:")
                                .font(theme::semibold(11.5))
                                .color(theme::accent()),
                        );
                        ComboBox::from_id_salt("bench_hist_a")
                            .icon(combo_chevron)
                            .width(220.0)
                            .selected_text(truncate(&app.bench_compare_ref_a, 28))
                            .show_ui(ui, |ui| {
                                for (r, _, at) in &recorded_refs {
                                    ui.selectable_value(
                                        &mut app.bench_compare_ref_a,
                                        r.clone(),
                                        format!("{} ({})", r, theme::time_ago(at)),
                                    );
                                }
                            });
                    });
                    if recorded_refs.len() > 1 {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("B:")
                                    .font(theme::semibold(11.5))
                                    .color(theme::teal()),
                            );
                            ComboBox::from_id_salt("bench_hist_b")
                                .icon(combo_chevron)
                                .width(220.0)
                                .selected_text(truncate(&app.bench_compare_ref_b, 28))
                                .show_ui(ui, |ui| {
                                    for (r, _, at) in &recorded_refs {
                                        ui.selectable_value(
                                            &mut app.bench_compare_ref_b,
                                            r.clone(),
                                            format!("{} ({})", r, theme::time_ago(at)),
                                        );
                                    }
                                });
                        });
                    }
                });
            }
        });
    });

    if stop_req {
        app.stop_benchmark(&factory.name);
    }
    if launch_req {
        let side_b = app
            .bench_enable_b
            .then(|| (app.bench_ref_b.clone(), app.bench_profile_b.clone()));
        app.start_benchmark_v2(
            factory.name.clone(),
            suite.slug.clone(),
            app.bench_ref_a.clone(),
            app.bench_profile_a.clone(),
            side_b,
        );
    }

    let body = Rect::from_min_max(ui.cursor().min, ui.max_rect().max);
    let mut edit_task_req: Option<BenchmarkTask> = None;
    let mut open_run_req: Option<String> = None;
    let mut refresh_refs_req = false;

    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ScrollArea::vertical()
            .id_salt("bench_right_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 14.0;

                        // 1. Unified A vs B selector card
                        refresh_refs_req = bench_unified_selector(
                            ui,
                            app,
                            factory,
                            suite,
                            git_refs,
                            task_slugs.len(),
                            running,
                        );

                        // 2. Live execution view OR comparison verdict + task results
                        if let Some(live_state) = &live {
                            bench_live_section(ui, live_state, &task_slugs, &mut open_run_req);
                        } else if suite_rows.is_empty() {
                            bench_no_results_card(ui, suite, &task_slugs, &mut launch_req);
                        } else {
                            let has_two_refs = recorded_refs.len() > 1
                                && app.bench_compare_ref_a != app.bench_compare_ref_b;
                            let ref_a = app.bench_compare_ref_a.clone();
                            let ref_b = if has_two_refs {
                                Some(app.bench_compare_ref_b.clone())
                            } else {
                                None
                            };
                            let map_a = latest_bench_by_task(&suite_rows, &ref_a);
                            let map_b = ref_b
                                .as_deref()
                                .map(|rb| latest_bench_by_task(&suite_rows, rb))
                                .unwrap_or_default();

                            let mut display_tasks: Vec<String> = task_slugs.clone();
                            for t in map_a.keys().chain(map_b.keys()) {
                                if !display_tasks.contains(t) {
                                    display_tasks.push(t.clone());
                                }
                            }

                            bench_verdict_kpis(
                                ui,
                                &display_tasks,
                                &map_a,
                                ref_b.is_some().then_some(&map_b),
                            );

                            bench_results_card(
                                ui,
                                app,
                                suite,
                                &display_tasks,
                                &ref_a,
                                ref_b.as_deref(),
                                &map_a,
                                &map_b,
                                &mut open_run_req,
                                &mut edit_task_req,
                            );
                        }
                    });
            });
    });

    if refresh_refs_req {
        app.refresh_bench_refs(&factory.name);
    }
    if launch_req && !running {
        let side_b = app
            .bench_enable_b
            .then(|| (app.bench_ref_b.clone(), app.bench_profile_b.clone()));
        app.start_benchmark_v2(
            factory.name.clone(),
            suite.slug.clone(),
            app.bench_ref_a.clone(),
            app.bench_profile_a.clone(),
            side_b,
        );
    }
    if let Some(run_id) = open_run_req {
        if app.run_by_id(&run_id).is_some() {
            open_run_hub(app, &run_id);
        } else {
            app.set_status(
                trf(
                    "Benchmark run {} is ephemeral (worktree cleaned up after scoring)",
                    &[&short_id(&run_id)],
                ),
                false,
            );
        }
    }
    if let Some(task) = edit_task_req {
        app.open_edit_bench_task(&factory.name, &suite.slug, &task);
    }
}

fn bench_unified_selector(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    suite: &BenchmarkSuite,
    git_refs: &[String],
    task_count: usize,
    running: bool,
) -> bool {
    let mut refresh_refs = false;
    let target_options = app.bench_target_options(factory, Some(suite));
    let display_a = app.bench_target_display(factory, &app.bench_profile_a);
    let display_b = app.bench_target_display(factory, &app.bench_profile_b);

    theme::card_frame()
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;

            let avail = ui.available_width();
            let vs_w = 34.0;
            let side_w = if app.bench_enable_b {
                ((avail - vs_w - 16.0) / 2.0).floor().max(200.0)
            } else {
                avail
            };

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                // Side A
                ui.allocate_ui_with_layout(
                    Vec2::new(side_w, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        bench_target_side_card(
                            ui,
                            "bench_side_a",
                            "A · REFERENCE",
                            theme::accent(),
                            if running {
                                tr("Locked while running")
                            } else {
                                tr("Baseline")
                            },
                            None,
                            &mut app.bench_ref_a,
                            &mut app.bench_profile_a,
                            &display_a,
                            git_refs,
                            &target_options,
                            running,
                        );
                    },
                );

                if app.bench_enable_b {
                    // VS badge centered vertically
                    ui.allocate_ui_with_layout(
                        Vec2::new(vs_w, 88.0),
                        Layout::centered_and_justified(egui::Direction::TopDown),
                        |ui| {
                            Frame::new()
                                .fill(theme::bg_elevated())
                                .stroke(Stroke::new(1.0_f32, theme::border()))
                                .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                .inner_margin(Margin::symmetric(7, 5))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("vs")
                                            .font(FontId::monospace(11.0))
                                            .color(theme::text_muted()),
                                    );
                                });
                        },
                    );

                    // Side B
                    let mut disable_b = false;
                    ui.allocate_ui_with_layout(
                        Vec2::new(side_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            bench_target_side_card(
                                ui,
                                "bench_side_b",
                                "B · CANDIDATE",
                                theme::teal(),
                                if running {
                                    tr("Locked while running")
                                } else {
                                    tr("Evaluate A only")
                                },
                                (!running).then_some(&mut disable_b),
                                &mut app.bench_ref_b,
                                &mut app.bench_profile_b,
                                &display_b,
                                git_refs,
                                &target_options,
                                running,
                            );
                        },
                    );
                    if disable_b {
                        app.bench_enable_b = false;
                    }
                }
            });

            // Auto-explainer line
            let explainer = if !app.bench_enable_b {
                trf(
                    "Evaluates {} ({}) alone · {} task(s) = {} headless run(s)",
                    &[&app.bench_ref_a, &display_a, &task_count, &task_count],
                )
            } else {
                let same_ref = app.bench_ref_a.trim() == app.bench_ref_b.trim();
                let same_model = app.bench_profile_a == app.bench_profile_b;
                let total = task_count * 2;
                if !same_ref && same_model {
                    trf(
                        "Compares 2 factory versions ({} vs {}) with the same model · {} task(s) × 2 = {} headless runs",
                        &[&app.bench_ref_a, &app.bench_ref_b, &task_count, &total],
                    )
                } else if same_ref && !same_model {
                    trf(
                        "Compares 2 models ({} vs {}) on the same factory ({}) · {} task(s) × 2 = {} headless runs",
                        &[&display_a, &display_b, &app.bench_ref_a, &task_count, &total],
                    )
                } else if !same_ref && !same_model {
                    trf(
                        "Compares factory version and model ({} / {} vs {} / {}) · {} headless runs",
                        &[&app.bench_ref_a, &display_a, &app.bench_ref_b, &display_b, &total],
                    )
                } else {
                    trf(
                        "A and B are identical ({}) — pick a different factory ref or model to compare",
                        &[&app.bench_ref_a],
                    )
                }
            };

            ui.horizontal(|ui| {
                icon(ui, "git-compare", 13.0, theme::text_muted());
                ui.add(
                    egui::Label::new(
                        RichText::new(explainer)
                            .size(11.5)
                            .color(theme::text_secondary()),
                    )
                    .wrap(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !app.bench_enable_b
                        && !running
                        && ui
                            .add(
                                egui::Button::new(
                                    RichText::new(tr("+ Compare with B"))
                                        .size(11.0)
                                        .color(theme::teal()),
                                )
                                .frame(false),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                    {
                        app.bench_enable_b = true;
                    }
                    if !running
                        && ui
                            .add(
                                egui::Button::image(icon_image(
                                    "refresh-cw",
                                    12.0,
                                    theme::text_muted(),
                                ))
                                .frame(false),
                            )
                            .on_hover_text(tr("Refresh git branches"))
                            .clicked()
                    {
                        refresh_refs = true;
                    }
                });
            });
        });

    refresh_refs
}

#[allow(clippy::too_many_arguments)]
fn bench_target_side_card(
    ui: &mut Ui,
    id_prefix: &str,
    title: &str,
    dot_color: Color32,
    right_label: &str,
    right_click: Option<&mut bool>,
    git_ref: &mut String,
    target_key: &mut String,
    target_display: &str,
    git_refs: &[String],
    target_options: &[(String, String)],
    disabled: bool,
) {
    Frame::new()
        .fill(theme::bg_elevated())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.0;

            ui.horizontal(|ui| {
                let (dr, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(dr.center(), 4.0, dot_color);
                ui.label(
                    RichText::new(tr(title))
                        .font(theme::semibold(10.5))
                        .color(theme::text_primary()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(flag) = right_click {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(right_label)
                                        .size(10.5)
                                        .color(theme::text_muted()),
                                )
                                .frame(false),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            *flag = true;
                        }
                    } else {
                        ui.label(
                            RichText::new(right_label)
                                .size(10.5)
                                .color(theme::text_muted()),
                        );
                    }
                });
            });

            let inner_w = ui.available_width();
            let col_w = ((inner_w - 8.0) / 2.0).floor().max(90.0);
            ui.add_enabled_ui(!disabled, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    ui.allocate_ui_with_layout(
                        Vec2::new(col_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(
                                RichText::new(tr("Factory version"))
                                    .size(10.5)
                                    .color(theme::text_muted()),
                            );
                            ComboBox::from_id_salt((id_prefix, "ref"))
                                .icon(combo_chevron)
                                .width(col_w)
                                .selected_text(truncate(git_ref, 18))
                                .show_ui(ui, |ui| {
                                    for r in git_refs {
                                        ui.selectable_value(git_ref, r.clone(), r);
                                    }
                                });
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(col_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.label(
                                RichText::new(tr("Model / profile"))
                                    .size(10.5)
                                    .color(theme::text_muted()),
                            );
                            ComboBox::from_id_salt((id_prefix, "target"))
                                .icon(combo_chevron)
                                .width(col_w)
                                .selected_text(truncate(target_display, 18))
                                .show_ui(ui, |ui| {
                                    for (k, lbl) in target_options {
                                        ui.selectable_value(target_key, k.clone(), lbl);
                                    }
                                });
                        },
                    );
                });
            });
        });
}

fn bench_live_section(
    ui: &mut Ui,
    live: &BenchLiveState,
    task_slugs: &[String],
    open_run_req: &mut Option<String>,
) {
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(250));

    let pct = if live.total_runs > 0 {
        (live.done_runs as f32 / live.total_runs as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let elapsed = format_duration(live.started_at.elapsed().as_secs() as i64);
    let side_badge = match live.current_side {
        BenchSide::A => format!("A · {}", live.label_a),
        BenchSide::B => format!("B · {}", live.label_b.as_deref().unwrap_or("")),
    };
    let side_color = match live.current_side {
        BenchSide::A => theme::accent(),
        BenchSide::B => theme::teal(),
    };

    // Live progress banner
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::status_working()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 10.0;

            ui.horizontal(|ui| {
                let (dr, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                fx::status_dot(
                    ui.ctx(),
                    ui.painter(),
                    dr.center(),
                    theme::status_working(),
                    true,
                );
                let task_label = if live.current_task.is_empty() {
                    tr("Preparing worktree...").to_string()
                } else {
                    trf(
                        "Task {}/{} · {}",
                        &[
                            &(live.current_task_index + 1),
                            &live.current_task_total.max(1),
                            &live.current_task,
                        ],
                    )
                };
                ui.label(
                    RichText::new(task_label)
                        .font(theme::semibold(13.0))
                        .color(theme::text_primary()),
                );
                Frame::new()
                    .fill(theme::bg_elevated())
                    .stroke(Stroke::new(1.0_f32, theme::border()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(truncate(&side_badge, 26))
                                .font(FontId::monospace(10.5))
                                .color(side_color),
                        );
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{:.0}%", pct * 100.0))
                            .font(FontId::monospace(11.5))
                            .color(theme::status_working()),
                    );
                    ui.label(
                        RichText::new(theme::format_cost(live.live_cost_usd))
                            .font(FontId::monospace(11.5))
                            .color(theme::text_secondary()),
                    );
                    ui.label(
                        RichText::new(&elapsed)
                            .font(FontId::monospace(11.5))
                            .color(theme::text_secondary()),
                    );
                });
            });

            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
            fx::bar(ui.painter(), bar_rect, pct, theme::status_working());

            ui.horizontal(|ui| {
                let mut left_meta = Vec::new();
                if !live.current_branch.is_empty() {
                    left_meta.push(live.current_branch.clone());
                }
                if let Some(sha) = &live.current_base_sha {
                    left_meta.push(format!("@{}", &sha[..sha.len().min(7)]));
                }
                left_meta.push(tr("isolated worktree").to_string());
                ui.label(
                    RichText::new(left_meta.join(" · "))
                        .font(FontId::monospace(11.0))
                        .color(theme::text_muted()),
                );
                let pending = live.total_runs.saturating_sub(live.done_runs + 1);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(trf(
                            "{} done · 1 running · {} queued",
                            &[&live.done_runs, &pending],
                        ))
                        .size(11.0)
                        .color(theme::text_secondary()),
                    );
                });
            });
        });

    // Live per-task table
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("Progress by task"))
                                .font(theme::semibold(13.5))
                                .color(theme::text_primary()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(lb) = &live.label_b {
                                legend_dot(ui, theme::teal(), &format!("B · {lb}"));
                                ui.add_space(10.0);
                            }
                            legend_dot(ui, theme::accent(), &format!("A · {}", live.label_a));
                        });
                    });
                });

            for task in task_slugs {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                let ra = live.results_a.get(task);
                let rb = live.results_b.get(task);
                let is_current = live.current_task == *task;
                let has_b = live.label_b.is_some();
                let is_done = ra.is_some() && (!has_b || rb.is_some());

                let row_bg = if is_current {
                    theme::bg_card_hover()
                } else {
                    Color32::TRANSPARENT
                };
                Frame::new()
                    .fill(row_bg)
                    .inner_margin(Margin::symmetric(16, 11))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.allocate_ui_with_layout(
                                Vec2::new(150.0, 32.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new(truncate(task, 20))
                                            .font(if is_current || is_done {
                                                theme::semibold(12.5)
                                            } else {
                                                FontId::proportional(12.5)
                                            })
                                            .color(if is_current || is_done {
                                                theme::text_primary()
                                            } else {
                                                theme::text_secondary()
                                            }),
                                    );
                                    ui.horizontal(|ui| {
                                        let (col, st) = if is_done {
                                            (theme::status_done(), tr("done").to_string())
                                        } else if is_current {
                                            (
                                                theme::status_working(),
                                                match live.current_side {
                                                    BenchSide::A => tr("A · running").to_string(),
                                                    BenchSide::B => tr("B · running").to_string(),
                                                },
                                            )
                                        } else {
                                            (theme::status_idle(), tr("queued").to_string())
                                        };
                                        let (dr, _) = ui
                                            .allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                        fx::status_dot(
                                            ui.ctx(),
                                            ui.painter(),
                                            dr.center(),
                                            col,
                                            is_current,
                                        );
                                        ui.label(RichText::new(st).size(10.5).color(col));
                                    });
                                },
                            );

                            let bars_w = (ui.available_width() - 196.0).max(120.0);
                            bench_dual_bars(
                                ui,
                                bars_w,
                                ra.map(|r| ratio_of(r.score, r.max)),
                                if has_b {
                                    rb.map(|r| ratio_of(r.score, r.max))
                                } else {
                                    None
                                },
                                has_b,
                                is_current && live.current_side == BenchSide::A,
                                is_current && live.current_side == BenchSide::B,
                            );

                            let delta_str = match (ra, rb) {
                                (Some(a), Some(b)) => {
                                    let d = (ratio_of(b.score, b.max) - ratio_of(a.score, a.max))
                                        as f64
                                        * 100.0;
                                    (format!("{d:+.0} pts"), delta_color(d, true))
                                }
                                _ => ("--".to_string(), theme::text_muted()),
                            };
                            ui.add_sized(
                                Vec2::new(58.0, 28.0),
                                egui::Label::new(
                                    RichText::new(delta_str.0)
                                        .font(FontId::monospace(12.0))
                                        .color(delta_str.1),
                                ),
                            );

                            ui.allocate_ui_with_layout(
                                Vec2::new(114.0, 32.0),
                                Layout::top_down(Align::Max),
                                |ui| match (ra, rb) {
                                    (Some(a), Some(b)) => {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} → {}",
                                                theme::format_cost(a.cost_usd),
                                                theme::format_cost(b.cost_usd)
                                            ))
                                            .font(FontId::monospace(11.0))
                                            .color(theme::text_secondary()),
                                        );
                                        let dc = b.cost_usd - a.cost_usd;
                                        ui.label(
                                            RichText::new(format_signed_cost(dc))
                                                .font(FontId::monospace(10.5))
                                                .color(delta_color(dc, false)),
                                        );
                                    }
                                    (Some(a), None) if !has_b => {
                                        ui.label(
                                            RichText::new(theme::format_cost(a.cost_usd))
                                                .font(FontId::monospace(11.0))
                                                .color(theme::text_secondary()),
                                        );
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(tr("Open run"))
                                                        .size(10.5)
                                                        .color(theme::text_muted()),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            *open_run_req = Some(a.run_id.clone());
                                        }
                                    }
                                    _ => {
                                        ui.label(theme::muted(if is_current {
                                            "running..."
                                        } else {
                                            "queued"
                                        }));
                                    }
                                },
                            );
                        });
                    });
            }
        });
}

fn bench_no_results_card(
    ui: &mut Ui,
    suite: &BenchmarkSuite,
    task_slugs: &[String],
    launch_req: &mut bool,
) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.add_space(12.0);
            icon(ui, "flag", 24.0, theme::text_muted());
            ui.add_space(6.0);
            ui.label(
                RichText::new(tr("No benchmark results yet"))
                    .font(theme::semibold(15.0))
                    .color(theme::text_primary()),
            );
            let sub = if task_slugs.is_empty() {
                tr("Add a task to this suite (or promote a finished run from Sessions) before running a comparison.").to_string()
            } else {
                trf(
                    "Suite '{}' has {} task(s) ready. Pick A and B above and launch the comparison.",
                    &[&suite.slug, &task_slugs.len()],
                )
            };
            ui.label(theme::caption(&sub));
            if !task_slugs.is_empty() {
                ui.add_space(10.0);
                if ui
                    .add(icon_button("play", "Run comparison", true))
                    .clicked()
                {
                    *launch_req = true;
                }
            }
            ui.add_space(12.0);
        });
    });
}

fn bench_verdict_kpis(
    ui: &mut Ui,
    tasks: &[String],
    map_a: &BTreeMap<String, &BenchResultRecord>,
    map_b: Option<&BTreeMap<String, &BenchResultRecord>>,
) {
    let mut sum_a = 0.0;
    let mut cnt_a = 0usize;
    let mut cost_a = 0.0;
    let mut pass_a = 0usize;

    let mut sum_b = 0.0;
    let mut cnt_b = 0usize;
    let mut cost_b = 0.0;
    let mut pass_b = 0usize;

    let mut regressions = 0usize;
    let mut failures = 0usize;

    for t in tasks {
        if let Some(ra) = map_a.get(t) {
            sum_a += ratio_of(ra.score, ra.max) as f64;
            cnt_a += 1;
            cost_a += ra.cost_usd;
            if ra.status == "done" {
                pass_a += 1;
            } else {
                failures += 1;
            }
        }
        if let Some(mb) = map_b {
            if let Some(rb) = mb.get(t) {
                sum_b += ratio_of(rb.score, rb.max) as f64;
                cnt_b += 1;
                cost_b += rb.cost_usd;
                if rb.status == "done" {
                    pass_b += 1;
                } else {
                    failures += 1;
                }
                if let Some(ra) = map_a.get(t) {
                    if ratio_of(rb.score, rb.max) + 0.005 < ratio_of(ra.score, ra.max) {
                        regressions += 1;
                    }
                }
            }
        }
    }

    let avg_a = if cnt_a > 0 {
        sum_a / cnt_a as f64 * 100.0
    } else {
        0.0
    };
    let avg_b = if cnt_b > 0 {
        sum_b / cnt_b as f64 * 100.0
    } else {
        0.0
    };

    let (verdict_val, verdict_col, verdict_sub) = if map_b.is_some() {
        let delta = avg_b - avg_a;
        let label = if regressions > 0 {
            trf("{} regression(s)", &[&regressions])
        } else if delta > 0.5 {
            tr("Improved · 0 regression").to_string()
        } else if delta < -0.5 {
            tr("Degraded").to_string()
        } else {
            tr("No significant change").to_string()
        };
        let col = if regressions > 0 {
            theme::rose()
        } else {
            delta_color(delta, true)
        };
        (format!("{delta:+.0} pts"), col, label)
    } else {
        (
            format!("{avg_a:.0}%"),
            theme::score_color(avg_a, 100.0),
            tr("Single-ref baseline").to_string(),
        )
    };

    let (score_val, score_sub) = if map_b.is_some() {
        (
            format!("{avg_a:.0}% → {avg_b:.0}%"),
            format!("A {avg_a:.0}% · B {avg_b:.0}%"),
        )
    } else {
        (format!("{avg_a:.0}%"), trf("{} task(s) scored", &[&cnt_a]))
    };

    let (cost_val, cost_col, cost_sub) = if map_b.is_some() {
        let dc = cost_b - cost_a;
        let pct_str = if cost_a > 0.0001 {
            format!(" ({:+.0}%)", dc / cost_a * 100.0)
        } else {
            String::new()
        };
        (
            format_signed_cost(dc),
            delta_color(dc, false),
            format!(
                "{} → {}{}",
                theme::format_cost(cost_a),
                theme::format_cost(cost_b),
                pct_str
            ),
        )
    } else {
        (
            theme::format_cost(cost_a),
            theme::text_primary(),
            tr("Total cost (A)").to_string(),
        )
    };

    let total_t = tasks.len();
    let (pass_val, pass_col, pass_sub) = if map_b.is_some() {
        (
            format!("{pass_b} / {total_t}"),
            if failures > 0 {
                theme::rose()
            } else {
                theme::text_primary()
            },
            trf(
                "A {}/{} · B {}/{} · {} failed",
                &[&pass_a, &total_t, &pass_b, &total_t, &failures],
            ),
        )
    } else {
        (
            format!("{pass_a} / {total_t}"),
            if failures > 0 {
                theme::rose()
            } else {
                theme::text_primary()
            },
            trf("{} failed", &[&failures]),
        )
    };

    render_kpi_cards(
        ui,
        &[
            ("Verdict", verdict_val, verdict_col, verdict_sub),
            ("Average score", score_val, theme::text_primary(), score_sub),
            ("Total cost", cost_val, cost_col, cost_sub),
            ("Pass rate", pass_val, pass_col, pass_sub),
        ],
    );
}

fn render_kpi_cards(ui: &mut Ui, cards: &[(&str, String, Color32, String)]) -> Vec<Rect> {
    if cards.is_empty() {
        return Vec::new();
    }
    let gap = 10.0;
    let count = cards.len() as f32;
    let card_w = ((ui.available_width() - gap * (count - 1.0)) / count)
        .floor()
        .max(120.0);
    let mut rects = Vec::with_capacity(cards.len());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (title, val, col, sub) in cards {
            let resp = ui.allocate_ui_with_layout(
                Vec2::new(card_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    Frame::new()
                        .fill(theme::bg_card())
                        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                        .inner_margin(Margin::symmetric(14, 11))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(52.0);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.add(
                                egui::Label::new(
                                    RichText::new(tr(title).to_uppercase())
                                        .font(theme::semibold(10.0))
                                        .color(theme::text_muted()),
                                )
                                .truncate(),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(val).font(theme::semibold(19.0)).color(*col),
                                )
                                .truncate(),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(sub).size(11.0).color(theme::text_secondary()),
                                )
                                .truncate(),
                            );
                        })
                        .response
                        .rect
                },
            );
            rects.push(resp.inner);
        }
    });
    rects
}

#[allow(clippy::too_many_arguments)]
fn bench_results_card(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    suite: &BenchmarkSuite,
    tasks: &[String],
    ref_a: &str,
    ref_b: Option<&str>,
    map_a: &BTreeMap<String, &BenchResultRecord>,
    map_b: &BTreeMap<String, &BenchResultRecord>,
    open_run_req: &mut Option<String>,
    edit_task_req: &mut Option<BenchmarkTask>,
) {
    let has_b = ref_b.is_some();
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("Results by task"))
                                .font(theme::semibold(13.5))
                                .color(theme::text_primary()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(rb) = ref_b {
                                legend_dot(ui, theme::teal(), &format!("B · {}", truncate(rb, 22)));
                                ui.add_space(10.0);
                            }
                            legend_dot(
                                ui,
                                theme::accent(),
                                &format!("A · {}", truncate(ref_a, 22)),
                            );
                        });
                    });
                });

            let mut toggle_task: Option<String> = None;

            for task in tasks {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );

                let ra = map_a.get(task).copied();
                let rb = has_b.then(|| map_b.get(task).copied()).flatten();
                let expanded = app.bench_expanded_task.as_deref() == Some(task.as_str());

                let scorers_a: Vec<ScoreOutput> = ra
                    .and_then(|r| serde_json::from_str(&r.scorers_json).ok())
                    .unwrap_or_default();
                let scorers_b: Vec<ScoreOutput> = rb
                    .and_then(|r| serde_json::from_str(&r.scorers_json).ok())
                    .unwrap_or_default();
                let scorer_count = scorers_b.len().max(scorers_a.len());

                let failed = ra.is_some_and(|r| r.status != "done")
                    || rb.is_some_and(|r| r.status != "done");

                let row_resp = Frame::new()
                    .fill(if expanded {
                        theme::bg_card_hover()
                    } else {
                        Color32::TRANSPARENT
                    })
                    .inner_margin(Margin::symmetric(16, 11))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            icon(
                                ui,
                                if expanded {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                14.0,
                                if expanded {
                                    theme::text_secondary()
                                } else {
                                    theme::text_muted()
                                },
                            );

                            ui.allocate_ui_with_layout(
                                Vec2::new(146.0, 32.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.label(
                                        RichText::new(truncate(task, 20))
                                            .font(if expanded {
                                                theme::semibold(12.5)
                                            } else {
                                                FontId::proportional(12.5)
                                            })
                                            .color(theme::text_primary()),
                                    );
                                    ui.horizontal(|ui| {
                                        let (col, st) = if failed {
                                            (theme::status_failed(), tr("failed").to_string())
                                        } else if ra.is_some() || rb.is_some() {
                                            (
                                                theme::status_done(),
                                                if scorer_count > 0 {
                                                    trf("done · {} scorer(s)", &[&scorer_count])
                                                } else {
                                                    tr("done").to_string()
                                                },
                                            )
                                        } else {
                                            (theme::status_idle(), tr("not run").to_string())
                                        };
                                        let (dr, _) = ui
                                            .allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                        ui.painter().circle_filled(dr.center(), 3.0, col);
                                        ui.label(RichText::new(st).size(10.5).color(if failed {
                                            theme::status_failed()
                                        } else {
                                            theme::text_muted()
                                        }));
                                    });
                                },
                            );

                            let bars_w = (ui.available_width() - 196.0).max(120.0);
                            bench_dual_bars(
                                ui,
                                bars_w,
                                ra.map(|r| ratio_of(r.score, r.max)),
                                rb.map(|r| ratio_of(r.score, r.max)),
                                has_b,
                                false,
                                false,
                            );

                            let (delta_text, delta_col) = match (ra, rb) {
                                (Some(a), Some(b)) => {
                                    let d = (ratio_of(b.score, b.max) - ratio_of(a.score, a.max))
                                        as f64
                                        * 100.0;
                                    (format!("{d:+.0} pts"), delta_color(d, true))
                                }
                                (Some(a), None) if !has_b => {
                                    let pct = ratio_of(a.score, a.max) as f64 * 100.0;
                                    (format!("{pct:.0}%"), theme::score_color(a.score, a.max))
                                }
                                _ => ("--".to_string(), theme::text_muted()),
                            };
                            ui.add_sized(
                                Vec2::new(58.0, 28.0),
                                egui::Label::new(
                                    RichText::new(delta_text)
                                        .font(FontId::monospace(12.0))
                                        .color(delta_col),
                                ),
                            );

                            ui.allocate_ui_with_layout(
                                Vec2::new(116.0, 32.0),
                                Layout::top_down(Align::Max),
                                |ui| match (ra, rb) {
                                    (Some(a), Some(b)) => {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} → {}",
                                                theme::format_cost(a.cost_usd),
                                                theme::format_cost(b.cost_usd)
                                            ))
                                            .font(FontId::monospace(11.0))
                                            .color(theme::text_secondary()),
                                        );
                                        let dc = b.cost_usd - a.cost_usd;
                                        ui.label(
                                            RichText::new(format_signed_cost(dc))
                                                .font(FontId::monospace(10.5))
                                                .color(delta_color(dc, false)),
                                        );
                                    }
                                    (Some(a), None) => {
                                        ui.label(
                                            RichText::new(theme::format_cost(a.cost_usd))
                                                .font(FontId::monospace(11.0))
                                                .color(theme::text_secondary()),
                                        );
                                    }
                                    (None, Some(b)) => {
                                        ui.label(
                                            RichText::new(theme::format_cost(b.cost_usd))
                                                .font(FontId::monospace(11.0))
                                                .color(theme::text_secondary()),
                                        );
                                    }
                                    (None, None) => {
                                        ui.label(theme::muted("--"));
                                    }
                                },
                            );
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);

                if row_resp.clicked() {
                    toggle_task = Some(task.clone());
                }

                if expanded {
                    bench_scorer_drawer(
                        ui,
                        suite.tasks.get(task),
                        ra,
                        rb,
                        &scorers_a,
                        &scorers_b,
                        has_b,
                        open_run_req,
                        edit_task_req,
                    );
                }
            }

            if let Some(t) = toggle_task {
                if app.bench_expanded_task.as_deref() == Some(t.as_str()) {
                    app.bench_expanded_task = None;
                } else {
                    app.bench_expanded_task = Some(t);
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn bench_scorer_drawer(
    ui: &mut Ui,
    task_def: Option<&BenchmarkTask>,
    ra: Option<&BenchResultRecord>,
    rb: Option<&BenchResultRecord>,
    scorers_a: &[ScoreOutput],
    scorers_b: &[ScoreOutput],
    has_b: bool,
    open_run_req: &mut Option<String>,
    edit_task_req: &mut Option<BenchmarkTask>,
) {
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.cursor().top(),
        Stroke::new(1.0_f32, theme::border_subtle()),
    );
    Frame::new()
        .fill(theme::bg_terminal())
        .inner_margin(Margin {
            left: 42,
            right: 16,
            top: 10,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.0;

            let mut names: Vec<String> = Vec::new();
            for s in scorers_a.iter().chain(scorers_b.iter()) {
                if !names.contains(&s.scorer) {
                    names.push(s.scorer.clone());
                }
            }

            if names.is_empty() {
                ui.label(theme::muted("No scorer breakdown recorded for this task."));
            } else {
                ui.horizontal(|ui| {
                    ui.add_sized(
                        Vec2::new(132.0, 14.0),
                        egui::Label::new(
                            RichText::new(tr("SCORER"))
                                .font(theme::semibold(10.0))
                                .color(theme::text_muted()),
                        ),
                    );
                    ui.add_sized(
                        Vec2::new(108.0, 14.0),
                        egui::Label::new(
                            RichText::new(if has_b { "A → B" } else { "SCORE" })
                                .font(theme::semibold(10.0))
                                .color(theme::text_muted()),
                        ),
                    );
                    if has_b {
                        ui.add_sized(
                            Vec2::new(58.0, 14.0),
                            egui::Label::new(
                                RichText::new("Δ")
                                    .font(theme::semibold(10.0))
                                    .color(theme::text_muted()),
                            ),
                        );
                    }
                    ui.label(
                        RichText::new(if has_b {
                            tr("RATIONALE (CANDIDATE B)")
                        } else {
                            tr("RATIONALE")
                        })
                        .font(theme::semibold(10.0))
                        .color(theme::text_muted()),
                    );
                });

                for name in &names {
                    let sa = scorers_a.iter().find(|s| &s.scorer == name);
                    let sb = scorers_b.iter().find(|s| &s.scorer == name);
                    let note = sb
                        .or(sa)
                        .map(|s| s.rationale.trim())
                        .filter(|r| !r.is_empty())
                        .unwrap_or("-");

                    ui.horizontal(|ui| {
                        ui.add_sized(
                            Vec2::new(132.0, 18.0),
                            egui::Label::new(
                                RichText::new(truncate(name, 18))
                                    .font(FontId::monospace(11.5))
                                    .color(theme::text_primary()),
                            ),
                        );
                        let score_str = if has_b {
                            match (sa, sb) {
                                (Some(a), Some(b)) => format!("{:.2} → {:.2}", a.score, b.score),
                                (Some(a), None) => format!("{:.2} → --", a.score),
                                (None, Some(b)) => format!("-- → {:.2}", b.score),
                                (None, None) => "--".to_string(),
                            }
                        } else {
                            sa.map(|a| format!("{:.2}/{:.2}", a.score, a.max))
                                .unwrap_or_else(|| "--".to_string())
                        };
                        ui.add_sized(
                            Vec2::new(108.0, 18.0),
                            egui::Label::new(
                                RichText::new(score_str)
                                    .font(FontId::monospace(11.5))
                                    .color(theme::text_secondary()),
                            ),
                        );
                        if has_b {
                            let (d_str, d_col) = match (sa, sb) {
                                (Some(a), Some(b)) => {
                                    let d = b.score - a.score;
                                    (format!("{d:+.2}"), delta_color(d, true))
                                }
                                _ => ("--".to_string(), theme::text_muted()),
                            };
                            ui.add_sized(
                                Vec2::new(58.0, 18.0),
                                egui::Label::new(
                                    RichText::new(d_str)
                                        .font(FontId::monospace(11.5))
                                        .color(d_col),
                                ),
                            );
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(note)
                                    .size(11.5)
                                    .color(theme::text_secondary()),
                            )
                            .wrap(),
                        );
                    });
                }
            }

            ui.add_space(2.0);
            divider(ui);
            ui.horizontal(|ui| {
                if let Some(sref) = task_def.and_then(task_starting_ref_display) {
                    ui.label(
                        RichText::new(format!("startingRepoRef : {}", truncate(&sref, 42)))
                            .font(FontId::monospace(11.0))
                            .color(theme::text_muted()),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(t) = task_def {
                        if ui
                            .add(
                                icon_button("pencil", "Edit task", false)
                                    .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .clicked()
                        {
                            *edit_task_req = Some(t.clone());
                        }
                    }
                    if let Some(b) = rb {
                        if ui
                            .add(
                                icon_button("arrow-up-right", "View run B", false)
                                    .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .clicked()
                        {
                            *open_run_req = Some(b.run_id.clone());
                        }
                    }
                    if let Some(a) = ra {
                        if ui
                            .add(
                                icon_button("arrow-up-right", "View run A", false)
                                    .min_size(Vec2::new(0.0, 26.0)),
                            )
                            .clicked()
                        {
                            *open_run_req = Some(a.run_id.clone());
                        }
                    }
                });
            });
        });
}

fn bench_dual_bars(
    ui: &mut Ui,
    total_w: f32,
    a_ratio: Option<f32>,
    b_ratio: Option<f32>,
    show_b: bool,
    a_running: bool,
    b_running: bool,
) {
    let pct_w = 38.0;
    let track_w = (total_w - pct_w - 8.0).max(60.0);
    let h = if show_b { 26.0 } else { 14.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, h), Sense::hover());
    let p = ui.painter();

    let draw_row = |y_top: f32, ratio: Option<f32>, fill: Color32, running: bool, strong: bool| {
        let track = Rect::from_min_size(Pos2::new(rect.left(), y_top), Vec2::new(track_w, 7.0));
        let stroke_col = if running {
            theme::status_working()
        } else {
            theme::border_subtle()
        };
        p.rect_filled(track, theme::RADIUS_CONTROL, theme::bg_base());
        p.rect_stroke(
            track,
            theme::RADIUS_CONTROL,
            Stroke::new(1.0_f32, stroke_col),
            egui::StrokeKind::Inside,
        );
        if let Some(r) = ratio {
            let fill_w = (track_w * r.clamp(0.0, 1.0)).max(if r > 0.0 { 3.0 } else { 0.0 });
            if fill_w > 0.0 {
                p.rect_filled(
                    Rect::from_min_size(track.min, Vec2::new(fill_w, 7.0)),
                    theme::RADIUS_CONTROL,
                    fill,
                );
            }
        } else if running {
            let phase = (fx::time(ui.ctx()) * 0.85) % 1.0;
            let bar_w = track_w * 0.35;
            let x = track.left() + (track_w - bar_w) * phase;
            p.rect_filled(
                Rect::from_min_size(Pos2::new(x, y_top), Vec2::new(bar_w, 7.0)),
                theme::RADIUS_CONTROL,
                fill,
            );
        }
        let label = if let Some(r) = ratio {
            format!("{:.0}%", r * 100.0)
        } else if running {
            "...".to_string()
        } else {
            "--".to_string()
        };
        let text_col = if running {
            theme::status_working()
        } else if ratio.is_some() && strong {
            theme::text_primary()
        } else if ratio.is_some() {
            theme::text_secondary()
        } else {
            theme::text_muted()
        };
        p.text(
            Pos2::new(rect.right(), y_top + 3.5),
            Align2::RIGHT_CENTER,
            label,
            FontId::monospace(11.0),
            text_col,
        );
    };

    if show_b {
        draw_row(rect.top() + 3.0, a_ratio, theme::accent(), a_running, false);
        draw_row(rect.top() + 16.0, b_ratio, theme::teal(), b_running, true);
    } else {
        draw_row(rect.top() + 3.5, a_ratio, theme::accent(), a_running, true);
    }
}

fn render_bench_new_suite_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(factory_name) = app.active_factory_record().map(|f| f.name.clone()) else {
        app.bench_new_suite_open = false;
        return;
    };
    let mut save = false;
    let resp = egui::Modal::new(Id::unique("bench_new_suite_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(480.0);
            ui.horizontal(|ui| {
                icon(ui, "flag", 16.0, theme::text_primary());
                ui.label(
                    RichText::new(tr("New benchmark suite"))
                        .font(theme::semibold(17.0))
                        .color(theme::text_primary()),
                );
            });
            ui.label(theme::caption(
                "Creates benchmarks/<slug>/suite.yaml in the active project.",
            ));
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 10.0;

            labeled(ui, "Display name", |ui| {
                styled_input(
                    ui,
                    &mut app.bench_new_suite_name,
                    ui.available_width(),
                    "SQL Refactoring Benchmarks",
                );
            });
            labeled(ui, "Slug (folder name)", |ui| {
                let placeholder = if app.bench_new_suite_name.trim().is_empty() {
                    "sql-refacto".to_string()
                } else {
                    runner::slugify_branch(&app.bench_new_suite_name)
                };
                styled_input(
                    ui,
                    &mut app.bench_new_suite_slug,
                    ui.available_width(),
                    &placeholder,
                );
            });
            labeled(ui, "Description (optional)", |ui| {
                styled_input(
                    ui,
                    &mut app.bench_new_suite_desc,
                    ui.available_width(),
                    "Reference tasks to check non-regression after factory changes",
                );
            });

            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !app.bench_new_suite_name.trim().is_empty()
                    || !app.bench_new_suite_slug.trim().is_empty();
                if ui
                    .add_enabled(can, theme::primary_button("Create suite"))
                    .clicked()
                {
                    save = true;
                }
                if ui.add(theme::ghost_button("Cancel")).clicked() {
                    app.bench_new_suite_open = false;
                }
            });
        });

    if save {
        app.save_new_bench_suite(&factory_name);
    } else if resp.should_close() {
        app.bench_new_suite_open = false;
    }
}

fn render_bench_task_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(mut draft) = app.bench_task_modal.clone() else {
        return;
    };
    let suites: Vec<(String, usize)> = app
        .get_loaded_factory(&draft.factory_name)
        .map(|f| {
            f.benchmarks
                .iter()
                .map(|(k, v)| (k.clone(), suite_task_slugs(v).len()))
                .collect()
        })
        .unwrap_or_default();

    let mut save = false;
    let mut close = false;
    let resp = egui::Modal::new(Id::unique("bench_task_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(580.0);
            ui.spacing_mut().item_spacing.y = 12.0;

            let heading = if draft.source_run.is_some() {
                tr("Add this run as a benchmark task")
            } else if draft.editing_existing {
                tr("Edit benchmark task")
            } else {
                tr("New benchmark task")
            };
            ui.horizontal(|ui| {
                icon(ui, "flag", 16.0, theme::text_primary());
                ui.label(
                    RichText::new(heading)
                        .font(theme::semibold(17.0))
                        .color(theme::text_primary()),
                );
            });
            ui.label(theme::caption(
                "Saves a reproducible task with its prompt, base commit and success criteria.",
            ));

            if let Some(src) = &draft.source_run {
                Frame::new()
                    .fill(theme::bg_elevated())
                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    let (dr, _) =
                                        ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dr.center(),
                                        3.5,
                                        theme::status_done(),
                                    );
                                    ui.label(
                                        RichText::new(truncate(&src.title, 62))
                                            .font(theme::semibold(12.5))
                                            .color(theme::text_primary()),
                                    );
                                });
                                ui.label(
                                    RichText::new(&src.meta)
                                        .size(11.0)
                                        .color(theme::text_muted()),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                Frame::new()
                                    .fill(theme::bg_card())
                                    .stroke(Stroke::new(1.0_f32, theme::border()))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                    .inner_margin(Margin::symmetric(7, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "run #{}",
                                                short_id(&src.run_id)
                                            ))
                                            .font(FontId::monospace(10.5))
                                            .color(theme::text_secondary()),
                                        );
                                    });
                            });
                        });
                    });
            }

            // Suite + Task slug row
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(360.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        labeled(ui, "Benchmark suite", |ui| {
                            ui.horizontal(|ui| {
                                if draft.creating_new_suite || suites.is_empty() {
                                    styled_input(
                                        ui,
                                        &mut draft.new_suite_slug,
                                        if suites.is_empty() { 352.0 } else { 246.0 },
                                        "sql-refacto",
                                    );
                                    if !suites.is_empty()
                                        && ui
                                            .add(
                                                theme::ghost_button("Existing")
                                                    .min_size(Vec2::new(0.0, CONTROL_H)),
                                            )
                                            .clicked()
                                    {
                                        draft.creating_new_suite = false;
                                    }
                                } else {
                                    let selected_label = suites
                                        .iter()
                                        .find(|(s, _)| s == &draft.suite_slug)
                                        .map(|(s, n)| format!("{s} ({})", trf("{} task(s)", &[n])))
                                        .unwrap_or_else(|| draft.suite_slug.clone());
                                    ComboBox::from_id_salt("bench_modal_suite")
                                        .icon(combo_chevron)
                                        .width(248.0)
                                        .selected_text(selected_label)
                                        .show_ui(ui, |ui| {
                                            for (s, n) in &suites {
                                                ui.selectable_value(
                                                    &mut draft.suite_slug,
                                                    s.clone(),
                                                    format!("{s} ({})", trf("{} task(s)", &[n])),
                                                );
                                            }
                                        });
                                    if !draft.editing_existing
                                        && ui
                                            .add(
                                                icon_button("plus", "New", false)
                                                    .min_size(Vec2::new(0.0, CONTROL_H)),
                                            )
                                            .clicked()
                                    {
                                        draft.creating_new_suite = true;
                                    }
                                }
                            });
                        });
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(204.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        labeled(ui, "Task ID (slug)", |ui| {
                            ui.add_enabled_ui(!draft.editing_existing, |ui| {
                                styled_input(ui, &mut draft.slug, 200.0, "billing-repo");
                            });
                        });
                    },
                );
            });

            // Starting repo ref
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr("Starting commit (startingRepoRefs)"))
                            .size(11.5)
                            .color(theme::text_secondary()),
                    );
                    if draft.source_run.is_some() && !draft.starting_repo_ref.is_empty() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(tr("Captured from run"))
                                    .size(11.0)
                                    .color(theme::teal()),
                            );
                        });
                    }
                });
                ui.add(
                    TextEdit::singleline(&mut draft.starting_repo_ref)
                        .font(FontId::monospace(12.0))
                        .hint_text("github.com:owner/repo@<40-hex-sha>")
                        .desired_width(ui.available_width())
                        .min_size(Vec2::new(ui.available_width(), CONTROL_H))
                        .margin(Margin::symmetric(10, 6)),
                );
            });

            // Prompt
            labeled(ui, "Task prompt", |ui| {
                ui.add(
                    TextEdit::multiline(&mut draft.prompt)
                        .desired_rows(3)
                        .desired_width(ui.available_width())
                        .hint_text(tr("Describe the coding task to replay..."))
                        .margin(Margin::same(8)),
                );
            });

            // Success criteria
            labeled(ui, "Success criteria (successCriteria)", |ui| {
                ui.add(
                    TextEdit::multiline(&mut draft.success_criteria)
                        .desired_rows(3)
                        .desired_width(ui.available_width())
                        .hint_text(tr(
                            "What scorers check to grade whether the task succeeded...",
                        ))
                        .margin(Margin::same(8)),
                );
            });

            divider(ui);
            let suite_preview = if draft.creating_new_suite {
                runner::slugify_branch(&draft.new_suite_slug)
            } else {
                draft.suite_slug.clone()
            };
            let task_preview = runner::slugify_branch(&draft.slug);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "benchmarks/{}/tasks/{}.yaml",
                        if suite_preview.is_empty() {
                            "..."
                        } else {
                            &suite_preview
                        },
                        if task_preview.is_empty() {
                            "..."
                        } else {
                            &task_preview
                        }
                    ))
                    .font(FontId::monospace(11.0))
                    .color(theme::text_muted()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can = !draft.slug.trim().is_empty()
                        && !draft.prompt.trim().is_empty()
                        && !draft.success_criteria.trim().is_empty()
                        && (!suite_preview.is_empty());
                    if ui
                        .add_enabled(can, icon_button("flag", "Save task", true))
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        close = true;
                    }
                });
            });
        });

    app.bench_task_modal = Some(draft);
    if save {
        app.save_bench_task();
    } else if close || resp.should_close() {
        app.bench_task_modal = None;
    }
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
            let scored = app
                .runs
                .iter()
                .any(|r| r.factory_name == factory_name && run_ratio(app, &r.id).is_some());
            let can = !running && !factory_name.is_empty() && scored;
            let label = if running {
                trf(
                    "Analyzing{}",
                    &[&".".repeat(1 + (fx::time(ui.ctx()) * 3.0) as usize % 3)],
                )
            } else {
                "Run improve".to_string()
            };
            let cta = ui.add_enabled(
                can,
                icon_button("sparkles", &label, true).min_size(Vec2::new(0.0, CONTROL_H)),
            );
            if cta.clicked() {
                let suite = (!app.improve_suite.trim().is_empty())
                    .then(|| app.improve_suite.trim().to_string());
                run_req = Some((factory_name.clone(), suite));
            }
            if !scored {
                cta.on_disabled_hover_text(tr("No scored run yet: score a run first."));
            }
            let suites: Vec<String> = app
                .get_loaded_factory(&factory_name)
                .map(|f| f.benchmarks.keys().cloned().collect())
                .unwrap_or_default();
            if !app.improve_suite.is_empty() && !suites.contains(&app.improve_suite) {
                app.improve_suite.clear();
            }
            let none = tr("No benchmark suite").to_string();
            ComboBox::from_id_salt("improve_suite")
                .icon(combo_chevron)
                .selected_text(if app.improve_suite.is_empty() {
                    none.clone()
                } else {
                    app.improve_suite.clone()
                })
                .width(180.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut app.improve_suite, String::new(), &none);
                    for s in &suites {
                        ui.selectable_value(&mut app.improve_suite, s.clone(), s);
                    }
                });
        });
    });
    if let Some((f, s)) = run_req {
        app.start_improve(f, s);
    }

    Frame::new()
        .fill(theme::bg_elevated())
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
                        Id::unique(("imp_score", &prop.id)),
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
                        Id::unique(("imp_cost", &prop.id)),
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
    if is_embedded(ui) {
        return;
    }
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
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, label));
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
        ui.fonts_mut(|f| {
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
        .icon(combo_chevron)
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
    let mut pick_scan_dir = false;
    let mut trigger_scan = false;
    let profile_names: Vec<String> = app
        .settings
        .profiles
        .iter()
        .map(|p| p.name.clone())
        .collect();

    let selected_scan_count = app
        .new_project_scan_items
        .iter()
        .filter(|i| i.selected)
        .count();
    let scan_links_count: usize = app
        .new_project_scan_items
        .iter()
        .map(|i| i.repo.inferred_deps.len())
        .sum();

    let modal_w = if app.new_project_multi_repo {
        700.0
    } else {
        580.0
    };
    let resp = egui::Modal::new(Id::unique("new_project_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.label(RichText::new(tr("New project")).size(18.0));
            ui.label(theme::caption(
                "Create a minimal Open Factory Spec project directory.",
            ));
            ui.add_space(14.0);

            let half = (modal_w - 16.0) * 0.5;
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
                    styled_input(
                        ui,
                        &mut app.new_project_dir,
                        modal_w - 112.0,
                        "~/Developer/factories",
                    );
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
            ui.horizontal(|ui| {
                ui.label(theme::card_title("Target git repositories"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mode_idx = usize::from(app.new_project_multi_repo);
                    if let Some(next_i) = segment(
                        ui,
                        [tr("Single repo"), tr("Scan folder (multi-repo)")],
                        mode_idx,
                    ) {
                        app.new_project_multi_repo = next_i == 1;
                    }
                });
            });
            ui.add_space(6.0);

            if !app.new_project_multi_repo {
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
                                modal_w - 288.0,
                                "/home/.../mon-repo",
                            );
                            if browse_button(ui).clicked() {
                                pick_repo = true;
                            }
                        });
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    styled_input(
                        ui,
                        &mut app.new_project_scan_dir,
                        modal_w - 216.0,
                        "/Users/quentin/Developer/work/maeva",
                    );
                    if ui
                        .add(theme::ghost_button("Browse…").min_size(Vec2::new(92.0, CONTROL_H)))
                        .clicked()
                    {
                        pick_scan_dir = true;
                    }
                    if ui
                        .add_enabled(
                            !app.new_project_scan_busy
                                && !app.new_project_scan_dir.trim().is_empty(),
                            icon_button("refresh-cw", "Scan", false)
                                .min_size(Vec2::new(104.0, CONTROL_H)),
                        )
                        .clicked()
                    {
                        trigger_scan = true;
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if app.new_project_scan_busy {
                        theme::badge_pill(
                            ui,
                            tr("Scanning..."),
                            theme::amber(),
                            theme::alpha(theme::amber(), 26),
                        );
                    } else if !app.new_project_scan_items.is_empty() {
                        theme::badge_pill(
                            ui,
                            &trf(
                                "{} repo(s) · {} inferred link(s) ({} ms)",
                                &[
                                    &app.new_project_scan_items.len(),
                                    &scan_links_count,
                                    &app.new_project_scan_ms,
                                ],
                            ),
                            theme::status_done(),
                            theme::alpha(theme::status_done(), 26),
                        );
                    } else {
                        ui.label(theme::muted(
                            "Select a parent folder containing one or more git repositories.",
                        ));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.checkbox(
                            &mut app.new_project_scan_auto_deps,
                            tr("Auto-detect dependencies"),
                        );
                        if !app.new_project_scan_items.is_empty()
                            && ui
                                .link(
                                    RichText::new(tr("Select all"))
                                        .size(11.5)
                                        .color(theme::teal()),
                                )
                                .clicked()
                        {
                            for it in &mut app.new_project_scan_items {
                                it.selected = true;
                            }
                        }
                    });
                });
                if !app.new_project_scan_items.is_empty() {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(theme::bg_base())
                        .stroke(Stroke::new(1.0_f32, theme::border()))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ScrollArea::vertical()
                                .id_salt("new_project_scan_scroll")
                                .max_height(210.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    let auto_deps = app.new_project_scan_auto_deps;
                                    for (idx, item) in
                                        app.new_project_scan_items.iter_mut().enumerate()
                                    {
                                        if idx > 0 {
                                            ui.painter().hline(
                                                ui.max_rect().x_range(),
                                                ui.cursor().top(),
                                                Stroke::new(1.0_f32, theme::border_subtle()),
                                            );
                                        }
                                        render_discovered_repo_row(ui, item, auto_deps);
                                    }
                                });
                        });
                }
            }

            ui.add_space(12.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                labeled(ui, "Default profile", |ui| {
                    ComboBox::from_id_salt("new_proj_profile")
                        .icon(combo_chevron)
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
                        tr("Built-in template"),
                    );
                });
            });

            ui.add_space(18.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !app.new_project_name.trim().is_empty()
                    && (!app.new_project_multi_repo
                        || (selected_scan_count > 0 && !app.new_project_scan_busy));
                let cta_label = if app.new_project_multi_repo && selected_scan_count > 0 {
                    trf("Create project ({} repo(s))", &[&selected_scan_count])
                } else {
                    tr("Create project").to_string()
                };
                if ui
                    .add_enabled(can, theme::primary_button(&cta_label))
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
    if pick_scan_dir {
        app.pick_folder(
            FolderPickerTarget::NewProjectScanDir,
            tr("Select root folder to scan"),
            &app.new_project_scan_dir,
        );
    }
    if trigger_scan {
        app.scan_new_project_repos();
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

    let resp = egui::Modal::new(Id::unique("settings_modal"))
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
                        ui.ctx().data_mut(|data| data.insert_temp(Id::unique(("profile_open", d.profiles.len())), true));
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
                            let open_id = Id::unique(("profile_open", i));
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
                                    WidgetInfo::labeled(Role::Button, true, tr(if open { "Collapse" } else { "Expand" }))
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
                                    .icon(combo_chevron)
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
                                                    .icon(combo_chevron)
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
                                        let custom_open = Id::unique(("profile_model_custom", i));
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
                                                .icon(combo_chevron)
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
                                                WidgetInfo::labeled(Role::Button, true, tr("Reload the model list"))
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
                        ui.ctx().data_mut(|data| data.insert_temp(Id::unique(("profile_open", d.profiles.len())), true));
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
    page_title(
        ui,
        "Files",
        "Read and edit stages, workers, skills and config",
    );
    let Some(rec) = app.active_factory_record().cloned() else {
        empty_state(ui, "No project", "Register a project to edit its files.");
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
    if app.editor_file.is_none() && root.join("factory.yaml").is_file() {
        app.editor_open(root.join("factory.yaml"));
    }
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
        let resp = egui::Modal::new(Id::unique("editor_delete_modal"))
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
    let id = Id::unique(EDITOR_ID);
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
    let cursor = egui::TextEdit::load_state(ctx, Id::unique(EDITOR_ID))
        .and_then(|s| s.cursor.char_range())
        .map_or(c.start, |r| r.primary.index.0)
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
    let row_h = ui.fonts_mut(|f| f.row_height(&font));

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
                let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                    ui.fonts_mut(|f| {
                        f.layout_job(editor::highlight(text.as_str(), markdown, &error_lines))
                    })
                };
                TextEdit::multiline(&mut app.editor_text)
                    .id(Id::unique(EDITOR_ID))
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
    if let Some(cursor) = output.cursor_range.map(|r| r.primary.index.0) {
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
                .pos_from_cursor(egui::text::CCursor::new(cursor));
            let pos = output.galley_pos + caret.left_bottom().to_vec2() + Vec2::new(0.0, 2.0);
            let mut clicked = None;
            egui::Area::new(Id::unique("editor_completion"))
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
            ui.label(RichText::new(tr("✔ Factory is valid")).color(theme::emerald()));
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
                        ui.close();
                    }
                    if ui.button(tr("New folder")).clicked() {
                        actions.push(TreeAction::Start(TreeEdit::NewFolder(path.clone())));
                        ui.close();
                    }
                    ui.separator();
                }
                if ui.button(tr("Rename")).clicked() {
                    actions.push(TreeAction::Start(TreeEdit::Rename(path.clone())));
                    ui.close();
                }
                if ui
                    .button(RichText::new(tr("Delete")).color(theme::rose()))
                    .clicked()
                {
                    actions.push(TreeAction::Delete(path.clone()));
                    ui.close();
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
        paint_icon(
            ui,
            if expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            Rect::from_center_size(Pos2::new(x + 6.0, cy), Vec2::splat(12.0)),
            theme::text_muted(),
        );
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
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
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

const VERSIONING_LEFT_W: f32 = 304.0;

fn run_for_branch<'a>(
    app: &'a LocalFactoryApp,
    factory_name: &str,
    branch: &str,
) -> Option<&'a RunRecord> {
    app.runs
        .iter()
        .find(|r| r.factory_name == factory_name && r.branch.as_deref() == Some(branch))
}

fn linked_pr_for_issue(
    prs: &[github::PullRequest],
    issue_num: i64,
) -> Option<&github::PullRequest> {
    if issue_num <= 0 {
        return None;
    }
    let hash_pat = format!("#{issue_num}");
    let slash_pat = format!("/{issue_num}-");
    let dash_pat = format!("-{issue_num}-");
    prs.iter().find(|pr| {
        pr.body.contains(&hash_pat)
            || pr.title.contains(&hash_pat)
            || pr.head.contains(&slash_pat)
            || pr.head.contains(&dash_pat)
    })
}

fn render_github_view(ui: &mut Ui, app: &mut LocalFactoryApp) {
    let embedded = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(Id::unique(EMBEDDED)))
        .unwrap_or(false);

    let Some(factory_name) = app.active_factory_record().map(|f| f.name.clone()) else {
        padded(ui, |ui| {
            empty_state(
                ui,
                "No project",
                "Register a project to manage Git branches, issues and pull/merge requests.",
            );
        });
        return;
    };
    let Some(factory) = app.load_factory_on_demand(&factory_name).cloned() else {
        padded(ui, |ui| {
            empty_state(
                ui,
                "Project not loaded",
                &trf("Could not load '{}'.", &[&factory_name]),
            );
        });
        return;
    };

    let repo_names: Vec<String> = factory
        .repo_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    if repo_names.len() <= 1 {
        app.versioning_all_repos = false;
    }
    let selected_repo: Option<String> = {
        let picked = app.github_repo.get(&factory_name).cloned();
        match picked {
            Some(r) if repo_names.is_empty() || repo_names.contains(&r) => Some(r),
            _ => repo_names.first().cloned(),
        }
    };
    if app.versioning_all_repos && repo_names.len() > 1 {
        for rname in &repo_names {
            let rk = LocalFactoryApp::github_key(&factory_name, Some(rname));
            let rloading = app.github_loading.contains(&rk);
            let rstale = app
                .github_fetched
                .get(&rk)
                .is_none_or(|t| t.elapsed() > GITHUB_REFRESH);
            if rstale && !rloading {
                app.refresh_github(&factory_name, Some(rname));
            }
        }
    }
    let key = LocalFactoryApp::github_key(&factory_name, selected_repo.as_deref());
    let loading = app.github_loading.contains(&key);
    let stale = app
        .github_fetched
        .get(&key)
        .is_none_or(|t| t.elapsed() > GITHUB_REFRESH);
    if stale && !loading {
        app.refresh_github(&factory_name, selected_repo.as_deref());
    }

    let snap = match app.github.get(&key) {
        Some(Ok(s)) => Some(s.clone()),
        Some(Err(e)) if !app.versioning_all_repos => {
            padded(ui, |ui| {
                empty_state(ui, "Repository unavailable", e);
            });
            return;
        }
        _ => None,
    };

    if embedded {
        let Some(snap) = snap else {
            ui.label(theme::caption(&trf("Loading{}", &[&"..."])));
            return;
        };
        versioning_right_column(
            ui,
            app,
            &factory,
            selected_repo.as_deref(),
            &snap,
            loading,
            true,
        );
        return;
    }

    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let left_w = VERSIONING_LEFT_W.min((full.width() * 0.34).max(240.0));
    let left = Rect::from_min_size(full.min, Vec2::new(left_w, full.height()));
    let right = Rect::from_min_max(Pos2::new(left.right(), full.top()), full.max);
    ui.painter().vline(
        left.right() - 0.5,
        full.y_range(),
        Stroke::new(1.0_f32, theme::border_subtle()),
    );

    ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
        versioning_left_column(
            ui,
            app,
            &factory,
            &repo_names,
            selected_repo.as_deref(),
            snap.as_ref(),
        );
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
        if app.versioning_all_repos && repo_names.len() > 1 {
            versioning_all_repos_right_column(ui, app, &factory, &repo_names);
        } else if let Some(snap) = &snap {
            versioning_right_column(
                ui,
                app,
                &factory,
                selected_repo.as_deref(),
                snap,
                loading,
                false,
            );
        } else {
            padded(ui, |ui| {
                ui.label(theme::caption(&trf("Loading{}", &[&"..."])));
            });
        }
    });
}

fn versioning_left_column(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    repo_names: &[String],
    selected_repo: Option<&str>,
    snap: Option<&github::Snapshot>,
) {
    let mut open_forge = false;
    let mut goto_projects = false;
    column_header(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        avatar(ui.painter(), rect.center(), 10.0, &factory.name);
        let all: Vec<String> = app.factories.iter().map(|f| f.name.clone()).collect();
        let mut pick: Option<String> = None;
        let trigger = ui
            .add(
                egui::Button::new((
                    RichText::new(&factory.name)
                        .font(theme::semibold(13.0))
                        .color(theme::text_primary()),
                    icon_image("chevron-down", 14.0, theme::text_muted()),
                ))
                .frame(false)
                .min_size(Vec2::new(0.0, 26.0)),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        egui::Popup::menu(&trigger).show(|ui| {
            for n in &all {
                if ui.selectable_label(*n == factory.name, n).clicked() {
                    pick = Some(n.clone());
                }
            }
        });
        if let Some(n) = pick {
            select_project(app, &n);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(icon_button("settings", "Forge", false).min_size(Vec2::new(0.0, 26.0)))
                .on_hover_text(tr("Configure GitHub or GitLab connection"))
                .clicked()
            {
                open_forge = true;
            }
        });
    });

    let web_url = snap.map(|s| s.web_url.clone()).unwrap_or_default();
    let is_gitlab = snap.is_some_and(|s| s.forge == github::Forge::GitLab);
    let footer_h = if !web_url.is_empty() { 54.0 } else { 0.0 };
    let body = Rect::from_min_max(
        ui.cursor().min,
        Pos2::new(ui.max_rect().right(), ui.max_rect().bottom() - footer_h),
    );
    let mut track_branch_req: Option<String> = None;
    let mut goto_branches = false;

    ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
        ScrollArea::vertical()
            .id_salt("versioning_left_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(14, 14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 10.0;

                        // Multi-repo selector & aggregate toggle when factory has >1 repo
                        if repo_names.len() > 1 {
                            ui.horizontal(|ui| {
                                section_label(
                                    ui,
                                    &trf("Project repositories ({})", &[&repo_names.len()]),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .link(
                                            RichText::new(tr("Graph"))
                                                .size(11.0)
                                                .color(theme::teal()),
                                        )
                                        .clicked()
                                    {
                                        goto_projects = true;
                                    }
                                });
                            });

                            let total_mrs: usize = repo_names
                                .iter()
                                .filter_map(|r| {
                                    let k = LocalFactoryApp::github_key(&factory.name, Some(r));
                                    app.github
                                        .get(&k)
                                        .and_then(|res| res.as_ref().ok())
                                        .and_then(|s| s.remote.as_ref().ok())
                                        .map(|rem| rem.prs.len())
                                })
                                .sum();
                            let all_resp = Frame::new()
                                .fill(if app.versioning_all_repos {
                                    theme::bg_elevated()
                                } else {
                                    theme::bg_card()
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if app.versioning_all_repos {
                                        theme::border_control()
                                    } else {
                                        theme::border_subtle()
                                    },
                                ))
                                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        icon(ui, "layout-grid", 13.0, theme::text_primary());
                                        ui.label(
                                            RichText::new(tr("All repositories"))
                                                .font(theme::semibold(12.0))
                                                .color(theme::text_primary()),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!("{total_mrs} MR"))
                                                        .font(FontId::monospace(10.5))
                                                        .color(theme::text_secondary()),
                                                );
                                            },
                                        );
                                    });
                                })
                                .response
                                .interact(Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if all_resp.clicked() {
                                app.versioning_all_repos = true;
                            }

                            for r in repo_names {
                                let is_sel =
                                    !app.versioning_all_repos && selected_repo == Some(r.as_str());
                                let rk = LocalFactoryApp::github_key(&factory.name, Some(r));
                                let rsnap = app.github.get(&rk).and_then(|res| res.as_ref().ok());
                                let rrem = rsnap.and_then(|s| s.remote.as_ref().ok());
                                let forge_lbl = match rsnap.map(|s| s.forge) {
                                    Some(github::Forge::GitLab) => "GitLab",
                                    Some(github::Forge::GitHub) => "GitHub",
                                    None => factory
                                        .repo_config(r)
                                        .and_then(|c| c.code_forge.as_deref())
                                        .unwrap_or("git"),
                                };
                                let mr_n = rrem.map(|x| x.prs.len()).unwrap_or(0);
                                let dep_lbl = factory
                                    .repo_config(r)
                                    .map(|c| c.depends_on())
                                    .filter(|d| !d.is_empty())
                                    .map(|d| format!("↳ {}", d.join(", ")))
                                    .unwrap_or_else(|| tr("Root").to_string());
                                let ci_col = rrem
                                    .and_then(|x| x.pipelines.first())
                                    .map(|p| ci_color(&p.state))
                                    .unwrap_or_else(|| {
                                        if rrem.is_some() {
                                            theme::status_done()
                                        } else {
                                            theme::status_idle()
                                        }
                                    });
                                let resp = Frame::new()
                                    .fill(if is_sel {
                                        theme::bg_elevated()
                                    } else {
                                        theme::bg_card()
                                    })
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if is_sel {
                                            theme::border_control()
                                        } else {
                                            theme::border_subtle()
                                        },
                                    ))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .inner_margin(Margin::symmetric(10, 7))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.spacing_mut().item_spacing.y = 3.0;
                                        ui.horizontal(|ui| {
                                            let (dr, _) = ui.allocate_exact_size(
                                                Vec2::splat(8.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().circle_filled(dr.center(), 3.0, ci_col);
                                            ui.label(
                                                RichText::new(truncate(r, 18))
                                                    .font(FontId::monospace(11.5))
                                                    .color(theme::text_primary()),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    theme::badge_pill(
                                                        ui,
                                                        forge_lbl,
                                                        theme::teal(),
                                                        theme::bg_elevated(),
                                                    );
                                                },
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(truncate(&dep_lbl, 18))
                                                    .size(10.5)
                                                    .color(theme::text_muted()),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(format!("{mr_n} MR"))
                                                            .font(FontId::monospace(10.5))
                                                            .color(theme::text_secondary()),
                                                    );
                                                },
                                            );
                                        });
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if resp.clicked() {
                                    app.versioning_all_repos = false;
                                    app.github_repo.insert(factory.name.clone(), r.clone());
                                }
                            }
                            divider(ui);
                        }

                        // Forge connection card
                        section_label(ui, "Forge connection");
                        if let Some(s) = snap {
                            let connected = s.remote.is_ok();
                            let border_col = if connected {
                                theme::border_control()
                            } else {
                                theme::amber()
                            };
                            let forge_label = if is_gitlab { "GitLab" } else { "GitHub" };
                            let resp = Frame::new()
                                .fill(theme::bg_elevated())
                                .stroke(Stroke::new(1.0_f32, border_col))
                                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                .inner_margin(Margin::same(11))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 5.0;
                                    ui.horizontal(|ui| {
                                        icon(ui, "git-branch", 13.0, theme::text_primary());
                                        let repo_lbl = if s.repo.is_empty() {
                                            tr("(no origin)").to_string()
                                        } else {
                                            truncate(&s.repo, 22)
                                        };
                                        ui.label(
                                            RichText::new(repo_lbl)
                                                .font(theme::semibold(12.5))
                                                .color(theme::text_primary()),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                Frame::new()
                                                    .fill(theme::bg_card())
                                                    .stroke(Stroke::new(1.0_f32, theme::border()))
                                                    .corner_radius(CornerRadius::same(
                                                        theme::RADIUS_CONTROL,
                                                    ))
                                                    .inner_margin(Margin::symmetric(6, 1))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new(forge_label)
                                                                .font(FontId::monospace(10.0))
                                                                .color(if connected {
                                                                    theme::teal()
                                                                } else {
                                                                    theme::amber()
                                                                }),
                                                        );
                                                    });
                                            },
                                        );
                                    });
                                    if !s.host.is_empty() {
                                        ui.label(
                                            RichText::new(&s.host)
                                                .font(FontId::monospace(11.0))
                                                .color(theme::text_muted()),
                                        );
                                    }
                                    ui.horizontal(|ui| {
                                        match &s.remote {
                                            Ok(rem) => {
                                                let (dr, _) = ui.allocate_exact_size(
                                                    Vec2::splat(8.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().circle_filled(
                                                    dr.center(),
                                                    3.0,
                                                    theme::status_done(),
                                                );
                                                let auth = match rem.auth_method {
                                                    github::AuthMethod::ApiToken => tr("API Token"),
                                                    github::AuthMethod::Cli => {
                                                        if is_gitlab {
                                                            "glab"
                                                        } else {
                                                            "gh"
                                                        }
                                                    }
                                                };
                                                let who = if rem.username.is_empty() {
                                                    auth.to_string()
                                                } else {
                                                    format!("@{} · {auth}", rem.username)
                                                };
                                                ui.label(
                                                    RichText::new(truncate(&who, 22))
                                                        .size(11.0)
                                                        .color(theme::status_done()),
                                                );
                                            }
                                            Err(_) => {
                                                let (dr, _) = ui.allocate_exact_size(
                                                    Vec2::splat(8.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().circle_filled(
                                                    dr.center(),
                                                    3.0,
                                                    theme::amber(),
                                                );
                                                ui.label(
                                                    RichText::new(tr("Not connected"))
                                                        .size(11.0)
                                                        .color(theme::amber()),
                                                );
                                            }
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(tr("Configure"))
                                                        .size(10.5)
                                                        .color(if connected {
                                                            theme::text_secondary()
                                                        } else {
                                                            theme::text_primary()
                                                        }),
                                                );
                                            },
                                        );
                                    });
                                })
                                .response
                                .interact(Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                open_forge = true;
                            }
                        }

                        // Tracked branches (remote)
                        if let Some(s) = snap {
                            if let Ok(rem) = &s.remote {
                                divider(ui);
                                ui.horizontal(|ui| {
                                    section_label(
                                        ui,
                                        &trf("Tracked branches ({})", &[&rem.branches.len()]),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let trig = ui.add(
                                            icon_button("plus", "Track", false)
                                                .min_size(Vec2::new(0.0, 24.0)),
                                        );
                                        egui::Popup::menu(&trig).show(|ui| {
                                            ui.set_min_width(200.0);
                                            ui.label(theme::muted("Branch name to track"));
                                            ui.add_space(4.0);
                                            let ed = ui.add(
                                                TextEdit::singleline(&mut app.track_branch_input)
                                                    .hint_text("staging")
                                                    .desired_width(190.0),
                                            );
                                            ui.add_space(6.0);
                                            let enter = ed.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            if (enter
                                                || ui
                                                    .add(
                                                        theme::primary_button("Track")
                                                            .min_size(Vec2::new(190.0, 28.0)),
                                                    )
                                                    .clicked())
                                                && !app.track_branch_input.trim().is_empty()
                                            {
                                                track_branch_req =
                                                    Some(app.track_branch_input.trim().to_string());
                                                ui.close();
                                            }
                                        });
                                    });
                                });

                                for b in &rem.branches {
                                    let state =
                                        b.ci.as_ref().map(|r| r.state.as_str()).unwrap_or("");
                                    let col = if b.commit.is_none() {
                                        theme::status_idle()
                                    } else {
                                        ci_color(state)
                                    };
                                    Frame::new()
                                        .fill(theme::bg_card())
                                        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                        .inner_margin(Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.spacing_mut().item_spacing.y = 3.0;
                                            ui.horizontal(|ui| {
                                                let (dr, _) = ui.allocate_exact_size(
                                                    Vec2::splat(8.0),
                                                    Sense::hover(),
                                                );
                                                fx::status_dot(
                                                    ui.ctx(),
                                                    ui.painter(),
                                                    dr.center(),
                                                    col,
                                                    matches!(state, "in_progress" | "queued"),
                                                );
                                                ui.label(
                                                    RichText::new(truncate(&b.name, 20))
                                                        .font(FontId::monospace(12.0))
                                                        .color(theme::text_primary()),
                                                );
                                                if let Some(c) = &b.commit {
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if ui
                                                                .link(
                                                                    RichText::new(&c.sha)
                                                                        .font(FontId::monospace(
                                                                            10.5,
                                                                        ))
                                                                        .color(theme::text_muted()),
                                                                )
                                                                .clicked()
                                                            {
                                                                open_url(&c.url);
                                                            }
                                                        },
                                                    );
                                                }
                                            });
                                            if let Some(c) = &b.commit {
                                                ui.label(
                                                    RichText::new(truncate(&c.message, 40))
                                                        .size(11.0)
                                                        .color(theme::text_secondary()),
                                                );
                                            }
                                            if let Some(ci) = &b.ci {
                                                let lbl =
                                                    format!("{} · {}", ci.workflow, tr(&ci.state));
                                                if ui
                                                    .link(
                                                        RichText::new(truncate(&lbl, 38))
                                                            .size(10.5)
                                                            .color(ci_color(&ci.state)),
                                                    )
                                                    .clicked()
                                                {
                                                    open_url(&ci.url);
                                                }
                                            }
                                        });
                                }
                            }

                            // Local branches & worktrees summary
                            divider(ui);
                            let non_default: Vec<&github::LocalBranch> = s
                                .local
                                .branches
                                .iter()
                                .filter(|b| b.name != s.local.default_branch)
                                .collect();
                            section_label(
                                ui,
                                &trf("Local & worktrees ({})", &[&non_default.len()]),
                            );
                            if non_default.is_empty() {
                                ui.label(theme::muted("No local feature branch."));
                            } else {
                                for b in non_default.iter().take(6) {
                                    let linked_run = run_for_branch(app, &factory.name, &b.name);
                                    let resp = Frame::new()
                                        .fill(theme::bg_card())
                                        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                        .inner_margin(Margin::symmetric(9, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 2.0;
                                                    ui.label(
                                                        RichText::new(truncate(&b.name, 24))
                                                            .font(FontId::monospace(11.5))
                                                            .color(theme::text_primary()),
                                                    );
                                                    let sub = match (&b.worktree, linked_run) {
                                                        (Some(_), Some(r)) => format!(
                                                            "worktree · #{}",
                                                            short_id(&r.id)
                                                        ),
                                                        (Some(_), None) => "worktree".to_string(),
                                                        (None, _) if !b.has_upstream => {
                                                            tr("local · unpushed").to_string()
                                                        }
                                                        _ => tr("pushed").to_string(),
                                                    };
                                                    ui.label(RichText::new(sub).size(10.5).color(
                                                        if b.worktree.is_some() {
                                                            theme::teal()
                                                        } else {
                                                            theme::text_muted()
                                                        },
                                                    ));
                                                });
                                                if b.ahead > 0 {
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "↑{}",
                                                                    b.ahead
                                                                ))
                                                                .font(FontId::monospace(11.0))
                                                                .color(if !b.has_upstream {
                                                                    theme::amber()
                                                                } else {
                                                                    theme::text_secondary()
                                                                }),
                                                            );
                                                        },
                                                    );
                                                }
                                            });
                                        })
                                        .response
                                        .interact(Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if resp.clicked() {
                                        goto_branches = true;
                                    }
                                }
                            }
                        }
                    });
            });
    });

    if open_forge {
        app.open_forge_connect(&factory.name, selected_repo, snap);
    }
    if goto_projects {
        app.selected_tab = NavTab::Projects;
    }
    if let Some(branch) = track_branch_req {
        app.add_tracked_branch_for(&factory.name, &branch);
    }
    if goto_branches {
        app.versioning_tab = VersioningTab::Branches;
    }

    if !web_url.is_empty() {
        let footer = Rect::from_min_max(
            Pos2::new(ui.max_rect().left(), ui.max_rect().bottom() - footer_h),
            ui.max_rect().max,
        );
        ui.painter().hline(
            footer.x_range(),
            footer.top() + 0.5,
            Stroke::new(1.0_f32, theme::border_subtle()),
        );
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(footer.shrink2(Vec2::new(14.0, 10.0))),
            |ui| {
                let lbl = if is_gitlab {
                    tr("Open on GitLab")
                } else {
                    tr("Open on GitHub")
                };
                let resp = Frame::new()
                    .fill(theme::bg_card())
                    .stroke(Stroke::new(1.0_f32, theme::border()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if is_gitlab {
                                icon(ui, "git-compare", 13.0, theme::text_muted());
                            } else {
                                logo(ui, "github", 13.0);
                            }
                            ui.label(RichText::new(lbl).size(11.5).color(theme::text_secondary()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                icon(ui, "arrow-up-right", 13.0, theme::text_muted());
                            });
                        });
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    open_url(&web_url);
                }
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn versioning_right_column(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    selected_repo: Option<&str>,
    snap: &github::Snapshot,
    loading: bool,
    embedded: bool,
) {
    let gitlab = snap.forge == github::Forge::GitLab;
    let remote = snap.remote.as_ref().ok();
    let issue_count = remote.map(|r| r.issues.len()).unwrap_or(0);
    let pr_count = remote.map(|r| r.prs.len()).unwrap_or(0);
    let pipeline_count = remote.map(|r| r.pipelines.len()).unwrap_or(0);
    let total_branch_count = {
        let mut names: std::collections::HashSet<&str> = snap
            .local
            .branches
            .iter()
            .map(|b| b.name.as_str())
            .collect();
        if let Some(rem) = remote {
            for b in &rem.remote_branches {
                names.insert(b.name.as_str());
            }
        }
        names.len()
    };

    let mut refresh = false;
    let mut open_forge = false;
    let mut open_new_pr: Option<(Option<String>, bool)> = None;
    let mut open_new_issue = false;
    let mut push_req: Option<String> = None;
    let mut cleanup_wt_req: Option<PathBuf> = None;
    let mut run_from_issue_req: Option<github::Issue> = None;
    let mut fix_pr_req: Option<github::PullRequest> = None;
    let mut fix_pipeline_req: Option<github::PipelineRun> = None;
    let mut open_run_req: Option<String> = None;

    let draw_header_contents = |ui: &mut Ui,
                                tab: &mut VersioningTab,
                                refresh: &mut bool,
                                open_forge: &mut bool,
                                open_new_pr: &mut Option<(Option<String>, bool)>,
                                open_new_issue: &mut bool| {
        let issues_lbl = if remote.is_some() {
            trf("Issues ({})", &[&issue_count])
        } else {
            tr("Issues").to_string()
        };
        let prs_lbl = match (gitlab, remote.is_some()) {
            (true, true) => trf("Merge requests ({})", &[&pr_count]),
            (true, false) => tr("Merge requests").to_string(),
            (false, true) => trf("Pull requests ({})", &[&pr_count]),
            (false, false) => tr("Pull requests").to_string(),
        };
        let pipelines_lbl = if remote.is_some() {
            trf("Pipelines ({})", &[&pipeline_count])
        } else {
            tr("Pipelines").to_string()
        };
        let branches_lbl = trf("Branches ({})", &[&total_branch_count]);

        let active_idx = match *tab {
            VersioningTab::Issues => 0,
            VersioningTab::PullRequests => 1,
            VersioningTab::Pipelines => 2,
            VersioningTab::Branches => 3,
        };
        let labels = [
            issues_lbl.as_str(),
            prs_lbl.as_str(),
            pipelines_lbl.as_str(),
            branches_lbl.as_str(),
        ];
        if let Some(i) = segment_n(ui, &labels, active_idx) {
            *tab = match i {
                0 => VersioningTab::Issues,
                1 => VersioningTab::PullRequests,
                2 => VersioningTab::Pipelines,
                _ => VersioningTab::Branches,
            };
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if remote.is_none() {
                let lbl = if gitlab {
                    "Configure GitLab"
                } else {
                    "Configure GitHub"
                };
                if ui
                    .add(icon_button("settings", lbl, true).min_size(Vec2::new(0.0, 30.0)))
                    .clicked()
                {
                    *open_forge = true;
                }
            } else {
                match *tab {
                    VersioningTab::Issues => {
                        if ui
                            .add(
                                icon_button("plus", "New issue", true)
                                    .min_size(Vec2::new(0.0, 30.0)),
                            )
                            .clicked()
                        {
                            *open_new_issue = true;
                        }
                    }
                    VersioningTab::PullRequests
                    | VersioningTab::Pipelines
                    | VersioningTab::Branches => {
                        let lbl = if gitlab { "New MR" } else { "New PR" };
                        if ui
                            .add(
                                icon_button("git-branch", lbl, true).min_size(Vec2::new(0.0, 30.0)),
                            )
                            .clicked()
                        {
                            *open_new_pr = Some((None, false));
                        }
                    }
                }
            }

            let ref_lbl = if loading {
                trf(
                    "Loading{}",
                    &[&".".repeat(1 + (fx::time(ui.ctx()) * 3.0) as usize % 3)],
                )
            } else {
                tr("Refresh").to_string()
            };
            if ui
                .add_enabled(
                    !loading,
                    icon_button("refresh-cw", &ref_lbl, false).min_size(Vec2::new(0.0, 30.0)),
                )
                .clicked()
            {
                *refresh = true;
            }
        });
    };

    if embedded {
        ui.horizontal(|ui| {
            draw_header_contents(
                ui,
                &mut app.versioning_tab,
                &mut refresh,
                &mut open_forge,
                &mut open_new_pr,
                &mut open_new_issue,
            );
        });
        ui.add_space(10.0);
    } else {
        column_header(ui, |ui| {
            draw_header_contents(
                ui,
                &mut app.versioning_tab,
                &mut refresh,
                &mut open_forge,
                &mut open_new_pr,
                &mut open_new_issue,
            );
        });
    }

    let body_margin = if embedded {
        Margin::ZERO
    } else {
        Margin::symmetric(20, 16)
    };
    let body_rect = if embedded {
        ui.available_rect_before_wrap()
    } else {
        Rect::from_min_max(ui.cursor().min, ui.max_rect().max)
    };

    ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
        ScrollArea::vertical()
            .id_salt("versioning_right_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                Frame::new().inner_margin(body_margin).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 14.0;

                    // Non-blocking Forge diagnostic banner when remote fails
                    if let Err(err_msg) = &snap.remote {
                        let forge_name = if gitlab { "GitLab" } else { "GitHub" };
                        Frame::new()
                            .fill(theme::bg_card())
                            .stroke(Stroke::new(1.0_f32, theme::amber()))
                            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 4.0;
                                        ui.horizontal(|ui| {
                                            let (dr, _) = ui.allocate_exact_size(
                                                Vec2::splat(8.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                dr.center(),
                                                4.0,
                                                theme::amber(),
                                            );
                                            ui.label(
                                                RichText::new(trf(
                                                    "{} ({}) not connected",
                                                    &[&forge_name, &snap.host],
                                                ))
                                                .font(theme::semibold(13.0))
                                                .color(theme::amber()),
                                            );
                                        });
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(truncate(err_msg, 180))
                                                    .size(11.5)
                                                    .color(theme::text_secondary()),
                                            )
                                            .wrap(),
                                        );
                                        ui.label(theme::muted(
                                            "Add a Personal Access Token (or authenticate the CLI) to load issues, MRs/PRs and pipelines. Local Git remains available.",
                                        ));
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                theme::tinted_button("Configure", theme::amber())
                                                    .min_size(Vec2::new(0.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            open_forge = true;
                                        }
                                    });
                                });
                            });
                    }

                    match app.versioning_tab {
                        VersioningTab::Issues => {
                            versioning_issues_tab(
                                ui,
                                snap,
                                gitlab,
                                &mut open_new_issue,
                                &mut run_from_issue_req,
                                &mut open_forge,
                            );
                        }
                        VersioningTab::PullRequests => {
                            versioning_prs_tab(
                                ui,
                                app,
                                &factory.name,
                                snap,
                                gitlab,
                                &mut open_run_req,
                                &mut fix_pr_req,
                                &mut push_req,
                                &mut open_new_pr,
                                &mut open_forge,
                            );
                        }
                        VersioningTab::Pipelines => {
                            versioning_pipelines_tab(
                                ui,
                                snap,
                                gitlab,
                                &mut fix_pipeline_req,
                                &mut open_forge,
                            );
                        }
                        VersioningTab::Branches => {
                            versioning_branches_tab(
                                ui,
                                app,
                                &factory.name,
                                snap,
                                gitlab,
                                &mut push_req,
                                &mut open_new_pr,
                                &mut open_run_req,
                                &mut cleanup_wt_req,
                            );
                        }
                    }
                });
            });
    });

    if refresh {
        app.refresh_github(&factory.name, selected_repo);
    }
    if open_forge {
        app.open_forge_connect(&factory.name, selected_repo, Some(snap));
    }
    if let Some((branch, push_first)) = open_new_pr {
        app.open_new_pr_modal(
            &factory.name,
            selected_repo,
            snap,
            branch.as_deref(),
            push_first,
        );
    }
    if open_new_issue {
        app.open_new_issue_modal(&factory.name, selected_repo, snap);
    }
    if let Some(branch) = push_req {
        app.push_local_branch(
            factory.name.clone(),
            selected_repo.map(str::to_string),
            snap.local.repo_dir.clone(),
            branch,
        );
    }
    if let Some(wt) = cleanup_wt_req {
        app.cleanup_local_worktree(
            factory.name.clone(),
            selected_repo.map(str::to_string),
            snap.local.repo_dir.clone(),
            wt,
        );
    }
    if let Some(issue) = run_from_issue_req {
        app.open_new_run_from_issue(&factory.name, selected_repo, &issue);
    }
    if let Some(pr) = fix_pr_req {
        app.open_new_run_for_pr_fix(&factory.name, selected_repo, &pr);
    }
    if let Some(pipe) = fix_pipeline_req {
        app.open_new_run_for_pipeline_fix(&factory.name, selected_repo, &pipe);
    }
    if let Some(rid) = open_run_req {
        open_run_hub(app, &rid);
    }
}

fn versioning_issues_tab(
    ui: &mut Ui,
    snap: &github::Snapshot,
    gitlab: bool,
    open_new_issue: &mut bool,
    run_from_issue_req: &mut Option<github::Issue>,
    open_forge: &mut bool,
) {
    let Ok(rem) = &snap.remote else {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(tr("Connect your forge to browse and create issues"))
                        .font(theme::semibold(14.0)),
                );
                ui.add_space(8.0);
                if ui.add(theme::primary_button("Configure")).clicked() {
                    *open_forge = true;
                }
                ui.add_space(10.0);
            });
        });
        return;
    };

    // Workflow hint strip
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icon(ui, "sparkles", 14.0, theme::teal());
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            "Launching a run from an issue pre-fills the prompt, branch and auto-creates a PR/MR with Closes #id.",
                        ))
                        .size(11.5)
                        .color(theme::text_secondary()),
                    )
                    .wrap(),
                );
            });
        });

    let pr_tag = if gitlab { "MR" } else { "PR" };
    let pr_prefix = if gitlab { "!" } else { "#" };

    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("Open issues"))
                                .font(theme::semibold(13.5))
                                .color(theme::text_primary()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} · {}", rem.repo, rem.host))
                                    .font(FontId::monospace(11.0))
                                    .color(theme::text_muted()),
                            );
                        });
                    });
                });

            if rem.issues.is_empty() {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(theme::caption("No open issue."));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(icon_button("plus", "New issue", false)).clicked() {
                                *open_new_issue = true;
                            }
                        });
                    });
                });
                return;
            }

            for issue in &rem.issues {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                let linked_pr = linked_pr_for_issue(&rem.prs, issue.number);
                let is_bug = issue.labels.iter().any(|l| l.eq_ignore_ascii_case("bug"));
                let dot_col = if linked_pr.is_some() {
                    theme::teal()
                } else if is_bug {
                    theme::rose()
                } else {
                    theme::status_done()
                };

                Frame::new()
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.horizontal_wrapped(|ui| {
                                    let (dr, _) =
                                        ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                    ui.painter().circle_filled(dr.center(), 3.5, dot_col);
                                    ui.label(
                                        RichText::new(format!("#{}", issue.number))
                                            .font(FontId::monospace(12.0))
                                            .color(theme::text_muted()),
                                    );
                                    ui.label(
                                        RichText::new(truncate(&issue.title, 62))
                                            .font(theme::semibold(13.0))
                                            .color(theme::text_primary()),
                                    );
                                    for lbl in issue.labels.iter().take(3) {
                                        let col = if lbl.eq_ignore_ascii_case("bug") {
                                            theme::rose()
                                        } else if lbl.eq_ignore_ascii_case("feature")
                                            || lbl.eq_ignore_ascii_case("enhancement")
                                        {
                                            theme::teal()
                                        } else {
                                            theme::text_secondary()
                                        };
                                        Frame::new()
                                            .fill(theme::bg_elevated())
                                            .stroke(Stroke::new(1.0_f32, theme::border()))
                                            .corner_radius(CornerRadius::same(
                                                theme::RADIUS_CONTROL,
                                            ))
                                            .inner_margin(Margin::symmetric(6, 1))
                                            .show(ui, |ui| {
                                                ui.label(RichText::new(lbl).size(10.0).color(col));
                                            });
                                    }
                                    if let Some(pr) = linked_pr {
                                        Frame::new()
                                            .fill(theme::bg_elevated())
                                            .stroke(Stroke::new(1.0_f32, theme::teal()))
                                            .corner_radius(CornerRadius::same(
                                                theme::RADIUS_CONTROL,
                                            ))
                                            .inner_margin(Margin::symmetric(6, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{pr_tag} {pr_prefix}{}",
                                                        pr.number
                                                    ))
                                                    .font(FontId::monospace(10.0))
                                                    .color(theme::teal()),
                                                );
                                            });
                                    }
                                });

                                let mut sub = Vec::new();
                                if !issue.author.is_empty() {
                                    sub.push(format!("@{}", issue.author));
                                }
                                if !issue.updated_at.is_empty() {
                                    sub.push(theme::time_ago(&issue.updated_at));
                                }
                                if let Some(first) =
                                    issue.body.lines().find(|l| !l.trim().is_empty())
                                {
                                    sub.push(format!("« {} »", truncate(first.trim(), 68)));
                                }
                                ui.label(
                                    RichText::new(sub.join(" · "))
                                        .size(11.5)
                                        .color(theme::text_muted()),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !issue.url.is_empty()
                                    && ui
                                        .add(
                                            egui::Button::image(icon_image(
                                                "arrow-up-right",
                                                13.0,
                                                theme::text_secondary(),
                                            ))
                                            .fill(theme::bg_card())
                                            .stroke(Stroke::new(1.0_f32, theme::border()))
                                            .corner_radius(CornerRadius::same(
                                                theme::RADIUS_CONTROL,
                                            ))
                                            .min_size(Vec2::splat(30.0)),
                                        )
                                        .on_hover_text(tr("Open in browser"))
                                        .clicked()
                                {
                                    open_url(&issue.url);
                                }

                                if let Some(pr) = linked_pr {
                                    if ui
                                        .add(
                                            theme::ghost_button(&format!(
                                                "{} {pr_tag} {pr_prefix}{}",
                                                tr("Open"),
                                                pr.number
                                            ))
                                            .min_size(Vec2::new(0.0, 30.0)),
                                        )
                                        .clicked()
                                    {
                                        open_url(&pr.url);
                                    }
                                } else {
                                    let cta = trf("Run + {}", &[&pr_tag]);
                                    if ui
                                        .add(
                                            icon_button("play", &cta, false)
                                                .min_size(Vec2::new(0.0, 30.0)),
                                        )
                                        .clicked()
                                    {
                                        *run_from_issue_req = Some(issue.clone());
                                    }
                                }
                            });
                        });
                    });
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn versioning_prs_tab(
    ui: &mut Ui,
    app: &LocalFactoryApp,
    factory_name: &str,
    snap: &github::Snapshot,
    gitlab: bool,
    open_run_req: &mut Option<String>,
    fix_pr_req: &mut Option<github::PullRequest>,
    push_req: &mut Option<String>,
    open_new_pr: &mut Option<(Option<String>, bool)>,
    open_forge: &mut bool,
) {
    let local_non_default: Vec<&github::LocalBranch> = snap
        .local
        .branches
        .iter()
        .filter(|b| b.name != snap.local.default_branch)
        .collect();
    let unpushed_branches: Vec<&github::LocalBranch> = local_non_default
        .iter()
        .copied()
        .filter(|b| !b.has_upstream || b.ahead > 0)
        .collect();
    let wt_count = local_non_default
        .iter()
        .filter(|b| b.worktree.is_some())
        .count();

    if let Ok(rem) = &snap.remote {
        let drafts = rem.prs.iter().filter(|p| p.draft).count();
        let ready = rem.prs.len().saturating_sub(drafts);
        let mr_failing = rem.prs.iter().filter(|p| p.checks == "failing").count();
        let mr_pending = rem.prs.iter().filter(|p| p.checks == "pending").count();
        let mr_passing = rem.prs.iter().filter(|p| p.checks == "passing").count();
        let (failing, pending, passing) = if mr_failing + mr_pending + mr_passing > 0 {
            (mr_failing, mr_pending, mr_passing)
        } else {
            (
                rem.pipelines
                    .iter()
                    .filter(|p| matches!(p.state.as_str(), "failure" | "failing"))
                    .count(),
                rem.pipelines
                    .iter()
                    .filter(|p| matches!(p.state.as_str(), "in_progress" | "queued" | "waiting"))
                    .count(),
                rem.pipelines
                    .iter()
                    .filter(|p| matches!(p.state.as_str(), "success" | "passing"))
                    .count(),
            )
        };

        let kpis = [
            (
                if gitlab {
                    "Merge requests"
                } else {
                    "Pull requests"
                },
                trf("{} open", &[&rem.prs.len()]),
                theme::text_primary(),
                trf(
                    "{} ready · {} draft · {} merged",
                    &[&ready, &drafts, &rem.recent_merged_prs.len()],
                ),
            ),
            (
                if gitlab { "CI Pipelines" } else { "CI Checks" },
                if failing > 0 {
                    trf("{} failing", &[&failing])
                } else if pending > 0 {
                    trf("{} running", &[&pending])
                } else {
                    trf("{} passing", &[&passing])
                },
                if failing > 0 {
                    theme::rose()
                } else if pending > 0 {
                    theme::amber()
                } else {
                    theme::status_done()
                },
                trf(
                    "{} passing · {} pending · {} failing",
                    &[&passing, &pending, &failing],
                ),
            ),
            (
                "Local Git & worktrees",
                trf(
                    "{} local · {} remote",
                    &[&local_non_default.len(), &rem.remote_branches.len()],
                ),
                theme::text_primary(),
                trf(
                    "{} worktree(s) · {} unpushed",
                    &[&wt_count, &unpushed_branches.len()],
                ),
            ),
        ];
        render_kpi_cards(ui, &kpis);

        let (title, none, prefix) = if gitlab {
            ("Open merge requests", "No open merge request.", "!")
        } else {
            ("Open pull requests", "No open pull request.", "#")
        };

        Frame::new()
            .fill(theme::bg_card())
            .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                Frame::new()
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr(title))
                                    .font(theme::semibold(13.5))
                                    .color(theme::text_primary()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{} · {}", rem.repo, rem.host))
                                        .font(FontId::monospace(11.0))
                                        .color(theme::text_muted()),
                                );
                            });
                        });
                    });

                if rem.prs.is_empty() {
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        ui.cursor().top(),
                        Stroke::new(1.0_f32, theme::border_subtle()),
                    );
                    Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                        ui.label(theme::caption(none));
                    });
                } else {
                    for pr in &rem.prs {
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            ui.cursor().top(),
                            Stroke::new(1.0_f32, theme::border_subtle()),
                        );
                        let linked_run = run_for_branch(app, factory_name, &pr.head);
                        let ci_failing = pr.checks == "failing";
                        Frame::new()
                            .fill(if ci_failing {
                                theme::bg_card_hover()
                            } else {
                                Color32::TRANSPARENT
                            })
                            .inner_margin(Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 4.0;
                                        ui.horizontal_wrapped(|ui| {
                                            let (dr, _) = ui.allocate_exact_size(
                                                Vec2::splat(10.0),
                                                Sense::hover(),
                                            );
                                            fx::status_dot(
                                                ui.ctx(),
                                                ui.painter(),
                                                dr.center(),
                                                ci_color(pr.checks),
                                                pr.checks == "pending",
                                            );
                                            ui.label(
                                                RichText::new(format!("{prefix}{}", pr.number))
                                                    .font(FontId::monospace(12.0))
                                                    .color(theme::text_muted()),
                                            );
                                            ui.label(
                                                RichText::new(truncate(&pr.title, 58))
                                                    .font(theme::semibold(13.0))
                                                    .color(theme::text_primary()),
                                            );
                                            if pr.draft {
                                                theme::badge_pill(
                                                    ui,
                                                    "draft",
                                                    theme::text_muted(),
                                                    theme::bg_elevated(),
                                                );
                                            }
                                            if !pr.review.is_empty() {
                                                let col = match pr.review.as_str() {
                                                    "APPROVED" => theme::emerald(),
                                                    "CHANGES_REQUESTED" => theme::rose(),
                                                    _ => theme::amber(),
                                                };
                                                theme::badge_pill(
                                                    ui,
                                                    &pr.review,
                                                    col,
                                                    theme::alpha(col, 28),
                                                );
                                            }
                                            if pr.has_conflicts {
                                                theme::badge_pill(
                                                    ui,
                                                    "conflicts",
                                                    theme::rose(),
                                                    theme::alpha(theme::rose(), 28),
                                                );
                                            }
                                            for lbl in pr.labels.iter().take(3) {
                                                theme::badge_pill(
                                                    ui,
                                                    lbl,
                                                    theme::text_secondary(),
                                                    theme::bg_elevated(),
                                                );
                                            }
                                            if ci_failing {
                                                theme::badge_pill(
                                                    ui,
                                                    "CI failing",
                                                    theme::rose(),
                                                    theme::alpha(theme::rose(), 28),
                                                );
                                            }
                                            if let Some(r) = linked_run {
                                                Frame::new()
                                                    .fill(theme::bg_elevated())
                                                    .stroke(Stroke::new(1.0_f32, theme::border()))
                                                    .corner_radius(CornerRadius::same(
                                                        theme::RADIUS_CONTROL,
                                                    ))
                                                    .inner_margin(Margin::symmetric(6, 1))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "run #{}",
                                                                short_id(&r.id)
                                                            ))
                                                            .font(FontId::monospace(10.0))
                                                            .color(theme::teal()),
                                                        );
                                                    });
                                            }
                                        });

                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(14.0);
                                            let branch_flow = if pr.target.is_empty() {
                                                pr.head.clone()
                                            } else {
                                                format!("{} → {}", pr.head, pr.target)
                                            };
                                            ui.label(
                                                RichText::new(truncate(&branch_flow, 40))
                                                    .font(FontId::monospace(11.5))
                                                    .color(theme::text_secondary()),
                                            );
                                            ui.label(theme::muted(&format!(
                                                "· @{} · {}",
                                                pr.author,
                                                theme::time_ago(&pr.updated_at)
                                            )));
                                            if !pr.checks.is_empty() {
                                                ui.label(
                                                    RichText::new(format!("· {}", tr(pr.checks)))
                                                        .size(11.5)
                                                        .color(ci_color(pr.checks)),
                                                );
                                            }
                                            if pr.notes_count > 0 {
                                                ui.label(theme::muted(&trf(
                                                    "· {} comment(s)",
                                                    &[&pr.notes_count],
                                                )));
                                            }
                                            if !pr.assignees.is_empty() {
                                                let assigned = pr
                                                    .assignees
                                                    .iter()
                                                    .take(2)
                                                    .map(|a| format!("@{a}"))
                                                    .collect::<Vec<_>>()
                                                    .join(", ");
                                                ui.label(theme::muted(&format!("· → {assigned}")));
                                            }
                                        });
                                    });

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                icon_button("arrow-up-right", "Open", false)
                                                    .min_size(Vec2::new(0.0, 30.0)),
                                            )
                                            .clicked()
                                        {
                                            open_url(&pr.url);
                                        }
                                        if (ci_failing || pr.review == "CHANGES_REQUESTED")
                                            && ui
                                                .add(
                                                    theme::tinted_button(
                                                        "Fix with run",
                                                        theme::rose(),
                                                    )
                                                    .min_size(Vec2::new(0.0, 30.0)),
                                                )
                                                .clicked()
                                        {
                                            *fix_pr_req = Some(pr.clone());
                                        }
                                        if let Some(r) = linked_run {
                                            if ui
                                                .add(
                                                    theme::ghost_button("View run")
                                                        .min_size(Vec2::new(0.0, 30.0)),
                                                )
                                                .clicked()
                                            {
                                                *open_run_req = Some(r.id.clone());
                                            }
                                        }
                                    });
                                });
                            });
                    }
                }
            });

        // Recent merged MRs / PRs
        if !rem.recent_merged_prs.is_empty() {
            let merged_title = if gitlab {
                "Recent merged merge requests"
            } else {
                "Recent merged pull requests"
            };
            Frame::new()
                .fill(theme::bg_card())
                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    Frame::new()
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(tr(merged_title))
                                        .font(theme::semibold(13.5))
                                        .color(theme::text_primary()),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(theme::muted(&trf(
                                        "{} recent",
                                        &[&rem.recent_merged_prs.len()],
                                    )));
                                });
                            });
                        });
                    for pr in &rem.recent_merged_prs {
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            ui.cursor().top(),
                            Stroke::new(1.0_f32, theme::border_subtle()),
                        );
                        Frame::new()
                            .inner_margin(Margin::symmetric(16, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.horizontal_wrapped(|ui| {
                                            let (dr, _) = ui.allocate_exact_size(
                                                Vec2::splat(10.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                dr.center(),
                                                3.5,
                                                theme::teal(),
                                            );
                                            ui.label(
                                                RichText::new(format!("{prefix}{}", pr.number))
                                                    .font(FontId::monospace(11.5))
                                                    .color(theme::text_muted()),
                                            );
                                            ui.label(
                                                RichText::new(truncate(&pr.title, 64))
                                                    .font(theme::semibold(12.5))
                                                    .color(theme::text_primary()),
                                            );
                                            theme::badge_pill(
                                                ui,
                                                "merged",
                                                theme::teal(),
                                                theme::alpha(theme::teal(), 26),
                                            );
                                        });
                                        let flow = if pr.target.is_empty() {
                                            pr.head.clone()
                                        } else {
                                            format!("{} → {}", pr.head, pr.target)
                                        };
                                        ui.label(theme::muted(&format!(
                                            "{} · @{} · {}",
                                            truncate(&flow, 44),
                                            pr.author,
                                            theme::time_ago(&pr.updated_at)
                                        )));
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !pr.url.is_empty()
                                            && ui
                                                .add(
                                                    icon_button("arrow-up-right", "Open", false)
                                                        .min_size(Vec2::new(0.0, 28.0)),
                                                )
                                                .clicked()
                                        {
                                            open_url(&pr.url);
                                        }
                                    });
                                });
                            });
                    }
                });
        }
    } else {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(tr(
                        "Connect your forge to view pull/merge requests and CI status",
                    ))
                    .font(theme::semibold(14.0)),
                );
                ui.add_space(8.0);
                if ui.add(theme::primary_button("Configure")).clicked() {
                    *open_forge = true;
                }
                ui.add_space(10.0);
            });
        });
    }

    // Quick callout for unpushed local branches
    if let Some(first_unpushed) = unpushed_branches.first() {
        let pr_lbl = if gitlab {
            "Push & create MR"
        } else {
            "Push & create PR"
        };
        Frame::new()
            .fill(theme::bg_card())
            .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    icon(ui, "git-branch", 15.0, theme::teal());
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            RichText::new(trf(
                                "{} local branch(es) ready to push",
                                &[&unpushed_branches.len()],
                            ))
                            .font(theme::semibold(12.5))
                            .color(theme::text_primary()),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} · ↑{} unpushed commit(s)",
                                first_unpushed.name,
                                first_unpushed.ahead.max(1)
                            ))
                            .font(FontId::monospace(11.0))
                            .color(theme::text_secondary()),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(theme::ghost_button(pr_lbl).min_size(Vec2::new(0.0, 30.0)))
                            .clicked()
                        {
                            *open_new_pr = Some((Some(first_unpushed.name.clone()), true));
                        }
                        if ui
                            .add(theme::ghost_button("Push").min_size(Vec2::new(0.0, 30.0)))
                            .clicked()
                        {
                            *push_req = Some(first_unpushed.name.clone());
                        }
                    });
                });
            });
    }
}

fn format_pipeline_ref(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("refs/merge-requests/") {
        if let Some(iid) = rest.split('/').next().filter(|s| !s.is_empty()) {
            return format!("MR !{iid}");
        }
    }
    raw.to_string()
}

fn format_pipeline_source(raw: &str) -> &str {
    match raw {
        "merge_request_event" | "pull_request" => "MR/PR",
        "push" => "push",
        "web" | "workflow_dispatch" => "manual",
        "schedule" => "schedule",
        "trigger" | "api" => "api",
        other => other,
    }
}

fn versioning_pipelines_tab(
    ui: &mut Ui,
    snap: &github::Snapshot,
    gitlab: bool,
    fix_pipeline_req: &mut Option<github::PipelineRun>,
    open_forge: &mut bool,
) {
    let Ok(rem) = &snap.remote else {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                ui.label(
                    RichText::new(tr(
                        "Connect your forge to view CI pipelines and recent commits",
                    ))
                    .font(theme::semibold(14.0)),
                );
                ui.add_space(8.0);
                if ui.add(theme::primary_button("Configure")).clicked() {
                    *open_forge = true;
                }
                ui.add_space(10.0);
            });
        });
        return;
    };

    let passing = rem
        .pipelines
        .iter()
        .filter(|p| matches!(p.state.as_str(), "success" | "passing"))
        .count();
    let failing = rem
        .pipelines
        .iter()
        .filter(|p| matches!(p.state.as_str(), "failure" | "failing"))
        .count();
    let running = rem
        .pipelines
        .iter()
        .filter(|p| matches!(p.state.as_str(), "in_progress" | "queued" | "waiting"))
        .count();
    let cancelled = rem
        .pipelines
        .iter()
        .filter(|p| matches!(p.state.as_str(), "cancelled" | "canceled"))
        .count();
    let default_pipe = rem
        .pipelines
        .iter()
        .find(|p| p.ref_name == snap.local.default_branch);

    let kpis = [
        (
            if gitlab {
                "Recent pipelines"
            } else {
                "Workflow runs"
            },
            trf("{} runs", &[&rem.pipelines.len()]),
            theme::text_primary(),
            trf("{} passing · {} failing", &[&passing, &failing]),
        ),
        (
            "Default branch CI",
            default_pipe
                .map(|p| tr(&p.state).to_string())
                .unwrap_or_else(|| "-".to_string()),
            default_pipe
                .map(|p| ci_color(&p.state))
                .unwrap_or_else(theme::text_muted),
            if snap.local.default_branch.is_empty() {
                "-".to_string()
            } else {
                format!(
                    "{} · {}",
                    snap.local.default_branch,
                    default_pipe
                        .map(|p| theme::time_ago(&p.updated_at))
                        .unwrap_or_else(|| "-".to_string())
                )
            },
        ),
        (
            "In progress / cancelled",
            if running > 0 {
                trf("{} running", &[&running])
            } else {
                trf("{} cancelled", &[&cancelled])
            },
            if running > 0 {
                theme::amber()
            } else {
                theme::text_secondary()
            },
            trf("{} recent commit(s)", &[&rem.recent_commits.len()]),
        ),
    ];
    render_kpi_cards(ui, &kpis);

    // Recent pipelines card
    let title = if gitlab {
        "Recent CI pipelines"
    } else {
        "Recent workflow runs"
    };
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr(title))
                                .font(theme::semibold(13.5))
                                .color(theme::text_primary()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} · {}", rem.repo, rem.host))
                                    .font(FontId::monospace(11.0))
                                    .color(theme::text_muted()),
                            );
                        });
                    });
                });

            if rem.pipelines.is_empty() {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.label(theme::caption("No CI pipeline found."));
                });
            } else {
                for p in &rem.pipelines {
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        ui.cursor().top(),
                        Stroke::new(1.0_f32, theme::border_subtle()),
                    );
                    let col = ci_color(&p.state);
                    let failed = matches!(p.state.as_str(), "failure" | "failing");
                    let running_now = matches!(p.state.as_str(), "in_progress" | "queued");
                    Frame::new()
                        .fill(if failed {
                            theme::bg_card_hover()
                        } else {
                            Color32::TRANSPARENT
                        })
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.horizontal_wrapped(|ui| {
                                        let (dr, _) = ui
                                            .allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                        fx::status_dot(
                                            ui.ctx(),
                                            ui.painter(),
                                            dr.center(),
                                            col,
                                            running_now,
                                        );
                                        let id_lbl = match p.iid {
                                            Some(iid) => format!("#{iid}"),
                                            None => format!("#{}", p.id),
                                        };
                                        ui.label(
                                            RichText::new(id_lbl)
                                                .font(FontId::monospace(12.0))
                                                .color(theme::text_muted()),
                                        );
                                        ui.label(
                                            RichText::new(truncate(
                                                &format_pipeline_ref(&p.ref_name),
                                                38,
                                            ))
                                            .font(FontId::monospace(12.5))
                                            .color(theme::text_primary()),
                                        );
                                        theme::badge_pill(
                                            ui,
                                            tr(&p.state),
                                            col,
                                            theme::alpha(col, 28),
                                        );
                                        if !p.source.is_empty() {
                                            theme::badge_pill(
                                                ui,
                                                format_pipeline_source(&p.source),
                                                theme::text_secondary(),
                                                theme::bg_elevated(),
                                            );
                                        }
                                    });
                                    let mut meta = Vec::new();
                                    if !p.sha.is_empty() {
                                        meta.push(p.sha.clone());
                                    }
                                    if !p.name.is_empty() && !p.name.starts_with("pipeline #") {
                                        meta.push(p.name.clone());
                                    }
                                    if !p.updated_at.is_empty() {
                                        meta.push(theme::time_ago(&p.updated_at));
                                    }
                                    ui.label(
                                        RichText::new(meta.join(" · "))
                                            .size(11.5)
                                            .color(theme::text_muted()),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !p.url.is_empty()
                                        && ui
                                            .add(
                                                icon_button("arrow-up-right", "Open", false)
                                                    .min_size(Vec2::new(0.0, 28.0)),
                                            )
                                            .clicked()
                                    {
                                        open_url(&p.url);
                                    }
                                    if failed
                                        && ui
                                            .add(
                                                theme::tinted_button("Fix with run", theme::rose())
                                                    .min_size(Vec2::new(0.0, 28.0)),
                                            )
                                            .clicked()
                                    {
                                        *fix_pipeline_req = Some(p.clone());
                                    }
                                });
                            });
                        });
                }
            }
        });

    // Recent commits card
    if !rem.recent_commits.is_empty() {
        Frame::new()
            .fill(theme::bg_card())
            .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                Frame::new()
                    .inner_margin(Margin::symmetric(16, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr("Recent commits"))
                                    .font(theme::semibold(13.5))
                                    .color(theme::text_primary()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(&snap.local.default_branch)
                                        .font(FontId::monospace(11.0))
                                        .color(theme::text_muted()),
                                );
                            });
                        });
                    });
                for c in rem.recent_commits.iter().take(10) {
                    ui.painter().hline(
                        ui.max_rect().x_range(),
                        ui.cursor().top(),
                        Stroke::new(1.0_f32, theme::border_subtle()),
                    );
                    Frame::new()
                        .inner_margin(Margin::symmetric(16, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(&c.sha)
                                                .font(FontId::monospace(11.5))
                                                .color(theme::teal()),
                                        );
                                        ui.label(
                                            RichText::new(truncate(&c.message, 68))
                                                .size(12.5)
                                                .color(theme::text_primary()),
                                        );
                                    });
                                    ui.label(theme::muted(&format!(
                                        "{} · {}",
                                        c.author,
                                        theme::time_ago(&c.date)
                                    )));
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if !c.url.is_empty()
                                        && ui
                                            .add(
                                                icon_button("arrow-up-right", "Open", false)
                                                    .min_size(Vec2::new(0.0, 26.0)),
                                            )
                                            .clicked()
                                    {
                                        open_url(&c.url);
                                    }
                                });
                            });
                        });
                }
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn versioning_branches_tab(
    ui: &mut Ui,
    app: &LocalFactoryApp,
    factory_name: &str,
    snap: &github::Snapshot,
    gitlab: bool,
    push_req: &mut Option<String>,
    open_new_pr: &mut Option<(Option<String>, bool)>,
    open_run_req: &mut Option<String>,
    cleanup_wt_req: &mut Option<PathBuf>,
) {
    // Local repo status strip
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icon(ui, "git-branch", 13.0, theme::text_secondary());
                ui.label(theme::caption("Active branch:"));
                ui.label(
                    RichText::new(if snap.local.current_branch.is_empty() {
                        "-"
                    } else {
                        &snap.local.current_branch
                    })
                    .font(FontId::monospace(12.0))
                    .color(theme::text_primary()),
                );
                let (st_lbl, st_col) = if snap.local.dirty {
                    (tr("modified"), theme::amber())
                } else {
                    (tr("clean"), theme::status_done())
                };
                theme::badge_pill(ui, st_lbl, st_col, theme::alpha(st_col, 28));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !snap.host.is_empty() {
                        ui.label(
                            RichText::new(format!("origin · {}/{}", snap.host, snap.repo))
                                .font(FontId::monospace(11.0))
                                .color(theme::text_muted()),
                        );
                    }
                });
            });
        });

    let branches: Vec<&github::LocalBranch> = snap
        .local
        .branches
        .iter()
        .filter(|b| b.name != snap.local.default_branch)
        .collect();
    let wt_count = branches.iter().filter(|b| b.worktree.is_some()).count();
    let create_lbl = if gitlab { "Create MR" } else { "Create PR" };

    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("Local branches & Factoria worktrees"))
                                .font(theme::semibold(13.5))
                                .color(theme::text_primary()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(theme::muted(&trf(
                                "{} branch(es) · {} worktree(s)",
                                &[&branches.len(), &wt_count],
                            )));
                        });
                    });
                });

            if branches.is_empty() {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.label(theme::caption(
                        "Only the default branch exists locally. Launch a run to create a feature branch.",
                    ));
                });
                return;
            }

            for b in branches {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                let linked_run = run_for_branch(app, factory_name, &b.name);
                let unpushed = !b.has_upstream || b.ahead > 0;
                let dot_col = if unpushed {
                    theme::amber()
                } else if b.worktree.is_some() {
                    theme::status_done()
                } else {
                    theme::status_idle()
                };

                Frame::new()
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.horizontal_wrapped(|ui| {
                                    let (dr, _) =
                                        ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                                    ui.painter().circle_filled(dr.center(), 3.5, dot_col);
                                    ui.label(
                                        RichText::new(&b.name)
                                            .font(FontId::monospace(12.5))
                                            .color(theme::text_primary()),
                                    );
                                    if unpushed {
                                        let lbl = if b.ahead > 0 {
                                            trf("↑{} unpushed", &[&b.ahead])
                                        } else {
                                            tr("local only").to_string()
                                        };
                                        theme::badge_pill(
                                            ui,
                                            &lbl,
                                            theme::amber(),
                                            theme::alpha(theme::amber(), 28),
                                        );
                                    } else {
                                        theme::badge_pill(
                                            ui,
                                            "synced",
                                            theme::status_done(),
                                            theme::alpha(theme::status_done(), 24),
                                        );
                                    }
                                    if b.worktree.is_some() {
                                        let wt_lbl = match linked_run {
                                            Some(r) => format!("worktree · #{}", short_id(&r.id)),
                                            None => "worktree".to_string(),
                                        };
                                        Frame::new()
                                            .fill(theme::bg_elevated())
                                            .stroke(Stroke::new(1.0_f32, theme::border()))
                                            .corner_radius(CornerRadius::same(
                                                theme::RADIUS_CONTROL,
                                            ))
                                            .inner_margin(Margin::symmetric(6, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(wt_lbl)
                                                        .font(FontId::monospace(10.0))
                                                        .color(theme::teal()),
                                                );
                                            });
                                    }
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {} · {}",
                                        b.sha,
                                        truncate(&b.message, 58),
                                        theme::time_ago(&b.date)
                                    ))
                                    .size(11.5)
                                    .color(theme::text_secondary()),
                                );
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if let Some(wt) = &b.worktree {
                                    let busy = app
                                        .git_action_busy
                                        .contains(&format!("wt:{}", wt.display()));
                                    if ui
                                        .add_enabled(
                                            !busy,
                                            theme::tinted_button("Clean up", theme::rose())
                                                .min_size(Vec2::new(0.0, 30.0)),
                                        )
                                        .on_hover_text(tr("Remove this Factoria worktree"))
                                        .clicked()
                                    {
                                        *cleanup_wt_req = Some(wt.clone());
                                    }
                                }
                                if ui
                                    .add(
                                        theme::ghost_button(create_lbl)
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    *open_new_pr = Some((Some(b.name.clone()), unpushed));
                                }
                                if unpushed {
                                    let busy = app
                                        .git_action_busy
                                        .contains(&format!("push:{}", b.name));
                                    if ui
                                        .add_enabled(
                                            !busy,
                                            theme::primary_button("Push")
                                                .min_size(Vec2::new(0.0, 30.0)),
                                        )
                                        .clicked()
                                    {
                                        *push_req = Some(b.name.clone());
                                    }
                                }
                                if let Some(r) = linked_run {
                                    if ui
                                        .add(
                                            theme::ghost_button("View run")
                                                .min_size(Vec2::new(0.0, 30.0)),
                                        )
                                        .clicked()
                                    {
                                        *open_run_req = Some(r.id.clone());
                                    }
                                }
                            });
                        });
                    });
            }
        });

    // Remote branches card (GitLab / GitHub)
    if let Ok(rem) = &snap.remote {
        if !rem.remote_branches.is_empty() {
            let local_names: std::collections::HashSet<&str> = snap
                .local
                .branches
                .iter()
                .map(|b| b.name.as_str())
                .collect();
            let open_mr_heads: std::collections::HashSet<&str> =
                rem.prs.iter().map(|p| p.head.as_str()).collect();
            let forge_name = if gitlab { "GitLab" } else { "GitHub" };

            Frame::new()
                .fill(theme::bg_card())
                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    Frame::new()
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(trf("Remote branches ({})", &[&forge_name]))
                                        .font(theme::semibold(13.5))
                                        .color(theme::text_primary()),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(theme::muted(&trf(
                                        "{} branch(es)",
                                        &[&rem.remote_branches.len()],
                                    )));
                                });
                            });
                        });

                    for rb in &rem.remote_branches {
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            ui.cursor().top(),
                            Stroke::new(1.0_f32, theme::border_subtle()),
                        );
                        let is_local = local_names.contains(rb.name.as_str());
                        let has_open_mr = open_mr_heads.contains(rb.name.as_str());
                        let dot_col = if let Some(ci) = &rb.ci {
                            ci_color(&ci.state)
                        } else if rb.is_default {
                            theme::status_done()
                        } else if rb.merged {
                            theme::teal()
                        } else {
                            theme::status_idle()
                        };

                        Frame::new()
                            .inner_margin(Margin::symmetric(16, 11))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 3.0;
                                        ui.horizontal_wrapped(|ui| {
                                            let (dr, _) = ui.allocate_exact_size(
                                                Vec2::splat(10.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().circle_filled(dr.center(), 3.5, dot_col);
                                            ui.label(
                                                RichText::new(&rb.name)
                                                    .font(FontId::monospace(12.5))
                                                    .color(theme::text_primary()),
                                            );
                                            if rb.is_default {
                                                theme::badge_pill(
                                                    ui,
                                                    "default",
                                                    theme::status_done(),
                                                    theme::alpha(theme::status_done(), 24),
                                                );
                                            }
                                            if rb.protected {
                                                theme::badge_pill(
                                                    ui,
                                                    "protected",
                                                    theme::text_secondary(),
                                                    theme::bg_elevated(),
                                                );
                                            }
                                            if rb.merged {
                                                theme::badge_pill(
                                                    ui,
                                                    "merged",
                                                    theme::teal(),
                                                    theme::alpha(theme::teal(), 26),
                                                );
                                            }
                                            if is_local {
                                                theme::badge_pill(
                                                    ui,
                                                    "local",
                                                    theme::text_secondary(),
                                                    theme::bg_elevated(),
                                                );
                                            } else {
                                                theme::badge_pill(
                                                    ui,
                                                    "remote only",
                                                    theme::amber(),
                                                    theme::alpha(theme::amber(), 24),
                                                );
                                            }
                                            if let Some(ci) = &rb.ci {
                                                let col = ci_color(&ci.state);
                                                theme::badge_pill(
                                                    ui,
                                                    tr(&ci.state),
                                                    col,
                                                    theme::alpha(col, 26),
                                                );
                                            }
                                        });
                                        if let Some(c) = &rb.commit {
                                            let mut parts = Vec::new();
                                            if !c.sha.is_empty() {
                                                parts.push(c.sha.clone());
                                            }
                                            if !c.message.is_empty() {
                                                parts.push(truncate(&c.message, 56));
                                            }
                                            if !c.author.is_empty() {
                                                parts.push(c.author.clone());
                                            }
                                            if !c.date.is_empty() {
                                                parts.push(theme::time_ago(&c.date));
                                            }
                                            if !parts.is_empty() {
                                                ui.label(
                                                    RichText::new(parts.join(" · "))
                                                        .size(11.5)
                                                        .color(theme::text_secondary()),
                                                );
                                            }
                                        }
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if !rb.url.is_empty()
                                            && ui
                                                .add(
                                                    icon_button("arrow-up-right", "Open", false)
                                                        .min_size(Vec2::new(0.0, 28.0)),
                                                )
                                                .clicked()
                                        {
                                            open_url(&rb.url);
                                        }
                                        if !rb.is_default
                                            && !rb.merged
                                            && !has_open_mr
                                            && ui
                                                .add(
                                                    theme::ghost_button(create_lbl)
                                                        .min_size(Vec2::new(0.0, 28.0)),
                                                )
                                                .clicked()
                                        {
                                            *open_new_pr = Some((Some(rb.name.clone()), false));
                                        }
                                    });
                                });
                            });
                    }
                });
        }
    }
}

fn render_forge_connect_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(mut draft) = app.forge_connect_modal.clone() else {
        return;
    };
    let mut test_req = false;
    let mut save_req = false;
    let mut close_req = false;

    let resp = egui::Modal::new(Id::unique("forge_connect_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(560.0);
            ui.spacing_mut().item_spacing.y = 12.0;

            ui.horizontal(|ui| {
                icon(ui, "git-branch", 16.0, theme::text_primary());
                ui.label(
                    RichText::new(trf("Forge connection · {}", &[&draft.factory_name]))
                        .font(theme::semibold(17.0))
                        .color(theme::text_primary()),
                );
            });
            ui.label(theme::caption(
                "Independent of AI agent profiles — bound to the repository's git host.",
            ));

            if !draft.origin_url.is_empty() {
                Frame::new()
                    .fill(theme::bg_elevated())
                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("origin : {}", draft.origin_url))
                                .font(FontId::monospace(11.5))
                                .color(theme::text_secondary()),
                        );
                    });
            }

            // Forge kind + Host
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(188.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        labeled(ui, "Forge type", |ui| {
                            let idx = match draft.kind {
                                ForgeKind::GitHub => 0,
                                ForgeKind::GitLab => 1,
                            };
                            if let Some(i) = segment(ui, ["GitHub", "GitLab"], idx) {
                                draft.kind = if i == 0 {
                                    ForgeKind::GitHub
                                } else {
                                    ForgeKind::GitLab
                                };
                                draft.test_result = None;
                            }
                        });
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(356.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        labeled(ui, "Host (domain)", |ui| {
                            styled_input(ui, &mut draft.host, 352.0, "projects.dunordausud.net");
                        });
                    },
                );
            });

            // Auth method
            labeled(ui, "Authentication method", |ui| {
                let cli_lbl = match draft.kind {
                    ForgeKind::GitHub => tr("Local CLI (gh)"),
                    ForgeKind::GitLab => tr("Local CLI (glab)"),
                };
                let idx = match draft.auth {
                    ForgeAuthMode::ApiToken => 0,
                    ForgeAuthMode::Cli => 1,
                };
                if let Some(i) = segment(ui, [tr("Direct API Token (recommended)"), cli_lbl], idx) {
                    draft.auth = if i == 0 {
                        ForgeAuthMode::ApiToken
                    } else {
                        ForgeAuthMode::Cli
                    };
                    draft.test_result = None;
                }
            });

            match draft.auth {
                ForgeAuthMode::ApiToken => {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr("Personal Access Token"))
                                    .size(11.5)
                                    .color(theme::text_secondary()),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let scope_hint = match draft.kind {
                                    ForgeKind::GitLab => tr("scope: api · saved locally (0600)"),
                                    ForgeKind::GitHub => tr("scope: repo · saved locally (0600)"),
                                };
                                ui.label(theme::muted(scope_hint));
                            });
                        });
                        ui.horizontal(|ui| {
                            let hint = match draft.kind {
                                ForgeKind::GitLab => "glpat-...",
                                ForgeKind::GitHub => "ghp_...",
                            };
                            ui.add(
                                TextEdit::singleline(&mut draft.token)
                                    .password(!draft.show_token)
                                    .font(FontId::monospace(12.0))
                                    .hint_text(hint)
                                    .desired_width(468.0)
                                    .min_size(Vec2::new(468.0, CONTROL_H))
                                    .margin(Margin::symmetric(10, 6)),
                            );
                            let toggle_lbl = if draft.show_token {
                                tr("Hide")
                            } else {
                                tr("Show")
                            };
                            if ui
                                .add(
                                    theme::ghost_button(toggle_lbl)
                                        .min_size(Vec2::new(76.0, CONTROL_H)),
                                )
                                .clicked()
                            {
                                draft.show_token = !draft.show_token;
                            }
                        });
                    });
                }
                ForgeAuthMode::Cli => {
                    labeled(ui, "CLI config folder (optional)", |ui| {
                        let hint = match draft.kind {
                            ForgeKind::GitLab => "Leave blank to use default glab config",
                            ForgeKind::GitHub => "Leave blank to use default gh config",
                        };
                        styled_input(ui, &mut draft.config_dir, ui.available_width(), hint);
                    });
                }
            }

            // Test result box
            if let Some(res) = &draft.test_result {
                let (ok, msg) = match res {
                    Ok(m) => (true, m.as_str()),
                    Err(e) => (false, e.as_str()),
                };
                let col = if ok {
                    theme::status_done()
                } else {
                    theme::status_failed()
                };
                Frame::new()
                    .fill(theme::bg_terminal())
                    .stroke(Stroke::new(1.0_f32, col))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                            ui.painter().circle_filled(dr.center(), 4.0, col);
                            ui.add(
                                egui::Label::new(RichText::new(msg).size(12.0).color(col)).wrap(),
                            );
                        });
                    });
            }

            divider(ui);
            ui.horizontal(|ui| {
                let test_lbl = if draft.testing {
                    tr("Testing...")
                } else {
                    tr("Test connection")
                };
                if ui
                    .add_enabled(
                        !draft.testing && !draft.host.trim().is_empty(),
                        icon_button("check", test_lbl, false),
                    )
                    .clicked()
                {
                    test_req = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_save = !draft.host.trim().is_empty();
                    if ui
                        .add_enabled(can_save, theme::primary_button("Save"))
                        .clicked()
                    {
                        save_req = true;
                    }
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        close_req = true;
                    }
                });
            });
        });

    app.forge_connect_modal = Some(draft);
    if test_req {
        app.test_forge_connection();
    } else if save_req {
        app.save_forge_connection();
    } else if close_req || resp.should_close() {
        app.forge_connect_modal = None;
    }
}

fn render_new_pr_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(mut draft) = app.new_pr_modal.clone() else {
        return;
    };
    let gitlab = draft.forge == github::Forge::GitLab;
    let key = LocalFactoryApp::github_key(&draft.factory_name, draft.repo_name.as_deref());
    let local_branches: Vec<String> = app
        .github
        .get(&key)
        .and_then(|r| r.as_ref().ok())
        .map(|s| s.local.branches.iter().map(|b| b.name.clone()).collect())
        .unwrap_or_default();

    let mut submit = false;
    let mut close = false;
    let resp = egui::Modal::new(Id::unique("new_pr_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(560.0);
            ui.spacing_mut().item_spacing.y = 12.0;

            let heading = if gitlab {
                tr("Create a Merge Request")
            } else {
                tr("Create a Pull Request")
            };
            ui.horizontal(|ui| {
                icon(ui, "git-branch", 16.0, theme::text_primary());
                ui.label(
                    RichText::new(heading)
                        .font(theme::semibold(17.0))
                        .color(theme::text_primary()),
                );
            });
            ui.label(theme::caption(&format!(
                "{} · {}",
                draft.repo_path, draft.host
            )));

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(330.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        labeled(ui, "Source branch", |ui| {
                            if local_branches.is_empty() {
                                styled_input(ui, &mut draft.source_branch, 326.0, "feat/...");
                            } else {
                                ComboBox::from_id_salt("new_pr_src")
                                    .icon(combo_chevron)
                                    .width(326.0)
                                    .selected_text(&draft.source_branch)
                                    .show_ui(ui, |ui| {
                                        for b in &local_branches {
                                            ui.selectable_value(
                                                &mut draft.source_branch,
                                                b.clone(),
                                                b,
                                            );
                                        }
                                    });
                            }
                        });
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(210.0, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        labeled(ui, "Target branch", |ui| {
                            styled_input(ui, &mut draft.target_branch, 206.0, "main");
                        });
                    },
                );
            });

            labeled(ui, "Title", |ui| {
                styled_input(
                    ui,
                    &mut draft.title,
                    ui.available_width(),
                    "feat: describe your change",
                );
            });

            labeled(ui, "Description", |ui| {
                ui.add(
                    TextEdit::multiline(&mut draft.body)
                        .desired_rows(4)
                        .desired_width(ui.available_width())
                        .hint_text(tr("Summary of changes (e.g. Closes #128)..."))
                        .margin(Margin::same(8)),
                );
            });

            Frame::new()
                .fill(theme::bg_elevated())
                .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(
                            &mut draft.push_first,
                            tr("Push source branch to origin before creating"),
                        );
                        ui.add_space(12.0);
                        ui.checkbox(&mut draft.draft, tr("Draft"));
                    });
                });

            divider(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !draft.submitting
                    && !draft.source_branch.trim().is_empty()
                    && !draft.target_branch.trim().is_empty()
                    && !draft.title.trim().is_empty();
                let cta = if draft.submitting {
                    tr("Creating...")
                } else if gitlab {
                    tr("Create MR")
                } else {
                    tr("Create PR")
                };
                if ui.add_enabled(can, theme::primary_button(cta)).clicked() {
                    submit = true;
                }
                if ui
                    .add_enabled(!draft.submitting, theme::ghost_button("Cancel"))
                    .clicked()
                {
                    close = true;
                }
            });
        });

    app.new_pr_modal = Some(draft);
    if submit {
        app.submit_new_pr();
    } else if close || resp.should_close() {
        app.new_pr_modal = None;
    }
}

fn render_new_issue_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(mut draft) = app.new_issue_modal.clone() else {
        return;
    };
    let gitlab = draft.forge == github::Forge::GitLab;
    let mut submit = false;
    let mut close = false;

    let resp = egui::Modal::new(Id::unique("new_issue_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(560.0);
            ui.spacing_mut().item_spacing.y = 12.0;

            ui.horizontal(|ui| {
                icon(ui, "plus", 16.0, theme::text_primary());
                ui.label(
                    RichText::new(tr("New issue"))
                        .font(theme::semibold(17.0))
                        .color(theme::text_primary()),
                );
            });
            ui.label(theme::caption(&format!(
                "{} · {} ({})",
                draft.repo_path,
                draft.host,
                if gitlab { "GitLab" } else { "GitHub" }
            )));

            labeled(ui, "Title", |ui| {
                styled_input(
                    ui,
                    &mut draft.title,
                    ui.available_width(),
                    "Short description of the issue",
                );
            });

            labeled(ui, "Description", |ui| {
                ui.add(
                    TextEdit::multiline(&mut draft.body)
                        .desired_rows(4)
                        .desired_width(ui.available_width())
                        .hint_text(tr("Context, steps to reproduce or acceptance criteria..."))
                        .margin(Margin::same(8)),
                );
            });

            labeled(ui, "Labels (comma-separated)", |ui| {
                styled_input(ui, &mut draft.labels, ui.available_width(), "bug, perf");
            });

            Frame::new()
                .fill(theme::bg_elevated())
                .stroke(Stroke::new(
                    1.0_f32,
                    if draft.launch_run_after {
                        theme::teal()
                    } else {
                        theme::border_subtle()
                    },
                ))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .inner_margin(Margin::same(11))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.checkbox(
                        &mut draft.launch_run_after,
                        RichText::new(tr("Launch a run with PR/MR right after creation"))
                            .font(theme::semibold(12.5)),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr(
                                "Opens New run pre-filled with the issue, branch and auto-PR/MR (Closes #id).",
                            ))
                            .size(11.5)
                            .color(theme::text_secondary()),
                        )
                        .wrap(),
                    );
                });

            divider(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !draft.submitting && !draft.title.trim().is_empty();
                let cta = if draft.submitting {
                    tr("Creating...")
                } else if draft.launch_run_after {
                    tr("Create & launch run")
                } else {
                    tr("Create issue")
                };
                if ui
                    .add_enabled(
                        can,
                        icon_button(
                            if draft.launch_run_after { "play" } else { "plus" },
                            cta,
                            true,
                        ),
                    )
                    .clicked()
                {
                    submit = true;
                }
                if ui
                    .add_enabled(!draft.submitting, theme::ghost_button("Cancel"))
                    .clicked()
                {
                    close = true;
                }
            });
        });

    app.new_issue_modal = Some(draft);
    if submit {
        app.submit_new_issue();
    } else if close || resp.should_close() {
        app.new_issue_modal = None;
    }
}

/// Projects view panel: visual repository dependency graph (A -> B -> C) + configured repositories
/// table with Scan Folder and Add/Edit Repository actions.
fn render_project_repos_panel(ui: &mut Ui, app: &mut LocalFactoryApp, factory_name: &str) {
    let Some(factory) = app.load_factory_on_demand(factory_name).cloned() else {
        return;
    };
    let mut open_discover = false;
    let mut open_add = false;
    let mut edit_repo: Option<String> = None;
    let mut remove_repo: Option<String> = None;
    let mut run_repo: Option<String> = None;
    let mut open_versioning = false;

    let all_names: Vec<String> = factory
        .repositories
        .iter()
        .map(|r| r.name.clone())
        .collect();
    let topo = factory.topological_repo_order(&all_names);
    let merge_order = topo.as_ref().ok().cloned().unwrap_or_default();

    // Header bar
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            Frame::new()
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        icon(ui, "workflow", 15.0, theme::teal());
                        ui.label(
                            RichText::new(trf(
                                "Repositories & dependencies · {}",
                                &[&factory.name],
                            ))
                            .font(theme::semibold(14.0))
                            .color(theme::text_primary()),
                        );
                        match &topo {
                            Ok(_) => {
                                theme::badge_pill(
                                    ui,
                                    &trf("{} repo(s) · valid graph", &[&factory.repositories.len()]),
                                    theme::status_done(),
                                    theme::alpha(theme::status_done(), 26),
                                );
                            }
                            Err(err) => {
                                theme::badge_pill(
                                    ui,
                                    err,
                                    theme::rose(),
                                    theme::alpha(theme::rose(), 28),
                                );
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    icon_button("plus", "Add repository", true)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                open_add = true;
                            }
                            if ui
                                .add(
                                    icon_button("folder-open", "Scan a folder", false)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                open_discover = true;
                            }
                            if ui
                                .add(
                                    icon_button("git-branch", "Versioning", false)
                                        .min_size(Vec2::new(0.0, 30.0)),
                                )
                                .clicked()
                            {
                                open_versioning = true;
                            }
                        });
                    });
                });

            // Visual Dependency Graph canvas (A -> B -> C)
            if factory.repositories.len() > 1 {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                Frame::new()
                    .fill(theme::bg_base())
                    .inner_margin(Margin::symmetric(18, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 12.0;
                        let card_w = 240.0_f32;
                        let mut depended_on: std::collections::HashSet<String> =
                            std::collections::HashSet::new();
                        for r in &factory.repositories {
                            for dep in r.depends_on() {
                                if factory.repo_config(&dep).is_some() {
                                    depended_on.insert(dep);
                                }
                            }
                        }
                        let mut linked_names: Vec<String> = Vec::new();
                        let mut standalone_names: Vec<String> = Vec::new();
                        for r in &factory.repositories {
                            let has_known_dep = r
                                .depends_on()
                                .iter()
                                .any(|d| factory.repo_config(d).is_some());
                            if has_known_dep || depended_on.contains(&r.name) {
                                linked_names.push(r.name.clone());
                            } else {
                                standalone_names.push(r.name.clone());
                            }
                        }
                        let linked_set: std::collections::HashSet<&str> =
                            linked_names.iter().map(String::as_str).collect();
                        let linked_merge_order: Vec<String> = merge_order
                            .iter()
                            .filter(|n| linked_set.contains(n.as_str()))
                            .cloned()
                            .collect();

                        if !linked_merge_order.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(theme::muted("Merge order:"));
                                ui.label(
                                    RichText::new(linked_merge_order.join(" → "))
                                        .font(FontId::monospace(11.5))
                                        .color(theme::teal()),
                                );
                            });
                        }

                        if !linked_names.is_empty() {
                            let mut memo: std::collections::HashMap<String, usize> =
                                std::collections::HashMap::new();
                            let mut visiting: std::collections::HashSet<String> =
                                std::collections::HashSet::new();
                            let mut max_depth = 0usize;
                            for rname in &linked_names {
                                let d = repo_dag_depth(&factory, rname, &mut visiting, &mut memo);
                                max_depth = max_depth.max(d);
                            }
                            let mut layers: Vec<Vec<String>> = vec![Vec::new(); max_depth + 1];
                            for rname in &linked_names {
                                let d = memo.get(rname).copied().unwrap_or(0);
                                layers[d].push(rname.clone());
                            }
                            ScrollArea::horizontal()
                                .id_salt(("repo_dag_scroll", &factory.name))
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        for depth in (0..=max_depth).rev() {
                                            if layers[depth].is_empty() {
                                                continue;
                                            }
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(card_w + 26.0, 0.0),
                                                Layout::top_down(Align::Min),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.y = 8.0;
                                                    for rname in &layers[depth] {
                                                        let mr_idx = linked_merge_order
                                                            .iter()
                                                            .position(|x| x == rname)
                                                            .map(|p| p + 1);
                                                        render_repo_graph_node(
                                                            ui, &factory, rname, mr_idx, card_w,
                                                        );
                                                    }
                                                },
                                            );
                                            if depth > 0
                                                && (0..depth).any(|d| !layers[d].is_empty())
                                            {
                                                ui.allocate_ui_with_layout(
                                                    Vec2::new(68.0, 0.0),
                                                    Layout::top_down(Align::Center),
                                                    |ui| {
                                                        ui.add_space(20.0);
                                                        ui.label(
                                                            RichText::new(tr("depends on"))
                                                                .size(10.0)
                                                                .color(theme::text_muted()),
                                                        );
                                                        icon(
                                                            ui,
                                                            "arrow-right",
                                                            14.0,
                                                            theme::teal(),
                                                        );
                                                    },
                                                );
                                            }
                                        }
                                    });
                                });
                        }

                        if !standalone_names.is_empty() {
                            if !linked_names.is_empty() {
                                ui.label(theme::muted("Standalone repositories"));
                            }
                            let cols = ((ui.available_width() + 10.0) / (card_w + 36.0))
                                .floor()
                                .max(1.0) as usize;
                            for row in standalone_names.chunks(cols) {
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    for rname in row {
                                        render_repo_graph_node(ui, &factory, rname, None, card_w);
                                    }
                                });
                            }
                        }
                    });
            }

            // Repositories list table
            for r in &factory.repositories {
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    Stroke::new(1.0_f32, theme::border_subtle()),
                );
                let local_path = factory
                    .targets
                    .as_ref()
                    .and_then(|t| t.repositories.get(&r.name))
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| tr("(unmapped)").to_string());
                let deps = r.depends_on();
                let (role_lbl, role_col) = match r.default_access() {
                    crate::ofs::RepoAccessMode::Writable => {
                        (tr("Writable by default"), theme::status_done())
                    }
                    _ => (tr("Read-only by default"), theme::teal()),
                };
                Frame::new()
                    .inner_margin(Margin::symmetric(18, 12))
                    .show(ui, |ui| {
                        let row_w = ui.available_width();
                        let right_w = if factory.repositories.len() > 1 {
                            296.0_f32
                        } else {
                            204.0_f32
                        };
                        let left_w = (row_w - right_w - 14.0).max(200.0);
                        ui.set_width(row_w);
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(left_w, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(left_w);
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(&r.name)
                                                .font(FontId::monospace(13.0))
                                                .color(theme::text_primary()),
                                        );
                                        if let Some(f) = &r.code_forge {
                                            theme::badge_pill(
                                                ui,
                                                f,
                                                theme::text_secondary(),
                                                theme::bg_elevated(),
                                            );
                                        }
                                        theme::badge_pill(
                                            ui,
                                            role_lbl,
                                            role_col,
                                            theme::alpha(role_col, 26),
                                        );
                                        let dep_txt = if deps.is_empty() {
                                            tr("Root (no dependency)").to_string()
                                        } else {
                                            format!("↳ {} {}", tr("depends on"), deps.join(", "))
                                        };
                                        theme::badge_pill(
                                            ui,
                                            &dep_txt,
                                            theme::text_secondary(),
                                            theme::bg_elevated(),
                                        );
                                    });
                                    let base_br = r.default_branch().unwrap_or("main");
                                    let meta_line = format!(
                                        "{}/{} · {} · base: {base_br}",
                                        r.owner, r.name, local_path
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&meta_line)
                                                .font(FontId::monospace(11.0))
                                                .color(theme::text_muted()),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(meta_line);
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if factory.repositories.len() > 1
                                    && ui
                                        .add(
                                            theme::tinted_button("Remove", theme::rose())
                                                .min_size(Vec2::new(0.0, 28.0)),
                                        )
                                        .clicked()
                                {
                                    remove_repo = Some(r.name.clone());
                                }
                                if ui
                                    .add(
                                        icon_button("pencil", "Edit", false)
                                            .min_size(Vec2::new(0.0, 28.0)),
                                    )
                                    .clicked()
                                {
                                    edit_repo = Some(r.name.clone());
                                }
                                if ui
                                    .add(
                                        icon_button("play", "New run", false)
                                            .min_size(Vec2::new(0.0, 28.0)),
                                    )
                                    .clicked()
                                {
                                    run_repo = Some(r.name.clone());
                                }
                            });
                        });
                    });
            }

            // Footer hint
            ui.painter().hline(
                ui.max_rect().x_range(),
                ui.cursor().top(),
                Stroke::new(1.0_f32, theme::border_subtle()),
            );
            Frame::new()
                .fill(theme::bg_elevated())
                .inner_margin(Margin::symmetric(18, 10))
                .show(ui, |ui| {
                    let row_w = ui.available_width();
                    let left_w = (row_w - 170.0).max(200.0);
                    ui.set_width(row_w);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(left_w, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(left_w);
                                ui.add(
                                    egui::Label::new(theme::muted(
                                        "Read-only repositories are mounted as clean detached worktrees during multi-repo runs and are never modified or pushed.",
                                    ))
                                    .wrap(),
                                );
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new("OFS v0.1 · x-depends-on")
                                    .font(FontId::monospace(10.5))
                                    .color(theme::text_muted()),
                            );
                        });
                    });
                });
        });

    if open_discover {
        app.open_discover_repos_modal(factory_name);
    }
    if open_add {
        app.open_edit_repo_modal(factory_name, None);
    }
    if let Some(rn) = edit_repo {
        app.open_edit_repo_modal(factory_name, Some(&rn));
    }
    if let Some(rn) = remove_repo {
        app.remove_repo_from_factory(factory_name, &rn);
    }
    if let Some(rn) = run_repo {
        select_project(app, factory_name);
        app.new_run_factory = factory_name.to_string();
        app.new_run_repo = rn;
        app.new_run_repo_synced_key.clear();
        app.new_run_open = true;
    }
    if open_versioning {
        select_project(app, factory_name);
        app.selected_tab = NavTab::GitHub;
    }
}

fn repo_dag_depth(
    factory: &crate::ofs::Factory,
    name: &str,
    visiting: &mut std::collections::HashSet<String>,
    memo: &mut std::collections::HashMap<String, usize>,
) -> usize {
    if let Some(&d) = memo.get(name) {
        return d;
    }
    if !visiting.insert(name.to_string()) {
        return 0;
    }
    let deps = factory
        .repo_config(name)
        .map(crate::ofs::RepositoryConfig::depends_on)
        .unwrap_or_default();
    let depth = deps
        .iter()
        .filter(|d| factory.repo_config(d).is_some())
        .map(|d| 1 + repo_dag_depth(factory, d, visiting, memo))
        .max()
        .unwrap_or(0);
    visiting.remove(name);
    memo.insert(name.to_string(), depth);
    depth
}

fn render_repo_graph_node(
    ui: &mut egui::Ui,
    factory: &crate::ofs::Factory,
    rname: &str,
    mr_idx: Option<usize>,
    card_w: f32,
) {
    let cfg = factory.repo_config(rname);
    let access = cfg
        .map(crate::ofs::RepositoryConfig::default_access)
        .unwrap_or(crate::ofs::RepoAccessMode::Writable);
    let forge = cfg.and_then(|c| c.code_forge.as_deref()).unwrap_or("git");
    let branch = cfg
        .and_then(crate::ofs::RepositoryConfig::default_branch)
        .unwrap_or("main");
    let deps = cfg
        .map(crate::ofs::RepositoryConfig::depends_on)
        .unwrap_or_default();
    let (role_lbl, role_col) = match access {
        crate::ofs::RepoAccessMode::Writable => (tr("Writable"), theme::status_done()),
        _ => (tr("Read-only"), theme::teal()),
    };
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_control()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(card_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(card_w);
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.horizontal(|ui| {
                        let badge_w = 96.0_f32;
                        let name_w = (card_w - badge_w - 6.0).max(80.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(name_w, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(rname)
                                            .font(FontId::monospace(12.5))
                                            .color(theme::text_primary()),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(rname);
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            theme::badge_pill(ui, role_lbl, role_col, theme::alpha(role_col, 26));
                        });
                    });
                    if let Some(desc) = cfg.and_then(crate::ofs::RepositoryConfig::description) {
                        ui.add(
                            egui::Label::new(
                                RichText::new(desc)
                                    .size(11.0)
                                    .color(theme::text_secondary()),
                            )
                            .truncate(),
                        )
                        .on_hover_text(desc);
                    }
                    if !deps.is_empty() {
                        let dep_line = format!("↳ {}", deps.join(", "));
                        ui.add(
                            egui::Label::new(
                                RichText::new(&dep_line)
                                    .font(FontId::monospace(10.5))
                                    .color(theme::teal()),
                            )
                            .truncate(),
                        )
                        .on_hover_text(dep_line);
                    }
                    ui.horizontal(|ui| {
                        let meta_txt = format!("{forge} · {branch}");
                        let right_w = if mr_idx.is_some() { 54.0_f32 } else { 0.0_f32 };
                        let left_w = (card_w - right_w - 6.0).max(90.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(left_w, 16.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&meta_txt)
                                            .font(FontId::monospace(10.5))
                                            .color(theme::text_muted()),
                                    )
                                    .truncate(),
                                );
                            },
                        );
                        if let Some(idx) = mr_idx {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(trf("MR #{}", &[&idx]))
                                        .font(FontId::monospace(10.5))
                                        .color(theme::teal()),
                                );
                            });
                        }
                    });
                },
            );
        });
}

/// Shared row for a discovered repository inside both New Project and Discover Repos modals.
fn render_discovered_repo_row(
    ui: &mut egui::Ui,
    item: &mut crate::ui::app::DiscoveredRepoDraft,
    auto_deps: bool,
) {
    Frame::new()
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            let row_w = ui.available_width();
            let right_w = 212.0_f32;
            let left_w = (row_w - right_w - 14.0).max(220.0);
            ui.set_width(row_w);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    Layout::left_to_right(Align::TOP),
                    |ui| {
                        ui.checkbox(&mut item.selected, "");
                        let info_w = (left_w - 28.0).max(160.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(info_w, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(info_w);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(&item.repo.name)
                                            .font(FontId::monospace(12.5))
                                            .color(if item.selected {
                                                theme::text_primary()
                                            } else {
                                                theme::text_muted()
                                            }),
                                    );
                                    let (kind_lbl, kind_col) = match item.repo.kind {
                                        runner::DiscoveredRepoKind::Root => {
                                            (tr("Root"), theme::text_secondary())
                                        }
                                        runner::DiscoveredRepoKind::Nested => {
                                            (tr("Nested"), theme::text_secondary())
                                        }
                                        runner::DiscoveredRepoKind::Submodule => {
                                            (tr("Submodule"), theme::amber())
                                        }
                                    };
                                    theme::badge_pill(ui, kind_lbl, kind_col, theme::bg_elevated());
                                    if let Some(f) = &item.repo.forge {
                                        theme::badge_pill(
                                            ui,
                                            f,
                                            theme::teal(),
                                            theme::bg_elevated(),
                                        );
                                    }
                                });
                                let path_line =
                                    if item.repo.rel_path.is_empty() || item.repo.rel_path == "." {
                                        format!("base: {}", item.repo.default_branch)
                                    } else {
                                        format!(
                                            "{} · base: {}",
                                            item.repo.rel_path, item.repo.default_branch
                                        )
                                    };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&path_line)
                                            .font(FontId::monospace(10.5))
                                            .color(theme::text_muted()),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(item.repo.path.display().to_string());
                                if auto_deps && !item.repo.inferred_deps.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                        for (dep, src) in &item.repo.inferred_deps {
                                            theme::badge_pill(
                                                ui,
                                                &format!("→ {dep} ({src})"),
                                                theme::teal(),
                                                theme::alpha(theme::teal(), 24),
                                            );
                                        }
                                    });
                                }
                            },
                        );
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let idx = match item.access {
                        crate::ofs::RepoAccessMode::Writable => 0,
                        _ => 1,
                    };
                    if let Some(next_i) = segment(ui, [tr("Writable"), tr("Read-only")], idx) {
                        item.access = if next_i == 0 {
                            crate::ofs::RepoAccessMode::Writable
                        } else {
                            crate::ofs::RepoAccessMode::ReadOnly
                        };
                    }
                });
            });
        });
}

/// Modal: recursively scan a root folder to discover git repositories & auto-infer dependencies.
fn render_discover_repos_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(mut draft) = app.discover_repos_modal.clone() else {
        return;
    };
    let mut browse_req = false;
    let mut rescan_req = false;
    let mut import_req = false;
    let mut close_req = false;

    let selected_count = draft.items.iter().filter(|i| i.selected).count();
    let sub_count = draft
        .items
        .iter()
        .filter(|i| i.repo.kind == runner::DiscoveredRepoKind::Submodule)
        .count();
    let dep_links_count: usize = draft.items.iter().map(|i| i.repo.inferred_deps.len()).sum();

    let resp = egui::Modal::new(Id::unique("discover_repos_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(780.0);
            ui.spacing_mut().item_spacing.y = 12.0;

            ui.horizontal(|ui| {
                icon(ui, "folder-open", 16.0, theme::teal());
                let title_target = if draft.create_new_project {
                    if draft.new_project_name.trim().is_empty() {
                        tr("New project").to_string()
                    } else {
                        draft.new_project_name.trim().to_string()
                    }
                } else {
                    draft.factory_name.clone()
                };
                ui.label(
                    RichText::new(trf("Discover repositories · {}", &[&title_target]))
                        .font(theme::semibold(17.0))
                        .color(theme::text_primary()),
                );
                if draft.scanning {
                    theme::badge_pill(
                        ui,
                        tr("Scanning..."),
                        theme::amber(),
                        theme::alpha(theme::amber(), 26),
                    );
                } else {
                    theme::badge_pill(
                        ui,
                        &trf(
                            "{} repo(s) · {} inferred link(s) ({} ms)",
                            &[&draft.items.len(), &dep_links_count, &draft.elapsed_ms],
                        ),
                        theme::status_done(),
                        theme::alpha(theme::status_done(), 26),
                    );
                }
            });

            // Destination switch: import into current project OR create a brand-new project
            ui.horizontal(|ui| {
                ui.label(theme::muted("Destination:"));
                let existing_lbl = trf("Existing project ({})", &[&draft.factory_name]);
                let new_lbl = tr("Create new project");
                let dst_idx = usize::from(draft.create_new_project);
                if let Some(next_i) = segment(ui, [&existing_lbl, new_lbl], dst_idx) {
                    draft.create_new_project = next_i == 1;
                }
                if draft.create_new_project {
                    ui.add_space(6.0);
                    styled_input(ui, &mut draft.new_project_name, 220.0, "maeva");
                }
            });

            // Root folder bar
            ui.horizontal(|ui| {
                styled_input(
                    ui,
                    &mut draft.root_dir,
                    556.0,
                    "/Users/quentin/Developer/work/maeva",
                );
                if ui
                    .add(theme::ghost_button("Browse…").min_size(Vec2::new(92.0, CONTROL_H)))
                    .clicked()
                {
                    browse_req = true;
                }
                if ui
                    .add_enabled(
                        !draft.scanning,
                        icon_button("refresh-cw", "Rescan", false)
                            .min_size(Vec2::new(108.0, CONTROL_H)),
                    )
                    .clicked()
                {
                    rescan_req = true;
                }
            });

            // Filter pills + auto-deps toggle
            ui.horizontal(|ui| {
                let all_lbl = trf("All ({})", &[&draft.items.len()]);
                let sel_lbl = trf("Selected ({})", &[&selected_count]);
                let sub_lbl = trf("Submodules ({})", &[&sub_count]);
                let idx = match draft.filter {
                    DiscoverFilter::All => 0,
                    DiscoverFilter::Selected => 1,
                    DiscoverFilter::Submodules => 2,
                };
                if let Some(i) = segment_n(ui, &[&all_lbl, &sel_lbl, &sub_lbl], idx) {
                    draft.filter = match i {
                        0 => DiscoverFilter::All,
                        1 => DiscoverFilter::Selected,
                        _ => DiscoverFilter::Submodules,
                    };
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.checkbox(&mut draft.auto_deps, tr("Auto-detect dependencies"));
                    if ui
                        .link(
                            RichText::new(tr("Select all"))
                                .size(11.5)
                                .color(theme::teal()),
                        )
                        .clicked()
                    {
                        for it in &mut draft.items {
                            it.selected = true;
                        }
                    }
                });
            });

            // Discovered repos scrollable list
            Frame::new()
                .fill(theme::bg_base())
                .stroke(Stroke::new(1.0_f32, theme::border()))
                .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical()
                        .id_salt("discover_repos_scroll")
                        .max_height(400.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if draft.items.is_empty() && !draft.scanning {
                                Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                                    ui.label(theme::caption(
                                        "No git repository found in this directory.",
                                    ));
                                });
                            }
                            let mut shown = 0usize;
                            for item in &mut draft.items {
                                let keep = match draft.filter {
                                    DiscoverFilter::All => true,
                                    DiscoverFilter::Selected => item.selected,
                                    DiscoverFilter::Submodules => {
                                        item.repo.kind == runner::DiscoveredRepoKind::Submodule
                                    }
                                };
                                if !keep {
                                    continue;
                                }
                                if shown > 0 {
                                    ui.painter().hline(
                                        ui.max_rect().x_range(),
                                        ui.cursor().top(),
                                        Stroke::new(1.0_f32, theme::border_subtle()),
                                    );
                                }
                                shown += 1;
                                render_discovered_repo_row(ui, item, draft.auto_deps);
                            }
                        });
                });

            divider(ui);
            ui.horizontal(|ui| {
                let footer_txt = if draft.create_new_project {
                    trf(
                        "{} selected · creates a new project with factory.yaml & targets.local.yaml",
                        &[&selected_count],
                    )
                } else {
                    trf(
                        "{} selected · updates factory.yaml & targets.local.yaml",
                        &[&selected_count],
                    )
                };
                ui.label(
                    RichText::new(footer_txt)
                        .font(FontId::monospace(11.0))
                        .color(theme::text_muted()),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_submit = selected_count > 0
                        && !draft.scanning
                        && (!draft.create_new_project || !draft.new_project_name.trim().is_empty());
                    let cta = if draft.create_new_project {
                        trf("Create project ({} repo(s))", &[&selected_count])
                    } else {
                        trf("Import {} repo(s)", &[&selected_count])
                    };
                    if ui
                        .add_enabled(can_submit, theme::primary_button(&cta))
                        .clicked()
                    {
                        import_req = true;
                    }
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        close_req = true;
                    }
                });
            });
        });

    let hint = draft.root_dir.clone();
    app.discover_repos_modal = Some(draft);
    if browse_req {
        app.pick_folder(
            FolderPickerTarget::DiscoverReposRoot,
            tr("Select root folder to scan"),
            &hint,
        );
    } else if rescan_req {
        app.scan_discover_repos();
    } else if import_req {
        app.import_discovered_repos();
    } else if close_req || resp.should_close() {
        app.discover_repos_modal = None;
    }
}

/// Modal: add or edit a single repository and its dependencies inside a project.
fn render_edit_repo_modal(ctx: &egui::Context, app: &mut LocalFactoryApp) {
    let Some(mut draft) = app.edit_repo_modal.clone() else {
        return;
    };
    let other_repos: Vec<String> = app
        .get_loaded_factory(&draft.factory_name)
        .map(|f| {
            f.repositories
                .iter()
                .map(|r| r.name.clone())
                .filter(|n| {
                    n != draft.name.trim() && Some(n.as_str()) != draft.original_name.as_deref()
                })
                .collect()
        })
        .unwrap_or_default();

    let mut browse_req = false;
    let mut save_req = false;
    let mut close_req = false;

    let resp = egui::Modal::new(Id::unique("edit_repo_modal"))
        .backdrop_color(Color32::from_black_alpha(170))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_width(560.0);
            ui.spacing_mut().item_spacing.y = 11.0;

            let title = if draft.original_name.is_some() {
                trf("Edit repository · {}", &[&draft.name])
            } else {
                trf("Add repository · {}", &[&draft.factory_name])
            };
            ui.label(
                RichText::new(title)
                    .font(theme::semibold(17.0))
                    .color(theme::text_primary()),
            );

            labeled(ui, "Local git folder", |ui| {
                ui.horizontal(|ui| {
                    styled_input(
                        ui,
                        &mut draft.local_path,
                        456.0,
                        "/Users/quentin/Developer/work/maeva/maeva-mcp",
                    );
                    if ui
                        .add(theme::ghost_button("Browse…").min_size(Vec2::new(92.0, CONTROL_H)))
                        .clicked()
                    {
                        browse_req = true;
                    }
                });
            });

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    labeled(ui, "Name", |ui| {
                        styled_input(ui, &mut draft.name, 268.0, "maeva-mcp");
                    });
                });
                ui.vertical(|ui| {
                    labeled(ui, "Owner / group", |ui| {
                        styled_input(ui, &mut draft.owner, 268.0, "maeva");
                    });
                });
            });

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    labeled(ui, "Default branch", |ui| {
                        styled_input(ui, &mut draft.default_branch, 268.0, "main");
                    });
                });
                ui.vertical(|ui| {
                    labeled(ui, "Forge (optional)", |ui| {
                        styled_input(ui, &mut draft.code_forge, 268.0, "gitlab");
                    });
                });
            });

            labeled(ui, "Default run access", |ui| {
                let idx = match draft.default_access {
                    crate::ofs::RepoAccessMode::Writable => 0,
                    _ => 1,
                };
                if let Some(i) = segment(ui, [tr("Writable"), tr("Read-only")], idx) {
                    draft.default_access = if i == 0 {
                        crate::ofs::RepoAccessMode::Writable
                    } else {
                        crate::ofs::RepoAccessMode::ReadOnly
                    };
                }
            });

            if !other_repos.is_empty() {
                labeled(ui, "Depends on", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for dep in &other_repos {
                            let mut on = draft.depends_on.contains(dep);
                            if ui.checkbox(&mut on, dep).changed() {
                                if on {
                                    if !draft.depends_on.contains(dep) {
                                        draft.depends_on.push(dep.clone());
                                    }
                                } else {
                                    draft.depends_on.retain(|d| d != dep);
                                }
                            }
                        }
                    });
                });
            }

            labeled(ui, "Description (optional)", |ui| {
                styled_input(
                    ui,
                    &mut draft.description,
                    ui.available_width(),
                    "MCP server for search & booking",
                );
            });

            divider(ui);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_save =
                        !draft.name.trim().is_empty() && !draft.local_path.trim().is_empty();
                    if ui
                        .add_enabled(can_save, theme::primary_button("Save"))
                        .clicked()
                    {
                        save_req = true;
                    }
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        close_req = true;
                    }
                });
            });
        });

    let hint = draft.local_path.clone();
    app.edit_repo_modal = Some(draft);
    if browse_req {
        app.pick_folder(
            FolderPickerTarget::EditRepoPath,
            tr("Select git repository folder"),
            &hint,
        );
    } else if save_req {
        app.save_edit_repo_modal();
    } else if close_req || resp.should_close() {
        app.edit_repo_modal = None;
    }
}

/// Aggregated right column in Versioning when "All repositories" is selected on a multi-repo project.
fn versioning_all_repos_right_column(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    factory: &Factory,
    repo_names: &[String],
) {
    let mut all_prs: Vec<(String, github::Forge, github::PullRequest)> = Vec::new();
    let mut all_issues: Vec<(String, github::Forge, github::Issue)> = Vec::new();
    let mut all_pipelines: Vec<(String, github::PipelineRun)> = Vec::new();
    let mut all_branches: Vec<(String, github::RemoteBranch)> = Vec::new();
    let mut loading_any = false;

    for rname in repo_names {
        let rk = LocalFactoryApp::github_key(&factory.name, Some(rname));
        if app.github_loading.contains(&rk) {
            loading_any = true;
        }
        if let Some(Ok(snap)) = app.github.get(&rk) {
            if let Ok(rem) = &snap.remote {
                for p in &rem.prs {
                    all_prs.push((rname.clone(), snap.forge, p.clone()));
                }
                for i in &rem.issues {
                    all_issues.push((rname.clone(), snap.forge, i.clone()));
                }
                for pipe in &rem.pipelines {
                    all_pipelines.push((rname.clone(), pipe.clone()));
                }
                for b in &rem.remote_branches {
                    all_branches.push((rname.clone(), b.clone()));
                }
            }
        }
    }

    let mut refresh_all = false;
    column_header(ui, |ui| {
        let issues_lbl = trf("Issues ({})", &[&all_issues.len()]);
        let prs_lbl = trf("MR / PR ({})", &[&all_prs.len()]);
        let pipes_lbl = trf("Pipelines ({})", &[&all_pipelines.len()]);
        let br_lbl = trf("Branches ({})", &[&all_branches.len()]);
        let idx = match app.versioning_tab {
            VersioningTab::Issues => 0,
            VersioningTab::PullRequests => 1,
            VersioningTab::Pipelines => 2,
            VersioningTab::Branches => 3,
        };
        if let Some(i) = segment_n(ui, &[&issues_lbl, &prs_lbl, &pipes_lbl, &br_lbl], idx) {
            app.versioning_tab = match i {
                0 => VersioningTab::Issues,
                1 => VersioningTab::PullRequests,
                2 => VersioningTab::Pipelines,
                _ => VersioningTab::Branches,
            };
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let lbl = if loading_any {
                tr("Loading...").to_string()
            } else {
                tr("Refresh").to_string()
            };
            if ui
                .add_enabled(
                    !loading_any,
                    icon_button("refresh-cw", &lbl, false).min_size(Vec2::new(0.0, 30.0)),
                )
                .clicked()
            {
                refresh_all = true;
            }
        });
    });

    if refresh_all {
        for rname in repo_names {
            app.refresh_github(&factory.name, Some(rname));
        }
    }

    let body_rect = Rect::from_min_max(ui.cursor().min, ui.max_rect().max);
    let mut fix_pr_req: Option<(String, github::PullRequest)> = None;
    let mut run_issue_req: Option<(String, github::Issue)> = None;

    ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
        ScrollArea::vertical()
            .id_salt("versioning_all_repos_scroll")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 14.0;

                        type RepoPr = (String, github::Forge, github::PullRequest);
                        // Group chained MRs (same head branch across >1 repositories)
                        let mut by_branch: std::collections::BTreeMap<String, Vec<RepoPr>> =
                            std::collections::BTreeMap::new();
                        for item in &all_prs {
                            by_branch
                                .entry(item.2.head.clone())
                                .or_default()
                                .push(item.clone());
                        }
                        let chains: Vec<(String, Vec<RepoPr>)> = by_branch
                            .into_iter()
                            .filter(|(_, list)| {
                                let unique: std::collections::HashSet<&str> =
                                    list.iter().map(|(r, _, _)| r.as_str()).collect();
                                unique.len() > 1
                            })
                            .collect();

                        let failing_pipes = all_pipelines
                            .iter()
                            .filter(|(_, p)| matches!(p.state.as_str(), "failure" | "failing"))
                            .count();
                        let passing_pipes = all_pipelines
                            .iter()
                            .filter(|(_, p)| matches!(p.state.as_str(), "success" | "passing"))
                            .count();

                        let kpis = [
                            (
                                "MR / PR (all repos)",
                                trf("{} open", &[&all_prs.len()]),
                                theme::text_primary(),
                                trf("{} multi-repo chain(s)", &[&chains.len()]),
                            ),
                            (
                                "CI Pipelines",
                                if failing_pipes > 0 {
                                    trf("{} failing", &[&failing_pipes])
                                } else {
                                    trf("{} passing", &[&passing_pipes])
                                },
                                if failing_pipes > 0 {
                                    theme::rose()
                                } else {
                                    theme::status_done()
                                },
                                trf("{} recent runs", &[&all_pipelines.len()]),
                            ),
                            (
                                "Multi-repo workspace",
                                trf("{} repo(s)", &[&repo_names.len()]),
                                theme::text_primary(),
                                trf("{} remote branches", &[&all_branches.len()]),
                            ),
                        ];
                        render_kpi_cards(ui, &kpis);

                        match app.versioning_tab {
                            VersioningTab::PullRequests => {
                                let merge_order = factory
                                    .topological_repo_order(repo_names)
                                    .unwrap_or_else(|_| repo_names.to_vec());
                                // Chained MRs cards
                                for (branch, mut items) in chains {
                                    items.sort_by_key(|(r, _, _)| {
                                        merge_order
                                            .iter()
                                            .position(|x| x == r)
                                            .unwrap_or(usize::MAX)
                                    });
                                    Frame::new()
                                        .fill(theme::bg_card())
                                        .stroke(Stroke::new(1.0_f32, theme::teal()))
                                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            Frame::new()
                                                .fill(theme::alpha(theme::teal(), 20))
                                                .inner_margin(Margin::symmetric(16, 10))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        icon(ui, "git-compare", 14.0, theme::teal());
                                                        ui.label(
                                                            RichText::new(trf(
                                                                "Chained MRs · {}",
                                                                &[&branch],
                                                            ))
                                                            .font(theme::semibold(13.0))
                                                            .color(theme::text_primary()),
                                                        );
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                ui.label(theme::muted(
                                                                    "Merge in dependency order (#1 → #N)",
                                                                ));
                                                            },
                                                        );
                                                    });
                                                });
                                            for (idx, (rname, forge, pr)) in
                                                items.iter().enumerate()
                                            {
                                                ui.painter().hline(
                                                    ui.max_rect().x_range(),
                                                    ui.cursor().top(),
                                                    Stroke::new(1.0_f32, theme::border_subtle()),
                                                );
                                                let prefix = if *forge == github::Forge::GitLab {
                                                    "!"
                                                } else {
                                                    "#"
                                                };
                                                Frame::new()
                                                    .inner_margin(Margin::symmetric(16, 10))
                                                    .show(ui, |ui| {
                                                        let row_w = ui.available_width();
                                                        let left_w = (row_w - 110.0).max(200.0);
                                                        ui.set_width(row_w);
                                                        ui.horizontal(|ui| {
                                                            ui.allocate_ui_with_layout(
                                                                Vec2::new(left_w, 0.0),
                                                                Layout::top_down(Align::Min),
                                                                |ui| {
                                                                    ui.set_width(left_w);
                                                                    ui.spacing_mut()
                                                                        .item_spacing
                                                                        .y = 3.0;
                                                                    ui.horizontal_wrapped(|ui| {
                                                                        let step_col = if idx == 0 {
                                                                            theme::status_done()
                                                                        } else {
                                                                            theme::amber()
                                                                        };
                                                                        theme::badge_pill(
                                                                            ui,
                                                                            &format!(
                                                                                "#{}",
                                                                                idx + 1
                                                                            ),
                                                                            step_col,
                                                                            theme::alpha(
                                                                                step_col, 28,
                                                                            ),
                                                                        );
                                                                        theme::badge_pill(
                                                                            ui,
                                                                            rname,
                                                                            theme::teal(),
                                                                            theme::bg_elevated(),
                                                                        );
                                                                        ui.label(
                                                                            RichText::new(format!(
                                                                                "{prefix}{}",
                                                                                pr.number
                                                                            ))
                                                                            .font(FontId::monospace(
                                                                                11.5,
                                                                            ))
                                                                            .color(
                                                                                theme::text_muted(),
                                                                            ),
                                                                        );
                                                                        ui.label(
                                                                            RichText::new(truncate(
                                                                                &pr.title, 54,
                                                                            ))
                                                                            .font(theme::semibold(
                                                                                12.5,
                                                                            ))
                                                                            .color(
                                                                                theme::text_primary(
                                                                                ),
                                                                            ),
                                                                        );
                                                                    });
                                                                    ui.add(
                                                                        egui::Label::new(
                                                                            theme::muted(&format!(
                                                                                "{} → {} · @{}",
                                                                                pr.head,
                                                                                pr.target,
                                                                                pr.author
                                                                            )),
                                                                        )
                                                                        .truncate(),
                                                                    );
                                                                },
                                                            );
                                                            ui.with_layout(
                                                                Layout::right_to_left(
                                                                    Align::Center,
                                                                ),
                                                                |ui| {
                                                                    if ui
                                                                        .add(
                                                                            icon_button(
                                                                                "arrow-up-right",
                                                                                "Open",
                                                                                false,
                                                                            )
                                                                            .min_size(Vec2::new(
                                                                                0.0, 28.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        open_url(&pr.url);
                                                                    }
                                                                },
                                                            );
                                                        });
                                                    });
                                            }
                                        });
                                }

                                // All open MRs/PRs across repos
                                Frame::new()
                                    .fill(theme::bg_card())
                                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        Frame::new()
                                            .inner_margin(Margin::symmetric(16, 10))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(trf(
                                                        "Open MR / PR across all repositories ({})",
                                                        &[&all_prs.len()],
                                                    ))
                                                    .font(theme::semibold(13.0))
                                                    .color(theme::text_primary()),
                                                );
                                            });
                                        if all_prs.is_empty() {
                                            Frame::new()
                                                .inner_margin(Margin::same(16))
                                                .show(ui, |ui| {
                                                    ui.label(theme::caption(
                                                        "No open merge or pull request.",
                                                    ));
                                                });
                                        }
                                        for (rname, forge, pr) in &all_prs {
                                            ui.painter().hline(
                                                ui.max_rect().x_range(),
                                                ui.cursor().top(),
                                                Stroke::new(1.0_f32, theme::border_subtle()),
                                            );
                                            let prefix = if *forge == github::Forge::GitLab {
                                                "!"
                                            } else {
                                                "#"
                                            };
                                            Frame::new()
                                                .inner_margin(Margin::symmetric(16, 10))
                                                .show(ui, |ui| {
                                                    let row_w = ui.available_width();
                                                    let right_w = if pr.checks == "failing" {
                                                        230.0_f32
                                                    } else {
                                                        110.0_f32
                                                    };
                                                    let left_w = (row_w - right_w - 12.0).max(200.0);
                                                    ui.set_width(row_w);
                                                    ui.horizontal(|ui| {
                                                        ui.allocate_ui_with_layout(
                                                            Vec2::new(left_w, 0.0),
                                                            Layout::top_down(Align::Min),
                                                            |ui| {
                                                                ui.set_width(left_w);
                                                                ui.spacing_mut().item_spacing.y =
                                                                    3.0;
                                                                ui.horizontal_wrapped(|ui| {
                                                                    theme::badge_pill(
                                                                        ui,
                                                                        rname,
                                                                        theme::text_secondary(),
                                                                        theme::bg_elevated(),
                                                                    );
                                                                    ui.label(
                                                                        RichText::new(format!(
                                                                            "{prefix}{}",
                                                                            pr.number
                                                                        ))
                                                                        .font(FontId::monospace(
                                                                            11.5,
                                                                        ))
                                                                        .color(theme::text_muted()),
                                                                    );
                                                                    ui.label(
                                                                        RichText::new(truncate(
                                                                            &pr.title, 56,
                                                                        ))
                                                                        .font(theme::semibold(12.5))
                                                                        .color(
                                                                            theme::text_primary(),
                                                                        ),
                                                                    );
                                                                });
                                                                ui.add(
                                                                    egui::Label::new(theme::muted(
                                                                        &format!(
                                                                            "{} → {} · @{} · {}",
                                                                            pr.head,
                                                                            pr.target,
                                                                            pr.author,
                                                                            theme::time_ago(
                                                                                &pr.updated_at
                                                                            )
                                                                        ),
                                                                    ))
                                                                    .truncate(),
                                                                );
                                                            },
                                                        );
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                if ui
                                                                    .add(
                                                                        icon_button(
                                                                            "arrow-up-right",
                                                                            "Open",
                                                                            false,
                                                                        )
                                                                        .min_size(Vec2::new(
                                                                            0.0, 28.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    open_url(&pr.url);
                                                                }
                                                                if pr.checks == "failing"
                                                                    && ui
                                                                        .add(
                                                                            theme::tinted_button(
                                                                                "Fix with run",
                                                                                theme::rose(),
                                                                            )
                                                                            .min_size(Vec2::new(
                                                                                0.0, 28.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                {
                                                                    fix_pr_req = Some((
                                                                        rname.clone(),
                                                                        pr.clone(),
                                                                    ));
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    });
                            }
                            VersioningTab::Issues => {
                                Frame::new()
                                    .fill(theme::bg_card())
                                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        Frame::new()
                                            .inner_margin(Margin::symmetric(16, 10))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(tr("Open issues (all repos)"))
                                                        .font(theme::semibold(13.0))
                                                        .color(theme::text_primary()),
                                                );
                                            });
                                        if all_issues.is_empty() {
                                            Frame::new()
                                                .inner_margin(Margin::same(16))
                                                .show(ui, |ui| {
                                                    ui.label(theme::caption("No open issue."));
                                                });
                                        }
                                        for (rname, _, issue) in &all_issues {
                                            ui.painter().hline(
                                                ui.max_rect().x_range(),
                                                ui.cursor().top(),
                                                Stroke::new(1.0_f32, theme::border_subtle()),
                                            );
                                            Frame::new()
                                                .inner_margin(Margin::symmetric(16, 10))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        theme::badge_pill(
                                                            ui,
                                                            rname,
                                                            theme::teal(),
                                                            theme::bg_elevated(),
                                                        );
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "#{} {}",
                                                                issue.number,
                                                                truncate(&issue.title, 56)
                                                            ))
                                                            .font(theme::semibold(12.5))
                                                            .color(theme::text_primary()),
                                                        );
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                if ui
                                                                    .add(
                                                                        icon_button(
                                                                            "play", "Run + MR",
                                                                            false,
                                                                        )
                                                                        .min_size(Vec2::new(
                                                                            0.0, 28.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    run_issue_req = Some((
                                                                        rname.clone(),
                                                                        issue.clone(),
                                                                    ));
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    });
                            }
                            VersioningTab::Pipelines => {
                                Frame::new()
                                    .fill(theme::bg_card())
                                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        Frame::new()
                                            .inner_margin(Margin::symmetric(16, 10))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(tr(
                                                        "Recent CI pipelines (all repos)",
                                                    ))
                                                    .font(theme::semibold(13.0))
                                                    .color(theme::text_primary()),
                                                );
                                            });
                                        for (rname, p) in all_pipelines.iter().take(25) {
                                            ui.painter().hline(
                                                ui.max_rect().x_range(),
                                                ui.cursor().top(),
                                                Stroke::new(1.0_f32, theme::border_subtle()),
                                            );
                                            let col = ci_color(&p.state);
                                            Frame::new()
                                                .inner_margin(Margin::symmetric(16, 9))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        theme::badge_pill(
                                                            ui,
                                                            rname,
                                                            theme::text_secondary(),
                                                            theme::bg_elevated(),
                                                        );
                                                        ui.label(
                                                            RichText::new(format_pipeline_ref(
                                                                &p.ref_name,
                                                            ))
                                                            .font(FontId::monospace(12.0))
                                                            .color(theme::text_primary()),
                                                        );
                                                        theme::badge_pill(
                                                            ui,
                                                            tr(&p.state),
                                                            col,
                                                            theme::alpha(col, 26),
                                                        );
                                                        ui.label(theme::muted(&theme::time_ago(
                                                            &p.updated_at,
                                                        )));
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                if !p.url.is_empty()
                                                                    && ui
                                                                        .add(
                                                                            icon_button(
                                                                                "arrow-up-right",
                                                                                "Open",
                                                                                false,
                                                                            )
                                                                            .min_size(Vec2::new(
                                                                                0.0, 26.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                {
                                                                    open_url(&p.url);
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    });
                            }
                            VersioningTab::Branches => {
                                Frame::new()
                                    .fill(theme::bg_card())
                                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        Frame::new()
                                            .inner_margin(Margin::symmetric(16, 10))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(tr(
                                                        "Remote branches (all repos)",
                                                    ))
                                                    .font(theme::semibold(13.0))
                                                    .color(theme::text_primary()),
                                                );
                                            });
                                        for (rname, rb) in &all_branches {
                                            ui.painter().hline(
                                                ui.max_rect().x_range(),
                                                ui.cursor().top(),
                                                Stroke::new(1.0_f32, theme::border_subtle()),
                                            );
                                            Frame::new()
                                                .inner_margin(Margin::symmetric(16, 9))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.horizontal(|ui| {
                                                        theme::badge_pill(
                                                            ui,
                                                            rname,
                                                            theme::teal(),
                                                            theme::bg_elevated(),
                                                        );
                                                        ui.label(
                                                            RichText::new(&rb.name)
                                                                .font(FontId::monospace(12.0))
                                                                .color(theme::text_primary()),
                                                        );
                                                        if rb.is_default {
                                                            theme::badge_pill(
                                                                ui,
                                                                "default",
                                                                theme::status_done(),
                                                                theme::alpha(
                                                                    theme::status_done(),
                                                                    24,
                                                                ),
                                                            );
                                                        }
                                                        if rb.merged {
                                                            theme::badge_pill(
                                                                ui,
                                                                "merged",
                                                                theme::teal(),
                                                                theme::alpha(theme::teal(), 24),
                                                            );
                                                        }
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                if !rb.url.is_empty()
                                                                    && ui
                                                                        .add(
                                                                            icon_button(
                                                                                "arrow-up-right",
                                                                                "Open",
                                                                                false,
                                                                            )
                                                                            .min_size(Vec2::new(
                                                                                0.0, 26.0,
                                                                            )),
                                                                        )
                                                                        .clicked()
                                                                {
                                                                    open_url(&rb.url);
                                                                }
                                                            },
                                                        );
                                                    });
                                                });
                                        }
                                    });
                            }
                        }
                    });
            });
    });

    if let Some((rname, pr)) = fix_pr_req {
        app.open_new_run_for_pr_fix(&factory.name, Some(&rname), &pr);
    }
    if let Some((rname, issue)) = run_issue_req {
        app.open_new_run_from_issue(&factory.name, Some(&rname), &issue);
    }
}

/// Run Hub PR & Changes tab for multi-repository workspaces: shows the topological dependency
/// strip, global Push & Create Chained MRs CTA, changed files, auto-generated MR body, and diff.
fn render_multi_repo_run_pr(
    ui: &mut Ui,
    app: &mut LocalFactoryApp,
    run: &RunRecord,
    manifest: &runner::RunWorkspaceManifest,
) {
    let diffs: Vec<runner::WorkspaceRepoDiff> = manifest
        .repos
        .iter()
        .map(|r| runner::inspect_workspace_repo_diff(r, None))
        .collect();
    let modified_writable_count = manifest
        .repos
        .iter()
        .zip(&diffs)
        .filter(|(r, d)| r.access == crate::ofs::RepoAccessMode::Writable && d.has_changes())
        .count();

    let default_sel = manifest
        .repos
        .iter()
        .rev()
        .find(|r| r.access == crate::ofs::RepoAccessMode::Writable)
        .or_else(|| manifest.repos.first())
        .map(|r| r.name.clone())
        .unwrap_or_default();
    let active_repo_name = app
        .run_hub_selected_repo
        .get(&run.id)
        .filter(|n| manifest.repos.iter().any(|r| &r.name == *n))
        .cloned()
        .unwrap_or(default_sel);

    let mut trigger_all = false;
    let mut push_single: Option<(PathBuf, String)> = None;
    let mut cleanup_all = false;

    // 1. Topological dependency strip
    Frame::new()
        .fill(theme::bg_card())
        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for (idx, (entry, diff)) in manifest.repos.iter().zip(&diffs).enumerate() {
                        let is_sel = entry.name == active_repo_name;
                        let is_ro = entry.access != crate::ofs::RepoAccessMode::Writable;
                        let border_col = if is_sel {
                            theme::teal()
                        } else if diff.has_changes() {
                            theme::border_control()
                        } else {
                            theme::border_subtle()
                        };
                        let resp = Frame::new()
                            .fill(if is_sel {
                                theme::bg_elevated()
                            } else {
                                theme::bg_base()
                            })
                            .stroke(Stroke::new(1.0_f32, border_col))
                            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("#{}", idx + 1))
                                                .font(FontId::monospace(10.5))
                                                .color(if is_sel {
                                                    theme::teal()
                                                } else {
                                                    theme::text_muted()
                                                }),
                                        );
                                        ui.label(
                                            RichText::new(&entry.name)
                                                .font(FontId::monospace(12.0))
                                                .color(if is_ro {
                                                    theme::text_secondary()
                                                } else {
                                                    theme::text_primary()
                                                }),
                                        );
                                        if is_ro {
                                            theme::badge_pill(
                                                ui,
                                                tr("Read-only"),
                                                theme::text_muted(),
                                                theme::bg_elevated(),
                                            );
                                        } else if let Some(num) = entry.pr_number {
                                            let pfx = if entry
                                                .pr_url
                                                .as_deref()
                                                .is_some_and(|u| u.contains("merge_requests"))
                                            {
                                                "MR !"
                                            } else {
                                                "PR #"
                                            };
                                            theme::badge_pill(
                                                ui,
                                                &format!("{pfx}{num}"),
                                                theme::status_done(),
                                                theme::alpha(theme::status_done(), 26),
                                            );
                                        }
                                    });
                                    let sub = if is_ro {
                                        tr("unchanged · skipped").to_string()
                                    } else if diff.has_changes() {
                                        trf(
                                            "{} file(s) · +{} -{}",
                                            &[
                                                &diff.files.len(),
                                                &diff.total_added,
                                                &diff.total_deleted,
                                            ],
                                        )
                                    } else {
                                        tr("no diff").to_string()
                                    };
                                    ui.label(
                                        RichText::new(sub)
                                            .font(FontId::monospace(10.5))
                                            .color(theme::text_muted()),
                                    );
                                });
                            })
                            .response
                            .interact(Sense::click())
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            app.run_hub_selected_repo
                                .insert(run.id.clone(), entry.name.clone());
                        }
                        if idx + 1 < manifest.repos.len() {
                            icon(ui, "arrow-right", 13.0, theme::text_muted());
                        }
                    }
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let busy = app.multi_repo_finish_busy.contains(&run.id);
                    let cta = if busy {
                        tr("Pushing...").to_string()
                    } else {
                        trf(
                            "Push all & create chained MRs ({})",
                            &[&modified_writable_count],
                        )
                    };
                    if ui
                        .add_enabled(
                            !busy && modified_writable_count > 0,
                            icon_button("git-compare", &cta, true).min_size(Vec2::new(0.0, 32.0)),
                        )
                        .clicked()
                    {
                        trigger_all = true;
                    }
                });
            });
        });

    ui.add_space(10.0);

    // 2. Active repo detail + split diff
    if let Some((entry, summary_diff)) = manifest
        .repos
        .iter()
        .zip(&diffs)
        .find(|(r, _)| r.name == active_repo_name)
    {
        let file_key = format!("{}:{}", run.id, entry.name);
        let selected_file = app
            .run_hub_selected_file
            .get(&file_key)
            .filter(|f| summary_diff.files.iter().any(|sf| &sf.path == *f))
            .cloned()
            .or_else(|| summary_diff.files.first().map(|f| f.path.clone()));
        let active_diff = runner::inspect_workspace_repo_diff(entry, selected_file.as_deref());
        let body_preview = runner::chained_pr_body(manifest, entry, &run.task);

        // Selected repo action bar
        Frame::new()
            .fill(theme::bg_card())
            .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
            .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
            .inner_margin(Margin::symmetric(16, 10))
            .show(ui, |ui| {
                let row_w = ui.available_width();
                let right_w = 340.0_f32;
                let left_w = (row_w - right_w - 14.0).max(200.0);
                ui.set_width(row_w);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(left_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(left_w);
                            ui.spacing_mut().item_spacing.y = 3.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(&entry.name)
                                        .font(FontId::monospace(13.0))
                                        .color(theme::text_primary()),
                                );
                                for dep_name in &entry.depends_on {
                                    if let Some(dep) =
                                        manifest.repos.iter().find(|r| r.name == *dep_name)
                                    {
                                        let lbl = match dep.pr_number {
                                            Some(n) => format!("Depends on {dep_name}!{n}"),
                                            None => format!("Depends on {dep_name}"),
                                        };
                                        theme::badge_pill(
                                            ui,
                                            &lbl,
                                            theme::amber(),
                                            theme::alpha(theme::amber(), 24),
                                        );
                                    }
                                }
                            });
                            let br_lbl = if entry.branch.is_empty() {
                                format!("HEAD (detached · base: {})", entry.base_ref)
                            } else {
                                format!("{} → {}", entry.branch, entry.base_ref)
                            };
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&br_lbl)
                                        .font(FontId::monospace(11.0))
                                        .color(theme::text_secondary()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(br_lbl);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                theme::tinted_button("Clean up workspace", theme::rose())
                                    .min_size(Vec2::new(0.0, 28.0)),
                            )
                            .clicked()
                        {
                            cleanup_all = true;
                        }
                        if let Some(url) = &entry.pr_url {
                            if ui
                                .add(
                                    icon_button("arrow-up-right", "Open MR/PR", false)
                                        .min_size(Vec2::new(0.0, 28.0)),
                                )
                                .clicked()
                            {
                                open_url(url);
                            }
                        }
                        if entry.access == crate::ofs::RepoAccessMode::Writable
                            && summary_diff.has_changes()
                            && ui
                                .add(theme::ghost_button("Push").min_size(Vec2::new(0.0, 28.0)))
                                .clicked()
                        {
                            push_single = Some((entry.worktree_path.clone(), entry.branch.clone()));
                        }
                    });
                });
            });

        ui.add_space(10.0);

        // Split: Files + Auto MR body on left, Unified diff on right
        let avail_w = ui.available_width();
        let left_w = 270.0_f32.min(avail_w * 0.34);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.allocate_ui_with_layout(
                Vec2::new(left_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    Frame::new()
                        .fill(theme::bg_card())
                        .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                        .show(ui, |ui| {
                            ui.set_width(left_w);
                            Frame::new()
                                .inner_margin(Margin::symmetric(12, 9))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(trf(
                                                "Changed files ({})",
                                                &[&summary_diff.files.len()],
                                            ))
                                            .font(theme::semibold(12.0))
                                            .color(theme::text_primary()),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "+{} -{}",
                                                        summary_diff.total_added,
                                                        summary_diff.total_deleted
                                                    ))
                                                    .font(FontId::monospace(10.5))
                                                    .color(theme::status_done()),
                                                );
                                            },
                                        );
                                    });
                                });
                            ui.painter().hline(
                                ui.max_rect().x_range(),
                                ui.cursor().top(),
                                Stroke::new(1.0_f32, theme::border_subtle()),
                            );
                            Frame::new().inner_margin(Margin::same(6)).show(ui, |ui| {
                                if summary_diff.files.is_empty() {
                                    ui.label(theme::caption("No file modified."));
                                }
                                for f in &summary_diff.files {
                                    let on = selected_file.as_deref() == Some(f.path.as_str());
                                    let resp = Frame::new()
                                        .fill(if on {
                                            theme::bg_elevated()
                                        } else {
                                            Color32::TRANSPARENT
                                        })
                                        .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                        .inner_margin(Margin::symmetric(8, 5))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(truncate(&f.path, 24))
                                                        .font(FontId::monospace(11.0))
                                                        .color(if on {
                                                            theme::text_primary()
                                                        } else {
                                                            theme::text_secondary()
                                                        }),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "+{} -{}",
                                                                f.added, f.deleted
                                                            ))
                                                            .font(FontId::monospace(10.0))
                                                            .color(theme::status_done()),
                                                        );
                                                    },
                                                );
                                            });
                                        })
                                        .response
                                        .interact(Sense::click())
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if resp.clicked() {
                                        app.run_hub_selected_file
                                            .insert(file_key.clone(), f.path.clone());
                                    }
                                }
                            });
                            ui.painter().hline(
                                ui.max_rect().x_range(),
                                ui.cursor().top(),
                                Stroke::new(1.0_f32, theme::border_subtle()),
                            );
                            Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                section_label(ui, "Auto-generated MR body");
                                Frame::new()
                                    .fill(theme::bg_terminal())
                                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_CONTROL))
                                    .inner_margin(Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&body_preview)
                                                    .font(FontId::monospace(10.5))
                                                    .color(theme::text_secondary()),
                                            )
                                            .wrap(),
                                        );
                                    });
                            });
                        });
                },
            );

            ui.vertical(|ui| {
                Frame::new()
                    .fill(theme::bg_terminal())
                    .stroke(Stroke::new(1.0_f32, theme::border_subtle()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        Frame::new()
                            .fill(theme::bg_card())
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(
                                        selected_file.as_deref().unwrap_or(tr("Unified diff")),
                                    )
                                    .font(FontId::monospace(11.5))
                                    .color(theme::text_primary()),
                                );
                            });
                        ui.painter().hline(
                            ui.max_rect().x_range(),
                            ui.cursor().top(),
                            Stroke::new(1.0_f32, theme::border_subtle()),
                        );
                        ScrollArea::both()
                            .id_salt(("multi_repo_diff", &run.id, &entry.name))
                            .max_height(380.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                                    if active_diff.unified_diff.trim().is_empty() {
                                        ui.label(theme::caption("No diff to display."));
                                    } else {
                                        for line in active_diff.unified_diff.lines().take(250) {
                                            let fg = diff_line_color(line);
                                            let bg = if line.starts_with('+')
                                                && !line.starts_with("+++")
                                            {
                                                Some(theme::alpha(theme::emerald(), 24))
                                            } else if line.starts_with('-')
                                                && !line.starts_with("---")
                                            {
                                                Some(theme::alpha(theme::rose(), 24))
                                            } else {
                                                None
                                            };
                                            Frame::new()
                                                .fill(bg.unwrap_or(Color32::TRANSPARENT))
                                                .inner_margin(Margin::symmetric(6, 1))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(line)
                                                            .font(FontId::monospace(11.0))
                                                            .color(fg),
                                                    );
                                                });
                                        }
                                    }
                                });
                            });
                    });
            });
        });
    }

    if trigger_all {
        app.trigger_multi_repo_finish(
            run.id.clone(),
            manifest.workspace_dir.clone(),
            run.task.clone(),
            true,
            true,
        );
    }
    if let Some((wt, br)) = push_single {
        app.push_local_branch(run.factory_name.clone(), None, wt, br);
    }
    if cleanup_all {
        match runner::remove_multi_repo_workspace(manifest) {
            Ok(()) => app.set_status(tr("Removed multi-repo workspace"), false),
            Err(e) => app.set_status(e.to_string(), true),
        }
    }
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
        "square-terminal" => egui::include_image!("../../assets/icons/lucide/square-terminal.svg"),
        "shield-check" => egui::include_image!("../../assets/icons/lucide/shield-check.svg"),
        "workflow" => egui::include_image!("../../assets/icons/lucide/workflow.svg"),
        "bot" => egui::include_image!("../../assets/icons/lucide/bot.svg"),
        "pencil" => egui::include_image!("../../assets/icons/lucide/pencil.svg"),
        "arrow-right" => egui::include_image!("../../assets/icons/lucide/arrow-right.svg"),
        "rotate-ccw" => egui::include_image!("../../assets/icons/lucide/rotate-ccw.svg"),
        "arrow-up-right" => egui::include_image!("../../assets/icons/lucide/arrow-up-right.svg"),
        "git-compare" => egui::include_image!("../../assets/icons/lucide/git-compare.svg"),
        "git-branch" => egui::include_image!("../../assets/icons/lucide/git-branch.svg"),
        "calendar-clock" => egui::include_image!("../../assets/icons/lucide/calendar-clock.svg"),
        "chevron-left" => egui::include_image!("../../assets/icons/lucide/chevron-left.svg"),
        "panel-left-close" => {
            egui::include_image!("../../assets/icons/lucide/panel-left-close.svg")
        }
        "panel-left-open" => egui::include_image!("../../assets/icons/lucide/panel-left-open.svg"),
        "archive" => egui::include_image!("../../assets/icons/lucide/archive.svg"),
        "ellipsis" => egui::include_image!("../../assets/icons/lucide/ellipsis.svg"),
        "folder-open" => egui::include_image!("../../assets/icons/lucide/folder-open.svg"),
        "file-text" => egui::include_image!("../../assets/icons/lucide/file-text.svg"),
        "x" => egui::include_image!("../../assets/icons/lucide/x.svg"),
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

/// Lucide chevron in place of egui's filled triangle on every combo box.
fn combo_chevron(ui: &Ui, rect: Rect, _visuals: &egui::style::WidgetVisuals, _open: bool) {
    paint_icon(
        ui,
        "chevron-down",
        Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
        theme::text_muted(),
    );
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
            let img = egui_extras::image::load_svg_bytes(&bytes, &Default::default()).unwrap();
            assert!(
                img.pixels().iter().any(|p| p.a() > 0),
                "{name} renders blank"
            );
        }
    }

    #[test]
    fn mean_handles_empty() {
        assert_eq!(mean(&[]), None);
        assert_eq!(mean(&[0.5, 1.0]), Some(0.75));
    }

    #[test]
    fn segment_lays_out_horizontally_in_vertical_and_rtl_layouts() {
        let ctx = egui::Context::default();
        let mut vertical_rect = Rect::NOTHING;
        let mut rtl_rect = Rect::NOTHING;
        let mut panel_right = 0.0_f32;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    panel_right = ui.max_rect().right();
                    let r = ui.scope(|ui| {
                        segment(ui, ["Actives (0)", "Historique (0)"], 1);
                    });
                    vertical_rect = r.response.rect;

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let r = ui.scope(|ui| {
                            segment(ui, ["Structure", "Suivre un run (0)"], 0);
                        });
                        rtl_rect = r.response.rect;
                    });
                });
            },
        );
        out.textures_delta.clear();
        assert!(
            (vertical_rect.height() - 34.0).abs() <= 1.5,
            "vertical parent must render segment as single horizontal row, got {vertical_rect:?}"
        );
        assert!(
            vertical_rect.width() > 140.0 && vertical_rect.width() < 260.0,
            "vertical parent segment must hug both labels horizontally, got {vertical_rect:?}"
        );
        assert!(
            (rtl_rect.height() - 34.0).abs() <= 1.5,
            "RTL parent must render segment as single horizontal row, got {rtl_rect:?}"
        );
        assert!(
            rtl_rect.width() > 140.0 && rtl_rect.width() < 320.0,
            "RTL parent segment must hug both labels horizontally, got {rtl_rect:?}"
        );
        assert!(
            (rtl_rect.right() - panel_right).abs() <= 2.0,
            "RTL parent segment must stay right-aligned near {panel_right}, got {rtl_rect:?}"
        );
    }

    #[test]
    fn plan_zoom_bar_lays_out_as_single_horizontal_row_inside_area() {
        let ctx = egui::Context::default();
        let mut bar_rect = Rect::NOTHING;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 400.0))),
                ..Default::default()
            },
            |ui| {
                let area = egui::Area::new(Id::unique("test_plan_zoom_bar"))
                    .fixed_pos(Pos2::new(16.0, 340.0))
                    .show(ui.ctx(), |ui| {
                        plan_zoom_bar(ui, 1.0);
                    });
                bar_rect = area.response.rect;
            },
        );
        out.textures_delta.clear();
        assert!(
            (bar_rect.height() - 30.0).abs() <= 2.0,
            "plan zoom bar inside Area must be a single ~30px horizontal row, got {bar_rect:?}"
        );
        assert!(
            bar_rect.width() > 150.0 && bar_rect.width() < 280.0,
            "plan zoom bar must lay controls out side-by-side, got {bar_rect:?}"
        );
    }

    #[test]
    fn project_menu_icons_are_embedded_and_parse() {
        for name in ["archive", "ellipsis", "folder-open", "file-text"] {
            let egui::ImageSource::Bytes { bytes, .. } = icon_source(name) else {
                panic!("no embedded icon for {name}");
            };
            let img = egui_extras::image::load_svg_bytes(&bytes, &Default::default()).unwrap();
            assert!(
                img.pixels().iter().any(|p| p.a() > 0),
                "{name} renders blank"
            );
        }
    }

    #[test]
    fn sharp_modal_frame_uses_control_radius() {
        let frame = sharp_modal_frame();
        assert_eq!(
            frame.corner_radius,
            CornerRadius::same(theme::RADIUS_CONTROL)
        );
    }

    #[test]
    fn active_sessions_and_history_partition_live_and_ended_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = LocalFactoryApp::new_for_test(crate::ui::AppLaunchConfig {
            initial_factory: None,
            data_dir: tmp.path().to_path_buf(),
            socket_path: tmp.path().join("sock"),
            runtime_dir: tmp.path().to_path_buf(),
        });
        let mk_run = |id: &str, factory: &str, status: &str, started_at: &str| RunRecord {
            id: id.to_string(),
            factory_id: "f1".to_string(),
            factory_name: factory.to_string(),
            task: "task".to_string(),
            mode: "headless".to_string(),
            session_id: String::new(),
            worktree: None,
            branch: None,
            status: status.to_string(),
            current_stage: None,
            transcript_path: None,
            last_activity: None,
            started_at: started_at.to_string(),
            ended_at: None,
            cost_usd: 0.0,
            tokens_in: 0,
            tokens_out: 0,
            blueprint: None,
            repository: None,
            base_sha: None,
            profile: None,
        };
        app.runs = vec![
            mk_run("r_old_live", "alpha", "running", "2026-12-14T08:00:00Z"),
            mk_run("r_new_live", "beta", "blocked", "2026-12-14T09:00:00Z"),
            mk_run("r_done_a", "alpha", "done", "2026-12-14T07:00:00Z"),
            mk_run("r_failed_b", "beta", "failed", "2026-12-14T08:30:00Z"),
        ];

        assert_eq!(active_session_ids(&app), vec!["r_new_live", "r_old_live"]);

        let all_hist: Vec<String> = history_runs(&app).into_iter().map(|r| r.id).collect();
        assert_eq!(all_hist, vec!["r_failed_b", "r_done_a"]);

        app.selected_factory_name = Some("alpha".to_string());
        let alpha_hist: Vec<String> = history_runs(&app).into_iter().map(|r| r.id).collect();
        assert_eq!(alpha_hist, vec!["r_done_a"]);
    }

    #[test]
    fn archive_confirmation_requires_matching_name_and_archives_factory() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = LocalFactoryApp::new_for_test(crate::ui::AppLaunchConfig {
            initial_factory: None,
            data_dir: tmp.path().to_path_buf(),
            socket_path: tmp.path().join("sock"),
            runtime_dir: tmp.path().to_path_buf(),
        });
        let db = crate::db::Database::open(&app.db_path()).unwrap();
        db.upsert_factory("qfactory", "/tmp/qfactory", None)
            .unwrap();
        app.refresh_from_db();
        assert_eq!(app.factories.len(), 1);

        app.open_archive_factory("qfactory");
        assert_eq!(app.archive_confirm_factory.as_deref(), Some("qfactory"));
        assert!(app.archive_confirm_input.is_empty());

        app.archive_factory("qfactory");
        assert!(app.archive_confirm_factory.is_none());
        assert!(app.archive_confirm_input.is_empty());
        assert!(app.factories.is_empty());
    }

    #[test]
    fn latest_bench_by_task_keeps_newest_run_and_computes_delta() {
        let mk = |id: i64, factory_ref: &str, score: f64| BenchResultRecord {
            id,
            factory_name: "lamy".to_string(),
            suite: "sql-refacto".to_string(),
            task: "billing-repo".to_string(),
            factory_ref: factory_ref.to_string(),
            run_id: format!("r{id}"),
            status: "done".to_string(),
            score,
            max: 1.0,
            cost_usd: 0.10,
            scorers_json: "[]".to_string(),
            at: "2026-12-14T10:00:00Z".to_string(),
        };
        let rows = vec![
            mk(1, "main", 0.50),
            mk(2, "main", 0.72),
            mk(3, "improve/12-14", 0.92),
        ];
        let refs: Vec<&BenchResultRecord> = rows.iter().collect();
        let latest_main = latest_bench_by_task(&refs, "main");
        assert_eq!(latest_main["billing-repo"].id, 2);
        assert!((latest_main["billing-repo"].score - 0.72).abs() < 1e-6);

        let (delta, at) = suite_sidebar_summary(&rows, "lamy", "sql-refacto");
        assert!(at.is_some());
        assert!((delta.unwrap() - 20.0).abs() < 1e-4);
    }

    #[test]
    fn kpi_cards_stack_vertically_and_fit_within_row() {
        let ctx = egui::Context::default();
        let mut rects = Vec::new();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(760.0, 400.0))),
            ..Default::default()
        };
        let mut avail_w = 0.0;
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.set_max_width(720.0);
                avail_w = ui.available_width();
                rects = render_kpi_cards(
                    ui,
                    &[
                        (
                            "Pull requests",
                            "0 open".into(),
                            theme::text_primary(),
                            "0 ready · 0 draft".into(),
                        ),
                        (
                            "CI Checks",
                            "0 passing".into(),
                            theme::status_done(),
                            "0 passing · 0 pending · 0 failing".into(),
                        ),
                        (
                            "Local Git & worktrees",
                            "0 branch(es)".into(),
                            theme::text_primary(),
                            "0 worktree(s) · 0 unpushed".into(),
                        ),
                    ],
                );
            });
        });
        out.textures_delta.clear();

        assert_eq!(rects.len(), 3);
        // All 3 cards align along the exact same top edge and share the same height.
        assert!((rects[0].top() - rects[1].top()).abs() < 0.5, "{rects:?}");
        assert!((rects[1].top() - rects[2].top()).abs() < 0.5, "{rects:?}");
        assert!(
            (rects[0].height() - rects[1].height()).abs() < 0.5,
            "{rects:?}"
        );
        assert!(
            (rects[1].height() - rects[2].height()).abs() < 0.5,
            "{rects:?}"
        );
        // Cards are laid out left-to-right and fit cleanly inside the available row width.
        assert!(rects[0].right() < rects[1].left(), "{rects:?}");
        assert!(rects[1].right() < rects[2].left(), "{rects:?}");
        assert!(
            rects[2].right() - rects[0].left() <= avail_w + 1.0,
            "total width {} exceeded avail_w {avail_w}: {rects:?}",
            rects[2].right() - rects[0].left()
        );
        // Vertical stacking of 3 labels produces a card taller than a single line (>= 70px).
        assert!(
            rects[0].height() >= 70.0,
            "height was {}: {rects:?}",
            rects[0].height()
        );
    }

    #[test]
    fn repo_dag_depth_and_graph_node_stack_vertically_inside_horizontal_wrapped() {
        let mk_repo = |name: &str, deps: &[&str]| {
            let mut extensions = crate::ofs::Extensions::new();
            if !deps.is_empty() {
                extensions.insert(
                    "x-depends-on".to_string(),
                    serde_yaml::Value::Sequence(
                        deps.iter()
                            .map(|d| serde_yaml::Value::String((*d).to_string()))
                            .collect(),
                    ),
                );
            }
            crate::ofs::RepositoryConfig {
                name: name.to_string(),
                owner: "maeva".to_string(),
                code_forge: Some("gitlab".to_string()),
                deferred: false,
                extensions,
            }
        };
        let factory = crate::ofs::Factory {
            root: std::path::PathBuf::from("/tmp/maeva"),
            schema_version: "0.1".to_string(),
            name: "maeva".to_string(),
            description: None,
            code_forges: vec!["gitlab".into()],
            repositories: vec![
                mk_repo("ai-assistant", &[]),
                mk_repo("pms-api", &[]),
                mk_repo("pms-front-admin", &["pms-sdk-php", "pms-ui"]),
                mk_repo("pms-sdk-php", &[]),
                mk_repo("pms-ui", &[]),
            ],
            secrets: vec![],
            mcp_servers: std::collections::BTreeMap::new(),
            network_policy: None,
            cloud_providers: None,
            integrations: vec![],
            worker_defaults: None,
            scorer_defaults: None,
            blueprint: None,
            blueprints: std::collections::BTreeMap::new(),
            automations: std::collections::BTreeMap::new(),
            runners: std::collections::BTreeMap::new(),
            webhooks: std::collections::BTreeMap::new(),
            workers: std::collections::BTreeMap::new(),
            skills: std::collections::BTreeMap::new(),
            scorers: std::collections::BTreeMap::new(),
            benchmarks: std::collections::BTreeMap::new(),
            targets: None,
            extensions: crate::ofs::Extensions::new(),
        };

        let mut memo = std::collections::HashMap::new();
        let mut visiting = std::collections::HashSet::new();
        assert_eq!(
            repo_dag_depth(&factory, "pms-front-admin", &mut visiting, &mut memo),
            1
        );
        assert_eq!(
            repo_dag_depth(&factory, "pms-sdk-php", &mut visiting, &mut memo),
            0
        );
        assert_eq!(
            repo_dag_depth(&factory, "ai-assistant", &mut visiting, &mut memo),
            0
        );

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 400.0))),
            ..Default::default()
        };
        let mut card_rect = Rect::NOTHING;
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    card_rect = ui
                        .scope(|ui| {
                            render_repo_graph_node(ui, &factory, "pms-front-admin", Some(3), 240.0);
                        })
                        .response
                        .rect;
                });
            });
        });
        out.textures_delta.clear();

        // Card must stay bounded to ~card_w + padding and stack its 3 rows vertically (>= 60px).
        assert!(
            card_rect.width() <= 275.0,
            "card width overflowed: {card_rect:?}"
        );
        assert!(
            card_rect.height() >= 60.0,
            "card collapsed onto one horizontal line: {card_rect:?}"
        );
    }
}
