//! The lock: after a while away, or when asked, the window shows nothing but
//! a field for the password. Sessions go on behind it; no key, click, paste
//! or dropped file reaches them, and nothing of them is drawn.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Color32, Event, RichText};
use tokio::runtime::Handle;
use wharfterm_core::lock::Lock;

use crate::style::{self, icon};

/// A new id for password fields. Under the old one egui keeps what was typed,
/// and Ctrl+Z would bring it back.
fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Wrong passwords that cost nothing but the time to check them.
const FREE_TRIES: u32 = 3;
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// A moment on both clocks: one cannot be set by anybody, but on some systems
/// stands still while the computer sleeps; the other goes on.
#[derive(Clone, Copy)]
struct Moment(Instant, SystemTime);

impl Moment {
    fn now() -> Moment {
        Moment(Instant::now(), SystemTime::now())
    }

    fn since(self, earlier: Moment) -> Duration {
        let wall = self.1.duration_since(earlier.1).unwrap_or_default();
        self.0.saturating_duration_since(earlier.0).max(wall)
    }
}

pub struct Guard {
    pub settings: Lock,
    used: Moment,
    screen: Option<Screen>,
}

/// The locked window.
struct Screen {
    password: String,
    field: u64,
    wrong: u32,
    wait_until: Option<Instant>,
    checking: bool,
    checked: (mpsc::Sender<bool>, mpsc::Receiver<bool>),
}

impl Screen {
    fn new() -> Screen {
        Screen {
            password: String::new(),
            field: fresh(),
            wrong: 0,
            wait_until: None,
            checking: false,
            checked: mpsc::channel(),
        }
    }

    fn answered(&mut self, right: bool, now: Instant) -> bool {
        self.checking = false;
        self.password.clear();
        self.field = fresh();
        if !right {
            self.wrong += 1;
            self.wait_until = wait_after(self.wrong).map(|wait| now + wait);
        }
        right
    }
}

/// How long to wait after so many wrong passwords: longer each time.
fn wait_after(wrong: u32) -> Option<Duration> {
    let more = wrong.checked_sub(FREE_TRIES)?;
    Some(Duration::from_secs(5 << more.min(6)).min(LONGEST_WAIT))
}

/// Did a person do this (and not the system, such as a focus change)?
fn by_hand(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { .. }
            | Event::Text(_)
            | Event::Ime(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::PointerMoved(_)
            | Event::PointerButton { .. }
            | Event::MouseWheel { .. }
            | Event::Touch { .. }
            | Event::Zoom(_)
    )
}

impl Guard {
    pub fn new(settings: Lock) -> Guard {
        let screen = (settings.at_start && settings.is_on()).then(Screen::new);
        Guard { settings, used: Moment::now(), screen }
    }

    pub fn is_locked(&self) -> bool {
        self.screen.is_some()
    }

    /// Lock now; false when there is no password to unlock it with.
    pub fn lock(&mut self) -> bool {
        if self.settings.is_on() && self.screen.is_none() {
            self.screen = Some(Screen::new());
        }
        self.is_locked()
    }

    /// As if nobody had touched the window for so long.
    #[cfg(test)]
    pub fn away(&mut self, time: Duration) {
        self.used = Moment(self.used.0, self.used.1 - time);
    }

    /// How long until it locks by itself, if it does.
    fn left(&self, now: Moment) -> Option<Duration> {
        if self.is_locked() || self.settings.after_minutes == 0 || !self.settings.is_on() {
            return None;
        }
        let limit = Duration::from_secs(60 * u64::from(self.settings.after_minutes));
        Some(limit.saturating_sub(now.since(self.used)))
    }

    /// Look at what comes in before anything else does. What is done after
    /// too long a time locks the window, and goes no further.
    pub fn feed(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.feed_at(input, Moment::now());
        if let Some(left) = self.left(Moment::now()) {
            ctx.request_repaint_after(left);
        }
    }

    fn feed_at(&mut self, input: &mut egui::RawInput, now: Moment) {
        if self.left(now) == Some(Duration::ZERO) && self.lock() {
            input.events.retain(|event| !by_hand(event));
        }
        if self.is_locked() {
            input.dropped_files.clear();
            input.hovered_files.clear();
        } else if input.focused && input.events.iter().any(by_hand) {
            // Without the focus it is the mouse passing on its way elsewhere.
            self.used = now;
        }
    }

