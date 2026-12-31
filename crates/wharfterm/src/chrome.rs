//! The parts of the window around the terminal: the menu bar (every palette
//! command, with its shortcut), the words and icons that name a connection
//! in the toolbar, the session tree and the status bar.

use eframe::egui::{self, Color32, CornerRadius, FontId, Sense, Stroke};
use wharfterm_core::Target;
use wharfterm_core::transport::ssh::Security;

use crate::keymap::Keymap;
use crate::palette::Command;
use crate::style::{self, icon};

/// Something a menu entry asks the window to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Command(Command),
    /// Open the command palette.
    Palette,
    /// Import sessions from OpenSSH, PuTTY or MobaXterm.
    ImportSessions,
    /// Close the window.
    Quit,
    /// Show the version and licence.
    About,
}

/// An entry of a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Do(Action),
    Separator,
    /// A submenu with a title.
    Sub(&'static str, &'static [Item]),
}

const fn c(command: Command) -> Item {
    Item::Do(Action::Command(command))
}

const SEP: Item = Item::Separator;

/// The menu bar, menu by menu.
pub const MENUS: &[(&str, &[Item])] = &[
    (
        "Session",
        &[
            c(Command::NewTab),
            c(Command::NewProfile),
            c(Command::DuplicateTab),
            c(Command::ReconnectTab),
            SEP,
            Item::Do(Action::ImportSessions),
            c(Command::ImportProfiles),
            c(Command::ExportProfiles),
            SEP,
            c(Command::ClosePane),
            Item::Do(Action::Quit),
        ],
    ),
    (
        "Edit",
        &[
            c(Command::Copy),
            c(Command::Paste),
            SEP,
            c(Command::Find),
            SEP,
            c(Command::EditSnippets),
            c(Command::MiftahPasswords),
            c(Command::RecordMacro),
            c(Command::StopMacro),
            SEP,
            c(Command::Appearance),
        ],
    ),
    (
        "View",
        &[
            c(Command::SessionTree),
            SEP,
            c(Command::Timestamps),
            c(Command::OutputColors),
            c(Command::HexView),
            SEP,
            c(Command::ZoomIn),
            c(Command::ZoomOut),
            c(Command::ZoomReset),
            SEP,
            c(Command::SplitSideBySide),
            c(Command::SplitAboveBelow),
            Item::Sub(
                "Focus",
                &[
                    c(Command::FocusLeft),
                    c(Command::FocusRight),
                    c(Command::FocusUp),
                    c(Command::FocusDown),
                ],
            ),
            Item::Sub(
                "Move divider",
                &[
                    c(Command::DividerLeft),
                    c(Command::DividerRight),
                    c(Command::DividerUp),
                    c(Command::DividerDown),
                ],
            ),
            SEP,
            Item::Sub(
                "Tabs",
                &[
                    c(Command::NextTab),
                    c(Command::PreviousTab),
                    c(Command::MoveTabLeft),
                    c(Command::MoveTabRight),
                    c(Command::RenameTab),
                ],
            ),
        ],
    ),
    (
        "Terminal",
        &[
            c(Command::BrowseFiles),
            Item::Sub(
                "Transfer files",
                &[
                    c(Command::SendZmodem),
                    c(Command::ReceiveZmodem),
                    c(Command::SendYmodem),
                    c(Command::ReceiveYmodem),
                    c(Command::SendXmodem),
                ],
            ),
            SEP,
            c(Command::LogRaw),
            c(Command::LogText),
            c(Command::StopLog),
            SEP,
            Item::Sub(
                "Broadcast input",
                &[
                    c(Command::BroadcastTab),
                    c(Command::BroadcastAll),
                    c(Command::BroadcastPick),
                    c(Command::BroadcastOff),
                ],
            ),
            c(Command::SendBreak),
            SEP,
            c(Command::Tmux),
        ],
    ),
    (
        "Tools",
        &[
            c(Command::Tunnels),
            c(Command::NewSshKey),
            c(Command::EditHighlights),
            SEP,
            c(Command::Lock),
            SEP,
            Item::Do(Action::Palette),
        ],
    ),
    ("Help", &[c(Command::UpdateCheck), SEP, Item::Do(Action::About)]),
];

