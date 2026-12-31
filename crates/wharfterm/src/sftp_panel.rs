//! The SFTP side panel's model: which remote directory is shown, its
//! entries, the selection, and the paths to go to. No drawing and no
//! network here: the window asks for listings and hands the answers in.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};

use eframe::egui;
use wharfterm_core::sftp::{Entry, EntryKind};

/// `name` inside remote directory `dir`.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

/// The directory above `dir` (`/` stays `/`; a relative path goes to `.`).
pub fn parent(dir: &str) -> String {
    let dir = dir.trim_end_matches('/');
    match dir.rsplit_once('/') {
        Some(("", _)) => "/".to_owned(),
        Some((parent, _)) => parent.to_owned(),
        None if dir.is_empty() => "/".to_owned(),
        None => ".".to_owned(),
    }
}

/// The steps of an absolute path, each with the path it opens:
/// `/srv/www` gives `/`, `srv` (`/srv`), `www` (`/srv/www`).
pub fn crumbs(dir: &str) -> Vec<(String, String)> {
    let mut crumbs = vec![("/".to_owned(), "/".to_owned())];
    let mut path = String::new();
    for part in dir.split('/').filter(|part| !part.is_empty()) {
        path.push('/');
        path.push_str(part);
        crumbs.push((part.to_owned(), path.clone()));
    }
    crumbs
}

/// A size for people: `512 B`, `1.5 KiB`, `20.0 MiB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

/// What a key does while the listing has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    /// Up (`-1`) or Down (`1`); `true` extends the selection (Shift).
    Step(isize, bool),
    All,
    /// Open the folder or edit the file selected.
    Open,
    Delete,
    Rename,
    /// The folder above.
    Parent,
    Clear,
}

/// The listing's key for `key` with `modifiers`, if it has one: these keys
/// go to the listing, not to the terminal, while the listing has them.
pub fn list_key(key: egui::Key, modifiers: egui::Modifiers) -> Option<ListKey> {
    use egui::Key;
    let plain = !modifiers.command && !modifiers.alt && !modifiers.ctrl;
    let bare = plain && !modifiers.shift;
    let only_command = modifiers.command && !modifiers.alt && !modifiers.shift;
    Some(match key {
        Key::ArrowUp if plain => ListKey::Step(-1, modifiers.shift),
        Key::ArrowDown if plain => ListKey::Step(1, modifiers.shift),
        Key::A if only_command => ListKey::All,
        Key::Enter if bare => ListKey::Open,
        Key::Delete if bare => ListKey::Delete,
        Key::F2 if bare => ListKey::Rename,
        Key::Backspace if bare => ListKey::Parent,
        Key::Escape if bare => ListKey::Clear,
        _ => return None,
    })
}

/// The column the list is sorted by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortBy {
    #[default]
    Name,
    Size,
    Modified,
}

/// `a` against `b`: folders first, then by `sort` (names, ignoring case,
/// settle ties), the other way round if `descending`.
fn compare(a: &Entry, b: &Entry, sort: SortBy, descending: bool) -> Ordering {
    let folders = (b.kind == EntryKind::Dir).cmp(&(a.kind == EntryKind::Dir));
    let by = match sort {
        SortBy::Name => Ordering::Equal,
        SortBy::Size => a.size.cmp(&b.size),
        SortBy::Modified => a.modified.cmp(&b.modified),
    };
    let by = by
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name));
    folders.then(if descending { by.reverse() } else { by })
}

/// Unix permission bits as `ls` shows them: `rwxr-xr-x`.
pub fn mode_string(bits: u32) -> String {
    let mut text = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let part = bits >> shift;
        text.push(if part & 4 != 0 { 'r' } else { '-' });
        text.push(if part & 2 != 0 { 'w' } else { '-' });
        text.push(if part & 1 != 0 { 'x' } else { '-' });
    }
    text
}

/// What the panel shows.
#[derive(Debug, Default)]
pub struct Browser {
    /// The directory shown (absolute once the first listing came back).
    pub dir: String,
    /// The entries shown, in order (hidden ones left out unless asked).
    pub entries: Vec<Entry>,
    /// Every entry of the listing.
    all: Vec<Entry>,
    sort: SortBy,
    /// Sorted the other way round (folders still first).
    descending: bool,
    show_hidden: bool,
    /// The entries selected, by index into `entries`, in order.
    pub selected: BTreeSet<usize>,
    /// Where a Shift+click range starts: the last entry clicked alone.
    anchor: Option<usize>,
    /// The row last clicked, dragged to or moved to with the keyboard.
    cursor: Option<usize>,
    /// A drag over the rows under way: the row it started on and the
    /// selection it adds to.
    dragging: Option<(usize, BTreeSet<usize>)>,
    /// The directory being listed, if a listing is under way.
    pub loading: Option<String>,
    /// Why the last listing failed.
    pub error: Option<String>,
}

