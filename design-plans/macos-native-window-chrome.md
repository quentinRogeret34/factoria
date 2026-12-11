# Native window chrome on macOS

Written against: 7557f59 (working tree has unrelated edits in `src/ofs/validator.rs` and `src/ui/app.rs`)

## Evidence chain

- Surface: the persistent window chrome of the `lfactory` desktop app (eframe/egui 0.31.1), on macOS: sidebar header, top bar, window controls, window edges.
- Problem: on macOS the window shows Windows/Linux-style controls (close, maximize, minimize drawn as X, square, dash) at the top right, with close on the far right, and no native traffic lights at the top left. The window edges show resize cursors, but dragging them does nothing on macOS.
- Design evidence:
  - `src/ui/mod.rs:43-48`: `ViewportBuilder::default().with_decorations(false)` for every OS.
  - `src/ui/views.rs:404-405`: comment "The window has no system decorations: the empty part of this bar moves the window."
  - `src/ui/views.rs:432` calls `window_controls`; `src/ui/views.rs:464-500` draws the three controls in a right-to-left layout (close first, so it lands on the far right).
  - `src/ui/views.rs:505-542` `window_resize_edges` draws a 1 px `theme::BORDER` frame and sends `ViewportCommand::BeginResize`. winit 0.30 `Window::drag_resize_window` docs: "macOS: Always returns an ExternalError::NotSupported".
  - The app already adapts each platform-dependent surface to macOS: `src/ui/app.rs:1887` (folder picker via `osascript`), `src/ui/views.rs:4395` (`open` instead of `xdg-open`), `src/ui/fx.rs:24` (reduce motion from `defaults`), `src/ui/theme.rs:143` (fonts from `~/Library/Fonts`). Window chrome is the only platform-dependent surface with no macOS branch.
- Owner: `src/ui/mod.rs` (`launch_desktop_app`, viewport options) and `src/ui/views.rs` (`render_sidebar`, `render_top_bar`, `window_controls`, `window_resize_edges`), called from `src/ui/app.rs:1856-1861`.
- Scope and affected surfaces: every screen (chrome is always visible). macOS only.
- Rendered evidence: macOS screenshot of the Dashboard at 1360x860 (Retina, 2x) shows minimize / maximize / close glyphs at the top right of the top bar, square window corners, and no traffic lights.
- Uncertainty: exact vertical inset needed so the traffic lights do not overlap the sidebar brand block; validate on screen (expected around 28 px of extra top space).

## Design decision

On macOS, use the system title bar made transparent over the content (full-size content view, title bar and title hidden) so the native traffic lights appear at the top left over the sidebar, and stop drawing the custom controls and custom resize edges there. Linux and Windows keep the current custom chrome unchanged. This matches the existing per-platform pattern and removes non-working resize affordances on macOS.

Layout fact to respect: `render_sidebar` (a left `SidePanel`) runs before `render_top_bar`, so the sidebar spans the full window height and the traffic lights sit over the sidebar header (`brand`), not over the top bar.

## Reuse

- `egui::ViewportBuilder::with_fullsize_content_view(true)`, `with_titlebar_shown(false)`, `with_title_shown(false)` (egui 0.31.1, `src/viewport.rs:430-455`, macOS-only options).
- Existing `#[cfg(target_os = "macos")]` pattern.
- Exemplar: `src/ui/views.rs:4394-4399` (`open_url`) and `src/ui/app.rs:1887` (`run_native_folder_picker`).
- No new primitive.

## Changes

1. `src/ui/mod.rs` (`launch_desktop_app`)
   - Change: build the viewport per platform. On macOS: keep decorations (do not call `with_decorations(false)`), add `with_fullsize_content_view(true)`, `with_titlebar_shown(false)`, `with_title_shown(false)`. Other OSes: unchanged (`with_decorations(false)`). Keep title, inner size and min size identical.
   - Preserve: window title "Local Factory", 1360x860 default, 960x640 minimum.
   - Verify: on macOS the window has native traffic lights top left, native rounded corners and shadow, no visible title text.

2. `src/ui/views.rs` (`render_top_bar`)
   - Change: on macOS do not call `window_controls(ui, maximized)` and drop the `ui.add_space(12.0)` that follows it, so "+ Add factory" becomes the right-most element with the bar's normal right margin. Keep the drag (`StartDrag`) and double-click (`Maximized`) handling: `drag_window` works on macOS.
   - Preserve: search field, buttons, language chips, live-runs indicator and their order.
   - Verify: no X / square / dash controls on macOS; dragging the empty part of the top bar still moves the window.

3. `src/ui/views.rs` (`render_sidebar`)
   - Change: on macOS add extra top space before `brand(ui)` so the brand block clears the traffic lights (start with 28 px; adjust after visual check). Other OSes unchanged.
   - Preserve: sidebar width `SIDEBAR_WIDTH`, fill, stroke, item order.
   - Verify: traffic lights and the brand logo do not overlap at default size and when the window is narrowed to the 960 px minimum.

4. `src/ui/app.rs` (`update`) or `src/ui/views.rs` (`window_resize_edges`)
   - Change: do not run `window_resize_edges` on macOS (gate the call or return early under `cfg(target_os = "macos")`). The native window handles resizing and its border.
   - Preserve: current behavior on Linux and Windows.
   - Verify: on macOS, hovering a window edge shows the native resize cursor and resizing works; no extra 1 px custom border drawn inside the window.

## Scope

- Inherit: all screens on macOS (Dashboard, Projects, Terminal, Blueprint, Gates, Scores, Editor, modals), since the chrome wraps them.
- Verify: modals (`egui::Modal`) still center correctly with the full-size content view; toast position (`render_toast`); the sidebar's top items are not hidden under the transparent title bar area.
- Exclude: Linux/Windows chrome; typography, colors, spacing or density of the screens; terminal shortcuts; any behavior outside the window chrome.

## Validation

- Product: on macOS, open the app, move it by the top bar, resize it from every edge and corner, minimize, zoom (green button and top bar double-click), close via the red button and via Cmd+Q.
- Interface: default size, minimum 960x640, fullscreen (green button), and a second display with different scaling; check in both EN and FR.
- System: only `cfg(target_os = "macos")` branches added, following the `open_url` exemplar; no new theme tokens, no new widgets.
- Repository: `cargo build` -> compiles; `cargo test --all-targets` -> same results as before the change (one pre-existing failure, `m5_headless_runner_rejects_invalid_transition`, is unrelated). `make clippy` has pre-existing failures: confirm the change adds none.

## Stop conditions

- Stop if egui/winit on this setup does not render content behind the transparent title bar (content pushed down or title bar painted opaque): report it instead of adding a custom macOS control set.
- Stop if keeping decorations on macOS breaks the top bar drag or double-click: report it, do not reimplement native controls.
- Stop if the change requires touching Linux/Windows behavior.

## Design documentation

- After acceptance and validation: none in the repo (no design docs exist). Record in the commit message that macOS uses native, transparent title bar chrome and other platforms keep the custom chrome.
