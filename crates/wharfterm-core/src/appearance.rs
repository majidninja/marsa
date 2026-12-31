//! How the window looks: the color theme and the terminal font, stored as
//! the `[appearance]` table of the profile file.
//!
//! ```toml
//! [appearance]
//! theme = "light"          # "system" (default), "dark" or "light"
//! font_size = 15           # points; the window's default when left out
//! font = "/path/to/Mono.ttf"
//! colors = "xterm"         # terminal colours: "wharfterm" (default), "xterm", "solarized-dark",
//!                          # "solarized-light", "dracula", "gruvbox", "nord", "one-dark", "tango"
//! start = "shell"          # at start: "home" (the start page, default) or "shell"
//! shell = "/usr/bin/fish"  # "Local shell" program; the user's default shell when left out
//! shell_args = ["-l"]
//! sftp = "manual"          # SFTP panel: "auto" (opens with SSH sessions, default) or "manual"
//! cursor = "bar"           # "block" (default), "bar" or "underline"
//! cursor_blink = true      # off by default; never while typing
//! ```
//!
//! Output colours have their own table, `[appearance.colorize]` (see
//! [`crate::colorize`]), and Miftah `[appearance.miftah]`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::colorize::Scheme;
use crate::scheme::UserScheme;
use crate::transport::shell::ShellOptions;

/// Smallest and largest font size the window accepts, in points.
pub const FONT_SIZES: std::ops::RangeInclusive<u16> = 6..=72;

/// Which colors the window uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Dark or light, whichever the operating system uses.
    #[default]
    System,
    Dark,
    Light,
}

/// The terminal's colour scheme.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Colors {
    /// Wharfterm's own dark and light colours.
    #[default]
    Wharfterm,
    /// The classic xterm colours (black background when dark).
    Xterm,
    /// Ethan Schoonover's Solarized, dark background.
    #[serde(rename = "solarized-dark")]
    SolarizedDark,
    /// Solarized, light background.
    #[serde(rename = "solarized-light")]
    SolarizedLight,
    Dracula,
    /// Gruvbox, dark background.
    Gruvbox,
    Nord,
    /// Atom's One Dark.
    #[serde(rename = "one-dark")]
    OneDark,
    /// The Tango desktop colours, dark or light with the window.
    Tango,
}

impl Colors {
    /// Every scheme, in the order Settings lists them.
    pub const ALL: [Colors; 9] = [
        Colors::Wharfterm,
        Colors::Xterm,
        Colors::SolarizedDark,
        Colors::SolarizedLight,
        Colors::Dracula,
        Colors::Gruvbox,
        Colors::Nord,
        Colors::OneDark,
        Colors::Tango,
    ];

    /// The name shown in Settings.
    pub fn name(self) -> &'static str {
        match self {
            Colors::Wharfterm => "Wharfterm",
            Colors::Xterm => "Classic xterm",
            Colors::SolarizedDark => "Solarized dark",
            Colors::SolarizedLight => "Solarized light",
            Colors::Dracula => "Dracula",
            Colors::Gruvbox => "Gruvbox",
            Colors::Nord => "Nord",
            Colors::OneDark => "One Dark",
            Colors::Tango => "Tango",
        }
    }
}

/// What the window shows when it opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// The start page: the saved servers and this machine, live.
    #[default]
    Home,
    /// A tab on the local shell.
    Shell,
}

/// When an SSH tab's SFTP panel opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SftpPanel {
    /// As soon as the session is connected, over the same connection.
    #[default]
    Auto,
    /// Only when asked ("Browse files (SFTP)").
    Manual,
}

/// The terminal cursor's shape, always filled in the cursor colour.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    /// The whole cell, its character in dark ink.
    #[default]
    Block,
    /// A thin line at the cell's left edge.
    Bar,
    /// A line along the cell's bottom.
    Underline,
}