impl Browser {
    /// Ask for `dir`: returns the path to list, to be handed back to
    /// [`Browser::listed`] with the answer.
    pub fn go(&mut self, dir: String) -> String {
        self.loading = Some(dir.clone());
        dir
    }

    /// Go to the directory above.
    pub fn up(&mut self) -> String {
        self.go(parent(&self.dir))
    }

    /// The answer for listing `dir` (as given by `go`). Answers for a
    /// directory no longer asked for are dropped; a failed listing keeps
    /// what was shown.
    pub fn listed(&mut self, dir: &str, result: Result<(String, Vec<Entry>), String>) {
        if self.loading.as_deref() != Some(dir) {
            return;
        }
        self.loading = None;
        match result {
            Ok((absolute, entries)) => {
                self.dir = absolute;
                self.all = entries;
                self.entries.clear();
                self.arrange();
                self.selected.clear();
                self.anchor = None;
                self.cursor = None;
                self.dragging = None;
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// A click on entry `index`: alone it selects just that entry; with
    /// `toggle` (Ctrl, Cmd) it adds or removes it; with `range` (Shift) it
    /// selects from the last entry clicked alone to it.
    pub fn click(&mut self, index: usize, toggle: bool, range: bool) {
        if index >= self.entries.len() {
            return;
        }
        match (range, self.anchor) {
            (true, Some(anchor)) => {
                if !toggle {
                    self.selected.clear();
                }
                self.selected.extend(anchor.min(index)..=anchor.max(index));
            }
            _ if toggle => {
                if !self.selected.remove(&index) {
                    self.selected.insert(index);
                }
                self.anchor = Some(index);
            }
            _ => {
                self.selected = BTreeSet::from([index]);
                self.anchor = Some(index);
            }
        }
        self.cursor = Some(index);
    }

    /// Up (`-1`) or Down (`1`) from the row last clicked or moved to (from
    /// the first or last row if none); with `extend` (Shift) the selection
    /// runs from the anchor to the new row, else it is that row alone.
    pub fn step(&mut self, by: isize, extend: bool) {
        let Some(last) = self.entries.len().checked_sub(1) else {
            return;
        };
        let to = match self.cursor {
            Some(at) => at.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        if extend {
            let anchor = *self.anchor.get_or_insert(self.cursor.unwrap_or(to));
            self.selected = (anchor.min(to)..=anchor.max(to)).collect();
        } else {
            self.selected = BTreeSet::from([to]);
            self.anchor = Some(to);
        }
        self.cursor = Some(to);
    }

    /// The row last clicked, dragged to or moved to.
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// A right click: on an entry outside the selection, that entry alone
    /// becomes the selection (the menu then acts on it).
    pub fn right_click(&mut self, index: usize) {
        if !self.selected.contains(&index) {
            self.click(index, false, false);
        }
    }

    /// A press on entry `from` dragged to entry `to` (indexes past the end
    /// mean the last entry): the rows passed over become the selection;
    /// with `add` (Ctrl, Cmd, as held when the drag started) they join the
    /// selection there was before the drag. Ends with [`Browser::drag_end`].
    pub fn drag(&mut self, from: usize, to: usize, add: bool) {
        let Some(last) = self.entries.len().checked_sub(1) else {
            return;
        };
        let (from, to) = (from.min(last), to.min(last));
        let selected = &self.selected;
        let (from, base) = self
            .dragging
            .get_or_insert_with(|| (from, if add { selected.clone() } else { BTreeSet::new() }));
        let mut selection = base.clone();
        selection.extend((*from).min(to)..=(*from).max(to));
        self.anchor = Some(*from);
        self.cursor = Some(to);
        self.selected = selection;
    }

    /// The row a drag under way started on.
    pub fn drag_origin(&self) -> Option<usize> {
        self.dragging.as_ref().map(|(from, _)| *from)
    }

    /// The button was released: the selection stays.
    pub fn drag_end(&mut self) {
        self.dragging = None;
    }

    /// A click on a column's heading: sort by it, or the other way round
    /// if it already is. The selection stays on the same entries.
    pub fn sort_by(&mut self, sort: SortBy) {
        if self.sort == sort {
            self.descending = !self.descending;
        } else {
            (self.sort, self.descending) = (sort, false);
        }
        self.arrange();
    }

    /// The column sorted by, and whether the other way round.
    pub fn sorting(&self) -> (SortBy, bool) {
        (self.sort, self.descending)
    }

    /// Show the entries whose names start with a dot, or not (hidden ones
    /// leave the selection).
    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        self.arrange();
    }

    pub fn show_hidden(&self) -> bool {
        self.show_hidden
    }

    /// Fill `entries` from `all` (filtered and sorted), keeping the
    /// selection, anchor and cursor on the same names where shown.
    fn arrange(&mut self) {
        let name = |at: Option<usize>| at.and_then(|i| self.entries.get(i)).map(|e| e.name.clone());
        let (anchor, cursor) = (name(self.anchor), name(self.cursor));
        let selected: HashSet<&str> =
            self.selected.iter().filter_map(|&i| self.entries.get(i)).map(|e| &*e.name).collect();
        let visible = |entry: &&Entry| self.show_hidden || !entry.name.starts_with('.');
        let mut shown: Vec<Entry> = self.all.iter().filter(visible).cloned().collect();
        shown.sort_by(|a, b| compare(a, b, self.sort, self.descending));
        let find = |name: Option<String>| name.and_then(|n| shown.iter().position(|e| e.name == n));
        let (anchor, cursor) = (find(anchor), find(cursor));
        let picked = shown.iter().enumerate().filter(|(_, e)| selected.contains(&*e.name));
        let picked = picked.map(|(at, _)| at).collect();
        self.selected = picked;
        (self.anchor, self.cursor) = (anchor, cursor);
        self.entries = shown;
    }

    /// Nothing selected; the next Shift+click starts afresh.
    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.entries.len()).collect();
    }

    /// The selected entries with their remote paths.
    pub fn chosen(&self) -> Vec<(String, &Entry)> {
        let entries = self.selected.iter().filter_map(|&index| self.entries.get(index));
        entries.map(|entry| (join(&self.dir, &entry.name), entry)).collect()
    }
}

#[cfg(test)]
mod tests {
    use wharfterm_core::sftp::EntryKind;

