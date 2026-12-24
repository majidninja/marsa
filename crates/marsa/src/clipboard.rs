//! The clipboards egui does not reach: reading text for a middle-click
//! paste, and the X11 primary selection.
//!
//! egui only hands out clipboard text inside a Paste event and writes only
//! the regular clipboard. `arboard` (already in the build through
//! egui-winit) covers the rest. On Linux and the BSDs a middle click pastes
//! the primary selection, which a finished mouse selection fills; elsewhere
//! there is no primary selection and the regular clipboard is used.
//! Wayland is reached through XWayland (arboard's Wayland backend is not
//! enabled).

/// Text to paste on a middle click, if any can be read.
pub fn middle_click_text() -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    platform::read(&mut clipboard).filter(|text| !text.is_empty())
}

/// The regular clipboard's text, if any can be read (for a paste that does
/// not come from a Paste event, such as the command palette's).
pub fn text() -> Option<String> {
    let mut clipboard = arboard::Clipboard::new().ok()?;
    clipboard.get_text().ok().filter(|text| !text.is_empty())
}

/// Offer `text` as the primary selection (a no-op where there is none).
pub fn set_primary(text: String) {
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        platform::set_primary(&mut clipboard, text);
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
mod platform {
    use arboard::{Clipboard, GetExtLinux, LinuxClipboardKind, SetExtLinux};

    pub fn read(clipboard: &mut Clipboard) -> Option<String> {
        clipboard.get().clipboard(LinuxClipboardKind::Primary).text().ok()
    }

    pub fn set_primary(clipboard: &mut Clipboard, text: String) {
        let _ = clipboard.set().clipboard(LinuxClipboardKind::Primary).text(text);
    }
}

#[cfg(not(all(unix, not(any(target_os = "macos", target_os = "android")))))]
mod platform {
    use arboard::Clipboard;

    pub fn read(clipboard: &mut Clipboard) -> Option<String> {
        clipboard.get_text().ok()
    }

    pub fn set_primary(_clipboard: &mut Clipboard, _text: String) {}
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    /// Without a display (CI, the build machine) reading fails quietly
    /// instead of panicking; with one, whatever is there is returned. A read
    /// that blocks fails the test instead of hanging the run.
    #[test]
    fn reading_never_panics_or_blocks() {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = super::middle_click_text();
            let _ = done.send(());
        });
        let result = finished.recv_timeout(Duration::from_secs(20));
        assert!(result.is_ok(), "reading the clipboard did not return within 20 s");
    }
}
