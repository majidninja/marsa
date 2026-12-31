//! The start page, shown in the Home tab: a radar of the saved servers (the
//! nearer the middle, the faster the answer), what needs attention, this
//! computer live with the programs listening on it, and a card per saved
//! session.

use std::f32::consts::TAU;
use std::time::Duration;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
};
use tokio::runtime::Handle;
use wharfterm_core::Profile;
use wharfterm_core::transport::serial::{self, PortInfo};

use crate::chrome;
use crate::fleet::{self, Fleet, Open, Reach, View};
use crate::machine::{self, Address, Machine, Port, Reading};
use crate::profile_form::Kind as FormKind;
use crate::sftp_panel::human_size;
use crate::style::{self, Kind, icon};

/// What the page asks the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// Open the saved profile at this index in a new tab.
    Profile(usize),
    /// Show the tab this profile is open in.
    GoTo(String),
    EditProfile(usize),
    /// The profile form, set to this kind.
    New(FormKind),
    /// Open this serial device at 115200 baud.
    Serial(String),
    Import,
    /// Ask every server once whether it answers.
    Ping,
    /// Switch reading the load of the open servers on or off.
    Watch(bool),
    /// Open this address in the browser.
    Browse(String),
}

/// What the page keeps between frames.
#[derive(Default)]
pub struct Home {
    pub fleet: Fleet,
    pub machine: Machine,
    /// The USB serial adapters plugged in; `None` until first looked at.
    adapters: Option<Vec<PortInfo>>,
}

impl Home {
    /// Ask every server once, and look for serial adapters again.
    pub fn ping(&mut self, runtime: &Handle, ctx: &egui::Context, profiles: &[Profile]) {
        self.fleet.ping(runtime, ctx, profiles);
        self.adapters = None;
    }
}

/// The widest the page's content grows, in points.
const PAGE_WIDTH: f32 = 1480.0;
/// The height of the radar and of the panel beside it.
const TOP_HEIGHT: f32 = 400.0;
/// Below this width the radar and the panel are above each other.
const NARROW: f32 = 820.0;
/// The one turn of the radar's beam when servers are asked, in seconds.
const TURN: f32 = 4.0;
/// Between two pictures while the beam turns.
const FRAME: Duration = Duration::from_millis(33);
/// More servers than this are named on the radar only under the pointer.
const MOST_NAMES: usize = 24;
/// A disk or memory this full needs attention.
const FULL: f32 = 0.9;

const RED: Color32 = Color32::from_rgb(232, 88, 88);
const AMBER: Color32 = Color32::from_rgb(222, 150, 50);

/// Draw the page; what was clicked, if anything. `watching`: the user
/// switched on reading the load of the servers with an open session.
pub fn show(
    ui: &mut egui::Ui,
    home: &mut Home,
    runtime: &Handle,
    profiles: &[Profile],
    open: &Open,
    watching: bool,
) -> Option<Pick> {
    let ctx = ui.ctx().clone();
    home.machine.tick(runtime, &ctx);
    if watching {
        home.fleet.tick(runtime, &ctx, profiles, open);
    }
    // One turn each time servers are asked, then the radar rests.
    let shown = home.fleet.is_shown();
    let ago = home.fleet.asked_ago().filter(|_| shown);
    let state = RadarState { shown, looking: home.fleet.is_looking(), ago };
    let asked = ago.map(|ago| ago.as_secs_f32() / TURN);
    let beam = asked.filter(|turn| *turn < 1.0).map(|turn| turn * TAU);
    let turning = beam.is_some() && ctx.input(|i| i.focused);
    ctx.request_repaint_after(if turning { FRAME } else { Duration::from_secs(1) });

    let views = home.fleet.views(profiles, open, watching);
    let reading = home.machine.reading();
    let mut pick = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        // The scrollbar floats over the last points.
        let width = (ui.available_width() - 12.0).min(PAGE_WIDTH);
        let side = ((ui.available_width() - width) / 2.0).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.add_space(18.0);
                header(ui, &views, watching, shown, &mut pick);
                attention(ui, &views, &reading, &mut pick);
                ui.add_space(12.0);
                let gap = 14.0;
                if width < NARROW {
                    radar(ui, egui::vec2(width, TOP_HEIGHT), &views, state, beam, &mut pick);
                    ui.add_space(gap);
                    let size = egui::vec2(width, TOP_HEIGHT);
                    this_machine(ui, size, &home.machine, &reading, &mut pick);
                } else {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        let left = (width * 0.44).clamp(380.0, 620.0);
                        let size = egui::vec2(left, TOP_HEIGHT);
                        radar(ui, size, &views, state, beam, &mut pick);
                        let right = egui::vec2(width - left - gap, TOP_HEIGHT);
                        this_machine(ui, right, &home.machine, &reading, &mut pick);
                    });
                }
                ui.add_space(20.0);
                adapters(ui, home, &mut pick);
                cards(ui, width, &views, &mut pick);
                ui.add_space(28.0);
            });
        });
    });
    pick
}

