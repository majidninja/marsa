//! Passwords and key passphrases, kept outside profiles.
//!
//! Code that needs a secret talks to a [`SecretStore`]. [`KeychainStore`]
//! keeps secrets in the operating system's credential store; [`MemoryStore`]
//! keeps them for the life of the process and serves as the test double.

mod keychain;

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use crate::Result;

pub use keychain::KeychainStore;

/// What a stored secret is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretKind {
    /// The login password of a profile.
    Password,
    /// The passphrase of the private key a profile uses.
    Passphrase,
}

/// Whether `name` is one the keychain entries of something other than a
/// profile are filed under: Miftah's (`miftah:root@db`) and those of
/// connections made without a profile (`ssh://root@db:22`). A profile
/// called so would be given that secret, so no profile is.
pub fn is_reserved(name: &str) -> bool {
    let name = name.trim_start().to_ascii_lowercase();
    name.starts_with("miftah:") || name.starts_with("miftah-") || name.contains("://")
}

/// `name` as a profile may be called: a reserved one ([`is_reserved`]) gets
/// a `_` before it, and its `://` loses a stroke.
pub fn profile_name(name: String) -> String {
    match is_reserved(&name) {
        true => format!("_{}", name.trim_start().replace("://", ":/")),
        false => name,
    }
}

/// A secret value. Its `Debug` output never shows the content, so it cannot
/// leak through logs or panic messages, and its memory is wiped when it is
/// dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl Secret {
    pub fn new(value: impl Into<String>) -> Secret {
        Secret(value.into())
    }

    /// The secret itself: pass it to the transport, never to a log.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<hidden>)")
    }
}

/// Where secrets are kept, addressed by profile name and kind.
pub trait SecretStore: Send + Sync {
    /// The stored secret, or `None` if there is none.
    fn get(&self, profile: &str, kind: SecretKind) -> Result<Option<Secret>>;
    /// Store a secret, replacing an earlier one.
    fn set(&self, profile: &str, kind: SecretKind, secret: Secret) -> Result<()>;
    /// Forget a secret. Deleting one that does not exist is not an error.
    fn delete(&self, profile: &str, kind: SecretKind) -> Result<()>;
}

/// Secrets held in memory only: gone when the process ends.
#[derive(Default)]
pub struct MemoryStore {
    secrets: Mutex<Map>,
}

type Map = HashMap<(String, SecretKind), Secret>;

impl MemoryStore {
    pub fn new() -> MemoryStore {
        MemoryStore::default()
    }

    fn with<T>(&self, action: impl FnOnce(&mut Map) -> T) -> T {
        // A poisoned lock only means another thread panicked; the map is intact.
        let mut secrets = self.secrets.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        action(&mut secrets)
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, profile: &str, kind: SecretKind) -> Result<Option<Secret>> {
        Ok(self.with(|secrets| secrets.get(&(profile.to_string(), kind)).cloned()))
    }

    fn set(&self, profile: &str, kind: SecretKind, secret: Secret) -> Result<()> {
        self.with(|secrets| secrets.insert((profile.to_string(), kind), secret));
        Ok(())
    }

    fn delete(&self, profile: &str, kind: SecretKind) -> Result<()> {
        self.with(|secrets| secrets.remove(&(profile.to_string(), kind)));
        Ok(())
    }
}

/// A saved secret taken out of the store for an encrypted export. Only ever
/// written inside a sealed bundle; `Debug` hides the value.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Exported {
    pub profile: String,
    pub kind: SecretKind,
    pub value: String,
}

impl fmt::Debug for Exported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Exported({:?}, {:?}, <hidden>)", self.profile, self.kind)
    }
}

const KINDS: [SecretKind; 2] = [SecretKind::Password, SecretKind::Passphrase];

/// Every saved secret of the named profiles.
pub fn export<'a>(
    store: &dyn SecretStore,
    profiles: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<Exported>> {
    let mut out = Vec::new();
    for profile in profiles {
        for kind in KINDS {
            if let Some(secret) = store.get(profile, kind)? {
                let value = secret.expose().to_string();
                out.push(Exported { profile: profile.to_string(), kind, value });
            }
        }
    }
    Ok(out)
}

