//! The form for a saved tunnel, drawn as a picture of the way connections
//! go: this computer, the firewall, the SSH server and the far end, with
//! each field under the machine it belongs to.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, vec2};
use wharfterm_core::tunnel::{DEFAULT_BIND, HostLogin, SavedTunnel, Spec};
use wharfterm_core::{Profile, Target};

use crate::picker;
use crate::profile_form::Kind as SessionKind;
use crate::style::{self, icon};

/// Listens on every address, so other computers can connect.
const EVERYWHERE: &str = "0.0.0.0";

/// Width of a machine's column and of the space between two.
const COLUMN: f32 = 232.0;
const GAP: f32 = 66.0;
/// Height of the picture above the fields.
const PICTURE: f32 = 112.0;

/// The three ways a tunnel can go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Local,
    Remote,
    Dynamic,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Local, Kind::Remote, Kind::Dynamic];

    pub fn of(spec: &Spec) -> Kind {
        match spec {
            Spec::Local { .. } => Kind::Local,
            Spec::Remote { .. } => Kind::Remote,
            Spec::Dynamic { .. } => Kind::Dynamic,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Local => "Local",
            Kind::Remote => "Remote",
            Kind::Dynamic => "Dynamic (SOCKS)",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Kind::Local => icon::ARROW_RIGHT,
            Kind::Remote => icon::ARROW_LEFT,
            Kind::Dynamic => icon::GLOBE,
        }
    }

    /// What it is good for.
    pub fn use_for(self) -> &'static str {
        match self {
            Kind::Local => "Reach a service behind the SSH server",
            Kind::Remote => "Show a service here to the server",
            Kind::Dynamic => "Browse through the server",
        }
    }

    pub fn color(self, dark: bool) -> Color32 {
        match (self, dark) {
            (Kind::Local, true) => Color32::from_rgb(72, 196, 120),
            (Kind::Local, false) => Color32::from_rgb(34, 132, 74),
            (Kind::Remote, true) => Color32::from_rgb(236, 152, 64),
            (Kind::Remote, false) => Color32::from_rgb(176, 98, 20),
            (Kind::Dynamic, true) => Color32::from_rgb(120, 160, 250),
            (Kind::Dynamic, false) => Color32::from_rgb(52, 92, 200),
        }
    }
}

/// What the form asks for after a frame.
pub enum Outcome {
    Open,
    Cancel,
    /// Another kind of session was chosen in the row at the top.
    Session(SessionKind),
    /// Show the saved tunnels instead.
    List,
    /// Choose a key file with the system's dialog.
    BrowseKey(KeyOf),
    /// Keep the tunnel; `start` it too.
    Save {
        tunnel: Box<SavedTunnel>,
        start: bool,
    },
}

/// The host a key file logs in to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOf {
    Server,
    /// The host behind the server.
    Host,
}

#[derive(Clone)]
pub struct Form {
    /// The name of the tunnel being edited; `None` for a new one.
    pub editing: Option<String>,
    pub name: String,
    pub kind: Kind,
    /// Where the listening side listens.
    pub bind: String,
    pub port: String,
    pub host: String,
    pub host_port: String,
    /// The SSH session used as the server; `None`: the fields below.
    pub profile: Option<String>,
    pub ssh_host: String,
    pub ssh_port: String,
    pub user: String,
    /// Log in to the server with the key file `key`; for a session, in the
    /// place of its own.
    pub use_key: bool,
    pub key: String,
    /// Log in to the host the tunnel leads to as well, with the fields below.
    pub host_login: bool,
    pub host_user: String,
    pub host_ssh_port: String,
    pub host_use_key: bool,
    pub host_key: String,
    pub start: bool,
    pub reconnect: bool,
    pub error: Option<String>,
}

fn is_ssh(profile: &&Profile) -> bool {
    matches!(profile.target, Target::Ssh { .. })
}

impl Form {
    /// An empty form; the first SSH session is the server until another is
    /// chosen.
    pub fn new(kind: Kind, profiles: &[Profile]) -> Form {
        let profile = profiles.iter().find(is_ssh).map(|profile| profile.name.clone());
        Form {
            editing: None,
            name: String::new(),
            kind,
            bind: DEFAULT_BIND.into(),
            port: if kind == Kind::Dynamic { "1080".into() } else { String::new() },
            host: DEFAULT_BIND.into(),
            host_port: String::new(),
            profile,
            ssh_host: String::new(),
            ssh_port: String::new(),
            user: String::new(),
            use_key: false,
            key: String::new(),
            host_login: false,
            host_user: String::new(),
            host_ssh_port: String::new(),
            host_use_key: false,
            host_key: String::new(),
            start: false,
            reconnect: true,
            error: None,
        }
    }

