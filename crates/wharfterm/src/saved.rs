//! Logging in with a password or passphrase that may already be saved: the
//! saved one is tried first, the person is asked only if that fails, and a
//! typed secret that worked can be saved for next time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use wharfterm_core::Error;
use wharfterm_core::secrets::{Secret, SecretKind, SecretStore};

use crate::console;

/// The questions put to the person at the keyboard.
pub trait Ask {
    /// A password or passphrase; `None` if nobody answers.
    fn secret(&self, prompt: &str) -> Option<String>;
    /// True only for a clear yes.
    fn confirm(&self, question: &str) -> bool;
    /// Something the person should know; no answer needed.
    fn tell(&self, message: &str);
}

/// Asks on the terminal.
pub struct Console;

impl Ask for Console {
    fn secret(&self, prompt: &str) -> Option<String> {
        console::read_secret(prompt)
    }

    fn confirm(&self, question: &str) -> bool {
        console::confirm(question)
    }

    fn tell(&self, message: &str) {
        eprintln!("wharfterm: {message}");
    }
}

/// Asks nobody, for tries no one watches (automatic reconnects): every
/// question gets no answer, and whether one came up is remembered.
#[derive(Debug, Default)]
pub struct Silent {
    asked: AtomicBool,
}

impl Silent {
    /// Whether a password, passphrase or yes/no question came up.
    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::Relaxed)
    }
}

impl Ask for Silent {
    fn secret(&self, _prompt: &str) -> Option<String> {
        self.asked.store(true, Ordering::Relaxed);
        None
    }

    fn confirm(&self, _question: &str) -> bool {
        self.asked.store(true, Ordering::Relaxed);
        false
    }

    fn tell(&self, _message: &str) {}
}

/// The saved secrets of one profile, or of one `user@host` typed on the
/// command line.
pub struct Saved {
    store: Arc<dyn SecretStore>,
    name: String,
}

impl Saved {
    pub fn new(store: Arc<dyn SecretStore>, name: impl Into<String>) -> Saved {
        Saved { store, name: name.into() }
    }

    // The store may block (D-Bus, an unlock dialog): keep it off the async threads.
    async fn get(&self, kind: SecretKind) -> Result<Option<Secret>, Error> {
        let (store, name) = (self.store.clone(), self.name.clone());
        let task = tokio::task::spawn_blocking(move || store.get(&name, kind));
        task.await.map_err(|e| Error::Secrets(e.to_string()))?
    }

    async fn set(&self, kind: SecretKind, secret: Secret) -> Result<(), Error> {
        let (store, name) = (self.store.clone(), self.name.clone());
        let task = tokio::task::spawn_blocking(move || store.set(&name, kind, secret));
        task.await.map_err(|e| Error::Secrets(e.to_string()))?
    }
}

/// Every kind of secret a profile can have.
const KINDS: [SecretKind; 2] = [SecretKind::Password, SecretKind::Passphrase];

/// File the secrets of the profile `from` under `to` (it was renamed), or
/// forget them (`to` is `None`: it was deleted). Blocking: the store may
/// talk to the system keychain.
pub fn move_secrets(store: &dyn SecretStore, from: &str, to: Option<&str>) -> Result<(), Error> {
    for kind in KINDS {
        if let Some(to) = to
            && let Some(secret) = store.get(from, kind)?
        {
            store.set(to, kind, secret)?;
        }
        store.delete(from, kind)?;
    }
    Ok(())
}

/// File a copy of the secrets of the profile `from` under `to` (it was
/// duplicated). Blocking, like [`move_secrets`].
pub fn copy_secrets(store: &dyn SecretStore, from: &str, to: &str) -> Result<(), Error> {
    for kind in KINDS {
        if let Some(secret) = store.get(from, kind)? {
            store.set(to, kind, secret)?;
        }
    }
    Ok(())
}

/// One secret to log in with.
#[derive(Clone, Copy)]
pub struct Question<'a> {
    pub kind: SecretKind,
    /// "password" or "passphrase", for messages.
    pub what: &'a str,
    pub prompt: &'a str,
    /// How many times the person may type it.
    pub tries: usize,
    /// Does this error mean "wrong secret" (as opposed to: give up)?
    pub wrong: fn(&Error) -> bool,
}

