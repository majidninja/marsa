//! Broadcast input: which panes receive what is typed or pasted into the focused one.
//!
//! The window asks [`Broadcast::targets`] where input goes.

use std::collections::BTreeSet;

/// A pane's identity, stable while it lives (positions in tabs and splits are not); the
/// window hands them out and never reuses one.
pub type PaneId = u64;

/// Where typed input and pastes go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Mode {
    /// Only the focused pane.
    #[default]
    Off,
    /// Every pane of the focused pane's tab.
    Tab,
    /// Every pane of every tab.
    AllTabs,
    /// The picked panes, when the focused pane is one of them.
    Picked(BTreeSet<PaneId>),
}

/// The broadcast setting of one window.
#[derive(Debug, Default)]
pub struct Broadcast {
    mode: Mode,
}

impl Broadcast {
    pub fn mode(&self) -> &Mode {
        &self.mode
    }

    /// Switch to `mode`; an empty pick switches broadcasting off.
    pub fn set(&mut self, mode: Mode) {
        self.mode = match mode {
            Mode::Picked(set) if set.is_empty() => Mode::Off,
            mode => mode,
        };
    }

    pub fn is_on(&self) -> bool {
        self.mode != Mode::Off
    }

    /// Add `pane` to the picked set, or take it out; other modes start a new pick.
    pub fn toggle_pick(&mut self, pane: PaneId) {
        let mut set = match std::mem::take(&mut self.mode) {
            Mode::Picked(set) => set,
            _ => BTreeSet::new(),
        };
        if !set.remove(&pane) {
            set.insert(pane);
        }
        self.set(Mode::Picked(set));
    }

    /// Keep only picked panes that still exist: closed panes drop out.
    pub fn retain(&mut self, live: &[PaneId]) {
        if let Mode::Picked(set) = &mut self.mode {
            set.retain(|pane| live.contains(pane));
            if set.is_empty() {
                self.mode = Mode::Off;
            }
        }
    }

    /// Whether `pane` shows the broadcast marker while `tab` (the focused tab's panes) is shown.
    pub fn marks(&self, pane: PaneId, tab: &[PaneId]) -> bool {
        match &self.mode {
            Mode::Off => false,
            Mode::Tab => tab.contains(&pane) && tab.len() > 1,
            Mode::AllTabs => true,
            Mode::Picked(set) => set.contains(&pane),
        }
    }

    /// The panes that receive input typed into `focused`: `focused` first, then the others
    /// in the order of `tab` (the focused tab's panes) or `all` (every pane, tab by tab).
    pub fn targets(&self, focused: PaneId, tab: &[PaneId], all: &[PaneId]) -> Vec<PaneId> {
        let others: Vec<PaneId> = match &self.mode {
            Mode::Off => Vec::new(),
            Mode::Tab => tab.to_vec(),
            Mode::AllTabs => all.to_vec(),
            Mode::Picked(set) if set.contains(&focused) => {
                all.iter().copied().filter(|pane| set.contains(pane)).collect()
            }
            Mode::Picked(_) => Vec::new(),
        };
        let mut targets = vec![focused];
        targets.extend(others.into_iter().filter(|&pane| pane != focused));
        targets
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u64) -> Vec<PaneId> {
        (1..=n).collect()
    }

    #[test]
    fn off_sends_only_to_the_focused_pane() {
        let p = ids(3);
        let broadcast = Broadcast::default();
        assert!(!broadcast.is_on());
        assert_eq!(broadcast.targets(p[1], &p[..2], &p), vec![p[1]]);
        assert!(!broadcast.marks(p[1], &p[..2]));
    }

    #[test]
    fn tab_sends_to_the_focused_tab_with_the_focused_pane_first() {
        let p = ids(4);
        let mut broadcast = Broadcast::default();
        broadcast.set(Mode::Tab);
        assert_eq!(broadcast.targets(p[1], &p[..3], &p), vec![p[1], p[0], p[2]]);
        assert!(broadcast.marks(p[0], &p[..3]));
        assert!(!broadcast.marks(p[3], &p[..3]));
        // A tab with a single pane has nothing to broadcast to: no marker.
        assert!(!broadcast.marks(p[3], &p[3..]));
        assert_eq!(broadcast.targets(p[3], &p[3..], &p), vec![p[3]]);
    }

    #[test]
    fn all_tabs_sends_everywhere() {
        let p = ids(4);
        let mut broadcast = Broadcast::default();
        broadcast.set(Mode::AllTabs);
        assert_eq!(broadcast.targets(p[2], &p[2..], &p), vec![p[2], p[0], p[1], p[3]]);
        assert!(broadcast.marks(p[0], &p[2..]));
    }

    #[test]
    fn picked_panes_receive_only_from_each_other() {
        let p = ids(4);
        let mut broadcast = Broadcast::default();
        broadcast.toggle_pick(p[3]);
        broadcast.toggle_pick(p[0]);
        assert_eq!(broadcast.targets(p[3], &p[3..], &p), vec![p[3], p[0]]);
        // Typing into a pane outside the pick stays in that pane.
        assert_eq!(broadcast.targets(p[1], &p[..2], &p), vec![p[1]]);
        assert!(broadcast.marks(p[3], &p[..2]));
        assert!(!broadcast.marks(p[1], &p[..2]));
        broadcast.toggle_pick(p[3]);
        assert_eq!(broadcast.mode(), &Mode::Picked(BTreeSet::from([p[0]])));
        broadcast.toggle_pick(p[0]);
        assert_eq!(broadcast.mode(), &Mode::Off);
    }

    #[test]
    fn picking_replaces_another_mode() {
        let p = ids(2);
        let mut broadcast = Broadcast::default();
        broadcast.set(Mode::AllTabs);
        broadcast.toggle_pick(p[1]);
        assert_eq!(broadcast.mode(), &Mode::Picked(BTreeSet::from([p[1]])));
        broadcast.set(Mode::Picked(BTreeSet::new()));
        assert_eq!(broadcast.mode(), &Mode::Off);
    }

    #[test]
    fn closed_panes_drop_out() {
        let p = ids(3);
        let mut broadcast = Broadcast::default();
        broadcast.toggle_pick(p[0]);
        broadcast.toggle_pick(p[1]);
        broadcast.toggle_pick(p[2]);
        broadcast.retain(&[p[0], p[2]]);
        assert_eq!(broadcast.targets(p[0], &p, &p), vec![p[0], p[2]]);
        broadcast.retain(&[p[2]]);
        assert_eq!(broadcast.mode(), &Mode::Picked(BTreeSet::from([p[2]])));
        broadcast.retain(&[]);
        assert!(!broadcast.is_on());
        // Other modes are left alone.
        broadcast.set(Mode::Tab);
        broadcast.retain(&[]);
        assert_eq!(broadcast.mode(), &Mode::Tab);
    }
}