    pub fn edit(tunnel: &SavedTunnel) -> Form {
        let (bind, port, host, host_port) = match tunnel.forward.clone() {
            Spec::Local { bind, port, host, host_port }
            | Spec::Remote { bind, port, host, host_port } => {
                (bind, port, host, host_port.to_string())
            }
            Spec::Dynamic { bind, port } => (bind, port, DEFAULT_BIND.into(), String::new()),
        };
        let ssh_port = |port: u16| if port == 22 { String::new() } else { port.to_string() };
        let login = tunnel.login.as_ref();
        let host_key = login.and_then(|login| login.key.clone());
        Form {
            editing: Some(tunnel.name.clone()),
            name: tunnel.name.clone(),
            kind: Kind::of(&tunnel.forward),
            bind,
            port: port.to_string(),
            host,
            host_port,
            profile: tunnel.profile.clone(),
            ssh_host: tunnel.host.clone(),
            ssh_port: ssh_port(tunnel.port),
            user: tunnel.user.clone().unwrap_or_default(),
            use_key: tunnel.key.is_some(),
            key: tunnel.key.clone().unwrap_or_default(),
            host_login: login.is_some(),
            host_user: login.and_then(|login| login.user.clone()).unwrap_or_default(),
            host_ssh_port: login.map(|login| ssh_port(login.port)).unwrap_or_default(),
            host_use_key: host_key.is_some(),
            host_key: host_key.unwrap_or_default(),
            start: tunnel.start,
            reconnect: tunnel.reconnect,
            error: None,
        }
    }

    /// The tunnel as filled in. `taken`: the names of all saved tunnels. The
    /// error is a message for the person.
    pub fn tunnel(&self, taken: &[String]) -> Result<SavedTunnel, String> {
        let number = |text: &str, what: &str| match text.trim().parse::<u16>() {
            Ok(0) | Err(_) => Err(format!("{what}: a port is a number from 1 to 65535")),
            Ok(port) => Ok(port),
        };
        let bind = match self.bind.trim() {
            "" => DEFAULT_BIND.to_owned(),
            bind => bind.to_owned(),
        };
        let forward = match self.kind {
            Kind::Dynamic => Spec::Dynamic { bind, port: number(&self.port, "Port to open")? },
            Kind::Local | Kind::Remote => {
                let port = number(&self.port, "Port to open")?;
                let host = self.host.trim().trim_matches(['[', ']']).to_owned();
                if host.is_empty() {
                    return Err("Where should the connections go? Type a host name".into());
                }
                let host_port = number(&self.host_port, "Port to connect to")?;
                match self.kind {
                    Kind::Local => Spec::Local { bind, port, host, host_port },
                    _ => Spec::Remote { bind, port, host, host_port },
                }
            }
        };
        let text = |text: &str| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        // Unticked, the path stays in the form but is not saved.
        let key = |used: bool, path: &str, whose: &str| match text(path) {
            _ if !used => Ok(None),
            Some(path) => Ok(Some(path)),
            None => Err(format!("Choose the key file of {whose}, or untick \"Use a key file\"")),
        };
        let login = if self.host_login && self.kind == Kind::Local {
            let port = match self.host_ssh_port.trim() {
                "" => 22,
                port => number(port, "SSH port of the host")?,
            };
            let key = key(self.host_use_key, &self.host_key, self.host.trim())?;
            Some(HostLogin { user: text(&self.host_user), port, key })
        } else {
            None
        };
        let mut tunnel = SavedTunnel {
            name: self.name.trim().to_owned(),
            forward,
            profile: self.profile.clone(),
            host: String::new(),
            port: 22,
            user: None,
            key: key(self.use_key, &self.key, "the SSH server")?,
            start: self.start,
            reconnect: self.reconnect,
            login,
        };
        if tunnel.profile.is_none() {
            // `user@host` typed or pasted in the host field works too.
            let (user, host) = match self.ssh_host.trim().rsplit_once('@') {
                Some((user, host)) => (text(user), host.to_owned()),
                None => (text(&self.user), self.ssh_host.trim().to_owned()),
            };
            if host.is_empty() {
                return Err("Which SSH server? Choose a session or type its host name".into());
            }
            (tunnel.user, tunnel.host) = (user, host);
            if !self.ssh_port.trim().is_empty() {
                tunnel.port = number(&self.ssh_port, "SSH port")?;
            }
        }
        let free = |name: &str| {
            self.editing.as_deref() == Some(name) || !taken.iter().any(|there| there == name)
        };
        if tunnel.name.is_empty() {
            tunnel.name = free_name(&suggested_name(&tunnel), free);
        } else if !free(&tunnel.name) {
            return Err(format!("There is already a tunnel named \"{}\"", tunnel.name));
        }
        Ok(tunnel)
    }