impl Action {
    /// The text of the entry.
    pub fn label(self) -> &'static str {
        match self {
            Action::Command(command) => command.label(),
            Action::Palette => "All commands...",
            Action::ImportSessions => "Import sessions (OpenSSH, PuTTY, MobaXterm)...",
            Action::Quit => "Quit",
            Action::About => "About Wharfterm",
        }
    }

    /// The keyboard shortcut: the user's from `[keys]`, else the default.
    pub fn shortcut(self, keys: &Keymap) -> Option<String> {
        match self {
            Action::Command(command) => keys.chord(command).map(|chord| chord.to_string()),
            Action::Palette => keys.palette_keys(),
            Action::Quit => keys.mac().then(|| "Cmd+Q".to_owned()),
            Action::ImportSessions | Action::About => None,
        }
    }
}

/// Draw the menu bar; the entry clicked, if any.
pub fn menu_bar(ui: &mut egui::Ui, keys: &Keymap) -> Option<Action> {
    let mut chosen = None;
    let mut popups = Vec::with_capacity(MENUS.len());
    let mut hovered = None;
    egui::MenuBar::new().ui(ui, |ui| {
        for (title, items) in MENUS {
            let button = ui.menu_button(*title, |ui| {
                ui.set_min_width(280.0);
                if let Some(action) = menu_items(ui, items, keys, &|_| true) {
                    chosen = Some(action);
                    ui.close();
                }
            });
            let popup = egui::Popup::default_response_id(&button.response);
            if button.response.hovered() {
                hovered = Some(popup);
            }
            popups.push(popup);
        }
    });
    // Like a desktop menu bar: once one menu is open, pointing at another
    // title opens that one, no click needed.
    let ctx = ui.ctx();
    if let Some(hovered) = hovered
        && chosen.is_none()
        && !egui::Popup::is_id_open(ctx, hovered)
        && popups.iter().any(|&popup| egui::Popup::is_id_open(ctx, popup))
    {
        egui::Popup::open_id(ctx, hovered);
        ctx.request_repaint();
    }
    chosen
}

/// Draw `items`; entries for which `enabled` is false are greyed out.
fn menu_items(
    ui: &mut egui::Ui,
    items: &[Item],
    keys: &Keymap,
    enabled: &dyn Fn(Action) -> bool,
) -> Option<Action> {
    let mut chosen = None;
    for item in items {
        match *item {
            Item::Separator => {
                ui.separator();
            }
            Item::Sub(title, items) => {
                ui.menu_button(title, |ui| {
                    ui.set_min_width(240.0);
                    if let Some(action) = menu_items(ui, items, keys, enabled) {
                        chosen = Some(action);
                    }
                });
            }
            Item::Do(action) => {
                let mut button = egui::Button::new(action.label());
                if let Some(text) = action.shortcut(keys) {
                    button = button.shortcut_text(text);
                }
                if ui.add_enabled(enabled(action), button).clicked() {
                    chosen = Some(action);
                }
            }
        }
    }
    chosen
}

/// What the terminal's right-click menu chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermChoice {
    Command(Command),
    /// Open the session's profile in the form, to edit its login
    /// automation (expect rules).
    Triggers,
    SelectAll,
    ClearScrollback,
    ClearScreen,
    ClearAll,
    SoftReset,
    HardReset,
    /// Colour every occurrence of the selected text.
    Highlight([u8; 3]),
    /// Open the highlight editor with the selected text filled in.
    HighlightText,
}

