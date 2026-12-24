//! Transfers whose target is there already: held until the person picks
//! Overwrite, Skip or Rename (for one file or for all the others).

use std::collections::VecDeque;
use std::path::PathBuf;

use crate::transfer_queue::Way;

/// One file to copy, as found when the chosen items were walked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub way: Way,
    pub local: PathBuf,
    pub remote: String,
    /// The target exists: the free `(local, remote)` pair to copy to
    /// instead if the person picks Rename.
    pub renamed: Option<(PathBuf, String)>,
}

impl Planned {
    /// A file whose target is not there yet.
    pub fn new(way: Way, local: PathBuf, remote: String) -> Planned {
        Planned { way, local, remote, renamed: None }
    }

    /// The name of the target that exists (or would be written).
    pub fn target_name(&self) -> String {
        match self.way {
            Way::Upload => self.remote.rsplit('/').next().unwrap_or(&self.remote).to_owned(),
            Way::Download => self
                .local
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }
}

/// What to do with a file whose target exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Overwrite,
    Skip,
    Rename,
}

/// A job for the transfer queue: way, local path, remote path.
pub type Copy = (Way, PathBuf, String);

/// The files waiting for an answer, first asked first.
#[derive(Debug, Default)]
pub struct Conflicts {
    waiting: VecDeque<Planned>,
}

impl Conflicts {
    /// Take in a walk's files: those with a free target come back to be
    /// queued now, the others wait for [`Conflicts::answer`].
    pub fn take(&mut self, planned: Vec<Planned>) -> Vec<Copy> {
        let mut now = Vec::new();
        for file in planned {
            if file.renamed.is_some() {
                self.waiting.push_back(file);
            } else {
                now.push((file.way, file.local, file.remote));
            }
        }
        now
    }

    /// The file asked about now, and how many more wait after it.
    pub fn question(&self) -> Option<(&Planned, usize)> {
        self.waiting.front().map(|file| (file, self.waiting.len() - 1))
    }

    /// Answer the question with `choice`, for that file or (`all`) for
    /// every file waiting: the copies to queue.
    pub fn answer(&mut self, choice: Choice, all: bool) -> Vec<Copy> {
        let count = if all { self.waiting.len() } else { self.waiting.len().min(1) };
        let decided: Vec<Planned> = self.waiting.drain(..count).collect();
        decided.into_iter().filter_map(|file| decide(file, choice)).collect()
    }
}

/// The copy `choice` makes of `file`, if any.
fn decide(file: Planned, choice: Choice) -> Option<Copy> {
    match (choice, file.renamed) {
        (Choice::Skip, _) => None,
        (Choice::Rename, Some((local, remote))) => Some((file.way, local, remote)),
        _ => Some((file.way, file.local, file.remote)),
    }
}

/// `name` with number `n` before its extension: `a.txt` becomes
/// `a (1).txt`; dotfiles and names without a dot get it at the end.
pub fn numbered(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

/// How many numbered names are tried before giving up on Rename.
pub const MAX_TRIES: u32 = 1000;

#[cfg(test)]
mod tests {
    use super::*;

    fn up(name: &str, exists: bool) -> Planned {
        let mut file = Planned::new(Way::Upload, PathBuf::from(name), format!("/srv/{name}"));
        if exists {
            file.renamed = Some((PathBuf::from(name), format!("/srv/{}", numbered(name, 1))));
        }
        file
    }

    #[test]
    fn names_get_a_number_before_the_extension() {
        assert_eq!(numbered("a.txt", 1), "a (1).txt");
        assert_eq!(numbered("archive.tar.gz", 2), "archive.tar (2).gz");
        assert_eq!(numbered(".bashrc", 1), ".bashrc (1)");
        assert_eq!(numbered("README", 3), "README (3)");
    }

    #[test]
    fn free_targets_go_now_and_taken_ones_wait_in_order() {
        let mut conflicts = Conflicts::default();
        let now = conflicts.take(vec![up("a", true), up("b", false), up("c.txt", true)]);
        assert_eq!(now, [(Way::Upload, PathBuf::from("b"), "/srv/b".to_owned())]);
        let (file, more) = conflicts.question().unwrap();
        assert_eq!((file.target_name().as_str(), more), ("a", 1));

        // Rename for one: the numbered name, then the next question.
        let renamed = conflicts.answer(Choice::Rename, false);
        assert_eq!(renamed, [(Way::Upload, PathBuf::from("a"), "/srv/a (1)".to_owned())]);
        assert_eq!(conflicts.question().unwrap().0.target_name(), "c.txt");

        // Skip: nothing is copied, nothing is left.
        assert!(conflicts.answer(Choice::Skip, false).is_empty());
        assert!(conflicts.question().is_none());
        assert!(conflicts.answer(Choice::Overwrite, false).is_empty());
    }

    #[test]
    fn an_answer_for_all_settles_every_waiting_file() {
        let mut conflicts = Conflicts::default();
        assert!(conflicts.take(vec![up("a", true), up("b", true), up("c", true)]).is_empty());
        let copies = conflicts.answer(Choice::Overwrite, true);
        let remotes: Vec<&str> = copies.iter().map(|(_, _, remote)| remote.as_str()).collect();
        assert_eq!(remotes, ["/srv/a", "/srv/b", "/srv/c"]);
        assert!(conflicts.question().is_none());

        // A later walk asks again.
        conflicts.take(vec![up("d", true)]);
        assert_eq!(conflicts.question().unwrap().0.target_name(), "d");
    }

    #[test]
    fn downloads_are_named_by_their_local_file() {
        let local = PathBuf::from("dl").join("b.tar");
        let file = Planned::new(Way::Download, local, "/srv/b.tar".into());
        assert_eq!(file.target_name(), "b.tar");
    }
}
