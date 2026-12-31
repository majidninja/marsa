//! Terminal emulation for Wharfterm: bytes from a session go in, a grid of
//! cells comes out.
//!
//! The VT parser and the grid are `alacritty_terminal`'s; this crate is the
//! only one that sees its types, so the rest of Wharfterm depends on the small
//! API here and not on the emulator behind it.

mod links;
mod marks;
mod osc7;
mod queries;

use std::sync::mpsc::{self, Receiver, Sender};

use alacritty_terminal::event::{Event as EmulatorEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{self, Handler, Processor};

pub use marks::Mark;

/// Lines of history kept when the caller has no preference.
pub const DEFAULT_SCROLLBACK: usize = 10_000;

/// A color of a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// The default foreground or background of the theme.
    Default,
    /// One of the 256 palette colors (0-15 are the classic ANSI colors).
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// One character position of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Foreground and background are to be swapped when drawing.
    pub inverse: bool,
    /// The left half of a double-width character; the cell to its right is
    /// its `spacer`.
    pub wide: bool,
    pub spacer: bool,
}

/// Where the cursor is on the screen (not in the history).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    /// False while the program has hidden it.
    pub visible: bool,
}

/// A cursor shape a program can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Underline,
    /// A thin vertical line at the cell's left edge.
    Bar,
}

/// The cursor's look as the program chose it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorStyle {
    pub shape: CursorShape,
    pub blinking: bool,
}

/// The emulator's style before any DECSCUSR: a shape no sequence can ask
/// for, so `Terminal::cursor_style` can tell "never chosen" from a block.
const UNSET_STYLE: ansi::CursorStyle =
    ansi::CursorStyle { shape: ansi::CursorShape::HollowBlock, blinking: false };

fn config(scrollback: usize, osc52: Osc52) -> Config {
    Config {
        scrolling_history: scrollback,
        osc52,
        default_cursor_style: UNSET_STYLE,
        ..Config::default()
    }
}

/// Input modes that change what keys and pastes send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modes {
    /// Arrow, Home and End keys send `ESC O x` instead of `ESC [ x` (DECCKM).
    pub application_cursor: bool,
    /// Pasted text is wrapped in `ESC [ 200 ~` ... `ESC [ 201 ~`.
    pub bracketed_paste: bool,
    /// Which mouse events the program wants reported.
    pub mouse: MouseMode,
    /// How mouse reports are encoded.
    pub mouse_encoding: MouseEncoding,
    /// The alternate screen is shown and the wheel should send arrow keys
    /// there (mode 1007, on by default).
    pub wheel_sends_arrows: bool,
    /// A full-screen program (vim, less, top) has the alternate screen.
    pub alt_screen: bool,
}

/// Mouse events the program asked to receive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MouseMode {
    /// None: the mouse belongs to the terminal (selection, scrolling).
    #[default]
    Off,
    /// Presses, releases and the wheel (mode 1000).
    Click,
    /// Also motion while a button is held (mode 1002).
    Drag,
    /// Also all motion (mode 1003).
    Motion,
}

/// Encoding of mouse reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// `ESC [ M` and three bytes; positions above 223 cannot be sent.
    #[default]
    Default,
    /// Like `Default` with positions as UTF-8 characters (mode 1005).
    Utf8,
    /// `ESC [ < b ; x ; y M/m` (mode 1006).
    Sgr,
}

/// How a selection grows from where it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// Character by character.
    Simple,
    /// Whole words (double click).
    Word,
    /// Whole lines (triple click).
    Line,
    /// A rectangle.
    Block,
}

/// The selected cells in view coordinates. Rows can lie outside the view
/// (negative: above it) when the selection reaches into scrolled-off text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selected {
    pub start_col: u16,
    pub start_row: i32,
    pub end_col: u16,
    pub end_row: i32,
    pub block: bool,
}

impl Selected {
    pub fn contains(&self, col: u16, row: u16) -> bool {
        let row = i32::from(row);
        if row < self.start_row || row > self.end_row {
            return false;
        }
        if self.block {
            return (self.start_col..=self.end_col).contains(&col);
        }
        (row != self.start_row || col >= self.start_col)
            && (row != self.end_row || col <= self.end_col)
    }
}

/// A shell-integration mark (OSC 133), sent by shells set up for it around
/// the prompt, the typed command and its output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// `A`: the prompt starts here.
    PromptStart,
    /// `B`: the prompt ends and the typed command starts.
    CommandStart,
    /// `C`: the command runs; its output starts here.
    OutputStart,
    /// `D`: the command ended, with its exit status when the shell sent one.
    CommandEnd { exit: Option<i32> },
}

/// Something the program in the terminal asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// An answer to a query (cursor position, device attributes, ...): send
    /// these bytes to the session as if typed.
    Reply(Vec<u8>),
    /// The window title; `None` restores the default.
    Title(Option<String>),
    Bell,
    /// The shell's working directory (OSC 7), as a decoded path.
    WorkingDir(String),
    /// Put this text on the clipboard (OSC 52, as tmux and vim inside SSH
    /// send); `primary` for the X11/Wayland primary selection.
    Clipboard {
        primary: bool,
        text: String,
    },
    /// The program asks for the clipboard's text (OSC 52 `?`). Only sent
    /// after `Terminal::set_clipboard_read(true)`; refused otherwise.
    ClipboardRead(ClipboardRead),
}

/// A program's request to read the clipboard: answer with `reply`.
#[derive(Clone)]
pub struct ClipboardRead {
    /// The primary selection rather than the clipboard.
    pub primary: bool,
    format: std::sync::Arc<dyn Fn(&str) -> String + Send + Sync>,
}

impl ClipboardRead {
    /// The bytes that hand `text` to the program, to send as if typed.
    pub fn reply(&self, text: &str) -> Vec<u8> {
        (self.format)(text).into_bytes()
    }
}

impl std::fmt::Debug for ClipboardRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ClipboardRead {{ primary: {} }}", self.primary)
    }
}

/// Requests are equal when they ask for the same clipboard.
impl PartialEq for ClipboardRead {
    fn eq(&self, other: &Self) -> bool {
        self.primary == other.primary
    }
}

