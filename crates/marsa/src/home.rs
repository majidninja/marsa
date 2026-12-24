//! The start page, shown in the Home tab: quick connect, buttons for every
//! kind of new session, recent and saved sessions, the serial ports of this
//! machine, and the keys worth knowing.

use eframe::egui::{self, Color32, CornerRadius, FontId, Sense, Stroke, StrokeKind};
use marsa_core::transport::serial::{self, PortInfo};
use marsa_core::{Profile, Target};

use crate::chrome;
use crate::keymap::Keymap;
use crate::palette::Command;
use crate::profile_form::Kind as FormKind;
use crate::quick;
use crate::recent::{Entry, Recent};
use crate::style::{self, Kind, icon};
use crate::tunnel_form;

/// What the page asks the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Quick(String),
    /// Open the saved profile at this index.
    Profile(usize),
    EditProfile(usize),
    LocalShell,
    /// The profile form, set to this kind.
    New(FormKind),
    /// The same window, set to an SSH tunnel.
    NewTunnel,
    /// Open this serial device at 115200 baud.
    Serial(String),
    Import,
    ClearRecent,
    Settings,
    Palette,
}

/// What the page keeps between frames.
#[derive(Debug, Default)]
pub struct Home {
    /// The quick connect line being typed.
    pub quick: String,
    /// The serial ports found, or why they could not be listed; `None`
    /// until first looked at.
    ports: Option<Result<Vec<PortInfo>, String>>,
}

impl Home {
    fn ports(&mut self) -> &Result<Vec<PortInfo>, String> {
        self.ports.get_or_insert_with(|| serial::list_ports().map_err(|e| e.to_string()))
    }
}

/// The widest the page's content grows, in points.
const PAGE_WIDTH: f32 = 960.0;

/// Draw the page; what was clicked, if anything.
pub fn show(
    ui: &mut egui::Ui,
    home: &mut Home,
    profiles: &[Profile],
    recent: &Recent,
    keymap: &Keymap,
) -> Option<Pick> {
    let mut pick = None;
    let dark = ui.visuals().dark_mode;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let width = ui.available_width().min(PAGE_WIDTH);
        let side = ((ui.available_width() - width) / 2.0).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.add_space(28.0);
                header(ui);
                ui.add_space(22.0);
                quick_connect(ui, home, &mut pick);
                ui.add_space(26.0);
                style::heading(ui, "New session");
                ui.add_space(6.0);
                new_cards(ui, width, dark, &mut pick);
                ui.add_space(26.0);
                ui.columns(2, |columns| {
                    recent_list(&mut columns[0], profiles, recent, &mut pick);
                    saved_list(&mut columns[1], profiles, &mut pick);
                });
                ui.add_space(26.0);
                ports_list(ui, home, &mut pick);
                ui.add_space(26.0);
                keys(ui, keymap, &mut pick);
                ui.add_space(28.0);
            });
        });
    });
    if pick.is_none() && ui.input(|i| i.key_pressed(egui::Key::F5)) {
        home.ports = None;
    }
    pick
}

fn header(ui: &mut egui::Ui) {
    let accent = style::accent(ui.visuals());
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(icon::ANCHOR).size(44.0).color(accent));
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.label(egui::RichText::new("Marsa").size(30.0).strong());
            let line = "Terminal and remote access: SSH, SFTP, serial, Telnet and raw TCP";
            ui.label(egui::RichText::new(line).color(weak));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let version = format!("v{}", env!("CARGO_PKG_VERSION"));
            ui.label(egui::RichText::new(version).color(weak));
        });
    });
}

fn quick_connect(ui: &mut egui::Ui, home: &mut Home, pick: &mut Option<Pick>) {
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let frame = egui::Frame::new()
        .fill(surfaces.raised)
        .stroke(Stroke::new(1.0_f32, surfaces.line))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(16));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let height = 34.0;
            ui.label(
                egui::RichText::new(icon::LIGHTNING).size(22.0).color(style::accent(ui.visuals())),
            );
            let button_width = 110.0;
            let field = egui::TextEdit::singleline(&mut home.quick)
                .hint_text("Connect to... ssh user@host, serial /dev/ttyUSB0 115200, telnet host")
                .font(FontId::proportional(16.0))
                .margin(egui::Margin::symmetric(10, 8))
                .desired_width(ui.available_width() - button_width - 12.0);
            let field = ui.add(field).on_hover_text(quick::HELP);
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let words = egui::RichText::new("Connect").size(15.0).strong().color(Color32::WHITE);
            let go = egui::Button::new(words)
                .fill(style::ACCENT_ON_LIGHT)
                .min_size(egui::vec2(button_width, height));
            let go = ui.add(go).clicked();
            if (enter || go) && !home.quick.trim().is_empty() {
                *pick = Some(Pick::Quick(std::mem::take(&mut home.quick)));
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new("Try").color(surfaces.weak));
            let examples = [
                "ssh user@host",
                "telnet host",
                "serial /dev/ttyUSB0 115200",
                "tcp host:7",
                "shell",
            ];
            for example in examples {
                let chip = egui::Button::new(egui::RichText::new(example).monospace().size(12.0))
                    .corner_radius(CornerRadius::same(10));
                if ui.add(chip).on_hover_text("Put this in the field").clicked() {
                    home.quick = example.to_owned();
                }
            }
        });
    });
}

