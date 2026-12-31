//! The session tree without the toolkit: profiles grouped into folders by
//! their `group` path ("prod/db"), as the rows a sidebar shows.
//!
//! Folders come before profiles, each sorted by name ignoring case. A
//! search keeps the profiles whose name or folder path contains it
//! (ignoring case) and opens every folder on the way to them.
//!
//! Folders made with "New folder" are also kept by path in a list of their
//! own (`folders`), so that one with nothing in it yet still shows; the
//! changes below move those paths along with the profiles.

use std::collections::{BTreeMap, HashSet};

use wharfterm_core::Profile;

/// One line of the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// How many folders up to the top.
    pub depth: usize,
    pub kind: RowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// A folder: its full path (the key for opening and closing it), its
    /// own name, and whether it is open.
    Folder { path: String, name: String, open: bool },
    /// A profile, by its index in the list given.
    Profile(usize),
}

#[derive(Default)]
struct Folder {
    /// Sub-folders by name, sorted ignoring case (key: lowercased name, name).
    folders: BTreeMap<(String, String), Folder>,
    /// Profile indices.
    profiles: Vec<usize>,
}

/// The rows for `profiles` and the made `folders`, with the folders in
/// `closed` (full paths) shut unless `search` is non-empty. A search shows
/// a made folder only when its path contains it.
pub fn rows(
    profiles: &[Profile],
    folders: &[String],
    closed: &HashSet<String>,
    search: &str,
) -> Vec<Row> {
    let needle = search.trim().to_lowercase();
    let mut root = Folder::default();
    for path in folders {
        if !needle.is_empty() && !path.to_lowercase().contains(&needle) {
            continue;
        }
        let mut folder = &mut root;
        for part in path.split('/').map(str::trim).filter(|part| !part.is_empty()) {
            let key = (part.to_lowercase(), part.to_owned());
            folder = folder.folders.entry(key).or_default();
        }
    }
    for (index, profile) in profiles.iter().enumerate() {
        let haystack = format!("{}\n{}", profile.group, profile.name).to_lowercase();
        if !needle.is_empty() && !haystack.contains(&needle) {
            continue;
        }
        let mut folder = &mut root;
        for part in profile.group.split('/').map(str::trim).filter(|part| !part.is_empty()) {
            let key = (part.to_lowercase(), part.to_owned());
            folder = folder.folders.entry(key).or_default();
        }
        folder.profiles.push(index);
    }
    let mut out = Vec::new();
    let all_open = !needle.is_empty();
    root.emit(profiles, closed, all_open, "", 0, &mut out);
    out
}

impl Folder {
    fn emit(
        &mut self,
        profiles: &[Profile],
        closed: &HashSet<String>,
        all_open: bool,
        path: &str,
        depth: usize,
        out: &mut Vec<Row>,
    ) {
        for ((_, name), folder) in &mut self.folders {
            let path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
            let open = all_open || !closed.contains(&path);
            let kind = RowKind::Folder { path: path.clone(), name: name.clone(), open };
            out.push(Row { depth, kind });
            if open {
                folder.emit(profiles, closed, all_open, &path, depth + 1, out);
            }
        }
        self.profiles.sort_by_key(|&index| profiles[index].name.to_lowercase());
        let rows = self.profiles.iter().map(|&index| Row { depth, kind: RowKind::Profile(index) });
        out.extend(rows);
    }
}

/// `group` as the folder path the tree shows: parts trimmed, empty ones
/// left out (`" prod / db "` is `prod/db`).
pub fn folder_path(group: &str) -> String {
    let parts: Vec<&str> = group.split('/').map(str::trim).filter(|p| !p.is_empty()).collect();
    parts.join("/")
}

/// The folder above folder `path` (`""` at the top).
pub fn parent_folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// `path` moved from folder `from` to folder `to`, if it is `from` or
/// inside it.
fn moved_path(path: &str, from: &str, to: &str) -> Option<String> {
    let path = folder_path(path);
    match path.strip_prefix(from) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            Some(folder_path(&format!("{to}{rest}")))
        }
        _ => None,
    }
}

