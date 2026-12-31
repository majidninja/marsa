//! The form behind the settings window, in pages: general (what the window
//! opens with, the local shell, SFTP, the update check), appearance (theme,
//! terminal colours, font), output colours (each kind's colour and the
//! user's words), mouse, keyboard shortcuts (`[keys]`), and Miftah with its
//! saved users; kept as typed text until Save.

use std::collections::BTreeMap;
use std::path::PathBuf;

use eframe::egui;
use wharfterm_core::appearance::{
    Appearance, Colors, CursorShape, FONT_SIZES, Miftah, SftpPanel, Start, ThemeChoice,
};
use wharfterm_core::colorize::{self, Kind, Scheme};
use wharfterm_core::scheme::UserScheme;

use crate::keymap;
use crate::render::{self, Theme};
use crate::style;

/// What an empty "Local shell" field means on this system.
#[cfg(windows)]
const DEFAULT_SHELL_HINT: &str = "default: %ComSpec% (cmd.exe)";
#[cfg(not(windows))]
const DEFAULT_SHELL_HINT: &str = "default: $SHELL";

/// What the window shows and edits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub theme: ThemeChoice,
    /// Points; empty keeps the window's default size.
    pub font_size: String,
    /// A font file; empty keeps the built-in face.
    pub font: String,
    pub colors: Colors,
    /// The user scheme chosen instead of `colors`, by name.
    pub custom_colors: Option<String>,
    /// The user's imported schemes.
    pub schemes: Vec<UserScheme>,
    /// "Import..." was clicked: the window opens the file dialog.
    pub import_scheme: bool,
    pub start: Start,
    /// The start page watches the saved servers.
    pub watch_servers: bool,
    pub sftp: SftpPanel,
    /// Program for "Local shell" tabs; empty is the user's default shell.
    pub shell: String,
    /// Its arguments, separated by spaces.
    pub shell_args: String,
    /// Check for a newer release at start (`[updates] check`).
    pub updates: bool,
    pub copy_on_select: bool,
    pub right_click_paste: bool,
    /// Programs may read the clipboard (OSC 52), asked each time.
    pub osc52_read: bool,
    pub osc52_no_write: bool,
    /// Ask before pasting several lines (the opposite of `paste_without_asking`).
    pub ask_paste: bool,
    /// Show the panes' scrollbar (the opposite of `hide_scrollbar`).
    pub scrollbar: bool,
    pub cursor: CursorShape,
    pub cursor_blink: bool,
    /// Colour plain output (the opposite of `plain_output`).
    pub colorize: bool,
    /// The colours chosen for kinds (its word lists are the texts below).
    pub scheme: Scheme,
    /// Words added to each list, separated by spaces or commas.
    pub words: Words,
    /// Miftah's settings and its list of saved passwords (`user@host`).
    pub miftah: Miftah,
    /// Saved passwords deleted in the form: taken out of the keychain on
    /// Save, kept on Cancel.
    pub miftah_deleted: Vec<String>,
    /// The page shown.
    pub tab: Tab,
    /// Typed to filter the saved users.
    pub saved_filter: String,
    /// The user's `[keys]` as edited, written back on Save.
    pub keys: BTreeMap<String, String>,
    /// The macOS shortcuts are the defaults.
    pub mac: bool,
    /// Typed to filter the shortcuts.
    pub keys_filter: String,
    /// The row (`keymap::Row::id`) waiting for the keys to be pressed.
    pub recording: Option<&'static str>,
    /// Keys pressed for a row that another command has: asked first.
    pub taking: Option<(&'static str, keymap::Chord)>,
    /// Why the keys pressed were not taken.
    pub keys_note: Option<String>,
    /// The lock screen page; the window fills it in.
    pub lock: crate::lock_screen::Form,
}

/// The user's words of output colours, as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Words {
    pub good: String,
    pub bad: String,
    pub warn: String,
    pub keywords: String,
    /// Never coloured.
    pub plain: String,
}

impl Words {
    fn of(scheme: &Scheme) -> Words {
        Words {
            good: scheme.good.join(" "),
            bad: scheme.bad.join(" "),
            warn: scheme.warn.join(" "),
            keywords: scheme.keywords.join(" "),
            plain: scheme.plain.join(" "),
        }
    }

    /// `scheme`'s colours with these words.
    fn scheme(&self, scheme: &Scheme) -> Scheme {
        Scheme {
            colors: scheme.colors.clone(),
            good: split(&self.good),
            bad: split(&self.bad),
            warn: split(&self.warn),
            keywords: split(&self.keywords),
            plain: split(&self.plain),
        }
    }
}

