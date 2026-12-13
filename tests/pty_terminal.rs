use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use lfactory::pty::{egui_key_to_bytes, TerminalManager, TerminalSession, TerminalSnapshot};

fn snapshot_text(snap: &TerminalSnapshot) -> String {
    snap.cells
        .iter()
        .map(|row| {
            let line: String = row.iter().map(|c| c.ch).collect();
            line.trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_until<F: Fn() -> bool>(timeout: Duration, predicate: F) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(15));
    }
    predicate()
}

#[test]
fn ansi_green_hello_and_clean_exit() {
    let args = vec![
        "-c".to_string(),
        r"printf '\033[32mhello\033[0m\n'".to_string(),
    ];
    let session = TerminalSession::spawn("/bin/sh", &args, Path::new("/tmp"), &[], 80, 24)
        .expect("spawn /bin/sh");

    assert!(
        wait_until(Duration::from_secs(5), || !session.is_alive()),
        "session should exit cleanly within timeout"
    );

    assert_eq!(session.exit_code(), Some(0));

    let snap = session.snapshot();
    assert!(!snap.alive);
    assert_eq!(snap.exit_code, Some(0));
    assert_eq!(snap.rows, 24);
    assert_eq!(snap.cols, 80);

    let text = snapshot_text(&snap);
    assert!(
        text.contains("hello"),
        "expected 'hello' in terminal output, got:\n{text}"
    );

    // Find the row containing "hello" and verify each character has green ANSI foreground (Idx(2)).
    let hello_row = snap
        .cells
        .iter()
        .find(|row| {
            let s: String = row.iter().map(|c| c.ch).collect();
            s.starts_with("hello")
        })
        .expect("row starting with 'hello'");

    for (idx, expected_ch) in "hello".chars().enumerate() {
        assert_eq!(hello_row[idx].ch, expected_ch);
        assert_eq!(
            hello_row[idx].fg,
            vt100::Color::Idx(2),
            "expected green ANSI color (Idx(2)) for '{expected_ch}'"
        );
    }
}

#[test]
fn interactive_cat_echo_resize_and_kill() {
    let session =
        TerminalSession::spawn("cat", &[], Path::new("/tmp"), &[], 80, 24).expect("spawn cat");

    assert!(session.is_alive());

    session
        .write_bytes(b"ping\n")
        .expect("write ping to cat PTY");

    assert!(
        wait_until(Duration::from_secs(5), || {
            let text = snapshot_text(&session.snapshot());
            text.contains("ping")
        }),
        "expected 'ping' echoed by cat"
    );

    // Resize both PTY and VT100 parser and verify snapshot dimensions update.
    session.resize(100, 32).expect("resize PTY");
    let resized = session.snapshot();
    assert_eq!(resized.cols, 100);
    assert_eq!(resized.rows, 32);

    // Kill the interactive session and verify it exits cleanly.
    session.kill();
    assert!(
        wait_until(Duration::from_secs(5), || !session.is_alive()),
        "cat session should terminate after kill()"
    );
}

