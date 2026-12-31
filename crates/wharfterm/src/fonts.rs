//! Find a bold monospace face, and faces for scripts egui's own fonts lack
//! (Arabic, Hebrew), installed on the system.
//!
//! egui ships only a regular monospace face (Hack) and covers few scripts.
//! Rather than bundling font files (and their licenses), the window loads
//! faces the operating system already has; without them, bold keeps
//! showing as the bright color only and other scripts as boxes. The paths
//! differ per platform, the API does not.

use std::path::Path;

/// A font file and the index of the face inside it (non-zero only for
/// collections such as `.ttc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub path: &'static str,
    pub index: u32,
}

const fn face(path: &'static str, index: u32) -> Candidate {
    Candidate { path, index }
}

/// Bold monospace faces to try, best first: Consolas Bold, Courier New Bold.
#[cfg(target_os = "windows")]
pub const CANDIDATES: &[Candidate] =
    &[face(r"C:\Windows\Fonts\consolab.ttf", 0), face(r"C:\Windows\Fonts\courbd.ttf", 0)];

/// Bold monospace faces to try, best first.
#[cfg(target_os = "macos")]
pub const CANDIDATES: &[Candidate] = &[
    face("/System/Library/Fonts/Supplemental/Courier New Bold.ttf", 0),
    face("/Library/Fonts/Courier New Bold.ttf", 0),
];

/// Bold monospace faces to try, best first. DejaVu Sans Mono comes first
/// because egui's Hack is derived from it and has the same advance width.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const CANDIDATES: &[Candidate] = &[
    face("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono-Bold.ttf", 0),
    face("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", 0),
    face("/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf", 0),
    face("/usr/share/fonts/dejavu/DejaVuSansMono-Bold.ttf", 0),
    face("/usr/local/share/fonts/DejaVuSansMono-Bold.ttf", 0),
    face("/usr/share/fonts/liberation-mono/LiberationMono-Bold.ttf", 0),
    face("/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf", 0),
    face("/usr/share/fonts/liberation/LiberationMono-Bold.ttf", 0),
];

/// Monospace faces with Arabic and Hebrew letters (and Arabic presentation
/// forms), tried after the terminal's own face for what it lacks. Courier
/// New has both on Windows and macOS.
#[cfg(target_os = "windows")]
pub const MONO_FALLBACKS: &[Candidate] = &[face(r"C:\Windows\Fonts\cour.ttf", 0)];

/// Monospace faces with Arabic and Hebrew letters, best first.
#[cfg(target_os = "macos")]
pub const MONO_FALLBACKS: &[Candidate] = &[
    face("/System/Library/Fonts/Supplemental/Courier New.ttf", 0),
    face("/Library/Fonts/Courier New.ttf", 0),
];

/// Monospace faces with Arabic letters (DejaVu Sans Mono: the same advance
/// width as Hack, so the grid stays straight) and Hebrew (Liberation Mono:
/// within 0.3% of it).
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const MONO_FALLBACKS: &[Candidate] = &[
    face("/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf", 0),
    face("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", 0),
    face("/usr/share/fonts/TTF/DejaVuSansMono.ttf", 0),
    face("/usr/share/fonts/dejavu/DejaVuSansMono.ttf", 0),
    face("/usr/local/share/fonts/DejaVuSansMono.ttf", 0),
    face("/usr/share/fonts/liberation-mono/LiberationMono-Regular.ttf", 0),
    face("/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf", 0),
    face("/usr/share/fonts/liberation/LiberationMono-Regular.ttf", 0),
];

/// Faces with Arabic and Hebrew for the rest of the window (session names,
/// tab titles), best first.
#[cfg(target_os = "windows")]
pub const UI_FALLBACKS: &[Candidate] =
    &[face(r"C:\Windows\Fonts\segoeui.ttf", 0), face(r"C:\Windows\Fonts\tahoma.ttf", 0)];

/// Faces with Arabic and Hebrew for the rest of the window, best first.
#[cfg(target_os = "macos")]
pub const UI_FALLBACKS: &[Candidate] =
    &[face("/System/Library/Fonts/Supplemental/Arial.ttf", 0), face("/Library/Fonts/Arial.ttf", 0)];

/// Faces with Arabic and Hebrew for the rest of the window, best first.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const UI_FALLBACKS: &[Candidate] = &[
    face("/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf", 0),
    face("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
    face("/usr/share/fonts/TTF/DejaVuSans.ttf", 0),
    face("/usr/share/fonts/dejavu/DejaVuSans.ttf", 0),
    face("/usr/local/share/fonts/DejaVuSans.ttf", 0),
];

