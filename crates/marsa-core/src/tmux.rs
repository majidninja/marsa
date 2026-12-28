//! tmux's control mode (`tmux -CC`): instead of drawing its windows, tmux
//! says what is in them, and takes commands. Each of its panes becomes a
//! [`Session`]; which windows there are and how they are divided is in
//! [`State`], for the window to follow.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc;

use crate::{CloseReason, Event, Input, Session};

/// What `tmux -CC` prints first; control mode ends with [`END`].
pub const START: &[u8] = b"\x1bP1000p";
const END: &[u8] = b"\x1b\\";
/// Lines of a pane's history taken over when attaching.
const HISTORY: u32 = 5000;
/// Keys sent with one command.
const KEYS: usize = 256;
/// The longest line taken: a pane's output comes in pieces far smaller.
const LONGEST: usize = 4 * 1024 * 1024;

/// A pane of a window, in cells from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub pane: u32,
    pub x: u16,
    pub y: u16,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Window {
    pub id: u32,
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    /// The panes shown, in reading order: one alone while it is zoomed.
    pub shown: Vec<Cell>,
    /// Every pane it has.
    pub panes: Vec<u32>,
    pub active_pane: Option<u32>,
}

/// What tmux said last.
#[derive(Debug, Default)]
pub struct State {
    pub session: String,
    /// In tmux's order.
    pub windows: Vec<Window>,
    pub active_window: Option<u32>,
    /// The first list of windows has come.
    pub ready: bool,
    /// Sessions of panes nobody has taken yet.
    pub sessions: HashMap<u32, Session>,
}

/// What the answer to a command is for.
enum Want {
    Nothing,
    Windows,
    /// A pane's cursor and modes; its text comes with the next answer.
    Cursor(u32),
    Text(u32),
}

/// Gives commands to tmux. Usable from anywhere, for as long as wanted.
#[derive(Clone)]
pub struct Control {
    to: mpsc::UnboundedSender<Input>,
    wants: Arc<Mutex<VecDeque<Want>>>,
    state: Arc<Mutex<State>>,
    /// Asked to leave, and asked again when nothing came of it.
    leaving: Arc<Mutex<(bool, bool)>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Control {
    pub fn state(&self) -> MutexGuard<'_, State> {
        locked(&self.state)
    }

    fn ask(&self, command: &str, want: Want) {
        // Held while sending: the answers come in the order of the commands.
        let mut wants = locked(&self.wants);
        if self.to.send(Input::Data(format!("{command}\n").into_bytes())).is_ok() {
            wants.push_back(want);
        }
    }

    fn tell(&self, command: &str) {
        self.ask(command, Want::Nothing);
    }

    /// The first list of windows has come.
    pub fn ready(&self) -> bool {
        self.state().ready
    }

    /// The room for tmux's windows, in cells.
    pub fn resize(&self, cols: u16, rows: u16) {
        // `,` instead of `x` was how tmux before 2.9 wanted it; both work since.
        self.tell(&format!("refresh-client -C {cols},{rows}"));
    }

    pub fn new_window(&self) {
        self.tell("new-window");
    }

    /// Divide pane `pane`, with the new one beside it or below.
    pub fn split(&self, pane: u32, beside: bool) {
        let flag = if beside { "-h" } else { "-v" };
        self.tell(&format!("split-window {flag} -t %{pane}"));
    }

    pub fn select_pane(&self, pane: u32) {
        self.tell(&format!("select-pane -t %{pane}"));
    }

    pub fn select_window(&self, window: u32) {
        self.tell(&format!("select-window -t @{window}"));
    }

    pub fn rename_window(&self, window: u32, name: &str) {
        self.tell(&format!("rename-window -t @{window} -- {}", quoted(name)));
    }

    /// Move a border of pane `pane` by `cells`: `flag` is L, R, U or D.
    pub fn resize_pane(&self, pane: u32, flag: char, cells: u16) {
        self.tell(&format!("resize-pane -{flag} -t %{pane} {cells}"));
    }