    use super::*;

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry { name: name.into(), kind, size: 0, modified: None, permissions: None }
    }

    /// The remote paths of the selected entries.
    fn paths(browser: &Browser) -> Vec<String> {
        browser.chosen().into_iter().map(|(path, _)| path).collect()
    }

    #[test]
    fn joins_and_crumbs() {
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/etc", "hosts"), "/etc/hosts");
        assert_eq!(parent("/etc/ssh/"), "/etc");
        assert_eq!(parent("/etc"), "/");
        assert_eq!(parent("/"), "/");
        assert_eq!(parent("docs"), ".");
        let crumbs = crumbs("/srv/www");
        let expected = [("/", "/"), ("srv", "/srv"), ("www", "/srv/www")];
        let expected: Vec<(String, String)> =
            expected.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(crumbs, expected);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(human_size(20 * 1024 * 1024), "20.0 MiB");
        assert_eq!(human_size(u64::MAX), "16384.0 PiB");
    }

    #[test]
    fn browsing() {
        let mut browser = Browser::default();
        let first = browser.go(".".into());
        let entries = vec![entry("www", EntryKind::Dir), entry("notes.txt", EntryKind::File)];
        browser.listed(&first, Ok(("/srv".into(), entries)));
        assert_eq!((browser.dir.as_str(), browser.entries.len()), ("/srv", 2));

        browser.click(1, false, false);
        assert_eq!(paths(&browser), ["/srv/notes.txt"]);
        let www = browser.go("/srv/www".into());

        // An older answer arriving late is dropped; a failure keeps the view.
        browser.listed("/elsewhere", Ok(("/elsewhere".into(), Vec::new())));
        assert_eq!(browser.dir, "/srv");
        browser.listed(&www, Err("SFTP: permission denied".into()));
        assert_eq!((browser.dir.as_str(), browser.entries.len()), ("/srv", 2));
        assert_eq!(browser.error.as_deref(), Some("SFTP: permission denied"));
        assert_eq!(browser.loading, None);

        let up = browser.up();
        assert_eq!(up, "/");
        browser.listed(&up, Ok(("/".into(), vec![entry("srv", EntryKind::Dir)])));
        assert_eq!(
            (browser.dir.as_str(), browser.error.as_deref(), browser.selected.len()),
            ("/", None, 0)
        );
    }

