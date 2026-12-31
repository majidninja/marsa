//! File transfers over a terminal session's own bytes (XMODEM, YMODEM, ZMODEM),
//! for serial lines and other sessions without SFTP.

use std::path::PathBuf;

use tokio::io::{AsyncRead, AsyncWrite};
use wharfterm_core::{xmodem, zmodem};

/// One transfer a pane can run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// One file, XMODEM (the receiver keeps the padding of the last block).
    XmodemSend(PathBuf),
    /// One or more files, YMODEM batch.
    YmodemSend(Vec<PathBuf>),
    /// A YMODEM batch, into this folder.
    YmodemReceive(PathBuf),
    /// One or more files, ZMODEM (the `sz` side).
    ZmodemSend(Vec<PathBuf>),
    /// ZMODEM files (the `rz` side), into this folder.
    ZmodemReceive(PathBuf),
}

impl Job {
    /// What the pane shows before the other side answers.
    pub fn waiting(&self) -> String {
        match self {
            Job::XmodemSend(_) | Job::YmodemSend(_) | Job::ZmodemSend(_) => {
                "waiting for the receiver to start"
            }
            Job::YmodemReceive(_) | Job::ZmodemReceive(_) => "waiting for the sender to start",
        }
        .to_owned()
    }
}

/// Where received files are offered to be saved: the user's download
/// folder, else their home folder. Never the folder Wharfterm happened to be
/// started in.
pub fn download_folder() -> Option<PathBuf> {
    let dirs = directories::UserDirs::new()?;
    let downloads = dirs.download_dir().filter(|dir| dir.is_dir());
    Some(downloads.unwrap_or(dirs.home_dir()).to_path_buf())
}

/// Run `job` over `stream`. `progress` gets a line to show as it goes.
/// Returns what was done, or why it failed, as a line for the screen.
pub async fn run<S>(
    job: &Job,
    stream: &mut S,
    mut progress: impl FnMut(String),
) -> Result<String, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    match job {
        Job::XmodemSend(path) => {
            let mut file = tokio::fs::File::open(path).await.map_err(|e| failed(path, e))?;
            let sent = xmodem::send(stream, &mut file, |n| progress(format!("sent {n} bytes")));
            let sent = sent.await.map_err(|e| e.to_string())?;
            Ok(format!("XMODEM: sent {} ({sent} bytes)", path.display()))
        }
        Job::YmodemSend(paths) => {
            let mut report = |name: &str, n| progress(format!("{name}: sent {n} bytes"));
            let sent = xmodem::send_batch(stream, paths, &mut report).await;
            let sent = sent.map_err(|e| e.to_string())?;
            Ok(format!("YMODEM: sent {} file(s), {sent} bytes", paths.len()))
        }
        Job::YmodemReceive(folder) => {
            let mut report = |name: &str, n| progress(format!("{name}: received {n} bytes"));
            let saved = xmodem::receive_batch(stream, folder, &mut report).await;
            let saved = saved.map_err(|e| e.to_string())?;
            Ok(format!("YMODEM: received {} file(s) into {}", saved.len(), folder.display()))
        }
        Job::ZmodemSend(paths) => {
            let mut report = |name: &str, n| progress(format!("{name}: sent {n} bytes"));
            let sent = zmodem::send(stream, paths, &mut report).await;
            let sent = sent.map_err(|e| e.to_string())?;
            Ok(format!("ZMODEM: sent {} file(s), {sent} bytes", paths.len()))
        }
        Job::ZmodemReceive(folder) => {
            let mut report = |name: &str, n| progress(format!("{name}: received {n} bytes"));
            let saved = zmodem::receive(stream, folder, &mut report).await;
            let saved = saved.map_err(|e| e.to_string())?;
            Ok(format!("ZMODEM: received {} file(s) into {}", saved.len(), folder.display()))
        }
    }
}

fn failed(path: &std::path::Path, e: std::io::Error) -> String {
    format!("{}: {e}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_batch_goes_both_ways() {
        let dir =
            std::env::temp_dir().join(format!("wharfterm-file-transfer-{}", std::process::id()));
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a.txt"), b"hello").unwrap();
        let (mut near, mut far) = tokio::io::duplex(1024);
        let send = Job::YmodemSend(vec![from.join("a.txt")]);
        let receive = Job::YmodemReceive(to.clone());
        let mut lines = Vec::new();
        let (sent, received) = tokio::join!(
            run(&send, &mut near, |line| lines.push(line)),
            run(&receive, &mut far, |_| {}),
        );
        assert_eq!(sent.unwrap(), "YMODEM: sent 1 file(s), 5 bytes");
        assert!(received.unwrap().starts_with("YMODEM: received 1 file(s) into "));
        assert_eq!(lines, ["a.txt: sent 5 bytes"]);
        assert_eq!(std::fs::read(to.join("a.txt")).unwrap(), b"hello");
        let missing = run(&Job::XmodemSend(from.join("none")), &mut near, |_| {}).await;
        assert!(missing.unwrap_err().contains("none"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn zmodem_goes_both_ways() {
        let dir =
            std::env::temp_dir().join(format!("wharfterm-file-zmodem-{}", std::process::id()));
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("b.txt"), b"zmodem").unwrap();
        let (mut near, mut far) = tokio::io::duplex(1024);
        let send = Job::ZmodemSend(vec![from.join("b.txt")]);
        let receive = Job::ZmodemReceive(to.clone());
        let both =
            async { tokio::join!(run(&send, &mut near, |_| {}), run(&receive, &mut far, |_| {})) };
        let limit = std::time::Duration::from_secs(30);
        let (sent, received) = tokio::time::timeout(limit, both).await.unwrap();
        assert_eq!(sent.unwrap(), "ZMODEM: sent 1 file(s), 6 bytes");
        assert!(received.unwrap().starts_with("ZMODEM: received 1 file(s) into "));
        assert_eq!(std::fs::read(to.join("b.txt")).unwrap(), b"zmodem");
        assert_eq!(Job::ZmodemReceive(to).waiting(), "waiting for the sender to start");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
