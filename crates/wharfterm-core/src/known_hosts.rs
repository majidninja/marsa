//! OpenSSH `known_hosts` files: which host keys the user already trusts.
//!
//! Nothing here ever decides to trust a new key. [`check`] only reports what
//! the file says, and [`add`] is called after the user accepted a key.

use std::io::Write;
use std::path::{Path, PathBuf};

use data_encoding::BASE64;
use hmac::{Hmac, KeyInit, Mac};
use russh::keys::{Algorithm, PublicKey};
use sha1::Sha1;

use crate::{Error, Result, pattern};

/// What a `known_hosts` file says about a key presented by a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    /// The file lists exactly this key for the host.
    Trusted,
    /// The file has no key of this type for the host: the user must decide.
    Unknown,
    /// The file lists a different key of the same type, at `line`. Either the
    /// server was reinstalled or someone sits between us and it.
    Changed { line: usize },
    /// The key is marked `@revoked` at `line`.
    Revoked { line: usize },
}

/// The user's own file: `~/.ssh/known_hosts` (under the profile directory on
/// Windows, where OpenSSH keeps it too).
pub fn default_path() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

/// The contents of the file at `path`; a missing file is an empty one.
pub fn read(path: &Path) -> Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.into()),
    }
}

/// Decide what `text`, the contents of a `known_hosts` file, says about `key`
/// presented by `host` on `port`.
pub fn check(text: &str, host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
    let name = host_name(host, port);
    let mut trusted = false;
    let mut changed = None;
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let mut fields = line.split_whitespace().peekable();
        let marker = fields.next_if(|field| field.starts_with('@'));
        let (hosts, kind, data) = match (fields.next(), fields.next(), fields.next()) {
            (Some(hosts), Some(kind), Some(data)) => (hosts, kind, data),
            _ => continue,
        };
        if hosts.starts_with('#') {
            continue;
        }
        // A key type this build cannot parse must not hide the other lines.
        let recorded = match PublicKey::from_openssh(&format!("{kind} {data}")) {
            Ok(recorded) => recorded,
            Err(_) => continue,
        };
        // Host certificates are not supported, so a CA line trusts nothing.
        if marker == Some("@cert-authority") || !hosts_match(hosts, &name) {
            continue;
        }
        let same_key = recorded.key_data() == key.key_data();
        match marker {
            Some("@revoked") if same_key => return HostKeyStatus::Revoked { line: line_number },
            Some(_) => {}
            None if same_key => trusted = true,
            None if recorded.algorithm() == key.algorithm() => {
                changed = changed.or(Some(line_number));
            }
            None => {}
        }
    }
    match (trusted, changed) {
        (true, _) => HostKeyStatus::Trusted,
        (false, Some(line)) => HostKeyStatus::Changed { line },
        (false, None) => HostKeyStatus::Unknown,
    }
}

/// The types of the keys `text` lists for the host, to ask the server for one
/// of those: a server that also has a newer type would otherwise look like
/// one never seen before.
pub fn known_types(text: &str, host: &str, port: u16) -> Vec<Algorithm> {
    let name = host_name(host, port);
    let listed = text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        // Marked lines (`@revoked`, `@cert-authority`) trust no key.
        let hosts = fields.next().filter(|hosts| !hosts.starts_with(['@', '#']))?;
        let (kind, data) = (fields.next()?, fields.next()?);
        if !hosts_match(hosts, &name) {
            return None;
        }
        Some(PublicKey::from_openssh(&format!("{kind} {data}")).ok()?.algorithm())
    });
    listed.collect()
}

