//! Names chosen by the far side, before they name a file on this computer.
//!
//! A server lists what it likes, and a sending program announces what it
//! likes: a name with a path in it would put the file somewhere else.

/// Device names of Windows: a file called so (with any ending) is the device.
const DEVICES: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Whether `name` is one file name on every system: not empty, not `.` or
/// `..`, no path separators (either platform's), drive colons or control
/// characters, not a Windows device and nothing Windows would trim.
pub fn is_plain(name: &str) -> bool {
    let odd = |c: char| matches!(c, '/' | '\\' | ':') || c.is_control();
    !(name.is_empty() || name == "." || name == ".." || name.contains(odd))
        && !is_device(name)
        && !name.ends_with(['.', ' '])
}

fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ');
    DEVICES.iter().any(|device| stem.eq_ignore_ascii_case(device))
}

/// `name` as one file name of this computer, whatever it was: characters
/// that would lead elsewhere become `_`. On Unix a name stays as the server
/// has it unless it has a `/` or NUL (which no real file name has); on
/// Windows everything that system gives a meaning to is replaced too.
pub fn plain(name: &str) -> String {
    plain_for(name, cfg!(windows))
}

fn plain_for(name: &str, windows: bool) -> String {
    let bad = |c: char| match c {
        '/' | '\0' => true,
        '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => windows,
        c => windows && c.is_control(),
    };
    let mut plain: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    if windows {
        plain.truncate(plain.trim_end_matches(['.', ' ']).len());
        if is_device(&plain) {
            plain.insert(0, '_');
        }
    }
    match plain.as_str() {
        "" | "." | ".." => "_".to_owned(),
        _ => plain,
    }
}

/// A new file for `name` in `folder`: never one that is there already, so
/// what the far side sends replaces nothing. A taken name gets a number,
/// `notes (1).txt`.
pub async fn create_new(
    folder: &std::path::Path,
    name: &str,
) -> std::io::Result<(std::path::PathBuf, tokio::fs::File)> {
    let (stem, ending) = match name.rsplit_once('.') {
        Some((stem, ending)) if !stem.is_empty() => (stem, format!(".{ending}")),
        _ => (name, String::new()),
    };
    let mut number = 0;
    loop {
        let path = match number {
            0 => folder.join(name),
            n => folder.join(format!("{stem} ({n}){ending}")),
        };
        let mut options = tokio::fs::OpenOptions::new();
        match options.write(true).create_new(true).open(&path).await {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && number < 10_000 => {
                number += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_new_file_replaces_nothing() {
        let folder = std::env::temp_dir().join(format!("wharfterm-new-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(".bashrc"), b"mine").unwrap();
        std::fs::write(folder.join("a.tar.gz"), b"mine").unwrap();
        let (first, _) = create_new(&folder, ".bashrc").await.unwrap();
        let (second, _) = create_new(&folder, ".bashrc").await.unwrap();
        let (third, _) = create_new(&folder, "a.tar.gz").await.unwrap();
        let (fourth, _) = create_new(&folder, "new.txt").await.unwrap();
        assert_eq!(first, folder.join(".bashrc (1)"));
        assert_eq!(second, folder.join(".bashrc (2)"));
        assert_eq!(third, folder.join("a.tar (1).gz"));
        assert_eq!(fourth, folder.join("new.txt"));
        assert_eq!(std::fs::read(folder.join(".bashrc")).unwrap(), b"mine");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn names_with_a_path_in_them_are_not_plain() {
        for name in ["", ".", "..", "a/b", "../x", "/etc/passwd", "a\\b", "C:x", "a\nb", "a\0"] {
            assert!(!is_plain(name), "{name:?}");
        }
        for name in ["notes.txt", ".bashrc", "a b", "..x", "console.log"] {
            assert!(is_plain(name), "{name:?}");
        }
    }

    #[test]
    fn windows_devices_are_not_plain() {
        for name in ["CON", "nul", "com1.txt", "LPT9.tar.gz", "aux ", "name.", "name "] {
            assert!(!is_plain(name), "{name:?}");
        }
    }

    #[test]
    fn a_made_plain_name_stays_in_its_folder() {
        assert_eq!(
            plain_for("../../.config/autostart/x.desktop", false),
            ".._.._.config_autostart_x.desktop"
        );
        assert_eq!(plain_for("/etc/passwd", false), "_etc_passwd");
        assert_eq!(plain_for("..", false), "_");
        assert_eq!(plain_for("", false), "_");
        // On Unix these are ordinary names.
        assert_eq!(plain_for("log-12:00.txt", false), "log-12:00.txt");
        assert_eq!(plain_for("a\\b", false), "a\\b");
        assert_eq!(plain_for("..\\..\\x.bat", true), ".._.._x.bat");
        assert_eq!(plain_for("C:evil", true), "C_evil");
        assert_eq!(plain_for("con.txt", true), "_con.txt");
        assert_eq!(plain_for("name. .", true), "name");
        assert_eq!(plain_for("...", true), "_");
        for name in ["../a", "a/../../b", "/x", ".."] {
            let plain = plain_for(name, false);
            assert!(!plain.contains('/') && plain != ".." && plain != ".", "{plain}");
        }
    }
}