/// Move everything in folder `from` (and its sub-folders) to folder `to`
/// (`""`: the top), the made `folders` too. The number of profiles and made
/// folders that moved.
pub fn move_folder(
    profiles: &mut [Profile],
    folders: &mut Vec<String>,
    from: &str,
    to: &str,
) -> usize {
    let mut moved = 0;
    for profile in profiles {
        if let Some(group) = moved_path(&profile.group, from, to) {
            profile.group = group;
            moved += 1;
        }
    }
    let mut kept: Vec<String> = Vec::with_capacity(folders.len());
    for path in folders.drain(..) {
        let path = match moved_path(&path, from, to) {
            Some(path) => {
                moved += 1;
                path
            }
            None => path,
        };
        // A folder deleted into the top level is gone, and two may meet.
        if !path.is_empty() && !kept.contains(&path) {
            kept.push(path);
        }
    }
    *folders = kept;
    moved
}

/// Whether `name` can name a folder: not empty, no `/`.
pub fn valid_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !name.contains('/')
}

/// Rename folder `path` to `name` (in the same parent). The number of
/// profiles and made folders that moved; none when `name` is not valid.
pub fn rename_folder(
    profiles: &mut [Profile],
    folders: &mut Vec<String>,
    path: &str,
    name: &str,
) -> usize {
    if !valid_name(name) {
        return 0;
    }
    let to = format!("{}/{}", parent_folder(path), name.trim());
    move_folder(profiles, folders, path, &folder_path(&to))
}

/// Delete folder `path`: what is in it goes to its parent folder.
pub fn remove_folder(profiles: &mut [Profile], folders: &mut Vec<String>, path: &str) -> usize {
    move_folder(profiles, folders, path, parent_folder(path))
}

