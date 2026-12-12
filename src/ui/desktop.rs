use std::path::PathBuf;

use anyhow::{anyhow, Result};
use cargo_packager_updater::{semver::Version, Config, Update, UpdaterBuilder};

/// Always the newest release: GitHub redirects `latest/download` to it.
const ENDPOINT: &str =
    "https://github.com/quentinRogeret34/factoria/releases/latest/download/latest.json";

/// Public half of the minisign key that signs `Factoria.app.tar.gz` in each release.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IENCRDQ1NUZENkM2MkZGQUIKUldTci8ySnMvVlhVeS9TeVpsSTlseG45TnBXOXpteVdiczV4K2JEOGkzM2tKb3FkWkxFOEpnek8K";

/// The `.app` bundle this process runs from, or `None` under `cargo run`, where there is
/// nothing to replace.
pub fn bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

fn find() -> Result<Option<Update>> {
    if bundle_path().is_none() {
        return Ok(None);
    }
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let config = Config {
        endpoints: vec![ENDPOINT.parse()?],
        pubkey: PUBKEY.into(),
        ..Default::default()
    };
    Ok(UpdaterBuilder::new(current, config).build()?.check()?)
}

/// Version and notes of a newer release, if any.
pub fn check() -> Result<Option<(String, Option<String>)>> {
    Ok(find()?.map(|u| (u.version.clone(), u.body.clone())))
}

/// Downloads the newer release, checks its signature and swaps it in for the running bundle.
pub fn install() -> Result<String> {
    let update = find()?.ok_or_else(|| anyhow!("no update available"))?;
    update.download_and_install()?;
    Ok(update.version)
}

/// Opens the freshly installed bundle once this process has quit, so the two never share the daemon socket.
pub fn relaunch_after_exit() -> Result<()> {
    let bundle = bundle_path().ok_or_else(|| anyhow!("not running from an app bundle"))?;
    std::process::Command::new("sh")
        .arg("-c")
        .arg("sleep 1.5; open \"$0\"")
        .arg(bundle)
        .spawn()?;
    Ok(())
}

/// Posts a macOS notification from a background thread; elsewhere it does nothing.
pub fn notify(title: String, body: String) {
    #[cfg(target_os = "macos")]
    std::thread::spawn(move || {
        // Fails outside the bundle (cargo run); the notification then comes from the default app.
        let _ = mac_notification_sys::set_application("ooo.kura.factoria");
        let _ = mac_notification_sys::send_notification(&title, None, &body, None);
    });
    #[cfg(not(target_os = "macos"))]
    let _ = (title, body);
}

/// What the user picked in the menu bar icon's menu.
#[cfg(target_os = "macos")]
pub enum MenuAction {
    Open,
    Gates,
    Quit,
}

/// Factoria's icon next to the clock: turns while runs are live, amber with a count when a
/// gate waits, and a menu to come back to the window.
#[cfg(target_os = "macos")]
pub struct MenuBar {
    tray: tray_icon::TrayIcon,
    frames: Vec<tray_icon::Icon>,
    alert: tray_icon::Icon,
    status: tray_icon::menu::MenuItem,
    open: tray_icon::menu::MenuItem,
    gates: tray_icon::menu::MenuItem,
    quit: tray_icon::menu::MenuItem,
    shown: Option<(usize, usize)>,
    frame: usize,
    last_frame: std::time::Instant,
}

#[cfg(target_os = "macos")]
const MARK_SVG: &str = include_str!("../../assets/logo/factoria-mark.svg");

/// The mark at 36 px (18 pt on Retina), turned by `angle` degrees, in one colour, with an optional dot.
#[cfg(target_os = "macos")]
fn mark_icon(angle: f32, color: &str, dot: bool) -> Option<tray_icon::Icon> {
    let start = MARK_SVG.find("<g ")?;
    let end = MARK_SVG.rfind("</svg>")?;
    let body = MARK_SVG[start..end].replace("#FFFFFF", color);
    let dot = if dot {
        format!(r#"<circle cx="136" cy="24" r="24" fill="{color}"/>"#)
    } else {
        String::new()
    };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="36" height="36" viewBox="0 0 160 160"><g transform="rotate({angle} 80 80)">{body}</g>{dot}</svg>"#
    );
    let img = egui_extras::image::load_svg_bytes(svg.as_bytes(), &Default::default()).ok()?;
    let rgba = img
        .pixels()
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    tray_icon::Icon::from_rgba_with_scale(
        rgba,
        img.resolution()[0] as u32,
        img.resolution()[1] as u32,
        2.0,
    )
    .ok()
}

#[cfg(target_os = "macos")]
impl MenuBar {
    /// Must run on the main thread once the event loop exists.
    pub fn new() -> Option<Self> {
        use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
        let frames: Vec<_> = (0..12)
            .filter_map(|i| mark_icon(i as f32 * 30.0, "#000000", false))
            .collect();
        let alert = mark_icon(0.0, "#E0A23B", true)?;
        let status = MenuItem::new("", false, None);
        let open = MenuItem::new(crate::ui::i18n::tr("Open Factoria"), true, None);
        let gates = MenuItem::new(crate::ui::i18n::tr("Open gates"), true, None);
        let quit = MenuItem::new(crate::ui::i18n::tr("Quit Factoria"), true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &open,
            &gates,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .ok()?;
        let tray = tray_icon::TrayIconBuilder::new()
            .with_icon_templated(frames.first()?.clone())
            .with_tooltip("Factoria")
            .with_menu(Box::new(menu))
            .build()
            .ok()?;
        Some(Self {
            tray,
            frames,
            alert,
            status,
            open,
            gates,
            quit,
            shown: None,
            frame: 0,
            last_frame: std::time::Instant::now(),
        })
    }

    /// Follows the app state; call every frame, it only touches the icon when something changed
    /// or the next animation frame is due.
    pub fn update(&mut self, live: usize, pending: usize, status: &str) {
        let spinning = live > 0 && pending == 0 && !crate::ui::fx::reduced_motion();
        if self.shown != Some((live, pending)) {
            self.shown = Some((live, pending));
            self.status.set_text(status);
            let _ = self.tray.set_tooltip(Some(format!("Factoria · {status}")));
            if pending > 0 {
                let _ = self.tray.set_icon(Some(self.alert.clone()));
                self.tray.set_title(Some(pending.to_string()));
            } else {
                self.frame = 0;
                let _ = self.tray.set_icon_templated(self.frames.first().cloned());
                self.tray.set_title(None::<&str>);
            }
        }
        if spinning && self.last_frame.elapsed() >= std::time::Duration::from_millis(100) {
            self.last_frame = std::time::Instant::now();
            self.frame = (self.frame + 1) % self.frames.len();
            let _ = self
                .tray
                .set_icon_templated(Some(self.frames[self.frame].clone()));
        }
    }

    pub fn poll(&self) -> Option<MenuAction> {
        let event = tray_icon::menu::MenuEvent::receiver().try_recv().ok()?;
        if event.id == *self.open.id() {
            Some(MenuAction::Open)
        } else if event.id == *self.gates.id() {
            Some(MenuAction::Gates)
        } else if event.id == *self.quit.id() {
            Some(MenuAction::Quit)
        } else {
            None
        }
    }
}
