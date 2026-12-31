//! Keyboard shortcuts: key chords (`Ctrl+Shift+T`) and which command each
//! runs, from the built-in defaults and the user's `[keys]` table
//! (`"Ctrl+Shift+T" = "new-tab"`, `"Ctrl+Shift+W" = "none"` to leave the
//! key to the program in the pane).
//!
//! A user's chord replaces the default command on that chord; the
//! command's own default chord keeps working unless it is freed or taken.

use std::collections::BTreeMap;
use std::fmt;

use eframe::egui::{self, Key};

use crate::palette::{ALL, Command};

/// Modifiers and one key, as written in `[keys]` and shown in menus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The macOS Command key.
    pub cmd: bool,
    pub key: Key,
}

impl Chord {
    /// Read `Ctrl+Shift+T`: modifiers in any order and case (`Ctrl` or
    /// `Control`, `Alt` or `Option`, `Shift`, `Cmd` or `Command`), then a
    /// key as egui names it (`T`, `5`, `F2`, `Left`, `PageUp`, `Space`...).
    pub fn parse(text: &str) -> Result<Chord, String> {
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let Some((key, modifiers)) = parts.split_last() else { unreachable!() };
        if key.is_empty() {
            return Err(format!("\"{text}\" names no key"));
        }
        let key = Key::from_name(key).ok_or_else(|| format!("\"{key}\" is not a key"))?;
        let mut chord = Chord { ctrl: false, alt: false, shift: false, cmd: false, key };
        for modifier in modifiers {
            let flag = match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut chord.ctrl,
                "alt" | "option" => &mut chord.alt,
                "shift" => &mut chord.shift,
                "cmd" | "command" => &mut chord.cmd,
                _ => return Err(format!("\"{modifier}\" is not Ctrl, Alt, Shift or Cmd")),
            };
            if *flag {
                return Err(format!("\"{modifier}\" is written twice"));
            }
            *flag = true;
        }
        Ok(chord)
    }

    /// The chord behind a clipboard event: egui turns Ctrl/Cmd with C, X
    /// and V into Copy, Cut and Paste and reports no key press for them.
    pub fn from_clipboard_event(event: &egui::Event, modifiers: egui::Modifiers) -> Option<Chord> {
        let key = match event {
            egui::Event::Copy => Key::C,
            egui::Event::Cut => Key::X,
            egui::Event::Paste(_) => Key::V,
            _ => return None,
        };
        let pressed =
            egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
        Chord::from_event(&pressed)
    }

    /// The chord a key press makes; `None` for other events and releases.
    pub fn from_event(event: &egui::Event) -> Option<Chord> {
        match event {
            egui::Event::Key { key, pressed: true, modifiers, .. } => Some(Chord {
                ctrl: modifiers.ctrl,
                alt: modifiers.alt,
                shift: modifiers.shift,
                cmd: modifiers.mac_cmd,
                key: *key,
            }),
            _ => None,
        }
    }

    /// Typing needs this key (letters, Enter, arrows... without Ctrl, Alt
    /// or Cmd), so the shortcuts page does not take it; F1-F12 are free.
    pub fn is_typing(&self) -> bool {
        use Key::*;
        let function =
            matches!(self.key, F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12);
        !(self.ctrl || self.alt || self.cmd || function)
    }
}

/// The usual spelling: `Ctrl+Alt+Shift+Cmd+Key`.
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names =
            [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.cmd, "Cmd")];
        for (_, name) in names.iter().filter(|(on, _)| *on) {
            write!(f, "{name}+")?;
        }
        f.write_str(self.key.name())
    }
}

/// Something wrong in `[keys]`; the entry is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The chord cannot be read.
    BadChord { chord: String, why: String },
    /// No command has this id.
    UnknownCommand { chord: String, command: String },
    /// Two entries are the same chord spelled differently; the first wins.
    Conflict { chord: String, kept: String, dropped: String },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::BadChord { chord, why } => write!(f, "[keys] \"{chord}\": {why}"),
            Problem::UnknownCommand { chord, command } => {
                write!(f, "[keys] \"{chord}\": there is no command \"{command}\"")
            }
            Problem::Conflict { chord, kept, dropped } => {
                write!(f, "[keys] \"{dropped}\" is the same keys as \"{kept}\" ({chord}); left out")
            }
        }
    }
}

