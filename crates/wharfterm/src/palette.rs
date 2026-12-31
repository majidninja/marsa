//! The command palette: every window action by name, filtered as you type.
//!
//! Matching ignores case and takes the typed letters in order, not
//! necessarily side by side ("spl si" finds "Split side by side"). Labels
//! where the letters start words or follow each other come first; equal
//! scores keep the list's order.

/// An action the palette can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NewTab,
    ClosePane,
    NextTab,
    PreviousTab,
    MoveTabLeft,
    MoveTabRight,
    DuplicateTab,
    ReconnectTab,
    RenameTab,
    SplitSideBySide,
    SplitAboveBelow,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    DividerLeft,
    DividerRight,
    DividerUp,
    DividerDown,
    SessionTree,
    NewProfile,
    Find,
    Copy,
    Paste,
    LogRaw,
    LogText,
    StopLog,
    BrowseFiles,
    SendXmodem,
    SendYmodem,
    ReceiveYmodem,
    SendZmodem,
    ReceiveZmodem,
    BroadcastTab,
    BroadcastAll,
    BroadcastPick,
    BroadcastOff,
    EditSnippets,
    RecordMacro,
    StopMacro,
    EditHighlights,
    Tunnels,
    NewSshKey,
    /// tmux's windows as tabs.
    Tmux,
    /// Lock the window until the password is typed.
    Lock,
    Appearance,
    MiftahPasswords,
    Timestamps,
    OutputColors,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    HexView,
    SendBreak,
    ExportProfiles,
    ImportProfiles,
    UpdateCheck,
}

/// Every command, in the order the palette lists them before anything is
/// typed.
pub const ALL: &[Command] = &[
    Command::NewTab,
    Command::ClosePane,
    Command::NextTab,
    Command::PreviousTab,
    Command::MoveTabLeft,
    Command::MoveTabRight,
    Command::DuplicateTab,
    Command::ReconnectTab,
    Command::RenameTab,
    Command::SplitSideBySide,
    Command::SplitAboveBelow,
    Command::FocusLeft,
    Command::FocusRight,
    Command::FocusUp,
    Command::FocusDown,
    Command::DividerLeft,
    Command::DividerRight,
    Command::DividerUp,
    Command::DividerDown,
    Command::SessionTree,
    Command::NewProfile,
    Command::Find,
    Command::Copy,
    Command::Paste,
    Command::LogRaw,
    Command::LogText,
    Command::StopLog,
    Command::BrowseFiles,
    Command::SendXmodem,
    Command::SendYmodem,
    Command::ReceiveYmodem,
    Command::SendZmodem,
    Command::ReceiveZmodem,
    Command::BroadcastTab,
    Command::BroadcastAll,
    Command::BroadcastPick,
    Command::BroadcastOff,
    Command::EditSnippets,
    Command::RecordMacro,
    Command::StopMacro,
    Command::EditHighlights,
    Command::Tunnels,
    Command::NewSshKey,
    Command::Lock,
    Command::Appearance,
    Command::MiftahPasswords,
    Command::Timestamps,
    Command::OutputColors,
    Command::ZoomIn,
    Command::ZoomOut,
    Command::ZoomReset,
    Command::HexView,
    Command::SendBreak,
    Command::Tmux,
    Command::ExportProfiles,
    Command::ImportProfiles,
    Command::UpdateCheck,
];

