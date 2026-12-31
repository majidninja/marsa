//! Shell-integration marks (OSC 133) kept on the lines they arrived on.
//!
//! alacritty has no per-line attributes and no count of lines scrolled into
//! the history, so marks live in a side table as absolute lines (`scrolled`
//! plus the grid line). To count scrolled lines, even once the history is
//! full and its size stops growing, the newest history line's first cell is
//! tagged before each advance with an underline colour no one else uses (a
//! fresh one each time; Wharfterm never draws underline colours) and found
//! afterwards: history cells are never rewritten, so how far up the tag moved
//! is how many lines scrolled. The cell is then given back its old look.
//! Only done while there are marks, so terminals without shell integration
//! pay nothing.

use std::collections::HashMap;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::CellExtra;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi;

use crate::{Listener, MarkKind};

/// A mark on a line in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub kind: MarkKind,
    /// Row in view, from the top.
    pub row: u16,
    /// Column the cursor was at when it arrived.
    pub col: u16,
}

/// The marks kept: more than any history of real commands holds, and few
/// enough that a resize, which looks each of them up again, stays quick.
const MAX_MARKS: usize = 4096;

#[derive(Debug, Default)]
pub(crate) struct Marks {
    /// Absolute line, column, kind; oldest first.
    list: Vec<(i64, u16, MarkKind)>,
    /// Lines scrolled into the history while marks were kept.
    scrolled: i64,
    /// Makes each anchor colour unique.
    serial: u32,
}

/// A marked cell tagged for a resize: its old extra data and the marks on
/// it (indices into the list).
struct Tag {
    old: Option<std::sync::Arc<CellExtra>>,
    marks: Vec<usize>,
}

/// An anchor set before an advance: the colour it carries, the history size
/// then, and the tagged cell's old extra data to give back.
pub(crate) struct Anchor {
    color: Option<ansi::Color>,
    history: usize,
    old: Option<std::sync::Arc<CellExtra>>,
    alt: bool,
}

