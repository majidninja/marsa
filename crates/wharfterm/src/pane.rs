//! A pane: one session and the terminal screen that shows it.
//!
//! The window draws from [`Pane::with_screen`] and never waits: reading the
//! session, interpreting its output and delivering input all happen on the
//! runtime's threads.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use tokio::runtime::Handle;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::task::AbortHandle;
use wharfterm_core::expect::{Answer, Script};
use wharfterm_core::highlight::{Highlight, Watch};
use wharfterm_core::line_ending::LineEnding;
use wharfterm_core::secrets::{Secret, SecretKind, SecretStore};
use wharfterm_core::session::{self, Borrowed};
use wharfterm_core::session_log::{self as session_log, LineStamper, LogFormat, SessionLog};
use wharfterm_core::tmux;
use wharfterm_core::zmodem::{Detector, Start};
use wharfterm_core::{CloseReason, Event, Input, Session};
use wharfterm_term::{ClipboardRead, DEFAULT_SCROLLBACK, TermEvent, Terminal};

use crate::file_transfer::{self, Job};

/// What the session reported besides screen content.
#[derive(Default)]
struct Status {
    /// Stamps each line of output with its time, while turned on.
    stamps: Option<LineStamper>,
    /// Shows output as a hex dump instead of running it, while turned on.
    hex: bool,
    title: Option<String>,
    /// From OSC 7.
    working_dir: Option<String>,
    bells: u64,
    closed: Option<CloseReason>,
    /// Why the last log stopped by itself (it could not be written).
    log_error: Option<String>,
    /// A far-side `sz` or `rz` announced itself, not taken yet.
    zmodem: Option<Start>,
    /// Notify rules (by index) whose text arrived, not taken yet.
    alerts: Vec<usize>,
    /// The last text the program put on the clipboard (OSC 52), not taken
    /// yet; `true` for the primary selection.
    copied: Option<(bool, String)>,
    /// The program asked for the clipboard (OSC 52 read), not answered yet.
    clipboard_read: Option<ClipboardRead>,
    /// What the screen would answer to the program is not sent.
    quiet: bool,
    /// tmux's control mode runs in this session.
    tmux: Option<tmux::Control>,
}

/// Looks for tmux's control mode in a session's output, and has it read
/// while it runs.
#[derive(Default)]
struct Tmux {
    /// How much of [`tmux::START`] the output ended with.
    matched: usize,
    client: Option<(tmux::Client, tmux::Control)>,
    /// The screen says that tmux is in the tabs.
    told: bool,
}

/// What the screen of the pane that carries tmux says.
const TMUX_NOTE: &str = "tmux's windows are open as tabs. Press Esc here to detach.";

impl Tmux {
    /// Take tmux's part out of `data`; what is left is for the screen.
    async fn take(
        &mut self,
        data: Vec<u8>,
        shared: &Shared,
        input: &UnboundedSender<Input>,
    ) -> Vec<u8> {
        let (mut shown, mut rest) = (Vec::new(), data);
        loop {
            if let Some((client, control)) = &mut self.client {
                let after = match control.given_up() {
                    true => {
                        client.end().await;
                        Some(rest)
                    }
                    false => client.feed(&rest).await,
                };
                if !self.told && control.ready() {
                    self.told = true;
                    shown.extend(format!("\r\n\x1b[0;7m {TMUX_NOTE} \x1b[0m\r\n").bytes());
                }
                let Some(after) = after else { return shown };
                rest = after;
                self.client = None;
                shared.status().tmux = None;
                continue;
            }
            let before = self.matched;
            let Some(end) = self.find(&rest) else {
                shown.extend(rest);
                return shown;
            };
            if before > 0 && end < tmux::START.len() {
                // The screen has the first part of it: end that there.
                shown.extend(b"\x1b\\");
            } else {
                shown.extend(&rest[..end - tmux::START.len()]);
            }
            rest.drain(..end);
            let (client, control) = tmux::Client::new(input.clone());
            shared.status().tmux = Some(control.clone());
            self.client = Some((client, control));
            self.told = false;
        }
    }

    /// Where in `data` tmux's start ends.
    fn find(&mut self, data: &[u8]) -> Option<usize> {
        for (at, byte) in data.iter().enumerate() {
            if *byte != tmux::START[self.matched] {
                self.matched = 0;
            }
            if *byte == tmux::START[self.matched] {
                self.matched += 1;
            }
            if self.matched == tmux::START.len() {
                self.matched = 0;
                return Some(at + 1);
            }
        }
        None
    }

    /// The session is over, and tmux's control mode with it.
    async fn end(&mut self, shared: &Shared) {
        if let Some((mut client, _)) = self.client.take() {
            client.end().await;
        }
        shared.status().tmux = None;
    }
}

/// A log being written: output goes to its writer thread.
struct Log {
    path: PathBuf,
    to_writer: Sender<(Vec<u8>, SystemTime)>,
}

/// A file transfer that has the session's bytes for now.
struct Transfer {
    /// Received data goes here instead of to the screen.
    feed: mpsc::Sender<Vec<u8>>,
    /// How far it got, for a status line.
    line: String,
    task: AbortHandle,
}

/// Login automation run on a pane's output (a profile's expect rules).
pub struct Expect {
    pub script: Script,
    /// Where an `Answer::Password` comes from: the store and the profile's name. `None`: the
    /// step is skipped with a note.
    pub password: Option<(Arc<dyn SecretStore>, String)>,
    /// When the session started or the last step was answered.
    waiting_since: std::time::Instant,
}

/// How long a login step waits for its text. A step that was not needed
/// (the server asked for no password) must not answer the same words much
/// later, in the output of some command.
const LOGIN_STEP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

