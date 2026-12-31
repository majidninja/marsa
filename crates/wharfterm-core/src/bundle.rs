//! Passphrase-sealed bundles: bytes encrypted for export to a file.
//!
//! Layout (all integers little-endian):
//!
//! ```text
//! "WHARFTERM-BUNDLE 1\n"   magic and version
//! u32 memory_kib       Argon2id cost
//! u32 passes
//! u32 lanes
//! [16] salt            random per bundle
//! [12] nonce           random per bundle
//! ...  ciphertext      AES-256-GCM, 16-byte tag at the end
//! ```
//!
//! The key is Argon2id(passphrase, salt) with the costs from the header; the
//! whole header is authenticated as associated data, so a changed byte anywhere
//! makes [`open`] fail instead of returning garbage.

use aes_gcm::Aes256Gcm;
use aes_gcm::aead::{Aead, Key, KeyInit, Nonce, Payload};
use argon2::{Algorithm, Argon2, Params, Version};

use crate::profile::ProfileFile;
use crate::secrets::Exported;

/// The first bytes of every bundle.
pub const MAGIC: &[u8] = b"WHARFTERM-BUNDLE 1\n";

const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const HEADER_LEN: usize = MAGIC.len() + 12 + SALT_LEN + NONCE_LEN;
const TAG_LEN: usize = 16;

/// Argon2id work factors stored in the bundle header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    /// Memory in KiB.
    pub memory_kib: u32,
    /// Number of passes over the memory.
    pub passes: u32,
    /// Degree of parallelism.
    pub lanes: u32,
}

impl Cost {
    /// What [`seal`] uses: 64 MiB, 3 passes, 1 lane.
    pub const DEFAULT: Cost = Cost { memory_kib: 64 * 1024, passes: 3, lanes: 1 };

    /// The most a bundle may ask for when it is opened (1 GiB, 16 passes, 16
    /// lanes), so a hostile file cannot make [`open`] eat the machine.
    pub const MAX: Cost = Cost { memory_kib: 1024 * 1024, passes: 16, lanes: 16 };

    fn within_max(self) -> bool {
        self.memory_kib <= Cost::MAX.memory_kib
            && self.passes <= Cost::MAX.passes
            && self.lanes <= Cost::MAX.lanes
    }
}

/// Why a bundle could not be sealed or opened.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("not a Wharfterm bundle")]
    NotABundle,
    #[error("this bundle was written by a newer Wharfterm (format {0})")]
    UnknownVersion(String),
    #[error("the bundle is cut short")]
    Truncated,
    #[error("the bundle asks for more work than allowed to open it")]
    CostTooHigh,
    #[error("wrong passphrase, or the bundle was changed or damaged")]
    Rejected,
    #[error("the passphrase is empty")]
    EmptyPassphrase,
    #[error("key derivation failed: {0}")]
    Kdf(String),
    #[error("no random numbers from the system: {0}")]
    Random(String),
}

/// Seals `plain` with `passphrase` using [`Cost::DEFAULT`].
pub fn seal(passphrase: &str, plain: &[u8]) -> Result<Vec<u8>, Error> {
    seal_with(passphrase, plain, Cost::DEFAULT)
}

/// Seals `plain` with `passphrase` and the given Argon2id cost.
pub fn seal_with(passphrase: &str, plain: &[u8], cost: Cost) -> Result<Vec<u8>, Error> {
    seal_as(MAGIC, passphrase, plain, cost)
}