#[test]
fn terminal_manager_lifecycle_and_scrollback_and_title() {
    let mut manager = TerminalManager::new();

    // Generate enough lines to populate scrollback and set an OSC window title.
    let args = vec![
        "-c".to_string(),
        r"printf '\033]2;factory-term\007'; i=1; while [ $i -le 40 ]; do echo line-$i; i=$((i+1)); done"
            .to_string(),
    ];
    manager
        .spawn_session("run-1", "/bin/sh", &args, Path::new("/tmp"), &[], 80, 10)
        .expect("spawn run-1");

    assert_eq!(manager.ids(), vec!["run-1".to_string()]);
    let session = manager.get("run-1").expect("run-1 exists");

    assert!(
        wait_until(Duration::from_secs(5), || !session.is_alive()),
        "run-1 should finish"
    );
    assert_eq!(session.exit_code(), Some(0));

    let live_snap = session.snapshot();
    assert_eq!(live_snap.title, "factory-term");
    assert!(
        live_snap.scrollback_len > 0,
        "expected non-empty scrollback, got {}",
        live_snap.scrollback_len
    );
    assert_eq!(live_snap.scrollback_offset, 0);

    session.scroll_by(5);
    assert_eq!(session.snapshot().scrollback_offset, 5);

    session.set_scrollback(0);
    assert_eq!(session.snapshot().scrollback_offset, 0);

    manager.remove_and_kill("run-1");
    assert!(manager.ids().is_empty());
    assert!(manager.get("run-1").is_none());

    // Spawn another interactive session and verify kill_all cleans up.
    manager
        .spawn_session("run-2", "cat", &[], Path::new("/tmp"), &[], 80, 24)
        .expect("spawn run-2");
    assert_eq!(manager.ids(), vec!["run-2".to_string()]);
    manager.kill_all();
    assert!(manager.ids().is_empty());
}

#[test]
fn egui_key_to_bytes_mappings() {
    let none = egui::Modifiers::NONE;
    let ctrl = egui::Modifiers {
        ctrl: true,
        ..egui::Modifiers::NONE
    };
    let shift = egui::Modifiers {
        shift: true,
        ..egui::Modifiers::NONE
    };

    // Ctrl+A .. Ctrl+Z
    assert_eq!(egui_key_to_bytes(egui::Key::C, ctrl), Some(vec![0x03]));
    assert_eq!(egui_key_to_bytes(egui::Key::A, ctrl), Some(vec![0x01]));
    assert_eq!(egui_key_to_bytes(egui::Key::D, ctrl), Some(vec![0x04]));
    assert_eq!(egui_key_to_bytes(egui::Key::Z, ctrl), Some(vec![0x1a]));

    // Plain letter without Ctrl returns None (delivered via Event::Text)
    assert_eq!(egui_key_to_bytes(egui::Key::C, none), None);

    // Control & navigation keys
    assert_eq!(
        egui_key_to_bytes(egui::Key::Enter, none),
        Some(b"\r".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::Backspace, none),
        Some(b"\x7f".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::Tab, none),
        Some(b"\t".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::Tab, shift),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::Escape, none),
        Some(b"\x1b".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::ArrowUp, none),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::ArrowDown, none),
        Some(b"\x1b[B".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::ArrowRight, none),
        Some(b"\x1b[C".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::ArrowLeft, none),
        Some(b"\x1b[D".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::Home, none),
        Some(b"\x1b[H".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::End, none),
        Some(b"\x1b[F".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::PageUp, none),
        Some(b"\x1b[5~".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::PageDown, none),
        Some(b"\x1b[6~".to_vec())
    );
    assert_eq!(
        egui_key_to_bytes(egui::Key::Delete, none),
        Some(b"\x1b[3~".to_vec())
    );
}

#[test]
fn wheel_is_reported_to_an_app_that_asked_for_mouse_events() {
    let args = vec![
        "-c".to_string(),
        r#"printf '\033[?1000h\033[?1006hREADY\n'; read -r line; printf 'GOT:%s\n' "$line" | cat -v"#
            .to_string(),
    ];
    let session = TerminalSession::spawn("/bin/sh", &args, Path::new("/tmp"), &[], 80, 24)
        .expect("spawn /bin/sh");
    assert!(wait_until(Duration::from_secs(5), || snapshot_text(
        &session.snapshot()
    )
    .contains("READY")));

    session.wheel(1, 2, 1);
    session.write_bytes(b"\n").unwrap();

    assert!(
        wait_until(Duration::from_secs(5), || snapshot_text(
            &session.snapshot()
        )
        .contains("GOT:^[[<64;3;2M")),
        "expected an SGR wheel-up report, got:\n{}",
        snapshot_text(&session.snapshot())
    );
}