impl Eq for ClipboardRead {}

/// A terminal screen with scrollback.
pub struct Terminal {
    term: Term<Listener>,
    parser: Processor,
    events: Receiver<TermEvent>,
    sender: Sender<TermEvent>,
    osc7: osc7::Osc7,
    queries: queries::Queries,
    marks: marks::Marks,
    /// Lines of history, kept for `set_options`.
    scrollback: usize,
}

impl Terminal {
    /// A blank terminal of `cols` x `rows` cells (at least 1 x 1) that
    /// keeps up to `scrollback` lines of history.
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Terminal {
        let (sender, events) = mpsc::channel();
        let config = config(scrollback, Osc52::default());
        let term = Term::new(config, &Size::new(cols, rows), Listener(sender.clone()));
        Terminal {
            term,
            parser: Processor::new(),
            events,
            sender,
            osc7: osc7::Osc7::default(),
            queries: queries::Queries::default(),
            marks: marks::Marks::default(),
            scrollback,
        }
    }

    /// Interpret output of the session. Sequences may be split anywhere
    /// between calls.
    pub fn feed(&mut self, bytes: &[u8]) {
        // Advance up to each query so its reply keeps its place among the
        // emulator's own replies (programs send DA1 last and wait for it),
        // and up to each mark so it lands on the cursor's line.
        let mut cuts: Vec<(usize, Option<Vec<u8>>, Option<osc7::Found>)> = Vec::new();
        cuts.extend(self.queries.scan(bytes).into_iter().map(|(end, r)| (end, Some(r), None)));
        cuts.extend(self.osc7.scan_all(bytes).into_iter().map(|(end, f)| (end, None, Some(f))));
        cuts.sort_by_key(|(end, ..)| *end);
        let mut start = 0;
        for (end, reply, found) in cuts {
            self.advance(&bytes[start..end]);
            start = end;
            // The receiver lives as long as the terminal.
            if let Some(reply) = reply {
                let _ = self.sender.send(TermEvent::Reply(reply));
            }
            match found {
                Some(osc7::Found::WorkingDir(dir)) => {
                    let _ = self.sender.send(TermEvent::WorkingDir(dir));
                }
                Some(osc7::Found::Mark(kind)) => self.marks.add(&self.term, kind),
                None => {}
            }
        }
        self.advance(&bytes[start..]);
    }

    /// Run `bytes` through the emulator, keeping marks on their lines.
    fn advance(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let anchor = self.marks.anchor(&mut self.term);
        self.parser.advance(&mut self.term, bytes);
        self.marks.settle(&mut self.term, anchor);
    }

    /// The shell-integration marks (OSC 133) on the lines in view, top to
    /// bottom.
    pub fn marks(&self) -> Vec<Mark> {
        self.marks.in_view(&self.term)
    }

    /// Let programs ask for the clipboard's text (`TermEvent::ClipboardRead`);
    /// off at the start. Setting it is always allowed.
    pub fn set_clipboard_read(&mut self, on: bool) {
        let osc52 = if on { Osc52::CopyPaste } else { Osc52::OnlyCopy };
        let config = config(self.scrollback, osc52);
        // `set_options` also announces a title reset: the program's title
        // stays, so that event is dropped and earlier ones kept.
        let earlier: Vec<TermEvent> = self.events.try_iter().collect();
        self.term.set_options(config);
        self.events.try_iter().for_each(drop);
        for event in earlier {
            let _ = self.sender.send(event);
        }
    }