/// A clickable card with an icon on a tinted disc, a title and a line.
fn card(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    glyph: &str,
    color: Color32,
    title: &str,
    line: &str,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let hovered = response.hovered();
    let fill = if hovered { surfaces.hover } else { surfaces.raised };
    let stroke = match hovered {
        true => Stroke::new(1.5_f32, color),
        false => Stroke::new(1.0_f32, surfaces.line),
    };
    let painter = ui.painter_at(rect.expand(2.0));
    painter.rect(rect, CornerRadius::same(12), fill, stroke, StrokeKind::Inside);
    let disc = egui::pos2(rect.left() + 30.0, rect.top() + 30.0);
    painter.circle_filled(disc, 18.0, color.gamma_multiply(0.18));
    painter.text(disc, egui::Align2::CENTER_CENTER, glyph, FontId::proportional(20.0), color);
    let left = rect.left() + 14.0;
    let title_pos = egui::pos2(left, rect.top() + 60.0);
    let font = FontId::proportional(15.0);
    painter.text(title_pos, egui::Align2::LEFT_TOP, title, font, surfaces.text);
    let line_pos = egui::pos2(left, rect.top() + 80.0);
    let small = FontId::proportional(12.0);
    painter.text(line_pos, egui::Align2::LEFT_TOP, line, small, surfaces.weak);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

fn new_cards(ui: &mut egui::Ui, width: f32, dark: bool, pick: &mut Option<Pick>) {
    let new = |kind: Kind, line, form| {
        let tip = format!("New saved {} session", kind.name());
        (kind.icon(), kind.color(dark), kind.name(), line, tip, Pick::New(form))
    };
    let (shell, way) = (Kind::Local, tunnel_form::Kind::Local.color(dark));
    let tip = "Open a tab on this machine's shell".to_owned();
    let line = "Open a shell here";
    let shell = (shell.icon(), shell.color(dark), shell.name(), line, tip, Pick::LocalShell);
    let tip = "New saved tunnel, which runs without a tab".to_owned();
    let cards = [
        shell,
        new(Kind::Ssh, "Secure shell and SFTP", FormKind::Ssh),
        (icon::SUBWAY, way, "SSH tunnel", "Ports through SSH", tip, Pick::NewTunnel),
        new(Kind::Serial, "Console cable, USB", FormKind::Serial),
        new(Kind::Telnet, "Switches, old gear", FormKind::Telnet),
        new(Kind::Tcp, "Raw socket", FormKind::Tcp),
    ];
    let gap = ui.spacing().item_spacing.x;
    let count = cards.len() as f32;
    let size = egui::vec2(((width - gap * (count - 1.0)) / count).max(140.0), 104.0);
    ui.horizontal_wrapped(|ui| {
        for (glyph, color, name, line, tip, picked) in cards {
            if card(ui, size, glyph, color, name, line).on_hover_text(tip).clicked() {
                *pick = Some(picked);
            }
        }
    });
}

/// One clickable row: icon in its colour, a name and a weaker line.
fn row(ui: &mut egui::Ui, target: Option<&Target>, name: &str, line: &str) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let kind = Kind::of(target);
    let surfaces = style::surfaces(dark);
    let height = 40.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::click());
    let painter = ui.painter_at(rect);
    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(8), surfaces.hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let glyph = egui::pos2(rect.left() + 18.0, rect.center().y);
    let font = FontId::proportional(18.0);
    painter.text(glyph, egui::Align2::CENTER_CENTER, kind.icon(), font, kind.color(dark));
    let left = rect.left() + 38.0;
    let name_pos = egui::pos2(left, rect.top() + 4.0);
    let font = FontId::proportional(14.0);
    painter.text(name_pos, egui::Align2::LEFT_TOP, name, font, surfaces.text);
    let line_pos = egui::pos2(left, rect.top() + 22.0);
    let small = FontId::proportional(11.5);
    painter.text(line_pos, egui::Align2::LEFT_TOP, line, small, surfaces.weak);
    response
}

fn empty_note(ui: &mut egui::Ui, text: &str) {
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    ui.add_space(6.0);
    ui.label(egui::RichText::new(text).color(weak).italics());
}