/// Plain entries of the terminal menu, drawn after the commands.
const TERMINAL_EXTRAS: &[(&str, TermChoice)] = &[
    ("Select All", TermChoice::SelectAll),
    ("Clear Scrollback", TermChoice::ClearScrollback),
    ("Clear Screen", TermChoice::ClearScreen),
    ("Clear All", TermChoice::ClearAll),
];

/// The right-click menu of a terminal pane, before "Session Triggers...".
const TERMINAL_MENU: &[Item] = &[
    c(Command::Copy),
    c(Command::Paste),
    SEP,
    c(Command::Find),
    SEP,
    Item::Sub("Log", &[c(Command::LogRaw), c(Command::LogText), c(Command::StopLog)]),
    Item::Sub(
        "Transfer Binary",
        &[
            c(Command::SendZmodem),
            c(Command::ReceiveZmodem),
            c(Command::SendYmodem),
            c(Command::ReceiveYmodem),
            c(Command::SendXmodem),
        ],
    ),
];

/// Draw the terminal's right-click menu. Copy is greyed without a
/// selection, Session Triggers for a session not opened from a profile.
pub fn terminal_menu(
    ui: &mut egui::Ui,
    keys: &Keymap,
    has_selection: bool,
    has_profile: bool,
) -> Option<TermChoice> {
    ui.set_min_width(240.0);
    let enabled = |action: Action| has_selection || action != Action::Command(Command::Copy);
    let mut chosen = match menu_items(ui, TERMINAL_MENU, keys, &enabled) {
        Some(Action::Command(command)) => Some(TermChoice::Command(command)),
        _ => None,
    };
    ui.separator();
    // Colour dots: highlight the selected text everywhere in that colour.
    ui.add_enabled_ui(has_selection, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (name, text) in crate::profile_form::COLOR_PRESETS {
                let Some(rgb) = wharfterm_core::profile::parse_color(text) else { continue };
                let shown = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                let label = format!("Highlight in {name}");
                if swatch(ui, Some(shown), false, &label).clicked() {
                    chosen = Some(TermChoice::Highlight(rgb));
                }
            }
        });
        if ui.button("Highlight Text...").clicked() {
            chosen = Some(TermChoice::HighlightText);
        }
    });
    ui.separator();
    for (index, &(label, choice)) in TERMINAL_EXTRAS.iter().enumerate() {
        // Select All, then the three Clear entries in a group of their own.
        if index == 1 {
            ui.separator();
        }
        if ui.button(label).clicked() {
            chosen = Some(choice);
        }
    }
    ui.menu_button("Reset", |ui| {
        ui.set_min_width(240.0);
        let soft = egui::Button::new("Soft reset").shortcut_text("modes, colours");
        if ui.add(soft).clicked() {
            chosen = Some(TermChoice::SoftReset);
        }
        let hard = egui::Button::new("Hard reset").shortcut_text("also clears text");
        if ui.add(hard).clicked() {
            chosen = Some(TermChoice::HardReset);
        }
    });
    ui.separator();
    if ui.add_enabled(has_profile, egui::Button::new("Session Triggers...")).clicked() {
        chosen = Some(TermChoice::Triggers);
    }
    chosen
}

/// In the status bar: whether the SSH connection is safe from a quantum
/// computer, and on hovering all it is protected with.
pub fn security_label(ui: &mut egui::Ui, security: &Security) {
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    let label = match security.post_quantum {
        true => {
            let text = format!("{}  Post-quantum", icon::SHIELD_CHECK);
            egui::RichText::new(text).color(style::accent(ui.visuals()))
        }
        false => egui::RichText::new(format!("{}  Classical", icon::SHIELD)).color(weak),
    };
    ui.label(label).on_hover_text(security_text(security));
}

/// A server not heard for this long is said to be silent: it speaks every
/// 3 seconds.
const MOSH_SILENT: std::time::Duration = std::time::Duration::from_secs(7);

