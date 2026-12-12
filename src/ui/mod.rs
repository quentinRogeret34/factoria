pub mod app;
pub mod desktop;
pub mod editor;
pub mod fx;
pub mod github;
pub mod i18n;
pub mod settings;
pub mod terminal_widget;
pub mod theme;
pub mod views;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde_json::json;
use tokio::sync::oneshot;

use crate::daemon::{serve_until, DaemonConfig};
use crate::db::Database;
use crate::ofs;
use crate::protocol;

#[derive(Debug, Clone)]
pub struct AppLaunchConfig {
    pub initial_factory: Option<PathBuf>,
    pub socket_path: PathBuf,
    pub data_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

/// Launch the standalone Factoria desktop application.
///
/// Automatically starts an embedded background daemon on `cfg.socket_path` if one is not already
/// listening, registers `cfg.initial_factory` when provided, and opens the native `eframe` window.
pub fn launch_desktop_app(cfg: AppLaunchConfig) -> Result<()> {
    let daemon_shutdown = ensure_embedded_daemon(&cfg)?;

    if let Some(factory_path) = &cfg.initial_factory {
        let _ = register_initial_factory(&cfg, factory_path);
    }

    let launch_cfg = cfg.clone();
    let native_options = eframe::NativeOptions {
        viewport: window_chrome(
            egui::ViewportBuilder::default()
                .with_title("Factoria")
                .with_icon(
                    eframe::icon_data::from_png_bytes(include_bytes!(
                        "../../assets/logo/factoria-icon.png"
                    ))
                    .unwrap_or_default(),
                )
                .with_inner_size([1360.0, 860.0])
                .with_min_inner_size([960.0, 640.0]),
        ),
        ..Default::default()
    };

    let run_result = eframe::run_native(
        "Factoria",
        native_options,
        Box::new(move |cc| {
            let app = app::LocalFactoryApp::new(launch_cfg);
            theme::apply_theme(&cc.egui_ctx);
            egui_extras::install_image_loaders(&cc.egui_ctx);
            fx::set_reduced_motion(fx::system_prefers_reduced_motion());
            Ok(Box::new(app))
        }),
    );

    if let Some(tx) = daemon_shutdown {
        let _ = tx.send(());
    }

    run_result.map_err(|e| anyhow!("eframe error: {e}"))
}

#[cfg(target_os = "macos")]
fn window_chrome(builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
    builder
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false)
}

#[cfg(not(target_os = "macos"))]
fn window_chrome(builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
    builder.with_decorations(false)
}

fn ensure_embedded_daemon(cfg: &AppLaunchConfig) -> Result<Option<oneshot::Sender<()>>> {
    if is_daemon_healthy(&cfg.socket_path) {
        return Ok(None);
    }

    let daemon_cfg = DaemonConfig {
        socket_path: cfg.socket_path.clone(),
        data_dir: cfg.data_dir.clone(),
        ui_dir: cfg.runtime_dir.join("ui"),
    };
    let (tx, rx) = oneshot::channel();

    std::thread::Builder::new()
        .name("lfactory-embedded-daemon".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("failed to create embedded daemon runtime: {e}");
                    return;
                }
            };
            if let Err(e) = rt.block_on(serve_until(daemon_cfg, rx)) {
                eprintln!("embedded daemon exited with error: {e}");
            }
        })?;

    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        if is_daemon_healthy(&cfg.socket_path) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    Ok(Some(tx))
}

fn is_daemon_healthy(socket_path: &Path) -> bool {
    protocol::call_daemon_blocking(
        socket_path,
        "health",
        json!({}),
        Some(Duration::from_millis(200)),
    )
    .map(|r| r.ok)
    .unwrap_or(false)
}

fn register_initial_factory(cfg: &AppLaunchConfig, factory_path: &Path) -> Result<()> {
    let canonical =
        std::fs::canonicalize(factory_path).unwrap_or_else(|_| factory_path.to_path_buf());
    let rpc_ok = protocol::call_daemon_blocking(
        &cfg.socket_path,
        "factory.register",
        json!({ "path": canonical.to_string_lossy() }),
        Some(Duration::from_secs(3)),
    )
    .map(|r| r.ok)
    .unwrap_or(false);

    if !rpc_ok {
        let parsed = ofs::load_factory(&canonical).map_err(|errs| {
            anyhow!(errs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; "))
        })?;
        let db = Database::open(&cfg.data_dir.join("state.db"))?;
        db.upsert_factory_with_client(
            &parsed.name,
            &canonical.to_string_lossy(),
            None,
            parsed.client(),
        )?;
    }
    Ok(())
}