    /// The server as the picture names it.
    fn server(&self) -> String {
        let host = self.ssh_host.trim();
        match &self.profile {
            Some(name) => name.clone(),
            None if host.is_empty() => "the SSH server".into(),
            None => host.to_owned(),
        }
    }

    /// What the tunnel does, in a sentence.
    pub fn sentence(&self) -> String {
        let or = |text: &str, other: &str| match text.trim() {
            "" => other.to_owned(),
            text => text.to_owned(),
        };
        let (port, to) = (or(&self.port, "?"), or(&self.host_port, "?"));
        let (host, server) = (or(&self.host, "?"), self.server());
        let near = match self.bind.trim() {
            "" | DEFAULT_BIND => "Programs on this computer",
            _ => "This computer and others that reach it",
        };
        match self.kind {
            Kind::Local => {
                let place = match host.as_str() {
                    host if self.host_login => {
                        format!("port {to} on {host} itself, logged in to through {server}")
                    }
                    DEFAULT_BIND => format!("port {to} on {server} itself"),
                    host => format!("{host}:{to}, as {server} sees it"),
                };
                format!("{near} connect to localhost:{port} and come out at {place}.")
            }
            Kind::Remote => {
                let place = match host.as_str() {
                    DEFAULT_BIND => format!("port {to} on this computer"),
                    host => format!("{host}:{to}, as this computer sees it"),
                };
                format!("Whoever connects to port {port} on {server} comes out at {place}.")
            }
            Kind::Dynamic => format!(
                "{near} use localhost:{port} as a SOCKS5 proxy; their connections go out from \
                 {server}."
            ),
        }
    }