/// How a Mosh shell's link is doing: the round trip, or since when the
/// server is silent.
pub fn mosh_label(ui: &mut egui::Ui, link: &wharfterm_core::transport::mosh::Link) {
    let silent = link.silent_for();
    // Nothing else redraws the window while the server is silent.
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    if silent > MOSH_SILENT {
        let text = format!("Mosh: no answer for {} s, still trying", silent.as_secs());
        let tip = "The shell goes on when the network is back. What you type is kept.";
        ui.colored_label(ui.visuals().warn_fg_color, text).on_hover_text(tip);
        return;
    }
    let text = match link.round_trip() {
        Some(trip) => format!("Mosh {} ms", trip.as_millis()),
        None => "Mosh".to_owned(),
    };
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    let tip = "The shell runs over Mosh; this is the round trip to the server";
    ui.label(egui::RichText::new(text).color(weak)).on_hover_text(tip);
}

fn ssh_name(mosh: bool) -> &'static str {
    if mosh { "Mosh" } else { "SSH" }
}

fn security_text(security: &Security) -> String {
    let what = match security.post_quantum {
        true => "A recording of this session stays unreadable, even for a quantum computer.",
        false => {
            "This server has no post-quantum key exchange. A recording of this session \
                  could be read by a quantum computer one day."
        }
    };
    let kind = |post_quantum| if post_quantum { " (post-quantum)" } else { "" };
    let login = match &security.login_key {
        Some(key) => format!("{key}{}", kind(security.login_key_post_quantum)),
        None => "no key".to_owned(),
    };
    format!(
        "{what}\n\nKey exchange: {}\nCipher: {}\nServer key: {}{}\nLogin key: {login}",
        security.key_exchange,
        security.cipher,
        security.host_key,
        kind(security.host_key_post_quantum),
    )
}

/// Where a connection goes, in a few words: "SSH deploy@web1:22".
/// `None` is the local shell.
pub fn describe(target: Option<&Target>) -> String {
    match target {
        None | Some(Target::Shell { program: None }) => "Local shell".to_owned(),
        Some(Target::Shell { program: Some(program) }) => format!("Local: {program}"),
        Some(Target::Ssh { host, port, user, mosh, .. }) => match user {
            Some(user) => format!("{} {user}@{host}:{port}", ssh_name(*mosh)),
            None => format!("{} {host}:{port}", ssh_name(*mosh)),
        },
        Some(Target::Telnet { host, port, .. }) => format!("Telnet {host}:{port}"),
        Some(Target::Tcp { host, port, .. }) => format!("TCP {host}:{port}"),
        Some(Target::Vnc { host, port, .. }) => format!("VNC {host}:{port}"),
        Some(Target::Rdp { host, port, user, .. }) => match user {
            Some(user) => format!("RDP {user}@{host}:{port}"),
            None => format!("RDP {host}:{port}"),
        },
        Some(Target::Serial { device, baud }) => format!("Serial {device} at {baud} baud"),
    }
}

/// A row of the session tree: indented, an icon in its colour, the name.
pub fn tree_row(
    ui: &mut egui::Ui,
    depth: usize,
    glyph: &str,
    glyph_color: Color32,
    text: &str,
    strong: bool,
    selected: bool,
) -> egui::Response {
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let size = egui::vec2(ui.available_width(), 26.0);
    // Dragged too: the session tree moves rows by drag and drop.
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    let painter = ui.painter_at(rect);
    if selected {
        let fill = ui.visuals().selection.bg_fill;
        painter.rect_filled(rect, CornerRadius::same(6), fill);
    } else if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(6), surfaces.hover);
    }
    let left = rect.left() + 6.0 + depth as f32 * 16.0;
    let y = rect.center().y;
    let glyph_font = FontId::proportional(15.0);
    let glyph_pos = egui::pos2(left + 8.0, y);
    painter.text(glyph_pos, egui::Align2::CENTER_CENTER, glyph, glyph_font, glyph_color);
    let font = FontId::proportional(13.5);
    let color = if strong { surfaces.text } else { surfaces.text.gamma_multiply(0.92) };
    let text_pos = egui::pos2(left + 22.0, y);
    painter.text(text_pos, egui::Align2::LEFT_CENTER, text, font, color);
    response
}