/// The words of `text` (spaces and commas between them), in lower case,
/// each once.
fn split(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || c == ',') {
        let word = word.to_lowercase();
        if !word.is_empty() && !words.contains(&word) {
            words.push(word);
        }
    }
    words
}

/// The form for the current settings and `[keys]` (`mac`: with the macOS
/// shortcuts as the defaults).
pub fn form(
    appearance: &Appearance,
    updates: bool,
    keys: &BTreeMap<String, String>,
    mac: bool,
) -> Form {
    Form {
        theme: appearance.theme,
        font_size: appearance.font_size.map(|size| size.to_string()).unwrap_or_default(),
        font: appearance.font.as_ref().map(|path| path.display().to_string()).unwrap_or_default(),
        colors: appearance.colors,
        custom_colors: appearance.custom_colors.clone(),
        schemes: appearance.schemes.clone(),
        import_scheme: false,
        start: appearance.start,
        watch_servers: appearance.watch_servers,
        sftp: appearance.sftp,
        shell: appearance.shell.clone().unwrap_or_default(),
        shell_args: appearance.shell_args.join(" "),
        updates,
        copy_on_select: appearance.copy_on_select,
        right_click_paste: appearance.right_click_paste,
        osc52_read: appearance.osc52_read,
        osc52_no_write: appearance.osc52_no_write,
        ask_paste: !appearance.paste_without_asking,
        scrollbar: !appearance.hide_scrollbar,
        cursor: appearance.cursor,
        cursor_blink: appearance.cursor_blink,
        colorize: !appearance.plain_output,
        scheme: appearance.colorize.clone(),
        words: Words::of(&appearance.colorize),
        miftah: appearance.miftah.clone(),
        miftah_deleted: Vec::new(),
        tab: Tab::General,
        saved_filter: String::new(),
        keys: keys.clone(),
        mac,
        keys_filter: String::new(),
        recording: None,
        taking: None,
        keys_note: None,
        lock: Default::default(),
    }
}

/// The settings the form describes, or why it cannot be saved.
pub fn appearance(form: &Form) -> Result<Appearance, String> {
    let size = form.font_size.trim();
    let font_size = match size {
        "" => None,
        _ => match size.parse::<u16>() {
            Ok(points) if FONT_SIZES.contains(&points) => Some(points),
            _ => {
                let (low, high) = (FONT_SIZES.start(), FONT_SIZES.end());
                return Err(format!("The font size is a whole number from {low} to {high}"));
            }
        },
    };
    let font = form.font.trim();
    let font = (!font.is_empty()).then(|| PathBuf::from(font));
    let shell = form.shell.trim();
    let shell = (!shell.is_empty()).then(|| shell.to_owned());
    let shell_args = match shell {
        Some(_) => form.shell_args.split_whitespace().map(str::to_owned).collect(),
        None => Vec::new(),
    };
    Ok(Appearance {
        theme: form.theme,
        font_size,
        font,
        colors: form.colors,
        custom_colors: form.custom_colors.clone(),
        schemes: form.schemes.clone(),
        start: form.start,
        watch_servers: form.watch_servers,
        shell,
        shell_args,
        sftp: form.sftp,
        copy_on_select: form.copy_on_select,
        right_click_paste: form.right_click_paste,
        osc52_read: form.osc52_read,
        osc52_no_write: form.osc52_no_write,
        paste_without_asking: !form.ask_paste,
        plain_output: !form.colorize,
        hide_scrollbar: !form.scrollbar,
        cursor: form.cursor,
        cursor_blink: form.cursor_blink,
        colorize: form.words.scheme(&form.scheme),
        miftah: form.miftah.clone(),
    })
}

/// The pages of the settings window, in the order of its side bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    General,
    Appearance,
    OutputColors,
    Mouse,
    Keys,
    Miftah,
    Lock,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::General,
        Tab::Appearance,
        Tab::OutputColors,
        Tab::Mouse,
        Tab::Keys,
        Tab::Miftah,
        Tab::Lock,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Appearance => "Appearance",
            Tab::OutputColors => "Output colours",
            Tab::Mouse => "Mouse",
            Tab::Keys => "Keyboard shortcuts",
            Tab::Miftah => "Miftah",
            Tab::Lock => "Lock screen",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::General => style::icon::SLIDERS_HORIZONTAL,
            Tab::Appearance => style::icon::PAINT_BRUSH,
            Tab::OutputColors => style::icon::HIGHLIGHTER,
            Tab::Mouse => style::icon::MOUSE,
            Tab::Keys => style::icon::KEYBOARD,
            Tab::Miftah => style::icon::KEYHOLE,
            Tab::Lock => style::icon::LOCK_KEY,
        }
    }
}

/// Width of the page beside the side bar.
const PAGE_WIDTH: f32 = 540.0;

