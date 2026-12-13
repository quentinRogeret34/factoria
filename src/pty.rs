use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

const DEFAULT_SCROLLBACK_LEN: usize = 10_000;

/// A single rendered cell in the terminal grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCell {
    pub ch: char,
    pub fg: vt100::Color,
    pub bg: vt100::Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: vt100::Color::Default,
            bg: vt100::Color::Default,
            bold: false,
            italic: false,
            underline: false,
            inverse: false,
        }
    }
}

/// Immutable point-in-time snapshot of a terminal's visible screen and state.
#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub rows: u16,
    pub cols: u16,
    pub cells: Vec<Vec<TerminalCell>>,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub title: String,
    pub alive: bool,
    pub exit_code: Option<u32>,
    pub scrollback_len: usize,
    pub scrollback_offset: usize,
}

#[derive(Default)]
struct TitleCallbacks {
    title: String,
}

impl vt100::Callbacks for TitleCallbacks {
    fn set_window_title(&mut self, _screen: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }
}

/// A live, thread-safe PTY session backed by a VT100 terminal emulator.
pub struct TerminalSession {
    parser: Arc<Mutex<vt100::Parser<TitleCallbacks>>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Mutex<Box<dyn Write + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    alive: Arc<AtomicBool>,
    exit_code: Arc<Mutex<Option<u32>>>,
}

impl TerminalSession {
    /// Spawn a new process attached to an embedded PTY and start a background
    /// reader thread feeding its output into a VT100 parser.
    pub fn spawn(
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        let cols = cols.max(1);
        let rows = rows.max(1);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to open PTY pair")?;

        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in env {
            if v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("failed to spawn command '{program}' in PTY"))?;

        // Drop the slave handle in the parent so master reads reach EOF when the child exits.
        drop(pair.slave);

        let killer = child.clone_killer();
        let mut reader = pair
            .master
            .try_clone_reader()
            .context("failed to clone PTY master reader")?;
        let writer = pair
            .master
            .take_writer()
            .context("failed to take PTY master writer")?;

        let parser = Arc::new(Mutex::new(vt100::Parser::new_with_callbacks(
            rows,
            cols,
            DEFAULT_SCROLLBACK_LEN,
            TitleCallbacks::default(),
        )));
        let alive = Arc::new(AtomicBool::new(true));
        let exit_code = Arc::new(Mutex::new(None));

        let reader_parser = Arc::clone(&parser);
        let reader_alive = Arc::clone(&alive);
        let reader_exit_code = Arc::clone(&exit_code);

        thread::Builder::new()
            .name(format!("pty-reader-{program}"))
            .spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut p) = reader_parser.lock() {
                                p.process(&buf[..n]);
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }

