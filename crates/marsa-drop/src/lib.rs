//! Files dragged from a file manager onto the window, under Wayland.
//!
//! winit 0.30 reports dropped files on X11, Windows and macOS but not on
//! Wayland. There the compositor offers a drag only to the client that owns
//! the window, so this joins the window's own connection with a queue and a
//! `wl_data_device` of its own, on a thread of its own. Remove this crate
//! once winit reports drops on Wayland.

use std::path::PathBuf;

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
mod wayland;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
pub use wayland::{Listener, listen};

/// What a drag from another program does over the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drag {
    /// Files are over the window.
    Over,
    /// They left again, or the drag was called off.
    Left,
    /// These were let go over the window.
    Dropped(Vec<PathBuf>),
}