    #[test]
    fn selecting_with_ctrl_and_shift() {
        let mut browser = Browser::default();
        let dir = browser.go(".".into());
        let names = ["a", "b", "c", "d", "e"];
        let entries = names.iter().map(|name| entry(name, EntryKind::File)).collect();
        browser.listed(&dir, Ok(("/x".into(), entries)));
        let picked = |browser: &Browser| browser.selected.iter().copied().collect::<Vec<_>>();

        browser.click(1, false, false);
        assert_eq!(picked(&browser), [1]);
        browser.click(3, false, true);
        assert_eq!(picked(&browser), [1, 2, 3], "shift: a range from the anchor");
        browser.click(0, false, true);
        assert_eq!(picked(&browser), [0, 1], "a new range replaces the old");
        browser.click(4, true, false);
        assert_eq!(picked(&browser), [0, 1, 4], "ctrl adds");
        browser.click(0, true, false);
        assert_eq!(picked(&browser), [1, 4], "ctrl removes");
        browser.click(2, true, true);
        assert_eq!(picked(&browser), [0, 1, 2, 4], "ctrl+shift adds a range from 0");

        browser.right_click(2);
        assert_eq!(picked(&browser), [0, 1, 2, 4], "inside the selection: kept");
        browser.right_click(3);
        assert_eq!(picked(&browser), [3]);
        assert_eq!(paths(&browser), ["/x/d"]);
        browser.select_all();
        assert_eq!(paths(&browser), ["/x/a", "/x/b", "/x/c", "/x/d", "/x/e"]);
        browser.click(9, false, false);
        assert_eq!(browser.selected.len(), 5, "out of range: ignored");
    }

    #[test]
    fn selecting_with_keys() {
        let mut browser = Browser::default();
        browser.step(1, false);
        assert_eq!(browser.cursor(), None, "no rows");
        let dir = browser.go(".".into());
        let entries = ["a", "b", "c", "d"].iter().map(|n| entry(n, EntryKind::File)).collect();
        browser.listed(&dir, Ok(("/x".into(), entries)));
        let picked = |browser: &Browser| browser.selected.iter().copied().collect::<Vec<_>>();

        browser.step(-1, false);
        assert_eq!(
            (picked(&browser), browser.cursor()),
            (vec![3], Some(3)),
            "up starts at the end"
        );
        browser.clear();
        browser.step(1, false);
        assert_eq!(picked(&browser), [0], "down starts at the top");
        browser.step(-1, false);
        assert_eq!(picked(&browser), [0], "stops at the top");
        browser.click(1, false, false);
        browser.step(1, true);
        browser.step(1, true);
        assert_eq!(picked(&browser), [1, 2, 3], "shift extends from the anchor");
        browser.step(1, true);
        browser.step(-1, true);
        assert_eq!(picked(&browser), [1, 2], "stops at the end, then shrinks");
        browser.step(-1, true);
        browser.step(-1, true);
        assert_eq!(picked(&browser), [0, 1], "past the anchor it turns round");
        browser.step(1, false);
        assert_eq!(picked(&browser), [1], "a plain step selects one row");
    }