    /// Draw the form in a window of its own.
    pub fn show(&mut self, ctx: &egui::Context, profiles: &[Profile], taken: &[String]) -> Outcome {
        // A new one is a kind of session, made in the same window as those.
        let title = if self.editing.is_some() { "Edit tunnel" } else { "New session" };
        let mut outcome = Outcome::Open;
        egui::Window::new(title)
            .id(egui::Id::new("tunnel-form"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| outcome = self.contents(ui, profiles, taken));
        outcome
    }

    fn contents(&mut self, ui: &mut egui::Ui, profiles: &[Profile], taken: &[String]) -> Outcome {
        let mut outcome = Outcome::Open;
        let dark = ui.visuals().dark_mode;
        let surfaces = style::surfaces(dark);
        ui.set_width(COLUMN * 3.0 + GAP * 2.0);
        if self.editing.is_none() {
            if let Some(Some(kind)) = session_kinds(ui, None, true) {
                outcome = Outcome::Session(kind);
            }
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);
        }
        ui.columns(3, |columns| {
            for (ui, kind) in columns.iter_mut().zip(Kind::ALL) {
                if kind_card(ui, kind, self.kind == kind).clicked() && self.kind != kind {
                    if self.kind == Kind::Dynamic && self.port == "1080" {
                        self.port.clear();
                    }
                    if kind == Kind::Dynamic && self.port.is_empty() {
                        self.port = "1080".into();
                    }
                    self.kind = kind;
                }
            }
        });
        ui.add_space(6.0);
        self.picture(ui);
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            column(ui, |ui| match self.kind {
                Kind::Local | Kind::Dynamic => self.listening(ui, "Port to open here"),
                Kind::Remote => {
                    self.leading_to(ui, "Send connections to", "localhost: this computer")
                }
            });
            if column(ui, |ui| self.login(ui, profiles)) {
                outcome = Outcome::BrowseKey(KeyOf::Server);
            }
            column(ui, |ui| match self.kind {
                Kind::Local => {
                    let hint = match self.host_login {
                        true => "The port on that host itself",
                        false => "localhost: the server itself",
                    };
                    self.leading_to(ui, "Connect to", hint);
                    if self.second_login(ui) {
                        outcome = Outcome::BrowseKey(KeyOf::Host);
                    }
                }
                Kind::Remote => self.listening(ui, "Port to open on the server"),
                Kind::Dynamic => {
                    style::heading(ui, "Connect to");
                    let port = if self.port.trim().is_empty() { "1080" } else { self.port.trim() };
                    let text = format!(
                        "Any address the program asks for.\n\nIn the browser, set the proxy to \
                         SOCKS5, host localhost, port {port}, and let it look up names through \
                         the proxy."
                    );
                    ui.add(egui::Label::new(egui::RichText::new(text).color(surfaces.weak)).wrap());
                }
            });
        });
        ui.add_space(4.0);
        let fill = surfaces.sunken;
        egui::Frame::NONE.fill(fill).corner_radius(8).inner_margin(10).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(icon::INFO).color(self.kind.color(dark)));
                ui.label(self.sentence());
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Name");
            let suggested = Form { name: String::new(), ..self.clone() };
            let hint = suggested.tunnel(taken).map(|tunnel| tunnel.name);
            let hint = hint.unwrap_or_else(|_| "optional".into());
            ui.add(egui::TextEdit::singleline(&mut self.name).hint_text(hint).desired_width(250.0));
            ui.checkbox(&mut self.reconnect, "Reconnect by itself");
            ui.checkbox(&mut self.start, "Start when Wharfterm opens");
        });
        if let Some(error) = &self.error {
            let text = format!("{}  {error}", icon::WARNING_CIRCLE);
            ui.colored_label(ui.visuals().error_fg_color, text);
        }
        ui.add_space(2.0);
        let mut save = None;
        ui.horizontal(|ui| {
            if ui.add(style::primary_button("Save and start")).clicked() {
                save = Some(true);
            }
            if ui.button("Save").clicked() {
                save = Some(false);
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                outcome = Outcome::Cancel;
            }
            if self.editing.is_none() && !taken.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = format!("Saved tunnels ({})", taken.len());
                    if ui.add(style::icon_button(icon::LIST_BULLETS, &text)).clicked() {
                        outcome = Outcome::List;
                    }
                });
            }
        });
        if let Some(start) = save {
            match self.tunnel(taken) {
                Ok(tunnel) => outcome = Outcome::Save { tunnel: Box::new(tunnel), start },
                Err(why) => self.error = Some(why),
            }
        }
        outcome
    }

    /// The fields of the side that listens.
    fn listening(&mut self, ui: &mut egui::Ui, title: &str) {
        style::heading(ui, title);
        let hint = if self.kind == Kind::Dynamic { "1080" } else { "e.g. 8080" };
        field(ui, &mut self.port, hint);
        let mut open = !matches!(self.bind.trim(), "" | DEFAULT_BIND);
        if ui.checkbox(&mut open, "Other computers may connect").changed() {
            self.bind = if open { EVERYWHERE.into() } else { DEFAULT_BIND.into() };
        }
        if open {
            field(ui, &mut self.bind, "address to listen on");
            if self.kind == Kind::Remote {
                weak(ui, "The server must allow it: GatewayPorts in its sshd_config.");
            }
        }
    }

    /// The fields of the side connections come out at.
    fn leading_to(&mut self, ui: &mut egui::Ui, title: &str, hint: &str) {
        style::heading(ui, title);
        field(ui, &mut self.host, "host name or address");
        field(ui, &mut self.host_port, "port, e.g. 5432");
        weak(ui, hint);
    }

    /// The SSH server: a saved session, or typed. True: Browse was clicked.
    fn login(&mut self, ui: &mut egui::Ui, profiles: &[Profile]) -> bool {
        style::heading(ui, "Log in with");
        let other = "Another server...";
        let shown = self.profile.as_deref().unwrap_or(other).to_owned();
        egui::ComboBox::from_id_salt("tunnel-server")
            .selected_text(shown)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for profile in profiles.iter().filter(is_ssh) {
                    let name = Some(profile.name.clone());
                    ui.selectable_value(&mut self.profile, name, &profile.name);
                }
                ui.selectable_value(&mut self.profile, None, other);
            });
        if let Some(name) = &self.profile {
            let target = profiles.iter().find(|p| p.name == *name).map(|p| &p.target);
            match target {
                Some(target) => weak(ui, &crate::chrome::describe(Some(target))),
                None => {
                    let red = ui.visuals().error_fg_color;
                    ui.colored_label(red, "This session is not there any more");
                }
            }
            weak(ui, "Its saved password, key, jump hosts and proxy are used.");
            let words = "Use another key file";
            return key_file(ui, words, &mut self.use_key, &mut self.key);
        }
        field(ui, &mut self.ssh_host, "host name or address");
        user_and_port(ui, &mut self.user, &mut self.ssh_port);
        key_file(ui, "Use a key file", &mut self.use_key, &mut self.key)
    }

    /// The login of the host behind the server. True: Browse was clicked.
    fn second_login(&mut self, ui: &mut egui::Ui) -> bool {
        let tick = ui.checkbox(&mut self.host_login, "This host needs a key or password");
        let tip = "Wharfterm logs in to this host over SSH too, through the server, and connects to \
                   the port from there";
        if tick.on_hover_text(tip).changed() && self.host_login && self.host == DEFAULT_BIND {
            // That is the server, which is logged in to already.
            self.host.clear();
        }
        if !self.host_login {
            return false;
        }
        user_and_port(ui, &mut self.host_user, &mut self.host_ssh_port);
        key_file(ui, "Use a key file", &mut self.host_use_key, &mut self.host_key)
    }

    /// The machines, the wall and the way through it.
    fn picture(&self, ui: &mut egui::Ui) {
        let size = vec2(COLUMN * 3.0 + GAP * 2.0, PICTURE);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let dark = ui.visuals().dark_mode;
        let surfaces = style::surfaces(dark);
        let color = self.kind.color(dark);
        painter.rect_filled(rect, CornerRadius::same(10), surfaces.sunken);

        let y = rect.top() + 42.0;
        let at = |n: f32| Pos2::new(rect.left() + COLUMN / 2.0 + n * (COLUMN + GAP), y);
        let (here, server, far) = (at(0.0), at(1.0), at(2.0));
        let edge = vec2(30.0, 0.0);
        let back = self.kind == Kind::Remote;

        // The part inside SSH is a thick pipe through the wall; the last
        // part, outside it, a thin line.
        let wall = Pos2::new((here.x + server.x) / 2.0, y);
        brick_wall(&painter, Rect::from_center_size(wall, vec2(26.0, 74.0)), dark);
        let pipe = Rect::from_min_max(here + edge - vec2(0.0, 9.0), server - edge + vec2(0.0, 9.0));
        painter.rect_filled(pipe, CornerRadius::same(9), surfaces.sunken);
        painter.rect_filled(pipe, CornerRadius::same(9), color.gamma_multiply(0.35));
        let outline = Stroke::new(1.5_f32, color);
        painter.rect_stroke(pipe, CornerRadius::same(9), outline, egui::StrokeKind::Inside);
        for step in 1..8 {
            let x = pipe.left() + pipe.width() * step as f32 / 8.0;
            chevron(&painter, Pos2::new(x, y), back, color);
        }
        let label = format!("{} encrypted", icon::LOCK_SIMPLE);
        let above = Pos2::new((wall.x + pipe.right()) / 2.0 + 6.0, pipe.top() - 3.0);
        painter.text(above, Align2::CENTER_BOTTOM, label, FontId::proportional(11.0), color);
        let (from, to) = (server + edge, far - edge);
        if self.host_login && self.kind == Kind::Local {
            // Logged in there too: SSH all the way.
            let pipe = Rect::from_min_max(from - vec2(0.0, 9.0), to + vec2(0.0, 9.0));
            painter.rect_filled(pipe, CornerRadius::same(9), color.gamma_multiply(0.35));
            painter.rect_stroke(pipe, CornerRadius::same(9), outline, egui::StrokeKind::Inside);
            let above = Pos2::new(pipe.center().x, pipe.top() - 3.0);
            let label = format!("{} encrypted", icon::LOCK_SIMPLE);
            painter.text(above, Align2::CENTER_BOTTOM, label, FontId::proportional(11.0), color);
        } else {
            painter.line_segment([from, to], Stroke::new(2.0_f32, color));
        }
        for step in 1..5 {
            let x = from.x + (to.x - from.x) * step as f32 / 5.0;
            chevron(&painter, Pos2::new(x, y), back, color);
        }

        let or = |text: &str, other: &str| match text.trim() {
            "" => other.to_owned(),
            text => text.to_owned(),
        };
        let port = format!("port {}", or(&self.port, "?"));
        let to = format!("{}:{}", or(&self.host, "?"), or(&self.host_port, "?"));
        let (far_icon, far_name, far_text) = match self.kind {
            Kind::Local => (icon::DATABASE, "Where it leads", to.clone()),
            Kind::Remote => (icon::USERS_THREE, "Who connects", port.clone()),
            Kind::Dynamic => (icon::GLOBE, "Anywhere", "chosen by the program".into()),
        };
        let here_text = if back { to } else { port };
        let machines = [
            (here, icon::DESKTOP, "This computer".to_owned(), here_text),
            (
                server,
                icon::HARD_DRIVES,
                "SSH server".to_owned(),
                self.server().replace("the SSH server", "?"),
            ),
            (far, far_icon, far_name.to_owned(), far_text),
        ];
        for (centre, glyph, name, text) in machines {
            painter.circle_filled(centre, 27.0, surfaces.raised);
            painter.circle_stroke(centre, 27.0, Stroke::new(1.5_f32, color));
            let big = FontId::proportional(28.0);
            painter.text(centre, Align2::CENTER_CENTER, glyph, big, surfaces.text);
            let under = centre + vec2(0.0, 30.0);
            let font = FontId::proportional(13.0);
            painter.text(under, Align2::CENTER_TOP, name, font, surfaces.text);
            let font = FontId::proportional(12.0);
            let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(COLUMN - 10.0);
            let galley = painter.layout_job(job);
            let corner = centre + vec2(-galley.size().x / 2.0, 47.0);
            painter.galley(corner, galley, color);
        }
    }
}