/// Height of the tab bar's tabs, in points.
pub const TAB_HEIGHT: f32 = 32.0;

/// What a tab drawn by [`tab`] reports.
pub struct TabResponse {
    /// The tab itself: click, drag, double click, context menu.
    pub tab: egui::Response,
    /// Its close button was clicked.
    pub close: bool,
}

/// A tab of the tab bar: the kind's icon in its colour, the title, and a
/// close button inside (shown on the active tab and under the pointer).
/// `face` is the fill and text colour of the active tab, the terminal's
/// background and foreground, so the tab and its terminal read as one piece
/// (and its title stays readable on a light scheme in a dark window).
pub fn tab(
    ui: &mut egui::Ui,
    active: bool,
    glyph: &str,
    glyph_color: Color32,
    title: &str,
    (face, ink): (Color32, Color32),
    closable: bool,
) -> TabResponse {
    let dark = ui.visuals().dark_mode;
    let surfaces = style::surfaces(dark);
    let font = FontId::proportional(13.5);
    let text_color = if active { ink } else { surfaces.weak };
    let galley = ui.painter().layout_no_wrap(title.to_owned(), font, text_color);
    let pad = 12.0;
    let close_size = if closable { 18.0 } else { 0.0 };
    let width = pad + 18.0 + 6.0 + galley.size().x + 8.0 + close_size + pad * 0.6;
    let size = egui::vec2(width.max(80.0), TAB_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let hovered = response.hovered();
    let painter = ui.painter_at(rect);
    let corners = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
    if active {
        painter.rect_filled(rect, corners, face);
        let line = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), 2.0));
        let top = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
        painter.rect_filled(line, top, style::accent(ui.visuals()));
    } else if hovered {
        painter.rect_filled(rect.shrink2(egui::vec2(0.0, 3.0)), corners, surfaces.hover);
    }
    let y = rect.center().y + 1.0;
    let glyph_pos = egui::pos2(rect.left() + pad + 9.0, y);
    let glyph_font = FontId::proportional(16.0);
    painter.text(glyph_pos, egui::Align2::CENTER_CENTER, glyph, glyph_font, glyph_color);
    let text_pos = egui::pos2(rect.left() + pad + 24.0, y - galley.size().y / 2.0);
    painter.galley(text_pos, galley, text_color);
    let mut close = false;
    if closable {
        let centre = egui::pos2(rect.right() - pad * 0.6 - close_size / 2.0, y);
        let close_rect = egui::Rect::from_center_size(centre, egui::vec2(close_size, close_size));
        let button = ui.interact(close_rect, response.id.with("close"), Sense::click());
        if active || hovered || button.hovered() {
            if button.hovered() {
                painter.circle_filled(centre, close_size / 2.0, surfaces.hover);
            }
            let color = match (button.hovered(), active) {
                (true, _) => surfaces.text,
                (false, true) => ink.gamma_multiply(0.7),
                (false, false) => surfaces.weak,
            };
            painter.text(
                centre,
                egui::Align2::CENTER_CENTER,
                icon::X,
                FontId::proportional(12.0),
                color,
            );
        }
        close = button.on_hover_text("Close tab").clicked();
    }
    if !active {
        // A thin line between inactive tabs.
        let x = rect.right();
        let stroke = Stroke::new(1.0_f32, surfaces.line);
        painter.line_segment(
            [egui::pos2(x - 0.5, rect.top() + 9.0), egui::pos2(x - 0.5, rect.bottom() - 9.0)],
            stroke,
        );
    }
    TabResponse { tab: response, close }
}