/// Which command each chord runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    /// The user's bindings first, then the defaults left.
    bindings: Vec<(Chord, Command)>,
    /// Chords the user gave back to the program in the pane.
    freed: Vec<Chord>,
    /// Chords that open the command palette: the user's, then the default.
    palette: Vec<Chord>,
    /// The macOS defaults (Cmd) rather than the others (Ctrl+Shift).
    mac: bool,
}

/// What a `[keys]` entry does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Free,
    Run(Command),
    Palette,
}

impl Keymap {
    /// Whether these are the macOS keys.
    pub fn mac(&self) -> bool {
        self.mac
    }

    /// The keys shown for the command palette (`palette` in `[keys]`; not
    /// a command itself): the user's if they gave one.
    pub fn palette_keys(&self) -> Option<String> {
        self.palette.first().map(ToString::to_string)
    }

    /// `chord` opens or closes the command palette.
    pub fn is_palette(&self, chord: Chord) -> bool {
        self.palette.contains(&chord)
    }

    /// The built-in shortcuts; `mac` picks the macOS ones.
    pub fn defaults(mac: bool) -> Keymap {
        let bindings = ALL
            .iter()
            .filter_map(|&command| {
                let text = command.shortcut(mac)?;
                Some((Chord::parse(&text).expect("a built-in shortcut reads"), command))
            })
            .collect();
        let palette = Chord::parse(if mac { "Cmd+P" } else { "Ctrl+Shift+P" });
        let palette = vec![palette.expect("the palette's shortcut reads")];
        Keymap { bindings, freed: Vec::new(), palette, mac }
    }

    /// The defaults with the user's `[keys]` on top, and what was wrong.
    pub fn new(mac: bool, keys: &BTreeMap<String, String>) -> (Keymap, Vec<Problem>) {
        let mut problems = Vec::new();
        let mut user: Vec<(Chord, &str, Does)> = Vec::new();
        for (text, target) in keys {
            let chord = match Chord::parse(text) {
                Ok(chord) => chord,
                Err(why) => {
                    problems.push(Problem::BadChord { chord: text.clone(), why });
                    continue;
                }
            };
            let does = match target.trim() {
                "none" => Does::Free,
                "palette" => Does::Palette,
                id => match Command::from_id(id) {
                    Some(command) => Does::Run(command),
                    None => {
                        let command = id.to_owned();
                        problems.push(Problem::UnknownCommand { chord: text.clone(), command });
                        continue;
                    }
                },
            };
            if let Some((_, kept, _)) = user.iter().find(|(seen, _, _)| *seen == chord) {
                let (kept, dropped) = (kept.to_string(), text.clone());
                problems.push(Problem::Conflict { chord: chord.to_string(), kept, dropped });
                continue;
            }
            user.push((chord, text, does));
        }
        let doing = |wanted: fn(Does) -> bool| {
            user.iter().filter(move |(_, _, does)| wanted(*does)).map(|(chord, _, _)| *chord)
        };
        let mut bindings: Vec<(Chord, Command)> = user
            .iter()
            .filter_map(|&(chord, _, does)| match does {
                Does::Run(command) => Some((chord, command)),
                _ => None,
            })
            .collect();
        let taken = |chord: &Chord| user.iter().any(|(seen, _, _)| seen == chord);
        let defaults = Keymap::defaults(mac);
        bindings.extend(defaults.bindings.into_iter().filter(|(chord, _)| !taken(chord)));
        let mut palette: Vec<Chord> = doing(|does| does == Does::Palette).collect();
        palette.extend(defaults.palette.into_iter().filter(|chord| !taken(chord)));
        let freed = doing(|does| does == Does::Free).collect();
        (Keymap { bindings, freed, palette, mac }, problems)
    }