    #[test]
    fn sorting_and_hidden_files() {
        let mut browser = Browser::default();
        let dir = browser.go(".".into());
        let at = |seconds| Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds));
        let file =
            |name: &str, size, modified| Entry { size, modified, ..entry(name, EntryKind::File) };
        let entries = vec![
            file("b.txt", 30, at(100)),
            entry("zeta", EntryKind::Dir),
            file(".profile", 5, at(50)),
            file("A.log", 10, at(300)),
            entry(".cache", EntryKind::Dir),
            file("c.bin", 20, at(200)),
        ];
        browser.listed(&dir, Ok(("/home/me".into(), entries)));
        let names = |browser: &Browser| {
            browser.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(names(&browser), "zeta A.log b.txt c.bin", "dotfiles hidden, case ignored");
        assert_eq!(browser.sorting(), (SortBy::Name, false));

        browser.click(2, false, false);
        browser.sort_by(SortBy::Size);
        assert_eq!(names(&browser), "zeta A.log c.bin b.txt", "folders stay first");
        assert_eq!(paths(&browser), ["/home/me/b.txt"], "the selection follows the entry");
        browser.sort_by(SortBy::Size);
        assert_eq!(
            (names(&browser), browser.sorting()),
            ("zeta b.txt c.bin A.log".into(), (SortBy::Size, true))
        );
        browser.sort_by(SortBy::Modified);
        assert_eq!(names(&browser), "zeta b.txt c.bin A.log");
        browser.sort_by(SortBy::Name);
        browser.sort_by(SortBy::Name);
        assert_eq!(names(&browser), "zeta c.bin b.txt A.log", "names reversed");

        browser.sort_by(SortBy::Name);
        browser.set_show_hidden(true);
        assert!(browser.show_hidden());
        assert_eq!(names(&browser), ".cache zeta .profile A.log b.txt c.bin");
        assert_eq!(paths(&browser), ["/home/me/b.txt"]);
        browser.select_all();
        browser.set_show_hidden(false);
        assert_eq!(browser.selected.len(), 4, "hidden entries leave the selection");
        assert_eq!(mode_string(0o755), "rwxr-xr-x");
        assert_eq!(mode_string(0o640), "rw-r-----");
    }

    #[test]
    fn list_keys() {
        use egui::{Key, Modifiers};
        assert_eq!(list_key(Key::ArrowDown, Modifiers::NONE), Some(ListKey::Step(1, false)));
        assert_eq!(list_key(Key::ArrowUp, Modifiers::SHIFT), Some(ListKey::Step(-1, true)));
        assert_eq!(list_key(Key::ArrowUp, Modifiers::ALT), None);
        assert_eq!(list_key(Key::A, Modifiers::COMMAND), Some(ListKey::All));
        assert_eq!(list_key(Key::A, Modifiers::NONE), None, "typing goes to the terminal");
        assert_eq!(list_key(Key::Enter, Modifiers::NONE), Some(ListKey::Open));
        assert_eq!(list_key(Key::Delete, Modifiers::NONE), Some(ListKey::Delete));
        assert_eq!(list_key(Key::F2, Modifiers::NONE), Some(ListKey::Rename));
        assert_eq!(list_key(Key::Backspace, Modifiers::NONE), Some(ListKey::Parent));
        assert_eq!(list_key(Key::Escape, Modifiers::NONE), Some(ListKey::Clear));
        assert_eq!(list_key(Key::Escape, Modifiers::CTRL), None);
        assert_eq!(list_key(Key::C, Modifiers::CTRL), None, "Ctrl+C still reaches the shell");
    }

    #[test]
    fn selecting_by_dragging() {
        let mut browser = Browser::default();
        browser.drag(0, 3, false);
        assert!(browser.selected.is_empty() && browser.drag_origin().is_none(), "no rows");
        let dir = browser.go(".".into());
        let names = ["a", "b", "c", "d", "e", "f"];
        let entries = names.iter().map(|name| entry(name, EntryKind::File)).collect();
        browser.listed(&dir, Ok(("/x".into(), entries)));
        let picked = |browser: &Browser| browser.selected.iter().copied().collect::<Vec<_>>();

        browser.click(5, false, false);
        browser.drag(1, 3, false);
        assert_eq!(picked(&browser), [1, 2, 3], "a plain drag replaces the selection");
        browser.drag(1, 0, false);
        assert_eq!(picked(&browser), [0, 1], "dragging back up shrinks it");
        assert_eq!(browser.drag_origin(), Some(1));
        browser.drag_end();
        assert_eq!((picked(&browser), browser.drag_origin()), (vec![0, 1], None));

        browser.drag(4, 99, true);
        assert_eq!(picked(&browser), [0, 1, 4, 5], "ctrl: added; past the end is the last");
        browser.drag(4, 3, false);
        assert_eq!(picked(&browser), [0, 1, 3, 4], "add is fixed when the drag starts");
        browser.drag_end();
        browser.click(2, false, true);
        assert_eq!(picked(&browser), [2, 3, 4], "shift+click ranges from the drag's start");
        browser.clear();
        browser.click(1, false, true);
        assert_eq!(picked(&browser), [1], "cleared: shift+click has no anchor, picks one");

        browser.drag(0, 2, false);
        assert_eq!(browser.cursor(), Some(2));
        let up = browser.up();
        browser.listed(&up, Ok(("/".into(), Vec::new())));
        assert_eq!(browser.drag_origin(), None, "a new listing ends the drag");
    }
}
