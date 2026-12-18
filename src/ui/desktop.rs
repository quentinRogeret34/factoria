#[cfg(any(target_os = "linux", test))]
use std::ffi::OsString;
#[cfg(any(target_os = "linux", test))]
use std::path::Path;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use cargo_packager_updater::{semver::Version, Config, Update, UpdaterBuilder};

/// Always the newest release: GitHub redirects `latest/download` to it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const ENDPOINT: &str =
    "https://github.com/quentinRogeret34/factoria/releases/latest/download/latest.json";

/// Public half of the minisign key that signs release artifacts.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IENCRDQ1NUZENkM2MkZGQUIKUldTci8ySnMvVlhVeS9TeVpsSTlseG45TnBXOXpteVdiczV4K2JEOGkzM2tKb3FkWkxFOEpnek8K";

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn updater_config() -> Result<Config> {
    Ok(Config {
        endpoints: vec![ENDPOINT.parse()?],
        pubkey: PUBKEY.into(),
        ..Default::default()
    })
}

/// The `.app` bundle this process runs from on macOS, or `None` under `cargo run`, where there is
/// nothing to replace.
pub fn bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension()? == "app").then(|| bundle.to_path_buf())
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxInstallKind {
    AppImage,
    Deb,
    Binary,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum LinuxInstall {
    AppImage(PathBuf),
    Deb(PathBuf),
    Binary(PathBuf),
}

#[cfg(any(target_os = "linux", test))]
impl LinuxInstall {
    fn kind(&self) -> LinuxInstallKind {
        match self {
            Self::AppImage(_) => LinuxInstallKind::AppImage,
            Self::Deb(_) => LinuxInstallKind::Deb,
            Self::Binary(_) => LinuxInstallKind::Binary,
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn into_path(self) -> PathBuf {
        match self {
            Self::AppImage(p) | Self::Deb(p) | Self::Binary(p) => p,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn is_cargo_build_exe(exe: &Path) -> bool {
    exe.ancestors().any(|dir| {
        dir.file_name().is_some_and(|n| n == "target")
            && dir.parent().is_some_and(|p| p.join("Cargo.toml").is_file())
    })
}

#[cfg(any(target_os = "linux", test))]
fn linux_target_key(kind: LinuxInstallKind, arch: &str) -> String {
    match kind {
        LinuxInstallKind::AppImage => format!("linux-{arch}"),
        LinuxInstallKind::Deb => format!("linux-{arch}-deb"),
        LinuxInstallKind::Binary => format!("linux-{arch}-bin"),
    }
}

#[cfg(any(target_os = "linux", test))]
fn detect_linux_install(
    appimage_env: Option<OsString>,
    exe: Option<PathBuf>,
    is_deb_owned: impl FnOnce(&Path) -> bool,
) -> Option<LinuxInstall> {
    if let Some(appimage) = appimage_env.filter(|v| !v.is_empty()) {
        return Some(LinuxInstall::AppImage(PathBuf::from(appimage)));
    }
    let exe = exe?;
    if is_cargo_build_exe(&exe) {
        return None;
    }
    if is_deb_owned(&exe) {
        return Some(LinuxInstall::Deb(exe));
    }
    Some(LinuxInstall::Binary(exe))
}

#[cfg(target_os = "linux")]
fn is_deb_owned(exe: &Path) -> bool {
    std::process::Command::new("dpkg-query")
        .arg("-S")
        .arg(exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "linux")]
fn linux_install() -> Option<LinuxInstall> {
    detect_linux_install(
        std::env::var_os("APPIMAGE"),
        std::env::current_exe().ok(),
        is_deb_owned,
    )
}

#[cfg(target_os = "macos")]
fn find() -> Result<Option<Update>> {
    if bundle_path().is_none() {
        return Ok(None);
    }
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    Ok(UpdaterBuilder::new(current, updater_config()?)
        .build()?
        .check()?)
}

#[cfg(target_os = "linux")]
fn find_linux() -> Result<Option<(LinuxInstall, Update)>> {
    let Some(install) = linux_install() else {
        return Ok(None);
    };
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let target = linux_target_key(install.kind(), std::env::consts::ARCH);
    let mut builder = UpdaterBuilder::new(current, updater_config()?).target(target);
    if let LinuxInstall::AppImage(ref path) = install {
        builder = builder.executable_path(path);
    }
    match builder.build()?.check() {
        Ok(Some(update)) => Ok(Some((install, update))),
        Ok(None) | Err(cargo_packager_updater::Error::TargetNotFound(_)) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Version and notes of a newer release, if any.
pub fn check() -> Result<Option<(String, Option<String>)>> {
    #[cfg(target_os = "macos")]
    {
        Ok(find()?.map(|u| (u.version.clone(), u.body.clone())))
    }
    #[cfg(target_os = "linux")]
    {
        Ok(find_linux()?.map(|(_, u)| (u.version.clone(), u.body.clone())))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Ok(None)
    }
}

/// Downloads the newer release, checks its signature and swaps it in for the running installation.
pub fn install() -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        let update = find()?.ok_or_else(|| anyhow!("no update available"))?;
        update.download_and_install()?;
        Ok(update.version)
    }
    #[cfg(target_os = "linux")]
    {
        let (install, update) = find_linux()?.ok_or_else(|| anyhow!("no update available"))?;
        let bytes = update.download()?;
        match install {
            LinuxInstall::AppImage(path) => replace_executable(&path, &bytes)?,
            LinuxInstall::Deb(_) => install_deb(&bytes)?,
            LinuxInstall::Binary(path) => {
                let binary = extract_tar_gz_binary(&bytes, "lfactory")?;
                replace_executable(&path, &binary)?;
            }
        }
        Ok(update.version)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err(anyhow!("in-app updates are not supported on this platform"))
    }
}

/// Opens the freshly installed app once this process has quit, so the two never share the daemon socket.
pub fn relaunch_after_exit() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let bundle = bundle_path().ok_or_else(|| anyhow!("not running from an app bundle"))?;
        std::process::Command::new("sh")
            .arg("-c")
            .arg("sleep 1.5; open \"$0\"")
            .arg(bundle)
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let target = linux_install()
            .map(LinuxInstall::into_path)
            .ok_or_else(|| anyhow!("cannot determine executable to relaunch"))?;
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c")
            .arg("sleep 1.5; nohup \"$0\" >/dev/null 2>&1 &")
            .arg(&target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Strip AppImage runtime env vars so a freshly relaunched AppImage mounts cleanly.
        for var in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
            cmd.env_remove(var);
        }
        if let Ok(ld) = std::env::var("LD_LIBRARY_PATH") {
            if ld.contains("/tmp/.mount_") {
                cmd.env_remove("LD_LIBRARY_PATH");
            }
        }
        cmd.spawn()?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        Err(anyhow!("relaunch is not supported on this platform"))
    }
}

#[cfg(all(unix, any(target_os = "linux", test)))]
struct TempFile(PathBuf);

#[cfg(all(unix, any(target_os = "linux", test)))]
impl TempFile {
    fn create(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> std::io::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let path = dir.join(name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&path)?;
        if let Err(err) = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)))
        {
            let _ = std::fs::remove_file(&path);
            return Err(err);
        }
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(all(unix, any(target_os = "linux", test)))]
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Atomically replaces `target` via a sibling staging file so a running ELF binary or AppImage
/// can be swapped without `ETXTBSY` or cross-device rename failures.
#[cfg(all(unix, any(target_os = "linux", test)))]
fn replace_executable_in_place(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let parent = target.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target executable has no parent directory",
        )
    })?;
    let mode = std::fs::metadata(target)
        .map(|m| m.permissions().mode() | 0o111)
        .unwrap_or(0o755);
    let stage_name = format!(
        ".factoria-update-{}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let stage = TempFile::create(parent, &stage_name, bytes, mode)?;
    std::fs::rename(stage.path(), target)?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn replace_executable(target: &Path, bytes: &[u8]) -> Result<()> {
    match replace_executable_in_place(target, bytes) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            let tmp_name = format!(
                "factoria-update-{}-{}.bin",
                std::process::id(),
                uuid::Uuid::new_v4()
            );
            let tmp = TempFile::create(&std::env::temp_dir(), &tmp_name, bytes, 0o755)?;
            run_pkexec(&["install", "-m", "0755"], &[tmp.path(), target])
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(target_os = "linux")]
fn install_deb(bytes: &[u8]) -> Result<()> {
    let tmp_name = format!(
        "factoria-update-{}-{}.deb",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    // 0644 so apt-get's `_apt` sandbox user can read the local package file.
    let tmp = TempFile::create(&std::env::temp_dir(), &tmp_name, bytes, 0o644)?;
    run_pkexec(&["apt-get", "install", "-y"], &[tmp.path()])
}

#[cfg(target_os = "linux")]
fn extract_tar_gz_binary(tar_gz: &[u8], member: &str) -> Result<Vec<u8>> {
    let tmp_name = format!(
        "factoria-update-{}-{}.tar.gz",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let tmp = TempFile::create(&std::env::temp_dir(), &tmp_name, tar_gz, 0o600)?;
    let output = std::process::Command::new("tar")
        .arg("-xOzf")
        .arg(tmp.path())
        .arg(member)
        .stdin(std::process::Stdio::null())
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(anyhow!("failed to extract {member}: {}", stderr.trim()));
    }
    if output.stdout.len() < 4 || &output.stdout[..4] != b"\x7fELF" {
        return Err(anyhow!("extracted {member} is not a valid Linux binary"));
    }
    Ok(output.stdout)
}

#[cfg(target_os = "linux")]
fn run_pkexec(args: &[&str], paths: &[&Path]) -> Result<()> {
    let mut cmd = std::process::Command::new("pkexec");
    cmd.args(args)
        .args(paths)
        .stdin(std::process::Stdio::null());
    let output = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            anyhow!("pkexec is required to install updates into a system directory")
        } else {
            anyhow!("failed to launch pkexec: {e}")
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        } else {
            stderr
        };
        return Err(anyhow!(if detail.is_empty() {
            format!("update cancelled or failed (exit {})", output.status)
        } else {
            detail
        }));
    }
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

/// What the user picked in the menu bar / system tray icon's menu.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub enum MenuAction {
    Open,
    Gates,
    Quit,
}