/// Text in one line, cut with "…" at `width`; its size.
#[allow(clippy::too_many_arguments)]
fn line(
    painter: &egui::Painter,
    at: Pos2,
    align: Align2,
    text: impl Into<String>,
    font: FontId,
    color: Color32,
    width: f32,
) -> egui::Vec2 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = painter.layout_job(job);
    let size = galley.size();
    painter.galley(align.anchor_size(at, size).min, galley, color);
    size
}

fn small() -> FontId {
    FontId::proportional(11.5)
}

/// The number of servers that answer, and the page's buttons.
fn header(ui: &mut egui::Ui, views: &[View], watching: bool, shown: bool, pick: &mut Option<Pick>) {
    let accent = style::accent(ui.visuals());
    let weak = style::surfaces(ui.visuals().dark_mode).weak;
    let narrow = ui.available_width() < NARROW;
    let counts = egui::RichText::new(summary(views, shown)).color(weak);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(icon::ANCHOR).size(26.0).color(accent));
        let host = gethostname::gethostname().to_string_lossy().into_owned();
        let named = !host.is_empty() && !host.starts_with("localhost");
        let title = if named { host.as_str() } else { "Wharfterm" };
        ui.label(egui::RichText::new(title).size(20.0).strong());
        if !narrow {
            ui.add_space(6.0);
            ui.label(counts.clone());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let new = style::primary_button("New session");
            if ui.add(new).clicked() {
                *pick = Some(Pick::New(FormKind::Ssh));
            }
            let hint = "Add the sessions of OpenSSH, PuTTY or MobaXterm";
            if ui.button("Import...").on_hover_text(hint).clicked() {
                *pick = Some(Pick::Import);
            }
            let mut on = watching;
            let switch = ui.checkbox(&mut on, "Watch servers").on_hover_text(fleet::WATCH_HINT);
            if switch.changed() {
                *pick = Some(Pick::Watch(on));
            }
        });
    });
    if narrow {
        ui.label(counts);
    }
}

fn summary(views: &[View], shown: bool) -> String {
    let servers = views.iter().filter(|view| view.is_remote()).count();
    let open = views.iter().filter(|view| view.open).count();
    let up = views.iter().filter(|view| matches!(view.reach, Reach::Up(_))).count();
    let down = views.iter().filter(|view| matches!(view.reach, Reach::Down(_))).count();
    let mut parts = vec![match servers {
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if shown && up + down > 0 {
        parts.push(format!("{up} answering"));
        if down > 0 {
            parts.push(format!("{down} not answering"));
        }
    }
    if open > 0 {
        parts.push(format!("{open} open"));
    }
    parts.join("  \u{b7}  ")
}

/// Something wrong.
struct Problem {
    /// A server does not answer; else something is nearly full.
    serious: bool,
    text: String,
    /// What a click does: go to the server it is about.
    pick: Option<Pick>,
}

fn problems(views: &[View], reading: &Reading) -> Vec<Problem> {
    let mut list = Vec::new();
    for view in views {
        let pick = Some(go(view));
        if let Reach::Down(why) = &view.reach {
            let who = if view.gateway() { "'s gateway" } else { "" };
            let text = format!("{}{who}: {why}", view.name);
            list.push(Problem { serious: true, text, pick: pick.clone() });
        }
        if let Some((vitals, _)) = &view.vitals {
            for (what, used) in [("disk", vitals.disk), ("memory", vitals.memory)] {
                if used >= FULL {
                    let text = format!("{}: {what} {:.0}% full", view.name, used * 100.0);
                    list.push(Problem { serious: false, text, pick: pick.clone() });
                }
            }
        }
    }
    let here = [("disk", reading.disk), ("memory", reading.memory)];
    for (what, (used, all)) in here {
        if all > 0 && share((used, all)) >= FULL {
            let free = human_size(all - used);
            let text = format!("This computer: {what} almost full, {free} left");
            list.push(Problem { serious: false, text, pick: None });
        }
    }
    list
}

fn share((used, all): (u64, u64)) -> f32 {
    if all == 0 { 0.0 } else { (used as f64 / all as f64) as f32 }
}

fn attention(ui: &mut egui::Ui, views: &[View], reading: &Reading, pick: &mut Option<Pick>) {
    let mut list = problems(views, reading);
    if list.is_empty() {
        return;
    }
    const SHOWN: usize = 5;
    let more: Vec<String> = list.drain(SHOWN.min(list.len())..).map(|p| p.text).collect();
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        for problem in list {
            let color = if problem.serious { RED } else { AMBER };
            let text = format!("{}  {}", icon::WARNING, problem.text);
            let pill = egui::Button::new(text)
                .fill(color.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.5)))
                .corner_radius(CornerRadius::same(12))
                .wrap_mode(egui::TextWrapMode::Extend);
            let pill = ui.add(pill);
            let pill = match &problem.pick {
                Some(Pick::GoTo(_)) => pill.on_hover_text("Go to its tab"),
                Some(_) => pill.on_hover_text("Connect"),
                None => pill,
            };
            if pill.clicked() && problem.pick.is_some() {
                *pick = problem.pick;
            }
        }
        if !more.is_empty() {
            ui.weak(format!("and {} more", more.len())).on_hover_text(more.join("\n"));
        }
    });
}