    /// Change the size, rewrapping lines as a terminal does.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.marks.resize(&mut self.term, |term| term.resize(Size::new(cols, rows)));
    }

    /// Columns and rows.
    pub fn size(&self) -> (u16, u16) {
        (self.term.columns() as u16, self.term.screen_lines() as u16)
    }

    /// What the program asked for since the last call, in order.
    pub fn take_events(&mut self) -> Vec<TermEvent> {
        self.events.try_iter().collect()
    }

    /// The input modes the program has switched on.
    pub fn modes(&self) -> Modes {
        let mode = *self.term.mode();
        let mouse = if mode.contains(TermMode::MOUSE_MOTION) {
            MouseMode::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseMode::Drag
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseMode::Click
        } else {
            MouseMode::Off
        };
        let mouse_encoding = if mode.contains(TermMode::SGR_MOUSE) {
            MouseEncoding::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Default
        };
        Modes {
            application_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse,
            mouse_encoding,
            wheel_sends_arrows: mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
        }
    }

    /// The cursor shape and blinking the program asked for (DECSCUSR,
    /// `ESC [ n SP q`); `None` until it asks, or after it asks for the
    /// default (`n` = 0) or resets the terminal.
    pub fn cursor_style(&self) -> Option<CursorStyle> {
        let style = self.term.cursor_style();
        let shape = match style.shape {
            ansi::CursorShape::Block => CursorShape::Block,
            ansi::CursorShape::Underline => CursorShape::Underline,
            ansi::CursorShape::Beam => CursorShape::Bar,
            // `UNSET_STYLE`, which no sequence can choose.
            ansi::CursorShape::HollowBlock | ansi::CursorShape::Hidden => return None,
        };
        Some(CursorStyle { shape, blinking: style.blinking })
    }

    pub fn cursor(&self) -> Cursor {
        let point = self.term.grid().cursor.point;
        Cursor {
            col: point.column.0 as u16,
            row: point.line.0.max(0) as u16,
            visible: self.term.mode().contains(TermMode::SHOW_CURSOR),
        }
    }

    /// The cell at `col`, `row` of the view (row 0 is the top line shown,
    /// which is history when scrolled back). `None` outside the view.
    pub fn cell(&self, col: u16, row: u16) -> Option<Cell> {
        let (cols, rows) = self.size();
        if col >= cols || row >= rows {
            return None;
        }
        let line = Line(i32::from(row) - self.display_offset() as i32);
        let cell = &self.term.grid()[line][Column(usize::from(col))];
        Some(Cell {
            ch: cell.c,
            fg: color(cell.fg),
            bg: color(cell.bg),
            bold: cell.flags.contains(Flags::BOLD),
            italic: cell.flags.contains(Flags::ITALIC),
            underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            inverse: cell.flags.contains(Flags::INVERSE),
            wide: cell.flags.contains(Flags::WIDE_CHAR),
            spacer: cell.flags.contains(Flags::WIDE_CHAR_SPACER),
        })
    }

    /// The text of one row of the view, without trailing blanks.
    pub fn row_text(&self, row: u16) -> String {
        let cells = (0..self.size().0).filter_map(|col| self.cell(col, row));
        let text: String = cells.filter(|cell| !cell.spacer).map(|cell| cell.ch).collect();
        text.trim_end().to_string()
    }

    /// The rows of the view joined by newlines, without trailing blank rows.
    pub fn text(&self) -> String {
        let rows: Vec<String> = (0..self.size().1).map(|row| self.row_text(row)).collect();
        rows.join("\n").trim_end().to_string()
    }

    /// How many lines have scrolled off the top and can be scrolled back to.
    pub fn history_len(&self) -> usize {
        self.term.grid().history_size()
    }

    /// How many lines the view is scrolled back; 0 shows the live screen.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Scroll the view by `lines`: positive goes back into the history,
    /// negative towards the live screen. Stops at either end.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    /// Show the live screen again.
    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// The grid point of view cell `col`, `row`.
    fn point(&self, col: u16, row: u16) -> Point {
        let line = Line(i32::from(row) - self.display_offset() as i32);
        Point::new(line, Column(usize::from(col)))
    }

    /// Start a selection at view cell `col`, `row`; `right_half` tells on
    /// which half of the cell the pointer is. Replaces any selection.
    pub fn start_selection(&mut self, kind: SelectionKind, col: u16, row: u16, right_half: bool) {
        let ty = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
            SelectionKind::Block => SelectionType::Block,
        };
        let point = self.point(col, row);
        self.term.selection = Some(Selection::new(ty, point, side(right_half)));
    }

    /// Move the free end of the selection to view cell `col`, `row`.
    pub fn extend_selection(&mut self, col: u16, row: u16, right_half: bool) {
        let point = self.point(col, row);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side(right_half));
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// The selected cells, if anything is selected.
    pub fn selection(&self) -> Option<Selected> {
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        let offset = self.display_offset() as i32;
        Some(Selected {
            start_col: range.start.column.0 as u16,
            start_row: range.start.line.0 + offset,
            end_col: range.end.column.0 as u16,
            end_row: range.end.line.0 + offset,
            block: range.is_block,
        })
    }

    /// Find the next match of `search` in the screen and its history,
    /// starting from the selection (the previous match) or else from the
    /// bottom (`older`) or the top of the history. Wraps around. The match
    /// becomes the selection and is scrolled into view; false if there is
    /// none.
    pub fn find(&mut self, search: &mut Search, older: bool) -> bool {
        let range = self.term.selection.as_ref().and_then(|s| s.to_range(&self.term));
        let (origin, direction, side) = match (range, older) {
            (Some(range), true) => {
                (range.start.sub(&self.term, Boundary::None, 1), Direction::Left, Side::Right)
            }
            (Some(range), false) => {
                (range.end.add(&self.term, Boundary::None, 1), Direction::Right, Side::Left)
            }
            (None, true) => {
                let bottom = Line(self.term.screen_lines() as i32 - 1);
                (Point::new(bottom, self.term.last_column()), Direction::Left, Side::Right)
            }
            (None, false) => {
                let top = Line(-(self.history_len() as i32));
                (Point::new(top, Column(0)), Direction::Right, Side::Left)
            }
        };
        let found = self.term.search_next(&mut search.0, origin, direction, side, None);
        let Some(found) = found else { return false };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        self.term.selection = Some(selection);
        self.term.scroll_to_point(*found.start());
        true
    }

    /// The lines holding a match of `search`, counted from the top of the
    /// history (0) to the last screen line (`history_len() + rows - 1`),
    /// each once and in order; at most `limit` matches are looked at.
    pub fn match_lines(&mut self, search: &mut Search, limit: usize) -> Vec<usize> {
        let history = self.history_len() as i32;
        let top = Point::new(Line(-history), Column(0));
        let bottom = Point::new(Line(self.term.screen_lines() as i32 - 1), self.term.last_column());
        let found = RegexIter::new(top, bottom, Direction::Right, &self.term, &mut search.0);
        let mut lines: Vec<usize> = Vec::new();
        for found in found.take(limit) {
            let line = (found.start().line.0 + history) as usize;
            if lines.last() != Some(&line) {
                lines.push(line);
            }
        }
        lines
    }

    /// The selected text (lines joined by newlines), if any.
    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|text| !text.is_empty())
    }

    /// Select everything: the history and the screen.
    pub fn select_all(&mut self) {
        let top = Point::new(Line(-(self.history_len() as i32)), Column(0));
        let bottom = Point::new(Line(self.term.screen_lines() as i32 - 1), self.term.last_column());
        let mut selection = Selection::new(SelectionType::Simple, top, Side::Left);
        selection.update(bottom, Side::Right);
        self.term.selection = Some(selection);
    }

    /// Drop the history; the screen stays as it is.
    pub fn clear_scrollback(&mut self) {
        self.term.selection = None;
        self.term.clear_screen(ansi::ClearMode::Saved);
    }

    /// Clear the screen except the line the cursor is on, which moves to
    /// the top (a prompt stays usable); the lines above it go into the
    /// history, which is kept.
    pub fn clear_screen(&mut self) {
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        let cursor = self.term.grid().cursor.point;
        let row = cursor.line.0.max(0) as usize;
        if row > 0 {
            self.term.scroll_up(row);
            self.term.move_up(row);
        }
        if self.term.screen_lines() > 1 {
            self.term.goto(1, 0);
            self.term.clear_screen(ansi::ClearMode::Below);
            self.term.goto(0, cursor.column.0);
        }
    }

    /// Soft reset, like DECSTR, for a program that left the terminal in a
    /// bad state: cursor shown, insert and origin mode off, line wrap on,
    /// normal cursor keys and keypad, full scroll margins, plain text
    /// attributes and ASCII character sets; also mouse reporting and
    /// bracketed paste off. Text, history and the cursor position stay.
    pub fn soft_reset(&mut self) {
        use ansi::{CharsetIndex, NamedMode, NamedPrivateMode as P, StandardCharset};
        let cursor = self.term.grid().cursor.point;
        self.term.unset_mode(NamedMode::Insert.into());
        for mode in [
            P::CursorKeys,
            P::Origin,
            P::ReportMouseClicks,
            P::ReportCellMouseMotion,
            P::ReportAllMouseMotion,
            P::ReportFocusInOut,
            P::Utf8Mouse,
            P::SgrMouse,
            P::BracketedPaste,
        ] {
            self.term.unset_private_mode(ansi::PrivateMode::Named(mode));
        }
        for mode in [P::ShowCursor, P::LineWrap] {
            self.term.set_private_mode(ansi::PrivateMode::Named(mode));
        }
        self.term.unset_keypad_application_mode();
        self.term.set_scrolling_region(1, None);
        self.term.terminal_attribute(ansi::Attr::Reset);
        for index in [CharsetIndex::G0, CharsetIndex::G1, CharsetIndex::G2, CharsetIndex::G3] {
            self.term.configure_charset(index, StandardCharset::Ascii);
        }
        self.term.set_active_charset(CharsetIndex::G0);
        // Setting the margins homes the cursor; put it back.
        self.term.goto(cursor.line.0, cursor.column.0);
    }

    /// Hard reset, like RIS: everything back to how a new terminal starts,
    /// the screen and the history cleared.
    pub fn hard_reset(&mut self) {
        self.parser = Processor::new();
        self.queries = queries::Queries::default();
        self.term.reset_state();
    }

    /// Clear the screen (keeping the cursor's line) and the history.
    pub fn clear_all(&mut self) {
        self.clear_screen();
        self.clear_scrollback();
    }

    /// The web, file or mail address under `col`, `row` of the view, if
    /// any. Addresses are found in the whole line the program wrote, so one
    /// wrapped across several rows (also into the history) is found from
    /// any of them.
    pub fn link_at(&self, col: u16, row: u16) -> Option<Link> {
        let (cols, rows) = self.size();
        if col >= cols || row >= rows {
            return None;
        }
        let offset = self.display_offset() as i32;
        let top = -(self.history_len() as i32);
        let bottom = self.term.screen_lines() as i32 - 1;
        let last = self.term.last_column();
        let wraps = |line: i32| self.term.grid()[Line(line)][last].flags.contains(Flags::WRAPLINE);
        let here = i32::from(row) - offset;
        // Rows looked at above and below: a link is never longer, and a
        // huge unbroken line costs little on every pointer move.
        let reach = 64;
        let mut first = here;
        while first > top && first > here - reach && wraps(first - 1) {
            first -= 1;
        }
        let mut end = here;
        while end < bottom && end < here + reach && wraps(end) {
            end += 1;
        }
        // The characters of the whole line, the cell each one is in and
        // the OSC 8 hyperlink it carries.
        let mut chars = Vec::new();
        let mut cells = Vec::new();
        let mut marks = Vec::new();
        for line in first..=end {
            for column in 0..usize::from(cols) {
                let cell = &self.term.grid()[Line(line)][Column(column)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                chars.push(cell.c);
                cells.push((column as u16, line + offset));
                marks.push(cell.hyperlink());
            }
        }
        // The cell at the pointer, or the wide character whose spacer it is.
        let row = i32::from(row);
        let under = cells.iter().rposition(|&(c, r)| r < row || (r == row && c <= col))?;
        let (start, stop, url) = match &marks[under] {
            // A hyperlink the program set: the cells next to it with the same one.
            Some(mark) => {
                let same = |i: usize| marks[i].as_ref() == Some(mark);
                let start = (0..under).rev().take_while(|&i| same(i)).last().unwrap_or(under);
                let stop = (under..marks.len()).take_while(|&i| same(i)).last().unwrap_or(under);
                (start, stop + 1, Some(mark.uri().to_owned()))
            }
            None => {
                let found = links::find(&chars).into_iter().find(|&(s, e)| (s..e).contains(&under));
                let (start, stop) = found?;
                (start, stop, None)
            }
        };
        let program = url.is_some();
        let url = url.unwrap_or_else(|| chars[start..stop].iter().collect());
        let (start_col, start_row) = cells[start];
        let (end_col, end_row) = cells[stop - 1];
        let wide = self.term.grid()[Line(end_row - offset)][Column(usize::from(end_col))]
            .flags
            .contains(Flags::WIDE_CHAR);
        let end_col = if wide { end_col + 1 } else { end_col };
        let cells = Selected { start_col, start_row, end_col, end_row, block: false };
        Some(Link { url, cells, program })
    }
}

