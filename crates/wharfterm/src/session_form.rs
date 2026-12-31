//! The New session window: the kinds along the top, the options in pages
//! beside a side bar, from what every session needs to what few do. The
//! fields and their checks are `profile_form`'s.

use eframe::egui::{self, RichText, TextEdit};
use wharfterm_core::line_ending::LineEnding;
use wharfterm_core::profile::parse_color;
use wharfterm_core::session_log::LogFormat;

use crate::profile_form::{COLOR_PRESETS, Form, Kind, Page};
use crate::style::{self, icon};
use crate::{chrome, expect_edit, picker, snippet_edit, tunnel_form};

/// Width of the window's contents, the tunnel form's too: going from one
/// kind to another moves nothing.
pub const WIDTH: f32 = 828.0;
const SIDE: f32 = 160.0;
/// Width of the names before the fields.
const NAMES: f32 = 110.0;
/// Width of the widest field.
const FIELD: f32 = 440.0;

/// How the last "Test connection" went; `None` while it runs.
pub type Tested = Option<Result<String, String>>;

/// What was clicked.
#[derive(Debug, Default)]
pub struct Asked {
    pub save: bool,
    pub cancel: bool,
    pub test: bool,
    pub browse_key: bool,
    /// Make a tunnel instead.
    pub tunnel: bool,
}

fn page_icon(page: Page) -> &'static str {
    match page {
        Page::General => icon::SLIDERS_HORIZONTAL,
        Page::Connection => icon::PATH,
        Page::Forwarding => icon::ARROWS_LEFT_RIGHT,
        Page::Terminal => icon::TERMINAL_WINDOW,
        Page::Automation => icon::ROBOT,
    }
}

/// Draw the window's contents; the pages are `height` tall and scroll when
/// taller. `folders`: the folders there are, sorted.
pub fn show(
    ui: &mut egui::Ui,
    form: &mut Form,
    error: Option<&str>,
    folders: &[String],
    tested: Option<&Tested>,
    height: f32,
) -> Asked {
    let mut asked = Asked::default();
    let width = WIDTH.min(ui.ctx().content_rect().width() - 48.0);
    ui.set_width(width);
    // A saved session does not turn into a tunnel.
    match tunnel_form::session_kinds(ui, Some(form.kind), form.editing.is_none()) {
        Some(Some(kind)) => form.kind = kind,
        Some(None) => asked.tunnel = true,
        None => {}
    }
    if !Page::of(form.kind).contains(&form.page) {
        form.page = Page::General;
    }
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(4.0);
    ui.horizontal_top(|ui| {
        // Else the separator between the two takes all the height there is.
        ui.set_height(height);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for &page in Page::of(form.kind) {
                side_button(ui, form, page);
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            let area = egui::ScrollArea::vertical().id_salt(form.page).max_height(height);
            area.auto_shrink([false, true]).show(ui, |ui| match form.page {
                Page::General => asked.browse_key = general(ui, form, folders),
                Page::Connection => connection(ui, form),
                Page::Forwarding => forwarding(ui, form),
                Page::Terminal => terminal(ui, form),
                Page::Automation => automation(ui, form),
            });
        });
    });
    ui.add_space(4.0);
    ui.separator();
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        asked.save = ui.add(style::primary_button("Save")).clicked();
        asked.cancel = ui.button("Cancel").clicked();
        if form.kind != Kind::Shell {
            let running = matches!(tested, Some(None));
            let button = style::icon_button(icon::PLUGS, "Test connection");
            let tip = "Connect once (SSH: log in), say how it went, and close";
            asked.test = ui.add_enabled(!running, button).on_hover_text(tip).clicked();
        }
        let red = ui.visuals().error_fg_color;
        let bad = |why: &str| (red, format!("{}  {why}", icon::WARNING_CIRCLE));
        let (color, text) = match (error, tested) {
            (Some(error), _) => bad(error),
            (None, Some(Some(Err(why)))) => bad(why),
            (None, Some(Some(Ok(said)))) => {
                let green = egui::Color32::from_rgb(80, 180, 110);
                (green, format!("{}  {said}", icon::CHECK_CIRCLE))
            }
            (None, Some(None)) => {
                ui.spinner();
                (ui.visuals().text_color(), "Testing...".to_owned())
            }
            (None, None) => return,
        };
        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
    });
    asked.cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
    asked
}