/// A panel's background, with its title; what is left inside.
fn panel(ui: &mut egui::Ui, size: egui::Vec2, title: &str) -> (Rect, egui::Painter) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    let line = Stroke::new(1.0_f32, surfaces.line);
    painter.rect(rect, CornerRadius::same(14), surfaces.panel, line, StrokeKind::Inside);
    let at = rect.min + egui::vec2(16.0, 12.0);
    painter.text(
        at,
        Align2::LEFT_TOP,
        title.to_uppercase(),
        FontId::proportional(11.0),
        surfaces.weak,
    );
    let inside =
        Rect::from_min_max(rect.min + egui::vec2(16.0, 34.0), rect.max - egui::vec2(16.0, 14.0));
    (inside, painter)
}

/// The colour of an answer after `ms` milliseconds.
fn speed_color(ms: f32, dark: bool) -> Color32 {
    match ms {
        ms if ms < 80.0 => Kind::Ssh.color(dark),
        ms if ms < 250.0 => AMBER,
        _ => Color32::from_rgb(226, 112, 60),
    }
}

fn reach_color(reach: &Reach, dark: bool) -> Color32 {
    match reach {
        Reach::Up(ms) => speed_color(*ms, dark),
        Reach::Down(_) => RED,
        Reach::Unknown | Reach::Indirect(_) => style::surfaces(dark).weak,
    }
}

fn reach_text(view: &View) -> String {
    match &view.reach {
        Reach::Up(ms) if view.gateway() => format!("gateway {}", milliseconds(*ms)),
        Reach::Up(ms) => milliseconds(*ms),
        Reach::Down(why) => why.clone(),
        Reach::Indirect(why) => (*why).to_owned(),
        Reach::Unknown => String::new(),
    }
}

fn milliseconds(ms: f32) -> String {
    if ms < 10.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
}

/// How far from the middle an answer after `ms` is drawn, 0 to 1: each ring
/// is ten times slower than the one inside it.
fn distance(ms: f32) -> f32 {
    ((ms.max(0.01).log10() + 1.0) / 4.0).clamp(0.12, 0.94)
}

/// What a click on a session does: its tab if it is open, else a new one.
fn go(view: &View) -> Pick {
    if view.open { Pick::GoTo(view.name.clone()) } else { Pick::Profile(view.index) }
}

/// What the radar knows of its servers.
#[derive(Clone, Copy)]
struct RadarState {
    /// There are answers to show, or will be.
    shown: bool,
    /// Servers are being asked.
    looking: bool,
    /// How long ago they were last asked.
    ago: Option<Duration>,
}

/// The button in the radar's corner that asks every server once.
fn ping_button(ui: &mut egui::Ui, corner: Pos2, state: RadarState, pick: &mut Option<Pick>) {
    let area = Rect::from_min_max(corner - egui::vec2(120.0, 0.0), corner + egui::vec2(0.0, 26.0));
    let inner = egui::UiBuilder::new()
        .max_rect(area)
        .layout(egui::Layout::right_to_left(egui::Align::Center));
    let ui = &mut ui.new_child(inner);
    let last = match state.ago {
        Some(ago) if ago.as_secs() < 60 => "Last asked just now.".to_owned(),
        Some(ago) => format!("Last asked {} ago.", uptime(ago)),
        None => "Not asked yet.".to_owned(),
    };
    let hint = format!("Connect once to each server's port and hang up (no login). {last}");
    let button = style::icon_button(icon::ARROWS_CLOCKWISE, "Ping");
    if ui.add_enabled(!state.looking, button).on_hover_text(hint).clicked() {
        *pick = Some(Pick::Ping);
    }
}

