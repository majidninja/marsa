//! Editing a remote file in a local program: where the local copy goes,
//! when a saved copy is ready to upload, and opening it with the program
//! the desktop uses for that kind of file.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use wharfterm_core::sftp::Sftp;

/// What is looked at to notice that the editor saved the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub modified: SystemTime,
    pub len: u64,
}

impl Stamp {
    pub fn of(meta: &std::fs::Metadata) -> Option<Stamp> {
        Some(Stamp { modified: meta.modified().ok()?, len: meta.len() })
    }
}

/// Decides when a local copy should be uploaded: after it changed and then
/// stayed the same for one more look (an editor may save in several
/// writes).
#[derive(Debug)]
pub struct Watch {
    /// The copy as last downloaded or uploaded.
    sent: Stamp,
    /// A change seen once, waiting to be seen again unchanged.
    pending: Option<Stamp>,
}

impl Watch {
    /// Watch a copy that is now `stamp`.
    pub fn new(stamp: Stamp) -> Watch {
        Watch { sent: stamp, pending: None }
    }

    /// Look at the copy again: true when it should be uploaded now.
    pub fn look(&mut self, now: Stamp) -> bool {
        if now == self.sent {
            self.pending = None;
            return false;
        }
        if self.pending == Some(now) {
            self.pending = None;
            self.sent = now;
            return true;
        }
        self.pending = Some(now);
        false
    }
}

/// A new folder under `base` for the local copy of `remote`, keeping its
/// file name (so the editor knows the kind of file): `base/edit-<process>-<n>/<name>`.
/// `None` if `remote` has no file name.
///
/// The server chose the name and the desktop decides by it what to do with
/// the copy, so it is made one plain file name, and one the desktop would
/// run (a script, a shortcut) gets `.txt` after it: the copy is to be
/// edited, never started.
pub fn local_copy(base: &Path, remote: &str) -> Option<PathBuf> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = remote.trim_end_matches('/').rsplit('/').next()?;
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let mut name = wharfterm_core::local_name::plain(name);
    if crate::link_open::is_program(&name) {
        name.push_str(".txt");
    }
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let folder = format!("edit-{}-{number}", std::process::id());
    Some(base.join(folder).join(name))
}

/// The folder the copies are kept under while they are edited: in the
/// user's own cache folder, for them alone. Not the system's temporary
/// folder, where another user of this computer could wait for the copies,
/// read them, or put something else in their place before the upload.
pub fn folder() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?.cache_dir().join("wharfterm").join("edit");
    private_folder(&base).ok()?;
    Some(base)
}

/// Make `folder` (and those above it), `folder` itself for its owner alone.
fn private_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Removes the folder of a copy when the edit ends, however it ends.
struct Tidy(PathBuf);

impl Drop for Tidy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How often the local copy is looked at.
pub const LOOK_EVERY: Duration = Duration::from_secs(1);

/// What an edit reports to the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Downloaded and handed to the editor.
    Opened,
    /// Uploaded after a save, this many times so far.
    Uploaded(u32),
    /// Why it stopped, or why the last upload failed (it goes on watching).
    Failed(String),
}

/// Where the remote file lives: SFTP in the application.
pub trait Remote: Send + Sync {
    fn download(
        &self,
        remote: &str,
        local: &Path,
    ) -> impl Future<Output = Result<(), String>> + Send;
    fn upload(&self, local: &Path, remote: &str)
    -> impl Future<Output = Result<(), String>> + Send;
}

impl Remote for Sftp {
    async fn download(&self, remote: &str, local: &Path) -> Result<(), String> {
        Sftp::download(self, remote, local, |_, _| {}).await.map(drop).map_err(|e| e.to_string())
    }

    async fn upload(&self, local: &Path, remote: &str) -> Result<(), String> {
        Sftp::upload(self, local, remote, |_, _| {}).await.map(drop).map_err(|e| e.to_string())
    }
}

/// Edit `remote`: download it into a new folder under `base`, `open` the
/// copy, then look at it every `every` and upload it after each save. Runs
/// until the task is stopped (or the download or opening fails).
pub async fn run(
    files: &impl Remote,
    remote: &str,
    base: &Path,
    open: impl FnOnce(&Path) -> std::io::Result<()>,
    every: Duration,
    report: impl Fn(Edit),
) {
    let Some(local) = local_copy(base, remote) else {
        return report(Edit::Failed(format!("{remote} has no file name")));
    };
    let _tidy = local.parent().map(|folder| Tidy(folder.to_path_buf()));
    let stamp = match download(files, remote, &local).await {
        Ok(stamp) => stamp,
        Err(e) => return report(Edit::Failed(e)),
    };
    if let Err(e) = open(&local) {
        return report(Edit::Failed(format!("cannot open {}: {e}", local.display())));
    }
    report(Edit::Opened);
    let mut watch = Watch::new(stamp);
    let mut uploads = 0;
    loop {
        tokio::time::sleep(every).await;
        let meta = tokio::fs::metadata(&local).await.ok();
        let Some(now) = meta.as_ref().and_then(Stamp::of) else { continue };
        if watch.look(now) {
            match files.upload(&local, remote).await {
                Ok(()) => {
                    uploads += 1;
                    report(Edit::Uploaded(uploads));
                }
                Err(e) => report(Edit::Failed(format!("upload failed: {e}"))),
            }
        }
    }
}