/// A page in the side bar, with a dot when something on it is set.
fn side_button(ui: &mut egui::Ui, form: &mut Form, page: Page) {
    let text = format!("{}  {}", page_icon(page), page.name());
    let button = egui::Button::selectable(form.page == page, text);
    let button = ui.add(button.min_size(egui::vec2(SIDE, 30.0)));
    if form.is_set(page) {
        let at = button.rect.right_center() - egui::vec2(12.0, 0.0);
        let color = match form.page == page {
            true => ui.visuals().selection.stroke.color,
            false => style::accent(ui.visuals()),
        };
        ui.painter().circle_filled(at, 3.0, color);
    }
    if button.clicked() {
        form.page = page;
    }
}

/// The title of a group of fields.
fn group(ui: &mut egui::Ui, title: &str) {
    if ui.min_rect().height() > 1.0 {
        ui.add_space(12.0);
    }
    style::heading(ui, title);
    ui.add_space(3.0);
}

/// A line: the name in its column, then the field.
fn line<R>(ui: &mut egui::Ui, name: &str, field: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let line = ui.horizontal(|ui| {
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(NAMES, 26.0), left, |ui| {
            ui.set_min_width(NAMES);
            ui.label(name);
        });
        field(ui)
    });
    line.inner
}

fn text(ui: &mut egui::Ui, value: &mut String, hint: &str, width: f32) {
    let field = TextEdit::singleline(value).hint_text(hint).margin(egui::Margin::symmetric(6, 4));
    ui.add(field.desired_width(width.min(ui.available_width() - 14.0)));
}

/// Weaker text under a field, in the fields' column.
fn note(ui: &mut egui::Ui, words: &str) {
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    ui.horizontal_top(|ui| {
        ui.add_space(NAMES + ui.spacing().item_spacing.x);
        ui.vertical(|ui| {
            ui.set_max_width(FIELD.min(ui.available_width()));
            ui.add(egui::Label::new(RichText::new(words).size(11.5).color(weak)).wrap());
        });
    });
}

