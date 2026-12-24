//! The window's tabs, without the toolkit: an ordered list with one active
//! tab, where new tabs open after the active one and closing a tab activates
//! its right neighbour (or the left one at the end), as browsers do.

/// One tab: what it shows and the name the user gave it, if any.
#[derive(Debug)]
pub struct Tab<T> {
    pub item: T,
    /// A name set by the user; it wins over the program's title.
    pub name: Option<String>,
}

impl<T> Tab<T> {
    /// The label of the tab: the user's name, else the program's title,
    /// else `fallback`.
    pub fn label(&self, title: Option<&str>, fallback: &str) -> String {
        let label = self.name.as_deref().or(title).unwrap_or(fallback);
        label.to_owned()
    }
}

/// The tabs of a window. Never empty while open: closing the last tab
/// leaves it empty, which tells the window to close.
#[derive(Debug)]
pub struct Tabs<T> {
    tabs: Vec<Tab<T>>,
    active: usize,
}

impl<T> Tabs<T> {
    /// Tabs holding just `first`, active.
    pub fn new(first: T) -> Tabs<T> {
        Tabs { tabs: vec![Tab { item: first, name: None }], active: 0 }
    }

    /// No tabs at all.
    pub fn empty() -> Tabs<T> {
        Tabs { tabs: Vec::new(), active: 0 }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// Index of the active tab (meaningless when empty).
    pub fn active(&self) -> usize {
        self.active
    }

    /// The active tab, unless there are none.
    pub fn current(&self) -> Option<&Tab<T>> {
        self.tabs.get(self.active)
    }

    pub fn current_mut(&mut self) -> Option<&mut Tab<T>> {
        self.tabs.get_mut(self.active)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tab<T>> {
        self.tabs.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Tab<T>> {
        self.tabs.iter_mut()
    }

    /// Open `item` right after the active tab and make it active.
    pub fn open(&mut self, item: T) {
        let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.tabs.insert(at, Tab { item, name: None });
        self.active = at;
    }

    /// Activate tab `index` (ignored when out of range).
    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// Activate the next tab (`forward`) or the previous one, wrapping.
    pub fn cycle(&mut self, forward: bool) {
        let len = self.tabs.len();
        if len > 0 {
            let step = if forward { 1 } else { len - 1 };
            self.active = (self.active + step) % len;
        }
    }

    /// Remove tab `index` and return its item. The active tab stays the
    /// same tab; if it was the one removed, its right neighbour (or the new
    /// last tab) becomes active.
    pub fn close(&mut self, index: usize) -> Option<T> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if index < self.active || (self.active == self.tabs.len() && self.active > 0) {
            self.active -= 1;
        }
        Some(tab.item)
    }

    /// Remove every tab for which `done` is true, returning their items.
    pub fn close_where(&mut self, mut done: impl FnMut(&T) -> bool) -> Vec<T> {
        let mut closed = Vec::new();
        let mut index = 0;
        while index < self.tabs.len() {
            if done(&self.tabs[index].item) {
                closed.extend(self.close(index));
            } else {
                index += 1;
            }
        }
        closed
    }

    /// Move tab `from` to position `to` (clamped), keeping it active if it was.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() {
            return;
        }
        let to = to.min(self.tabs.len() - 1);
        let active = self.active;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = if active == from {
            to
        } else if from < active && active <= to {
            active - 1
        } else if to <= active && active < from {
            active + 1
        } else {
            active
        };
    }

    /// Set (or with `None` clear) the user's name for tab `index`. Blank
    /// names clear it too.
    pub fn rename(&mut self, index: usize, name: Option<String>) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.name = name.filter(|name| !name.trim().is_empty());
        }
    }
}