/// The side bar of pages and the chosen page, `height` tall (it scrolls
/// when taller), output colours shown on `theme`. True when "Browse" was
/// clicked for the font file.
pub fn show(ui: &mut egui::Ui, form: &mut Form, theme: &Theme, height: f32) -> bool {
    let mut browse = false;
    ui.horizontal_top(|ui| {
        // Else the separator between the two takes all the height there is.
        ui.set_height(height);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for tab in Tab::ALL {
                let text = format!("{}  {}", tab.icon(), tab.name());
                let button = egui::Button::selectable(form.tab == tab, text);
                if ui.add(button.min_size(egui::vec2(160.0, 30.0))).clicked() {
                    form.tab = tab;
                }
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width(PAGE_WIDTH);
            let page = egui::ScrollArea::vertical().id_salt(form.tab).max_height(height);
            page.auto_shrink([false, true]).show(ui, |ui| {
                style::heading(ui, form.tab.name());
                ui.add_space(4.0);
                match form.tab {
                    Tab::General => general(ui, form),
                    Tab::Appearance => browse = looks(ui, form),
                    Tab::OutputColors => {
                        let text = "Colour plain output: numbers, paths, addresses, errors...";
                        ui.checkbox(&mut form.colorize, text);
                        ui.add_space(6.0);
                        ui.add_enabled_ui(form.colorize, |ui| output_colors(ui, form, theme));
                    }
                    Tab::Mouse => mouse(ui, form),
                    Tab::Keys => shortcuts(ui, form),
                    Tab::Miftah => miftah(ui, form),
                    Tab::Lock => form.lock.show(ui),
                }
            });
        });
    });
    browse
}

/// What Wharfterm opens with, the local shell, SFTP and the update check.
fn general(ui: &mut egui::Ui, form: &mut Form) {
    ui.horizontal(|ui| {
        ui.label("When Wharfterm opens, show");
        ui.selectable_value(&mut form.start, Start::Home, "the start page");
        ui.selectable_value(&mut form.start, Start::Shell, "a local shell");
    });
    let text = "On the start page, read the load of servers with an open session";
    ui.checkbox(&mut form.watch_servers, text).on_hover_text(crate::fleet::WATCH_HINT);
    ui.add_space(6.0);
    egui::Grid::new("shell").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Local shell");
        let field = egui::TextEdit::singleline(&mut form.shell).hint_text(DEFAULT_SHELL_HINT);
        ui.add(field.desired_width(260.0));
        ui.end_row();
        ui.label("Arguments");
        let field = egui::TextEdit::singleline(&mut form.shell_args).hint_text("e.g. -l");
        ui.add(field.desired_width(260.0));
        ui.end_row();
    });
    ui.add_space(14.0);
    style::heading(ui, "SFTP");
    ui.horizontal(|ui| {
        ui.label("The file browser of an SSH tab opens");
        ui.selectable_value(&mut form.sftp, SftpPanel::Auto, "with the session");
        ui.selectable_value(&mut form.sftp, SftpPanel::Manual, "when asked");
    });
    ui.add_space(14.0);
    style::heading(ui, "Updates");
    let text = "Check for a newer release at start (nothing is downloaded)";
    ui.checkbox(&mut form.updates, text);
}

/// Theme, terminal colours and font. True when "Browse" was clicked.
fn looks(ui: &mut egui::Ui, form: &mut Form) -> bool {
    let mut browse = false;
    egui::Grid::new("appearance").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Theme");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut form.theme, ThemeChoice::System, "Like the system");
            ui.selectable_value(&mut form.theme, ThemeChoice::Dark, "Dark");
            ui.selectable_value(&mut form.theme, ThemeChoice::Light, "Light");
        });
        ui.end_row();
        ui.label("Terminal colours");
        ui.horizontal(|ui| {
            colour_list(ui, form);
            let dark = ui.visuals().dark_mode;
            let custom = form.custom_colors.as_deref();
            let theme = match form.schemes.iter().find(|s| Some(s.name.as_str()) == custom) {
                Some(scheme) => Theme::user(scheme),
                None => Theme::pick(form.colors, dark),
            };
            scheme_strip(ui, &theme);
        });
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            let text = format!("{}  Import...", style::icon::FOLDER_OPEN);
            let tip = "Add colour schemes from an iTerm2 .itermcolors file or Windows \
                       Terminal JSON (a scheme, a list, or settings.json)";
            form.import_scheme |= ui.button(text).on_hover_text(tip).clicked();
            let custom = form.custom_colors.clone();
            let chosen = custom.filter(|name| form.schemes.iter().any(|s| &s.name == name));
            if let Some(name) = chosen {
                let text = format!("{}  Delete \"{name}\"", style::icon::TRASH);
                if ui.button(text).clicked() {
                    form.schemes.retain(|scheme| scheme.name != name);
                    form.custom_colors = None;
                }
            }
        });
        ui.end_row();
        ui.label("Font size");
        let size = egui::TextEdit::singleline(&mut form.font_size).hint_text("default");
        ui.add(size.desired_width(80.0));
        ui.end_row();
        ui.label("Font file");
        let hint = "built-in; a .ttf or .otf file";
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut form.font).hint_text(hint);
            ui.add(field.desired_width(260.0));
            browse = ui.button(format!("{}  Browse", style::icon::FOLDER_OPEN)).clicked();
        });
        ui.end_row();
        ui.label("Scrollbar");
        ui.checkbox(&mut form.scrollbar, "At the right of the terminal");
        ui.end_row();
        ui.label("Cursor");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut form.cursor, CursorShape::Block, "Block");
            ui.selectable_value(&mut form.cursor, CursorShape::Bar, "Bar");
            ui.selectable_value(&mut form.cursor, CursorShape::Underline, "Underline");
            ui.add_space(8.0);
            ui.checkbox(&mut form.cursor_blink, "Blink")
                .on_hover_text("Never while typing. A program's own choice wins while it runs.");
        });
        ui.end_row();
    });
    browse
}