/// `beam`: the angle of the beam while it makes its turn.
fn radar(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    views: &[View],
    state: RadarState,
    beam: Option<f32>,
    pick: &mut Option<Pick>,
) {
    let dark = ui.visuals().dark_mode;
    let surfaces = style::surfaces(dark);
    let accent = style::accent(ui.visuals());
    let (inside, painter) = panel(ui, size, "Radar");
    let middle = inside.center() - egui::vec2(0.0, 6.0);
    // Room at the sides for the names of servers at the rim.
    let radius = (inside.height() / 2.0 - 4.0).min(inside.width() / 2.0 - 56.0).max(40.0);

    painter.circle_filled(middle, radius, accent.gamma_multiply(if dark { 0.05 } else { 0.07 }));
    let ring = Stroke::new(1.0_f32, accent.gamma_multiply(0.28));
    for (ms, name) in [(1.0, "1 ms"), (10.0, "10"), (100.0, "100"), (1000.0, "1 s")] {
        let at = if ms < 1000.0 { distance(ms) * radius } else { radius };
        painter.circle_stroke(middle, at, ring);
        let label = middle + egui::vec2(3.0, -at + 2.0);
        let faint = surfaces.weak.gamma_multiply(0.8);
        painter.text(label, Align2::LEFT_TOP, name, FontId::proportional(9.5), faint);
    }
    let faint = Stroke::new(1.0_f32, accent.gamma_multiply(0.14));
    for part in 0..6 {
        let out = egui::Vec2::angled(TAU * part as f32 / 12.0) * radius;
        painter.line_segment([middle - out, middle + out], faint);
    }

    if let Some(beam) = beam {
        painter.add(sweep(middle, radius, beam, accent));
        let end = middle + egui::Vec2::angled(beam) * radius;
        painter.line_segment([middle, end], Stroke::new(1.5_f32, accent.gamma_multiply(0.8)));
    }
    painter.circle_filled(middle, 3.5, accent);

    let servers: Vec<&View> = views.iter().filter(|view| view.is_remote()).collect();
    let count = servers.len();
    for (n, view) in servers.into_iter().enumerate() {
        let angle = TAU * (n as f32 + 0.5) / count as f32 - TAU / 4.0;
        let far = match view.reach {
            Reach::Up(ms) => distance(ms),
            _ => 1.0,
        };
        let direction = egui::Vec2::angled(angle);
        let at = middle + direction * radius * far;
        let color = reach_color(&view.reach, dark);
        // Lit as the beam passes, then fading.
        let passed = beam.map(|beam| beam - angle.rem_euclid(TAU)).filter(|by| *by >= 0.0);
        let glow = passed.map_or(0.0, |by| (-by * 1.1).exp());
        let area = Rect::from_center_size(at, egui::Vec2::splat(20.0));
        let id = ui.id().with(("blip", view.index));
        let blip = ui.interact(area, id, Sense::click());
        let blip = blip.on_hover_ui(|ui| details(ui, view));
        blip.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("Radar: {}", view.name),
            )
        });
        painter.circle_filled(at, 6.0 + 9.0 * glow, color.gamma_multiply(0.10 + 0.25 * glow));
        if blip.hovered() {
            painter.circle_stroke(at, 10.0, Stroke::new(1.5_f32, surfaces.text));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Filled: the server itself answered. A ring: not known, or only
        // the gateway in front of it did.
        let certain = matches!(view.reach, Reach::Up(_) | Reach::Down(_)) && !view.gateway();
        if certain || view.open {
            painter.circle_filled(at, 4.5, color);
        } else {
            painter.circle_stroke(at, 4.0, Stroke::new(1.5_f32, color));
        }
        if view.open {
            painter.circle_stroke(at, 7.5, Stroke::new(1.0_f32, accent));
        }
        if count <= MOST_NAMES || blip.hovered() {
            let (align, shift) = match direction.x < 0.0 {
                true => (Align2::RIGHT_CENTER, -11.0),
                false => (Align2::LEFT_CENTER, 11.0),
            };
            let from = at + egui::vec2(shift, 0.0);
            let edge = painter.clip_rect().shrink(6.0);
            let room = if shift < 0.0 { from.x - edge.left() } else { edge.right() - from.x };
            let text = if view.reach == Reach::Unknown { surfaces.weak } else { surfaces.text };
            line(&painter, from, align, view.name.as_str(), small(), text, room.min(130.0));
        }
        if blip.clicked() {
            *pick = Some(go(view));
        }
    }

    // Until servers were asked, the button is in the middle instead.
    if count > 0 && state.shown {
        ping_button(ui, egui::pos2(inside.right(), inside.top() - 26.0), state, pick);
    }
    if !state.shown || count == 0 {
        let words = match count {
            0 => "Save a server, and it shows up here.",
            _ => "See which of your servers answer, and how fast.",
        };
        let area = Rect::from_center_size(middle, egui::vec2(230.0, 92.0));
        let line = Stroke::new(1.0_f32, surfaces.line);
        painter.rect(area, CornerRadius::same(12), surfaces.raised, line, StrokeKind::Inside);
        let inner = egui::UiBuilder::new()
            .max_rect(area.shrink(10.0))
            .layout(egui::Layout::top_down(egui::Align::Center));
        let ui = &mut ui.new_child(inner);
        ui.label(words);
        ui.add_space(4.0);
        if count == 0 {
            if ui.add(style::primary_button("New session")).clicked() {
                *pick = Some(Pick::New(FormKind::Ssh));
            }
        } else if ui
            .add_enabled(!state.looking, style::primary_button("Ping"))
            .on_hover_text("Connect once to each server's port and hang up (no login).")
            .clicked()
        {
            *pick = Some(Pick::Ping);
        }
    }
}

/// The light behind the radar's beam: a fan fading out over a third of a turn.
fn sweep(middle: Pos2, radius: f32, beam: f32, color: Color32) -> Shape {
    const STEPS: u32 = 40;
    let mut mesh = Mesh::default();
    for step in 0..=STEPS {
        let part = step as f32 / STEPS as f32;
        let light = color.gamma_multiply(0.30 * (1.0 - part).powi(2));
        mesh.colored_vertex(middle, light);
        let out = egui::Vec2::angled(beam - part * TAU / 3.0) * radius;
        mesh.colored_vertex(middle + out, light);
        if step > 0 {
            let at = step * 2;
            mesh.add_triangle(at - 2, at - 1, at + 1);
        }
    }
    Shape::mesh(mesh)
}

