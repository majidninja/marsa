//! Open the session of a saved profile for the window. Runs on the async
//! runtime, never on the UI thread.

use std::time::Duration;

use wharfterm_core::transport::serial::{self, SerialOptions};
use wharfterm_core::transport::shell::{self, ShellOptions};
use wharfterm_core::transport::telnet::{self, TelnetOptions};
use wharfterm_core::{Session, Target, transport::tcp};

use crate::desktop_open::{self, Address, User};
use crate::saved::Ask;
use crate::ssh;

/// How long a TCP or Telnet connection may take to be accepted.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// The usual size of a character, in pixels.
const CELL: (u16, u16) = (8, 17);

/// Connect to `target` with a terminal of `size` (columns, rows), asking
/// the person through `ask` for whatever SSH needs. `profile` names the saved
/// profile, whose secrets are in the keychain; `None` for a quick connect.
/// `x11`: an SSH session forwards X11 to this machine's display.
/// An SSH profile's tunnels start on the same connection and come back
/// beside the session. The error is a message for the user.
pub async fn connect<A: Ask + Sync + ?Sized>(
    profile: Option<&str>,
    target: &Target,
    x11: bool,
    size: (u16, u16),
    ask: &A,
) -> Result<(Session, ssh::Tunnels), String> {
    let (cols, rows) = size;
    let result = match target {
        Target::Tcp { host, port, proxy } => {
            tcp::connect_via(proxy.as_ref(), host, *port, CONNECT_TIMEOUT).await
        }
        Target::Telnet { host, port, proxy } => {
            let options = TelnetOptions { cols, rows, ..TelnetOptions::default() };
            telnet::connect_via(proxy.as_ref(), host, *port, CONNECT_TIMEOUT, options).await
        }
        Target::Vnc { host, port, jump, proxy } => {
            let (jump, proxy) = (jump.as_deref(), proxy.as_ref());
            let address = Address { host, port: *port, jump, proxy };
            return desktop_open::vnc(profile, &address, ask).await;
        }
        Target::Rdp { host, port, user, domain, jump, proxy } => {
            let (jump, proxy) = (jump.as_deref(), proxy.as_ref());
            let address = Address { host, port: *port, jump, proxy };
            let user = User { name: user.as_deref(), domain: domain.as_deref() };
            // About what the terminal takes; the window asks for its own.
            let size = ((cols * CELL.0).max(800), (rows * CELL.1).max(600));
            return desktop_open::rdp(profile, &address, &user, size, ask).await;
        }
        Target::Serial { device, baud } => serial::open(&SerialOptions::new(device, *baud)).await,
        Target::Shell { program } => {
            let mut options = match program {
                Some(program) => ShellOptions::command(program, std::iter::empty::<String>()),
                None => ShellOptions::default(),
            };
            (options.cols, options.rows) = size;
            shell::spawn(options).await
        }
        Target::Ssh {
            host,
            port,
            user,
            tunnels,
            jump,
            proxy,
            key,
            post_quantum_only,
            mosh,
            ..
        } => {
            let keepalive = target.keepalive();
            let target = ssh::profile_target(host, *port, user.as_deref());
            let (jump, proxy, key) = (jump.clone(), proxy.clone(), key.clone());
            let route = &ssh::Route {
                jump,
                proxy,
                x11,
                key,
                default_keys: false,
                post_quantum_only: *post_quantum_only,
                mosh: *mosh,
            };
            // Through a kept connection even without tunnels: more can be
            // started from the tab later.
            return ssh::connect_with_tunnels(
                &target, route, profile, keepalive, size, ask, tunnels,
            )
            .await;
        }
    };
    result.map(|session| (session, ssh::Tunnels::default())).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use wharfterm_core::Event;

    #[tokio::test]
    async fn tcp_profile_connects_and_carries_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(b"hello").await.unwrap();
            let mut buf = [0; 2];
            stream.read_exact(&mut buf).await.unwrap();
            buf
        });

        let target = Target::Tcp { host: "127.0.0.1".into(), port, proxy: None };
        let (mut session, tunnels) =
            connect(None, &target, false, (80, 24), &NoQuestions).await.unwrap();
        assert!(tunnels.list.is_empty() && tunnels.connection.is_none());
        let mut seen = Vec::new();
        while seen.len() < 5 {
            match session.next_event().await {
                Some(Event::Data(data)) => seen.extend_from_slice(&data),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(seen, b"hello");
        assert!(session.send(&b"ok"[..]).await);
        assert_eq!(&server.await.unwrap(), b"ok");
    }

    #[tokio::test]
    async fn refusals_are_messages() {
        // Nothing listens on a port that was just freed.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let target = Target::Telnet { host: "127.0.0.1".into(), port, proxy: None };
        let error = |result: Result<_, String>| match result {
            Ok(_) => panic!("connected to a closed port"),
            Err(message) => message,
        };
        assert!(!error(connect(None, &target, false, (80, 24), &NoQuestions).await).is_empty());

        // SSH to a closed port: an error, whatever the person answers.
        let user = Some("ada".to_owned());
        let host = "127.0.0.1".into();
        let (tunnels, jump, proxy) = (Vec::new(), None, None);
        let key = None;
        let target = Target::Ssh {
            host,
            port,
            user,
            keepalive: None,
            tunnels,
            jump,
            proxy,
            key,
            post_quantum_only: false,
            mosh: false,
        };
        assert!(
            !error(connect(Some("s"), &target, false, (80, 24), &NoQuestions).await).is_empty()
        );

        // A listening server behind a proxy that is not there: the proxy is
        // used, so this fails.
        let live = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_port = live.local_addr().unwrap().port();
        let proxy = Some(format!("socks5://127.0.0.1:{port}").parse().unwrap());
        for target in [
            Target::Tcp { host: "127.0.0.1".into(), port: live_port, proxy: proxy.clone() },
            Target::Telnet { host: "127.0.0.1".into(), port: live_port, proxy },
        ] {
            assert!(!error(connect(None, &target, false, (80, 24), &NoQuestions).await).is_empty());
        }
    }

    /// A person who cancels every question.
    struct NoQuestions;

    impl Ask for NoQuestions {
        fn secret(&self, _prompt: &str) -> Option<String> {
            None
        }

        fn confirm(&self, _question: &str) -> bool {
            false
        }

        fn tell(&self, _message: &str) {}
    }
}