/// Add an imported scheme to the form and choose it; a name already taken
/// (by a built-in or a user scheme) gets a number: "Owl (2)".
pub fn add_scheme(form: &mut Form, mut scheme: UserScheme) {
    let taken = |name: &str| {
        Colors::ALL.iter().any(|c| c.name().eq_ignore_ascii_case(name))
            || form.schemes.iter().any(|s| s.name.eq_ignore_ascii_case(name))
    };
    if scheme.name.is_empty() {
        scheme.name = "Imported".into();
    }
    let base = scheme.name.clone();
    let mut n = 2;
    while taken(&scheme.name) {
        scheme.name = format!("{base} ({n})");
        n += 1;
    }
    form.custom_colors = Some(scheme.name.clone());
    form.schemes.push(scheme);
}

/// Add every scheme of an imported file, in order, and choose the first.
pub fn add_schemes(form: &mut Form, schemes: Vec<UserScheme>) {
    let mut first = None;
    for scheme in schemes {
        add_scheme(form, scheme);
        first = first.or_else(|| form.custom_colors.clone());
    }
    if first.is_some() {
        form.custom_colors = first;
    }
}

/// The built-in schemes, then the user's (below a line), to choose from.
fn colour_list(ui: &mut egui::Ui, form: &mut Form) {
    let custom = form.custom_colors.clone();
    let custom = custom.filter(|name| form.schemes.iter().any(|s| &s.name == name));
    let shown = custom.clone().unwrap_or_else(|| form.colors.name().to_owned());
    let list = egui::ComboBox::from_id_salt("colors").width(160.0);
    list.selected_text(shown).show_ui(ui, |ui| {
        for colors in Colors::ALL {
            let chosen = custom.is_none() && form.colors == colors;
            if ui.selectable_label(chosen, colors.name()).clicked() {
                form.colors = colors;
                form.custom_colors = None;
            }
        }
        if !form.schemes.is_empty() {
            ui.separator();
        }
        for scheme in &form.schemes {
            let chosen = custom.as_deref() == Some(scheme.name.as_str());
            if ui.selectable_label(chosen, &scheme.name).clicked() {
                form.custom_colors = Some(scheme.name.clone());
            }
        }
    });
}

/// A scheme at a glance: "Aa" in its text colour, then its 16 colours, on
/// its background.
fn scheme_strip(ui: &mut egui::Ui, theme: &Theme) {
    let rgb = |c: render::Rgb| egui::Color32::from_rgb(c[0], c[1], c[2]);
    let swatch = 12.0;
    let size = egui::vec2(36.0 + 8.0 * (swatch + 2.0) + 6.0, 2.0 * swatch + 8.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, rgb(theme.background));
    let text = egui::FontId::monospace(14.0);
    let left = rect.left_center() + egui::vec2(8.0, 0.0);
    painter.text(left, egui::Align2::LEFT_CENTER, "Aa", text, rgb(theme.foreground));
    for (index, color) in theme.ansi.iter().enumerate() {
        let (col, row) = ((index % 8) as f32, (index / 8) as f32);
        let min = rect.min + egui::vec2(36.0 + col * (swatch + 2.0), 4.0 + row * swatch);
        let cell = egui::Rect::from_min_size(min, egui::vec2(swatch, swatch));
        painter.rect_filled(cell, 0.0, rgb(*color));
    }
}

