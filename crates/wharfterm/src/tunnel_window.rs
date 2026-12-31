//! The Tunnels window: every saved tunnel with its way, state and traffic,
//! started and stopped with one click, and the forwards of open SSH tabs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use wharfterm_core::Profile;
use wharfterm_core::tunnel::{SavedTunnel, Spec};

use crate::profile_form::Kind as SessionKind;
use crate::style::{self, icon};
use crate::tunnel_form::{Form, KeyOf, Kind, Outcome, kind_card};
use crate::tunnel_manager::{Manager, State};
use crate::tunnel_view::Row;

/// What the window asks the app to do.
#[derive(Debug, PartialEq)]
pub enum Action {
    Start(String),
    Stop(String),
    StartAll,
    StopAll,
    /// Keep a tunnel in the place of `old`, or as a new one.
    Save {
        tunnel: Box<SavedTunnel>,
        old: Option<String>,
        start: bool,
    },
    Delete(String),
    /// Choose a key file of the form.
    BrowseKey(KeyOf),
    /// Make a session of this kind instead.
    Session(SessionKind),
    /// Open an address in the browser.
    Browse(String),
    /// Stop forward `at` of an SSH tab's pane.
    StopInTab {
        pane: u64,
        at: usize,
    },
}

/// A forward that belongs to an SSH tab.
pub struct TabTunnel {
    pub pane: u64,
    pub at: usize,
    /// The tab's label.
    pub tab: String,
    pub row: Row,
}

/// How fast a tunnel carries bytes, measured about once a second.
struct Speed {
    at: Instant,
    bytes: u64,
    per_second: f64,
}

#[derive(Default)]
pub struct Tunnels {
    pub open: bool,
    pub form: Option<Form>,
    /// The new tunnel as filled in, while another kind of session is shown.
    pub aside: Option<Form>,
    selected: Option<String>,
    /// The tunnel whose Delete waits for a yes.
    deleting: Option<String>,
    speeds: HashMap<String, Speed>,
}

impl Tunnels {
    /// The form for a new tunnel, with what was filled in before another
    /// kind of session was looked at.
    pub fn new_form(&mut self, profiles: &[Profile]) {
        let form = self.aside.take().unwrap_or_else(|| Form::new(Kind::Local, profiles));
        self.form = Some(form);
    }