/// What every session needs. True: Browse was clicked.
fn general(ui: &mut egui::Ui, form: &mut Form, folders: &[String]) -> bool {
    let mut browse = false;
    match form.kind {
        Kind::Ssh | Kind::Telnet | Kind::Tcp | Kind::Vnc | Kind::Rdp => {
            group(ui, "Server");
            let port = form.kind.port().map(|port| port.to_string()).unwrap_or_default();
            line(ui, "Host", |ui| {
                text(ui, &mut form.host, "host name or address", FIELD - 116.0);
                ui.label("Port");
                text(ui, &mut form.port, &port, 64.0);
            });
        }
        Kind::Serial => {
            group(ui, "Serial line");
            line(ui, "Device", |ui| {
                text(ui, &mut form.device, "e.g. /dev/ttyUSB0 or COM3", FIELD);
            });
            line(ui, "Speed", |ui| text(ui, &mut form.baud, "115200", 110.0));
        }
        Kind::Shell => {
            group(ui, "Program");
            line(ui, "Program", |ui| text(ui, &mut form.program, "the default shell", FIELD));
        }
    }
    if form.kind == Kind::Ssh {
        line(ui, "User", |ui| {
            text(ui, &mut form.user, "from ~/.ssh/config or local", FIELD);
        });
        line(ui, "Key file", |ui| {
            let tip = "Off: no key file is tried (password login)";
            ui.checkbox(&mut form.use_key, "Use a key file").on_hover_text(tip);
        });
        if form.use_key {
            line(ui, "", |ui| {
                text(ui, &mut form.key, "private key, e.g. ~/.ssh/id_ed25519", FIELD - 186.0);
                let button = style::icon_button(icon::FOLDER_OPEN, "Browse");
                browse = ui.add(button).on_hover_text("Choose the file").clicked();
                picker::key_menu(ui, &mut form.key);
            });
        }
        note(
            ui,
            "Tried in order: the key file (when ticked), the SSH agent, a key named for this host \
             in ~/.ssh/config, then a password (asked, and can be saved in the system keychain).",
        );
    }
    if form.kind == Kind::Rdp {
        line(ui, "User", |ui| text(ui, &mut form.user, "who logs in there", FIELD));
        line(ui, "Domain", |ui| {
            text(ui, &mut form.domain, "only for an account of a Windows domain", FIELD);
        });
        note(ui, "The password is asked for, and can be saved in the system keychain.");
    }
    if form.kind == Kind::Vnc {
        note(
            ui,
            "A password is asked for when the server wants one, and can be saved in the system \
             keychain. VNC itself is not encrypted: across a network you do not trust, go through \
             an SSH server (page Connection).",
        );
    }
    group(ui, "In the session list");
    line(ui, "Name", |ui| text(ui, &mut form.name, "how the list and the tab call it", FIELD));
    line(ui, "Folder", |ui| {
        text(ui, &mut form.group, "none, or e.g. prod/web", FIELD - 48.0);
        let button = egui::Button::new(icon::FOLDER);
        let menu = egui::containers::menu::MenuButton::from_button(button);
        let (button, _) = menu.ui(ui, |ui| {
            if folders.is_empty() {
                ui.label("No folders yet");
            }
            for folder in folders {
                if ui.button(folder).clicked() {
                    form.group.clone_from(folder);
                }
            }
            if !form.group.is_empty() && ui.button("None (clear)").clicked() {
                form.group.clear();
            }
        });
        button.on_hover_text("Choose a folder");
    });
    line(ui, "Tab colour", |ui| color_picker(ui, &mut form.color));
    browse
}

/// The way to the server, and keeping the connection.
fn connection(ui: &mut egui::Ui, form: &mut Form) {
    if form.kind.uses_host() {
        group(ui, "On the way to the server");
        if form.kind == Kind::Ssh {
            line(ui, "Jump hosts", |ui| {
                text(ui, &mut form.jump, "user@host:port, next", FIELD);
            });
            note(
                ui,
                "SSH servers to go through, in order. Empty follows ~/.ssh/config; \
                      \"none\" goes straight there.",
            );
        }
        if form.kind.is_desktop() {
            line(ui, "Through SSH", |ui| {
                text(ui, &mut form.jump, "user@host:port, next", FIELD);
            });
            note(
                ui,
                "SSH servers to go through, in order, or none. The host is then a name the last \
                 one knows; \"localhost\" is that server itself.",
            );
        }
        line(ui, "Proxy", |ui| {
            text(ui, &mut form.proxy, "socks5://host:port or http://host:port", FIELD);
        });
    }
    if form.kind == Kind::Ssh {
        group(ui, "Encryption");
        line(ui, "Post-quantum", |ui| {
            ui.checkbox(&mut form.post_quantum_only, "Refuse a server without it");
        });
        note(
            ui,
            "Post-quantum encryption is used whenever the server has it (OpenSSH 8.9 and later). \
             Without it, a recording made today could be read by a quantum computer one day.",
        );
    }
    group(ui, "Staying connected");
    if form.kind == Kind::Ssh {
        line(ui, "Mosh", |ui| {
            ui.checkbox(&mut form.mosh, "Run the shell over Mosh");
        });
        note(
            ui,
            "The shell stays through sleep, a new network and lost packets. The server needs the \
             mosh package and open UDP ports 60000 to 61000. Files and tunnels stay on SSH; X11 \
             is not forwarded.",
        );
    }
    line(ui, "Reconnect", |ui| {
        ui.checkbox(&mut form.reconnect, "By itself when the connection fails");
    });
    if form.kind == Kind::Ssh {
        line(ui, "Keep-alive", |ui| {
            text(ui, &mut form.keepalive, "30", 64.0);
            ui.label("seconds; 0 for off");
        });
    }
}