fn mouse(ui: &mut egui::Ui, form: &mut Form) {
    ui.checkbox(&mut form.copy_on_select, "Copy selected text to the clipboard at once");
    let paste = if cfg!(target_os = "macos") {
        "Right click pastes (Ctrl+right-click opens the menu)"
    } else {
        "Right click pastes (Shift+right-click opens the menu)"
    };
    ui.checkbox(&mut form.right_click_paste, paste);
    let text = "Programs may read the clipboard (OSC 52), asking me each time";
    ui.checkbox(&mut form.osc52_read, text);
    let text = "Programs may not put text on the clipboard (OSC 52)";
    ui.checkbox(&mut form.osc52_no_write, text);
    let text = "Show a paste of several lines first, to edit it and confirm";
    ui.checkbox(&mut form.ask_paste, text);
}

/// Every command with its keys, a filter, and Reset on the ones the user
/// changed (`[keys]` in the profile file).
fn shortcuts(ui: &mut egui::Ui, form: &mut Form) {
    ui.weak("Click a command's keys and press new ones. Keys no command has go to the program.");
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let hint = format!("{}  Search commands or keys", style::icon::MAGNIFYING_GLASS);
        let filter = egui::TextEdit::singleline(&mut form.keys_filter).hint_text(hint);
        ui.add(filter.desired_width(260.0));
        let any = !form.keys.is_empty();
        let text = format!("{}  Reset all", style::icon::ARROW_COUNTER_CLOCKWISE);
        if ui.add_enabled(any, egui::Button::new(text)).clicked() {
            form.keys.clear();
        }
    });
    if form.recording.is_some() {
        let mods = ui.input(|i| i.modifiers);
        let events = ui.input(|i| i.events.clone());
        let chord = events.iter().find_map(|event| {
            keymap::Chord::from_event(event)
                .or_else(|| keymap::Chord::from_clipboard_event(event, mods))
        });
        if let Some(chord) = chord {
            pressed(form, chord);
        }
    }
    let rows = keymap::rows(form.mac, &form.keys);
    if let Some((id, chord)) = form.taking {
        let holder = keymap::holder(form.mac, &form.keys, chord, id).unwrap_or("another command");
        let label = rows.iter().find(|row| row.id == id).map_or(id, |row| row.label);
        ui.horizontal(|ui| {
            let text = format!("{chord} is {holder}'s now: give it to {label}?");
            ui.colored_label(ui.visuals().warn_fg_color, text);
            if ui.small_button("Take it").clicked() {
                keymap::set(&mut form.keys, form.mac, id, Some(chord));
                form.taking = None;
            }
            if ui.small_button("Keep it").clicked() {
                form.taking = None;
            }
        });
    }
    if let Some(note) = &form.keys_note {
        ui.colored_label(ui.visuals().warn_fg_color, note.as_str());
    }
    ui.add_space(6.0);
    let (mut reset, mut clear) = (None, None);
    let grid = egui::Grid::new("shortcuts").num_columns(3).spacing([16.0, 4.0]);
    // Long command names wrap rather than push the buttons out of the page.
    let grid = grid.max_col_width(PAGE_WIDTH - 260.0);
    grid.striped(true).show(ui, |ui| {
        ui.strong("Command");
        ui.strong("Keys");
        ui.label("");
        ui.end_row();
        for row in rows.iter().filter(|row| row.matches(&form.keys_filter)) {
            ui.label(row.label);
            let keys = row.keys.as_deref().unwrap_or("none");
            let text = if form.recording == Some(row.id) {
                egui::RichText::new("Press keys (Esc cancels)").italics()
            } else if row.changed() {
                egui::RichText::new(keys).strong()
            } else {
                egui::RichText::new(keys)
            };
            let tip = match (&row.default, row.changed()) {
                (_, false) => "Click, then press the new keys".to_owned(),
                (Some(default), true) => format!("Changed in [keys]; built in: {default}"),
                (None, true) => "Changed in [keys]; built in: none".to_owned(),
            };
            let button = egui::Button::new(text).selected(form.recording == Some(row.id));
            if ui.add(button.min_size(egui::vec2(150.0, 0.0))).on_hover_text(tip).clicked() {
                form.recording = Some(row.id);
                (form.taking, form.keys_note) = (None, None);
            }
            ui.horizontal(|ui| {
                if row.keys.is_some() {
                    let none = ui.small_button(style::icon::X);
                    if none.on_hover_text("No keys: leave them to the program").clicked() {
                        clear = Some(row.id);
                    }
                }
                if row.changed() && ui.small_button("Reset").clicked() {
                    reset = Some(row.id);
                }
            });
            ui.end_row();
        }
    });
    if let Some(id) = reset {
        keymap::reset(&mut form.keys, form.mac, id);
    }
    if let Some(id) = clear {
        keymap::set(&mut form.keys, form.mac, id, None);
    }
}