impl Command {
    /// The name used for the command in `[keys]`; never changes once out.
    pub fn id(self) -> &'static str {
        match self {
            Command::NewTab => "new-tab",
            Command::ClosePane => "close-pane",
            Command::NextTab => "next-tab",
            Command::PreviousTab => "previous-tab",
            Command::MoveTabLeft => "move-tab-left",
            Command::MoveTabRight => "move-tab-right",
            Command::DuplicateTab => "duplicate-tab",
            Command::ReconnectTab => "reconnect-tab",
            Command::RenameTab => "rename-tab",
            Command::SplitSideBySide => "split-side-by-side",
            Command::SplitAboveBelow => "split-above-below",
            Command::FocusLeft => "focus-left",
            Command::FocusRight => "focus-right",
            Command::FocusUp => "focus-up",
            Command::FocusDown => "focus-down",
            Command::DividerLeft => "divider-left",
            Command::DividerRight => "divider-right",
            Command::DividerUp => "divider-up",
            Command::DividerDown => "divider-down",
            Command::SessionTree => "session-tree",
            Command::NewProfile => "new-session",
            Command::Find => "find",
            Command::Copy => "copy",
            Command::Paste => "paste",
            Command::LogRaw => "log-raw",
            Command::LogText => "log-text",
            Command::StopLog => "stop-log",
            Command::BrowseFiles => "browse-files",
            Command::SendXmodem => "send-xmodem",
            Command::SendYmodem => "send-ymodem",
            Command::ReceiveYmodem => "receive-ymodem",
            Command::SendZmodem => "send-zmodem",
            Command::ReceiveZmodem => "receive-zmodem",
            Command::BroadcastTab => "broadcast-tab",
            Command::BroadcastAll => "broadcast-all",
            Command::BroadcastPick => "broadcast-pick",
            Command::BroadcastOff => "broadcast-off",
            Command::EditSnippets => "edit-snippets",
            Command::RecordMacro => "record-macro",
            Command::StopMacro => "stop-macro",
            Command::EditHighlights => "edit-highlights",
            Command::Tunnels => "tunnels",
            Command::NewSshKey => "new-ssh-key",
            Command::Lock => "lock",
            Command::Appearance => "settings",
            Command::MiftahPasswords => "miftah-passwords",
            Command::Timestamps => "timestamps",
            Command::OutputColors => "output-colors",
            Command::ZoomIn => "zoom-in",
            Command::ZoomOut => "zoom-out",
            Command::ZoomReset => "zoom-reset",
            Command::HexView => "hex-view",
            Command::SendBreak => "send-break",
            Command::Tmux => "tmux",
            Command::ExportProfiles => "export-profiles",
            Command::ImportProfiles => "import-profiles",
            Command::UpdateCheck => "update-check",
        }
    }

    /// The command named `id` in `[keys]`.
    pub fn from_id(id: &str) -> Option<Command> {
        ALL.iter().copied().find(|command| command.id() == id)
    }

    /// The name shown and searched.
    pub fn label(self) -> &'static str {
        match self {
            Command::NewTab => "New tab",
            Command::ClosePane => "Close pane",
            Command::NextTab => "Next tab",
            Command::PreviousTab => "Previous tab",
            Command::MoveTabLeft => "Move tab left",
            Command::MoveTabRight => "Move tab right",
            Command::DuplicateTab => "Duplicate tab",
            Command::ReconnectTab => "Reconnect tab",
            Command::RenameTab => "Rename tab",
            Command::SplitSideBySide => "Split pane side by side",
            Command::SplitAboveBelow => "Split pane above and below",
            Command::FocusLeft => "Focus pane on the left",
            Command::FocusRight => "Focus pane on the right",
            Command::FocusUp => "Focus pane above",
            Command::FocusDown => "Focus pane below",
            Command::DividerLeft => "Move divider left",
            Command::DividerRight => "Move divider right",
            Command::DividerUp => "Move divider up",
            Command::DividerDown => "Move divider down",
            Command::SessionTree => "Show or hide the session tree",
            Command::NewProfile => "New saved session",
            Command::Find => "Find in scrollback",
            Command::Copy => "Copy selection",
            Command::Paste => "Paste",
            Command::LogRaw => "Log session to a file (raw)",
            Command::LogText => "Log session to a file (text with times)",
            Command::StopLog => "Stop logging",
            Command::BrowseFiles => "Browse files (SFTP)",
            Command::SendXmodem => "Send a file (XMODEM)",
            Command::SendYmodem => "Send files (YMODEM)",
            Command::ReceiveYmodem => "Receive files (YMODEM)",
            Command::SendZmodem => "Send files (ZMODEM)",
            Command::ReceiveZmodem => "Receive files (ZMODEM)",
            Command::BroadcastTab => "Broadcast input to all panes of this tab",
            Command::BroadcastAll => "Broadcast input to all tabs",
            Command::BroadcastPick => "Broadcast input: add or remove this pane",
            Command::BroadcastOff => "Stop broadcasting input",
            Command::EditSnippets => "Edit snippets for every session",
            Command::RecordMacro => "Record typing into a new snippet (macro)",
            Command::StopMacro => "Stop recording and save the snippet",
            Command::EditHighlights => "Edit highlight and notify rules",
            Command::Tunnels => "SSH tunnels",
            Command::NewSshKey => "New SSH key (post-quantum)",
            Command::Lock => "Lock Wharfterm",
            Command::Appearance => "Wharfterm settings",
            Command::MiftahPasswords => "Miftah: saved passwords and their settings",
            Command::Timestamps => "Line timestamps on/off",
            Command::OutputColors => "Colours in plain output on/off",
            Command::ZoomIn => "Zoom in: bigger terminal text (Ctrl+wheel up)",
            Command::ZoomOut => "Zoom out: smaller terminal text (Ctrl+wheel down)",
            Command::ZoomReset => "Reset zoom: terminal text at the Settings size",
            Command::HexView => "Hex view of the output on/off",
            Command::SendBreak => "Send break (serial, Telnet)",
            Command::Tmux => "Open tmux windows as tabs",
            Command::ExportProfiles => "Export profiles to an encrypted file",
            Command::ImportProfiles => "Import profiles from an encrypted export",
            Command::UpdateCheck => "Check for a newer release at start on/off",
        }
    }

    /// The keyboard shortcut for the command, if it has one; `mac` picks
    /// the macOS spelling (Cmd instead of Ctrl+Shift).
    pub fn shortcut(self, mac: bool) -> Option<String> {
        let window = |key: &str| match mac {
            true => format!("Cmd+{key}"),
            false => format!("Ctrl+Shift+{key}"),
        };
        let text = match self {
            Command::NewTab => window("T"),
            Command::ClosePane => window("W"),
            Command::SplitSideBySide => window("E"),
            Command::SplitAboveBelow => window("O"),
            Command::SessionTree => window("B"),
            Command::Find => window("F"),
            Command::Copy => window("C"),
            Command::Paste => window("V"),
            Command::Lock => window("L"),
            Command::NextTab => "Ctrl+PageDown".to_owned(),
            Command::PreviousTab => "Ctrl+PageUp".to_owned(),
            Command::MoveTabLeft => "Ctrl+Shift+PageUp".to_owned(),
            Command::MoveTabRight => "Ctrl+Shift+PageDown".to_owned(),
            Command::FocusLeft => "Alt+Left".to_owned(),
            Command::FocusRight => "Alt+Right".to_owned(),
            Command::FocusUp => "Alt+Up".to_owned(),
            Command::FocusDown => "Alt+Down".to_owned(),
            Command::DividerLeft => "Alt+Shift+Left".to_owned(),
            Command::DividerRight => "Alt+Shift+Right".to_owned(),
            Command::DividerUp => "Alt+Shift+Up".to_owned(),
            Command::DividerDown => "Alt+Shift+Down".to_owned(),
            Command::DuplicateTab
            | Command::ReconnectTab
            | Command::RenameTab
            | Command::NewProfile
            | Command::LogRaw
            | Command::LogText
            | Command::StopLog
            | Command::BrowseFiles
            | Command::SendXmodem
            | Command::SendYmodem
            | Command::ReceiveYmodem
            | Command::SendZmodem
            | Command::ReceiveZmodem
            | Command::BroadcastTab
            | Command::BroadcastAll
            | Command::BroadcastPick
            | Command::BroadcastOff
            | Command::EditSnippets
            | Command::RecordMacro
            | Command::StopMacro
            | Command::EditHighlights
            | Command::Tunnels
            | Command::NewSshKey
            | Command::Appearance
            | Command::MiftahPasswords
            | Command::Timestamps
            | Command::OutputColors
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ZoomReset
            | Command::HexView
            | Command::SendBreak
            | Command::Tmux
            | Command::ExportProfiles
            | Command::ImportProfiles
            | Command::UpdateCheck => return None,
        };
        Some(text)
    }
}