/// Append `key` for the host to the file at `path`, creating the file and its
/// directory if needed. Call this only after the user has accepted the key.
pub fn add(path: &Path, host: &str, port: u16, key: &PublicKey) -> Result<()> {
    if !is_host(host) {
        return Err(Error::Ssh(format!("not the name of one server: {host:?}")));
    }
    let key = key.to_openssh().map_err(|e| Error::Ssh(e.to_string()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let existing = read(path)?;
    let separator = if existing.is_empty() || existing.ends_with('\n') { "" } else { "\n" };
    let entry = format!("{separator}{} {key}\n", host_name(host, port));
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(entry.as_bytes())?;
    Ok(())
}

/// Whether `host` names one server: a host name or an address, with nothing
/// that means more in a `known_hosts` line (a space starts the key, a comma
/// the next name, `*` and `?` stand for any server, `!` and `|` mark other
/// kinds of entry). The name can come from another computer's answer.
pub fn is_host(host: &str) -> bool {
    let fine = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%');
    !host.is_empty() && host.len() <= 255 && host.chars().all(fine)
}

/// The name a host is filed under: `host`, or `[host]:port` off port 22.
fn host_name(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == 22 { host } else { format!("[{host}]:{port}") }
}

/// Does the first field of a line (`a,b*,!c` or a hashed `|1|salt|hash`)
/// cover the host called `name`?
fn hosts_match(field: &str, name: &str) -> bool {
    if let Some(hashed) = field.strip_prefix("|1|") {
        return hashed_match(hashed, name);
    }
    pattern::matches_any(field.split(','), name)
}

/// `salt|hash`, both base64, where hash = HMAC-SHA1(key: salt, data: name).
fn hashed_match(hashed: &str, name: &str) -> bool {
    let verify = || {
        let (salt, hash) = hashed.split_once('|')?;
        let salt = BASE64.decode(salt.as_bytes()).ok()?;
        let hash = BASE64.decode(hash.as_bytes()).ok()?;
        let mac = Hmac::<Sha1>::new_from_slice(&salt).ok()?;
        mac.chain_update(name).verify_slice(&hash).ok()
    };
    verify().is_some()
}

#[cfg(test)]
mod tests {
    use super::HostKeyStatus::Changed;
    use super::*;
    use russh::keys::{EcdsaCurve, PrivateKey};

    fn new_key(algorithm: Algorithm) -> PublicKey {
        PrivateKey::random(&mut rand::rng(), algorithm).unwrap().public_key().clone()
    }

    fn ed25519() -> PublicKey {
        new_key(Algorithm::Ed25519)
    }

    fn line(hosts: &str, key: &PublicKey) -> String {
        format!("{hosts} {}\n", key.to_openssh().unwrap())
    }

    /// A name from another computer's answer must not become a line that
    /// trusts the key for other servers, or for all of them.
    #[test]
    fn only_the_name_of_one_server_is_recorded() {
        let path = std::env::temp_dir().join(format!("wharfterm-kh-names-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let key = ed25519();
        for host in ["bank.example,*", "*", "a b", "a\nb.example", "!x", "|1|a|b", "", "a?"] {
            assert!(add(&path, host, 22, &key).is_err(), "{host:?}");
        }
        assert!(!path.exists(), "nothing was written");
        for host in ["db1", "db-1.example.org", "10.0.0.5", "fe80::1%eth0", "bücher.example"] {
            add(&path, host, 2222, &key).unwrap();
            let text = read(&path).unwrap();
            assert_eq!(check(&text, host, 2222, &key), HostKeyStatus::Trusted, "{host}");
        }
        assert_eq!(check(&read(&path).unwrap(), "other", 2222, &key), HostKeyStatus::Unknown);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn listed_key_is_trusted_and_others_are_unknown_or_changed() {
        let (key, other) = (ed25519(), ed25519());
        let text = format!("# my servers\n\n{}", line("alpha.test,10.0.0.1", &key));
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "10.0.0.1", 22, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "ALPHA.test", 22, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "beta.test", 22, &key), HostKeyStatus::Unknown);
        assert_eq!(check(&text, "alpha.test", 22, &other), Changed { line: 3 });
        assert_eq!(check("", "alpha.test", 22, &key), HostKeyStatus::Unknown);
    }

    #[test]
    fn a_key_of_another_type_is_unknown_not_changed() {
        let key = ed25519();
        let ecdsa = new_key(Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 });
        let text = line("alpha.test", &key);
        assert_eq!(check(&text, "alpha.test", 22, &ecdsa), HostKeyStatus::Unknown);
        // Once both are listed, each is trusted and a third key is a change.
        let text = text + &line("alpha.test", &ecdsa);
        assert_eq!(check(&text, "alpha.test", 22, &ecdsa), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "alpha.test", 22, &ed25519()), Changed { line: 1 });
    }

    #[test]
    fn the_types_listed_for_a_host() {
        let ecdsa = Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 };
        let text = line("alpha.test", &new_key(ecdsa.clone()))
            + &line("beta.test", &ed25519())
            + &line("@revoked alpha.test", &ed25519())
            + &line("alpha.test", &new_key(Algorithm::MlDsa44Ed25519));
        assert_eq!(known_types(&text, "alpha.test", 22), [ecdsa, Algorithm::MlDsa44Ed25519]);
        assert_eq!(known_types(&text, "beta.test", 22), [Algorithm::Ed25519]);
        assert!(known_types(&text, "alpha.test", 2222).is_empty());
    }

    #[test]
    fn other_ports_are_separate_entries() {
        let key = ed25519();
        let text = line("[alpha.test]:2222", &key);
        assert_eq!(check(&text, "alpha.test", 2222, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Unknown);
        assert_eq!(check(&text, "alpha.test", 2200, &key), HostKeyStatus::Unknown);
    }

    #[test]
    fn wildcards_and_negation() {
        let key = ed25519();
        let text = line("*.lab.test,!gw.lab.test,node?", &key);
        assert_eq!(check(&text, "db.lab.test", 22, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "node7", 22, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "gw.lab.test", 22, &key), HostKeyStatus::Unknown);
        assert_eq!(check(&text, "node12", 22, &key), HostKeyStatus::Unknown);
        assert_eq!(check(&text, "lab.test", 22, &key), HostKeyStatus::Unknown);
    }

    #[test]
    fn hashed_host_names() {
        let key = ed25519();
        let salt = b"twenty bytes of salt";
        let mac = Hmac::<Sha1>::new_from_slice(salt).unwrap().chain_update("[alpha.test]:2222");
        let hash = mac.finalize().into_bytes();
        let hosts = format!("|1|{}|{}", BASE64.encode(salt), BASE64.encode(&hash));
        let text = line(&hosts, &key);
        assert_eq!(check(&text, "alpha.test", 2222, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Unknown);
        assert_eq!(check(&text, "alpha.test", 2222, &ed25519()), Changed { line: 1 });
        // Damaged hashes match nothing and break nothing.
        let text = line("|1|not base64|x", &key) + &line("|1|AAAA", &key);
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Unknown);
    }

    #[test]
    fn revoked_keys_and_certificate_authorities() {
        let key = ed25519();
        let text = line("alpha.test", &key) + &line("@revoked *", &key);
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Revoked { line: 2 });
        // Revoking one key says nothing about another.
        assert_eq!(check(&text, "alpha.test", 22, &ed25519()), Changed { line: 1 });
        // A CA line is not a host key line.
        let text = line("@cert-authority *.test", &key);
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Unknown);
    }

    #[test]
    fn unreadable_lines_are_skipped() {
        let key = ed25519();
        let text = format!(
            "alpha.test\nalpha.test ssh-ed25519\nalpha.test ssh-future AAAA\n{}",
            line("alpha.test", &key)
        );
        assert_eq!(check(&text, "alpha.test", 22, &key), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "alpha.test", 22, &ed25519()), Changed { line: 4 });
    }

    #[test]
    fn add_creates_the_file_and_appends_to_it() {
        let name = format!("wharfterm-test-known-hosts-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let path = dir.join("ssh").join("known_hosts");
        let (first, second) = (ed25519(), ed25519());

        assert_eq!(read(&path).unwrap(), "");
        add(&path, "alpha.test", 22, &first).unwrap();
        // A file whose last line has no newline must not swallow the new entry.
        let mut text = read(&path).unwrap();
        text.push_str("# a comment without a newline");
        std::fs::write(&path, text).unwrap();
        add(&path, "Alpha.test", 2222, &second).unwrap();

        let text = read(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.ends_with('\n'));
        assert_eq!(check(&text, "alpha.test", 22, &first), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "alpha.test", 2222, &second), HostKeyStatus::Trusted);
        assert_eq!(check(&text, "alpha.test", 22, &second), Changed { line: 1 });
    }
}