/// Where tab `from` lands when dropped at `x`, given the horizontal centre
/// of every tab: after each other tab whose centre is left of `x`. The
/// result is an index for `Tabs::move_tab`.
pub fn drop_index(centres: &[f32], from: usize, x: f32) -> usize {
    centres.iter().enumerate().filter(|&(index, &centre)| index != from && centre < x).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_dragged_tab() {
        let centres = [10.0, 30.0, 50.0, 70.0];
        // Tab 0 dropped between the centres of tabs 2 and 3.
        assert_eq!(drop_index(&centres, 0, 60.0), 2);
        // Dropped right of everything: last; left of everything: first.
        assert_eq!(drop_index(&centres, 1, 99.0), 3);
        assert_eq!(drop_index(&centres, 3, 0.0), 0);
        // Dropped near where it was: stays.
        assert_eq!(drop_index(&centres, 2, 45.0), 2);
        let mut tabs = Tabs::new('a');
        for item in ['b', 'c', 'd'] {
            tabs.open(item);
        }
        tabs.move_tab(0, drop_index(&centres, 0, 60.0));
        assert_eq!(items(&tabs), "bcad");
    }

    fn items(tabs: &Tabs<char>) -> String {
        tabs.iter().map(|tab| tab.item).collect()
    }

    fn abc() -> Tabs<char> {
        let mut tabs = Tabs::new('a');
        tabs.open('b');
        tabs.open('c');
        tabs
    }

    #[test]
    fn new_tabs_open_after_the_active_one() {
        let mut tabs = abc();
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("abc", 2));
        tabs.select(0);
        tabs.open('d');
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("adbc", 1));
        assert_eq!(tabs.current().map(|tab| tab.item), Some('d'));
        tabs.select(9);
        assert_eq!(tabs.active(), 1);
    }

    #[test]
    fn cycling_wraps() {
        let mut tabs = abc();
        tabs.cycle(true);
        assert_eq!(tabs.active(), 0);
        tabs.cycle(false);
        assert_eq!(tabs.active(), 2);
        tabs.cycle(false);
        assert_eq!(tabs.active(), 1);
    }

    #[test]
    fn closing_keeps_or_hands_over_the_active_tab() {
        // Closing the active tab activates its right neighbour.
        let mut tabs = abc();
        tabs.select(1);
        assert_eq!(tabs.close(1), Some('b'));
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("ac", 1));
        // ... or the left one at the end.
        assert_eq!(tabs.close(1), Some('c'));
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("a", 0));
        // Closing a tab left of the active one keeps the active tab.
        let mut tabs = abc();
        tabs.close(0);
        assert_eq!(tabs.current().map(|tab| tab.item), Some('c'));
        // A tab to the right does not move it either.
        tabs.select(0);
        tabs.close(1);
        assert_eq!(tabs.current().map(|tab| tab.item), Some('b'));
        assert_eq!(tabs.close(5), None);
        assert_eq!(tabs.close(0), Some('b'));
        assert!(tabs.is_empty() && tabs.current().is_none());
        tabs.open('z');
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("z", 0));
    }

    #[test]
    fn closing_finished_tabs() {
        let mut tabs = abc();
        tabs.open('d');
        tabs.select(2);
        let closed = tabs.close_where(|item| *item == 'a' || *item == 'd');
        assert_eq!(closed, vec!['a', 'd']);
        assert_eq!(tabs.current().map(|tab| tab.item), Some('c'));
        assert_eq!(tabs.len(), 2);
    }

    #[test]
    fn moving_keeps_the_active_tab() {
        let mut tabs = abc();
        tabs.open('d');
        tabs.select(1);
        tabs.move_tab(1, 3);
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("acdb", 3));
        tabs.move_tab(0, 9);
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("cdba", 2));
        tabs.move_tab(3, 0);
        assert_eq!((items(&tabs).as_str(), tabs.active()), ("acdb", 3));
        tabs.move_tab(9, 0);
        assert_eq!(items(&tabs), "acdb");
    }

    #[test]
    fn labels_prefer_the_users_name() {
        let mut tabs = Tabs::new('a');
        let label = |tabs: &Tabs<char>, title| tabs.current().unwrap().label(title, "Shell");
        assert_eq!(label(&tabs, None), "Shell");
        assert_eq!(label(&tabs, Some("vim")), "vim");
        tabs.rename(0, Some("logs".to_owned()));
        assert_eq!(label(&tabs, Some("vim")), "logs");
        tabs.rename(0, Some("  ".to_owned()));
        assert_eq!(label(&tabs, Some("vim")), "vim");
    }
}
