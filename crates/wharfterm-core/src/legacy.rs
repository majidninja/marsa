//! What versions before 0.5 left on a computer, when the app had another
//! name: settings, session logs, saved passwords and export files.
//!
//! This is the only file that spells the old name. Delete it, and the three
//! places that call it, once nobody upgrades from 0.4 any more.

use std::path::Path;

use directories::ProjectDirs;

use crate::profile::{CONFIG_DIR_VAR, FILE_NAME};

/// The name of the app before 0.5: its directories and its entries in the
/// credential store were filed under it.
pub const NAME: &str = "marsa";

/// How an export file made before 0.5 begins, up to its version number.
pub const BUNDLE_PREFIX: &[u8] = b"MARSA-BUNDLE ";

/// Moves the settings and the session logs of a version before 0.5 to where
/// this version looks for them. Call it once at start, before anything is
/// read. Nothing is moved onto settings or logs that already exist, and a
/// move that fails leaves everything where it was.
///
/// Blocking disk access, a few renames at most.
pub fn adopt() {
    let (Some(old), Some(new)) =
        (ProjectDirs::from("", "", NAME), ProjectDirs::from("", "", "wharfterm"))
    else {
        return;
    };
    // Someone who names the directory keeps it.
    let named = std::env::var_os(CONFIG_DIR_VAR).is_some_and(|dir| !dir.is_empty());
    if !named && move_dir(old.config_dir(), new.config_dir()) {
        rename_values(&new.config_dir().join(FILE_NAME));
    }
    // One directory holds both on macOS: it has moved already.
    if old.data_dir() != old.config_dir() {
        move_dir(old.data_dir(), new.data_dir());
    }
}

/// Moves the directory `old` to `new` unless `new` exists; true if it moved.
/// An old parent directory left empty and named after the old app goes too
/// (Windows keeps `config` and `data` inside one).
fn move_dir(old: &Path, new: &Path) -> bool {
    if !old.is_dir() || new.exists() {
        return false;
    }
    if let Some(parent) = new.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    if std::fs::rename(old, new).is_err() {
        return false;
    }
    if let Some(parent) = old.parent()
        && parent.file_name().is_some_and(|name| name == NAME)
    {
        // Fails, as it should, while the other directory is still in it.
        let _ = std::fs::remove_dir(parent);
    }
    true
}

/// Rewrites the one setting whose value was the old name: the colour scheme.
fn rename_values(profiles: &Path) {
    let Ok(text) = std::fs::read_to_string(profiles) else {
        return;
    };
    if let Some(renamed) = renamed_values(&text) {
        let _ = std::fs::write(profiles, renamed);
    }
}

/// `text` with `colors = "<old name>"` naming today's scheme instead, or
/// `None` if no line says so.
fn renamed_values(text: &str) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.split_inclusive('\n') {
        let mut words = line.split('=');
        let key = words.next().unwrap_or_default().trim();
        let value = words.next().unwrap_or_default().trim();
        let old = value.trim_matches('"') == NAME && value.starts_with('"');
        if key == "colors" && old && words.next().is_none() {
            let end = if line.ends_with("\r\n") {
                "\r\n"
            } else if line.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            out.push_str("colors = \"wharfterm\"");
            out.push_str(end);
            changed = true;
        } else {
            out.push_str(line);
        }
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wharfterm-adopt-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_old_directory_moves_with_its_files() {
        let dir = scratch("moves");
        let old = dir.join(NAME).join("config");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(FILE_NAME), "[[profile]]\n").unwrap();
        let new = dir.join("wharfterm").join("config");

        assert!(move_dir(&old, &new));
        assert_eq!(std::fs::read_to_string(new.join(FILE_NAME)).unwrap(), "[[profile]]\n");
        assert!(!dir.join(NAME).exists(), "the empty old parent stays behind");
        // A second start finds nothing to do.
        assert!(!move_dir(&old, &new));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_is_moved_onto_what_exists() {
        let dir = scratch("exists");
        let (old, new) = (dir.join(NAME), dir.join("wharfterm"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(old.join(FILE_NAME), "old").unwrap();
        std::fs::write(new.join(FILE_NAME), "new").unwrap();

        assert!(!move_dir(&old, &new));
        assert_eq!(std::fs::read_to_string(new.join(FILE_NAME)).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(old.join(FILE_NAME)).unwrap(), "old");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_old_parent_with_something_left_in_it_stays() {
        let dir = scratch("parent");
        let old = dir.join(NAME);
        std::fs::create_dir_all(old.join("config")).unwrap();
        std::fs::create_dir_all(old.join("data")).unwrap();

        assert!(move_dir(&old.join("config"), &dir.join("wharfterm").join("config")));
        assert!(old.join("data").is_dir());
        assert!(move_dir(&old.join("data"), &dir.join("wharfterm").join("data")));
        assert!(!old.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_colour_scheme_is_renamed() {
        let old = format!("[appearance]\ncolors = \"{NAME}\"\r\nfont = \"{NAME}\"\n");
        let new = format!("[appearance]\ncolors = \"wharfterm\"\r\nfont = \"{NAME}\"\n");
        assert_eq!(renamed_values(&old), Some(new));
        assert_eq!(
            renamed_values(&format!("colors=\"{NAME}\"")).unwrap(),
            "colors = \"wharfterm\""
        );
        assert_eq!(renamed_values("colors = \"xterm\"\n"), None);
        assert_eq!(renamed_values(&format!("name = \"colors = {NAME}\"\n")), None);
        assert_eq!(renamed_values(""), None);
    }
}