/// `chord` was pressed while a row waited for keys: Esc cancels, keys
/// needed for typing are refused, keys another command has are asked
/// about first, others taken at once.
fn pressed(form: &mut Form, chord: keymap::Chord) {
    let Some(id) = form.recording.take() else { return };
    let escape = keymap::Chord::parse("Escape").expect("Escape reads");
    if chord == escape {
        return;
    }
    if chord.is_typing() {
        let why = "typing needs it; add Ctrl, Alt or Cmd, or use F1-F12";
        form.keys_note = Some(format!("{chord} was not taken: {why}"));
        return;
    }
    match keymap::holder(form.mac, &form.keys, chord, id) {
        Some(_) => form.taking = Some((id, chord)),
        None => keymap::set(&mut form.keys, form.mac, id, Some(chord)),
    }
}

/// What Miftah does at password prompts, and the users whose passwords
/// it keeps.
fn miftah(ui: &mut egui::Ui, form: &mut Form) {
    ui.weak("Passwords inside sessions: su, sudo, ssh and passwd prompts.");
    ui.add_space(6.0);
    ui.checkbox(&mut form.miftah.offer, "Offer saved passwords at password prompts (Enter fills)");
    let text = "Offer to save a password I typed once it worked";
    ui.checkbox(&mut form.miftah.offer_saving, text);
    let text = "After a reconnect, go back to the user I had become (su, sudo -i, ssh)";
    ui.checkbox(&mut form.miftah.restore, text);
    ui.add_space(14.0);
    let count = form.miftah.saved.len();
    style::heading(ui, &format!("Saved users ({count})"));
    saved_users(ui, form);
}

/// `user@host` as "user" and "host".
fn user_host(saved: &str) -> (&str, &str) {
    saved.rsplit_once('@').unwrap_or((saved, ""))
}

/// The users whose passwords Miftah keeps, a filter over them, Delete on
/// each, and Undo for those deleted before Save.
fn saved_users(ui: &mut egui::Ui, form: &mut Form) {
    let saved = &form.miftah.saved;
    if saved.is_empty() {
        ui.weak("No saved passwords yet: type one at a su, sudo or ssh prompt and choose Save.");
    } else {
        ui.weak("Miftah fills these passwords at their prompts. They stay in the system keychain.");
        ui.add_space(6.0);
        let hint = format!("{}  Filter by user or host", style::icon::MAGNIFYING_GLASS);
        let filter = egui::TextEdit::singleline(&mut form.saved_filter).hint_text(hint);
        ui.add(filter.desired_width(260.0));
    }
    ui.add_space(6.0);
    let filter = form.saved_filter.trim().to_lowercase();
    let mut deleted = None;
    let grid = egui::Grid::new("miftah-saved").num_columns(3).spacing([24.0, 6.0]);
    grid.striped(true).show(ui, |ui| {
        if !form.miftah.saved.is_empty() {
            ui.strong("User");
            ui.strong("Host");
            ui.label("");
            ui.end_row();
        }
        for (index, saved) in form.miftah.saved.iter().enumerate() {
            if !saved.to_lowercase().contains(&filter) {
                continue;
            }
            let (user, host) = user_host(saved);
            ui.label(format!("{}  {user}", style::icon::KEY));
            ui.label(host);
            if ui.button(format!("{}  Delete", style::icon::TRASH)).clicked() {
                deleted = Some(index);
            }
            ui.end_row();
        }
    });
    if let Some(index) = deleted {
        let gone = form.miftah.saved.remove(index);
        form.miftah_deleted.push(gone);
    }
    if form.miftah_deleted.is_empty() {
        return;
    }
    ui.add_space(12.0);
    ui.weak("Deleted from the keychain on Save (Cancel keeps them):");
    let mut undone = None;
    for (index, gone) in form.miftah_deleted.iter().enumerate() {
        ui.horizontal(|ui| {
            let (user, host) = user_host(gone);
            ui.label(egui::RichText::new(format!("{user} @ {host}")).strikethrough());
            if ui.small_button("Undo").clicked() {
                undone = Some(index);
            }
        });
    }
    if let Some(index) = undone {
        let back = form.miftah_deleted.remove(index);
        form.miftah.saved.push(back);
    }
}