/// The tooltip of a server.
fn details(ui: &mut egui::Ui, view: &View) {
    ui.strong(&view.name);
    ui.label(chrome::describe(Some(&view.target)));
    let state = reach_text(view);
    if !state.is_empty() {
        ui.colored_label(reach_color(&view.reach, ui.visuals().dark_mode), state);
    }
    if view.gateway() {
        ui.weak("Only the gateway in front of it can be asked.");
    }
    if let Some((vitals, cpu)) = &view.vitals {
        ui.label(format!(
            "Load {:.2} on {} cores, CPU {:.0}%, memory {:.0}%, disk {:.0}%, up {}",
            vitals.load,
            vitals.cores,
            cpu * 100.0,
            vitals.memory * 100.0,
            vitals.disk * 100.0,
            uptime(vitals.uptime),
        ));
    }
    ui.weak(if view.open { "Click: go to its tab" } else { "Click: connect" });
}

fn uptime(up: Duration) -> String {
    let minutes = up.as_secs() / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// The colour of a gauge: the accent, amber when high, red when nearly full.
fn gauge_color(used: f32, accent: Color32) -> Color32 {
    match used {
        used if used >= FULL => RED,
        used if used >= 0.75 => AMBER,
        _ => accent,
    }
}

fn gauge(painter: &egui::Painter, rect: Rect, used: f32, accent: Color32, track: Color32) {
    let round = CornerRadius::same(3);
    painter.rect_filled(rect, round, track);
    let width = (rect.width() * used.clamp(0.0, 1.0)).max(2.0);
    let filled = Rect::from_min_size(rect.min, egui::vec2(width, rect.height()));
    painter.rect_filled(filled, round, gauge_color(used, accent));
}

/// A filled graph of `values` (0 to `top`), the newest at the right, where
/// `slots` values fill the width.
fn graph(
    painter: &egui::Painter,
    rect: Rect,
    values: impl ExactSizeIterator<Item = f32>,
    (top, slots): (f32, usize),
    color: Color32,
) {
    let step = rect.width() / (slots.max(2) - 1) as f32;
    let first = rect.right() - step * values.len().saturating_sub(1) as f32;
    let points: Vec<Pos2> = values
        .enumerate()
        .map(|(n, value)| {
            let height = (value / top.max(f32::EPSILON)).clamp(0.0, 1.0) * rect.height();
            egui::pos2(first + step * n as f32, rect.bottom() - height)
        })
        .collect();
    let mut mesh = Mesh::default();
    for (n, point) in points.iter().enumerate() {
        mesh.colored_vertex(*point, color.gamma_multiply(0.30));
        mesh.colored_vertex(egui::pos2(point.x, rect.bottom()), color.gamma_multiply(0.03));
        if n > 0 {
            let at = n as u32 * 2;
            mesh.add_triangle(at - 2, at - 1, at);
            mesh.add_triangle(at - 1, at, at + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(points, Stroke::new(1.5_f32, color)));
}

fn this_machine(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    machine: &Machine,
    reading: &Reading,
    pick: &mut Option<Pick>,
) {
    let dark = ui.visuals().dark_mode;
    let surfaces = style::surfaces(dark);
    let accent = style::accent(ui.visuals());
    let (inside, painter) = panel(ui, size, "This computer");
    if reading.cores.is_empty() {
        painter.text(inside.min, Align2::LEFT_TOP, "Reading...", small(), surfaces.weak);
        return;
    }
    let up = format!("up {}", uptime(reading.uptime));
    let corner = egui::pos2(inside.right(), inside.top() - 22.0);
    painter.text(corner, Align2::RIGHT_TOP, up, small(), surfaces.weak);

    // Left: the graphs. Right: the addresses and the ports.
    let gap = 22.0;
    let left_width = ((inside.width() - gap) * 0.5).max(150.0);
    let left = Rect::from_min_size(inside.min, egui::vec2(left_width, inside.height()));
    let right = Rect::from_min_max(egui::pos2(left.right() + gap, inside.top()), inside.max);

    let title = |y: f32, name: &str, value: String| {
        let at = egui::pos2(left.left(), y);
        painter.text(at, Align2::LEFT_TOP, name, FontId::proportional(13.0), surfaces.text);
        let at = egui::pos2(left.right(), y);
        painter.text(at, Align2::RIGHT_TOP, value, FontId::proportional(13.0), surfaces.weak);
    };
    let area = |y: f32, height: f32| {
        Rect::from_min_size(egui::pos2(left.left(), y), egui::vec2(left.width(), height))
    };
    let mut y = left.top();
    let cpu = reading.cpu.back().copied().unwrap_or(0.0);
    title(y, "CPU", format!("{:.0}%  \u{b7}  {} cores", cpu * 100.0, reading.cores.len()));
    y += 20.0;
    let values = reading.cpu.iter().copied();
    graph(&painter, area(y, 56.0), values, (1.0, machine::HISTORY), accent);
    y += 62.0;
    // One bar per core.
    let bars = area(y, 22.0);
    let each = bars.width() / reading.cores.len() as f32;
    for (n, used) in reading.cores.iter().enumerate() {
        let x = bars.left() + each * n as f32;
        let width = (each - 2.0_f32.min(each * 0.3)).max(1.0);
        let slot = Rect::from_min_size(egui::pos2(x, bars.top()), egui::vec2(width, bars.height()));
        painter.rect_filled(slot, CornerRadius::same(2), surfaces.hover);
        let height = (slot.height() * used).max(1.0);
        let full = Rect::from_min_max(egui::pos2(x, slot.bottom() - height), slot.max);
        painter.rect_filled(full, CornerRadius::same(2), gauge_color(*used, accent));
    }
    y += 36.0;
    for (name, amount) in [("Memory", reading.memory), ("Disk (home)", reading.disk)] {
        title(y, name, format!("{} of {}", human_size(amount.0), human_size(amount.1)));
        gauge(&painter, area(y + 21.0, 7.0), share(amount), accent, surfaces.hover);
        y += 42.0;
    }
    let last = |values: &std::collections::VecDeque<f32>| values.back().copied().unwrap_or(0.0);
    let (received, sent) = (last(&reading.received), last(&reading.sent));
    let rate = |bytes: f32| format!("{}/s", human_size(bytes as u64));
    let both =
        format!("{} {}   {} {}", icon::ARROW_DOWN, rate(received), icon::ARROW_UP, rate(sent));
    title(y, "Network", both);
    y += 20.0;
    let top = reading.received.iter().chain(&reading.sent).copied().fold(10_000.0, f32::max);
    let net = area(y, (left.bottom() - y).max(20.0));
    let scale = (top, machine::HISTORY);
    graph(&painter, net, reading.received.iter().copied(), scale, Kind::Tcp.color(dark));
    graph(&painter, net, reading.sent.iter().copied(), scale, Kind::Serial.color(dark));

    let inner =
        egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min));
    // A child, so that the page goes on below the panel, not below the list.
    let ui = &mut ui.new_child(inner);
    address_list(ui, machine, &reading.addresses);
    ui.add_space(8.0);
    port_list(ui, &reading.ports, pick);
}

/// The IP addresses of this computer. A click copies one.
fn address_list(ui: &mut egui::Ui, machine: &Machine, addresses: &[Address]) {
    /// How long a row says that it was copied, in seconds.
    const COPIED: f64 = 1.5;
    let surfaces = style::surfaces(ui.visuals().dark_mode);
    let accent = style::accent(ui.visuals());
    ui.spacing_mut().interact_size.y = 16.0;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("IP addresses").size(13.0));
        ui.weak(addresses.len().to_string());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let refresh = egui::Button::new(icon::ARROWS_CLOCKWISE).small();
            let refresh = ui.add(refresh).on_hover_text("Refresh the addresses and ports");
            refresh.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Refresh addresses")
            });
            if refresh.clicked() {
                machine.refresh();
            }
        });
    });
    if addresses.is_empty() {
        ui.weak("Not connected to a network.");
        return;
    }
    // Four rows; more scroll.
    let list = egui::ScrollArea::vertical().id_salt("addresses").max_height(100.0);
    list.auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for address in addresses {
            let ip = address.ip.to_string();
            let size = egui::vec2(ui.available_width(), 24.0);
            let (rect, row) = ui.allocate_exact_size(size, Sense::click());
            row.widget_info(|| {
                let name = format!("Address {ip}");
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
            });
            let painter = ui.painter_at(rect);
            if row.hovered() {
                painter.rect_filled(rect, CornerRadius::same(5), surfaces.hover);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let now = ui.input(|i| i.time);
            let copied = ui.id().with(("copied", &ip));
            if row.clicked() {
                ui.ctx().copy_text(ip.clone());
                ui.data_mut(|data| data.insert_temp(copied, now));
            }
            let at = ui.data(|data| data.get_temp::<f64>(copied));
            let (word, color) = match at {
                Some(at) if now - at < COPIED => ("copied", accent),
                _ => (address.interface.as_str(), surfaces.weak),
            };
            let end = egui::pos2(rect.right() - 6.0, rect.center().y);
            let third = rect.width() / 3.0;
            let drawn = line(&painter, end, Align2::RIGHT_CENTER, word, small(), color, third);
            let from = egui::pos2(rect.left() + 6.0, rect.center().y);
            let room = end.x - drawn.x - 8.0 - from.x;
            let mono = FontId::monospace(12.5);
            line(&painter, from, Align2::LEFT_CENTER, ip.as_str(), mono, accent, room);
            row.on_hover_ui(|ui| {
                ui.label(format!("{ip} on {}", address.interface));
                ui.weak("Click: copy");
            });
        }
    });
}