/// `name`, or `name 2`, `name 3`... if it is not free.
pub fn free_name(name: &str, free: impl Fn(&str) -> bool) -> String {
    let numbered = (2..).map(|n| format!("{name} {n}"));
    let mut names = std::iter::once(name.to_owned()).chain(numbered);
    names.find(|name| free(name)).unwrap_or_default()
}

/// A name for a tunnel left without one.
fn suggested_name(tunnel: &SavedTunnel) -> String {
    let server = tunnel.profile.as_deref().unwrap_or(&tunnel.host);
    match &tunnel.forward {
        Spec::Local { host, host_port, .. } if host == DEFAULT_BIND => {
            format!("{server} port {host_port}")
        }
        Spec::Local { host, host_port, .. } => format!("{host}:{host_port} via {server}"),
        Spec::Remote { port, .. } => format!("{server} port {port} to here"),
        Spec::Dynamic { .. } => format!("Proxy via {server}"),
    }
}

/// A kind to choose: its icon, name and what it is for. Also the start of
/// an empty tunnel list.
pub fn kind_card(ui: &mut egui::Ui, kind: Kind, chosen: bool) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let surfaces = style::surfaces(dark);
    let size = vec2(ui.available_width(), 54.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, chosen, kind.name())
    });
    let color = kind.color(dark);
    let fill = match (chosen, response.hovered()) {
        (true, _) => color.gamma_multiply(0.18),
        (false, true) => surfaces.hover,
        (false, false) => surfaces.raised,
    };
    let line =
        if chosen { Stroke::new(2.0_f32, color) } else { Stroke::new(1.0_f32, surfaces.line) };
    let painter = ui.painter_at(rect);
    painter.rect(rect, CornerRadius::same(8), fill, line, egui::StrokeKind::Inside);
    let glyph = Pos2::new(rect.left() + 24.0, rect.center().y);
    painter.text(glyph, Align2::CENTER_CENTER, kind.icon(), FontId::proportional(22.0), color);
    let left = rect.left() + 46.0;
    let name = Pos2::new(left, rect.top() + 9.0);
    painter.text(name, Align2::LEFT_TOP, kind.name(), FontId::proportional(14.0), surfaces.text);
    let mut job = egui::text::LayoutJob::simple_singleline(
        kind.use_for().to_owned(),
        FontId::proportional(11.5),
        surfaces.weak,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.right() - left - 6.0);
    let galley = painter.layout_job(job);
    painter.galley(Pos2::new(left, rect.top() + 29.0), galley, surfaces.weak);
    response.on_hover_text(kind.use_for())
}