    /// The command `chord` runs, if any.
    pub fn command(&self, chord: Chord) -> Option<Command> {
        self.bindings.iter().find(|(seen, _)| *seen == chord).map(|(_, command)| *command)
    }

    /// The chord shown for `command`: the user's if they gave one.
    pub fn chord(&self, command: Command) -> Option<Chord> {
        self.bindings.iter().find(|(_, seen)| *seen == command).map(|(chord, _)| *chord)
    }

    /// The user gave `chord` back to the program in the pane.
    pub fn is_freed(&self, chord: Chord) -> bool {
        self.freed.contains(&chord)
    }
}

/// The `[keys]` name of the command palette, which is not a `Command`.
pub const PALETTE: &str = "palette";

/// One line of the shortcuts page: a command (or the palette) and its keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// `Command::id`, or [`PALETTE`].
    pub id: &'static str,
    pub label: &'static str,
    /// The keys it has with `[keys]` applied, if any.
    pub keys: Option<String>,
    /// The built-in keys, if any.
    pub default: Option<String>,
}

impl Row {
    /// `[keys]` changed this row's keys.
    pub fn changed(&self) -> bool {
        self.keys != self.default
    }

    /// `filter` (any case) is in the label, the keys or the id.
    pub fn matches(&self, filter: &str) -> bool {
        let filter = filter.trim().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&filter);
        has(self.label) || has(self.id) || self.keys.as_deref().is_some_and(has)
    }
}

/// Every command and the palette with their keys under `keys`, in the
/// palette's order (the palette first).
pub fn rows(mac: bool, keys: &BTreeMap<String, String>) -> Vec<Row> {
    let (user, _) = Keymap::new(mac, keys);
    let defaults = Keymap::defaults(mac);
    let palette = Row {
        id: PALETTE,
        label: "Command palette",
        keys: user.palette_keys(),
        default: defaults.palette_keys(),
    };
    let commands = ALL.iter().map(|&command| Row {
        id: command.id(),
        label: command.label(),
        keys: user.chord(command).map(|chord| chord.to_string()),
        default: defaults.chord(command).map(|chord| chord.to_string()),
    });
    std::iter::once(palette).chain(commands).collect()
}

/// Take out of `keys` what changed `id`'s keys: its own entries and any
/// entry on its built-in chord (freeing it or giving it to another command).
pub fn reset(keys: &mut BTreeMap<String, String>, mac: bool, id: &str) {
    let default = default_chord(mac, id);
    keys.retain(|chord, target| {
        target.trim() != id && (default.is_none() || Chord::parse(chord).ok() != default)
    });
}

/// The built-in chord of `id` (a command id or [`PALETTE`]).
fn default_chord(mac: bool, id: &str) -> Option<Chord> {
    let defaults = Keymap::defaults(mac);
    match Command::from_id(id) {
        Some(command) => defaults.chord(command),
        None if id == PALETTE => defaults.palette.first().copied(),
        None => None,
    }
}

/// Give `id` the keys `chord` in `keys`, or no keys (`None`): its former
/// entries go, as does whatever `chord` did before, and its built-in
/// chord is left to the program in the pane unless something else has it.
pub fn set(keys: &mut BTreeMap<String, String>, mac: bool, id: &str, chord: Option<Chord>) {
    keys.retain(|text, target| {
        target.trim() != id && (chord.is_none() || Chord::parse(text).ok() != chord)
    });
    if let Some(default) = default_chord(mac, id).filter(|default| Some(*default) != chord) {
        let taken = keys.keys().any(|text| Chord::parse(text).ok() == Some(default));
        if !taken {
            keys.insert(default.to_string(), "none".to_owned());
        }
    }
    // Its built-in keys need no entry once nothing else has them.
    if let Some(chord) = chord.filter(|chord| default_chord(mac, id) != Some(*chord)) {
        keys.insert(chord.to_string(), id.to_owned());
    }
}

