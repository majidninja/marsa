//! The questions a connection asks while it logs in (password, passphrase,
//! an unknown host key), put to the person in the window instead of on the
//! console. The connection waits on the async runtime; the window shows one
//! question at a time and sends the answer back.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::saved::Ask;

/// One question or message for the window.
pub enum Prompt {
    /// A password or passphrase; `None` if the person cancels.
    Secret { text: String, reply: Sender<Option<String>> },
    /// A yes/no question; dropping `reply` is a no.
    Confirm { text: String, reply: Sender<bool> },
    /// Something to show; nobody waits for it.
    Tell { text: String },
}

/// The connection's side: an `Ask` that waits for the window's answer.
#[derive(Clone)]
pub struct Asker {
    prompts: Sender<Prompt>,
    /// Wakes the window up to show a new prompt.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Asker {
    /// An asker and the window's end, where its prompts arrive.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> (Asker, Receiver<Prompt>) {
        let (prompts, receiver) = mpsc::channel();
        (Asker { prompts, wake: Arc::new(wake) }, receiver)
    }

    fn send(&self, prompt: Prompt) -> bool {
        let sent = self.prompts.send(prompt).is_ok();
        (self.wake)();
        sent
    }
}

/// Wait for the answer to a question. The person may take minutes, so the
/// runtime is told to move its other work off this thread meanwhile. Needs
/// the multi-thread runtime.
fn wait<T>(answer: Receiver<T>) -> Option<T> {
    tokio::task::block_in_place(|| answer.recv().ok())
}

impl Ask for Asker {
    fn secret(&self, prompt: &str) -> Option<String> {
        let (reply, answer) = mpsc::channel();
        let text = prompt.trim_end().to_owned();
        if !self.send(Prompt::Secret { text, reply }) {
            return None;
        }
        wait(answer).flatten()
    }

    fn confirm(&self, question: &str) -> bool {
        let (reply, answer) = mpsc::channel();
        let text = question.trim_end().to_owned();
        self.send(Prompt::Confirm { text, reply }) && wait(answer).unwrap_or(false)
    }

    fn tell(&self, message: &str) {
        self.send(Prompt::Tell { text: message.to_owned() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window's part, on its own thread: answer every prompt.
    fn window(prompts: Receiver<Prompt>) -> std::thread::JoinHandle<Vec<String>> {
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            for prompt in prompts {
                match prompt {
                    Prompt::Secret { text, reply } => {
                        let _ = reply.send(Some(format!("typed for {text}")));
                        seen.push(text);
                    }
                    // A dialog closed without an answer.
                    Prompt::Confirm { text, reply } if text.contains("drop") => {
                        drop(reply);
                        seen.push(text);
                    }
                    Prompt::Confirm { text, reply } => {
                        let _ = reply.send(true);
                        seen.push(text);
                    }
                    Prompt::Tell { text } => seen.push(text),
                }
            }
            seen
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn answers_come_back_from_the_window() {
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = wakes.clone();
        let (asker, prompts) =
            Asker::new(move || _ = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let window = window(prompts);

        let task = tokio::spawn(async move {
            let secret = asker.secret("Password: ");
            let yes = asker.confirm("Trust (yes/no)? ");
            let dropped = asker.confirm("drop this");
            asker.tell("the saved password was not accepted");
            (secret, yes, dropped)
        });
        let (secret, yes, dropped) = task.await.unwrap();
        assert_eq!(secret.as_deref(), Some("typed for Password:"));
        assert!(yes);
        assert!(!dropped, "a dialog closed without an answer is a no");
        // The asker is gone with the task: the window's loop ends.
        let seen = window.join().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[1], "Trust (yes/no)?");
        assert_eq!(wakes.load(std::sync::atomic::Ordering::Relaxed), 4);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_window_means_no_answer() {
        let (asker, prompts) = Asker::new(|| {});
        drop(prompts);
        let answers = tokio::spawn(async move { (asker.secret("Password: "), asker.confirm("?")) });
        assert_eq!(answers.await.unwrap(), (None, false));
    }
}
