//! tmux's windows as tabs. A pane whose session runs `tmux -CC` stays as it
//! is (it carries tmux's words); beside it, every tmux window is a tab and
//! every pane in it a pane, divided the way tmux says.

use std::collections::HashMap;

use wharfterm_core::tmux::{Cell, Control, Window};

use super::*;

/// The command that opens the tmux session used last, or a new one.
pub const START: &str = "tmux -CC attach || tmux -CC new-session\r";

/// Which tmux pane a pane here shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TmuxPane {
    /// The pane here (its id) whose session carries tmux.
    pub carrier: u64,
    pub window: u32,
    pub pane: u32,
    /// Where tmux put it.
    pub cell: Cell,
}

impl TmuxPane {
    /// Its place in a tab whose text starts at `origin`.
    pub fn rect(&self, origin: egui::Pos2, cell: egui::Vec2) -> egui::Rect {
        let at = |cols: u16, rows: u16| egui::vec2(f32::from(cols), f32::from(rows)) * cell;
        let place = self.cell;
        egui::Rect::from_min_size(origin + at(place.x, place.y), at(place.cols, place.rows))
    }

    /// Where its scrollbar goes: the column between it and the next pane,
    /// or the edge of the tab (`full`).
    pub fn strip(&self, full: egui::Rect, cell: egui::Vec2) -> egui::Rect {
        let rect = self.rect(full.min, cell);
        let edge = scrollbar::split(full).1;
        let right =
            if edge.min.x - rect.max.x < 2.0 * cell.x { edge.max.x } else { rect.max.x + cell.x };
        let left = if right == edge.max.x { edge.min.x.max(rect.max.x) } else { rect.max.x };
        egui::Rect::from_min_max(egui::pos2(left, rect.min.y), egui::pos2(right, rect.max.y))
    }
}

/// What of a carrier's tmux is on show.
#[derive(Default)]
pub struct Shown {
    windows: Vec<Window>,
    active: Option<u32>,
    /// The room told to tmux, in cells.
    room: (u16, u16),
    /// The pane last made tmux's current one.
    told: Option<u32>,
    /// Panes not in sight: hidden behind a zoomed one.
    aside: HashMap<u32, Term>,
}

/// Closing a tmux pane ends what runs in it: asked first.
pub struct Ask {
    carrier: u64,
    panes: Vec<u32>,
    name: String,
}

impl App {
    fn control(&self, carrier: u64) -> Option<Control> {
        let mut terms = self.tabs.iter().flat_map(|tab| tab.item.leaves());
        terms.find(|term| term.id == carrier)?.pane.tmux()
    }

    /// The tmux pane with the focus in tab `index`, with its tmux.
    fn tmux_at(&self, index: usize) -> Option<(TmuxPane, Control)> {
        let pane = self.tabs.iter().nth(index)?.item.focused()?.tmux?;
        Some((pane, self.control(pane.carrier)?))
    }

    /// Make the tabs what tmux says they are.
    pub(super) fn follow_tmux(&mut self, ctx: &egui::Context) {
        let terms = self.tabs.iter().flat_map(|tab| tab.item.leaves());
        let carriers: Vec<(u64, Control)> =
            terms.filter_map(|term| Some((term.id, term.pane.tmux()?))).collect();
        // tmux left, or the session that carried it is gone: so are its tabs.
        let gone = |carrier: u64| !carriers.iter().any(|(id, _)| *id == carrier);
        if self.tmux.keys().any(|carrier| gone(*carrier)) {
            self.tmux.retain(|carrier, _| !gone(*carrier));
            for tab in self.tabs.iter_mut() {
                let left = |term: &Term| term.tmux.is_some_and(|pane| gone(pane.carrier));
                drop(tab.item.close_where(left));
            }
            drop(self.tabs.close_where(Layout::is_empty));
        }
        for (carrier, control) in carriers {
            self.follow_one(ctx, carrier, &control);
        }
    }