/// How well `query` matches `label`, or `None` if it does not. Spaces in
/// the query are ignored; higher is better.
pub fn score(label: &str, query: &str) -> Option<u32> {
    let label: Vec<char> = label.chars().flat_map(char::to_lowercase).collect();
    let mut score = 0;
    let mut from = 0;
    let mut previous = None;
    for wanted in query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase) {
        let found = (from..label.len()).find(|&at| label[at] == wanted)?;
        if found == 0 || label[found - 1] == ' ' {
            score += 2;
        }
        if previous.is_some_and(|at| at + 1 == found) {
            score += 1;
        }
        previous = Some(found);
        from = found + 1;
    }
    Some(score)
}

/// A row of the palette: a command, or snippet `n` of the list it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Command(Command),
    Snippet(usize),
}

/// What a snippet's row says.
pub fn snippet_label(name: &str) -> String {
    format!("Send snippet: {name}")
}

/// The commands and snippets (by name) matching `query`, best first; with nothing typed the
/// commands come first.
pub fn matches_with(query: &str, snippets: &[&str]) -> Vec<Choice> {
    let commands =
        ALL.iter().map(|&command| (command.label().to_owned(), Choice::Command(command)));
    let snippets =
        snippets.iter().enumerate().map(|(n, name)| (snippet_label(name), Choice::Snippet(n)));
    let mut found: Vec<(u32, Choice)> = commands
        .chain(snippets)
        .filter_map(|(label, choice)| score(&label, query).map(|score| (score, choice)))
        .collect();
    // A stable sort keeps the list's order among equal scores.
    found.sort_by_key(|&(score, _)| std::cmp::Reverse(score));
    found.into_iter().map(|(_, choice)| choice).collect()
}