    /// End pane `pane` and what runs in it.
    pub fn kill_pane(&self, pane: u32) {
        self.tell(&format!("kill-pane -t %{pane}"));
    }

    /// Leave tmux running on its own. Asked twice, control mode ends here
    /// even without tmux's word.
    pub fn detach(&self) {
        let mut leaving = locked(&self.leaving);
        *leaving = (true, leaving.0);
        drop(leaving);
        self.tell("detach-client");
    }

    /// Whether the end was asked for twice.
    pub fn given_up(&self) -> bool {
        locked(&self.leaving).1
    }

    fn keys(&self, pane: u32, bytes: &[u8]) {
        for chunk in bytes.chunks(KEYS) {
            let hex: Vec<String> = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
            self.tell(&format!("send-keys -t %{pane} -H {}", hex.join(" ")));
        }
    }
}

/// `text` as one word for tmux's command parser, on one line.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\\' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    out + "\""
}

/// A pane's way out, and what it still waits for.
struct PaneOut {
    events: mpsc::Sender<Event>,
    /// What was there before has not come yet: output until then is in it.
    loading: bool,
    /// Its cursor and modes, until its text comes.
    cursor: Vec<u32>,
}

/// Reads control mode from a session's output, which starts right after
/// [`START`].
pub struct Client {
    control: Control,
    line: Vec<u8>,
    /// Inside an answer: its number, whether it is to one of our commands,
    /// and its lines.
    answer: Option<(u64, bool, Vec<Vec<u8>>)>,
    panes: HashMap<u32, PaneOut>,
}

impl Client {
    /// `to`: the input of the session tmux runs in.
    pub fn new(to: mpsc::UnboundedSender<Input>) -> (Client, Control) {
        let control =
            Control { to, wants: Arc::default(), state: Arc::default(), leaving: Arc::default() };
        let client = Client {
            control: control.clone(),
            line: Vec::new(),
            answer: None,
            panes: HashMap::new(),
        };
        (client, control)
    }

    /// Take in output. `Some` once control mode is over, with the output
    /// that came after it. Must be called inside a Tokio runtime.
    pub async fn feed(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        for (at, &byte) in data.iter().enumerate() {
            if byte != b'\n' {
                self.line.push(byte);
                let ended = self.answer.is_none() && self.line == END;
                if ended || self.line.len() > LONGEST {
                    self.end().await;
                    return Some(data[at + 1..].to_vec());
                }
                continue;
            }
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            self.take_line(line).await;
        }
        None
    }

    /// Control mode is over: so are the panes here. tmux may go on.
    pub async fn end(&mut self) {
        for (_, pane) in self.panes.drain() {
            let _ = pane.events.send(Event::Closed(CloseReason::Normal)).await;
        }
        let mut state = self.control.state();
        state.windows.clear();
        state.sessions.clear();
    }