/// Factoria's icon in the system top bar / menu bar: turns while runs are live, amber with a dot
/// when a gate waits, and a menu to come back to the window.
#[cfg(any(target_os = "macos", target_os = "linux"))]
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MARK_SVG: &str = include_str!("../../assets/logo/factoria-mark.svg");

/// The mark at 36 px (18 pt on Retina), turned by `angle` degrees, in one colour, with an optional dot.
#[cfg(any(target_os = "macos", target_os = "linux"))]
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

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl MenuBar {
    /// Must run on the main thread once the event loop exists (macOS); spawns an SNI D-Bus
    /// background service on Linux.
    pub fn new() -> Option<Self> {
        use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};

        // macOS tints template images from their alpha channel; Linux panels render the RGBA
        // pixels directly, so use white for visibility on dark top bars.
        let mark_color = if cfg!(target_os = "macos") {
            "#000000"
        } else {
            "#FFFFFF"
        };
        let frames: Vec<_> = (0..12)
            .filter_map(|i| mark_icon(i as f32 * 30.0, mark_color, false))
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
        let builder = tray_icon::TrayIconBuilder::new()
            .with_id("ooo.kura.factoria")
            .with_tooltip("Factoria")
            .with_menu(Box::new(menu));
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(frames.first()?.clone());
        #[cfg(target_os = "linux")]
        let builder = builder
            .with_title("Factoria")
            .with_icon(frames.first()?.clone());
        let tray = builder.build().ok()?;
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

    fn set_normal_icon(&self, icon: Option<tray_icon::Icon>) {
        #[cfg(target_os = "macos")]
        let _ = self.tray.set_icon_templated(icon);
        #[cfg(target_os = "linux")]
        let _ = self.tray.set_icon(icon);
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
                #[cfg(target_os = "macos")]
                self.tray.set_title(Some(pending.to_string()));
                #[cfg(target_os = "linux")]
                self.tray.set_title(Some(format!("Factoria ({pending})")));
            } else {
                self.frame = 0;
                self.set_normal_icon(self.frames.first().cloned());
                #[cfg(target_os = "macos")]
                self.tray.set_title(None::<&str>);
                #[cfg(target_os = "linux")]
                self.tray.set_title(Some("Factoria"));
            }
        }
        let frame_interval = if cfg!(target_os = "macos") {
            std::time::Duration::from_millis(100)
        } else {
            std::time::Duration::from_millis(200)
        };
        if spinning && self.last_frame.elapsed() >= frame_interval {
            self.last_frame = std::time::Instant::now();
            self.frame = (self.frame + 1) % self.frames.len();
            self.set_normal_icon(Some(self.frames[self.frame].clone()));
        }
    }

    pub fn poll(&self) -> Option<MenuAction> {
        if let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if event.id == *self.open.id() {
                return Some(MenuAction::Open);
            } else if event.id == *self.gates.id() {
                return Some(MenuAction::Gates);
            } else if event.id == *self.quit.id() {
                return Some(MenuAction::Quit);
            }
        }
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            if matches!(
                event,
                tray_icon::TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                }
            ) {
                return Some(MenuAction::Open);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_install_prefers_appimage_env() {
        let got = detect_linux_install(
            Some(OsString::from("/home/u/Applications/Factoria.AppImage")),
            Some(PathBuf::from("/tmp/.mount_Fact/usr/bin/lfactory")),
            |_| true,
        );
        assert_eq!(
            got,
            Some(LinuxInstall::AppImage(PathBuf::from(
                "/home/u/Applications/Factoria.AppImage"
            )))
        );
    }

    #[test]
    fn linux_install_ignores_cargo_build_dir() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[package]\n").unwrap();
        let exe = dir.path().join("target/debug/lfactory");
        assert!(is_cargo_build_exe(&exe));
        assert_eq!(detect_linux_install(None, Some(exe), |_| false), None);
    }

    #[test]
    fn linux_install_detects_deb_and_standalone_binary() {
        let deb = detect_linux_install(None, Some(PathBuf::from("/usr/bin/lfactory")), |_| true);
        assert_eq!(
            deb,
            Some(LinuxInstall::Deb(PathBuf::from("/usr/bin/lfactory")))
        );

        let bin = detect_linux_install(
            Some(OsString::new()),
            Some(PathBuf::from("/home/u/.local/bin/lfactory")),
            |_| false,
        );
        assert_eq!(
            bin,
            Some(LinuxInstall::Binary(PathBuf::from(
                "/home/u/.local/bin/lfactory"
            )))
        );
    }

    #[test]
    fn linux_target_keys_match_release_manifest() {
        assert_eq!(
            linux_target_key(
                LinuxInstall::AppImage(PathBuf::from("/tmp/Factoria.AppImage")).kind(),
                "x86_64"
            ),
            "linux-x86_64"
        );
        assert_eq!(
            linux_target_key(
                LinuxInstall::Deb(PathBuf::from("/usr/bin/lfactory")).kind(),
                "x86_64"
            ),
            "linux-x86_64-deb"
        );
        assert_eq!(
            linux_target_key(
                LinuxInstall::Binary(PathBuf::from("/usr/local/bin/lfactory")).kind(),
                "x86_64"
            ),
            "linux-x86_64-bin"
        );
    }

    #[cfg(unix)]
    #[test]
    fn replace_executable_swaps_atomically_and_preserves_exec_bit() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Factoria.AppImage");
        std::fs::write(&target, b"old-bytes").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

        replace_executable_in_place(&target, b"new-bytes").unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), b"new-bytes");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        // No leftover staging files in the parent directory.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