    /// Draw the window and the form while open.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        tunnels: &[SavedTunnel],
        manager: &Manager,
        profiles: &[Profile],
        in_tabs: &[TabTunnel],
    ) -> Option<Action> {
        let mut action = None;
        if self.open {
            let mut open = true;
            egui::Window::new("Tunnels")
                .open(&mut open)
                .collapsible(false)
                .default_size([760.0, 460.0])
                .min_width(620.0)
                .pivot(egui::Align2::CENTER_CENTER)
                .default_pos(ctx.content_rect().center())
                .show(ctx, |ui| action = self.list(ui, tunnels, manager, profiles, in_tabs));
            // Esc belongs to the form while that is up.
            let escape = self.form.is_none()
                && !egui::Popup::is_any_open(ctx)
                && ctx.input(|i| i.key_pressed(egui::Key::Escape));
            self.open = open && !escape;
            // Traffic, times and countdowns move without any event.
            if manager.counts() != (0, 0) || !in_tabs.is_empty() {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
        let Some(form) = &mut self.form else { return action };
        let taken: Vec<String> = tunnels.iter().map(|tunnel| tunnel.name.clone()).collect();
        match form.show(ctx, profiles, &taken) {
            Outcome::Open => action,
            Outcome::BrowseKey(whose) => Some(Action::BrowseKey(whose)),
            Outcome::Session(kind) => {
                self.aside = self.form.take();
                Some(Action::Session(kind))
            }
            Outcome::List => {
                (self.form, self.open) = (None, true);
                action
            }
            Outcome::Cancel => {
                self.form = None;
                action
            }
            Outcome::Save { tunnel, start } => {
                let old = self.form.take().and_then(|form| form.editing);
                self.selected = Some(tunnel.name.clone());
                Some(Action::Save { tunnel, old, start })
            }
        }
    }

    fn list(
        &mut self,
        ui: &mut egui::Ui,
        tunnels: &[SavedTunnel],
        manager: &Manager,
        profiles: &[Profile],
        in_tabs: &[TabTunnel],
    ) -> Option<Action> {
        let mut action = None;
        if tunnels.is_empty() {
            ui.add_space(4.0);
            ui.label(
                "A tunnel carries connections through an SSH server, encrypted. It runs here \
                 without a terminal tab. What do you need?",
            );
            ui.add_space(6.0);
            ui.columns(3, |columns| {
                for (ui, kind) in columns.iter_mut().zip(Kind::ALL) {
                    if kind_card(ui, kind, false).clicked() {
                        self.form = Some(Form::new(kind, profiles));
                    }
                }
            });
            ui.add_space(6.0);
        } else {
            let (up, waiting) = manager.counts();
            ui.horizontal(|ui| {
                let new = style::primary_button(&format!("{}  New tunnel", icon::PLUS));
                if ui.add(new).clicked() {
                    self.form = Some(Form::new(Kind::Local, profiles));
                }
                let some_off = up + waiting < tunnels.len();
                let all = style::icon_button(icon::PLAY, "Start all");
                if ui.add_enabled(some_off, all).clicked() {
                    action = Some(Action::StartAll);
                }
                let all = style::icon_button(icon::STOP, "Stop all");
                if ui.add_enabled(up + waiting > 0, all).clicked() {
                    action = Some(Action::StopAll);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("{up} of {} running", tunnels.len()));
                });
            });
            ui.add_space(4.0);
        }
        let area = egui::ScrollArea::vertical().auto_shrink([false, tunnels.is_empty()]);
        area.show(ui, |ui| {
            for tunnel in tunnels {
                let state = manager.state(&tunnel.name);
                action = self.card(ui, tunnel, &state, tunnels).or(action.take());
            }
            if !in_tabs.is_empty() {
                ui.add_space(6.0);
                style::heading(ui, "In open SSH tabs");
                for tunnel in in_tabs {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&tunnel.tab).strong());
                        ui.label(&tunnel.row.text);
                        if let Some(words) = tunnel.row.action
                            && ui.small_button(words).clicked()
                        {
                            action = Some(Action::StopInTab { pane: tunnel.pane, at: tunnel.at });
                        }
                    });
                }
            }
        });
        action
    }

    /// One tunnel: click selects, double click edits, right click has the
    /// rest.
    fn card(
        &mut self,
        ui: &mut egui::Ui,
        tunnel: &SavedTunnel,
        state: &State,
        all: &[SavedTunnel],
    ) -> Option<Action> {
        let mut action = None;
        let name = &tunnel.name;
        let dark = ui.visuals().dark_mode;
        let surfaces = style::surfaces(dark);
        let selected = self.selected.as_ref() == Some(name);
        let kind = Kind::of(&tunnel.forward);
        let speed = self.speed(name, state);
        let sense = egui::UiBuilder::new().id_salt(("tunnel", name)).sense(egui::Sense::click());
        let card = ui.scope_builder(sense, |ui| {
            let hovered = ui.response().hovered();
            let line = if selected { style::accent(ui.visuals()) } else { surfaces.line };
            egui::Frame::NONE
                .fill(if hovered { surfaces.hover } else { surfaces.panel })
                .stroke(egui::Stroke::new(1.0_f32, line))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.style_mut().interaction.selectable_labels = false;
                    ui.horizontal(|ui| {
                        let size = egui::vec2(12.0, 12.0);
                        let (dot, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        ui.painter().circle_filled(dot.center(), 5.0, state_color(state, ui));
                        ui.label(RichText::new(name).strong().size(14.5));
                        ui.label(RichText::new(kind.name()).size(11.5).color(kind.color(dark)));
                        if tunnel.start {
                            let text = RichText::new(icon::POWER).color(surfaces.weak);
                            ui.label(text).on_hover_text("Starts when Wharfterm opens");
                        }
                        let right = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(right, |ui| {
                            action = self.buttons(ui, tunnel, state).or(action.take());
                        });
                    });
                    let login = tunnel.second_login().is_some();
                    route(ui, &tunnel.forward, server_name(tunnel), login, kind.color(dark));
                    let text = status(state, speed, Instant::now());
                    let color = match state {
                        State::Failed(_) => ui.visuals().error_fg_color,
                        State::Waiting { .. } => ui.visuals().warn_fg_color,
                        _ => surfaces.weak,
                    };
                    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
                });
        });
        let response = card.response;
        if response.clicked() || response.secondary_clicked() {
            self.selected = Some(name.clone());
        }
        if response.double_clicked() {
            self.form = Some(Form::edit(tunnel));
        }
        response.context_menu(|ui| {
            ui.set_min_width(190.0);
            if state.is_on() {
                if ui.button("Stop").clicked() {
                    action = Some(Action::Stop(name.clone()));
                }
                if ui.button("Restart").clicked() {
                    action = Some(Action::Start(name.clone()));
                }
            } else if ui.button("Start").clicked() {
                action = Some(Action::Start(name.clone()));
            }
            ui.separator();
            if let Some(address) = address(&tunnel.forward) {
                if ui.button(format!("Copy {address}")).clicked() {
                    ui.ctx().copy_text(address.clone());
                }
                let browse = egui::Button::new("Open in the browser");
                if kind == Kind::Local && ui.add_enabled(state.is_running(), browse).clicked() {
                    action = Some(Action::Browse(format!("http://{address}/")));
                }
                ui.separator();
            }
            if ui.button("Edit...").clicked() {
                self.form = Some(Form::edit(tunnel));
            }
            if ui.button("Duplicate").clicked() {
                let mut form = Form::edit(tunnel);
                let free = |name: &str| !all.iter().any(|there| there.name == name);
                form.name = crate::tunnel_form::free_name(&format!("{name} (copy)"), free);
                form.editing = None;
                self.form = Some(form);
            }
            if ui.button("Delete").clicked() {
                self.deleting = Some(name.clone());
            }
        });
        action
    }

    /// The buttons at the right of a card, the rightmost first.
    fn buttons(
        &mut self,
        ui: &mut egui::Ui,
        tunnel: &SavedTunnel,
        state: &State,
    ) -> Option<Action> {
        let name = &tunnel.name;
        if self.deleting.as_ref() == Some(name) {
            if ui.button("Keep").clicked() {
                self.deleting = None;
            }
            let delete = RichText::new("Delete").color(ui.visuals().error_fg_color);
            if ui.button(delete).clicked() {
                self.deleting = None;
                return Some(Action::Delete(name.clone()));
            }
            ui.label("Delete this tunnel?");
            return None;
        }
        if ui.button(icon::TRASH).on_hover_text("Delete").clicked() {
            self.deleting = Some(name.clone());
        }
        if ui.button(icon::PENCIL_SIMPLE).on_hover_text("Edit").clicked() {
            self.form = Some(Form::edit(tunnel));
        }
        if state.is_on() {
            let restart = ui.button(icon::ARROWS_CLOCKWISE);
            let tip = "Restart: for a tunnel that looks alive but is not, as after the computer \
                       slept";
            if restart.on_hover_text(tip).clicked() {
                return Some(Action::Start(name.clone()));
            }
            if ui.add(style::icon_button(icon::STOP, "Stop")).clicked() {
                return Some(Action::Stop(name.clone()));
            }
        } else if ui.add(style::icon_button(icon::PLAY, "Start")).clicked() {
            return Some(Action::Start(name.clone()));
        }
        None
    }

    /// Bytes a second the tunnel carries, both ways together.
    fn speed(&mut self, name: &str, state: &State) -> f64 {
        let State::Running { traffic, .. } = state else {
            self.speeds.remove(name);
            return 0.0;
        };
        let (now, bytes) = (Instant::now(), traffic.sent() + traffic.received());
        let first = Speed { at: now, bytes, per_second: 0.0 };
        let speed = self.speeds.entry(name.to_owned()).or_insert(first);
        let passed = now.duration_since(speed.at).as_secs_f64();
        if passed >= 0.9 {
            let per_second = bytes.saturating_sub(speed.bytes) as f64 / passed;
            *speed = Speed { at: now, bytes, per_second };
        }
        speed.per_second
    }
}

