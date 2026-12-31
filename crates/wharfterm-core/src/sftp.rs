//! SFTP client: browse and change the files of a server.
//!
//! [`Sftp`] runs over any byte stream that carries the SFTP subsystem (an
//! SSH channel in the application, an in-memory pipe in tests).

use std::io::SeekFrom;
use std::path::Path;
use std::time::SystemTime;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};

use crate::Error;

type Result<T> = std::result::Result<T, Error>;

/// What a directory entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

/// A file or directory on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    /// Size in bytes (0 when the server does not say).
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Unix permission bits, without the file type.
    pub permissions: Option<u32>,
}

impl Entry {
    fn new(name: String, attrs: &FileAttributes) -> Entry {
        let kind = if attrs.is_dir() {
            EntryKind::Dir
        } else if attrs.is_regular() {
            EntryKind::File
        } else if attrs.is_symlink() {
            EntryKind::Symlink
        } else {
            EntryKind::Other
        };
        Entry {
            name,
            kind,
            size: attrs.len(),
            modified: attrs.modified().ok(),
            permissions: attrs.permissions.map(|mode| mode & 0o7777),
        }
    }
}

fn sftp_error(e: russh_sftp::client::error::Error) -> Error {
    Error::Sftp(e.to_string())
}

/// The last part of a remote path (`/a/b` gives `b`; `/` stays `/`).
fn file_name(path: &str) -> &str {
    match path.trim_end_matches('/').rsplit_once('/') {
        Some((_, name)) if !name.is_empty() => name,
        _ if path.trim_end_matches('/').is_empty() && path.starts_with('/') => "/",
        _ => path.trim_end_matches('/'),
    }
}

/// An open SFTP session.
pub struct Sftp {
    session: SftpSession,
    /// What must stay alive for the stream to work (the SSH connection).
    _keep: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl Sftp {
    /// Start SFTP over `stream`, which must already carry the subsystem.
    pub async fn over<S>(stream: S) -> Result<Sftp>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let session = SftpSession::new(stream).await.map_err(sftp_error)?;
        Ok(Sftp { session, _keep: None })
    }

    /// The same session, keeping `owner` alive as long as it is.
    pub(crate) fn keeping(self, owner: Box<dyn std::any::Any + Send + Sync>) -> Sftp {
        Sftp { _keep: Some(owner), ..self }
    }

    /// The absolute form of `path` (`.` is the login directory).
    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        self.session.canonicalize(path).await.map_err(sftp_error)
    }

    /// The entries of directory `dir`, directories first, then by name;
    /// without `.` and `..`, and without names no file can have (empty, or
    /// with a `/` or NUL in them): a server that lists those is after files
    /// outside the folder a download goes to.
    pub async fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        let entries = self.session.read_dir(dir).await.map_err(sftp_error)?;
        let mut entries: Vec<Entry> = entries
            .map(|entry| Entry::new(entry.file_name(), &entry.metadata()))
            .filter(|entry| entry.name != "." && entry.name != "..")
            .filter(|entry| !entry.name.is_empty() && !entry.name.contains(['/', '\0']))
            .collect();
        entries.sort_by(|a, b| {
            let dir = |entry: &Entry| entry.kind != EntryKind::Dir;
            dir(a).cmp(&dir(b)).then_with(|| a.name.cmp(&b.name))
        });
        Ok(entries)
    }

    /// What `path` is (links are followed).
    pub async fn stat(&self, path: &str) -> Result<Entry> {
        let attrs = self.session.metadata(path).await.map_err(sftp_error)?;
        Ok(Entry::new(file_name(path).to_owned(), &attrs))
    }

    /// The whole content of file `path`.
    pub async fn read(&self, path: &str) -> Result<Vec<u8>> {
        self.session.read(path).await.map_err(sftp_error)
    }

    /// Create or replace file `path` with `data`.
    pub async fn write(&self, path: &str, data: &[u8]) -> Result<()> {
        self.session.write(path, data).await.map_err(sftp_error)
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.session.rename(from, to).await.map_err(sftp_error)
    }

    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.session.remove_file(path).await.map_err(sftp_error)
    }

    /// Remove directory `path`, which must be empty.
    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        self.session.remove_dir(path).await.map_err(sftp_error)
    }

    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.session.create_dir(path).await.map_err(sftp_error)
    }

    /// Copy file `remote` to `local` (created or replaced) a chunk at a time,
    /// calling `progress(done, total)` after each chunk. Returns the bytes
    /// copied.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        self.download_from(remote, local, false, progress).await
    }

    /// Like [`Sftp::download`], but keep what a stopped download left in
    /// `local` and fetch only the rest. Only the sizes are compared: a local
    /// file larger than the remote one is fetched again whole. Progress and
    /// the result count the kept bytes.
    pub async fn resume_download(
        &self,
        remote: &str,
        local: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        self.download_from(remote, local, true, progress).await
    }

    async fn download_from(
        &self,
        remote: &str,
        local: &Path,
        resume: bool,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let total = self.session.metadata(remote).await.map_err(sftp_error)?.len();
        let kept = match tokio::fs::metadata(local).await {
            Ok(meta) if resume && meta.is_file() && meta.len() <= total => meta.len(),
            _ => 0,
        };
        let mut from = self.session.open(remote).await.map_err(sftp_error)?;
        from.seek(SeekFrom::Start(kept)).await.map_err(|e| sftp_error(e.into()))?;
        let mut options = tokio::fs::OpenOptions::new();
        match kept {
            0 => options.write(true).create(true).truncate(true),
            _ => options.append(true),
        };
        let mut to = options.open(local).await.map_err(|e| local_error(local, e))?;
        let done = copy(&mut from, &mut to, kept, total, &mut progress).await;
        let closed = from.shutdown().await;
        let done =
            done.map_err(|e| e.into_error(|e| sftp_error(e.into()), |e| local_error(local, e)))?;
        closed.map_err(|e| sftp_error(e.into()))?;
        Ok(done)
    }

    /// Copy file `local` to `remote` (created or replaced) a chunk at a time,
    /// calling `progress(done, total)` after each chunk. Returns the bytes
    /// copied.
    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        self.upload_from(local, remote, false, progress).await
    }

    /// Like [`Sftp::upload`], but keep what a stopped upload left in
    /// `remote` and send only the rest (sizes compared as in
    /// [`Sftp::resume_download`]).
    pub async fn resume_upload(
        &self,
        local: &Path,
        remote: &str,
        progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        self.upload_from(local, remote, true, progress).await
    }

    async fn upload_from(
        &self,
        local: &Path,
        remote: &str,
        resume: bool,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64> {
        let mut from = tokio::fs::File::open(local).await.map_err(|e| local_error(local, e))?;
        let total = from.metadata().await.map_err(|e| local_error(local, e))?.len();
        let kept = match self.session.metadata(remote).await {
            Ok(meta) if resume && meta.len() <= total => meta.len(),
            _ => 0,
        };
        let mut to = match kept {
            0 => self.session.create(remote).await,
            _ => self.session.open_with_flags(remote, OpenFlags::WRITE).await,
        }
        .map_err(sftp_error)?;
        from.seek(SeekFrom::Start(kept)).await.map_err(|e| local_error(local, e))?;
        to.seek(SeekFrom::Start(kept)).await.map_err(|e| sftp_error(e.into()))?;
        let done = copy(&mut from, &mut to, kept, total, &mut progress).await;
        done.map_err(|e| e.into_error(|e| local_error(local, e), |e| sftp_error(e.into())))
    }
}