impl Expect {
    pub fn new(script: Script, password: Option<(Arc<dyn SecretStore>, String)>) -> Expect {
        Expect { script, password, waiting_since: std::time::Instant::now() }
    }

    /// Look at session output; send the answers due to `input`.
    async fn feed(&mut self, data: &[u8], shared: &Shared, input: &UnboundedSender<Input>) {
        if self.waiting_since.elapsed() > LOGIN_STEP_WAIT {
            self.script.stop();
            shared.note("The login steps left were not asked for in time, and are off");
            return;
        }
        let answers = self.script.feed(data);
        if !answers.is_empty() {
            self.waiting_since = std::time::Instant::now();
        }
        for answer in answers {
            let bytes = match answer {
                Answer::Bytes(bytes) => bytes,
                Answer::Password => match self.saved_password().await {
                    Ok(Some(secret)) => format!("{}\r", secret.expose()).into_bytes(),
                    Ok(None) => {
                        shared.note("No saved password for this login step: type it");
                        continue;
                    }
                    Err(e) => {
                        shared.note(&format!("Cannot read the saved password: {e}"));
                        continue;
                    }
                },
            };
            let _ = input.send(Input::Data(bytes));
        }
    }

    async fn saved_password(&self) -> Result<Option<Secret>, String> {
        let Some((store, name)) = self.password.clone() else { return Ok(None) };
        // The store may block (D-Bus, an unlock dialog): keep it off the async threads.
        let get = move || store.get(&name, SecretKind::Password);
        match tokio::task::spawn_blocking(get).await {
            Ok(result) => result.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[derive(Clone)]
struct Shared {
    screen: Arc<Mutex<Terminal>>,
    status: Arc<Mutex<Status>>,
    log: Arc<Mutex<Option<Log>>>,
    transfer: Arc<Mutex<Option<Transfer>>>,
    expect: Arc<Mutex<Option<Expect>>>,
    watch: Arc<Mutex<Watch>>,
    /// Counts the sessions shown so far: a session replaced by a restart
    /// stops showing anything (its last words may come after the new one).
    generation: Arc<AtomicU64>,
}

impl Shared {
    fn watch(&self) -> MutexGuard<'_, Watch> {
        self.watch.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn expect(&self) -> MutexGuard<'_, Option<Expect>> {
        self.expect.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn screen(&self) -> MutexGuard<'_, Terminal> {
        // A poisoned lock only means a thread panicked while drawing or feeding.
        self.screen.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn log(&self) -> MutexGuard<'_, Option<Log>> {
        self.log.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn transfer(&self) -> MutexGuard<'_, Option<Transfer>> {
        self.transfer.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Write a line of the window's own on the screen, on a line of its own.
    fn note(&self, text: &str) {
        let mut screen = self.screen();
        screen.scroll_to_bottom();
        screen.feed(format!("\r\n\x1b[0;7m {text} \x1b[0m\r\n").as_bytes());
        // Plain text asks nothing of the session.
        drop(screen.take_events());
    }

    /// Hand session output to the log, if one is being written. A log
    /// whose writer gave up is forgotten.
    fn to_log(&self, data: &[u8]) {
        let mut log = self.log();
        let gone = match log.as_ref() {
            Some(open) => open.to_writer.send((data.to_vec(), SystemTime::now())).is_err(),
            None => false,
        };
        if gone {
            *log = None;
        }
    }
}

/// Reads the working directory a pane's shell last announced (OSC 7).
#[derive(Clone)]
pub struct WorkingDir(Arc<Mutex<Status>>);

impl WorkingDir {
    /// The directory from OSC 7; a shell that never sent one is guessed
    /// from its title (see [`dir_from_title`]).
    pub fn get(&self) -> Option<String> {
        let status = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match &status.working_dir {
            Some(dir) => Some(dir.clone()),
            None => status.title.as_deref().and_then(dir_from_title),
        }
    }
}

/// The directory in a title such as bash and zsh set by default:
/// `user@host: dir` or `user@host:dir`, `dir` absolute or under `~`. A path
/// under `~` comes back relative (`~` is `.`), as SFTP resolves those from
/// the home directory.
pub fn dir_from_title(title: &str) -> Option<String> {
    let (who, dir) = title.split_once(':')?;
    if !who.contains('@') || who.contains(char::is_whitespace) {
        return None;
    }
    let dir = dir.trim();
    if dir.starts_with('/') {
        return Some(dir.to_owned());
    }
    match dir.strip_prefix('~')? {
        "" | "/" => Some(".".to_owned()),
        rest => Some(rest.strip_prefix('/')?.to_owned()),
    }
}

pub struct Pane {
    shared: Shared,
    /// To the session. Unbounded, so the UI thread never waits to type.
    input: UnboundedSender<Input>,
    /// Straight to the session, for a transfer that borrows it.
    to_session: mpsc::Sender<Input>,
    /// What Enter (CR) in typed and pasted input is sent as.
    line_ending: LineEnding,
}

impl Pane {
    /// Show `session` on a screen of `cols` x `rows`, working on `runtime`.
    /// `wake` is called, from a runtime thread, whenever there is something
    /// new to draw. `expect` answers the session's output from its first byte.
    pub fn start(
        session: Session,
        (cols, rows): (u16, u16),
        runtime: &Handle,
        wake: impl Fn() + Send + 'static,
        expect: Option<Expect>,
    ) -> Pane {
        let shared = Shared {
            screen: Arc::new(Mutex::new(Terminal::new(cols, rows, DEFAULT_SCROLLBACK))),
            status: Arc::default(),
            log: Arc::default(),
            transfer: Arc::default(),
            expect: Arc::new(Mutex::new(expect)),
            watch: Arc::new(Mutex::new(Watch::new(&[]))),
            generation: Arc::default(),
        };
        let to_session = session.input();
        let input = attach(&shared, session, runtime, wake);
        Pane { shared, input, to_session, line_ending: LineEnding::Cr }
    }

    /// Show `session` from now on, in place of the one that ended
    /// (reconnecting): screen and scrollback stay, the new session is told
    /// the screen's size. `expect` runs from the start again.
    pub fn restart(
        &mut self,
        session: Session,
        runtime: &Handle,
        wake: impl Fn() + Send + 'static,
        expect: Option<Expect>,
    ) {
        self.close();
        self.cancel_transfer();
        self.shared.generation.fetch_add(1, Ordering::SeqCst);
        self.shared.status().closed = None;
        self.shared.status().tmux = None;
        *self.shared.expect() = expect;
        self.to_session = session.input();
        self.input = attach(&self.shared, session, runtime, wake);
        let (cols, rows) = self.shared.screen().size();
        let _ = self.input.send(Input::Resize { cols, rows });
    }

    /// Write a line of the window's own (not the session's) on the screen,
    /// on a line of its own.
    pub fn note(&self, text: &str) {
        self.shared.note(text);
    }

    /// Look at the screen (to draw it). Keep `look` short: output of the
    /// session waits meanwhile.
    pub fn with_screen<T>(&self, look: impl FnOnce(&Terminal) -> T) -> T {
        look(&self.shared.screen())
    }

    /// Change the screen without the session (selection).
    pub fn with_screen_mut<T>(&self, change: impl FnOnce(&mut Terminal) -> T) -> T {
        change(&mut self.shared.screen())
    }

    /// Start or stop putting the time before each line of output.
    pub fn set_timestamps(&self, on: bool) {
        let mut status = self.shared.status();
        if on != status.stamps.is_some() {
            status.stamps = on.then(LineStamper::default);
        }
    }

    pub fn timestamps(&self) -> bool {
        self.shared.status().stamps.is_some()
    }

    /// Show output as a hex dump (instead of running it) or normally again.
    pub fn set_hex(&self, on: bool) {
        self.shared.status().hex = on;
    }

    pub fn hex(&self) -> bool {
        self.shared.status().hex
    }

    /// Send Enter in typed and pasted input as `ending` from now on.
    pub fn set_line_ending(&mut self, ending: LineEnding) {
        self.line_ending = ending;
    }

    /// Send typed or pasted bytes to the session, Enter as the pane's line
    /// ending. Typing shows the live screen again.
    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        if self.shared.transfer().is_some() {
            // Typing would land in the middle of the transfer's blocks.
            return;
        }
        let bytes = bytes.into();
        if let Some(control) = self.tmux() {
            // tmux would take typing for commands.
            if matches!(bytes[..], [0x1b] | [0x03] | [0x04]) {
                control.detach();
            }
            return;
        }
        self.shared.screen().scroll_to_bottom();
        let _ = self.input.send(Input::Data(self.line_ending.apply(bytes)));
    }

    /// tmux's control mode, while it runs in this session.
    pub fn tmux(&self) -> Option<tmux::Control> {
        self.shared.status().tmux.clone()
    }

    /// Do not answer the program's questions to the terminal: something
    /// between here and there does.
    pub fn keep_quiet(&self) {
        self.shared.status().quiet = true;
    }

    /// Send a break (serial lines, Telnet); other sessions ignore it.
    pub fn send_break(&self) {
        if self.shared.transfer().is_none() {
            let _ = self.input.send(Input::Break);
        }
    }

    /// Change the size of the screen and tell the session.
    pub fn resize(&self, cols: u16, rows: u16) {
        let mut screen = self.shared.screen();
        if screen.size() != (cols.max(1), rows.max(1)) {
            screen.resize(cols, rows);
            let (cols, rows) = screen.size();
            let _ = self.input.send(Input::Resize { cols, rows });
        }
    }

    /// Scroll the view: positive goes back into the history.
    pub fn scroll(&self, lines: i32) {
        self.shared.screen().scroll(lines);
    }

    /// The title the program set, if any.
    pub fn title(&self) -> Option<String> {
        self.shared.status().title.clone()
    }

    /// Where to read the working directory the shell announces, from
    /// anywhere and for as long as wanted (it survives reconnects).
    pub fn working_dir(&self) -> WorkingDir {
        WorkingDir(self.shared.status.clone())
    }

    /// How many times the bell rang so far.
    #[cfg_attr(not(test), expect(dead_code, reason = "the window does not ring yet"))]
    pub fn bells(&self) -> u64 {
        self.shared.status().bells
    }

    /// Why the session ended; `None` while it is open.
    pub fn closed(&self) -> Option<CloseReason> {
        self.shared.status().closed.clone()
    }

    /// End the session.
    pub fn close(&self) {
        let _ = self.input.send(Input::Close);
    }

    /// Write the session's output from now on to the file `path` (created
    /// with its directory, or appended to), in `format`, replacing any log
    /// already being written. The file is opened and written by a thread of
    /// its own; if that fails, [`Pane::take_log_error`] says why and `wake` is
    /// called.
    pub fn start_log(
        &self,
        path: PathBuf,
        format: LogFormat,
        wake: impl FnOnce() + Send + 'static,
    ) {
        let (to_writer, from_pane) = std::sync::mpsc::channel();
        let status = self.shared.status.clone();
        let file = path.clone();
        // Cleared before the writer starts: one that fails at once (the file
        // cannot be opened) must not have its error wiped by this.
        self.shared.status().log_error = None;
        std::thread::spawn(move || {
            if let Err(e) = write_log(&file, format, from_pane) {
                let mut status = status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                status.log_error = Some(format!("{}: {e}", file.display()));
                drop(status);
                wake();
            }
        });
        *self.shared.log() = Some(Log { path, to_writer });
    }

    /// Stop writing the log; what was received so far is still written.
    pub fn stop_log(&self) {
        *self.shared.log() = None;
    }

    /// The file the session is being logged to, if any.
    pub fn log_path(&self) -> Option<PathBuf> {
        self.shared.log().as_ref().map(|log| log.path.clone())
    }

    /// Why the last log stopped by itself, if it did and was not asked yet.
    pub fn take_log_error(&self) -> Option<String> {
        self.shared.status().log_error.take()
    }

    /// Hand the session's bytes to `job` until it ends: received data goes
    /// to the transfer instead of the screen, and typing is ignored. The
    /// outcome is written on the screen; `wake` is called as it goes. Does
    /// nothing if a transfer is running already.
    pub fn start_transfer(
        &self,
        job: Job,
        runtime: &Handle,
        wake: impl Fn() + Send + Sync + 'static,
    ) {
        let mut transfer = self.shared.transfer();
        if transfer.is_some() {
            return;
        }
        let line = job.waiting();
        let entered = runtime.enter();
        let Borrowed { mut stream, feed } = session::borrow(self.to_session.clone());
        let shared = self.shared.clone();
        let task = runtime.spawn(async move {
            let progress = |line| {
                if let Some(transfer) = shared.transfer().as_mut() {
                    transfer.line = line;
                }
                wake();
            };
            let outcome = file_transfer::run(&job, &mut stream, progress).await;
            *shared.transfer() = None;
            shared.note(&outcome.unwrap_or_else(|why| format!("Transfer failed: {why}")));
            wake();
        });
        drop(entered);
        *transfer = Some(Transfer { feed, line, task: task.abort_handle() });
    }

    /// The ZMODEM program the far side started (`sz` or `rz`), once: the
    /// owner decides whether to receive by itself or offer a send.
    /// Watch the output for the texts of these rules' `notify` ones (from now on).
    pub fn watch(&self, rules: &[Highlight]) {
        *self.shared.watch() = Watch::new(rules);
    }

    /// The notify rules (by index) whose text arrived since the last call.
    pub fn take_alerts(&self) -> Vec<usize> {
        std::mem::take(&mut self.shared.status().alerts)
    }

    /// Text the program asked to put on the clipboard (OSC 52) since the
    /// last call, the latest only; `true` for the primary selection.
    pub fn take_copied(&self) -> Option<(bool, String)> {
        self.shared.status().copied.take()
    }

    /// Let the program ask for the clipboard (OSC 52 read); off at the start.
    pub fn set_clipboard_read(&self, on: bool) {
        self.with_screen_mut(|screen| screen.set_clipboard_read(on));
    }

    /// The program's latest request for the clipboard, not answered yet:
    /// send `reply(text)` to give it, or drop it to refuse.
    pub fn take_clipboard_read(&self) -> Option<ClipboardRead> {
        self.shared.status().clipboard_read.take()
    }

    pub fn take_zmodem_start(&self) -> Option<Start> {
        self.shared.status().zmodem.take()
    }

    /// The running transfer's status line, if one is running.
    pub fn transfer_line(&self) -> Option<String> {
        self.shared.transfer().as_ref().map(|transfer| transfer.line.clone())
    }

    /// Stop the running transfer, if any, and tell the other side (two CAN).
    pub fn cancel_transfer(&self) {
        if let Some(transfer) = self.shared.transfer().take() {
            transfer.task.abort();
            let _ = self.input.send(Input::Data(vec![0x18, 0x18]));
            self.shared.note("Transfer cancelled");
        }
    }
}

/// The log writer thread: write what the pane sends to `path` until the
/// pane stops sending.
fn write_log(
    path: &Path,
    format: LogFormat,
    from_pane: Receiver<(Vec<u8>, SystemTime)>,
) -> std::io::Result<()> {
    // What was on the screen is the person's own: passwords shown by
    // mistake, configuration, data.
    if let Some(dir) = path.parent() {
        wharfterm_core::private::create_dir_all(dir)?;
    }
    let file: File = wharfterm_core::private::append(path)?;
    let mut log = SessionLog::new(BufWriter::new(file), format);
    while let Ok((data, time)) = from_pane.recv() {
        log.write(&data, time)?;
        // Write out whatever came meanwhile, then push it to the file.
        while let Ok((data, time)) = from_pane.try_recv() {
            log.write(&data, time)?;
        }
        log.flush()?;
    }
    log.flush()
}

/// Run `session` on `shared`'s screen: returns the way to its input.
fn attach(
    shared: &Shared,
    session: Session,
    runtime: &Handle,
    wake: impl Fn() + Send + 'static,
) -> UnboundedSender<Input> {
    let (input, mut queued) = mpsc::unbounded_channel();
    // Input is delivered by a task of its own: a session that is slow to
    // take input must not stop its output from being read.
    let to_session = session.input();
    runtime.spawn(async move {
        while let Some(input) = queued.recv().await {
            if to_session.send(input).await.is_err() {
                break;
            }
        }
    });
    // Read now: the task may first run after a restart has already counted.
    let generation = shared.generation.load(Ordering::SeqCst);
    runtime.spawn(show(session, shared.clone(), generation, input.clone(), wake));
    input
}

/// Feed the session's output to the screen until the session closes, or
/// until a restart replaces it (the pane's generation moves past `generation`).
async fn show(
    mut session: Session,
    shared: Shared,
    generation: u64,
    input: UnboundedSender<Input>,
    wake: impl Fn() + Send + 'static,
) {
    let mut detector = Detector::new();
    let mut tmux = Tmux::default();
    while let Some(event) = session.next_event().await {
        if shared.generation.load(Ordering::SeqCst) != generation {
            // Replaced by a restart: this session is no longer shown.
            break;
        }
        match event {
            Event::Data(data) => {
                let feed = shared.transfer().as_ref().map(|transfer| transfer.feed.clone());
                if let Some(feed) = feed {
                    // A transfer that just ended drops the data: it was
                    // the tail of the transfer, not something to show.
                    let _ = feed.send(data).await;
                    continue;
                }
                let data = tmux.take(data, &shared, &input).await;
                if data.is_empty() {
                    wake();
                    continue;
                }
                shared.to_log(&data);
                if let Some(start) = detector.feed(&data) {
                    shared.status().zmodem = Some(start);
                }
                let alerts = shared.watch().feed(&data);
                if !alerts.is_empty() {
                    shared.status().alerts.extend(alerts);
                }
                let shown = {
                    let mut status = shared.status();
                    match (status.hex, status.stamps.as_mut()) {
                        (true, _) => Some(session_log::hex_dump(&data)),
                        (false, Some(stamps)) => Some(stamps.stamp(&data, SystemTime::now())),
                        (false, None) => None,
                    }
                };
                let events = {
                    let mut screen = shared.screen();
                    screen.feed(shown.as_deref().unwrap_or(&data));
                    screen.take_events()
                };
                for event in events {
                    match event {
                        TermEvent::Reply(bytes) => {
                            if !shared.status().quiet {
                                let _ = input.send(Input::Data(bytes));
                            }
                        }
                        TermEvent::Title(title) => shared.status().title = title,
                        TermEvent::Bell => shared.status().bells += 1,
                        TermEvent::WorkingDir(dir) => shared.status().working_dir = Some(dir),
                        TermEvent::Clipboard { primary, text } => {
                            shared.status().copied = Some((primary, text));
                        }
                        TermEvent::ClipboardRead(read) => {
                            shared.status().clipboard_read = Some(read);
                        }
                    }
                }
                // Taken out while it answers: the password lookup awaits.
                let expect = shared.expect().take();
                if let Some(mut expect) = expect {
                    expect.feed(&data, &shared, &input).await;
                    let mut slot = shared.expect();
                    // A restart meanwhile has put in its own script.
                    if !expect.script.is_done() && slot.is_none() {
                        *slot = Some(expect);
                    }
                }
            }
            Event::Closed(reason) => {
                tmux.end(&shared).await;
                shared.status().closed = Some(reason);
            }
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::*;

    /// A pane over an in-memory stream; the test plays the remote program.
    fn pane() -> (Pane, DuplexStream, UnboundedReceiver<()>) {
        pane_expecting(None)
    }

    fn pane_expecting(expect: Option<Expect>) -> (Pane, DuplexStream, UnboundedReceiver<()>) {
        pane_sized((20, 4), expect)
    }

    fn pane_sized(
        size: (u16, u16),
        expect: Option<Expect>,
    ) -> (Pane, DuplexStream, UnboundedReceiver<()>) {
        let (near, far) = tokio::io::duplex(4096);
        let (woken, wakes) = mpsc::unbounded_channel();
        let wake = move || {
            let _ = woken.send(());
        };
        let session = Session::from_stream(near);
        let pane = Pane::start(session, size, &Handle::current(), wake, expect);
        (pane, far, wakes)
    }

    fn login_script() -> Script {
        let step = |on: &str, send| wharfterm_core::expect::Step { on: on.into(), send };
        Script::new(vec![
            step("login: ", Answer::Bytes(b"ada\r".to_vec())),
            step("Password: ", Answer::Password),
            step("$ ", Answer::Bytes(b"id\r".to_vec())),
        ])
    }

    #[tokio::test]
    async fn tmux_control_mode_stays_off_the_screen() {
        let (pane, mut far, mut wakes) = pane_sized((70, 9), None);
        far.write_all(b"$ tmux\r\n\x1bP10").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("tmux")).await;
        assert!(pane.tmux().is_none());
        far.write_all(b"00p%begin 1 2 0\r\n%end 1 2 0\r\n%session-changed $0 m\r\n").await.unwrap();
        assert!(read(&mut far, 12).await.starts_with(b"list-windows"));
        far.write_all(b"%begin 1 3 1\r\n%end 1 3 1\r\n").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("Esc here")).await;
        // Typing here is not for tmux; Esc leaves it.
        pane.send(*b"kill-server\r");
        pane.send(*b"\x1b");
        let mut seen = Vec::new();
        while !seen.ends_with(b"detach-client\n") {
            seen.extend(read(&mut far, 1).await);
        }
        assert!(!String::from_utf8(seen).unwrap().contains("kill-server"));
        far.write_all(b"%exit\r\n\x1b\\[detached]\r\n").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("[detached]")).await;
        assert!(pane.tmux().is_none());
        assert!(!pane.with_screen(|screen| screen.text()).contains("%exit"));
    }

    #[tokio::test]
    async fn expect_answers_with_text_and_the_saved_password() {
        let store = wharfterm_core::secrets::MemoryStore::new();
        store.set("router", SecretKind::Password, Secret::new("s3")).unwrap();
        let store: Arc<dyn SecretStore> = Arc::new(store);
        let password = Some((store, "router".to_owned()));
        let (_pane, mut far, _wakes) = pane_expecting(Some(Expect::new(login_script(), password)));
        far.write_all(b"router login: ").await.unwrap();
        assert_eq!(read(&mut far, 4).await, b"ada\r");
        far.write_all(b"\r\nPass").await.unwrap();
        far.write_all(b"word: ").await.unwrap();
        assert_eq!(read(&mut far, 3).await, b"s3\r");
        far.write_all(b"\r\nrouter$ ").await.unwrap();
        assert_eq!(read(&mut far, 3).await, b"id\r");
    }

    #[tokio::test]
    async fn notify_texts_become_alerts() {
        let (pane, mut far, mut wakes) = pane();
        let rule = |text: &str, notify| Highlight {
            text: text.into(),
            ignore_case: false,
            color: None,
            notify,
        };
        pane.watch(&[rule("quiet", false), rule("DONE", true)]);
        far.write_all(b"quiet build DO").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("DO")).await;
        assert!(pane.take_alerts().is_empty());
        far.write_all(b"NE").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("DONE")).await;
        assert_eq!(pane.take_alerts(), [1]);
        assert!(pane.take_alerts().is_empty());
    }

    #[tokio::test]
    async fn expect_skips_a_password_it_does_not_have() {
        let expect = Expect::new(login_script(), None);
        let (pane, mut far, _wakes) = pane_expecting(Some(expect));
        far.write_all(b"login: ").await.unwrap();
        assert_eq!(read(&mut far, 4).await, b"ada\r");
        far.write_all(b"Password: ").await.unwrap();
        // Typed by hand instead; the next step still runs, and nothing else was sent.
        pane.send(b"typed\r".to_vec());
        assert_eq!(read(&mut far, 6).await, b"typed\r");
        far.write_all(b"$ ").await.unwrap();
        assert_eq!(read(&mut far, 3).await, b"id\r");
    }

    /// Wait, wake-up by wake-up, until `done` holds.
    async fn until(wakes: &mut UnboundedReceiver<()>, done: impl Fn() -> bool) {
        let waiting = async {
            while !done() {
                wakes.recv().await.expect("the pane stopped before the condition held");
            }
        };
        tokio::time::timeout(Duration::from_secs(10), waiting).await.expect("timed out");
    }

    async fn read(far: &mut DuplexStream, len: usize) -> Vec<u8> {
        let mut buf = vec![0; len];
        let reading = far.read_exact(&mut buf);
        tokio::time::timeout(Duration::from_secs(10), reading).await.expect("timed out").unwrap();
        buf
    }

    #[test]
    fn directories_in_titles() {
        let dir = |title| dir_from_title(title);
        assert_eq!(dir("ada@box: /etc/ssh").as_deref(), Some("/etc/ssh"));
        assert_eq!(dir("ada@box:/my dir").as_deref(), Some("/my dir"));
        assert_eq!(dir("ada@box: ~").as_deref(), Some("."));
        assert_eq!(dir("ada@box:~/src/wharfterm").as_deref(), Some("src/wharfterm"));
        assert_eq!(dir("ada@box: ~bob/x"), None);
        assert_eq!(dir("vim notes.txt"), None);
        assert_eq!(dir("make: build"), None);
        assert_eq!(dir("mail ada@box: /x"), None);
        assert_eq!(dir("ada@box: htop"), None);
    }

    #[tokio::test]
    async fn the_title_stands_in_for_osc_7() {
        let (pane, mut far, mut wakes) = pane();
        far.write_all(b"\x1b]0;ada@box: ~/src\x07").await.unwrap();
        until(&mut wakes, || pane.title().is_some()).await;
        assert_eq!(pane.working_dir().get().as_deref(), Some("src"));
        far.write_all(b"\x1b]7;file://box/home/ada/src\x07\x1b]0;ada@box: /tmp\x07").await.unwrap();
        let osc7 = Some("/home/ada/src");
        until(&mut wakes, || pane.working_dir().get().as_deref() == osc7).await;
        // Once the shell sent OSC 7, the title no longer counts.
        assert_eq!(pane.title().as_deref(), Some("ada@box: /tmp"));
    }

    #[tokio::test]
    async fn a_program_copies_to_the_clipboard() {
        let (pane, mut far, mut wakes) = pane();
        // tmux's OSC 52 for "one", then "two": the latest is kept.
        far.write_all(b"\x1b]52;c;b25l\x07\x1b]52;c;dHdv\x07\x07").await.unwrap();
        until(&mut wakes, || pane.bells() == 1).await;
        assert_eq!(pane.take_copied(), Some((false, "two".to_owned())));
        assert_eq!(pane.take_copied(), None);
        // Reading: refused (no request) until switched on, then answered.
        far.write_all(b"\x1b]52;c;?\x07\x07").await.unwrap();
        until(&mut wakes, || pane.bells() == 2).await;
        assert!(pane.take_clipboard_read().is_none());
        pane.set_clipboard_read(true);
        far.write_all(b"\x1b]52;c;?\x07\x07").await.unwrap();
        until(&mut wakes, || pane.bells() == 3).await;
        let read = pane.take_clipboard_read().expect("a read request");
        pane.send(read.reply("hi"));
        assert_eq!(read_reply(&mut far).await, b"\x1b]52;c;aGk=\x07");
    }

    /// Bytes the pane sent, read until they stop for a moment.
    async fn read_reply(far: &mut DuplexStream) -> Vec<u8> {
        let mut got = vec![0; 64];
        let wait = std::time::Duration::from_secs(5);
        let n = tokio::time::timeout(wait, far.read(&mut got)).await.unwrap().unwrap();
        got.truncate(n);
        got
    }

    #[tokio::test]
    async fn lines_get_their_time_while_stamping_is_on() {
        let (pane, mut far, mut wakes) = pane_sized((40, 4), None);
        assert!(!pane.timestamps());
        pane.set_timestamps(true);
        assert!(pane.timestamps());
        far.write_all(b"up\r\n").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text().contains("up"))).await;
        pane.set_timestamps(false);
        far.write_all(b"plain").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text().contains("plain"))).await;
        let text = pane.with_screen(|screen| screen.text());
        let lines: Vec<&str> = text.lines().collect();
        // `[hh:mm:ss.mmmZ] up`, then the unstamped line.
        assert!(lines[0].starts_with('[') && lines[0].ends_with("Z] up"), "{text}");
        assert_eq!(lines[1], "plain");
    }

    #[tokio::test]
    async fn hex_view_dumps_output_instead_of_running_it() {
        let (pane, mut far, mut wakes) = pane_sized((80, 4), None);
        pane.set_hex(true);
        assert!(pane.hex());
        far.write_all(b"A\x1b[2J").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text().contains('|'))).await;
        let text = pane.with_screen(|screen| screen.text());
        assert!(text.starts_with("41 1b 5b 32 4a") && text.contains("|A.[2J|"), "{text}");
        pane.set_hex(false);
        assert!(!pane.hex());
    }

    #[tokio::test]
    async fn enter_is_sent_as_the_line_ending() {
        let (mut pane, mut far, _wakes) = pane();
        pane.send(b"a\r".to_vec());
        assert_eq!(read(&mut far, 2).await, b"a\r");
        pane.set_line_ending(LineEnding::Crlf);
        pane.send(b"b\r".to_vec());
        assert_eq!(read(&mut far, 3).await, b"b\r\n");
    }

    #[tokio::test]
    async fn output_reaches_the_screen_and_queries_are_answered() {
        let (pane, mut far, mut wakes) = pane();
        assert_eq!((pane.title(), pane.bells(), pane.closed()), (None, 0, None));

        far.write_all(b"hello\r\n\x1b]0;remote\x07\x1b]7;file://h/srv\x07\x07\x1b[6n")
            .await
            .unwrap();
        until(&mut wakes, || pane.bells() == 1 && pane.working_dir().get().is_some()).await;
        assert_eq!(pane.with_screen(|screen| screen.text()), "hello");
        assert_eq!(pane.title().as_deref(), Some("remote"));
        assert_eq!(pane.working_dir().get().as_deref(), Some("/srv"));
        // The cursor position report goes back to the program by itself.
        assert_eq!(read(&mut far, 6).await, b"\x1b[2;1R");
    }

    /// An XMODEM send borrows the session: the receiver's answers never
    /// reach the screen, and the outcome is written there at the end.
    #[tokio::test]
    async fn a_transfer_borrows_the_session() {
        // Wide enough for a long temporary path (Windows) on one row.
        let (pane, mut far, mut wakes) = pane_sized((200, 4), None);
        let path =
            std::env::temp_dir().join(format!("wharfterm-pane-xmodem-{}", std::process::id()));
        std::fs::write(&path, b"payload").unwrap();
        pane.start_transfer(Job::XmodemSend(path.clone()), &Handle::current(), || {});
        assert_eq!(pane.transfer_line().as_deref(), Some("waiting for the receiver to start"));
        let mut out = Vec::new();
        wharfterm_core::xmodem::receive(&mut far, &mut out, |_| {}).await.unwrap();
        assert_eq!(&out[..7], b"payload");
        let ended = async {
            while pane.transfer_line().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), ended).await.expect("the transfer ended");
        far.write_all(b"back").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text().contains("back"))).await;
        let text = pane.with_screen(|screen| screen.text());
        assert!(text.contains("XMODEM: sent"), "{text}");
        // The path itself may hold a 'C' (a Windows drive letter).
        let rest = text.replace(&path.display().to_string(), "");
        assert!(!rest.contains('C'), "the receiver's 'C' was not shown: {text}");
        let _ = std::fs::remove_file(&path);
    }

    /// A far-side `sz` is seen in the output; receiving then takes its file.
    #[tokio::test]
    async fn a_far_side_sz_is_seen_and_received() {
        let (pane, mut far, mut wakes) = pane();
        let dir =
            std::env::temp_dir().join(format!("wharfterm-pane-zmodem-{}", std::process::id()));
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("z.txt"), b"over zmodem").unwrap();
        let files = vec![from.join("z.txt")];
        let sender = tokio::spawn(async move {
            far.write_all(b"$ sz z.txt\r\n").await.unwrap();
            wharfterm_core::zmodem::send(&mut far, &files, |_, _| {}).await
        });
        let seen = std::cell::Cell::new(None);
        until(&mut wakes, || {
            if let Some(start) = pane.take_zmodem_start() {
                seen.set(Some(start));
            }
            seen.get().is_some()
        })
        .await;
        assert_eq!(seen.get(), Some(Start::Sender));
        pane.start_transfer(Job::ZmodemReceive(to.clone()), &Handle::current(), || {});
        let sent = tokio::time::timeout(Duration::from_secs(30), sender).await.expect("timed out");
        assert_eq!(sent.unwrap().unwrap(), 11);
        assert_eq!(pane.take_zmodem_start(), None);
        let ended = async {
            while pane.transfer_line().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), ended).await.expect("the transfer ended");
        assert_eq!(std::fs::read(to.join("z.txt")).unwrap(), b"over zmodem");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Cancelling tells the other side and gives typing back.
    #[tokio::test]
    async fn a_transfer_can_be_cancelled() {
        let (pane, mut far, _wakes) = pane();
        let job = Job::YmodemReceive(std::env::temp_dir());
        pane.start_transfer(job, &Handle::current(), || {});
        assert_eq!(read(&mut far, 1).await, b"C");
        pane.send("ignored");
        pane.cancel_transfer();
        assert_eq!(read(&mut far, 2).await, [0x18, 0x18]);
        pane.send("x");
        assert_eq!(read(&mut far, 1).await, b"x");
        assert_eq!(pane.transfer_line(), None);
    }

    #[tokio::test]
    async fn typing_resizing_and_scrolling() {
        let (pane, mut far, mut wakes) = pane();
        pane.send("ls\r");
        assert_eq!(read(&mut far, 3).await, b"ls\r");

        far.write_all(b"1\r\n2\r\n3\r\n4\r\n5\r\n6").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.row_text(3) == "6")).await;
        pane.scroll(2);
        assert_eq!(pane.with_screen(|screen| screen.row_text(0)), "1");
        pane.send("x"); // typing returns to the live screen
        assert_eq!(pane.with_screen(|screen| screen.display_offset()), 0);
        assert_eq!(read(&mut far, 1).await, b"x");

        pane.resize(30, 6);
        pane.resize(30, 6);
        assert_eq!(pane.with_screen(|screen| screen.size()), (30, 6));
    }

    #[tokio::test]
    async fn the_end_of_the_session_is_reported() {
        let (pane, far, mut wakes) = pane();
        drop(far);
        until(&mut wakes, || pane.closed().is_some()).await;

        let (pane, mut far, mut wakes) = self::pane();
        pane.close();
        until(&mut wakes, || pane.closed().is_some()).await;
        assert_eq!(far.read(&mut [0; 8]).await.unwrap(), 0, "the stream was closed");
    }

    #[tokio::test]
    async fn a_restarted_pane_keeps_its_screen_and_runs_the_new_session() {
        let (mut pane, mut far, mut wakes) = pane();
        far.write_all(b"before").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("before")).await;
        drop(far);
        until(&mut wakes, || pane.closed().is_some()).await;
        pane.note("Connection lost");

        let (near, mut far) = tokio::io::duplex(4096);
        let (woken, mut wakes) = mpsc::unbounded_channel();
        let wake = move || {
            let _ = woken.send(());
        };
        pane.restart(Session::from_stream(near), &Handle::current(), wake, None);
        assert_eq!(pane.closed(), None);
        far.write_all(b"after").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("after")).await;
        let text = pane.with_screen(|screen| screen.text());
        assert!(text.contains("before") && text.contains("Connection lost"), "{text:?}");
        pane.send("x");
        assert_eq!(read(&mut far, 1).await, b"x");
    }

    /// Reconnecting a session that still looks alive (after the computer
    /// slept): whatever the old one says or does later is not shown.
    #[tokio::test]
    async fn a_replaced_session_is_no_longer_shown() {
        let (mut pane, mut old, _wakes) = pane();
        let (near, mut far) = tokio::io::duplex(4096);
        let (woken, mut wakes) = mpsc::unbounded_channel();
        let wake = move || {
            let _ = woken.send(());
        };
        pane.restart(Session::from_stream(near), &Handle::current(), wake, None);
        let _ = old.write_all(b"stale").await;
        drop(old);
        far.write_all(b"fresh").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("fresh")).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!pane.with_screen(|screen| screen.text()).contains("stale"));
        assert_eq!(pane.closed(), None);
    }

    /// A fresh directory for one test's files.
    fn scratch(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wharfterm-pane-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// Wait until the file at `path` holds `expected`.
    async fn file_holds(path: &Path, expected: &str) {
        for _ in 0..1000 {
            if fs::read_to_string(path).is_ok_and(|text| text == expected) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{} holds {:?}, not {expected:?}", path.display(), fs::read_to_string(path));
    }

    #[tokio::test]
    async fn output_is_logged_while_a_log_is_on() {
        let dir = scratch("log");
        let path = dir.join("logs").join("raw.log");
        let (pane, mut far, mut wakes) = pane();
        far.write_all(b"before ").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("before")).await;

        pane.start_log(path.clone(), LogFormat::Raw, || ());
        assert_eq!(pane.log_path(), Some(path.clone()));
        far.write_all(b"\x1b[1mduring\x1b[0m ").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("during")).await;
        file_holds(&path, "\x1b[1mduring\x1b[0m ").await;

        pane.stop_log();
        assert_eq!(pane.log_path(), None);
        far.write_all(b"after").await.unwrap();
        until(&mut wakes, || pane.with_screen(|screen| screen.text()).contains("after")).await;
        file_holds(&path, "\x1b[1mduring\x1b[0m ").await;
        assert_eq!(pane.take_log_error(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_log_that_cannot_be_written_says_why_and_stops() {
        let dir = scratch("log-error");
        fs::create_dir_all(&dir).unwrap();
        // A directory where the file should be: it cannot be opened.
        let path = dir.join("taken");
        fs::create_dir_all(&path).unwrap();
        let (pane, mut far, mut wakes) = pane();
        let (failed, mut failure) = mpsc::unbounded_channel();
        pane.start_log(path.clone(), LogFormat::Text, move || {
            let _ = failed.send(());
        });
        failure.recv().await.expect("the writer reports its failure");
        let error = pane.take_log_error().expect("the error is kept");
        assert!(error.contains("taken"), "{error}");
        assert_eq!(pane.take_log_error(), None, "an error is told once");
        far.write_all(b"x").await.unwrap();
        until(&mut wakes, || pane.log_path().is_none()).await;
        let _ = fs::remove_dir_all(&dir);
    }
}