/// An address under a cell, from `Terminal::link_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The address. For a hyperlink the program set this is whatever it
    /// sent: check the scheme before opening it.
    pub url: String,
    /// The cells it covers, in view coordinates like a selection.
    pub cells: Selected,
    /// Set by the program (OSC 8), so the text shown may differ from `url`;
    /// otherwise found in the text.
    pub program: bool,
}

/// A compiled search pattern for `Terminal::find`. Matching ignores case
/// unless the pattern has an uppercase letter.
pub struct Search(RegexSearch);

impl Search {
    /// `pattern` as plain text, or as a regular expression if `regex`.
    pub fn new(pattern: &str, regex: bool) -> Result<Search, String> {
        let pattern = if regex { pattern.to_owned() } else { escape(pattern) };
        RegexSearch::new(&pattern).map(Search).map_err(|e| e.to_string())
    }
}

/// `text` with every regex meta character escaped.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn side(right_half: bool) -> Side {
    match right_half {
        true => Side::Right,
        false => Side::Left,
    }
}

fn color(color: ansi::Color) -> Color {
    match color {
        ansi::Color::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(index) => Color::Indexed(index),
        // The first 16 named colors are the palette entries of the same number.
        ansi::Color::Named(name) if (name as usize) < 16 => Color::Indexed(name as u8),
        // Foreground, background and their dim/bright forms.
        ansi::Color::Named(_) => Color::Default,
    }
}

