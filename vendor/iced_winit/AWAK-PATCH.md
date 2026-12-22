# iced_winit 0.14.1, patched for awak

A copy of iced_winit 0.14.1 (MIT, see LICENSE; https://github.com/iced-rs/iced) with one
change, in `src/lib.rs` (`window::Action::Screenshot`): the interface is drawn
again just before the screenshot. iced draws text editors through weak
references, and each layout replaces an editor's buffer, so a screenshot taken
after a layout and before the next frame left out every text editor: Claude's
replies in awak (seen on macOS, 2026-12-22, in 9 of 20 `ui_screenshot`s). The
window itself always draws after a layout and was never affected.

Used through `[patch.crates-io]` in the workspace Cargo.toml.
