//! The window's opt-in check for a newer release: one request off the UI
//! thread at start (when `[updates] check` is on) or when the user turns it
//! on, and a sidebar notice with the release page. Nothing is downloaded.

use std::sync::mpsc;

use eframe::egui;
use tokio::runtime::Handle;
use wharfterm_core::update::{self, Release};

/// What a check found, and whether the user asked for it just now (then
/// "nothing newer" and errors are shown too; at start they stay quiet).
pub type Found = (wharfterm_core::Result<Option<Release>>, bool);

/// Asks for the latest release in the background; the answer arrives on
/// `sender` and wakes the window.
pub fn start(runtime: &Handle, ctx: &egui::Context, sender: mpsc::Sender<Found>, asked: bool) {
    let ctx = ctx.clone();
    runtime.spawn_blocking(move || {
        // The window may be gone; then nobody needs the answer.
        _ = sender.send((update::latest(update::LATEST_URL), asked));
        ctx.request_repaint();
    });
}

/// The notice to show for an answer, if any.
pub fn notice(running: &str, (result, asked): Found) -> Option<String> {
    match result {
        Ok(Some(release)) => match update::newer(running, &release.tag) {
            Some(_) => Some(format!("Wharfterm {} is available: {}", release.tag, release.url)),
            None => asked.then(|| format!("Wharfterm {running} is the newest release")),
        },
        Ok(None) => asked.then(|| "No Wharfterm release has been published yet".to_owned()),
        Err(e) => asked.then(|| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> wharfterm_core::Result<Option<Release>> {
        Ok(Some(Release { tag: tag.into(), url: format!("https://example.invalid/{tag}") }))
    }

    #[test]
    fn a_newer_release_is_always_shown() {
        for asked in [false, true] {
            assert_eq!(
                notice("0.1.0", (release("v0.2.0"), asked)).as_deref(),
                Some("Wharfterm v0.2.0 is available: https://example.invalid/v0.2.0")
            );
        }
    }

    #[test]
    fn the_rest_is_shown_only_when_asked() {
        let error = || Err(wharfterm_core::Error::Update("connection refused".into()));
        assert_eq!(notice("0.2.0", (release("v0.2.0"), false)), None);
        assert_eq!(notice("0.2.0", (Ok(None), false)), None);
        assert_eq!(notice("0.2.0", (error(), false)), None);
        assert_eq!(
            notice("0.2.0", (release("v0.1.0"), true)).as_deref(),
            Some("Wharfterm 0.2.0 is the newest release")
        );
        assert_eq!(
            notice("0.2.0", (Ok(None), true)).as_deref(),
            Some("No Wharfterm release has been published yet")
        );
        assert_eq!(
            notice("0.2.0", (error(), true)).as_deref(),
            Some("update check: connection refused")
        );
    }
}