/// The row of kinds at the top of the New session window. `chosen`: the kind
/// shown, `None` for the tunnel; `tunnel`: offer that one. The kind clicked,
/// if any, in the same way.
pub fn session_kinds(
    ui: &mut egui::Ui,
    chosen: Option<SessionKind>,
    tunnel: bool,
) -> Option<Option<SessionKind>> {
    let mut clicked = None;
    // SSH and what runs over it, then the others.
    let mut kinds: Vec<Option<SessionKind>> = SessionKind::ALL.into_iter().map(Some).collect();
    if tunnel {
        kinds.insert(1, None);
    }
    let words = |kind: &Option<SessionKind>| match kind {
        Some(kind) => format!("{}  {}", style::form_kind(*kind).icon(), kind.label()),
        None => format!("{}  SSH tunnel", icon::SUBWAY),
    };
    // One line, as wide as the form: each its words and a part of the rest.
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = |text: String| {
        ui.fonts_mut(|fonts| {
            fonts.layout_no_wrap(text, font.clone(), egui::Color32::WHITE).size().x
        })
    };
    let widths: Vec<f32> = kinds.iter().map(|kind| width(words(kind))).collect();
    let gaps = ui.spacing().item_spacing.x * (kinds.len() - 1) as f32;
    let rest = ui.available_width() - gaps - widths.iter().sum::<f32>();
    let rest = (rest / kinds.len() as f32).max(0.0);
    ui.horizontal(|ui| {
        for (kind, width) in kinds.into_iter().zip(widths) {
            let pill = egui::Button::selectable(chosen == kind, words(&kind));
            let pill = pill.wrap_mode(egui::TextWrapMode::Extend);
            let pill = ui.add_sized(vec2((width + rest).floor(), 32.0), pill);
            if pill.clicked() && chosen != kind {
                clicked = Some(kind);
            }
        }
    });
    clicked
}