/// The size of the screen, in the form the emulator wants.
struct Size {
    cols: usize,
    rows: usize,
}

impl Size {
    fn new(cols: u16, rows: u16) -> Size {
        Size { cols: usize::from(cols.max(1)), rows: usize::from(rows.max(1)) }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Receives the emulator's events and keeps those Wharfterm acts on.
struct Listener(Sender<TermEvent>);

impl EventListener for Listener {
    fn send_event(&self, event: EmulatorEvent) {
        let event = match event {
            EmulatorEvent::PtyWrite(text) => TermEvent::Reply(text.into_bytes()),
            EmulatorEvent::Title(title) => TermEvent::Title(Some(title)),
            EmulatorEvent::ResetTitle => TermEvent::Title(None),
            EmulatorEvent::Bell => TermEvent::Bell,
            EmulatorEvent::ClipboardStore(kind, text) => {
                let primary = kind == alacritty_terminal::term::ClipboardType::Selection;
                TermEvent::Clipboard { primary, text }
            }
            EmulatorEvent::ClipboardLoad(kind, format) => {
                let primary = kind == alacritty_terminal::term::ClipboardType::Selection;
                TermEvent::ClipboardRead(ClipboardRead { primary, format })
            }
            // Color queries are not answered.
            _ => return,
        };
        // The receiver lives as long as the terminal: nothing to do on error.
        let _ = self.0.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal(cols: u16, rows: u16) -> Terminal {
        Terminal::new(cols, rows, 100)
    }

    /// Lines 1-4 and a prompt "5>" on a 3-row screen: two lines of history.
    fn five_lines() -> Terminal {
        let mut term = terminal(10, 3);
        term.feed(b"1\r\n2\r\n3\r\n4\r\n5>");
        assert_eq!(term.history_len(), 2);
        term
    }

    #[test]
    fn link_under_the_pointer() {
        let mut term = terminal(40, 3);
        term.feed(b"go to https://a.example/x now");
        let link = term.link_at(10, 0).expect("a link");
        assert_eq!(link.url, "https://a.example/x");
        assert_eq!((link.cells.start_col, link.cells.end_col), (6, 24));
        assert_eq!(term.link_at(5, 0), None);
        assert_eq!(term.link_at(26, 0), None);
        assert_eq!(term.link_at(0, 2), None);
    }

    #[test]
    fn link_wrapped_across_rows_and_into_history() {
        // 10 columns: "see http://a.example/long" wraps over three rows.
        let mut term = terminal(10, 3);
        term.feed(b"see http://a.example/long\r\n$ ");
        let url = "http://a.example/long";
        assert_eq!(term.link_at(1, 2), None);
        // The first row is in the history now: found from the rows on screen.
        assert_eq!(term.history_len(), 1);
        let link = term.link_at(0, 0).expect("a link");
        assert_eq!(link.url, url);
        assert_eq!(
            link.cells,
            Selected { start_col: 4, start_row: -1, end_col: 4, end_row: 1, block: false }
        );
        assert_eq!(term.link_at(4, 1).map(|link| link.url).as_deref(), Some(url));
        assert_eq!(term.link_at(5, 1), None);
        // Scrolled back, the first row finds it too.
        term.scroll(1);
        assert_eq!(term.link_at(6, 0).map(|link| link.url).as_deref(), Some(url));
    }

    #[test]
    fn programs_set_the_clipboard_but_cannot_read_it() {
        let mut term = terminal(20, 2);
        // "hello" and "sel" in base64; `c` the clipboard, `p` the primary.
        term.feed(b"\x1b]52;c;aGVsbG8=\x07\x1b]52;p;c2Vs\x1b\\");
        let clipboard =
            |primary: bool, text: &str| TermEvent::Clipboard { primary, text: text.to_owned() };
        assert_eq!(term.take_events(), [clipboard(false, "hello"), clipboard(true, "sel")]);
        term.feed(b"\x1b]52;c;?\x07");
        assert_eq!(term.take_events(), []);
        // Switched on, a read is reported and answered in the asker's form;
        // switching keeps the title and events not taken yet.
        term.feed(b"\x1b]0;vim\x07");
        term.set_clipboard_read(true);
        assert_eq!(term.take_events(), [TermEvent::Title(Some("vim".into()))]);
        term.feed(b"\x1b]52;c;?\x1b\\");
        let events = term.take_events();
        let [TermEvent::ClipboardRead(read)] = events.as_slice() else {
            panic!("no read request: {events:?}");
        };
        assert!(!read.primary);
        assert_eq!(read.reply("hello"), b"\x1b]52;c;aGVsbG8=\x1b\\");
        term.set_clipboard_read(false);
        term.feed(b"\x1b]52;c;?\x07");
        assert_eq!(term.take_events(), []);
    }

    #[test]
    fn hyperlink_set_by_the_program() {
        let mut term = terminal(12, 3);
        // OSC 8 around "file.txt", which wraps; plain text after it.
        term.feed(b"ls: \x1b]8;;file://host/tmp/file.txt\x1b\\long-file.txt\x1b]8;;\x1b\\ x");
        let link = term.link_at(0, 1).expect("a hyperlink");
        assert_eq!(link.url, "file://host/tmp/file.txt");
        assert!(link.program);
        assert_eq!(
            link.cells,
            Selected { start_col: 4, start_row: 0, end_col: 4, end_row: 1, block: false }
        );
        assert_eq!(term.link_at(3, 0), None);
        assert_eq!(term.link_at(6, 1), None);
        // Text that looks like an address inside a hyperlink is the hyperlink.
        term.feed(b"\r\n\x1b]8;id=1;https://a.example\x1b\\see http://b\x1b]8;;\x1b\\");
        let link = term.link_at(8, 2).expect("a hyperlink");
        assert_eq!(link.url, "https://a.example");
        assert_eq!(term.link_at(0, 0), None);
    }

    #[test]
    fn link_after_wide_characters() {
        let mut term = terminal(30, 2);
        term.feed("日本 http://例え.jp x".as_bytes());
        // 日本 takes columns 0-3, the address 5-18 with 例 at 12-13.
        assert_eq!(term.link_at(13, 0).map(|link| link.url).as_deref(), Some("http://例え.jp"));
        let link = term.link_at(5, 0).expect("a link");
        assert_eq!((link.cells.start_col, link.cells.end_col), (5, 18));
        assert_eq!(term.link_at(3, 0), None);
    }

    #[test]
    fn clear_scrollback_keeps_the_screen() {
        let mut term = five_lines();
        term.clear_scrollback();
        assert_eq!(term.history_len(), 0);
        assert_eq!(term.text(), "3\n4\n5>");
    }

    #[test]
    fn clear_screen_keeps_the_cursor_line_at_the_top() {
        let mut term = five_lines();
        term.clear_screen();
        assert_eq!(term.text(), "5>");
        assert_eq!((term.cursor().col, term.cursor().row), (2, 0));
        // The lines above went into the history.
        assert_eq!(term.history_len(), 4);
        term.feed(b"x");
        assert_eq!(term.text(), "5>x");
    }

    #[test]
    fn clear_all_drops_screen_and_history() {
        let mut term = five_lines();
        term.clear_all();
        assert_eq!(term.history_len(), 0);
        assert_eq!(term.text(), "5>");
    }

    #[test]
    fn soft_reset_restores_modes_and_keeps_the_text() {
        let mut term = five_lines();
        // Hidden cursor, mouse, bracketed paste, application cursor keys,
        // a scroll region, bold red, line drawing; cursor moved to 2,3.
        term.feed(b"\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h\x1b[2;3r");
        term.feed(b"\x1b[1;31m\x1b(0\x1b[2;3H");
        term.soft_reset();
        let modes = term.modes();
        assert_eq!(modes.mouse, MouseMode::Off);
        assert!(!modes.bracketed_paste && !modes.application_cursor);
        assert!(term.cursor().visible);
        assert_eq!((term.cursor().col, term.cursor().row), (2, 1));
        assert_eq!(term.history_len(), 2);
        // Plain ASCII in the default colours, written where the cursor was.
        term.feed(b"q");
        let cell = term.cell(2, 1).unwrap();
        assert_eq!((cell.ch, cell.fg, cell.bold), ('q', Color::Default, false));
        // Margins are the whole screen again: a line feed at the bottom
        // scrolls everything into the history.
        term.feed(b"\x1b[3;1H\n");
        assert_eq!(term.history_len(), 3);
    }

    #[test]
    fn hard_reset_clears_everything() {
        let mut term = five_lines();
        term.feed(b"\x1b[?25l\x1b[?2004h\x1b[1m\x1b"); // ends inside a sequence
        term.hard_reset();
        assert_eq!((term.history_len(), term.text().as_str()), (0, ""));
        assert!(term.cursor().visible && !term.modes().bracketed_paste);
        // The half-read escape is gone: "x" is printed, not taken as ESC x.
        term.feed(b"x");
        assert_eq!(term.text(), "x");
        assert!(!term.cell(0, 0).unwrap().bold);
    }

    #[test]
    fn select_all_takes_history_and_screen() {
        let mut term = five_lines();
        term.select_all();
        assert_eq!(term.selection_text().as_deref().map(str::trim_end), Some("1\n2\n3\n4\n5>"));
    }

    #[test]
    fn input_modes_follow_the_program() {
        let mut term = terminal(10, 3);
        assert_eq!(term.modes(), Modes::default());
        term.feed(b"\x1b[?1h\x1b[?2004h");
        let on = Modes { application_cursor: true, bracketed_paste: true, ..Default::default() };
        assert_eq!(term.modes(), on);
        term.feed(b"\x1b[?1l\x1b[?2004l");
        assert_eq!(term.modes(), Modes::default());
    }

    #[test]
    fn selections() {
        let mut term = terminal(20, 3);
        term.feed(b"hello big world\r\nsecond line");
        assert_eq!(term.selection(), None);

        term.start_selection(SelectionKind::Simple, 6, 0, false);
        term.extend_selection(8, 0, true);
        assert_eq!(term.selection_text().as_deref(), Some("big"));
        let selected = term.selection().unwrap();
        assert!(selected.contains(6, 0) && selected.contains(8, 0));
        assert!(!selected.contains(5, 0) && !selected.contains(9, 0) && !selected.contains(7, 1));

        term.start_selection(SelectionKind::Word, 12, 0, false);
        assert_eq!(term.selection_text().as_deref(), Some("world"));

        term.start_selection(SelectionKind::Simple, 10, 0, false);
        term.extend_selection(5, 1, true);
        assert_eq!(term.selection_text().as_deref(), Some("world\nsecond"));
        let selected = term.selection().unwrap();
        assert!(selected.contains(19, 0) && selected.contains(0, 1) && !selected.contains(6, 1));

        term.start_selection(SelectionKind::Line, 3, 1, false);
        assert_eq!(term.selection_text().as_deref(), Some("second line\n"));

        term.start_selection(SelectionKind::Block, 0, 0, false);
        term.extend_selection(2, 1, true);
        assert_eq!(term.selection_text().as_deref(), Some("hel\nsec"));
        assert!(!term.selection().unwrap().contains(4, 1));

        // A click without a drag selects nothing.
        term.start_selection(SelectionKind::Simple, 3, 0, false);
        assert_eq!(term.selection_text(), None);
        term.clear_selection();
        assert_eq!(term.selection(), None);
    }

    #[test]
    fn search_plain_and_regex_through_the_history() {
        let mut term = terminal(20, 3);
        term.feed(b"error one\r\nfine\r\nError two\r\nok\r\nerror (3)\r\nlast");
        assert!(term.history_len() > 0);

        // From the bottom upwards: newest first, then wrapping around.
        let mut plain = Search::new("error", false).unwrap();
        assert!(term.find(&mut plain, true));
        assert_eq!(term.selection_text().as_deref(), Some("error"));
        assert_eq!(term.selection().unwrap().start_row, 1);
        assert!(term.find(&mut plain, true));
        assert_eq!(term.selection_text().as_deref(), Some("Error"));
        assert!(term.find(&mut plain, true));
        // The oldest match is in the history: the view scrolled back to it.
        assert!(term.display_offset() > 0);
        assert_eq!(term.selection().unwrap().start_row, 0);
        assert!(term.find(&mut plain, false));
        assert_eq!(term.selection_text().as_deref(), Some("Error"));

        // Meta characters are literal in plain mode.
        term.clear_selection();
        let mut paren = Search::new("(3)", false).unwrap();
        assert!(term.find(&mut paren, true));
        assert_eq!(term.selection_text().as_deref(), Some("(3)"));

        // An uppercase letter makes the search case-sensitive.
        term.clear_selection();
        let mut regex = Search::new("E[a-z]+ t.o", true).unwrap();
        assert!(term.find(&mut regex, false));
        assert_eq!(term.selection_text().as_deref(), Some("Error two"));

        let mut missing = Search::new("absent", false).unwrap();
        assert!(!term.find(&mut missing, true));
        assert!(Search::new("(unclosed", true).is_err());
    }

    #[test]
    fn every_line_with_a_match_counted_from_the_top_of_the_history() {
        let mut term = terminal(20, 3);
        term.feed(b"error one\r\nfine\r\nError two error\r\nok\r\nerror (3)\r\nlast");
        assert_eq!(term.history_len(), 3);
        let mut search = Search::new("error", false).unwrap();
        // Line 2 has two matches but is listed once; line 4 is on screen.
        assert_eq!(term.match_lines(&mut search, 100), vec![0, 2, 4]);
        assert_eq!(term.match_lines(&mut search, 2), vec![0, 2]);
        let mut missing = Search::new("absent", false).unwrap();
        assert!(term.match_lines(&mut missing, 100).is_empty());
        // Looking does not move the view or select anything.
        assert_eq!((term.display_offset(), term.selection_text()), (0, None));
    }

    #[test]
    fn selection_rows_follow_scrolling() {
        let mut term = terminal(10, 2);
        term.feed(b"a\r\nb\r\nc\r\nd");
        term.start_selection(SelectionKind::Line, 0, 0, false);
        assert_eq!(term.selection().unwrap().start_row, 0);
        term.scroll(1);
        let selected = term.selection().unwrap();
        assert_eq!((selected.start_row, selected.end_row), (1, 1));
        assert_eq!(term.selection_text().as_deref(), Some("c\n"));
    }

    #[test]
    fn mouse_modes_follow_the_program() {
        let mut term = terminal(10, 3);
        let mouse = |term: &Terminal| {
            let modes = term.modes();
            (modes.mouse, modes.mouse_encoding, modes.wheel_sends_arrows)
        };
        assert_eq!(mouse(&term), (MouseMode::Off, MouseEncoding::Default, false));
        term.feed(b"\x1b[?1000h");
        assert_eq!(mouse(&term), (MouseMode::Click, MouseEncoding::Default, false));
        term.feed(b"\x1b[?1002h\x1b[?1005h");
        assert_eq!(mouse(&term), (MouseMode::Drag, MouseEncoding::Utf8, false));
        term.feed(b"\x1b[?1003h\x1b[?1006h\x1b[?1049h");
        assert_eq!(mouse(&term), (MouseMode::Motion, MouseEncoding::Sgr, true));
        term.feed(b"\x1b[?1007l");
        assert!(!term.modes().wheel_sends_arrows);
        term.feed(b"\x1b[?1003l\x1b[?1006l\x1b[?1005l\x1b[?1049l");
        assert_eq!(mouse(&term), (MouseMode::Off, MouseEncoding::Default, false));
    }

    #[test]
    fn text_line_endings_and_cursor() {
        let mut term = terminal(20, 4);
        assert_eq!(term.size(), (20, 4));
        term.feed(b"hello\r\nwor");
        term.feed(b"ld");
        assert_eq!(term.text(), "hello\nworld");
        assert_eq!(term.cursor(), Cursor { col: 5, row: 1, visible: true });
        assert_eq!(term.cell(0, 0).unwrap().ch, 'h');
        assert_eq!(term.cell(20, 0), None);
        assert_eq!(term.cell(0, 4), None);
    }

    #[test]
    fn cursor_movement_erasing_and_hiding() {
        let mut term = terminal(20, 4);
        term.feed(b"aaaa\r\nbbbb\x1b[1;3Hxy\x1b[2;1H\x1b[K");
        assert_eq!(term.text(), "aaxy");
        // A sequence split between two reads still works.
        term.feed(b"\x1b[3;");
        term.feed(b"5Hz\x1b[?25l");
        assert_eq!(term.row_text(2), "    z");
        assert_eq!(term.cursor(), Cursor { col: 5, row: 2, visible: false });
        term.feed(b"\x1b[?25h\x1b[2J");
        assert_eq!(term.text(), "");
        assert!(term.cursor().visible);
    }

    #[test]
    fn programs_choose_the_cursor_shape() {
        let mut term = terminal(20, 4);
        assert_eq!(term.cursor_style(), None);
        let style = |shape, blinking| Some(CursorStyle { shape, blinking });
        for (n, shape, blinking) in [
            (1, CursorShape::Block, true),
            (2, CursorShape::Block, false),
            (3, CursorShape::Underline, true),
            (4, CursorShape::Underline, false),
            (5, CursorShape::Bar, true),
            (6, CursorShape::Bar, false),
        ] {
            term.feed(format!("\x1b[{n} q").as_bytes());
            assert_eq!(term.cursor_style(), style(shape, blinking), "DECSCUSR {n}");
        }
        // 0 asks for the terminal's own default again.
        term.feed(b"\x1b[0 q");
        assert_eq!(term.cursor_style(), None);
        // So do a hard reset and the clipboard setting rebuilding the options.
        term.feed(b"\x1b[5 q");
        term.set_clipboard_read(true);
        assert_eq!(term.cursor_style(), style(CursorShape::Bar, true));
        term.feed(b"\x1bc");
        assert_eq!(term.cursor_style(), None);
    }

    #[test]
    fn colors_and_attributes() {
        let mut term = terminal(20, 2);
        term.feed(b"\x1b[1;3;4;31mA\x1b[0;7;92;44mB\x1b[0;38;5;200mC");
        term.feed(b"\x1b[0;48;2;10;20;30mD\x1b[0mE");
        let cells: Vec<Cell> = (0..5).map(|col| term.cell(col, 0).unwrap()).collect();
        let (a, b, c, d, e) = (cells[0], cells[1], cells[2], cells[3], cells[4]);
        assert_eq!((a.ch, a.fg, a.bg), ('A', Color::Indexed(1), Color::Default));
        assert!(a.bold && a.italic && a.underline && !a.inverse);
        assert_eq!((b.fg, b.bg), (Color::Indexed(10), Color::Indexed(4)));
        assert!(b.inverse && !b.bold && !b.italic && !b.underline);
        assert_eq!(c.fg, Color::Indexed(200));
        assert_eq!((d.fg, d.bg), (Color::Default, Color::Rgb(10, 20, 30)));
        assert_eq!((e.ch, e.fg, e.bg, e.bold), ('E', Color::Default, Color::Default, false));
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut term = terminal(10, 2);
        term.feed("a\u{4e16}b".as_bytes());
        assert_eq!(term.row_text(0), "a\u{4e16}b");
        assert!(term.cell(1, 0).unwrap().wide);
        assert!(term.cell(2, 0).unwrap().spacer);
        assert_eq!(term.cell(3, 0).unwrap().ch, 'b');
        assert_eq!(term.cursor().col, 4);
    }

    #[test]
    fn scrollback_keeps_what_left_the_screen() {
        let mut term = terminal(10, 3);
        for n in 1..=10 {
            term.feed(format!("line {n}\r\n").as_bytes());
        }
        assert_eq!(term.text(), "line 9\nline 10");
        assert_eq!(term.history_len(), 8);

        term.scroll(2);
        assert_eq!(term.display_offset(), 2);
        assert_eq!(term.text(), "line 7\nline 8\nline 9");
        term.scroll(1000);
        assert_eq!(term.display_offset(), 8);
        assert_eq!(term.row_text(0), "line 1");
        term.scroll(-1);
        assert_eq!(term.row_text(0), "line 2");
        term.scroll_to_bottom();
        assert_eq!((term.display_offset(), term.row_text(1).as_str()), (0, "line 10"));
    }

    #[test]
    fn history_is_limited_and_the_alternate_screen_has_none() {
        let mut term = Terminal::new(10, 2, 5);
        for n in 1..=20 {
            term.feed(format!("{n}\r\n").as_bytes());
        }
        assert_eq!(term.history_len(), 5);

        term.feed(b"\x1b[?1049hfull screen");
        assert_eq!(term.text(), "full scree\nn");
        assert_eq!(term.history_len(), 0);
        term.feed(b"\x1b[?1049l");
        assert_eq!(term.row_text(0), "20");
        assert_eq!(term.history_len(), 5);
    }

    #[test]
    fn resize_rewraps_and_keeps_the_text() {
        let mut term = terminal(10, 3);
        term.feed(b"0123456789abcde");
        assert_eq!(term.text(), "0123456789\nabcde");
        term.resize(20, 3);
        assert_eq!(term.size(), (20, 3));
        assert_eq!(term.text(), "0123456789abcde");
        term.resize(5, 4);
        // The cursor's line stays where it was; what is above it after
        // rewrapping moves into the history.
        assert_eq!((term.text().as_str(), term.history_len()), ("abcde", 2));
        term.scroll(2);
        assert_eq!(term.text(), "01234\n56789\nabcde");
        term.resize(0, 0); // nonsense from a window being closed: no panic
        assert_eq!(term.size(), (1, 1));
    }

    #[test]
    fn queries_titles_and_the_bell_are_reported() {
        let mut term = terminal(20, 4);
        assert_eq!(term.take_events(), []);
        term.feed(b"ab\r\ncd\x1b[6n\x1b]0;my title\x07\x07\x1b]2;\x1b\\");
        let events = term.take_events();
        assert_eq!(events[0], TermEvent::Reply(b"\x1b[2;3R".to_vec()));
        assert_eq!(events[1], TermEvent::Title(Some("my title".to_string())));
        assert_eq!(events[2], TermEvent::Bell);
        assert_eq!(events.len(), 4, "{events:?}");
        assert_eq!(term.take_events(), []);
        assert_eq!(term.text(), "ab\ncd");
    }

    #[test]
    fn shell_integration_sequences_are_swallowed() {
        for seq in [
            &b"\x1b]3008;start=1f2e;user=me;type=shell;cwd=/home/me\x1b\\"[..],
            b"\x1b]3008;end=1f2e;exit=success\x07",
            b"\x1b]1337;CurrentDir=/tmp\x07\x1b]1337;SetMark\x07",
            b"\x1b]633;A\x07\x1b]633;B\x07\x1b]633;E;ls -l\x07\x1b]633;D;0\x07",
            b"\x1b]633;P;Cwd=/tmp\x1b\\",
        ] {
            let mut term = terminal(20, 2);
            term.feed(seq);
            term.feed(b"x");
            assert_eq!(term.take_events(), [], "{seq:?}");
            assert_eq!(term.text(), "x", "{seq:?}");
        }
    }

    #[test]
    fn queries_are_answered_in_order() {
        let mut term = terminal(20, 2);
        term.feed(b"\x1b[>0q\x1b[?4m\x1b[c\x1b[5n");
        let version = format!("\x1bP>|Wharfterm {}\x1b\\", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            term.take_events(),
            [
                TermEvent::Reply(version.into_bytes()),
                TermEvent::Reply(b"\x1b[>4;0m".to_vec()),
                TermEvent::Reply(b"\x1b[?6c".to_vec()),
                TermEvent::Reply(b"\x1b[0n".to_vec()),
            ]
        );
        assert_eq!(term.text(), "");
    }
}
