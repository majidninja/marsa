//! Sessions opened lately, newest first, for the start page. Kept in
//! `recent.txt` beside `profiles.toml`, one per line: `profile<TAB>name` for
//! a saved session, `quick<TAB>line` for a quick connect line.

use std::path::PathBuf;

use marsa_core::ProfileFile;

/// How many sessions are remembered.
pub const KEEP: usize = 12;

/// A session that was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A saved profile, by name.
    Profile(String),
    /// A quick connect line, as typed.
    Quick(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recent {
    entries: Vec<Entry>,
}

impl Recent {
    /// Read the file's text; lines that mean nothing are skipped.
    pub fn parse(text: &str) -> Recent {
        let mut recent = Recent::default();
        for line in text.lines() {
            let entry = match line.split_once('\t') {
                Some(("profile", name)) if !name.is_empty() => Entry::Profile(name.to_owned()),
                Some(("quick", text)) if !text.trim().is_empty() => Entry::Quick(text.to_owned()),
                _ => continue,
            };
            if recent.entries.len() < KEEP && !recent.entries.contains(&entry) {
                recent.entries.push(entry);
            }
        }
        recent
    }

    /// The file's text.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for entry in &self.entries {
            let (kind, value) = match entry {
                Entry::Profile(name) => ("profile", name),
                Entry::Quick(line) => ("quick", line),
            };
            text.push_str(&format!("{kind}\t{value}\n"));
        }
        text
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Put `entry` first; an older copy goes, and the oldest beyond
    /// [`KEEP`]. Entries that could not be written on one line are ignored.
    pub fn push(&mut self, entry: Entry) {
        let value = match &entry {
            Entry::Profile(name) | Entry::Quick(name) => name,
        };
        if value.contains(['\n', '\r']) || value.trim().is_empty() {
            return;
        }
        self.entries.retain(|old| *old != entry);
        self.entries.insert(0, entry);
        self.entries.truncate(KEEP);
    }

    /// Follow a profile renamed (`to`) or deleted (`None`).
    pub fn rename(&mut self, from: &str, to: Option<&str>) {
        let old = Entry::Profile(from.to_owned());
        match to {
            Some(to) => {
                for entry in &mut self.entries {
                    if *entry == old {
                        *entry = Entry::Profile(to.to_owned());
                    }
                }
            }
            None => self.entries.retain(|entry| *entry != old),
        }
    }

    /// Forget every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Where the list is kept: beside the profile file.
    pub fn path() -> Option<PathBuf> {
        Some(ProfileFile::default_path()?.with_file_name("recent.txt"))
    }

    /// The saved list; empty when there is none or it cannot be read.
    pub fn load() -> Recent {
        let text = Recent::path().and_then(|path| std::fs::read_to_string(path).ok());
        Recent::parse(&text.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Entry {
        Entry::Profile(name.to_owned())
    }

    #[test]
    fn newest_first_without_copies_and_kept_short() {
        let mut recent = Recent::default();
        recent.push(profile("a"));
        recent.push(Entry::Quick("ssh me@b".to_owned()));
        recent.push(profile("a"));
        assert_eq!(recent.entries(), [profile("a"), Entry::Quick("ssh me@b".to_owned())]);
        for n in 0..20 {
            recent.push(profile(&n.to_string()));
        }
        assert_eq!(recent.entries().len(), KEEP);
        assert_eq!(recent.entries()[0], profile("19"));
        recent.push(profile("two\nlines"));
        recent.push(profile("  "));
        assert_eq!(recent.entries()[0], profile("19"));
    }

    #[test]
    fn round_trips_through_text_and_skips_bad_lines() {
        let mut recent = Recent::default();
        recent.push(Entry::Quick("serial /dev/ttyUSB0 115200".to_owned()));
        recent.push(profile("web 1"));
        let text = recent.to_text();
        assert_eq!(text, "profile\tweb 1\nquick\tserial /dev/ttyUSB0 115200\n");
        assert_eq!(Recent::parse(&text), recent);
        let messy = "junk\nprofile\t\nother\tx\nprofile\tweb 1\nprofile\tweb 1\n";
        assert_eq!(Recent::parse(messy).entries(), [profile("web 1")]);
    }

    #[test]
    fn follows_renamed_and_deleted_profiles() {
        let mut recent = Recent::parse("profile\ta\nprofile\tb\n");
        recent.rename("a", Some("c"));
        assert_eq!(recent.entries(), [profile("c"), profile("b")]);
        recent.rename("b", None);
        assert_eq!(recent.entries(), [profile("c")]);
        recent.clear();
        assert!(recent.entries().is_empty());
    }
}