/// The programs listening on this computer. A click opens the port in the
/// browser.
fn port_list(ui: &mut egui::Ui, ports: &[Port], pick: &mut Option<Pick>) {
    let dark = ui.visuals().dark_mode;
    let surfaces = style::surfaces(dark);
    ui.spacing_mut().interact_size.y = 16.0;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Listening ports").size(13.0));
        ui.weak(ports.len().to_string());
    });
    if ports.is_empty() {
        ui.weak("None of your programs listens on a port.");
        return;
    }
    ui.spacing_mut().item_spacing.y = 1.0;
    egui::ScrollArea::vertical().id_salt("ports").auto_shrink([false, false]).show(ui, |ui| {
        for port in ports {
            let size = egui::vec2(ui.available_width(), 24.0);
            let (rect, row) = ui.allocate_exact_size(size, Sense::click());
            row.widget_info(|| {
                let name = format!("Port {} {}", port.port, port.program);
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
            });
            let painter = ui.painter_at(rect);
            if row.hovered() {
                painter.rect_filled(rect, CornerRadius::same(5), surfaces.hover);
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let y = rect.center().y;
            let number = egui::pos2(rect.left() + 6.0, y);
            let mono = FontId::monospace(12.5);
            let color = style::accent(ui.visuals());
            painter.text(number, Align2::LEFT_CENTER, port.port.to_string(), mono, color);
            let mut end = rect.right() - 6.0;
            if port.exposed {
                let at = egui::pos2(end, y);
                let drawn = painter.text(at, Align2::RIGHT_CENTER, "network", small(), AMBER);
                end = drawn.left() - 8.0;
            }
            let from = egui::pos2(rect.left() + 58.0, y);
            let font = FontId::proportional(13.0);
            let room = end - from.x;
            line(
                &painter,
                from,
                Align2::LEFT_CENTER,
                port.program.as_str(),
                font,
                surfaces.text,
                room,
            );

            let address = format!("http://localhost:{}", port.port);
            let row = row.on_hover_ui(|ui| {
                ui.label(format!("{} (process {})", port.program, port.pid));
                ui.weak(match port.exposed {
                    true => "Listens on the network: other computers may reach it.",
                    false => "Listens on this computer only.",
                });
                ui.weak(format!("Click: open {address}"));
            });
            if row.clicked() {
                *pick = Some(Pick::Browse(address.clone()));
            }
            row.context_menu(|ui| {
                if ui.button("Open in the browser").clicked() {
                    *pick = Some(Pick::Browse(address.clone()));
                }
                if ui.button("Copy address").clicked() {
                    ui.ctx().copy_text(format!("localhost:{}", port.port));
                }
                if ui.button("Copy process number").clicked() {
                    ui.ctx().copy_text(port.pid.to_string());
                }
            });
        }
    });
}

