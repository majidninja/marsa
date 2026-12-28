//! What an SSH connection is protected with: which algorithms are offered,
//! in what order, and which ones the server agreed to.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use russh::keys::Algorithm;
use russh::{Names, Preferred, kex};

/// Key exchanges a quantum computer is not known to break. Each is a hybrid:
/// an attacker has to break the classical half as well, so none is weaker
/// than what it replaces.
const POST_QUANTUM: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::SNTRUP761X25519_SHA512,
    kex::SNTRUP761X25519_SHA512_OPENSSH,
    kex::MLKEM768NISTP256_SHA256,
    kex::MLKEM1024NISTP384_SHA384,
];

/// For servers without any of those. Listed here and not left to russh,
/// whose own list got shorter: a server that worked must keep working.
const CLASSICAL: &[kex::Name] = &[
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
];

/// Not key exchanges, but announced in the same list.
const EXTENSIONS: &[kex::Name] = &[
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_SUPPORT_AS_SERVER,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
];

/// What to offer a server whose keys of `known_types` are trusted already.
/// Those types are asked for first, so that a server which got a newer key
/// as well is still recognised; a new server is asked for a post-quantum one.
pub(super) fn preferred(known_types: &[Algorithm], post_quantum_only: bool) -> Preferred {
    let classical = if post_quantum_only { &[] } else { CLASSICAL };
    // One RSA key goes by three names, one for each signature hash.
    let rsa = |key: &Algorithm| matches!(key, Algorithm::Rsa { .. });
    let known =
        |key: &Algorithm| known_types.iter().any(|known| known == key || (rsa(known) && rsa(key)));
    let mut keys = Preferred::DEFAULT.key.into_owned();
    keys.sort_by_key(|key| (!known(key), !is_post_quantum_key(key)));
    Preferred {
        kex: Cow::Owned([POST_QUANTUM, classical, EXTENSIONS].concat()),
        key: Cow::Owned(keys),
        ..Preferred::DEFAULT
    }
}

fn is_post_quantum_key(key: &Algorithm) -> bool {
    matches!(key, Algorithm::MlDsa44Ed25519 | Algorithm::MlDsa87P384)
}

/// What a connection is protected with, by the names SSH gives them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Security {
    /// The key exchange, such as `mlkem768x25519-sha256`. It protects what
    /// is sent, also from someone who records it now to decrypt it later.
    pub key_exchange: String,
    pub post_quantum: bool,
    pub cipher: String,
    /// The type of the key the server proved itself with.
    pub host_key: String,
    pub host_key_post_quantum: bool,
    /// The type of the key used to log in; `None` for a password.
    pub login_key: Option<String>,
    pub login_key_post_quantum: bool,
}

/// Filled in while connecting, and again whenever new keys are agreed on.
#[derive(Clone, Default)]
pub(super) struct Shared(Arc<Mutex<Security>>);

impl Shared {
    fn change(&self, change: impl FnOnce(&mut Security)) {
        change(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()));
    }

    pub fn agreed(&self, names: &Names) {
        self.change(|security| {
            security.key_exchange = names.kex.as_ref().to_owned();
            security.post_quantum = POST_QUANTUM.contains(&names.kex);
            security.cipher = names.client_cipher.as_ref().to_owned();
            security.host_key = names.key.as_str().to_owned();
            security.host_key_post_quantum = is_post_quantum_key(&names.key);
        });
    }

    pub fn login_key(&self, key: &Algorithm) {
        self.change(|security| {
            security.login_key = Some(key.as_str().to_owned());
            security.login_key_post_quantum = is_post_quantum_key(key);
        });
    }

    pub fn get(&self) -> Security {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::EcdsaCurve;

    #[test]
    fn post_quantum_first_and_nothing_that_worked_is_gone() {
        let offered = preferred(&[], false);
        let names: Vec<&str> = offered.kex.iter().map(AsRef::as_ref).collect();
        assert_eq!(names[0], "mlkem768x25519-sha256");
        assert_eq!(names[1], "sntrup761x25519-sha512");
        for old in ["curve25519-sha256", "diffie-hellman-group18-sha512", "ext-info-c"] {
            assert!(names.contains(&old), "{old}");
        }
        let strict = preferred(&[], true);
        assert!(!strict.kex.contains(&kex::CURVE25519));
        assert!(strict.kex.contains(&kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT));
    }

    #[test]
    fn a_known_server_is_asked_for_the_key_it_is_known_by() {
        assert_eq!(preferred(&[], false).key[0], Algorithm::MlDsa44Ed25519);
        let ecdsa = Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 };
        let keys = preferred(std::slice::from_ref(&ecdsa), false).key;
        assert_eq!(keys[..2], [ecdsa, Algorithm::MlDsa44Ed25519]);
        assert_eq!(keys.len(), Preferred::DEFAULT.key.len());
        let rsa = preferred(&[Algorithm::Rsa { hash: None }], false).key;
        assert!(rsa[..3].iter().all(|key| matches!(key, Algorithm::Rsa { .. })));
    }
}