/// Colour emoji fonts with bitmap glyphs (PNG in CBDT or sbix tables).
/// Windows' Segoe UI Emoji draws its colours as layered outlines (COLR),
/// which `emoji.rs` cannot read yet, so the list is empty there.
#[cfg(target_os = "windows")]
pub const EMOJI: &[Candidate] = &[];

/// Colour emoji fonts with bitmap glyphs: Apple Color Emoji (sbix).
#[cfg(target_os = "macos")]
pub const EMOJI: &[Candidate] = &[face("/System/Library/Fonts/Apple Color Emoji.ttc", 0)];

/// Colour emoji fonts with bitmap glyphs: Noto Color Emoji (CBDT), where
/// the main distributions put it.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub const EMOJI: &[Candidate] = &[
    face("/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf", 0),
    face("/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", 0),
    face("/usr/share/fonts/noto/NotoColorEmoji.ttf", 0),
    face("/usr/share/fonts/TTF/NotoColorEmoji.ttf", 0),
    face("/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf", 0),
    face("/usr/local/share/fonts/NotoColorEmoji.ttf", 0),
];

/// The first colour emoji font that can be read.
pub fn load_color_emoji() -> Option<Loaded> {
    first_font(EMOJI.iter().map(|c| (Path::new(c.path), c.index)))
}

/// A loaded font: its bytes and the face index.
#[derive(Debug)]
pub struct Loaded {
    pub bytes: Vec<u8>,
    pub index: u32,
}

/// The first candidate that can be read and looks like a TrueType/OpenType
/// font or collection.
pub fn load_bold_mono() -> Option<Loaded> {
    first_font(CANDIDATES.iter().map(|c| (Path::new(c.path), c.index)))
}

/// Every monospace face for other scripts that can be read, in order.
pub fn load_mono_fallbacks() -> Vec<Loaded> {
    every_font(MONO_FALLBACKS)
}

/// Every face for other scripts in the window's text that can be read.
pub fn load_ui_fallbacks() -> Vec<Loaded> {
    every_font(UI_FALLBACKS)
}

fn every_font(candidates: &[Candidate]) -> Vec<Loaded> {
    let one = |c: &Candidate| first_font([(Path::new(c.path), c.index)]);
    candidates.iter().filter_map(one).collect()
}

/// A font file the user chose (its first face). The error says why it
/// cannot be used.
pub fn load_file(path: &Path) -> Result<Loaded, String> {
    let shown = path.display();
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read the font {shown}: {e}"))?;
    if !looks_like_font(&bytes) {
        return Err(format!("{shown} is not a TrueType or OpenType font"));
    }
    Ok(Loaded { bytes, index: 0 })
}

fn first_font<'a>(candidates: impl IntoIterator<Item = (&'a Path, u32)>) -> Option<Loaded> {
    candidates.into_iter().find_map(|(path, index)| {
        let bytes = std::fs::read(path).ok()?;
        looks_like_font(&bytes).then_some(Loaded { bytes, index })
    })
}

/// True if the data starts with an sfnt or font collection tag. egui panics
/// on data it cannot parse, so anything else is skipped.
fn looks_like_font(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some([0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_has_absolute_candidates() {
        assert!(!CANDIDATES.is_empty());
        for list in [CANDIDATES, MONO_FALLBACKS, UI_FALLBACKS] {
            assert!(!list.is_empty());
            assert!(list.iter().all(|c| Path::new(c.path).is_absolute()));
        }
    }

    #[test]
    fn font_tags() {
        assert!(looks_like_font(&[0, 1, 0, 0, 9]));
        assert!(looks_like_font(b"OTTO...."));
        assert!(looks_like_font(b"ttcf"));
        assert!(!looks_like_font(b"<html>"));
        assert!(!looks_like_font(&[0, 1]));
    }

    #[test]
    fn skips_missing_and_non_font_files() {
        let dir = std::env::temp_dir().join(format!("wharfterm-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.ttf");
        let text = dir.join("text.ttf");
        let font = dir.join("font.ttc");
        std::fs::write(&text, b"not a font").unwrap();
        std::fs::write(&font, b"ttcf rest").unwrap();
        let candidates = [(missing.as_path(), 0), (text.as_path(), 0), (font.as_path(), 1)];
        let loaded = first_font(candidates).unwrap();
        assert_eq!(loaded.bytes, b"ttcf rest");
        assert_eq!(loaded.index, 1);
        assert!(first_font([(missing.as_path(), 0)]).is_none());
        assert_eq!(load_file(&font).unwrap().bytes, b"ttcf rest");
        assert!(load_file(&text).unwrap_err().contains("not a TrueType"));
        assert!(load_file(&missing).unwrap_err().starts_with("Cannot read the font"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