    /// Draw the locked window; it is all there is to see.
    pub fn show(&mut self, ctx: &egui::Context, runtime: &Handle) {
        let Some(screen) = &mut self.screen else { return };
        let now = Instant::now();
        if let Ok(right) = screen.checked.1.try_recv()
            && screen.answered(right, now)
        {
            self.screen = None;
            self.used = Moment::now();
            ctx.request_repaint();
            // Black for this last frame too.
            let frame = egui::Frame::new().fill(Color32::BLACK);
            egui::CentralPanel::default().frame(frame).show(ctx, |_| {});
            return;
        }
        let wait = screen.wait_until.map(|until| until.saturating_duration_since(now));
        let wait = wait.filter(|wait| !wait.is_zero());
        let mut tried = false;
        let frame = egui::Frame::new().fill(Color32::BLACK);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            *ui.visuals_mut() = style::dark_visuals();
            let accent = style::ACCENT;
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 110.0).max(8.0));
                ui.label(RichText::new(icon::LOCK_KEY).size(44.0).color(accent));
                ui.add_space(10.0);
                ui.label(RichText::new("Wharfterm is locked").size(22.0).color(Color32::WHITE));
                ui.add_space(4.0);
                ui.label(RichText::new("Type your password to go on.").color(Color32::GRAY));
                ui.add_space(18.0);
                let ready = !screen.checking && wait.is_none();
                let field = egui::TextEdit::singleline(&mut screen.password)
                    .id_salt(("lock", screen.field))
                    .password(true)
                    .hint_text("Password")
                    .horizontal_align(egui::Align::Center)
                    .margin(egui::Margin::symmetric(10, 8));
                let field = ui.add_enabled(ready, field.desired_width(260.0));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ready && !field.has_focus() {
                    field.request_focus();
                }
                ui.add_space(8.0);
                let button = ui.add_enabled(ready, style::primary_button("Unlock"));
                tried = ready && (enter || button.clicked()) && !screen.password.is_empty();
                ui.add_space(8.0);
                let red = ui.visuals().error_fg_color;
                match wait {
                    Some(wait) => {
                        let seconds = wait.as_secs() + 1;
                        ui.colored_label(red, format!("Wrong password. Wait {seconds} s."));
                        ctx.request_repaint_after(Duration::from_millis(500));
                    }
                    None if screen.checking => {
                        ui.label("Checking...");
                    }
                    None if screen.wrong > 0 => {
                        ui.colored_label(red, "Wrong password");
                    }
                    None => {}
                }
            });
        });
        if tried {
            screen.checking = true;
            let (lock, password) = (self.settings.clone(), std::mem::take(&mut screen.password));
            let (sender, ctx) = (screen.checked.0.clone(), ctx.clone());
            runtime.spawn_blocking(move || {
                let _ = sender.send(lock.opens(&password));
                ctx.request_repaint();
            });
        }
    }
}

/// The Lock screen page of Settings, as typed.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Form {
    on: bool,
    /// There is a password already.
    was_on: bool,
    minutes: String,
    at_start: bool,
    current: String,
    new: String,
    again: String,
    fields: u64,
}

/// Without what was typed: passwords.
impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Form").field("on", &self.on).finish_non_exhaustive()
    }
}

impl Form {
    pub fn new(lock: &Lock) -> Form {
        let on = lock.is_on();
        let minutes = lock.after_minutes.to_string();
        Form {
            on,
            was_on: on,
            minutes,
            at_start: lock.at_start,
            fields: fresh(),
            ..Form::default()
        }
    }