/// The `[appearance]` table. Everything is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    #[serde(default, skip_serializing_if = "is_system")]
    pub theme: ThemeChoice,
    /// Terminal font size in points; `None` keeps the window's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<u16>,
    /// A TrueType/OpenType file to draw terminal text with instead of the
    /// built-in monospace face.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub colors: Colors,
    /// One of `schemes` by name, used instead of `colors` while it exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_colors: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub start: Start,
    /// Program for "Local shell" tabs; `None` is the user's default shell
    /// (`$SHELL` on Unix, `%ComSpec%` on Windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    /// Arguments for `shell`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell_args: Vec<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub sftp: SftpPanel,
    /// Copy the selected text to the clipboard as soon as the mouse button
    /// is let go, without Ctrl+Shift+C.
    #[serde(default, skip_serializing_if = "is_default")]
    pub copy_on_select: bool,
    /// A right click in a pane pastes; Shift+right-click (Ctrl+right-click
    /// on macOS) opens the menu instead.
    #[serde(default, skip_serializing_if = "is_default")]
    pub right_click_paste: bool,
    /// Let programs read the clipboard (OSC 52), asking each time. Off by
    /// default: a request is refused without a question.
    #[serde(default, skip_serializing_if = "is_default")]
    pub osc52_read: bool,
    /// Keep programs from putting text on the clipboard (OSC 52). Off by
    /// default: tmux, vim and others copy that way. With it on, what they
    /// send is dropped. Never done while the window is locked.
    #[serde(default, skip_serializing_if = "is_default")]
    pub osc52_no_write: bool,
    /// Paste text of several lines at once. Off by default: such a paste
    /// first opens a window to read, edit and confirm it (each line would
    /// run as a command).
    #[serde(default, skip_serializing_if = "is_default")]
    pub paste_without_asking: bool,
    /// Leave output the program did not colour in the default colour. Off
    /// by default: plain output is shown in many colours (numbers, paths,
    /// errors... see `colorize`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub plain_output: bool,
    /// No scrollbar at the right of the panes (the text takes its strip).
    /// Off by default: the scrollbar is shown.
    #[serde(default, skip_serializing_if = "is_default")]
    pub hide_scrollbar: bool,
    /// The terminal cursor's shape when the program chose none.
    #[serde(default, skip_serializing_if = "is_default")]
    pub cursor: CursorShape,
    /// Blink the cursor (never while typing). Off by default; a program's
    /// own choice (DECSCUSR) wins while it runs.
    #[serde(default, skip_serializing_if = "is_default")]
    pub cursor_blink: bool,
    /// On the start page, read the load of the saved servers with an open
    /// session. Off by default. Whether servers answer is asked only with
    /// the page's "Ping" button: Wharfterm makes no connection of its own accord.
    #[serde(default, skip_serializing_if = "is_default")]
    pub watch_servers: bool,
    /// The colours and words of plain output (`[appearance.colorize]`).
    #[serde(default, skip_serializing_if = "Scheme::is_default")]
    pub colorize: Scheme,
    /// Miftah, passwords at prompts inside sessions (`[appearance.miftah]`).
    #[serde(default, skip_serializing_if = "is_default")]
    pub miftah: Miftah,
    /// The user's imported colour schemes (`[[appearance.scheme]]`).
    #[serde(default, rename = "scheme", skip_serializing_if = "Vec::is_empty")]
    pub schemes: Vec<UserScheme>,
}

impl Appearance {
    /// The user scheme `custom_colors` names, if it is still there.
    pub fn custom_scheme(&self) -> Option<&UserScheme> {
        let name = self.custom_colors.as_deref()?;
        self.schemes.iter().find(|scheme| scheme.name == name)
    }
}

/// Miftah's settings. The passwords themselves are in the keychain; only
/// whose they are is listed here, so Settings can show and delete them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Miftah {
    /// Show the key label and fill saved passwords at password prompts.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub offer: bool,
    /// After a password typed by hand worked, ask whether to save it.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub offer_saving: bool,
    /// After a reconnect, go back to the user the pane had become (`su`,
    /// `sudo -i`, `ssh` again, saved passwords filled).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub restore: bool,
    /// The saved passwords, as `user@host`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved: Vec<String>,
}

impl Default for Miftah {
    fn default() -> Miftah {
        Miftah { offer: true, offer_saving: true, restore: true, saved: Vec::new() }
    }
}

impl Miftah {
    /// Note that `user_at_host` has a saved password now (once, sorted).
    pub fn remember(&mut self, user_at_host: &str) {
        if !self.saved.iter().any(|saved| saved == user_at_host) {
            self.saved.push(user_at_host.to_owned());
            self.saved.sort();
        }
    }

