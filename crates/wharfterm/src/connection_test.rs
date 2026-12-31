//! "Test connection" in the profile form: open the form's target once off
//! the UI thread (SSH logs in, asking about an unknown host key and a
//! password like a real session), report how it went, and close again.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use wharfterm_core::Target;

use crate::open;
use crate::saved::Ask;

/// A test under way or ended.
pub struct Probe {
    outcome: Arc<Mutex<Option<Result<String, String>>>>,
    task: AbortHandle,
}

impl Probe {
    /// Start testing `target` (the saved profile `profile`'s secrets are
    /// used for SSH) on `runtime`; `wake` is called when it ends.
    pub fn start<A: Ask + Send + Sync + 'static>(
        runtime: &Handle,
        profile: Option<String>,
        target: Target,
        ask: A,
        wake: impl Fn() + Send + 'static,
    ) -> Probe {
        let outcome = Arc::new(Mutex::new(None));
        let shared = outcome.clone();
        let task = runtime.spawn(async move {
            let result = test(profile.as_deref(), target, &ask).await;
            *shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            wake();
        });
        Probe { outcome, task: task.abort_handle() }
    }

    /// The result once it ended: what worked, or why it failed.
    pub fn outcome(&self) -> Option<Result<String, String>> {
        self.outcome.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for Probe {
    /// Closing the form stops a test still running.
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Open `target` once and close it again.
async fn test<A: Ask + Sync + ?Sized>(
    profile: Option<&str>,
    mut target: Target,
    ask: &A,
) -> Result<String, String> {
    // A test starts no tunnels.
    if let Target::Ssh { tunnels, .. } = &mut target {
        tunnels.clear();
    }
    let started = Instant::now();
    let (session, _tunnels) = open::connect(profile, &target, false, (80, 24), ask).await?;
    let took = started.elapsed().as_millis();
    session.close().await;
    Ok(success(&target, took))
}

/// What a test that worked says.
fn success(target: &Target, millis: u128) -> String {
    let done = match target {
        Target::Ssh { .. } => "Logged in",
        Target::Serial { .. } => "Opened the port",
        Target::Shell { .. } => "Started",
        Target::Rdp { .. } => "Logged in",
        Target::Tcp { .. } | Target::Telnet { .. } | Target::Vnc { .. } => "Connected",
    };
    format!("{done} ({millis} ms), then closed again.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use crate::dialogs::Asker;

    async fn wait(probe: &Probe) -> Result<String, String> {
        for _ in 0..500 {
            if let Some(outcome) = probe.outcome() {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the test did not end");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reports_a_working_and_a_refused_port() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept = tokio::spawn(async move { listener.accept().await.map(|_| ()) });
        let target = Target::Tcp { host: "127.0.0.1".into(), port, proxy: None };
        let (asker, _prompts) = Asker::new(|| {});
        let probe = Probe::start(&Handle::current(), None, target, asker.clone(), || {});
        let said = wait(&probe).await.unwrap();
        assert!(said.starts_with("Connected (") && said.ends_with("then closed again."), "{said}");
        accept.await.unwrap().unwrap();

        // Nothing listens on a port that was just freed.
        let freed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = freed.local_addr().unwrap().port();
        drop(freed);
        let target = Target::Telnet { host: "127.0.0.1".into(), port, proxy: None };
        let probe = Probe::start(&Handle::current(), None, target, asker, || {});
        let error = wait(&probe).await.unwrap_err();
        assert!(!error.is_empty());
    }

    #[test]
    fn says_what_worked() {
        let serial = Target::Serial { device: "/dev/ttyUSB0".into(), baud: 9600 };
        assert_eq!(success(&serial, 3), "Opened the port (3 ms), then closed again.");
        let ssh = Target::ssh("web", 22, None);
        assert!(success(&ssh, 40).starts_with("Logged in (40 ms)"));
    }
}