/// Make folder `name` in folder `parent` (`""`: the top). Its path, or
/// `None` when the name is not valid or the folder is there already.
pub fn add_folder(
    profiles: &[Profile],
    folders: &mut Vec<String>,
    parent: &str,
    name: &str,
) -> Option<String> {
    if !valid_name(name) {
        return None;
    }
    let path = folder_path(&format!("{parent}/{}", name.trim()));
    let inside = |group: &str| {
        let group = folder_path(group);
        group.strip_prefix(&path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    let exists = profiles.iter().any(|p| inside(&p.group)) || folders.iter().any(|f| inside(f));
    if exists {
        return None;
    }
    folders.push(path.clone());
    Some(path)
}

/// A row being dragged in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dragged {
    /// A profile, by name.
    Profile(String),
    /// A folder, by its full path.
    Folder(String),
}

impl Dragged {
    /// Its name, for the note beside the pointer.
    pub fn name(&self) -> &str {
        match self {
            Dragged::Profile(name) => name,
            Dragged::Folder(path) => path.rsplit('/').next().unwrap_or(path),
        }
    }
}

/// Drop `dragged` into folder `to` (`""`: the top). The number of
/// profiles and made folders that moved: none when it is there already, or
/// a folder would go into itself.
pub fn drop_into(
    profiles: &mut [Profile],
    folders: &mut Vec<String>,
    dragged: &Dragged,
    to: &str,
) -> usize {
    match dragged {
        Dragged::Profile(name) => match profiles.iter_mut().find(|p| &p.name == name) {
            Some(profile) if folder_path(&profile.group) != to => {
                profile.group = to.to_owned();
                1
            }
            _ => 0,
        },
        Dragged::Folder(path) => {
            let into_itself = to == path || to.starts_with(&format!("{path}/"));
            let target = folder_path(&format!("{to}/{}", dragged.name()));
            if into_itself || target == *path {
                return 0;
            }
            move_folder(profiles, folders, path, &target)
        }
    }
}

/// How many profiles are in folder `path` and its sub-folders.
pub fn folder_count(profiles: &[Profile], path: &str) -> usize {
    let inside = |group: String| {
        group.strip_prefix(path).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    profiles.iter().filter(|profile| inside(folder_path(&profile.group))).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wharfterm_core::Target;

    fn groups(profiles: &[Profile]) -> Vec<(&str, &str)> {
        profiles.iter().map(|p| (p.name.as_str(), p.group.as_str())).collect()
    }

    #[test]
    fn dragged_rows_drop_into_folders() {
        let mut profiles =
            vec![profile("a", "prod/web"), profile("b", "prod/web/eu"), profile("c", "lab")];
        let mut made = vec!["prod/web/empty".to_owned()];
        let folders = &mut made;
        let a = Dragged::Profile("a".into());
        assert_eq!(drop_into(&mut profiles, folders, &a, "prod/web"), 0, "already there");
        assert_eq!(drop_into(&mut profiles, folders, &a, "lab"), 1);
        assert_eq!(drop_into(&mut profiles, folders, &Dragged::Profile("zz".into()), "lab"), 0);
        assert_eq!(profiles[0].group, "lab");

        let web = Dragged::Folder("prod/web".into());
        assert_eq!(web.name(), "web");
        assert_eq!(drop_into(&mut profiles, folders, &web, "prod/web/eu"), 0, "into itself");
        assert_eq!(drop_into(&mut profiles, folders, &web, "prod"), 0, "already there");
        assert_eq!(drop_into(&mut profiles, folders, &web, "lab"), 2, "a profile, a folder");
        assert_eq!(*folders, ["lab/web/empty"]);
        assert_eq!(profiles[1].group, "lab/web/eu");
        // To the top.
        assert_eq!(drop_into(&mut profiles, folders, &Dragged::Folder("lab/web".into()), ""), 2);
        assert_eq!(profiles[1].group, "web/eu");
        assert_eq!(drop_into(&mut profiles, folders, &Dragged::Profile("c".into()), ""), 1);
        assert_eq!(groups(&profiles), [("a", "lab"), ("b", "web/eu"), ("c", "")]);
        assert_eq!(made, ["web/empty"]);
    }

    #[test]
    fn folders_rename_and_delete_with_what_is_inside() {
        let mut profiles = vec![
            profile("a", "prod/web"),
            profile("b", " prod / web / eu "),
            profile("c", "prod/webby"),
            profile("d", "prod"),
            profile("e", ""),
        ];
        let mut made = vec!["prod/web/new".to_owned(), "prod/empty".to_owned()];
        let folders = &mut made;
        assert_eq!(folder_path(" prod / web / eu "), "prod/web/eu");
        assert_eq!(parent_folder("prod/web"), "prod");
        assert_eq!(parent_folder("prod"), "");
        assert_eq!(folder_count(&profiles, "prod/web"), 2, "not prod/webby");
        assert_eq!(folder_count(&profiles, "prod"), 4);

        assert_eq!(rename_folder(&mut profiles, folders, "prod/web", "site"), 3);
        assert_eq!(*folders, ["prod/site/new", "prod/empty"]);
        let expected = [
            ("a", "prod/site"),
            ("b", "prod/site/eu"),
            ("c", "prod/webby"),
            ("d", "prod"),
            ("e", ""),
        ];
        assert_eq!(groups(&profiles), expected);
        assert_eq!(rename_folder(&mut profiles, folders, "prod/site", " a/b "), 0);
        assert_eq!(rename_folder(&mut profiles, folders, "prod/site", "  "), 0);

        // Deleting prod: its sessions and folders go up to the top.
        assert_eq!(remove_folder(&mut profiles, folders, "prod"), 6);
        let expected = [("a", "site"), ("b", "site/eu"), ("c", "webby"), ("d", ""), ("e", "")];
        assert_eq!(groups(&profiles), expected);
        assert_eq!(*folders, ["site/new", "empty"]);
        // A top folder renamed.
        assert_eq!(rename_folder(&mut profiles, folders, "site", "web"), 3);
        assert_eq!(profiles[1].group, "web/eu");
        // Deleting an empty top folder forgets it.
        assert_eq!(remove_folder(&mut profiles, folders, "empty"), 1);
        assert_eq!(made, ["web/new"]);
    }

    #[test]
    fn new_folders_show_empty_and_are_not_made_twice() {
        let profiles = sample();
        let mut made = Vec::new();
        assert_eq!(add_folder(&profiles, &mut made, "", " lab2 ").as_deref(), Some("lab2"));
        assert_eq!(add_folder(&profiles, &mut made, "prod", "new").as_deref(), Some("prod/new"));
        assert_eq!(add_folder(&profiles, &mut made, "", "lab2"), None, "made already");
        assert_eq!(add_folder(&profiles, &mut made, "prod", "DB"), None, "has a profile");
        assert_eq!(add_folder(&profiles, &mut made, "", "a/b"), None);
        assert_eq!(add_folder(&profiles, &mut made, "", " "), None);
        let rows = rows(&profiles, &made, &HashSet::new(), "");
        let expected = [
            "lab/", "  lab", "lab2/", "prod/", "  DB/", "    db", "  new/", "  api", "  Web1",
            "  web2", "router",
        ];
        assert_eq!(show(&profiles, &rows), expected);
        // A search shows made folders whose path has it.
        let rows = super::rows(&profiles, &made, &HashSet::new(), "new");
        assert_eq!(show(&profiles, &rows), ["prod/", "  new/"]);
    }

    fn profile(name: &str, group: &str) -> Profile {
        let target = Target::Tcp { host: "localhost".to_owned(), port: 23, proxy: None };
        Profile::new(name, group, target)
    }

    /// Rows as text: folders as "path/" with "+" when closed, profiles by name.
    fn show(profiles: &[Profile], rows: &[Row]) -> Vec<String> {
        let line = |row: &Row| {
            let indent = "  ".repeat(row.depth);
            match &row.kind {
                RowKind::Folder { name, open: true, .. } => format!("{indent}{name}/"),
                RowKind::Folder { name, open: false, .. } => format!("{indent}{name}/+"),
                RowKind::Profile(index) => format!("{indent}{}", profiles[*index].name),
            }
        };
        rows.iter().map(line).collect()
    }

    fn sample() -> Vec<Profile> {
        vec![
            profile("web2", "prod"),
            profile("db", "prod/DB"),
            profile("Web1", "prod"),
            profile("router", ""),
            profile("lab", "lab"),
            profile("api", " prod / "),
        ]
    }

    #[test]
    fn folders_first_then_profiles_sorted_ignoring_case() {
        let profiles = sample();
        let rows = rows(&profiles, &[], &HashSet::new(), "");
        let expected =
            ["lab/", "  lab", "prod/", "  DB/", "    db", "  api", "  Web1", "  web2", "router"];
        assert_eq!(show(&profiles, &rows), expected);
    }

    #[test]
    fn closed_folders_hide_their_contents() {
        let profiles = sample();
        let closed = HashSet::from(["prod".to_owned(), "lab".to_owned()]);
        let rows = rows(&profiles, &[], &closed, "");
        assert_eq!(show(&profiles, &rows), ["lab/+", "prod/+", "router"]);
        let RowKind::Folder { path, .. } = &rows[1].kind else { panic!("not a folder") };
        assert_eq!(path, "prod");
    }

    #[test]
    fn search_matches_names_and_folders_and_opens_them() {
        let profiles = sample();
        let closed = HashSet::from(["prod".to_owned()]);
        let rows = rows(&profiles, &[], &closed, " WEB");
        assert_eq!(show(&profiles, &rows), ["prod/", "  Web1", "  web2"]);
        let rows = super::rows(&profiles, &[], &closed, "db");
        assert_eq!(show(&profiles, &rows), ["prod/", "  DB/", "    db"]);
        assert!(super::rows(&profiles, &[], &closed, "nothing").is_empty());
    }
}