/// What else the SSH connection carries.
fn forwarding(ui: &mut egui::Ui, form: &mut Form) {
    group(ui, "Ports, while the session is open");
    line(ui, "Tunnels", |ui| {
        let field = TextEdit::multiline(&mut form.tunnels)
            .desired_rows(4)
            .font(egui::TextStyle::Monospace)
            .margin(egui::Margin::symmetric(6, 4))
            .hint_text("one per line");
        ui.add(field.desired_width(FIELD.min(ui.available_width() - 14.0)));
    });
    note(
        ui,
        "-L 8080:db:5432 : port 8080 here leads to db:5432 behind the server\n\
         -R 9000:localhost:3000 : port 9000 on the server leads to port 3000 here\n\
         -D 1080 : a SOCKS5 proxy here, going out from the server",
    );
    note(ui, "For a tunnel that runs without a tab, choose the kind SSH tunnel.");
    group(ui, "Windows of remote programs");
    line(ui, "X11", |ui| {
        ui.checkbox(&mut form.x11, "Forward X11 to this machine's display");
    });
    if cfg!(any(windows, target_os = "macos")) {
        let server = if cfg!(windows) { "VcXsrv" } else { "XQuartz" };
        note(
            ui,
            &format!(
                "Needs {server} on this computer; Wharfterm starts it when it is not running."
            ),
        );
    }
}

fn terminal(ui: &mut egui::Ui, form: &mut Form) {
    group(ui, "Keyboard");
    line(ui, "Enter sends", |ui| {
        let endings = [(LineEnding::Cr, "CR"), (LineEnding::Lf, "LF"), (LineEnding::Crlf, "CR LF")];
        for (ending, label) in endings {
            ui.radio_value(&mut form.line_ending, ending, label);
        }
    });
    group(ui, "Log to a file");
    line(ui, "Log", |ui| {
        egui::ComboBox::from_id_salt("profile-log")
            .selected_text(log_label(form.log))
            .width(220.0)
            .show_ui(ui, |ui| {
                for choice in [None, Some(LogFormat::Raw), Some(LogFormat::Text)] {
                    ui.selectable_value(&mut form.log, choice, log_label(choice));
                }
            });
    });
}

fn automation(ui: &mut egui::Ui, form: &mut Form) {
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    let about = |ui: &mut egui::Ui, words: &str| {
        ui.label(RichText::new(words).size(11.5).color(weak));
    };
    group(ui, "Login steps");
    about(ui, "Answered in order as the session's output shows each text.");
    ui.push_id("steps", |ui| expect_edit::show(ui, &mut form.expect));
    group(ui, "Snippets");
    about(ui, "Texts to send with a click, for this session only.");
    ui.push_id("snippets", |ui| snippet_edit::show(ui, &mut form.snippets));
}

fn log_label(log: Option<LogFormat>) -> &'static str {
    match log {
        None => "Off",
        Some(LogFormat::Raw) => "Every session, raw",
        Some(LogFormat::Text) => "Every session, text with times",
    }
}

/// The profile form's "Tab colour": none, the presets, and a colour from the
/// file that is not a preset as "Custom".
fn color_picker(ui: &mut egui::Ui, chosen: &mut Option<String>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let current = chosen.as_deref().and_then(parse_color);
        if chrome::swatch(ui, None, current.is_none(), "No colour").clicked() {
            *chosen = None;
        }
        let mut preset = false;
        for (name, text) in COLOR_PRESETS {
            let rgb = parse_color(text);
            preset |= rgb == current;
            let shown = rgb.map(color);
            if chrome::swatch(ui, shown, rgb == current, name).clicked() {
                *chosen = Some(text.to_owned());
            }
        }
        if let Some(custom) = current.filter(|_| !preset) {
            chrome::swatch(ui, Some(color(custom)), true, "Custom");
        }
    });
}

fn color([r, g, b]: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}