    fn follow_one(&mut self, ctx: &egui::Context, carrier: u64, control: &Control) {
        let (windows, active, sessions) = {
            let mut state = control.state();
            if !state.ready {
                return;
            }
            (state.windows.clone(), state.active_window, std::mem::take(&mut state.sessions))
        };
        let shown = self.tmux.entry(carrier).or_default();
        if shown.windows == windows && shown.active == active && sessions.is_empty() {
            return;
        }
        let before = std::mem::replace(&mut shown.windows, windows.clone());
        let was_active = shown.active;
        if shown.room == (0, 0) {
            shown.room = self.size;
            control.resize(self.size.0, self.size.1);
        }

        // Every pane at hand, from the tabs and aside, new ones included.
        let mut terms: HashMap<u32, Term> = std::mem::take(&mut shown.aside);
        let mut tabs: HashMap<u32, usize> = HashMap::new();
        let mut focused: HashMap<u32, u32> = HashMap::new();
        let mut last = 0;
        let mut origin = Origin::LocalShell;
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if let Some(term) = tab.item.leaves().iter().find(|term| term.id == carrier) {
                (last, origin) = (last.max(index), term.origin.clone());
            }
            let ours = |term: &Term| term.tmux.is_some_and(|pane| pane.carrier == carrier);
            let Some(pane) = tab.item.focused().filter(|term| ours(term)).and_then(|t| t.tmux)
            else {
                continue;
            };
            last = last.max(index);
            tabs.insert(pane.window, index);
            focused.insert(pane.window, pane.pane);
            for term in tab.item.close_where(ours) {
                if let Some(pane) = term.tmux {
                    terms.insert(pane.pane, term);
                }
            }
        }
        for (pane, session) in sessions {
            let place = windows.iter().find(|window| window.panes.contains(&pane));
            let Some(place) = place else { continue };
            let cell = place.shown.iter().find(|cell| cell.pane == pane);
            let whole = Cell { pane, x: 0, y: 0, cols: place.cols, rows: place.rows };
            let cell = cell.copied().unwrap_or(whole);
            let size = (cell.cols, cell.rows);
            let mut term = Term::new(session, origin.clone(), &self.runtime, ctx, size, None);
            // tmux answers the programs' questions itself.
            term.pane.keep_quiet();
            term.tmux = Some(TmuxPane { carrier, window: place.id, pane, cell });
            terms.insert(pane, term);
        }