/// The open palette: what was typed and which match is highlighted.
#[derive(Debug, Default)]
pub struct Palette {
    pub query: String,
    pub selected: usize,
    /// The text field still has to take the keyboard focus.
    pub focus: bool,
}

impl Palette {
    pub fn new() -> Palette {
        Palette { query: String::new(), selected: 0, focus: true }
    }

    /// Move the highlight down (`down`) or up one row among `count`
    /// matches, wrapping around at both ends.
    pub fn step(&mut self, down: bool, count: usize) {
        if count == 0 {
            self.selected = 0;
            return;
        }
        let at = self.selected.min(count - 1);
        self.selected = match down {
            true => (at + 1) % count,
            false => (at + count - 1) % count,
        };
    }

    /// The highlighted row among `matches`, if any.
    pub fn chosen<T: Copy>(&self, matches: &[T]) -> Option<T> {
        matches.get(self.selected.min(matches.len().saturating_sub(1))).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manual_lists_every_command() {
        let manual = include_str!("../../../docs/manual.md");
        for command in ALL {
            let row = format!("\n| {} | ", command.label());
            assert!(manual.contains(&row), "docs/manual.md has no row for {:?}", command);
        }
    }

    /// The commands matching `query`, best first.
    fn matches(query: &str) -> Vec<Command> {
        let found = matches_with(query, &[]).into_iter();
        found
            .map(|choice| match choice {
                Choice::Command(command) => command,
                Choice::Snippet(_) => unreachable!("no snippets given"),
            })
            .collect()
    }

    #[test]
    fn every_command_is_listed_once_with_a_distinct_label() {
        let mut labels: Vec<&str> = ALL.iter().map(|command| command.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), ALL.len());
        assert_eq!(matches(""), ALL);
    }

    #[test]
    fn letters_in_order_ignoring_case_and_spaces() {
        assert!(score("Split pane side by side", "spl si").is_some());
        assert!(score("Split pane side by side", "SPLIT").is_some());
        assert!(score("Split pane side by side", "ps").is_some());
        assert_eq!(score("New tab", "tn"), None);
        assert_eq!(score("New tab", "x"), None);
        assert_eq!(score("New tab", ""), Some(0));
    }

    #[test]
    fn word_starts_and_runs_rank_first() {
        let found = matches("nt");
        assert_eq!(found[0], Command::NewTab);
        assert!(found.contains(&Command::NextTab));
        assert_eq!(matches("paste")[0], Command::Paste);
        assert_eq!(matches("find")[0], Command::Find);
        assert_eq!(matches("tree")[0], Command::SessionTree);
        assert_eq!(matches("broadcast").len(), 4);
        assert!(matches("zzz").is_empty());
    }

    #[test]
    fn snippets_are_found_by_name() {
        let names = ["disk usage", "tail logs"];
        assert_eq!(matches_with("tail logs", &names)[0], Choice::Snippet(1));
        assert_eq!(matches_with("snippet disk", &names)[0], Choice::Snippet(0));
        let all = matches_with("", &names);
        assert_eq!(all.len(), ALL.len() + 2);
        assert_eq!(all[0], Choice::Command(ALL[0]));
        assert_eq!(all[ALL.len()], Choice::Snippet(0));
        assert_eq!(matches_with("paste", &[])[0], Choice::Command(Command::Paste));
    }

    #[test]
    fn shortcuts_follow_the_platform() {
        assert_eq!(Command::NewTab.shortcut(false).as_deref(), Some("Ctrl+Shift+T"));
        assert_eq!(Command::NewTab.shortcut(true).as_deref(), Some("Cmd+T"));
        assert_eq!(Command::NextTab.shortcut(true).as_deref(), Some("Ctrl+PageDown"));
        assert_eq!(Command::RenameTab.shortcut(false), None);
    }

    #[test]
    fn highlight_wraps_and_stays_inside_the_matches() {
        let mut palette = Palette::new();
        palette.step(false, 3);
        assert_eq!(palette.selected, 2);
        palette.step(true, 3);
        assert_eq!(palette.selected, 0);
        palette.selected = 7;
        let list = [Command::Copy, Command::Paste];
        assert_eq!(palette.chosen(&list), Some(Command::Paste));
        palette.step(true, 2);
        assert_eq!(palette.selected, 0);
        assert_eq!(palette.chosen::<Command>(&[]), None);
        palette.step(true, 0);
        assert_eq!(palette.selected, 0);
    }
}