/// Who logs in, and the SSH port.
fn user_and_port(ui: &mut egui::Ui, user: &mut String, port: &mut String) {
    ui.horizontal(|ui| {
        let user = egui::TextEdit::singleline(user).hint_text("user");
        ui.add(user.desired_width(COLUMN - 96.0));
        let port = egui::TextEdit::singleline(port).hint_text("port 22");
        ui.add(port.desired_width(ui.available_width()));
    });
}

/// A key file to log in with, when ticked. True: Browse was clicked.
fn key_file(ui: &mut egui::Ui, words: &str, used: &mut bool, key: &mut String) -> bool {
    let tip = "Off: no key file is tried here (agent or password login)";
    ui.checkbox(used, words).on_hover_text(tip);
    if !*used {
        return false;
    }
    field(ui, key, "private key, e.g. ~/.ssh/id_ed25519");
    ui.horizontal(|ui| {
        let browse = ui.add(style::icon_button(icon::FOLDER_OPEN, "Browse"));
        picker::key_menu(ui, key);
        browse.on_hover_text("Choose the file").clicked()
    })
    .inner
}

/// The fields under one machine.
fn column<R>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let layout = egui::Layout::top_down(egui::Align::Min);
    ui.allocate_ui_with_layout(vec2(COLUMN, 132.0), layout, |ui| {
        ui.set_width(COLUMN);
        ui.set_min_height(132.0);
        ui.spacing_mut().item_spacing.x = 6.0;
        contents(ui)
    })
    .inner
}

fn field(ui: &mut egui::Ui, text: &mut String, hint: &str) {
    ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(f32::INFINITY));
}

fn weak(ui: &mut egui::Ui, text: &str) {
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    ui.add(egui::Label::new(egui::RichText::new(text).size(11.5).color(weak)).wrap());
}

/// An arrow head pointing right, or left when `back`.
fn chevron(painter: &egui::Painter, centre: Pos2, back: bool, color: Color32) {
    let x = if back { -3.0 } else { 3.0 };
    let points = vec![centre + vec2(-x, -4.5), centre + vec2(x, 0.0), centre + vec2(-x, 4.5)];
    painter.add(egui::Shape::line(points, Stroke::new(2.0_f32, color)));
}