/// USB serial adapters plugged in, one click from a console. Nothing is
/// shown without one: the built-in ports are seldom wired to anything.
fn adapters(ui: &mut egui::Ui, home: &mut Home, pick: &mut Option<Pick>) {
    if ui.input(|i| i.key_pressed(egui::Key::F5)) {
        home.adapters = None;
    }
    let found = home.adapters.get_or_insert_with(|| {
        let ports = serial::list_ports().unwrap_or_default();
        ports.into_iter().filter(|port| port.description.starts_with("USB")).collect()
    });
    if found.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        style::heading(ui, "Console cables");
        for port in found.iter() {
            let text = format!("{}  {}  \u{b7}  {}", icon::USB, port.name, port.description);
            if ui.button(text).on_hover_text("Open at 115200 baud").clicked() {
                *pick = Some(Pick::Serial(port.name.clone()));
            }
        }
    });
    ui.add_space(14.0);
}

/// A card per saved session.
fn cards(ui: &mut egui::Ui, width: f32, views: &[View], pick: &mut Option<Pick>) {
    if views.is_empty() {
        return;
    }
    style::heading(ui, "Sessions");
    ui.add_space(4.0);
    let gap = 10.0;
    let columns = ((width + gap) / (250.0 + gap)).floor().max(1.0);
    let tall = views.iter().any(|view| view.open || view.history.len() > 1);
    let size =
        egui::vec2((width - gap * (columns - 1.0)) / columns, if tall { 92.0 } else { 58.0 });
    ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
    for row in views.chunks(columns as usize) {
        ui.horizontal(|ui| {
            for view in row {
                let response = card(ui, size, view);
                if response.clicked() {
                    *pick = Some(go(view));
                }
                response.context_menu(|ui| {
                    if view.open && ui.button("Go to its tab").clicked() {
                        *pick = Some(Pick::GoTo(view.name.clone()));
                    }
                    let open = if view.open { "Open another" } else { "Open" };
                    if ui.button(open).clicked() {
                        *pick = Some(Pick::Profile(view.index));
                    }
                    if ui.button("Edit...").clicked() {
                        *pick = Some(Pick::EditProfile(view.index));
                    }
                });
            }
        });
    }
}