/// [`seal_with`] for a file that begins with `magic`.
fn seal_as(magic: &[u8], passphrase: &str, plain: &[u8], cost: Cost) -> Result<Vec<u8>, Error> {
    if passphrase.is_empty() {
        return Err(Error::EmptyPassphrase);
    }
    if !cost.within_max() {
        return Err(Error::CostTooHigh);
    }
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut salt).map_err(|e| Error::Random(e.to_string()))?;
    getrandom::fill(&mut nonce).map_err(|e| Error::Random(e.to_string()))?;

    let mut out = Vec::with_capacity(HEADER_LEN + plain.len() + TAG_LEN);
    out.extend_from_slice(magic);
    out.extend_from_slice(&cost.memory_kib.to_le_bytes());
    out.extend_from_slice(&cost.passes.to_le_bytes());
    out.extend_from_slice(&cost.lanes.to_le_bytes());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);

    let cipher = cipher(passphrase, &salt, cost)?;
    let sealed = cipher
        .encrypt(&Nonce::<Aes256Gcm>::from(nonce), Payload { msg: plain, aad: &out })
        .map_err(|_| Error::Rejected)?;
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens a bundle made by [`seal`]: the original bytes, or an error when the
/// passphrase is wrong or any byte of the bundle was changed.
pub fn open(passphrase: &str, bundle: &[u8]) -> Result<Vec<u8>, Error> {
    let first_line = bundle.split(|&b| b == b'\n').next().unwrap_or_default();
    // Files made before 0.5 begin with the name the app had then.
    let version = first_line
        .strip_prefix(b"WHARFTERM-BUNDLE ")
        .or_else(|| first_line.strip_prefix(crate::legacy::BUNDLE_PREFIX));
    match version {
        None => return Err(Error::NotABundle),
        Some(b"1") => {}
        Some(version) => {
            return Err(Error::UnknownVersion(String::from_utf8_lossy(version).into_owned()));
        }
    }
    let magic_len = first_line.len() + 1;
    let header_len = magic_len + HEADER_LEN - MAGIC.len();
    if bundle.len() < header_len + TAG_LEN {
        return Err(Error::Truncated);
    }
    let (header, sealed) = bundle.split_at(header_len);
    let word = |at: usize| {
        let start = magic_len + 4 * at;
        u32::from_le_bytes([header[start], header[start + 1], header[start + 2], header[start + 3]])
    };
    let cost = Cost { memory_kib: word(0), passes: word(1), lanes: word(2) };
    if !cost.within_max() {
        return Err(Error::CostTooHigh);
    }
    let salt = &header[magic_len + 12..magic_len + 12 + SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&header[header_len - NONCE_LEN..]);

    // A header Argon2 refuses (zero passes, too little memory) was not made by
    // `seal`: treat it like any other damage.
    let cipher = cipher(passphrase, salt, cost).map_err(|_| Error::Rejected)?;
    cipher
        .decrypt(&Nonce::<Aes256Gcm>::from(nonce), Payload { msg: sealed, aad: header })
        .map_err(|_| Error::Rejected)
}

fn cipher(passphrase: &str, salt: &[u8], cost: Cost) -> Result<Aes256Gcm, Error> {
    let params = Params::new(cost.memory_kib, cost.passes, cost.lanes, Some(32))
        .map_err(|e| Error::Kdf(e.to_string()))?;
    // Wiped when it goes out of scope.
    let mut key = zeroize::Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut *key)
        .map_err(|e| Error::Kdf(e.to_string()))?;
    Ok(Aes256Gcm::new(&Key::<Aes256Gcm>::from(*key)))
}

/// What `wharfterm export` seals: the profile file and, only when asked for, the
/// saved secrets of its profiles (as `[[secret]]` tables after the file).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contents {
    pub file: ProfileFile,
    pub secrets: Vec<Exported>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Secrets {
    #[serde(default, rename = "secret")]
    secrets: Vec<Exported>,
}

impl Contents {
    pub fn to_text(&self) -> String {
        // The lock belongs to this computer, and its password to nobody else.
        let file = ProfileFile { lock: Default::default(), ..self.file.clone() };
        let mut text = file.to_toml();
        if !self.secrets.is_empty() {
            let secrets = Secrets { secrets: self.secrets.clone() };
            text.push('\n');
            text.push_str(&toml::to_string(&secrets).expect("secrets always serialize"));
        }
        text
    }

