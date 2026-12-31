//! `wharfterm scp <from> <to>`: copy one file to or from an SSH server.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::sftp_view::progress_text;
use crate::{saved, ssh};

/// One copy, as typed.
#[derive(Debug, PartialEq, Eq)]
enum Transfer {
    Upload { local: PathBuf, target: String, remote: String },
    Download { target: String, remote: String, local: PathBuf },
}

/// Parse the two arguments: exactly one is remote, `[user@]host[:port]:path`
/// (an empty path is the home directory).
fn parse(from: &str, to: &str) -> Result<Transfer, String> {
    match (remote(from), remote(to)) {
        (None, Some((target, remote))) => {
            Ok(Transfer::Upload { local: PathBuf::from(from), target, remote })
        }
        (Some((target, remote)), None) => {
            Ok(Transfer::Download { target, remote, local: PathBuf::from(to) })
        }
        (Some(_), Some(_)) => Err("copying between two servers is not supported".into()),
        (None, None) => Err("one side must be remote: [user@]host[:port]:path".into()),
    }
}

/// The SSH target and path of `[user@]host[:port]:path`; `None` for a local
/// path (no `:`, a `/` or `\` before the first `:`, or a drive letter).
fn remote(arg: &str) -> Option<(String, String)> {
    let (host, rest) = arg.split_once(':')?;
    if host.chars().count() < 2 || host.contains(['/', '\\']) {
        return None;
    }
    let (target, path) = match rest.split_once(':') {
        Some((port, path)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            (format!("{host}:{port}"), path)
        }
        _ => (host.to_owned(), rest),
    };
    let path = if path.is_empty() { "." } else { path };
    Some((target, path.to_owned()))
}

/// Shows progress on stderr when the whole percent changes.
struct Shown(Option<u64>);

impl Shown {
    fn update(&mut self, done: u64, total: u64) {
        let percent = done.saturating_mul(100).checked_div(total).unwrap_or(100);
        if self.0 != Some(percent) {
            self.0 = Some(percent);
            eprint!("\r{}   ", progress_text(done, total));
            let _ = std::io::stderr().flush();
        }
    }
}

pub async fn run(from: &str, to: &str) -> ExitCode {
    let copy = match parse(from, to) {
        Ok(copy) => copy,
        Err(message) => {
            eprintln!("wharfterm: {message}");
            return ExitCode::from(2);
        }
    };
    let target = match &copy {
        Transfer::Upload { target, .. } | Transfer::Download { target, .. } => target,
    };
    let ssh = match ssh::copier(target, &saved::Console).await {
        Ok(ssh) => ssh,
        Err(e) => {
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut shown = Shown(None);
    let progress = |done, total| shown.update(done, total);
    let result = match &copy {
        Transfer::Upload { local, remote, .. } => {
            let copied = ssh.scp_upload(local, remote, progress).await;
            copied.map(|()| format!("{} -> {target}:{remote}", local.display()))
        }
        Transfer::Download { remote, local, .. } => {
            let copied = ssh.scp_download(remote, local, progress).await;
            copied.map(|path| format!("{target}:{remote} -> {}", path.display()))
        }
    };
    if shown.0.is_some() {
        eprintln!();
    }
    match result {
        Ok(done) => {
            eprintln!("Copied {done}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("wharfterm: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_and_local_arguments() {
        let pair = |target: &str, path: &str| Some((target.to_owned(), path.to_owned()));
        assert_eq!(remote("ada@box:/srv/a.txt"), pair("ada@box", "/srv/a.txt"));
        assert_eq!(remote("box:2222:notes.txt"), pair("box:2222", "notes.txt"));
        assert_eq!(remote("box:"), pair("box", "."));
        assert_eq!(remote("box:a:b"), pair("box", "a:b"));
        assert_eq!(remote("notes.txt"), None);
        assert_eq!(remote("./a:b"), None);
        assert_eq!(remote(r"C:\Users\ada\a.txt"), None);
        assert_eq!(remote(":x"), None);
    }

    #[test]
    fn copy_directions() {
        let up = parse("a.txt", "box:/srv/").unwrap();
        let local = PathBuf::from("a.txt");
        let (target, remote) = ("box".to_owned(), "/srv/".to_owned());
        assert_eq!(up, Transfer::Upload { local, target, remote });
        let down = parse("ada@box:22:/etc/hosts", ".").unwrap();
        let (target, remote) = ("ada@box:22".to_owned(), "/etc/hosts".to_owned());
        assert_eq!(down, Transfer::Download { target, remote, local: PathBuf::from(".") });
        assert!(parse("a", "b").is_err());
        assert!(parse("x:a", "y:b").is_err());
    }
}