    async fn take_line(&mut self, line: Vec<u8>) {
        if let Some((number, ours, lines)) = &mut self.answer {
            // Only its own end ends an answer: it may hold any text.
            let text = String::from_utf8_lossy(&line);
            let mut words = text.split(' ');
            let end = matches!(words.next(), Some("%end" | "%error"));
            if !end || words.nth(1) != Some(number.to_string().as_str()) {
                lines.push(line);
                return;
            }
            let good = line.starts_with(b"%end");
            let (ours, lines) = (*ours, std::mem::take(lines));
            self.answer = None;
            if ours {
                let want = locked(&self.control.wants).pop_front();
                self.answered(want.unwrap_or(Want::Nothing), good, lines).await;
            }
            return;
        }
        if let Some(rest) = line.strip_prefix(b"%output ") {
            let mut parts = rest.splitn(2, |byte| *byte == b' ');
            let pane = parts.next().and_then(|pane| id(std::str::from_utf8(pane).ok()?, '%'));
            if let (Some(pane), Some(text)) = (pane, parts.next())
                && let Some(out) = self.panes.get(&pane).filter(|out| !out.loading)
            {
                let _ = out.events.send(Event::Data(unescaped(text))).await;
            }
            return;
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        let words: Vec<&str> = text.split(' ').collect();
        match words.as_slice() {
            ["%begin", _, number, flags, ..] => {
                let number = number.parse().unwrap_or_default();
                self.answer = Some((number, *flags == "1", Vec::new()));
            }
            ["%session-changed", _, name @ ..] => {
                self.control.state().session = name.join(" ");
                self.list();
            }
            ["%window-add", _] => self.list(),
            ["%window-close" | "%unlinked-window-close", window] => {
                if let Some(window) = id(window, '@') {
                    self.control.state().windows.retain(|known| known.id != window);
                    self.close_gone().await;
                }
            }
            ["%window-renamed", window, name @ ..] => {
                let mut state = self.control.state();
                if let Some(window) = window_mut(&mut state, window) {
                    window.name = name.join(" ");
                }
            }
            ["%layout-change", window, layout, rest @ ..] => {
                // tmux before 2.2 has no second layout, of what is shown.
                let shown = rest.first().filter(|shown| shown.contains(',')).unwrap_or(layout);
                if let Some(window) = window_mut(&mut self.control.state(), window) {
                    set_layout(window, layout, shown);
                }
                self.open_new();
                self.close_gone().await;
            }
            ["%window-pane-changed", window, pane] => {
                if let Some(window) = window_mut(&mut self.control.state(), window) {
                    window.active_pane = id(pane, '%');
                }
            }
            ["%session-window-changed", _, window] => {
                self.control.state().active_window = id(window, '@');
            }
            _ => {}
        }
    }

    fn list(&self) {
        let format = "#{window_id} #{window_active} #{window_layout} #{window_visible_layout} \
                      #{pane_id} #{window_name}";
        self.control.ask(&format!("list-windows -F \"{format}\""), Want::Windows);
    }

    async fn answered(&mut self, want: Want, good: bool, lines: Vec<Vec<u8>>) {
        match want {
            Want::Nothing => {}
            Want::Windows if good => {
                {
                    let mut state = self.control.state();
                    state.windows.clear();
                    for line in &lines {
                        let line = String::from_utf8_lossy(line);
                        let mut words = line.splitn(6, ' ');
                        let mut next = || words.next().unwrap_or_default();
                        let Some(window) = id(next(), '@') else { continue };
                        let active = next() == "1";
                        let (layout, shown) = (next(), next());
                        let mut found = Window { id: window, ..Window::default() };
                        let shown = if shown.contains(',') { shown } else { layout };
                        set_layout(&mut found, layout, shown);
                        found.active_pane = id(next(), '%');
                        found.name = next().to_owned();
                        if active {
                            state.active_window = Some(window);
                        }
                        state.windows.push(found);
                    }
                    state.ready = true;
                }
                self.open_new();
                self.close_gone().await;
            }
            Want::Windows => {}
            Want::Cursor(pane) => {
                if let Some(out) = self.panes.get_mut(&pane) {
                    let line = lines.first().map(|line| String::from_utf8_lossy(line));
                    let numbers = line.iter().flat_map(|line| line.split(' '));
                    out.cursor = numbers.map(|n| n.parse().unwrap_or(0)).collect();
                }
            }
            Want::Text(pane) => {
                if let Some(out) = self.panes.get_mut(&pane) {
                    out.loading = false;
                    let _ = out.events.send(Event::Data(redrawn(&lines, &out.cursor))).await;
                }
            }
        }
    }

    /// Make sessions for the panes that are new, and ask what is in them.
    fn open_new(&mut self) {
        let mut state = self.control.state();
        let all: Vec<u32> = state.windows.iter().flat_map(|w| w.panes.iter().copied()).collect();
        for pane in all {
            if self.panes.contains_key(&pane) {
                continue;
            }
            let (session, mut backend) = Session::channel();
            state.sessions.insert(pane, session);
            let out = PaneOut { events: backend.events, loading: true, cursor: Vec::new() };
            self.panes.insert(pane, out);
            let control = self.control.clone();
            tokio::spawn(async move {
                // Closing the view is not closing the pane; sizes are tmux's.
                while let Some(input) = backend.input.recv().await {
                    match input {
                        Input::Data(bytes) => control.keys(pane, &bytes),
                        Input::Close => break,
                        _ => {}
                    }
                }
            });
            // Right after each other, so nothing is printed in between.
            let format = "#{cursor_x} #{cursor_y} #{pane_height} #{alternate_on} #{cursor_flag} \
                          #{keypad_cursor_flag} #{mouse_standard_flag} #{mouse_button_flag} \
                          #{mouse_all_flag} #{mouse_sgr_flag}";
            let ask = format!("display-message -p -t %{pane} \"{format}\"");
            self.control.ask(&ask, Want::Cursor(pane));
            let text = format!("capture-pane -p -e -S -{HISTORY} -t %{pane}");
            self.control.ask(&text, Want::Text(pane));
        }
    }

    /// Close the sessions of panes that are in no window any more.
    async fn close_gone(&mut self) {
        let left: HashSet<u32> = {
            let mut state = self.control.state();
            let left = state.windows.iter().flat_map(|w| w.panes.iter().copied()).collect();
            state.sessions.retain(|pane, _| HashSet::contains(&left, pane));
            left
        };
        let gone: Vec<u32> = self.panes.keys().filter(|id| !left.contains(id)).copied().collect();
        for pane in gone {
            if let Some(out) = self.panes.remove(&pane) {
                let _ = out.events.send(Event::Closed(CloseReason::Normal)).await;
            }
        }
    }
}

fn window_mut<'a>(state: &'a mut State, window: &str) -> Option<&'a mut Window> {
    let window = id(window, '@')?;
    state.windows.iter_mut().find(|known| known.id == window)
}