    pub fn parse(text: &str) -> crate::Result<Contents> {
        let file = ProfileFile::parse(text)?;
        let Secrets { secrets } = toml::from_str(text)?;
        Ok(Contents { file, secrets })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::SecretKind;

    #[test]
    fn the_lock_stays_here() {
        let mut file = ProfileFile::default();
        file.lock.set_password("mine").unwrap();
        assert_eq!(ProfileFile::parse(&file.to_toml()).unwrap(), file);
        let text = Contents { file: file.clone(), secrets: Vec::new() }.to_text();
        assert!(!text.contains("lock") && !text.contains(&file.lock.password));
        let lock = file.lock.clone();
        let mut other = ProfileFile::default();
        other.lock.set_password("theirs").unwrap();
        file.absorb(other, true);
        assert_eq!(file.lock, lock);
    }

    #[test]
    fn contents_carry_secrets_after_the_profile_file() {
        let file = ProfileFile::parse(
            "[[profile]]\nname = \"db\"\nprotocol = \"tcp\"\nhost = \"db.lan\"\nport = 5432\n",
        )
        .unwrap();
        let plain = Contents { file: file.clone(), secrets: vec![] };
        assert_eq!(plain.to_text(), file.to_toml());
        assert_eq!(Contents::parse(&plain.to_text()).unwrap(), plain);
        let secret =
            Exported { profile: "db".into(), kind: SecretKind::Passphrase, value: "s\"x".into() };
        let with = Contents { file, secrets: vec![secret] };
        let text = with.to_text();
        assert!(text.contains("[[secret]]") && text.contains("kind = \"passphrase\""), "{text}");
        assert_eq!(Contents::parse(&text).unwrap(), with);
        // The profile file alone (what `wharfterm import` reads) ignores the secrets.
        assert_eq!(ProfileFile::parse(&text).unwrap(), with.file);
    }

    // Cheap enough for debug-build tests; the real default is checked apart.
    const CHEAP: Cost = Cost { memory_kib: 64, passes: 1, lanes: 1 };

    #[test]
    fn round_trip() {
        let plain = b"[[profile]]\nname = \"web\"\n";
        let sealed = seal_with("correct horse", plain, CHEAP).unwrap();
        assert!(sealed.starts_with(MAGIC));
        assert_eq!(sealed.len(), HEADER_LEN + plain.len() + TAG_LEN);
        assert!(!sealed.windows(5).any(|w| w == b"name "), "plain text visible");
        assert_eq!(open("correct horse", &sealed).unwrap(), plain);
        assert_eq!(
            open("correct horse", &seal_with("correct horse", b"", CHEAP).unwrap()),
            Ok(vec![])
        );
    }

    #[test]
    fn salt_and_nonce_differ_each_time() {
        let a = seal_with("p", b"same", CHEAP).unwrap();
        let b = seal_with("p", b"same", CHEAP).unwrap();
        assert_ne!(a[MAGIC.len() + 12..HEADER_LEN], b[MAGIC.len() + 12..HEADER_LEN]);
        assert_ne!(a[HEADER_LEN..], b[HEADER_LEN..]);
    }

    #[test]
    fn wrong_passphrase_is_rejected() {
        let sealed = seal_with("right", b"secret stuff", CHEAP).unwrap();
        assert_eq!(open("wrong", &sealed), Err(Error::Rejected));
        assert_eq!(open("", &sealed), Err(Error::Rejected));
    }

    #[test]
    fn any_changed_byte_is_rejected() {
        let sealed = seal_with("p", b"twelve bytes", CHEAP).unwrap();
        for at in MAGIC.len()..sealed.len() {
            let mut bad = sealed.clone();
            bad[at] ^= 0x01;
            assert!(open("p", &bad).is_err(), "byte {at} changed but opened");
        }
    }

    /// A file exported before 0.5, when the app had another name.
    #[test]
    fn a_file_with_the_old_name_still_opens() {
        let magic = [crate::legacy::BUNDLE_PREFIX, b"1\n"].concat();
        let sealed = seal_as(&magic, "p", b"old data", CHEAP).unwrap();
        assert!(!sealed.starts_with(MAGIC));
        assert_eq!(open("p", &sealed).unwrap(), b"old data");
        assert_eq!(open("q", &sealed), Err(Error::Rejected));
        assert_eq!(open("p", &sealed[..sealed.len() - 9]), Err(Error::Truncated));
        let mut newer = [crate::legacy::BUNDLE_PREFIX, b"2\n"].concat();
        newer.extend_from_slice(&sealed[magic.len()..]);
        assert_eq!(open("p", &newer), Err(Error::UnknownVersion("2".into())));
    }

    #[test]
    fn not_a_bundle_truncated_or_newer() {
        assert_eq!(open("p", b"[[profile]]\n"), Err(Error::NotABundle));
        assert_eq!(open("p", b""), Err(Error::NotABundle));
        let sealed = seal_with("p", b"data", CHEAP).unwrap();
        assert_eq!(open("p", &sealed[..HEADER_LEN + 3]), Err(Error::Truncated));
        let mut newer = b"WHARFTERM-BUNDLE 2\n".to_vec();
        newer.extend_from_slice(&sealed[MAGIC.len()..]);
        assert_eq!(open("p", &newer), Err(Error::UnknownVersion("2".into())));
    }

    #[test]
    fn costs_are_bounded() {
        let mut sealed = seal_with("p", b"data", CHEAP).unwrap();
        sealed[MAGIC.len()..MAGIC.len() + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(open("p", &sealed), Err(Error::CostTooHigh));
        let huge = Cost { passes: 17, ..CHEAP };
        assert_eq!(seal_with("p", b"", huge), Err(Error::CostTooHigh));
        assert_eq!(seal_with("", b"", CHEAP), Err(Error::EmptyPassphrase));
    }

    #[test]
    fn default_cost_round_trip() {
        let sealed = seal("p", b"data").unwrap();
        assert_eq!(sealed[MAGIC.len()..MAGIC.len() + 4], (64u32 * 1024).to_le_bytes());
        assert_eq!(open("p", &sealed).unwrap(), b"data");
    }
}
