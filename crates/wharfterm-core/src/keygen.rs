//! Making SSH keys, like `ssh-keygen`: a private key file and, beside it,
//! the `.pub` file whose line goes into a server's `authorized_keys`.

use std::io::Write;
use std::path::{Path, PathBuf};

use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey};

use crate::{Error, Result};

/// The kinds of key offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// ML-DSA-44 and Ed25519 in one key; both signatures must be right.
    /// Taken by OpenSSH 10.6 and later.
    #[default]
    PostQuantum,
    /// Taken by nearly every server.
    Ed25519,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::PostQuantum, Kind::Ed25519];

    /// The name `ssh-keygen -t` has for it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::PostQuantum => "mldsa44-ed25519",
            Kind::Ed25519 => "ed25519",
        }
    }

    pub fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.name() == name)
    }

    fn algorithm(self) -> Algorithm {
        match self {
            Kind::PostQuantum => Algorithm::MlDsa44Ed25519,
            Kind::Ed25519 => Algorithm::Ed25519,
        }
    }

    /// Where OpenSSH looks for such a key: `~/.ssh/id_...`.
    pub fn default_path(self) -> Option<PathBuf> {
        let name = format!("id_{}", self.name().replace('-', "_"));
        std::env::home_dir().map(|home| home.join(".ssh").join(name))
    }
}

/// A key just made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub private: PathBuf,
    pub public: PathBuf,
    /// The line for the server's `~/.ssh/authorized_keys`.
    pub line: String,
    pub fingerprint: String,
}

/// Where the public half of the key at `path` goes: `path` and `.pub`.
fn public_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".pub");
    name.into()
}

/// Make a key at `path`, encrypted unless `passphrase` is empty. Files that
/// exist are never overwritten. Takes a moment with a passphrase, on purpose.
pub fn make(path: &Path, kind: Kind, comment: &str, passphrase: &str) -> Result<Made> {
    let failed = |reason: String| Error::KeyFile { path: path.display().to_string(), reason };
    let public = public_path(path);
    for file in [path, &public] {
        if file.symlink_metadata().is_ok() {
            let name = file.file_name().unwrap_or_default().display();
            return Err(failed(format!("{name} exists already")));
        }
    }
    let said = |e: russh::keys::ssh_key::Error| failed(e.to_string());
    let mut rng = rand::rng();
    let mut key = PrivateKey::random(&mut rng, kind.algorithm()).map_err(said)?;
    // One line, whatever was typed: it ends up in `authorized_keys`.
    key.set_comment(comment.split_whitespace().collect::<Vec<_>>().join(" "));
    let line = key.public_key().to_openssh().map_err(said)?;
    let fingerprint = key.public_key().fingerprint(Default::default()).to_string();
    if !passphrase.is_empty() {
        key = key.encrypt(&mut rng, passphrase).map_err(said)?;
    }
    let text = key.to_openssh(LineEnding::LF).map_err(said)?;

    if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        create_folder(folder).map_err(|e| failed(e.to_string()))?;
    }
    write_new(path, text.as_bytes(), true).map_err(|e| failed(e.to_string()))?;
    if let Err(e) = write_new(&public, format!("{line}\n").as_bytes(), false) {
        // Half a pair helps nobody, and would block the next try.
        let _ = std::fs::remove_file(path);
        return Err(failed(e.to_string()));
    }
    Ok(Made { private: path.to_owned(), public, line, fingerprint })
}

/// Make the folder if needed, for its owner alone (as OpenSSH wants `~/.ssh`).
fn create_folder(folder: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// Write a file that must not exist yet. A `secret` one is readable by its
/// owner alone from the start; on Windows the user's folder sees to that.
fn write_new(path: &Path, data: &[u8], secret: bool) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, if secret { 0o600 } else { 0o644 });
    #[cfg(not(unix))]
    let _ = secret;
    let mut file = options.open(path)?;
    let written = file.write_all(data).and_then(|()| file.sync_all());
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::ssh::load_key;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("wharfterm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn keys_are_made_and_read_back() {
        let folder = folder("keygen");
        for kind in Kind::ALL {
            let path = folder.join("new").join(kind.name());
            let made = make(&path, kind, " ada\n@ work ", "").unwrap();
            assert!(made.line.starts_with(&format!("ssh-{} ", kind.name())));
            assert!(made.line.ends_with(" ada @ work"));
            assert_eq!(std::fs::read_to_string(&made.public).unwrap(), format!("{}\n", made.line));
            let key = load_key(&path, None).unwrap();
            assert_eq!(key.public_key().to_openssh().unwrap(), made.line);
            assert_eq!(Kind::parse(kind.name()), Some(kind));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&folder.join("new")), 0o700);
            assert_eq!(mode(&folder.join("new/ed25519")), 0o600);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_passphrase_is_needed_afterwards() {
        let folder = folder("keygen-secret");
        let path = folder.join("id");
        make(&path, Kind::PostQuantum, "", "correct horse").unwrap();
        assert!(matches!(load_key(&path, None), Err(Error::KeyEncrypted { .. })));
        assert!(load_key(&path, Some("wrong")).is_err());
        assert!(load_key(&path, Some("correct horse")).is_ok());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn nothing_is_overwritten() {
        let folder = folder("keygen-exists");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("id");
        for taken in [path.clone(), public_path(&path)] {
            std::fs::write(&taken, "mine").unwrap();
            let refused = make(&path, Kind::Ed25519, "", "").unwrap_err().to_string();
            assert!(refused.contains("exists already"), "{refused}");
            assert_eq!(std::fs::read_to_string(&taken).unwrap(), "mine");
            std::fs::remove_file(&taken).unwrap();
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
