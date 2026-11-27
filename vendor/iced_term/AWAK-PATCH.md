# iced_term 0.8.0, patched for awak

A copy of iced_term 0.8.0 (MIT, see LICENSE) with one change, in
`src/backend.rs` (`EventProxy::send_event`): the terminal's reader thread no
longer waits on a full event channel while it holds the terminal lock. That
wait could freeze the whole window (seen on macOS, 2026-11-27): the UI needs
the same lock to empty the channel. Redraw hints are dropped when the channel
is full; the terminal's end is still delivered.

Used through `[patch.crates-io]` in the workspace Cargo.toml.