/// `@3`, `%12`: the number after `mark`.
fn id(text: &str, mark: char) -> Option<u32> {
    text.strip_prefix(mark)?.parse().ok()
}

fn set_layout(window: &mut Window, layout: &str, shown: &str) {
    let Some(((cols, rows), all)) = read_layout(layout) else { return };
    let Some((_, shown)) = read_layout(shown) else { return };
    (window.cols, window.rows) = (cols, rows);
    window.panes = all.iter().map(|cell| cell.pane).collect();
    window.shown = shown;
}

/// A layout such as `cc9b,90x25,0,0{45x25,0,0,0,44x25,46,0[...]}`: the
/// window's size and its panes. A part ends with its pane's number or with
/// the parts it is divided into; those are all a division adds.
fn read_layout(layout: &str) -> Option<((u16, u16), Vec<Cell>)> {
    let (_, tree) = layout.split_once(',')?;
    let mut cells = Vec::new();
    let mut size = None;
    // Without the brackets, it is a list of WxH,X,Y and perhaps a number.
    let mut rest = tree;
    while !rest.is_empty() {
        rest = rest.trim_start_matches(['{', '}', '[', ']', ',']);
        if rest.is_empty() {
            break;
        }
        let end = rest.find(['{', '}', '[', ']']).unwrap_or(rest.len());
        let divided = rest[end..].starts_with(['{', '[']);
        let mut numbers = rest[..end].split(',').filter(|part| !part.is_empty()).peekable();
        while let Some(part) = numbers.next() {
            let (cols, rows) = part.split_once('x')?;
            let (cols, rows) = (cols.parse().ok()?, rows.parse().ok()?);
            let (x, y) = (numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?);
            size.get_or_insert((cols, rows));
            // The last one before a bracket is what is divided.
            if numbers.peek().is_none() && divided {
                break;
            }
            let pane = numbers.next()?.parse().ok()?;
            cells.push(Cell { pane, x, y, cols, rows });
        }
        rest = &rest[end..];
    }
    Some((size?, cells))
}