/// The server a tunnel goes through, as the list names it.
fn server_name(tunnel: &SavedTunnel) -> &str {
    tunnel.profile.as_deref().unwrap_or(&tunnel.host)
}

/// The address programs here use for the tunnel; none for a remote one.
fn address(spec: &Spec) -> Option<String> {
    match spec {
        Spec::Local { port, .. } | Spec::Dynamic { port, .. } => Some(format!("localhost:{port}")),
        Spec::Remote { .. } => None,
    }
}

/// The way connections go, from who connects to where they come out;
/// `login`: that host is logged in to as well.
fn route(ui: &mut egui::Ui, spec: &Spec, server: &str, login: bool, color: Color32) {
    let place = |host: &str, port: u16| match host.contains(':') {
        true => format!("[{host}]:{port}"),
        false => format!("{host}:{port}"),
    };
    let far = if login { icon::LOCK_KEY } else { icon::DATABASE };
    let stops = match spec {
        Spec::Local { bind, port, host, host_port } => [
            (icon::DESKTOP, place(bind, *port)),
            (icon::HARD_DRIVES, server.to_owned()),
            (far, place(host, *host_port)),
        ],
        Spec::Remote { port, host, host_port, .. } => [
            (icon::USERS_THREE, format!("port {port}")),
            (icon::HARD_DRIVES, server.to_owned()),
            (icon::DESKTOP, place(host, *host_port)),
        ],
        Spec::Dynamic { bind, port } => [
            (icon::DESKTOP, place(bind, *port)),
            (icon::HARD_DRIVES, server.to_owned()),
            (icon::GLOBE, "anywhere".to_owned()),
        ],
    };
    ui.horizontal_wrapped(|ui| {
        for (n, (glyph, text)) in stops.into_iter().enumerate() {
            if n > 0 {
                ui.label(RichText::new(icon::ARROW_RIGHT).color(color));
            }
            ui.label(format!("{glyph}  {text}"));
        }
    });
}