fn card(ui: &mut egui::Ui, size: egui::Vec2, view: &View) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let surfaces = style::surfaces(dark);
    let accent = style::accent(ui.visuals());
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Card: {}", view.name))
    });
    let color = reach_color(&view.reach, dark);
    let painter = ui.painter_at(rect);
    let down = matches!(view.reach, Reach::Down(_));
    let (fill, edge) = match (response.hovered(), down) {
        (true, _) => (surfaces.hover, accent),
        (_, true) => (surfaces.raised, RED.gamma_multiply(0.6)),
        _ => (surfaces.raised, surfaces.line),
    };
    let edge = Stroke::new(1.0_f32, edge);
    painter.rect(rect, CornerRadius::same(10), fill, edge, StrokeKind::Inside);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let kind = Kind::of(Some(&view.target));
    let inside = rect.shrink2(egui::vec2(12.0, 9.0));
    let glyph = FontId::proportional(17.0);
    painter.text(inside.min, Align2::LEFT_TOP, kind.icon(), glyph, kind.color(dark));
    let corner = egui::pos2(inside.right(), inside.top() + 2.0);
    let half = inside.width() * 0.5;
    let state = line(&painter, corner, Align2::RIGHT_TOP, reach_text(view), small(), color, half);
    let left = inside.left() + 25.0;
    let room = inside.right() - left - state.x - 8.0;
    let name = FontId::proportional(14.0);
    let at = egui::pos2(left, inside.top());
    line(&painter, at, Align2::LEFT_TOP, view.name.as_str(), name, surfaces.text, room);
    let about = chrome::describe(Some(&view.target));
    let at = egui::pos2(left, inside.top() + 19.0);
    let room = inside.right() - left;
    line(&painter, at, Align2::LEFT_TOP, about, small(), surfaces.weak, room);

    let below = Rect::from_min_max(egui::pos2(inside.left(), inside.top() + 41.0), inside.max);
    if let Some((vitals, cpu)) = &view.vitals {
        let gauges = [("CPU", *cpu), ("MEM", vitals.memory), ("DISK", vitals.disk)];
        let gap = 12.0;
        let each = (below.width() - gap * 2.0) / 3.0;
        for (n, (name, used)) in gauges.into_iter().enumerate() {
            let at = egui::pos2(below.left() + (each + gap) * n as f32, below.top());
            let font = FontId::proportional(10.5);
            painter.text(at, Align2::LEFT_TOP, name, font.clone(), surfaces.weak);
            let value = format!("{:.0}%", used * 100.0);
            let end = at + egui::vec2(each, 0.0);
            painter.text(end, Align2::RIGHT_TOP, value, font, surfaces.text);
            let bar = Rect::from_min_size(at + egui::vec2(0.0, 17.0), egui::vec2(each, 5.0));
            gauge(&painter, bar, used, accent, surfaces.line);
        }
    } else if view.history.len() > 1 {
        answers(&painter, below, &view.history, dark);
    } else if view.open && below.height() > 10.0 {
        let at = below.left_center();
        painter.text(at, Align2::LEFT_CENTER, "Session open", small(), accent);
    }
    response.on_hover_ui(|ui| details(ui, view))
}

/// The last answers as bars, the newest at the right: taller is slower, a
/// full red bar is none.
fn answers(painter: &egui::Painter, rect: Rect, history: &[Option<f32>], dark: bool) {
    let step = 6.0;
    let fit = (rect.width() / step) as usize;
    for (n, took) in history.iter().rev().take(fit).enumerate() {
        let (part, color) = match took {
            Some(ms) => (distance(*ms), speed_color(*ms, dark)),
            None => (1.0, RED),
        };
        let right = rect.right() - step * n as f32;
        let top = rect.bottom() - rect.height() * part;
        let bar =
            Rect::from_min_max(egui::pos2(right - 4.0, top), egui::pos2(right, rect.bottom()));
        painter.rect_filled(bar, CornerRadius::same(1), color.gamma_multiply(0.75));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wharfterm_core::Target;

    fn view(name: &str, user: &str, reach: Reach) -> View {
        let target = Target::ssh("h", 22, Some(user.into()));
        let (history, vitals) = (Vec::new(), None);
        View { index: 0, name: name.into(), target, reach, history, vitals, open: false }
    }

    #[test]
    fn slower_servers_are_further_out() {
        let at: Vec<f32> = [0.05, 1.0, 10.0, 100.0, 5000.0].map(distance).to_vec();
        assert!(at.is_sorted() && at[0] > 0.0 && at[4] < 1.0, "{at:?}");
        assert_eq!((at[1], at[2], at[3]), (0.25, 0.5, 0.75));
    }

    #[test]
    fn problems_are_told_in_words() {
        let views = [
            view("web", "alice", Reach::Up(2.0)),
            view("db", "alice", Reach::Down("refused".into())),
            view("app", "alice@app", Reach::Down("no answer".into())),
        ];
        let reading = Reading { disk: (95, 100), memory: (10, 100), ..Reading::default() };
        let list: Vec<String> = problems(&views, &reading).into_iter().map(|p| p.text).collect();
        assert_eq!(list[..2], ["db: refused", "app's gateway: no answer"]);
        assert!(list[2].starts_with("This computer: disk almost full"), "{list:?}");
        assert_eq!(list.len(), 3);
        // Nothing read yet is nothing wrong.
        assert!(problems(&[], &Reading::default()).is_empty());
        assert_eq!(
            summary(&views, true),
            "3 servers  \u{b7}  1 answering  \u{b7}  2 not answering"
        );
        assert_eq!(summary(&views, false), "3 servers");
    }

    #[test]
    fn an_open_session_is_shown_not_opened_again() {
        let mut one = view("web", "alice", Reach::Unknown);
        assert_eq!(go(&one), Pick::Profile(0));
        one.open = true;
        assert_eq!(go(&one), Pick::GoTo("web".into()));
    }

    #[test]
    fn uptime_in_two_units() {
        let shown = |seconds| uptime(Duration::from_secs(seconds));
        assert_eq!(shown(125), "2 min");
        assert_eq!(shown(3_720), "1 h 2 min");
        assert_eq!(shown(90_000), "1 d 1 h");
    }
}