/// `\ooo` back to the bytes it stands for.
fn unescaped(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let octal = text.get(at + 1..at + 4).filter(|_| text[at] == b'\\');
        let octal = octal.filter(|digits| digits.iter().all(|d| (b'0'..=b'7').contains(d)));
        match octal {
            Some(digits) => {
                let value = digits.iter().fold(0u32, |n, d| n * 8 + u32::from(d - b'0'));
                out.push(value as u8);
                at += 4;
            }
            None => {
                out.push(text[at]);
                at += 1;
            }
        }
    }
    out
}

/// Output that makes an empty screen look like a pane: its history and
/// screen in `lines`, its cursor and modes as asked for in `open_new`.
fn redrawn(lines: &[Vec<u8>], cursor: &[u32]) -> Vec<u8> {
    let number = |at: usize| cursor.get(at).copied().unwrap_or(0);
    let (x, y, rows) = (number(0), number(1), number(2) as usize);
    let (history, screen) = lines.split_at(lines.len().saturating_sub(rows));
    let mut out = Vec::new();
    for line in history {
        out.extend(line);
        out.extend(b"\x1b[0m\r\n");
    }
    if number(3) == 1 {
        // A full-screen program: what it covers is not told.
        out.extend(b"\x1b[?1049h\x1b[H");
    }
    for (at, line) in screen.iter().enumerate() {
        if at > 0 {
            out.extend(b"\r\n");
        }
        out.extend(line);
        out.extend(b"\x1b[0m");
    }
    out.extend(format!("\x1b[{};{}H", y + 1, x + 1).bytes());
    if cursor.len() > 4 && number(4) == 0 {
        out.extend(b"\x1b[?25l");
    }
    for (at, mode) in [(5, 1), (6, 1000), (7, 1002), (8, 1003), (9, 1006)] {
        if number(at) == 1 {
            out.extend(format!("\x1b[?{mode}h").bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_are_read() {
        let cell = |pane, x, y, cols, rows| Cell { pane, x, y, cols, rows };
        assert_eq!(read_layout("b69d,90x25,0,0,7"), Some(((90, 25), vec![cell(7, 0, 0, 90, 25)])));
        let nested = "cc9b,90x25,0,0{45x25,0,0,0,44x25,46,0[44x12,46,0,1,44x12,46,13,2]}";
        let cells = vec![cell(0, 0, 0, 45, 25), cell(1, 46, 0, 44, 12), cell(2, 46, 13, 44, 12)];
        assert_eq!(read_layout(nested), Some(((90, 25), cells)));
        let first = "a,9x5,0,0[9x2,0,0{4x2,0,0,3,4x2,5,0,4},9x2,0,3,5]";
        let cells = vec![cell(3, 0, 0, 4, 2), cell(4, 5, 0, 4, 2), cell(5, 0, 3, 9, 2)];
        assert_eq!(read_layout(first), Some(((9, 5), cells)));
        for bad in ["", "abc", "a,9x", "a,9x5,0", "a,9x5,0,0", "a,{[", "a,99999999x1,0,0,1"] {
            assert_eq!(read_layout(bad), None, "{bad}");
        }
    }

    #[test]
    fn text_is_unescaped_and_quoted() {
        assert_eq!(unescaped(br"a\033[0m\134\015\012"), b"a\x1b[0m\\\r\n");
        assert_eq!(unescaped(br"\9 \03"), br"\9 \03");
        assert_eq!(quoted("a \"b\" $HOME \\ ;\n#{x}"), r##""a \"b\" \$HOME \\ ;#{x}""##);
    }

    #[test]
    fn a_pane_is_redrawn_with_its_history_cursor_and_modes() {
        let lines: Vec<Vec<u8>> = ["old", "$ vi", ""].map(|line| line.into()).to_vec();
        let text = |cursor: &[u32]| String::from_utf8(redrawn(&lines, cursor)).unwrap();
        assert_eq!(text(&[4, 0, 2, 0, 1]), "old\x1b[0m\r\n$ vi\x1b[0m\r\n\x1b[0m\x1b[1;5H");
        let full = text(&[0, 1, 2, 1, 0, 1, 0, 0, 1, 1]);
        assert!(full.starts_with("old\x1b[0m\r\n\x1b[?1049h\x1b[H$ vi"), "{full:?}");
        assert!(full.ends_with("\x1b[2;1H\x1b[?25l\x1b[?1h\x1b[?1003h\x1b[?1006h"), "{full:?}");
    }

    /// The commands sent since the last call.
    fn sent(commands: &mut mpsc::UnboundedReceiver<Input>) -> Vec<String> {
        let mut all = Vec::new();
        while let Ok(Input::Data(bytes)) = commands.try_recv() {
            all.push(String::from_utf8(bytes).unwrap());
        }
        all
    }

    #[tokio::test]
    async fn windows_and_panes_come_and_go() {
        let (to, mut commands) = mpsc::unbounded_channel();
        let (mut client, control) = Client::new(to);
        // The answer to `tmux -CC` itself is not to a command of ours.
        let hello =
            b"%begin 1 5 0\r\n%end 1 5 0\r\n%output %0 early\r\n%session-changed $0 my work\r\n";
        assert_eq!(client.feed(hello).await, None);
        assert_eq!(control.state().session, "my work");
        assert!(sent(&mut commands)[0].starts_with("list-windows"));

        let list = b"%begin 1 6 1\n@0 1 b69d,20x5,0,0,0 b69d,20x5,0,0,0 %0 a b\n%end 1 6 1\n";
        client.feed(list).await;
        let asked = sent(&mut commands);
        assert!(asked[0].contains("display-message -p -t %0") && asked[1].contains("-t %0"));
        let mut session = control.state().sessions.remove(&0).unwrap();
        assert_eq!(control.state().windows[0].name, "a b");

        // Its text, which holds what looks like tmux's own words.
        client.feed(b"%output %0 lost\n%begin 1 7 1\n2 0 1 0 1\n%end 1 7 1\n%begin 1 8 1\n").await;
        client.feed(b"%end 1 7 1\n%exit\n$ \n%end 1 8 1\n%output %0 l\\015").await;
        client.feed(b"\\012\n").await;
        let Some(Event::Data(first)) = session.next_event().await else { panic!() };
        let first = String::from_utf8(first).unwrap();
        assert!(first.contains("%exit") && first.ends_with("$ \x1b[0m\x1b[1;3H"), "{first:?}");
        assert_eq!(session.next_event().await, Some(Event::Data(b"l\r\n".to_vec())));

        session.send(&b"\x1bOA"[..]).await;
        let Some(Input::Data(keys)) = commands.recv().await else { panic!() };
        assert_eq!(keys, b"send-keys -t %0 -H 1b 4f 41\n");

        // Divided, then zoomed: both panes are there, one is shown.
        let two = "a,20x5,0,0{9x5,0,0,0,10x5,10,0,1}";
        client.feed(format!("%layout-change @0 {two} {two} *\n").as_bytes()).await;
        assert_eq!(control.state().windows[0].shown.len(), 2);
        client.feed(format!("%layout-change @0 {two} b,20x5,0,0,1 *Z\n").as_bytes()).await;
        let window = control.state().windows[0].clone();
        assert_eq!((window.panes, window.shown.len(), window.shown[0].pane), (vec![0, 1], 1, 1));
        client.feed(b"%layout-change @0 b,20x5,0,0,1 b,20x5,0,0,1 *\n").await;
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));

        assert_eq!(client.feed(b"%exit\n\x1b\\$ ").await, Some(b"$ ".to_vec()));
        assert!(control.state().windows.is_empty() && control.state().sessions.is_empty());
    }
}