/// Size of the pieces a transfer is read and written in.
const CHUNK: usize = 64 * 1024;

fn local_error(path: &Path, e: std::io::Error) -> Error {
    Error::Io(std::io::Error::new(e.kind(), format!("{}: {e}", path.display())))
}

/// Which side of a copy failed.
enum CopyError {
    Read(std::io::Error),
    Write(std::io::Error),
}

impl CopyError {
    fn into_error(
        self,
        read: impl FnOnce(std::io::Error) -> Error,
        write: impl FnOnce(std::io::Error) -> Error,
    ) -> Error {
        match self {
            CopyError::Read(e) => read(e),
            CopyError::Write(e) => write(e),
        }
    }
}

/// Copy `from` to `to` and close `to` (for a remote file: wait until the
/// server confirmed every write). `start` bytes were copied before: progress
/// and the result count them.
async fn copy<R, W>(
    from: &mut R,
    to: &mut W,
    start: u64,
    total: u64,
    progress: &mut impl FnMut(u64, u64),
) -> std::result::Result<u64, CopyError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buffer = vec![0; CHUNK];
    let mut done = start;
    loop {
        let read = from.read(&mut buffer).await.map_err(CopyError::Read)?;
        if read == 0 {
            break;
        }
        to.write_all(&buffer[..read]).await.map_err(CopyError::Write)?;
        done += read as u64;
        progress(done, total);
    }
    to.shutdown().await.map_err(CopyError::Write)?;
    Ok(done)
}

/// An in-memory SFTP server for tests, also for other crates' tests
/// (feature `test-server`).
#[cfg(any(test, feature = "test-server"))]
pub mod test_server;