/// Put back the exported secrets of the profiles in `only`, never over one the
/// store already has. Returns how many were stored.
pub fn restore(store: &dyn SecretStore, secrets: &[Exported], only: &[String]) -> Result<usize> {
    let mut stored = 0;
    for secret in secrets.iter().filter(|s| only.contains(&s.profile)) {
        if store.get(&secret.profile, secret.kind)?.is_none() {
            store.set(&secret.profile, secret.kind, Secret::new(secret.value.clone()))?;
            stored += 1;
        }
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_never_called_like_another_kind_of_secret() {
        for name in ["miftah:root@prod-db", " Miftah:x", "miftah-places:a@b", "ssh://root@db:22"] {
            assert!(is_reserved(name), "{name}");
            assert!(!is_reserved(&profile_name(name.to_owned())), "{name}");
        }
        for name in ["web-1", "miftah", "db: prod", "a/b"] {
            assert!(!is_reserved(name), "{name}");
            assert_eq!(profile_name(name.to_owned()), name);
        }
    }

    #[test]
    fn memory_store_sets_gets_replaces_and_deletes() {
        let store: Box<dyn SecretStore> = Box::new(MemoryStore::new());
        assert_eq!(store.get("web-1", SecretKind::Password).unwrap(), None);

        store.set("web-1", SecretKind::Password, Secret::new("first")).unwrap();
        store.set("web-1", SecretKind::Password, Secret::new("second")).unwrap();
        store.set("web-1", SecretKind::Passphrase, Secret::new("for the key")).unwrap();
        let password = store.get("web-1", SecretKind::Password).unwrap().unwrap();
        assert_eq!(password.expose(), "second");
        let passphrase = store.get("web-1", SecretKind::Passphrase).unwrap().unwrap();
        assert_eq!(passphrase.expose(), "for the key");
        assert_eq!(store.get("web-2", SecretKind::Password).unwrap(), None);

        store.delete("web-1", SecretKind::Password).unwrap();
        store.delete("web-1", SecretKind::Password).unwrap(); // already gone: fine
        assert_eq!(store.get("web-1", SecretKind::Password).unwrap(), None);
        assert!(store.get("web-1", SecretKind::Passphrase).unwrap().is_some());
    }

    #[test]
    fn debug_output_hides_the_secret() {
        let secret = Secret::new("hunter2");
        assert_eq!(format!("{secret:?}"), "Secret(<hidden>)");
        assert!(!format!("{:?}", Some(&secret)).contains("hunter2"));
        let exported =
            Exported { profile: "web".into(), kind: SecretKind::Password, value: "hunter2".into() };
        assert_eq!(format!("{exported:?}"), r#"Exported("web", Password, <hidden>)"#);
    }

    #[test]
    fn export_and_restore_never_overwrite() {
        let here = MemoryStore::new();
        here.set("web", SecretKind::Password, Secret::new("pw")).unwrap();
        here.set("web", SecretKind::Passphrase, Secret::new("pp")).unwrap();
        here.set("db", SecretKind::Password, Secret::new("dbpw")).unwrap();
        here.set("other", SecretKind::Password, Secret::new("not asked")).unwrap();
        let exported = export(&here, ["web", "db", "none"]).unwrap();
        assert_eq!(exported.len(), 3);
        assert!(exported.iter().all(|s| s.profile != "other"));

        let there = MemoryStore::new();
        there.set("db", SecretKind::Password, Secret::new("theirs")).unwrap();
        let only = ["web".to_string(), "db".to_string()];
        assert_eq!(restore(&there, &exported, &only).unwrap(), 2);
        assert_eq!(there.get("web", SecretKind::Passphrase).unwrap(), Some(Secret::new("pp")));
        assert_eq!(there.get("db", SecretKind::Password).unwrap(), Some(Secret::new("theirs")));
        // Profiles not in `only` (kept from before the import) get nothing.
        let fresh = MemoryStore::new();
        assert_eq!(restore(&fresh, &exported, &["db".to_string()]).unwrap(), 1);
        assert_eq!(fresh.get("web", SecretKind::Password).unwrap(), None);
    }
}