        for window in &windows {
            let mut panes = Vec::new();
            for cell in &window.shown {
                let Some(mut term) = terms.remove(&cell.pane) else { continue };
                let place = (window.id, cell.pane);
                term.tmux = Some(TmuxPane { carrier, window: place.0, pane: place.1, cell: *cell });
                let part = |at: u16, of: u16| -> f32 { f32::from(at) / f32::from(of.max(1)) };
                let rect = split::Rect {
                    x: part(cell.x, window.cols),
                    y: part(cell.y, window.rows),
                    w: part(cell.cols, window.cols),
                    h: part(cell.rows, window.rows),
                };
                panes.push((term, rect));
            }
            if panes.is_empty() {
                continue;
            }
            // The focus stays where the user put it, unless tmux moved it.
            let known = before.iter().find(|known| known.id == window.id);
            let moved = known.is_none_or(|known| known.active_pane != window.active_pane);
            let mut focus = focused.get(&window.id).copied().filter(|_| !moved);
            focus = focus.or(window.active_pane);
            let mut layout = Layout::placed(panes);
            let at = layout.leaves().iter().position(|term| term.tmux.map(|p| p.pane) == focus);
            layout.set_focus(at.unwrap_or(0));
            let index = match tabs.get(&window.id) {
                Some(index) => *index,
                None => {
                    let current = self.tabs.active();
                    self.tabs.select(last);
                    self.tabs.open(Layout::empty());
                    last = self.tabs.active();
                    // Those after it moved on by one.
                    for index in tabs.values_mut().filter(|index| **index >= last) {
                        *index += 1;
                    }
                    self.tabs.select(if current >= last { current + 1 } else { current });
                    last
                }
            };
            if let Some(tab) = self.tabs.iter_mut().nth(index) {
                tab.item = layout;
            }
            if known.is_none_or(|known| known.name != window.name) {
                self.tabs.rename(index, Some(window.name.clone()));
            }
            tabs.insert(window.id, index);
        }
        // What tmux made the current window (a new one) comes to the front.
        if active != was_active
            && let Some(index) = active.and_then(|window| tabs.get(&window))
        {
            self.tabs.select(*index);
            self.home_shown = false;
            self.tab_in_view = None;
        }
        // A pane that is in no window is about to close; the others wait.
        terms.retain(|pane, _| windows.iter().any(|window| window.panes.contains(pane)));
        if let Some(shown) = self.tmux.get_mut(&carrier) {
            // tmux names a new window before it lists it: not seen yet then.
            if active.is_none_or(|window| tabs.contains_key(&window)) {
                shown.active = active;
            }
            shown.aside = terms;
        }
        drop(self.tabs.close_where(Layout::is_empty));
        self.tab_count = self.tabs.len();
    }

    /// Tell tmux of the tab on show how much room there is and which pane
    /// has the focus.
    pub(super) fn tell_tmux(&mut self) {
        let Some((pane, control)) = self.tmux_at(self.tabs.active()) else { return };
        let room = self.size;
        let Some(shown) = self.tmux.get_mut(&pane.carrier) else { return };
        if shown.room != room {
            shown.room = room;
            control.resize(room.0, room.1);
        }
        let window = shown.windows.iter().find(|window| window.id == pane.window);
        let current = window.and_then(|window| window.active_pane);
        if current != Some(pane.pane) && shown.told != Some(pane.pane) {
            shown.told = Some(pane.pane);
            control.select_pane(pane.pane);
        } else if current == Some(pane.pane) {
            shown.told = None;
        }
    }

    /// Type the command that opens tmux's windows as tabs in the focused pane.
    pub(super) fn start_tmux(&mut self) {
        let term = self.tabs.current().and_then(|tab| tab.item.focused());
        let Some(term) = term.filter(|_| !self.home_shown) else {
            self.notice = Some("Open a session first: tmux runs in it".to_owned());
            return;
        };
        if term.tmux.is_some() || term.pane.tmux().is_some() {
            self.notice = Some("tmux's windows are tabs already".to_owned());
        } else if term.pane.with_screen(|screen| screen.modes().alt_screen) {
            self.notice = Some("Something runs in this pane: tmux starts at a prompt".to_owned());
        } else {
            term.pane.send(START);
        }
    }

    /// What a tab action means in a tmux tab, which tmux carries out. False
    /// when it is an ordinary one.
    pub(super) fn tmux_action(&mut self, action: &TabAction) -> bool {
        let index = match action {
            TabAction::Duplicate(index) | TabAction::Reconnect(index) => *index,
            _ => self.tabs.active(),
        };
        let Some((pane, control)) = self.tmux_at(index) else { return false };
        match action {
            TabAction::Duplicate(_) => control.new_window(),
            TabAction::Split(axis) => control.split(pane.pane, *axis == Axis::Horizontal),
            TabAction::Close => return self.ask_tmux_close(index, false),
            TabAction::Resize(direction) => {
                let (flag, cells) = match direction {
                    Direction::Left => ('L', 4),
                    Direction::Right => ('R', 4),
                    Direction::Up => ('U', 2),
                    Direction::Down => ('D', 2),
                };
                control.resize_pane(pane.pane, flag, cells);
            }
            TabAction::Reconnect(_) => {
                self.notice = Some("Reconnect the tab tmux was started in".to_owned());
            }
            _ => return false,
        }
        true
    }

    /// Ask before closing tab `index` (`whole`) or its focused pane; false
    /// when it is not tmux's.
    pub(super) fn ask_tmux_close(&mut self, index: usize, whole: bool) -> bool {
        let Some((pane, _)) = self.tmux_at(index) else { return false };
        let windows = self.tmux.get(&pane.carrier).map(|shown| &shown.windows);
        let window = windows.and_then(|all| all.iter().find(|window| window.id == pane.window));
        let Some(window) = window else { return false };
        let panes = if whole { window.panes.clone() } else { vec![pane.pane] };
        self.tmux_ask = Some(Ask { carrier: pane.carrier, panes, name: window.name.clone() });
        true
    }

    /// Tab `index` got a new name here: tmux's window gets it too.
    pub(super) fn tmux_renamed(&mut self, index: usize, name: &str) {
        if let Some((pane, control)) = self.tmux_at(index) {
            control.rename_window(pane.window, name);
        }
    }

    pub(super) fn tmux_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.tmux_ask else { return };
        let Some(control) = self.control(ask.carrier) else {
            self.tmux_ask = None;
            return;
        };
        let (mut end, mut detach) = (false, false);
        let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Window::new("Close in tmux")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                ui.label(match ask.panes.len() {
                    1 => format!("What runs in this pane of \"{}\" ends with it.", ask.name),
                    n => format!("What runs in the {n} panes of \"{}\" ends with them.", ask.name),
                });
                ui.label("Detach closes all of tmux's tabs here and leaves everything running.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    end = ui.button("End it").clicked();
                    detach = ui.button("Detach").clicked();
                    cancel |= ui.button("Cancel").clicked();
                });
            });
        if end {
            for pane in &ask.panes {
                control.kill_pane(*pane);
            }
        }
        if detach {
            // Where the user was is where tmux opens next time.
            if let Some((pane, _)) = self.tmux_at(self.tabs.active()) {
                control.select_window(pane.window);
            }
            control.detach();
        }
        if end || detach || cancel {
            self.tmux_ask = None;
        }
    }
}