    pub fn forget(&mut self, user_at_host: &str) {
        self.saved.retain(|saved| saved != user_at_host);
    }
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn is_system(theme: &ThemeChoice) -> bool {
    *theme == ThemeChoice::System
}

impl Appearance {
    /// Only how things look: the colours, the theme, the font size, the
    /// cursor. What a file from someone else may set here. The rest decides
    /// what runs and what is let through (the program of local shells, what
    /// opens at start, the clipboard and paste questions, Miftah), and stays
    /// as it was chosen on this computer.
    pub fn looks(&self) -> Appearance {
        Appearance {
            theme: self.theme,
            font_size: self.font_size,
            colors: self.colors,
            custom_colors: self.custom_colors.clone(),
            plain_output: self.plain_output,
            hide_scrollbar: self.hide_scrollbar,
            cursor: self.cursor,
            cursor_blink: self.cursor_blink,
            colorize: self.colorize.clone(),
            schemes: self.schemes.clone(),
            ..Appearance::default()
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Appearance::default()
    }

    /// The font size to use, kept inside [`FONT_SIZES`].
    pub fn font_points(&self) -> Option<f32> {
        let size = self.font_size?.clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        Some(f32::from(size))
    }

    /// What a "Local shell" tab runs: the `shell` setting with its
    /// arguments, or the user's default shell. Size, folder and environment
    /// are left at their defaults.
    pub fn shell_options(&self) -> ShellOptions {
        match self.shell.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(program) => ShellOptions::command(program, self.shell_args.iter()),
            None => ShellOptions::default(),
        }
    }