/// The colour scheme editor: a sample, each kind's colour with an
/// example, and the user's words.
fn output_colors(ui: &mut egui::Ui, form: &mut Form, theme: &Theme) {
    let scheme = form.words.scheme(&form.scheme);
    let frame = egui::Frame::new().fill(rgb(theme.background)).inner_margin(6.0);
    frame.show(ui, |ui| {
        for line in colorize::SAMPLE {
            ui.label(sample(line, theme, &scheme));
        }
    });
    ui.add_space(6.0);
    egui::Grid::new("output-kinds").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
        for kind in Kind::ALL {
            ui.label(kind.name());
            ui.horizontal(|ui| {
                let mut color = render::kind_color(theme, kind, &form.scheme);
                let edit = egui::color_picker::color_edit_button_srgb(ui, &mut color);
                if edit.changed() {
                    form.scheme.colors.insert(kind, wharfterm_core::highlight::Color(color));
                }
                let chosen = form.scheme.colors.contains_key(&kind);
                let reset = ui.add_enabled(chosen, egui::Button::new("Default").small());
                if reset.on_hover_text("The theme's colour").clicked() {
                    form.scheme.colors.remove(&kind);
                }
            });
            let example = egui::RichText::new(kind.example()).monospace();
            let color = render::kind_color(theme, kind, &form.scheme);
            let back = egui::Frame::new().fill(rgb(theme.background)).inner_margin(2.0);
            back.show(ui, |ui| ui.label(example.color(rgb(color))));
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    ui.weak("Words of your own, separated by spaces (any case):");
    egui::Grid::new("output-words").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
        let words = &mut form.words;
        let fields = [
            ("Also good", &mut words.good, "e.g. healthy synced"),
            ("Also bad", &mut words.bad, "e.g. degraded"),
            ("Also warnings", &mut words.warn, "e.g. slow"),
            ("Also keywords", &mut words.keywords, "e.g. kubectl"),
            ("Never coloured", &mut words.plain, "e.g. no not up down"),
        ];
        for (label, text, hint) in fields {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(260.0));
            ui.end_row();
        }
    });
}

/// `line` in the colours of its kinds, the rest in the theme's text colour.
fn sample(line: &str, theme: &Theme, scheme: &Scheme) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = egui::FontId::monospace(12.0);
    let chars: Vec<char> = line.chars().collect();
    let mut add = |from: usize, to: usize, color: render::Rgb| {
        let text: String = chars[from..to].iter().collect();
        let format = egui::TextFormat::simple(font.clone(), rgb(color));
        job.append(&text, 0.0, format);
    };
    let mut at = 0;
    for span in colorize::spans_with(line, scheme) {
        add(at, span.start, theme.foreground);
        add(span.start, span.end, render::kind_color(theme, span.kind, scheme));
        at = span.end;
    }
    add(at, chars.len(), theme.foreground);
    job
}