fn recent_list(ui: &mut egui::Ui, profiles: &[Profile], recent: &Recent, pick: &mut Option<Pick>) {
    ui.horizontal(|ui| {
        style::heading(ui, "Recent");
        if !recent.entries().is_empty() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Clear").on_hover_text("Forget recent sessions").clicked() {
                    *pick = Some(Pick::ClearRecent);
                }
            });
        }
    });
    let mut shown = 0;
    for entry in recent.entries().iter().take(6) {
        match entry {
            Entry::Profile(name) => {
                let Some(index) = profiles.iter().position(|p| &p.name == name) else { continue };
                let target = &profiles[index].target;
                let line = chrome::describe(Some(target));
                if row(ui, Some(target), name, &line).clicked() {
                    *pick = Some(Pick::Profile(index));
                }
            }
            Entry::Quick(text) => {
                let target = quick::parse(text).ok();
                let line = format!("Quick connect: {}", chrome::describe(target.as_ref()));
                if row(ui, target.as_ref(), text, &line).clicked() {
                    *pick = Some(Pick::Quick(text.clone()));
                }
            }
        }
        shown += 1;
    }
    if shown == 0 {
        empty_note(ui, "Sessions you open show up here.");
    }
}

fn saved_list(ui: &mut egui::Ui, profiles: &[Profile], pick: &mut Option<Pick>) {
    ui.horizontal(|ui| {
        style::heading(ui, "Saved sessions");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let hint = "Add the sessions of OpenSSH, PuTTY or MobaXterm";
            if ui.small_button("Import...").on_hover_text(hint).clicked() {
                *pick = Some(Pick::Import);
            }
        });
    });
    if profiles.is_empty() {
        empty_note(ui, "No saved sessions yet: create one above, or import them.");
        return;
    }
    const SHOWN: usize = 6;
    for (index, profile) in profiles.iter().enumerate().take(SHOWN) {
        let line = match profile.group.is_empty() {
            true => chrome::describe(Some(&profile.target)),
            false => {
                format!("{}  \u{b7}  {}", profile.group, chrome::describe(Some(&profile.target)))
            }
        };
        let response = row(ui, Some(&profile.target), &profile.name, &line);
        if response.clicked() {
            *pick = Some(Pick::Profile(index));
        }
        response.context_menu(|ui| {
            if ui.button("Open").clicked() {
                *pick = Some(Pick::Profile(index));
            }
            if ui.button("Edit...").clicked() {
                *pick = Some(Pick::EditProfile(index));
            }
        });
    }
    if profiles.len() > SHOWN {
        empty_note(ui, &format!("{} more in the session tree.", profiles.len() - SHOWN));
    }
}

fn ports_list(ui: &mut egui::Ui, home: &mut Home, pick: &mut Option<Pick>) {
    let mut refresh = false;
    ui.horizontal(|ui| {
        style::heading(ui, "Serial ports on this machine");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = ui.small_button(format!("{} Refresh", icon::ARROWS_CLOCKWISE));
            refresh = button.on_hover_text("Look for ports again (F5)").clicked();
        });
    });
    if refresh {
        home.ports = None;
    }
    match home.ports() {
        Err(e) => empty_note(ui, &format!("Cannot list the serial ports: {e}")),
        Ok(ports) if ports.is_empty() => empty_note(ui, "No serial ports found."),
        Ok(ports) => {
            let ports = ports.clone();
            ui.horizontal_wrapped(|ui| {
                for port in ports {
                    let text = match port.description.is_empty() {
                        true => format!("{}  {}", icon::USB, port.name),
                        false => {
                            format!("{}  {}  \u{b7}  {}", icon::USB, port.name, port.description)
                        }
                    };
                    let button = ui.button(text).on_hover_text("Open at 115200 baud");
                    if button.clicked() {
                        *pick = Some(Pick::Serial(port.name.clone()));
                    }
                }
            });
        }
    }
}

/// The keys worth knowing, as the user has them (`[keys]`).
fn keys(ui: &mut egui::Ui, keymap: &Keymap, pick: &mut Option<Pick>) {
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let shown = |command| keymap.chord(command).map(|chord| chord.to_string());
    let pairs = [
        (keymap.palette_keys(), "All commands"),
        (shown(Command::NewTab), "New tab"),
        (shown(Command::SplitSideBySide), "Split"),
        (shown(Command::Find), "Find"),
        (shown(Command::SessionTree), "Session tree"),
    ];
    let pairs = pairs.into_iter().filter_map(|(keys, what)| Some((keys?, what)));
    ui.horizontal_wrapped(|ui| {
        style::heading(ui, "Keys");
        ui.add_space(6.0);
        for (keys, what) in pairs {
            let chip = egui::RichText::new(keys).monospace().size(11.5);
            egui::Frame::new()
                .fill(surfaces.raised)
                .stroke(Stroke::new(1.0_f32, surfaces.line))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::symmetric(6, 2))
                .show(ui, |ui| ui.label(chip));
            ui.label(egui::RichText::new(what).color(surfaces.weak));
            ui.add_space(8.0);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(format!("{}  Marsa settings", icon::GEAR_SIX)).clicked() {
                *pick = Some(Pick::Settings);
            }
            if ui.button(format!("{}  All commands", icon::COMMAND)).clicked() {
                *pick = Some(Pick::Palette);
            }
        });
    });
}