/// The firewall between this computer and the server.
fn brick_wall(painter: &egui::Painter, rect: Rect, dark: bool) {
    let (brick, mortar) = match dark {
        true => (Color32::from_rgb(168, 78, 58), Color32::from_rgb(84, 44, 36)),
        false => (Color32::from_rgb(204, 108, 84), Color32::from_rgb(244, 220, 210)),
    };
    let painter = painter.with_clip_rect(rect);
    painter.rect_filled(rect, CornerRadius::same(2), mortar);
    let (width, height) = (16.0, 7.4);
    for row in 0..10 {
        let shift = if row % 2 == 0 { 0.0 } else { -width / 2.0 };
        for n in 0..3 {
            let corner = vec2(shift + n as f32 * width, row as f32 * height);
            let one = Rect::from_min_size(rect.min + corner, vec2(width - 1.5, height - 1.5));
            painter.rect_filled(one, CornerRadius::same(1), brick);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles() -> Vec<Profile> {
        let raw = Target::Tcp { host: "h".into(), port: 1, proxy: None };
        vec![Profile::new("raw", "", raw), Profile::new("web-1", "", Target::ssh("web1", 22, None))]
    }

    #[test]
    fn a_filled_form_is_a_tunnel_and_back() {
        let mut form = Form::new(Kind::Local, &profiles());
        assert_eq!(form.profile.as_deref(), Some("web-1"), "the first SSH session");
        (form.port, form.host, form.host_port) = ("8080".into(), "db".into(), " 5432 ".into());
        let tunnel = form.tunnel(&[]).unwrap();
        assert_eq!(tunnel.forward, "-L 8080:db:5432".parse().unwrap());
        assert_eq!(tunnel.name, "db:5432 via web-1", "named by itself");
        assert_eq!(
            form.tunnel(std::slice::from_ref(&tunnel.name)).unwrap().name,
            "db:5432 via web-1 2"
        );
        for spec in ["-L 1:[::1]:2", "-R 0.0.0.0:9000:localhost:22", "-D 1080"] {
            let saved = SavedTunnel { forward: spec.parse().unwrap(), ..tunnel.clone() };
            // Its own name is not taken.
            let again = Form::edit(&saved).tunnel(std::slice::from_ref(&saved.name));
            assert_eq!(again.unwrap(), saved);
        }
        let typed = SavedTunnel {
            profile: None,
            host: "gw".into(),
            port: 2222,
            user: Some("ops".into()),
            key: Some("~/.ssh/ops".into()),
            start: true,
            reconnect: false,
            ..tunnel.clone()
        };
        assert_eq!(Form::edit(&typed).tunnel(&[]).unwrap(), typed);
        let key = Some("~/.ssh/db".to_owned());
        let login = HostLogin { user: Some("dba".into()), port: 2222, key: key.clone() };
        let both = SavedTunnel { login: Some(login), key, ..tunnel };
        assert_eq!(Form::edit(&both).tunnel(&[]).unwrap(), both, "a session and two keys");
    }

    #[test]
    fn each_host_has_a_key_only_when_ticked() {
        let mut form = Form::new(Kind::Local, &profiles());
        (form.port, form.host, form.host_port) = ("1".into(), "db".into(), "2".into());
        (form.key, form.host_key) = ("~/.ssh/gw".into(), "~/.ssh/db".into());
        let tunnel = form.tunnel(&[]).unwrap();
        assert_eq!((tunnel.key, tunnel.login), (None, None));
        form.host_login = true;
        let login = form.tunnel(&[]).unwrap().login.unwrap();
        assert_eq!(login, HostLogin { user: None, port: 22, key: None });
        assert!(form.sentence().ends_with("port 2 on db itself, logged in to through web-1."));
        (form.use_key, form.host_use_key) = (true, true);
        let tunnel = form.tunnel(&[]).unwrap();
        assert_eq!(tunnel.key.as_deref(), Some("~/.ssh/gw"));
        assert_eq!(tunnel.login.unwrap().key.as_deref(), Some("~/.ssh/db"));
        form.host_key = " ".into();
        assert!(form.tunnel(&[]).unwrap_err().starts_with("Choose the key file of db"));
        form.kind = Kind::Dynamic;
        assert_eq!(form.tunnel(&[]).unwrap().login, None, "a proxy leads to no one host");
        form.key.clear();
        assert!(form.tunnel(&[]).unwrap_err().contains("key file of the SSH server"));
    }

    #[test]
    fn mistakes_are_explained() {
        let mut form = Form::new(Kind::Local, &[]);
        let why = |form: &Form| form.tunnel(&["taken".into()]).unwrap_err();
        assert!(why(&form).starts_with("Port to open:"));
        form.port = "70000".into();
        assert!(why(&form).starts_with("Port to open:"));
        form.port = "8080".into();
        assert!(why(&form).starts_with("Port to connect to:"));
        form.host_port = "80".into();
        assert!(why(&form).starts_with("Which SSH server?"));
        form.ssh_host = "ada@gw".into();
        let tunnel = form.tunnel(&[]).unwrap();
        assert_eq!((tunnel.user.as_deref(), tunnel.host.as_str()), (Some("ada"), "gw"));
        form.name = "taken".into();
        assert!(why(&form).contains("already a tunnel"));
        form.host.clear();
        assert!(why(&form).starts_with("Where should"));
    }

    #[test]
    fn the_sentence_follows_the_fields() {
        let mut form = Form::new(Kind::Local, &profiles());
        (form.port, form.host_port) = ("8080".into(), "80".into());
        assert_eq!(
            form.sentence(),
            "Programs on this computer connect to localhost:8080 and come out at port 80 on \
             web-1 itself."
        );
        form.kind = Kind::Remote;
        assert_eq!(
            form.sentence(),
            "Whoever connects to port 8080 on web-1 comes out at port 80 on this computer."
        );
        (form.kind, form.bind) = (Kind::Dynamic, EVERYWHERE.into());
        assert!(form.sentence().starts_with("This computer and others"));
    }
}