                // Reap the child process after draining PTY output so snapshot()
                // always reflects all output once is_alive() turns false.
                if let Ok(status) = child.wait() {
                    if let Ok(mut code_guard) = reader_exit_code.lock() {
                        *code_guard = Some(status.exit_code());
                    }
                }
                reader_alive.store(false, Ordering::Release);
            })
            .context("failed to spawn PTY reader thread")?;

        Ok(Self {
            parser,
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            killer: Mutex::new(killer),
            alive,
            exit_code,
        })
    }

    /// Write raw bytes (e.g. encoded keyboard input) to the PTY master.
    pub fn write_bytes(&self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("PTY writer mutex poisoned"))?;
        writer
            .write_all(data)
            .context("failed to write bytes to PTY")?;
        writer.flush().context("failed to flush PTY writer")?;
        Ok(())
    }

    /// Resize both the underlying PTY and the VT100 terminal screen.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let cols = cols.max(1);
        let rows = rows.max(1);

        {
            let master = self
                .master
                .lock()
                .map_err(|_| anyhow::anyhow!("PTY master mutex poisoned"))?;
            master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .context("failed to resize PTY master")?;
        }

        if let Ok(mut parser) = self.parser.lock() {
            parser.screen_mut().set_size(rows, cols);
        }

        Ok(())
    }

    /// Set the scrollback offset (0 = live bottom, larger = further back in history).
    pub fn set_scrollback(&self, offset: usize) {
        if let Ok(mut parser) = self.parser.lock() {
            parser.screen_mut().set_scrollback(offset);
        }
    }

    /// Adjust the scrollback offset by `delta` (positive scrolls up into history,
    /// negative scrolls down toward the live bottom).
    pub fn scroll_by(&self, delta: isize) {
        if let Ok(mut parser) = self.parser.lock() {
            let current = parser.screen().scrollback();
            let next = current.saturating_add_signed(delta);
            parser.screen_mut().set_scrollback(next);
        }
    }

    /// A mouse wheel of `lines` (positive = up) over cell (`col`, `row`). An app that asked for
    /// mouse reports gets wheel events; a full-screen app without them gets arrow keys, as
    /// xterm's alternate scroll mode does; otherwise it moves the local scrollback.
    pub fn wheel(&self, lines: isize, col: u16, row: u16) {
        if lines == 0 {
            return;
        }
        let (mode, encoding, alternate, app_cursor) = match self.parser.lock() {
            Ok(parser) => {
                let screen = parser.screen();
                (
                    screen.mouse_protocol_mode(),
                    screen.mouse_protocol_encoding(),
                    screen.alternate_screen(),
                    screen.application_cursor(),
                )
            }
            Err(_) => return,
        };
        let count = lines.unsigned_abs().min(10);
        let seq: Vec<u8> = if mode != vt100::MouseProtocolMode::None {
            let button: u16 = if lines > 0 { 64 } else { 65 };
            match encoding {
                vt100::MouseProtocolEncoding::Sgr => {
                    format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes()
                }
                _ => vec![
                    0x1b,
                    b'[',
                    b'M',
                    (32 + button) as u8,
                    (33 + col.min(222)) as u8,
                    (33 + row.min(222)) as u8,
                ],
            }
        } else if alternate {
            match (lines > 0, app_cursor) {
                (true, true) => b"\x1bOA".to_vec(),
                (true, false) => b"\x1b[A".to_vec(),
                (false, true) => b"\x1bOB".to_vec(),
                (false, false) => b"\x1b[B".to_vec(),
            }
        } else {
            self.scroll_by(lines);
            return;
        };
        let _ = self.write_bytes(&seq.repeat(count));
    }

    /// Returns `true` while the child process is still running.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Returns the child process exit code once it has exited.
    pub fn exit_code(&self) -> Option<u32> {
        self.exit_code.lock().ok().and_then(|guard| *guard)
    }

    /// Terminate the child process cleanly.
    pub fn kill(&self) {
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
    }

    /// Capture an immutable snapshot of the visible terminal grid and state.
    pub fn snapshot(&self) -> TerminalSnapshot {
        let (
            rows,
            cols,
            cells,
            cursor_row,
            cursor_col,
            cursor_visible,
            title,
            scrollback_len,
            scrollback_offset,
        ) = {
            let parser = self.parser.lock().expect("VT100 parser mutex poisoned");
            let screen = parser.screen();
            let (rows, cols) = screen.size();

            let mut grid = Vec::with_capacity(rows as usize);
            for r in 0..rows {
                let mut row_cells = Vec::with_capacity(cols as usize);
                for c in 0..cols {
                    if let Some(cell) = screen.cell(r, c) {
                        let ch = cell.contents().chars().next().unwrap_or(' ');
                        row_cells.push(TerminalCell {
                            ch,
                            fg: cell.fgcolor(),
                            bg: cell.bgcolor(),
                            bold: cell.bold(),
                            italic: cell.italic(),
                            underline: cell.underline(),
                            inverse: cell.inverse(),
                        });
                    } else {
                        row_cells.push(TerminalCell::default());
                    }
                }
                grid.push(row_cells);
            }

            let (cursor_row, cursor_col) = screen.cursor_position();
            let scrollback_len = screen.scrollback_len();
            let scrollback_offset = screen.scrollback();
            let cursor_visible = !screen.hide_cursor() && scrollback_offset == 0;
            let title = parser.callbacks().title.clone();

            (
                rows,
                cols,
                grid,
                cursor_row,
                cursor_col,
                cursor_visible,
                title,
                scrollback_len,
                scrollback_offset,
            )
        };

        TerminalSnapshot {
            rows,
            cols,
            cells,
            cursor_row,
            cursor_col,
            cursor_visible,
            title,
            alive: self.is_alive(),
            exit_code: self.exit_code(),
            scrollback_len,
            scrollback_offset,
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Manages multiple named embedded PTY sessions, ensuring cleanup on drop.
#[derive(Default)]
pub struct TerminalManager {
    sessions: BTreeMap<String, TerminalSession>,
}

impl TerminalManager {
    pub fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_session(
        &mut self,
        id: impl Into<String>,
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> Result<()> {
        let id = id.into();
        let session = TerminalSession::spawn(program, args, cwd, env, cols, rows)?;
        if let Some(old) = self.sessions.insert(id, session) {
            old.kill();
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&TerminalSession> {
        self.sessions.get(id)
    }

    pub fn remove_and_kill(&mut self, id: &str) {
        if let Some(session) = self.sessions.remove(id) {
            session.kill();
        }
    }

    pub fn ids(&self) -> Vec<String> {
        self.sessions.keys().cloned().collect()
    }

    pub fn kill_all(&mut self) {
        for (_, session) in std::mem::take(&mut self.sessions) {
            session.kill();
        }
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        self.kill_all();
    }
}

/// Translate an `egui::Key` + `egui::Modifiers` press into VT100/ANSI input bytes.
///
/// Printable characters without `Ctrl` return `None` because `egui` delivers them
/// separately via `egui::Event::Text`.
pub fn egui_key_to_bytes(key: egui::Key, modifiers: egui::Modifiers) -> Option<Vec<u8>> {
    if modifiers.ctrl && !modifiers.alt {
        if let Some(ctrl_byte) = ctrl_key_byte(key) {
            return Some(vec![ctrl_byte]);
        }
    }

    let bytes: &[u8] = match key {
        egui::Key::Enter => b"\r",
        egui::Key::Backspace => b"\x7f",
        egui::Key::Tab => {
            if modifiers.shift {
                b"\x1b[Z"
            } else {
                b"\t"
            }
        }
        egui::Key::Escape => b"\x1b",
        egui::Key::ArrowUp => b"\x1b[A",
        egui::Key::ArrowDown => b"\x1b[B",
        egui::Key::ArrowRight => b"\x1b[C",
        egui::Key::ArrowLeft => b"\x1b[D",
        egui::Key::Home => b"\x1b[H",
        egui::Key::End => b"\x1b[F",
        egui::Key::PageUp => b"\x1b[5~",
        egui::Key::PageDown => b"\x1b[6~",
        egui::Key::Delete => b"\x1b[3~",
        egui::Key::Insert => b"\x1b[2~",
        _ => return None,
    };

    Some(bytes.to_vec())
}

fn ctrl_key_byte(key: egui::Key) -> Option<u8> {
    use egui::Key;
    let byte = match key {
        Key::A => 0x01,
        Key::B => 0x02,
        Key::C => 0x03,
        Key::D => 0x04,
        Key::E => 0x05,
        Key::F => 0x06,
        Key::G => 0x07,
        Key::H => 0x08,
        Key::I => 0x09,
        Key::J => 0x0a,
        Key::K => 0x0b,
        Key::L => 0x0c,
        Key::M => 0x0d,
        Key::N => 0x0e,
        Key::O => 0x0f,
        Key::P => 0x10,
        Key::Q => 0x11,
        Key::R => 0x12,
        Key::S => 0x13,
        Key::T => 0x14,
        Key::U => 0x15,
        Key::V => 0x16,
        Key::W => 0x17,
        Key::X => 0x18,
        Key::Y => 0x19,
        Key::Z => 0x1a,
        _ => return None,
    };
    Some(byte)
}