    /// Whether to use dark colors, given whether the system is dark (`None`
    /// when the system does not say; dark then).
    pub fn is_dark(&self, system_dark: Option<bool>) -> bool {
        match self.theme {
            ThemeChoice::System => system_dark.unwrap_or(true),
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miftah_is_on_unless_turned_off_and_lists_whose_passwords_are_saved() {
        let none = toml::from_str::<Appearance>("").unwrap();
        assert!(none.miftah.offer && none.miftah.offer_saving && none.miftah.restore);
        assert_eq!(toml::to_string(&none).unwrap(), "", "defaults are not written");

        let mut on = Appearance::default();
        on.miftah.remember("root@db");
        on.miftah.remember("ada@box");
        on.miftah.remember("root@db");
        assert_eq!(on.miftah.saved, ["ada@box", "root@db"]);
        on.miftah.forget("root@db");
        on.miftah.offer_saving = false;
        let text = toml::to_string(&on).unwrap();
        assert_eq!(text, "[miftah]\noffer_saving = false\nsaved = [\"ada@box\"]\n");
        assert_eq!(toml::from_str::<Appearance>(&text).unwrap(), on);
    }

    #[test]
    fn sizes_are_kept_in_range() {
        let size = |font_size| Appearance { font_size, ..Appearance::default() }.font_points();
        assert_eq!(size(None), None);
        assert_eq!(size(Some(15)), Some(15.0));
        assert_eq!(size(Some(1)), Some(6.0));
        assert_eq!(size(Some(500)), Some(72.0));
    }

    #[test]
    fn dark_follows_the_choice_or_the_system() {
        let with = |theme| Appearance { theme, ..Appearance::default() };
        assert!(with(ThemeChoice::System).is_dark(None));
        assert!(with(ThemeChoice::System).is_dark(Some(true)));
        assert!(!with(ThemeChoice::System).is_dark(Some(false)));
        assert!(with(ThemeChoice::Dark).is_dark(Some(false)));
        assert!(!with(ThemeChoice::Light).is_dark(Some(true)));
    }

    #[test]
    fn colors_and_start_are_read_and_left_out_when_default() {
        #[derive(Deserialize, Serialize)]
        struct File {
            appearance: Appearance,
        }
        let file: File =
            toml::from_str("[appearance]\ncolors = \"xterm\"\nstart = \"shell\"\n").expect("parse");
        assert_eq!(file.appearance.colors, Colors::Xterm);
        assert_eq!(file.appearance.start, Start::Shell);
        let default = File { appearance: Appearance::default() };
        let text = toml::to_string(&default).expect("write");
        assert!(!text.contains("colors") && !text.contains("start"), "{text}");
    }

    #[test]
    fn the_shell_setting_picks_the_program_and_its_arguments() {
        let parsed: Appearance =
            toml::from_str("shell = \"/usr/bin/fish\"\nshell_args = [\"-l\"]\n").expect("parse");
        let options = parsed.shell_options();
        assert_eq!(options.program.as_deref(), Some("/usr/bin/fish"));
        assert_eq!(options.args, ["-l"]);
        assert_eq!(Appearance::default().shell_options(), ShellOptions::default());
        let blank = Appearance { shell: Some("  ".into()), ..Appearance::default() };
        assert_eq!(blank.shell_options(), ShellOptions::default());
        let text = toml::to_string(&Appearance::default()).expect("write");
        assert!(!text.contains("shell"), "{text}");
    }

    #[test]
    fn mouse_settings_are_off_unless_set() {
        let parsed: Appearance =
            toml::from_str("copy_on_select = true\nright_click_paste = true\nosc52_read = true\n")
                .expect("parse");
        assert!(parsed.copy_on_select && parsed.right_click_paste && parsed.osc52_read);
        let off = Appearance::default();
        assert!(!off.copy_on_select && !off.right_click_paste && !off.osc52_read);
        assert!(!off.paste_without_asking);
        assert!(off.is_default());
        let text = toml::to_string(&off).expect("write");
        assert!(!text.contains("copy") && !text.contains("osc52"), "{text}");
        assert!(!text.contains("paste"), "{text}");
        let text = toml::to_string(&parsed).expect("write");
        assert!(text.contains("copy_on_select = true"), "{text}");
    }

    #[test]
    fn the_scrollbar_is_shown_unless_hidden() {
        assert!(!Appearance::default().hide_scrollbar);
        let parsed: Appearance = toml::from_str("hide_scrollbar = true\n").expect("parse");
        assert!(parsed.hide_scrollbar);
        let text = toml::to_string(&parsed).expect("write");
        assert!(text.contains("hide_scrollbar = true"), "{text}");
        let text = toml::to_string(&Appearance::default()).expect("write");
        assert!(!text.contains("scrollbar"), "{text}");
    }

    #[test]
    fn colour_schemes_are_named_in_the_file() {
        for (colors, text) in [
            (Colors::SolarizedDark, "solarized-dark"),
            (Colors::SolarizedLight, "solarized-light"),
            (Colors::OneDark, "one-dark"),
            (Colors::Dracula, "dracula"),
            (Colors::Xterm, "xterm"),
        ] {
            let set = Appearance { colors, ..Appearance::default() };
            let written = toml::to_string(&set).expect("write");
            assert_eq!(written, format!("colors = \"{text}\"\n"));
            assert_eq!(toml::from_str::<Appearance>(&written).expect("parse"), set);
        }
        let names: std::collections::BTreeSet<_> = Colors::ALL.map(Colors::name).into();
        assert_eq!(names.len(), Colors::ALL.len(), "names differ");
    }

    #[test]
    fn user_schemes_are_listed_in_the_appearance_table() {
        use crate::highlight::Color;
        let owl = UserScheme {
            name: "Owl".into(),
            foreground: Color([1, 2, 3]),
            background: Color([4, 5, 6]),
            ansi: [Color([7, 8, 9]); 16],
        };
        let set = Appearance {
            custom_colors: Some("Owl".into()),
            schemes: vec![owl.clone()],
            ..Appearance::default()
        };
        let text = toml::to_string(&set).expect("write");
        assert!(text.contains("custom_colors = \"Owl\"") && text.contains("[[scheme]]"), "{text}");
        let read: Appearance = toml::from_str(&text).expect("read");
        assert_eq!(read.custom_scheme(), Some(&owl));
        let gone = Appearance { schemes: Vec::new(), ..read };
        assert_eq!(gone.custom_scheme(), None, "a deleted scheme falls back to `colors`");
    }

    #[test]
    fn the_cursor_is_a_steady_block_unless_chosen() {
        let off = Appearance::default();
        assert_eq!((off.cursor, off.cursor_blink), (CursorShape::Block, false));
        let text = toml::to_string(&off).expect("write");
        assert!(!text.contains("cursor"), "{text}");
        let parsed: Appearance =
            toml::from_str("cursor = \"bar\"\ncursor_blink = true\n").expect("parse");
        assert_eq!((parsed.cursor, parsed.cursor_blink), (CursorShape::Bar, true));
        let text = toml::to_string(&parsed).expect("write");
        assert!(text.contains("cursor = \"bar\"") && text.contains("cursor_blink = true"));
        let line: Appearance = toml::from_str("cursor = \"underline\"\n").expect("parse");
        assert_eq!(line.cursor, CursorShape::Underline);
    }

    #[test]
    fn output_colours_are_a_table_of_their_own() {
        use crate::colorize::Kind;
        let text = "[colorize]\nbad = [\"degraded\"]\n\n\
                    [colorize.colors]\nnumber = \"#c678dd\"\n";
        let parsed: Appearance = toml::from_str(text).expect("parse");
        assert_eq!(parsed.colorize.bad, ["degraded"]);
        assert!(parsed.colorize.colors.contains_key(&Kind::Number));
        assert_eq!(toml::to_string(&parsed).expect("write"), text);
    }
}