fn rgb([r, g, b]: render::Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The form without `[keys]`.
    fn form(appearance: &Appearance, updates: bool) -> Form {
        super::form(appearance, updates, &BTreeMap::new(), false)
    }

    #[test]
    fn the_form_keeps_the_users_keys_to_edit() {
        let keys: BTreeMap<String, String> = [("F5".to_owned(), "new-tab".to_owned())].into();
        let mut form = super::form(&Appearance::default(), false, &keys, true);
        assert_eq!((&form.keys, form.mac), (&keys, true));
        keymap::reset(&mut form.keys, form.mac, "new-tab");
        assert!(form.keys.is_empty());
    }

    #[test]
    fn pressed_keys_are_taken_refused_or_asked_about() {
        let chord = |text| keymap::Chord::parse(text).unwrap();
        let mut form = form(&Appearance::default(), false);
        form.recording = Some("new-tab");
        pressed(&mut form, chord("Escape"));
        assert_eq!((form.recording, form.keys.len()), (None, 0), "Esc cancels");
        form.recording = Some("new-tab");
        pressed(&mut form, chord("Shift+A"));
        assert!(form.keys.is_empty() && form.keys_note.as_ref().unwrap().contains("typing"));
        form.recording = Some("new-tab");
        pressed(&mut form, chord("F5"));
        assert_eq!(form.keys.get("F5").map(String::as_str), Some("new-tab"));
        form.recording = Some("new-tab");
        pressed(&mut form, chord("Ctrl+Shift+C"));
        assert_eq!(form.taking, Some(("new-tab", chord("Ctrl+Shift+C"))), "Copy has it");
        assert!(!form.keys.contains_key("Ctrl+Shift+C"), "not taken before asking");
    }

    #[test]
    fn imported_schemes_are_chosen_under_a_free_name() {
        let scheme = |name: &str| UserScheme {
            name: name.into(),
            foreground: "#ffffff".parse().unwrap(),
            background: "#000000".parse().unwrap(),
            ansi: ["#808080".parse().unwrap(); 16],
        };
        let mut form = form(&Appearance::default(), false);
        add_scheme(&mut form, scheme("Owl"));
        add_scheme(&mut form, scheme("owl"));
        add_scheme(&mut form, scheme("Nord"));
        add_scheme(&mut form, scheme(""));
        let names: Vec<&str> = form.schemes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Owl", "owl (2)", "Nord (2)", "Imported"]);
        assert_eq!(form.custom_colors.as_deref(), Some("Imported"), "the last one chosen");
        let saved = appearance(&form).unwrap();
        assert_eq!(saved.custom_scheme().map(|s| s.name.as_str()), Some("Imported"));

        // A file of several (Windows Terminal): all added, the first chosen.
        add_schemes(&mut form, vec![scheme("Campbell"), scheme("Owl")]);
        let names: Vec<&str> = form.schemes.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Owl", "owl (2)", "Nord (2)", "Imported", "Campbell", "Owl (3)"]);
        assert_eq!(form.custom_colors.as_deref(), Some("Campbell"));
        add_schemes(&mut form, Vec::new());
        assert_eq!(form.custom_colors.as_deref(), Some("Campbell"));
    }

    #[test]
    fn round_trips_and_empty_fields_are_defaults() {
        let set = Appearance {
            theme: ThemeChoice::Light,
            font_size: Some(16),
            font: Some(PathBuf::from("/fonts/Mono.ttf")),
            colors: Colors::Xterm,
            custom_colors: Some("Owl".into()),
            schemes: vec![UserScheme {
                name: "Owl".into(),
                foreground: "#d6deeb".parse().unwrap(),
                background: "#011627".parse().unwrap(),
                ansi: ["#ef5350".parse().unwrap(); 16],
            }],
            start: Start::Shell,
            watch_servers: true,
            shell: Some("/usr/bin/fish".into()),
            shell_args: vec!["-l".into(), "--private".into()],
            sftp: SftpPanel::Manual,
            copy_on_select: true,
            right_click_paste: true,
            osc52_read: true,
            osc52_no_write: true,
            paste_without_asking: true,
            plain_output: true,
            hide_scrollbar: true,
            cursor: CursorShape::Underline,
            cursor_blink: true,
            colorize: Scheme {
                colors: [(Kind::Bad, "#ff5555".parse().unwrap())].into(),
                good: vec!["healthy".into(), "synced".into()],
                plain: vec!["no".into()],
                ..Scheme::default()
            },
            miftah: Miftah {
                offer: false,
                offer_saving: true,
                restore: false,
                saved: vec!["root@db".into()],
            },
        };
        assert_eq!(appearance(&form(&set, true)), Ok(set));
        assert!(form(&Appearance::default(), true).updates);
        let empty = form(&Appearance::default(), false);
        assert_eq!((empty.font_size.as_str(), empty.font.as_str()), ("", ""));
        assert_eq!(appearance(&empty), Ok(Appearance::default()));
        let spaced = Form { font_size: " 12 ".into(), font: "  ".into(), ..empty };
        assert_eq!(appearance(&spaced).unwrap().font_size, Some(12));
        assert_eq!(appearance(&spaced).unwrap().font, None);
    }

    #[test]
    fn shell_arguments_split_on_spaces_and_need_a_program() {
        let empty = form(&Appearance::default(), false);
        let with = |shell: &str, args: &str| {
            appearance(&Form { shell: shell.into(), shell_args: args.into(), ..empty.clone() })
                .expect("valid")
        };
        let set = with(" pwsh ", "  -NoLogo   -NoProfile ");
        assert_eq!(set.shell.as_deref(), Some("pwsh"));
        assert_eq!(set.shell_args, ["-NoLogo", "-NoProfile"]);
        let unset = with("", "-l");
        assert_eq!((unset.shell, unset.shell_args.len()), (None, 0));
    }

    #[test]
    fn refuses_sizes_out_of_range_or_not_numbers() {
        let with =
            |size: &str| Form { font_size: size.into(), ..form(&Appearance::default(), false) };
        for bad in ["5", "73", "12.5", "big", "-1"] {
            assert!(appearance(&with(bad)).unwrap_err().contains("6 to 72"), "{bad}");
        }
        assert!(appearance(&with("72")).is_ok());
    }

    #[test]
    fn words_are_split_on_spaces_and_commas_in_lower_case_once() {
        assert_eq!(split(" Healthy, synced,,healthy  OK "), ["healthy", "synced", "ok"]);
        assert!(split(" , ").is_empty());
        let mut form = form(&Appearance::default(), false);
        form.words.bad = "Degraded".into();
        assert_eq!(appearance(&form).unwrap().colorize.bad, ["degraded"]);
    }
}
