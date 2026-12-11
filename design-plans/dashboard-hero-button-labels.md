# Center the labels of the Dashboard score card buttons

Written against: 7557f59 (working tree has unrelated edits in `src/ofs/validator.rs` and `src/ui/app.rs`)

## Evidence chain

- Surface: Dashboard (`NavTab::Runs`), score card at the top of the main column, rendered by `hero_card` in `src/ui/views.rs:1158`.
- Problem: in the "+ New run" and "Benchmark" buttons at the top right of this card, the label sits against the top edge of the 34 pt button, with empty space below it. The same button helpers show a vertically centered label in the top bar.
- Design evidence:
  - `src/ui/theme.rs` `primary_button` / `ghost_button`: `min_size(egui::vec2(0.0, 34.0))`, shared by both surfaces.
  - `src/ui/views.rs:1205`: `ui.with_layout(Layout::right_to_left(Align::Min), |ui| { ... ghost_button("🏁  Benchmark") ... primary_button("+  New run") ... })`.
  - egui 0.31.1 `src/widgets/button.rs:368-370`: a button places its label with `ui.layout().align_size_within_rect(galley.size(), rect.shrink2(button_padding))`, so the parent layout's cross alignment (`Align::Min` = top) also aligns the label inside the button.
  - Correct sibling: `src/ui/views.rs:431` (top bar) uses `Layout::right_to_left(Align::Center)` with the same helpers, and its labels render centered.
  - Rendered: macOS screenshot of the Dashboard at 1360x860 (Retina 2x) shows the label of "+ Nouveau run" (FR) at the top of the button and centered labels in the top bar.
- Owner: `src/ui/views.rs` `hero_card`.
- Scope and affected surfaces: the two buttons of the Dashboard score card only.
- Uncertainty: none on the cause. Visually confirm that the buttons stay at the top right of the card.

## Design decision

Keep the buttons at the top right of the card, but lay them out in a fixed 34 pt high right-to-left row with centered cross alignment. The label is then centered inside each button, matching the top bar, without changing the button helpers.

## Reuse

- `theme::primary_button`, `theme::ghost_button` (unchanged).
- `Ui::allocate_ui_with_layout` + `Layout::right_to_left(Align::Center)`, already used in `src/ui/views.rs` (for example `views.rs:917`, `views.rs:1260` for `allocate_ui_with_layout`, `views.rs:431` for the right-to-left centered row).
- Exemplar: `src/ui/views.rs:431` (top bar button row).
- No new primitive.

## Changes

1. `src/ui/views.rs` (`hero_card`, line 1205)
   - Change: replace `ui.with_layout(Layout::right_to_left(Align::Min), |ui| { ... })` with `ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| { ... })`, keeping the closure body (Benchmark then New run, same actions) unchanged. Use `CONTROL_H`-style constant only if one equal to 34 exists; otherwise the literal 34.0 matches `min_size` in `theme.rs`.
   - Preserve: button order, actions (`NavTab::Bench`, `open_new_run`), position at the top right of the card, left column content (average score, delta).
   - Verify: both labels are vertically centered in their buttons; the buttons' top edges align with the "Average score" caption as before.

## Scope

- Inherit: Dashboard score card, all factories / single factory selection.
- Verify: card height unchanged; no overlap between the buttons and the left column at the 960 px minimum window width.
- Exclude: button helpers in `theme.rs`, horizontal button padding (separate, unexplained observation), other cards and screens.

## Validation

- Product: on the Dashboard, click "+ New run" (opens the new run modal) and "Benchmark" (switches to Benchmarks).
- Interface: EN and FR labels; with and without a selected factory; with no scored runs ("--") and with a score; default window size and 960x640 minimum.
- System: only the layout call changes; no new helper, no theme change.
- Repository: `cargo build` -> compiles; `cargo test --all-targets` -> same results as before (one pre-existing unrelated failure, `m5_headless_runner_rejects_invalid_transition`). `make clippy` has pre-existing failures: confirm none are added.

## Stop conditions

- Stop if the fixed 34 pt row clips the buttons or moves them below the left column: report instead of changing the button helpers.
- Stop if the same `Align::Min` label issue appears on other screens during validation: report the list rather than widening this change.

## Design documentation

- After acceptance and validation: none (no design docs in the repo).