fn state_color(state: &State, ui: &egui::Ui) -> Color32 {
    match state {
        State::Running { .. } => Color32::from_rgb(60, 190, 110),
        State::Connecting | State::Waiting { .. } => ui.visuals().warn_fg_color,
        State::Failed(_) => ui.visuals().error_fg_color,
        State::Stopped => style::surfaces(ui.visuals().dark_mode).weak,
    }
}

/// The line under a tunnel: how it is doing.
fn status(state: &State, speed: f64, now: Instant) -> String {
    match state {
        State::Stopped => "Stopped".into(),
        State::Connecting => "Connecting...".into(),
        State::Failed(why) => why.clone(),
        State::Waiting { why, at } => {
            let left = at.saturating_duration_since(now).as_secs_f64().ceil();
            format!("{why}. Trying again in {left} s")
        }
        State::Running { on, traffic, since } => {
            let up = duration(now.saturating_duration_since(*since));
            let mut text = format!(
                "On {on} for {up}  ·  {} open, {} so far  ·  {} {}  {} {}",
                traffic.active(),
                traffic.opened(),
                icon::ARROW_UP,
                bytes(traffic.sent() as f64),
                icon::ARROW_DOWN,
                bytes(traffic.received() as f64),
            );
            if speed >= 1.0 {
                text.push_str(&format!("  ·  {}/s", bytes(speed)));
            }
            if traffic.failed() > 0 {
                text.push_str(&format!("  ·  {} not reached", traffic.failed()));
            }
            text
        }
    }
}

fn bytes(count: f64) -> String {
    let (mut count, mut unit) = (count, 0);
    while count >= 999.5 && unit < 4 {
        (count, unit) = (count / 1000.0, unit + 1);
    }
    let name = ["B", "kB", "MB", "GB", "TB"][unit];
    if unit == 0 || count >= 99.5 {
        format!("{count:.0} {name}")
    } else {
        format!("{count:.1} {name}")
    }
}

fn duration(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, 0) => format!("{} s", time.as_secs()),
        (0, 0, minutes) => format!("{minutes} min"),
        (0, hours, minutes) => format!("{hours} h {minutes} min"),
        (days, hours, _) => format!("{days} d {hours} h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        assert_eq!(bytes(0.0), "0 B");
        assert_eq!(bytes(999.0), "999 B");
        assert_eq!(bytes(1_234.0), "1.2 kB");
        assert_eq!(bytes(999_600.0), "1.0 MB");
        assert_eq!(bytes(345_000_000.0), "345 MB");
        let after = |seconds| duration(Duration::from_secs(seconds));
        assert_eq!((after(59), after(60)), ("59 s".into(), "1 min".into()));
        assert_eq!((after(3 * 3600 + 120), after(90_000)), ("3 h 2 min".into(), "1 d 1 h".into()));
    }

    #[test]
    fn states_in_words() {
        let now = Instant::now();
        let at = now + Duration::from_millis(3_200);
        let waiting = State::Waiting { why: "the connection was lost".into(), at };
        assert_eq!(status(&waiting, 0.0, now), "the connection was lost. Trying again in 4 s");
        let traffic = Default::default();
        let running = State::Running { on: "127.0.0.1:8080".into(), traffic, since: now };
        let text = status(&running, 2_000.0, now);
        assert!(text.starts_with("On 127.0.0.1:8080 for 0 s  ·  0 open, 0 so far"), "{text}");
        assert!(text.ends_with("2.0 kB/s"), "{text}");
        assert_eq!(address(&"-D 1080".parse().unwrap()).as_deref(), Some("localhost:1080"));
        assert_eq!(address(&"-R 1:h:2".parse().unwrap()), None);
    }
}
