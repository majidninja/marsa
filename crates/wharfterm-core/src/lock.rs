//! The lock screen's settings, the `[lock]` table: after how long away the
//! window asks for a password, and what is needed to check that password.
//!
//! It keeps people at this computer out of the open sessions. It is no
//! encryption: whoever can change the user's files can remove the table.

use argon2::{Algorithm, Argon2, Params, Version};
use data_encoding::BASE64;
use serde::{Deserialize, Serialize};

const DEFAULT_MINUTES: u32 = 60;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
/// The first field of a stored password: the way it was made. Other costs
/// will need another name.
const SCHEME: &str = "argon2id-64m-3";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    /// `argon2id-64m-3$salt$hash`, never the password itself. Empty: there is
    /// no lock.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Lock after this long without a key or the mouse; 0: only when asked.
    #[serde(default = "default_minutes")]
    pub after_minutes: u32,
    /// Ask for the password when Wharfterm opens as well.
    #[serde(default = "yes")]
    pub at_start: bool,
}

fn yes() -> bool {
    true
}

fn default_minutes() -> u32 {
    DEFAULT_MINUTES
}

impl Default for Lock {
    fn default() -> Lock {
        Lock { password: String::new(), after_minutes: DEFAULT_MINUTES, at_start: true }
    }
}

impl Lock {
    pub fn is_default(&self) -> bool {
        *self == Lock::default()
    }

    /// Is there a password to ask for? One that cannot be read is none:
    /// nobody could ever answer it.
    pub fn is_on(&self) -> bool {
        parts(&self.password).is_some()
    }

    /// Set the password. Slow on purpose, like [`Lock::opens`].
    pub fn set_password(&mut self, password: &str) -> Result<(), String> {
        let mut salt = [0; SALT_LEN];
        rand::fill(&mut salt);
        let hash = hash(password, &salt)?;
        self.password = format!("{SCHEME}${}${}", BASE64.encode(&salt), BASE64.encode(&hash));
        Ok(())
    }

    /// Is this the password?
    pub fn opens(&self, password: &str) -> bool {
        let Some((salt, expected)) = parts(&self.password) else { return false };
        let Ok(hash) = hash(password, &salt) else { return false };
        // All bytes are looked at, wherever the first difference is.
        hash.iter().zip(&expected).fold(0, |seen, (a, b)| seen | (a ^ b)) == 0
    }
}

fn parts(stored: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut fields = stored.split('$');
    if fields.next() != Some(SCHEME) {
        return None;
    }
    let mut bytes = |len| {
        let bytes = BASE64.decode(fields.next()?.as_bytes()).ok()?;
        (bytes.len() == len).then_some(bytes)
    };
    let found = (bytes(SALT_LEN)?, bytes(HASH_LEN)?);
    fields.next().is_none().then_some(found)
}

fn hash(password: &str, salt: &[u8]) -> Result<[u8; HASH_LEN], String> {
    let params = Params::new(64 * 1024, 3, 1, Some(HASH_LEN)).map_err(|e| e.to_string())?;
    let mut hash = [0; HASH_LEN];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut hash)
        .map_err(|e| e.to_string())?;
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_password_opens() {
        let mut lock = Lock::default();
        assert!(!lock.is_on() && !lock.opens(""));
        lock.set_password("s\u{e9}same").unwrap();
        assert!(lock.is_on() && lock.opens("s\u{e9}same"));
        assert!(!lock.opens("sesame") && !lock.opens(""));
        assert!(!lock.password.contains("same"));
        let first = lock.password.clone();
        lock.set_password("s\u{e9}same").unwrap();
        assert_ne!(lock.password, first, "a new salt each time");
    }

    #[test]
    fn a_damaged_password_is_no_lock() {
        let mut lock = Lock::default();
        lock.set_password("x").unwrap();
        let good = lock.password.clone();
        for bad in ["plain", "argon2id-64m-3$$", &good[..good.len() - 4], &format!("{good}$x")] {
            lock.password = bad.into();
            assert!(!lock.is_on() && !lock.opens("x"), "{bad}");
        }
    }
}