/// The name of what runs on `chord` under `keys` other than `id` (a
/// command's label or the palette), which would lose it to `id`.
pub fn holder(
    mac: bool,
    keys: &BTreeMap<String, String>,
    chord: Chord,
    id: &str,
) -> Option<&'static str> {
    let (keymap, _) = Keymap::new(mac, keys);
    if keymap.is_palette(chord) {
        return (id != PALETTE).then_some("Command palette");
    }
    let command = keymap.command(chord)?;
    (command.id() != id).then(|| command.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_moves_a_command_to_new_keys_and_frees_the_old_ones() {
        let mut user = BTreeMap::new();
        set(&mut user, false, "new-tab", Some(chord("F5")));
        assert_eq!(user, keys(&[("Ctrl+Shift+T", "none"), ("F5", "new-tab")]));
        let (keymap, problems) = Keymap::new(false, &user);
        assert!(problems.is_empty());
        assert_eq!(keymap.command(chord("F5")), Some(Command::NewTab));
        assert!(keymap.is_freed(chord("Ctrl+Shift+T")));
        // Back on its built-in keys: nothing left in `[keys]`.
        set(&mut user, false, "new-tab", Some(chord("ctrl+shift+t")));
        assert!(user.is_empty(), "{user:?}");
        // Taking Copy's keys: Copy is named first, then loses them.
        assert_eq!(holder(false, &user, chord("Ctrl+Shift+C"), "find"), Some("Copy selection"));
        assert_eq!(holder(false, &user, chord("Ctrl+Shift+T"), "new-tab"), None);
        assert_eq!(holder(false, &user, chord("Ctrl+Shift+P"), "find"), Some("Command palette"));
        assert_eq!(holder(false, &user, chord("F7"), "find"), None);
        set(&mut user, false, "find", Some(chord("Ctrl+Shift+C")));
        let (keymap, _) = Keymap::new(false, &user);
        assert_eq!(keymap.command(chord("Ctrl+Shift+C")), Some(Command::Find));
        assert_eq!(keymap.chord(Command::Copy), None);
        assert!(chord("A").is_typing() && chord("Shift+Up").is_typing());
        assert!(!chord("F5").is_typing() && !chord("Ctrl+A").is_typing());
        // No keys at all: the built-in one goes to the program.
        let mut user = BTreeMap::new();
        set(&mut user, false, PALETTE, None);
        assert_eq!(user, keys(&[("Ctrl+Shift+P", "none")]));
        assert_eq!(Keymap::new(false, &user).0.palette_keys(), None);
    }

    #[test]
    fn rows_show_the_users_keys_and_reset_brings_back_the_defaults() {
        let mut user = keys(&[
            ("F5", "new-tab"),
            ("ctrl+shift+t", "none"),
            ("Ctrl+Shift+P", "find"),
            ("F12", "palette"),
            ("F9", "split-side-by-side"),
        ]);
        let row = |user: &BTreeMap<String, String>, id: &str| {
            rows(false, user).into_iter().find(|row| row.id == id).expect(id)
        };
        let new_tab = row(&user, "new-tab");
        assert_eq!(new_tab.keys.as_deref(), Some("F5"));
        assert_eq!(new_tab.default.as_deref(), Some("Ctrl+Shift+T"));
        assert!(new_tab.changed());
        assert!(new_tab.matches("f5") && new_tab.matches("NEW") && !new_tab.matches("split"));
        let palette = row(&user, PALETTE);
        assert_eq!(palette.keys.as_deref(), Some("F12"));
        assert_eq!(rows(false, &user)[0].id, PALETTE);
        assert!(!row(&user, "split-above-below").changed());

        reset(&mut user, false, "new-tab");
        assert!(!row(&user, "new-tab").changed(), "{user:?}");
        reset(&mut user, false, PALETTE);
        assert!(!row(&user, PALETTE).changed(), "{user:?}");
        assert_eq!(user, keys(&[("F9", "split-side-by-side")]));
        assert_eq!(rows(false, &BTreeMap::new()).len(), ALL.len() + 1);
        assert!(rows(false, &BTreeMap::new()).iter().all(|row| !row.changed()));
    }

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect(text)
    }

    fn keys(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn chords_read_in_any_order_and_case_and_print_one_way() {
        let read = chord("shift+control+t");
        assert_eq!(read, Chord { ctrl: true, alt: false, shift: true, cmd: false, key: Key::T });
        assert_eq!(read.to_string(), "Ctrl+Shift+T");
        assert_eq!(chord("Option + Shift + Left").to_string(), "Alt+Shift+Left");
        assert_eq!(chord("Command+F2").to_string(), "Cmd+F2");
        assert_eq!(chord("PageDown").to_string(), "PageDown");
        for text in ["Ctrl+Shift+PageUp", "Alt+Up", "Cmd+T", "Ctrl+5", "Ctrl+Space"] {
            assert_eq!(chord(text).to_string(), text);
        }
    }

    #[test]
    fn key_presses_make_chords() {
        let press = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let ctrl_shift =
            egui::Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
        assert_eq!(Chord::from_event(&press(Key::T, ctrl_shift)), Some(chord("Ctrl+Shift+T")));
        let cmd = egui::Modifiers { mac_cmd: true, command: true, ..Default::default() };
        assert_eq!(Chord::from_event(&press(Key::T, cmd)), Some(chord("Cmd+T")));
        assert_eq!(Chord::from_event(&press(Key::F2, egui::Modifiers::NONE)), Some(chord("F2")));
        let released = egui::Event::Key {
            key: Key::T,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: ctrl_shift,
        };
        assert_eq!(Chord::from_event(&released), None);
        assert_eq!(Chord::from_event(&egui::Event::Copy), None);
        let copy = Chord::from_clipboard_event(&egui::Event::Copy, ctrl_shift);
        assert_eq!(copy, Some(chord("Ctrl+Shift+C")));
        let paste = Chord::from_clipboard_event(&egui::Event::Paste("x".into()), cmd);
        assert_eq!(paste, Some(chord("Cmd+V")));
        let ctrl = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        assert_eq!(Chord::from_clipboard_event(&egui::Event::Cut, ctrl), Some(chord("Ctrl+X")));
        assert_eq!(Chord::from_clipboard_event(&press(Key::C, ctrl), ctrl), None);
    }

    #[test]
    fn bad_chords_say_why() {
        assert!(Chord::parse("").unwrap_err().contains("names no key"));
        assert!(Chord::parse("Ctrl+").unwrap_err().contains("names no key"));
        assert!(Chord::parse("Ctrl+Banana").unwrap_err().contains("\"Banana\" is not a key"));
        assert!(Chord::parse("Hyper+T").unwrap_err().contains("not Ctrl, Alt, Shift or Cmd"));
        assert!(Chord::parse("Ctrl+ctrl+T").unwrap_err().contains("twice"));
    }

    #[test]
    fn every_command_has_its_own_id() {
        for &command in ALL {
            assert_eq!(Command::from_id(command.id()), Some(command));
            let id = command.id();
            assert!(id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'), "{id}");
        }
        assert_eq!(Command::from_id("New tab"), None);
    }

    #[test]
    fn defaults_read_and_do_not_collide() {
        for mac in [false, true] {
            let map = Keymap::defaults(mac);
            for (i, (chord, _)) in map.bindings.iter().enumerate() {
                assert!(!map.bindings[..i].iter().any(|(seen, _)| seen == chord), "{chord}");
            }
            assert_eq!(map, Keymap::new(mac, &BTreeMap::new()).0);
        }
        let map = Keymap::defaults(false);
        assert_eq!(map.command(chord("Ctrl+Shift+T")), Some(Command::NewTab));
        assert_eq!(map.chord(Command::Find), Some(chord("Ctrl+Shift+F")));
        assert_eq!(Keymap::defaults(true).command(chord("Cmd+T")), Some(Command::NewTab));
        assert_eq!(map.chord(Command::RenameTab), None);
    }

    #[test]
    fn the_users_keys_come_first_and_none_frees_a_key() {
        let user =
            keys(&[("Ctrl+Shift+T", "rename-tab"), ("Ctrl+Shift+W", "none"), ("F2", "new-tab")]);
        let (map, problems) = Keymap::new(false, &user);
        assert_eq!(problems, []);
        assert_eq!(map.command(chord("Ctrl+Shift+T")), Some(Command::RenameTab));
        assert_eq!(map.chord(Command::RenameTab), Some(chord("Ctrl+Shift+T")));
        assert_eq!(map.command(chord("F2")), Some(Command::NewTab));
        assert_eq!(map.chord(Command::NewTab), Some(chord("F2")), "the user's key is shown");
        assert_eq!(map.command(chord("Ctrl+Shift+W")), None);
        assert!(map.is_freed(chord("Ctrl+Shift+W")));
        assert!(!map.is_freed(chord("Ctrl+Shift+T")));
        assert_eq!(map.chord(Command::ClosePane), None);
        // Untouched defaults stay.
        assert_eq!(map.command(chord("Ctrl+Shift+F")), Some(Command::Find));
    }

    #[test]
    fn the_palette_key_can_move_or_be_freed() {
        let map = Keymap::defaults(false);
        assert!(map.is_palette(chord("Ctrl+Shift+P")));
        assert_eq!(map.palette_keys().as_deref(), Some("Ctrl+Shift+P"));
        assert_eq!(Keymap::defaults(true).palette_keys().as_deref(), Some("Cmd+P"));
        let (map, problems) = Keymap::new(false, &keys(&[("F1", "palette")]));
        assert_eq!(problems, []);
        assert!(map.is_palette(chord("F1")) && map.is_palette(chord("Ctrl+Shift+P")));
        assert_eq!(map.palette_keys().as_deref(), Some("F1"));
        let (map, _) = Keymap::new(false, &keys(&[("Ctrl+Shift+P", "none")]));
        assert!(!map.is_palette(chord("Ctrl+Shift+P")));
        assert_eq!(map.palette_keys(), None);
        let (map, _) = Keymap::new(false, &keys(&[("Ctrl+Shift+P", "find")]));
        assert!(!map.is_palette(chord("Ctrl+Shift+P")));
        assert_eq!(map.command(chord("Ctrl+Shift+P")), Some(Command::Find));
    }

    #[test]
    fn problems_are_reported_and_left_out() {
        let user = keys(&[
            ("Ctrl+Shift+Q", "quit-everything"),
            ("Ctrl+Banana", "new-tab"),
            ("Ctrl+Shift+X", "find"),
            ("shift+ctrl+x", "copy"),
        ]);
        let (map, problems) = Keymap::new(false, &user);
        assert_eq!(problems.len(), 3, "{problems:?}");
        let text: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert!(text.iter().any(|t| t.contains("no command \"quit-everything\"")), "{text:?}");
        assert!(text.iter().any(|t| t.contains("\"Banana\" is not a key")), "{text:?}");
        let conflict = text.iter().find(|t| t.contains("same keys")).expect("a conflict");
        assert!(conflict.contains("\"shift+ctrl+x\"") && conflict.contains("Ctrl+Shift+X"));
        assert_eq!(map.command(chord("Ctrl+Shift+X")), Some(Command::Find), "the first wins");
        assert_eq!(map.command(chord("Ctrl+Shift+Q")), None);
    }

    #[test]
    fn keys_are_kept_in_the_profile_file() {
        let file = wharfterm_core::ProfileFile::parse("[keys]\n\"Ctrl+Shift+T\" = \"none\"\n")
            .expect("parse");
        assert_eq!(file.keys, keys(&[("Ctrl+Shift+T", "none")]));
        assert!(file.to_toml().contains("[keys]"), "{}", file.to_toml());
        assert!(!wharfterm_core::ProfileFile::default().to_toml().contains("keys"));
    }
}