/// A profile's colour as a stripe along the bottom of its tab.
pub fn tab_stripe(ui: &egui::Ui, tab: egui::Rect, color: Color32) {
    let stripe = egui::Rect::from_min_max(
        egui::pos2(tab.left() + 6.0, tab.bottom() - 3.0),
        egui::pos2(tab.right() - 6.0, tab.bottom()),
    );
    ui.painter().rect_filled(stripe, CornerRadius::same(1), color);
}

/// A colour square to pick (`None`: a crossed-out empty square), outlined
/// when chosen; `name` is its tooltip and accessibility label.
pub fn swatch(
    ui: &mut egui::Ui,
    color: Option<Color32>,
    chosen: bool,
    name: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, name)
    });
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    let inner = rect.shrink(4.0);
    match color {
        Some(color) => {
            painter.rect_filled(inner, CornerRadius::same(3), color);
        }
        None => {
            let stroke = Stroke::new(1.0_f32, surfaces.weak);
            painter.rect_stroke(inner, CornerRadius::same(3), stroke, egui::StrokeKind::Inside);
            painter.line_segment([inner.left_bottom(), inner.right_top()], stroke);
        }
    }
    if chosen || response.hovered() {
        let ring = if chosen { style::accent(ui.visuals()) } else { surfaces.weak };
        let stroke = Stroke::new(2.0_f32, ring);
        painter.rect_stroke(
            rect.shrink(1.0),
            CornerRadius::same(5),
            stroke,
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_text(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::ALL;

    fn commands(items: &[Item], out: &mut Vec<Command>) {
        for item in items {
            match item {
                Item::Do(Action::Command(command)) => out.push(*command),
                Item::Sub(_, items) => commands(items, out),
                _ => {}
            }
        }
    }

    #[test]
    fn what_a_connection_is_protected_with() {
        let mut security = Security {
            key_exchange: "mlkem768x25519-sha256".into(),
            post_quantum: true,
            cipher: "aes256-gcm@openssh.com".into(),
            host_key: "ssh-ed25519".into(),
            login_key: Some("ssh-mldsa44-ed25519".into()),
            login_key_post_quantum: true,
            ..Security::default()
        };
        let text = security_text(&security);
        assert!(text.contains("stays unreadable") && text.contains("Server key: ssh-ed25519\n"));
        assert!(text.ends_with("Login key: ssh-mldsa44-ed25519 (post-quantum)"));
        (security.post_quantum, security.login_key) = (false, None);
        let text = security_text(&security);
        assert!(text.contains("no post-quantum key exchange") && text.ends_with("no key"));
    }

    #[test]
    fn terminal_menu_has_the_pane_commands() {
        let mut found = Vec::new();
        commands(TERMINAL_MENU, &mut found);
        for command in [Command::Copy, Command::Paste, Command::Find, Command::StopLog] {
            assert!(found.contains(&command), "{command:?}");
        }
        assert!(found.contains(&Command::ReceiveZmodem) && found.contains(&Command::SendXmodem));
    }

    #[test]
    fn every_palette_command_is_in_the_menus_once() {
        let mut found = Vec::new();
        for (_, items) in MENUS {
            commands(items, &mut found);
        }
        for command in ALL {
            let times = found.iter().filter(|c| *c == command).count();
            assert_eq!(times, 1, "{command:?} is in the menus {times} times");
        }
        assert_eq!(found.len(), ALL.len());
    }

    #[test]
    fn targets_are_described() {
        assert_eq!(describe(None), "Local shell");
        let ssh = Target::ssh("web1", 22, Some("deploy".to_owned()));
        assert_eq!(describe(Some(&ssh)), "SSH deploy@web1:22");
        let serial = Target::Serial { device: "/dev/ttyUSB0".to_owned(), baud: 115_200 };
        assert_eq!(describe(Some(&serial)), "Serial /dev/ttyUSB0 at 115200 baud");
    }
}