/// Call `attempt` with the saved secret, then with typed ones, until one is
/// accepted. `Ok(None)`: none was. An error that is not a wrong secret ends
/// the login at once.
///
/// A store that cannot be reached is the same as an empty one, except that
/// nothing is offered to be saved in it.
pub async fn login<T, F, Fut, A>(
    saved: &Saved,
    ask: &A,
    question: &Question<'_>,
    mut attempt: F,
) -> Result<Option<T>, Error>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<T, Error>>,
    A: Ask + ?Sized,
{
    let Question { kind, what, prompt, tries, wrong } = *question;
    let stored = saved.get(kind).await;
    let can_save = stored.is_ok();
    if let Ok(Some(secret)) = stored {
        match attempt(secret.expose().to_string()).await {
            Err(e) if wrong(&e) => ask.tell(&format!("the saved {what} was not accepted")),
            result => return result.map(Some),
        }
    }
    for _ in 0..tries {
        let typed = match ask.secret(prompt) {
            Some(typed) => typed,
            None => break,
        };
        match attempt(typed.clone()).await {
            Err(e) if wrong(&e) => ask.tell(&format!("the {what} was not accepted")),
            Err(e) => return Err(e),
            Ok(value) => {
                let offer = format!("Save this {what} in the system keychain (yes/no)? ");
                let save = can_save && ask.confirm(&offer);
                let outcome = if save { saved.set(kind, Secret::new(typed)).await } else { Ok(()) };
                if let Err(e) = outcome {
                    ask.tell(&format!("the {what} was not saved: {e}"));
                }
                return Ok(Some(value));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    use wharfterm_core::secrets::MemoryStore;

    use super::*;

    const PASSWORD: Question = Question {
        kind: SecretKind::Password,
        what: "password",
        prompt: "Password: ",
        tries: 3,
        wrong: |e| matches!(e, Error::Auth(_)),
    };

    /// A person who types the given answers in order and says `save`.
    struct Script {
        typed: RefCell<VecDeque<&'static str>>,
        save: bool,
        offers: Cell<usize>,
    }

    impl Script {
        fn new(typed: &[&'static str], save: bool) -> Script {
            let typed = RefCell::new(typed.iter().copied().collect());
            Script { typed, save, offers: Cell::new(0) }
        }

        fn left(&self) -> usize {
            self.typed.borrow().len()
        }
    }

    impl Ask for Script {
        fn secret(&self, _prompt: &str) -> Option<String> {
            self.typed.borrow_mut().pop_front().map(str::to_string)
        }

        fn confirm(&self, _question: &str) -> bool {
            self.offers.set(self.offers.get() + 1);
            self.save
        }

        fn tell(&self, _message: &str) {}
    }

    /// A store that cannot be reached.
    struct Broken;

    impl SecretStore for Broken {
        fn get(&self, _: &str, _: SecretKind) -> wharfterm_core::Result<Option<Secret>> {
            Err(Error::Secrets("no keychain".into()))
        }

        fn set(&self, _: &str, _: SecretKind, _: Secret) -> wharfterm_core::Result<()> {
            panic!("nothing may be saved in a store that cannot be read")
        }

        fn delete(&self, _: &str, _: SecretKind) -> wharfterm_core::Result<()> {
            Err(Error::Secrets("no keychain".into()))
        }
    }

    /// A server that lets `right` in and counts the attempts.
    async fn server(right: &str, tried: &Cell<usize>, secret: String) -> Result<u8, Error> {
        tried.set(tried.get() + 1);
        if secret == right { Ok(7) } else { Err(Error::Auth("ada".into())) }
    }

    fn stored(store: &MemoryStore, name: &str) -> Option<String> {
        let secret = store.get(name, SecretKind::Password).unwrap();
        secret.map(|secret| secret.expose().to_string())
    }

    #[tokio::test]
    async fn saved_secret_logs_in_without_a_question() {
        let store = Arc::new(MemoryStore::new());
        store.set("web-1", SecretKind::Password, Secret::new("right")).unwrap();
        let saved = Saved::new(store.clone(), "web-1");
        let (person, tried) = (Script::new(&["unused"], true), Cell::new(0));

        let result = login(&saved, &person, &PASSWORD, |s| server("right", &tried, s)).await;
        assert_eq!(result.unwrap(), Some(7));
        assert_eq!((tried.get(), person.left(), person.offers.get()), (1, 1, 0));
    }

    #[tokio::test]
    async fn typed_secret_is_saved_only_after_it_worked_and_only_on_yes() {
        for save in [true, false] {
            let store = Arc::new(MemoryStore::new());
            let saved = Saved::new(store.clone(), "web-1");
            let (person, tried) = (Script::new(&["wrong", "right"], save), Cell::new(0));

            let result = login(&saved, &person, &PASSWORD, |s| server("right", &tried, s)).await;
            assert_eq!(result.unwrap(), Some(7));
            assert_eq!((tried.get(), person.offers.get()), (2, 1));
            assert_eq!(stored(&store, "web-1").as_deref(), save.then_some("right"));
            assert_eq!(stored(&store, "web-2"), None);
        }
    }

    #[tokio::test]
    async fn rejected_saved_secret_falls_back_to_asking_and_is_replaced() {
        let store = Arc::new(MemoryStore::new());
        store.set("web-1", SecretKind::Password, Secret::new("old")).unwrap();
        let saved = Saved::new(store.clone(), "web-1");
        let (person, tried) = (Script::new(&["new"], true), Cell::new(0));

        let result = login(&saved, &person, &PASSWORD, |s| server("new", &tried, s)).await;
        assert_eq!(result.unwrap(), Some(7));
        assert_eq!(tried.get(), 2);
        assert_eq!(stored(&store, "web-1").as_deref(), Some("new"));
    }

    #[tokio::test]
    async fn gives_up_after_the_tries_or_when_nobody_answers() {
        let store = Arc::new(MemoryStore::new());
        let saved = Saved::new(store.clone(), "web-1");
        let (person, tried) = (Script::new(&["a", "b", "c", "right"], true), Cell::new(0));
        let result = login(&saved, &person, &PASSWORD, |s| server("right", &tried, s)).await;
        assert_eq!(result.unwrap(), None);
        assert_eq!((tried.get(), person.left(), person.offers.get()), (3, 1, 0));

        let (nobody, tried) = (Script::new(&[], true), Cell::new(0));
        let result = login(&saved, &nobody, &PASSWORD, |s| server("right", &tried, s)).await;
        assert_eq!(result.unwrap(), None);
        assert_eq!(tried.get(), 0);
        assert_eq!(stored(&store, "web-1"), None);
    }

    #[tokio::test]
    async fn other_errors_end_the_login_at_once() {
        let store = Arc::new(MemoryStore::new());
        store.set("web-1", SecretKind::Password, Secret::new("saved")).unwrap();
        let saved = Saved::new(store, "web-1");
        let person = Script::new(&["typed"], true);
        let down = |_: String| async { Err::<u8, _>(Error::Timeout("web-1".into())) };

        let result = login(&saved, &person, &PASSWORD, down).await;
        assert!(matches!(result, Err(Error::Timeout(_))), "{result:?}");
        assert_eq!(person.left(), 1);
    }

    #[test]
    fn silent_answers_nothing_and_remembers_being_asked() {
        let silent = Silent::default();
        silent.tell("saved");
        assert!(!silent.asked(), "a message is no question");
        assert_eq!(silent.secret("Password: "), None);
        assert!(silent.asked());
        let silent = Silent::default();
        assert!(!silent.confirm("Trust this host key?"));
        assert!(silent.asked());
    }

    #[test]
    fn secrets_follow_a_renamed_profile_and_go_with_a_deleted_one() {
        let store = MemoryStore::new();
        store.set("old", SecretKind::Password, Secret::new("pw")).unwrap();
        store.set("old", SecretKind::Passphrase, Secret::new("pp")).unwrap();
        store.set("other", SecretKind::Password, Secret::new("keep")).unwrap();

        move_secrets(&store, "old", Some("new")).unwrap();
        assert_eq!(stored(&store, "old"), None);
        assert_eq!(stored(&store, "new").as_deref(), Some("pw"));
        let passphrase = store.get("new", SecretKind::Passphrase).unwrap();
        assert_eq!(passphrase.map(|s| s.expose().to_string()).as_deref(), Some("pp"));

        move_secrets(&store, "new", None).unwrap();
        assert_eq!(stored(&store, "new"), None);
        assert!(store.get("new", SecretKind::Passphrase).unwrap().is_none());
        assert_eq!(stored(&store, "other").as_deref(), Some("keep"));
        // A profile without secrets is fine either way.
        move_secrets(&store, "none", Some("still-none")).unwrap();
        assert_eq!(stored(&store, "still-none"), None);
    }

    #[test]
    fn a_duplicated_profile_gets_a_copy_of_the_secrets() {
        let store = MemoryStore::new();
        store.set("web", SecretKind::Password, Secret::new("pw")).unwrap();
        copy_secrets(&store, "web", "web (copy)").unwrap();
        assert_eq!(stored(&store, "web").as_deref(), Some("pw"));
        assert_eq!(stored(&store, "web (copy)").as_deref(), Some("pw"));
        assert!(store.get("web (copy)", SecretKind::Passphrase).unwrap().is_none());
    }

    #[tokio::test]
    async fn unreachable_store_means_asking_and_no_offer_to_save() {
        let saved = Saved::new(Arc::new(Broken), "web-1");
        let (person, tried) = (Script::new(&["right"], true), Cell::new(0));

        let result = login(&saved, &person, &PASSWORD, |s| server("right", &tried, s)).await;
        assert_eq!(result.unwrap(), Some(7));
        assert_eq!((tried.get(), person.offers.get()), (1, 0));
    }
}