/// An [`Sftp`] client talking to a fresh in-memory server.
#[cfg(any(test, feature = "test-server"))]
pub async fn test_client() -> Sftp {
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    tokio::spawn(russh_sftp::server::run(theirs, test_server::MemoryFs::default()));
    Sftp::over(ours).await.expect("an SFTP session over the in-memory server")
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn client() -> Sftp {
        let (ours, theirs) = tokio::io::duplex(64 * 1024);
        tokio::spawn(russh_sftp::server::run(theirs, test_server::MemoryFs::default()));
        Sftp::over(ours).await.unwrap()
    }

    #[test]
    fn file_names_of_paths() {
        assert_eq!(file_name("/a/b"), "b");
        assert_eq!(file_name("/a/b/"), "b");
        assert_eq!(file_name("b"), "b");
        assert_eq!(file_name("/"), "/");
    }

    #[tokio::test]
    async fn uploads_and_downloads_in_chunks_with_progress() {
        let sftp = client().await;
        let dir = std::env::temp_dir().join(format!("wharfterm-sftp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (local, back) = (dir.join("up.bin"), dir.join("down.bin"));
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&local, &data).unwrap();

        let mut seen = Vec::new();
        let sent = sftp.upload(&local, "/up.bin", |done, total| seen.push((done, total))).await;
        assert_eq!(sent.unwrap(), 200_000);
        assert_eq!(seen.first(), Some(&(CHUNK as u64, 200_000)));
        assert_eq!(seen.last(), Some(&(200_000, 200_000)));
        assert_eq!(sftp.read("/up.bin").await.unwrap(), data);

        let mut last = (0, 0);
        let got = sftp.download("/up.bin", &back, |done, total| last = (done, total)).await;
        assert_eq!(got.unwrap(), 200_000);
        assert_eq!(last, (200_000, 200_000));
        assert_eq!(std::fs::read(&back).unwrap(), data);

        let missing = sftp.download("/none", &back, |_, _| {}).await.unwrap_err();
        assert!(matches!(missing, Error::Sftp(_)), "{missing}");
        let no_dir = dir.join("no/such/file");
        let local_missing = sftp.upload(&no_dir, "/x", |_, _| {}).await.unwrap_err();
        assert!(local_missing.to_string().contains("no/such/file"), "{local_missing}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn stopped_transfers_resume_where_they_stopped() {
        let sftp = client().await;
        let dir =
            std::env::temp_dir().join(format!("wharfterm-sftp-resume-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();

        // Download: 70 000 bytes are already here.
        sftp.write("/big.bin", &data).await.unwrap();
        let local = dir.join("big.bin");
        std::fs::write(&local, &data[..70_000]).unwrap();
        let mut seen = Vec::new();
        let got = sftp.resume_download("/big.bin", &local, |done, total| seen.push((done, total)));
        assert_eq!(got.await.unwrap(), 200_000);
        assert_eq!(seen.first(), Some(&(70_000 + CHUNK as u64, 200_000)));
        assert_eq!(std::fs::read(&local).unwrap(), data);

        // A local file larger than the remote one is fetched again whole.
        std::fs::write(&local, vec![1; 300_000]).unwrap();
        sftp.resume_download("/big.bin", &local, |_, _| {}).await.unwrap();
        assert_eq!(std::fs::read(&local).unwrap(), data);

        // Upload: the server has the first 70 000 bytes.
        sftp.write("/up.bin", &data[..70_000]).await.unwrap();
        let mut first = None;
        let sent = sftp.resume_upload(&local, "/up.bin", |done, _| {
            first.get_or_insert(done);
        });
        assert_eq!(sent.await.unwrap(), 200_000);
        assert_eq!(first, Some(70_000 + CHUNK as u64));
        assert_eq!(sftp.read("/up.bin").await.unwrap(), data);

        // Nothing there yet: a resume is a whole upload.
        sftp.resume_upload(&local, "/new.bin", |_, _| {}).await.unwrap();
        assert_eq!(sftp.read("/new.bin").await.unwrap(), data);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn files_and_directories() {
        let sftp = client().await;
        assert_eq!(sftp.canonicalize(".").await.unwrap(), "/");
        sftp.mkdir("/docs").await.unwrap();
        sftp.write("/b.txt", b"hello").await.unwrap();
        sftp.write("/a.txt", &[7; 100_000]).await.unwrap();
        assert_eq!(sftp.read("/b.txt").await.unwrap(), b"hello");
        assert_eq!(sftp.read("/a.txt").await.unwrap(), vec![7; 100_000]);

        let listed: Vec<(String, EntryKind, u64)> = sftp
            .list("/")
            .await
            .unwrap()
            .into_iter()
            .map(|entry| (entry.name, entry.kind, entry.size))
            .collect();
        let expected = [
            ("docs".to_owned(), EntryKind::Dir, 0),
            ("a.txt".to_owned(), EntryKind::File, 100_000),
            ("b.txt".to_owned(), EntryKind::File, 5),
        ];
        assert_eq!(listed, expected);
        let stat = sftp.stat("/b.txt").await.unwrap();
        assert_eq!(
            (stat.name.as_str(), stat.kind, stat.permissions),
            ("b.txt", EntryKind::File, Some(0o644))
        );

        sftp.rename("/b.txt", "/docs/c.txt").await.unwrap();
        assert_eq!(sftp.read("/docs/c.txt").await.unwrap(), b"hello");
        assert!(matches!(sftp.read("/b.txt").await, Err(Error::Sftp(_))));
        assert!(sftp.remove_dir("/docs").await.is_err(), "not empty");
        sftp.remove_file("/docs/c.txt").await.unwrap();
        sftp.remove_dir("/docs").await.unwrap();
        let names: Vec<String> =
            sftp.list("/").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.txt"]);
        let missing = sftp.stat("/nothing").await.unwrap_err().to_string();
        assert!(missing.starts_with("SFTP: "), "{missing}");
    }
}
