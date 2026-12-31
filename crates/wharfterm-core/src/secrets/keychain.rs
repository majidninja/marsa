//! [`SecretStore`] in the credential store of the operating system: Keychain
//! on macOS, Credential Manager on Windows, the Secret Service (GNOME
//! Keyring, KWallet, KeePassXC, ...) elsewhere, reached over D-Bus in pure
//! Rust so that no system library is needed to build.

use keyring::Entry;

use super::{Secret, SecretKind, SecretStore};
use crate::{Error, Result, legacy};

/// The name all Wharfterm entries are filed under in the credential store.
const SERVICE: &str = "wharfterm";

/// Secrets in the credential store of the operating system.
///
/// Every call talks to the store and may block (a locked keyring asks the
/// user to unlock it): call it from `spawn_blocking`, never from the UI
/// thread or an async task.
///
/// Entries are filed by profile name, so a renamed profile no longer finds
/// its secrets.
#[derive(Debug, Default, Clone, Copy)]
pub struct KeychainStore;

impl KeychainStore {
    pub fn new() -> KeychainStore {
        KeychainStore
    }
}

impl SecretStore for KeychainStore {
    fn get(&self, profile: &str, kind: SecretKind) -> Result<Option<Secret>> {
        match found(entry(profile, kind)?.get_password())? {
            Some(secret) => Ok(Some(secret)),
            None => Ok(adopted(profile, kind)),
        }
    }

    fn set(&self, profile: &str, kind: SecretKind, secret: Secret) -> Result<()> {
        entry(profile, kind)?.set_password(secret.expose()).map_err(|e| secrets_error(&e))
    }

    fn delete(&self, profile: &str, kind: SecretKind) -> Result<()> {
        // A copy saved before 0.5 would come back at the next `get`.
        if let Ok(old) = Entry::new(legacy::NAME, &account(profile, kind)) {
            let _ = old.delete_credential();
        }
        deleted(entry(profile, kind)?.delete_credential())
    }
}

/// A secret saved by a version before 0.5, filed under the name the app had
/// then: moved to today's name, so it is found there from now on. `None` if
/// there is none or the store will not take it.
fn adopted(profile: &str, kind: SecretKind) -> Option<Secret> {
    let old = Entry::new(legacy::NAME, &account(profile, kind)).ok()?;
    let secret = found(old.get_password()).ok()??;
    let moved = entry(profile, kind)
        .and_then(|new| new.set_password(secret.expose()).map_err(|e| secrets_error(&e)));
    if moved.is_ok() {
        let _ = old.delete_credential();
    }
    Some(secret)
}

fn entry(profile: &str, kind: SecretKind) -> Result<Entry> {
    Entry::new(SERVICE, &account(profile, kind)).map_err(|e| secrets_error(&e))
}

/// The account name of an entry, as the user sees it in the keychain.
fn account(profile: &str, kind: SecretKind) -> String {
    let kind = match kind {
        SecretKind::Password => "password",
        SecretKind::Passphrase => "key passphrase",
    };
    format!("{profile} ({kind})")
}

fn found(result: keyring::Result<String>) -> Result<Option<Secret>> {
    match result {
        Ok(value) => Ok(Some(Secret::new(value))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(secrets_error(&error)),
    }
}

fn deleted(result: keyring::Result<()>) -> Result<()> {
    match result {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(secrets_error(&error)),
    }
}

fn secrets_error(error: &keyring::Error) -> Error {
    let reason = match error {
        // These two carry the stored bytes, which must not reach a message.
        keyring::Error::BadEncoding(_) | keyring::Error::BadDataFormat(..) => {
            "the stored value is not text".to_string()
        }
        other => other.to_string(),
    };
    Error::Secrets(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_profile_and_kind_has_its_own_account() {
        assert_eq!(account("web-1", SecretKind::Password), "web-1 (password)");
        assert_eq!(account("web-1", SecretKind::Passphrase), "web-1 (key passphrase)");
        assert_ne!(account("web-1", SecretKind::Password), account("web-2", SecretKind::Password));
    }

    #[test]
    fn a_missing_entry_is_not_an_error() {
        let secret = found(Ok("s3cret".to_string())).unwrap().unwrap();
        assert_eq!(secret.expose(), "s3cret");
        assert_eq!(found(Err(keyring::Error::NoEntry)).unwrap(), None);
        assert!(deleted(Ok(())).is_ok());
        assert!(deleted(Err(keyring::Error::NoEntry)).is_ok());
    }

    #[test]
    fn store_failures_are_secrets_errors_without_the_stored_bytes() {
        let error = found(Err(keyring::Error::NoDefaultStore)).unwrap_err();
        assert!(matches!(error, Error::Secrets(_)), "{error:?}");
        assert!(error.to_string().starts_with("secret store: "), "{error}");
        assert!(matches!(deleted(Err(keyring::Error::NoDefaultStore)), Err(Error::Secrets(_))));

        let error = secrets_error(&keyring::Error::BadEncoding(b"hunter2".to_vec()));
        assert_eq!(error.to_string(), "secret store: the stored value is not text");
        assert!(!format!("{error:?}").contains("104, 117"), "{error:?}");
    }

    /// The store of this machine, whatever its state (CI on Linux has no
    /// Secret Service at all): an answer or an error, never a panic.
    #[test]
    fn asking_the_real_store_for_an_unknown_profile() {
        let store = KeychainStore::new();
        match store.get("wharfterm-test-profile-that-does-not-exist", SecretKind::Password) {
            Ok(found) => assert_eq!(found, None),
            Err(error) => assert!(matches!(error, Error::Secrets(_)), "{error:?}"),
        }
    }

    /// Writes to the real credential store. Runs by itself on Windows, where
    /// Credential Manager needs no unlocking; elsewhere it could wait for an
    /// unlock prompt: `cargo test -p wharfterm-core keychain -- --ignored`.
    #[test]
    #[cfg_attr(not(windows), ignore = "needs an unlocked keychain or Secret Service")]
    fn real_store_round_trip() {
        let store = KeychainStore::new();
        let profile = format!("wharfterm-test-{}", std::process::id());
        let kind = SecretKind::Passphrase;
        store.delete(&profile, kind).unwrap(); // nothing there yet: fine
        assert_eq!(store.get(&profile, kind).unwrap(), None);

        store.set(&profile, kind, Secret::new("first")).unwrap();
        store.set(&profile, kind, Secret::new("second")).unwrap();
        assert_eq!(store.get(&profile, kind).unwrap().unwrap().expose(), "second");
        assert_eq!(store.get(&profile, SecretKind::Password).unwrap(), None);

        store.delete(&profile, kind).unwrap();
        assert_eq!(store.get(&profile, kind).unwrap(), None);
    }
}