impl Marks {
    /// Record a mark at the cursor (the primary screen only: shells do not
    /// mark full-screen programs).
    pub(crate) fn add(&mut self, term: &Term<Listener>, kind: MarkKind) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let point = term.grid().cursor.point;
        let mark = (self.scrolled + i64::from(point.line.0), point.column.0 as u16, kind);
        if self.list.last() != Some(&mark) {
            self.list.push(mark);
        }
        // Output can mark as often as it likes: the oldest go.
        if self.list.len() > MAX_MARKS {
            self.list.drain(..self.list.len() - MAX_MARKS);
        }
    }

    /// Tag the newest history line before an advance.
    pub(crate) fn anchor(&mut self, term: &mut Term<Listener>) -> Anchor {
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        let history = term.grid().history_size();
        let mut anchor = Anchor { color: None, history, old: None, alt };
        if self.list.is_empty() || alt || history == 0 {
            return anchor;
        }
        self.serial = self.serial.wrapping_add(1);
        let [_, r, g, b] = self.serial.to_be_bytes();
        let color = ansi::Color::Spec(ansi::Rgb { r, g, b });
        let cell = &mut term.grid_mut()[Line(-1)][Column(0)];
        anchor.old = cell.extra.clone();
        cell.set_underline_color(Some(color));
        anchor.color = Some(color);
        anchor
    }

    /// After an advance: count the lines scrolled, give the tagged cell back
    /// its old look and forget marks that left the history.
    pub(crate) fn settle(&mut self, term: &mut Term<Listener>, anchor: Anchor) {
        if self.list.is_empty() {
            return;
        }
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        if anchor.alt || alt {
            // The primary screen does not scroll under a full-screen program;
            // a switch inside this advance leaves the tag behind, unseen.
            return;
        }
        let history = term.grid().history_size();
        let scrolled = match anchor.color {
            None => history.saturating_sub(anchor.history),
            Some(color) => {
                let grid = term.grid_mut();
                let found = (1..=history).find(|&up| {
                    grid[Line(-(up as i32))][Column(0)].underline_color() == Some(color)
                });
                match found {
                    Some(up) => {
                        grid[Line(-(up as i32))][Column(0)].extra = anchor.old;
                        up - 1
                    }
                    // Scrolled out of the history or the history cleared.
                    None => {
                        self.list.clear();
                        return;
                    }
                }
            }
        };
        self.scrolled += scrolled as i64;
        let top = self.scrolled - history as i64;
        self.list.retain(|(line, ..)| *line >= top);
    }

    /// Run `resize` (which may rewrap lines) and keep marks on their cells:
    /// each marked cell is tagged with a unique underline colour, reflow
    /// moves the tag with the cell, and the tags are looked up afterwards.
    /// Marks whose cell was dropped by the resize are forgotten.
    pub(crate) fn resize(
        &mut self,
        term: &mut Term<Listener>,
        resize: impl FnOnce(&mut Term<Listener>),
    ) {
        if self.list.is_empty() || term.mode().contains(TermMode::ALT_SCREEN) {
            resize(term);
            return;
        }
        // Looked up by cell and by colour through maps: the number of
        // marks, and of cells with an underline colour, is the output's.
        let mut tags: Vec<Option<Tag>> = Vec::new();
        let mut by_cell: HashMap<(i32, usize), usize> = HashMap::new();
        let mut by_color: HashMap<[u8; 3], usize> = HashMap::new();
        let cols = term.columns();
        for (index, &(line, col, _)) in self.list.iter().enumerate() {
            let cell = ((line - self.scrolled) as i32, usize::from(col).min(cols - 1));
            if let Some(tag) = by_cell.get(&cell).and_then(|&at| tags[at].as_mut()) {
                tag.marks.push(index);
                continue;
            }
            self.serial = self.serial.wrapping_add(1);
            let [_, r, g, b] = self.serial.to_be_bytes();
            let color = ansi::Color::Spec(ansi::Rgb { r, g, b });
            let grid_cell = &mut term.grid_mut()[Line(cell.0)][Column(cell.1)];
            let old = grid_cell.extra.clone();
            grid_cell.set_underline_color(Some(color));
            by_cell.insert(cell, tags.len());
            by_color.insert([r, g, b], tags.len());
            tags.push(Some(Tag { old, marks: vec![index] }));
        }
        let mut left = tags.len();
        resize(term);
        let history = term.grid().history_size() as i32;
        let (rows, cols) = (term.screen_lines() as i32, term.columns());
        let mut list = Vec::with_capacity(self.list.len());
        'lines: for line in -history..rows {
            for col in 0..cols {
                if left == 0 {
                    break 'lines;
                }
                let cell = &mut term.grid_mut()[Line(line)][Column(col)];
                let Some(ansi::Color::Spec(rgb)) = cell.underline_color() else { continue };
                let Some(&at) = by_color.get(&[rgb.r, rgb.g, rgb.b]) else { continue };
                let Some(tag) = tags[at].take() else { continue };
                left -= 1;
                cell.extra = tag.old;
                for index in tag.marks {
                    let kind = self.list[index].2;
                    list.push((self.scrolled + i64::from(line), col as u16, kind));
                }
            }
        }
        self.list = list;
    }

    /// The marks on the lines in view.
    pub(crate) fn in_view(&self, term: &Term<Listener>) -> Vec<Mark> {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return Vec::new();
        }
        let offset = term.grid().display_offset() as i64;
        let rows = term.screen_lines() as i64;
        let in_view = |&(line, col, kind): &(i64, u16, MarkKind)| {
            let row = line - self.scrolled + offset;
            (0..rows).contains(&row).then_some(Mark { kind, row: row as u16, col })
        };
        self.list.iter().filter_map(in_view).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;

    #[test]
    fn marks_land_on_the_cursor_line() {
        let mut term = Terminal::new(20, 5, 100);
        term.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07a\r\nb\r\n\x1b]133;D;1\x07");
        let marks: Vec<(MarkKind, u16, u16)> =
            term.marks().iter().map(|m| (m.kind, m.row, m.col)).collect();
        let end = MarkKind::CommandEnd { exit: Some(1) };
        let expected = [
            (MarkKind::PromptStart, 0, 0),
            (MarkKind::CommandStart, 0, 2),
            (MarkKind::OutputStart, 1, 0),
            (end, 3, 0),
        ];
        assert_eq!(marks, expected);
    }

    /// Every mark in view sits on a prompt line and every prompt line in
    /// view has one, at each scroll position.
    fn check(term: &mut Terminal, what: &str) {
        term.scroll_to_bottom();
        for _ in 0..=term.history_len() {
            let mut marked: Vec<u16> = term.marks().iter().map(|m| m.row).collect();
            marked.dedup();
            let (_, rows) = term.size();
            let prompts: Vec<u16> =
                (0..rows).filter(|&row| term.row_text(row).starts_with('P')).collect();
            assert_eq!(marked, prompts, "{what}, offset {}", term.display_offset());
            term.scroll(1);
        }
        term.scroll_to_bottom();
        // The anchors were given back: no underline colour left in the history.
        for up in 1..=term.history_len() as i32 {
            let cell = &term.term.grid()[Line(-up)][Column(0)];
            assert_eq!(cell.underline_color(), None, "{what}, line -{up}");
        }
        // Marks that left the history are forgotten.
        let rows = usize::from(term.size().1);
        assert!(term.marks.list.len() <= rows + term.history_len(), "{what}");
    }

    #[test]
    fn marks_follow_their_lines_through_resizes() {
        let mut term = Terminal::new(20, 6, 50);
        for n in 0..8 {
            // A prompt, a typed command, and output that rewraps.
            let out = "x".repeat(17 + n);
            let text = format!("\x1b]133;A\x07P{n} \x1b]133;B\x07ls\r\n{out}\r\n");
            term.feed(text.as_bytes());
        }
        check(&mut term, "before");
        for (cols, rows) in [(7, 6), (40, 6), (20, 3), (13, 9), (20, 6)] {
            term.resize(cols, rows);
            let what = format!("{cols}x{rows}");
            check(&mut term, &what);
            // Both marks of each prompt line, the command one after "Pn ".
            let marks = term.marks();
            let commands = marks.iter().filter(|m| m.kind == MarkKind::CommandStart);
            assert!(commands.clone().all(|m| m.col == 3), "{what}: {marks:?}");
            assert_eq!(commands.count() * 2, marks.len(), "{what}: {marks:?}");
            for up in 0..term.history_len() as i32 + i32::from(rows) {
                let cell = &term.term.grid()[Line(i32::from(rows) - 1 - up)][Column(0)];
                assert_eq!(cell.underline_color(), None, "{what}: tag left on line {up}");
            }
        }
    }

    #[test]
    fn marks_stay_on_their_lines_as_the_full_history_scrolls() {
        let prompt = |n: usize| format!("\x1b]133;A\x07P{n}\r\nout {n}\r\nmore\r\n");
        let mut one_by_one = Terminal::new(20, 4, 6);
        let mut all_at_once = Terminal::new(20, 4, 6);
        let mut text = String::new();
        for n in 0..30 {
            one_by_one.feed(prompt(n).as_bytes());
            text.push_str(&prompt(n));
            if n == 1 {
                check(&mut one_by_one, "history filling");
            }
        }
        all_at_once.feed(text.as_bytes());
        assert_eq!(one_by_one.history_len(), 6);
        check(&mut one_by_one, "one feed per prompt");
        check(&mut all_at_once, "one feed");
        assert!(!one_by_one.marks().is_empty());
    }

    #[test]
    fn full_screen_programs_hide_marks() {
        let mut term = Terminal::new(20, 4, 10);
        term.feed(b"\x1b]133;A\x07P0\r\n");
        term.feed(b"\x1b[?1049h\x1b]133;A\x07full screen\r\n\r\n\r\n\r\n\r\n");
        assert!(term.marks().is_empty());
        term.feed(b"\x1b[?1049l");
        check(&mut term, "after the alternate screen");
        assert_eq!(term.marks().len(), 1);
    }
}