    /// The settings as they are to be, or what is wrong with them.
    pub fn checked(&self, before: &Lock) -> Result<Lock, String> {
        let changes = self.was_on && (!self.on || !self.new.is_empty());
        if changes && !before.opens(&self.current) {
            return Err("Lock screen: the current password is not right".into());
        }
        if !self.on {
            return Ok(Lock::default());
        }
        let after_minutes = self.minutes.trim().parse().ok().filter(|m| *m <= 24 * 60);
        let after_minutes =
            after_minutes.ok_or("Lock screen: the minutes are a whole number from 0 to 1440")?;
        let password = before.password.clone();
        let mut lock = Lock { password, after_minutes, at_start: self.at_start };
        if self.new != self.again {
            return Err("Lock screen: the two passwords differ".into());
        }
        if !self.new.is_empty() {
            lock.set_password(&self.new)?;
        } else if !self.was_on {
            return Err("Lock screen: type a password".into());
        }
        Ok(lock)
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.weak("Hides your sessions behind a black screen until you type a password.");
        ui.add_space(6.0);
        ui.checkbox(&mut self.on, "Lock Wharfterm with a password");
        ui.add_space(6.0);
        egui::Grid::new("lock").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
            let fields = self.fields;
            let secret = |ui: &mut egui::Ui, name: &str, text: &mut String| {
                let label = ui.label(name);
                let field = egui::TextEdit::singleline(text).password(true).desired_width(220.0);
                let field = field.id_salt((fields, name));
                ui.add(field).labelled_by(label.id);
                ui.end_row();
            };
            if self.was_on {
                secret(ui, "Current password", &mut self.current);
            }
            if self.on {
                let name = if self.was_on { "New password" } else { "Password" };
                secret(ui, name, &mut self.new);
                secret(ui, "Again", &mut self.again);
                ui.label("Lock after");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.minutes).desired_width(50.0));
                    ui.label("minutes away (0: only with \"Lock Wharfterm\")");
                });
                ui.end_row();
            }
        });
        if self.was_on {
            ui.weak("The current password is needed to change it or to turn the lock off.");
        }
        if self.on {
            ui.add_space(6.0);
            ui.checkbox(&mut self.at_start, "Also ask when Wharfterm opens");
            ui.add_space(6.0);
            ui.weak(
                "Away is no key or mouse in Wharfterm: you are in another program, or gone. Sessions, \
                 tunnels and transfers go on while it is locked. A forgotten password cannot be \
                 shown again.",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(minutes: u32) -> Lock {
        let mut lock = Lock { after_minutes: minutes, at_start: false, ..Lock::default() };
        lock.set_password("open").unwrap();
        lock
    }

    fn input(focused: bool, events: Vec<Event>) -> egui::RawInput {
        egui::RawInput { focused, events, ..Default::default() }
    }

    fn later(from: Moment, minutes: u64) -> Moment {
        let time = Duration::from_secs(60 * minutes);
        Moment(from.0 + time, from.1 + time)
    }

    #[test]
    fn it_locks_after_a_while_away_and_what_was_typed_is_lost() {
        let mut guard = Guard::new(lock(60));
        let start = guard.used;
        let typed = || vec![Event::Text("rm -rf".into())];
        guard.feed_at(&mut input(true, typed()), later(start, 59));
        assert!(!guard.is_locked(), "typing at 59 minutes counts again from there");
        guard.feed_at(&mut input(true, Vec::new()), later(start, 118));
        assert!(!guard.is_locked());
        let mut late = input(true, typed());
        late.dropped_files.push(egui::DroppedFile::default());
        guard.feed_at(&mut late, later(start, 119));
        assert!(guard.is_locked() && late.events.is_empty() && late.dropped_files.is_empty());
    }

    #[test]
    fn the_mouse_passing_over_an_unfocused_window_is_no_use_of_it() {
        let mut guard = Guard::new(lock(60));
        let start = guard.used;
        let moved = || vec![Event::PointerMoved(egui::Pos2::ZERO)];
        guard.feed_at(&mut input(false, moved()), later(start, 40));
        guard.feed_at(&mut input(false, moved()), later(start, 61));
        assert!(guard.is_locked());
    }

    #[test]
    fn sleep_counts_and_a_clock_set_back_does_not_matter() {
        let mut guard = Guard::new(lock(60));
        let start = guard.used;
        let back = Moment(start.0, start.1 - Duration::from_secs(9000));
        guard.feed_at(&mut input(true, Vec::new()), back);
        assert!(!guard.is_locked());
        let slept = Moment(start.0, start.1 + Duration::from_secs(3600));
        guard.feed_at(&mut input(true, Vec::new()), slept);
        assert!(guard.is_locked());
    }

    #[test]
    fn without_a_password_or_with_0_minutes_it_stays_open() {
        let mut none = Guard::new(Lock { at_start: true, ..Lock::default() });
        let day = later(none.used, 24 * 60);
        none.feed_at(&mut input(true, Vec::new()), day);
        assert!(!none.is_locked() && !none.lock());
        let mut asked = Guard::new(lock(0));
        asked.feed_at(&mut input(true, Vec::new()), day);
        assert!(!asked.is_locked() && asked.lock());
        assert!(Guard::new(Lock { at_start: true, ..lock(0) }).is_locked());
    }

    #[test]
    fn wrong_passwords_wait_longer_and_longer() {
        let waits: Vec<_> = (1..=9).map(|n| wait_after(n).map_or(0, |w| w.as_secs())).collect();
        assert_eq!(waits, [0, 0, 5, 10, 20, 40, 60, 60, 60]);
        assert_eq!(wait_after(u32::MAX), Some(LONGEST_WAIT));
    }

    #[test]
    fn the_settings_page() {
        let none = Lock::default();
        let mut form = Form::new(&none);
        assert_eq!(form.minutes, "60");
        assert_eq!(form.checked(&none), Ok(none.clone()));
        form.on = true;
        assert!(form.checked(&none).unwrap_err().ends_with("type a password"));
        form.new = "one".into();
        assert!(form.checked(&none).unwrap_err().ends_with("differ"));
        form.again = "one".into();
        let set = form.checked(&none).unwrap();
        assert!(set.opens("one") && set.after_minutes == 60);

        // Other settings change freely; the password and turning it off do not.
        let mut form = Form::new(&set);
        form.minutes = "5".into();
        let shorter = form.checked(&set).unwrap();
        assert!(shorter.opens("one") && shorter.after_minutes == 5);
        form.minutes = "soon".into();
        assert!(form.checked(&set).is_err());
        form.on = false;
        assert!(form.checked(&set).unwrap_err().contains("current password"));
        form.current = "one".into();
        assert_eq!(form.checked(&set), Ok(Lock::default()));
    }
}