/// Download into `local` (making its folder) and stamp the copy.
async fn download(files: &impl Remote, remote: &str, local: &Path) -> Result<Stamp, String> {
    if let Some(folder) = local.parent() {
        if let Some(base) = folder.parent() {
            tokio::fs::create_dir_all(base).await.map_err(|e| e.to_string())?;
        }
        // New and for this user alone: nobody was there first.
        tokio::fs::create_dir(folder).await.map_err(|e| e.to_string())?;
        private_folder(folder).map_err(|e| e.to_string())?;
    }
    files.download(remote, local).await?;
    let meta = tokio::fs::metadata(local).await.map_err(|e| e.to_string())?;
    Stamp::of(&meta).ok_or_else(|| "no modification time on this system".to_owned())
}

/// Open `path` with the desktop's program for it, without waiting.
pub fn open_with_desktop(path: &Path) -> std::io::Result<()> {
    opener(path).spawn().map(drop)
}

#[cfg(target_os = "macos")]
fn opener(path: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("open");
    command.arg(path);
    command
}

#[cfg(windows)]
fn opener(path: &Path) -> std::process::Command {
    // Not `cmd /C start`: cmd would run what follows an `&` in the name,
    // and the server chose the name.
    let mut command = std::process::Command::new("rundll32");
    command.arg("url.dll,FileProtocolHandler").arg(path);
    command
}

#[cfg(not(any(target_os = "macos", windows)))]
fn opener(path: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("xdg-open");
    command.arg(path);
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// Remote files in memory.
    #[derive(Default)]
    struct Fake(Mutex<HashMap<String, Vec<u8>>>);

    impl Remote for Fake {
        async fn download(&self, remote: &str, local: &Path) -> Result<(), String> {
            let data = self.0.lock().unwrap().get(remote).cloned().ok_or("no such file")?;
            std::fs::write(local, data).map_err(|e| e.to_string())
        }

        async fn upload(&self, local: &Path, remote: &str) -> Result<(), String> {
            let data = std::fs::read(local).map_err(|e| e.to_string())?;
            self.0.lock().unwrap().insert(remote.to_owned(), data);
            Ok(())
        }
    }

    #[tokio::test]
    async fn saves_are_uploaded() {
        let files = Fake::default();
        files.0.lock().unwrap().insert("/etc/motd".into(), b"hello".to_vec());
        let base = std::env::temp_dir().join(format!("wharfterm-edit-test-{}", std::process::id()));
        let (sender, mut reports) = tokio::sync::mpsc::unbounded_channel();
        let opened = Arc::new(Mutex::new(None));
        let seen = opened.clone();
        let open = move |path: &Path| {
            *seen.lock().unwrap() = Some(path.to_path_buf());
            Ok(())
        };
        let every = Duration::from_millis(10);
        let report = move |edit| drop(sender.send(edit));
        let edit = run(&files, "/etc/motd", &base, open, every, report);
        let check = async {
            assert_eq!(reports.recv().await, Some(Edit::Opened));
            let local = opened.lock().unwrap().clone().unwrap();
            assert_eq!(std::fs::read(&local).unwrap(), b"hello");
            std::fs::write(&local, b"hello, edited").unwrap();
            assert_eq!(reports.recv().await, Some(Edit::Uploaded(1)));
        };
        let check = tokio::time::timeout(Duration::from_secs(10), check);
        tokio::select! {
            checked = check => checked.unwrap(),
            () = edit => panic!("the edit ended by itself"),
        }
        assert_eq!(files.0.lock().unwrap()["/etc/motd"], b"hello, edited");

        let (sender, mut reports) = tokio::sync::mpsc::unbounded_channel();
        let report = move |edit| drop(sender.send(edit));
        run(&files, "/nope", &base, |_| Ok(()), every, report).await;
        assert_eq!(reports.try_recv(), Ok(Edit::Failed("no such file".into())));
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn stamp(seconds: u64, len: u64) -> Stamp {
        Stamp { modified: SystemTime::UNIX_EPOCH + Duration::from_secs(seconds), len }
    }

    #[test]
    fn uploads_once_a_change_has_settled() {
        let mut watch = Watch::new(stamp(1, 10));
        assert!(!watch.look(stamp(1, 10)));
        // Saved in two writes: the first look sees a half-written file.
        assert!(!watch.look(stamp(2, 4)));
        assert!(!watch.look(stamp(2, 12)));
        assert!(watch.look(stamp(2, 12)));
        assert!(!watch.look(stamp(2, 12)), "uploaded once");
        // Changed and changed back before settling: nothing to send.
        assert!(!watch.look(stamp(3, 1)));
        assert!(!watch.look(stamp(2, 12)));
        assert!(!watch.look(stamp(2, 12)));
    }

    #[test]
    fn local_copies_keep_the_name_in_a_folder_of_their_own() {
        let base = Path::new("tmp");
        let first = local_copy(base, "/etc/nginx/nginx.conf").unwrap();
        let second = local_copy(base, "nginx.conf").unwrap();
        assert_eq!(first.file_name().unwrap(), "nginx.conf");
        assert_ne!(first.parent(), second.parent());
        assert!(first.starts_with(base));
        for bad in ["/", "", "/srv/.."] {
            assert_eq!(local_copy(base, bad), None, "{bad:?}");
        }
        // What the desktop would run is opened as text.
        for (remote, name) in [
            ("/srv/deploy.sh", "deploy.sh.txt"),
            ("/srv/a&calc&.bat", "a&calc&.bat.txt"),
            ("/home/me/x.desktop", "x.desktop.txt"),
            ("/home/me/notes.md", "notes.md"),
        ] {
            let copy = local_copy(base, remote).unwrap();
            assert_eq!(copy.file_name().unwrap(), name);
            assert_eq!(copy.parent().unwrap().parent(), Some(base));
        }
    }
}
