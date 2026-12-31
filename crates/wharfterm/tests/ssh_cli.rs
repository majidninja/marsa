//! Runs the real `wharfterm ssh` binary against an in-process SSH server on
//! loopback, with a temporary home directory holding the configuration, the
//! key and `known_hosts`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, Msg, Session as ServerSession};
use russh::{Channel, ChannelId};
use tokio::net::TcpListener;
use wharfterm_core::known_hosts;

const USER: &str = "wharfterm";

/// A stand-in for sshd: one user, one authorized key. Its "shell" announces
/// the pty size and exits with status 7 when it is sent `exit`.
struct TestServer {
    authorized: PublicKey,
    size: (u32, u32),
    channels: Vec<Channel<Msg>>,
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if user == USER && key.public_key.key_data() == self.authorized.key_data() {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::Reject { proceed_with_methods: None, partial_success: false })
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.channels.push(channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(russh::Pty, u32)],
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        self.size = (col_width, row_height);
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        let banner = format!("ready {}x{}\r\n", self.size.0, self.size.1);
        session.data(channel, banner.into_bytes())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut ServerSession,
    ) -> Result<(), Self::Error> {
        if data.ends_with(b"exit\r") {
            session.exit_status_request(channel, 7)?;
            session.eof(channel)?;
            session.close(channel)?;
        }
        Ok(())
    }
}

/// Start the server. Returns its port and host key.
async fn start_server(authorized: PublicKey) -> (u16, PublicKey) {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let public = key.public_key().clone();
    let mut config = server::Config::default();
    config.keys = vec![key];
    config.auth_rejection_time = Duration::from_millis(10);
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let authorized = authorized.clone();
            let handler = TestServer { authorized, size: (0, 0), channels: Vec::new() };
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(running) = server::run_stream(config, stream, handler).await {
                    let _ = running.await;
                }
            });
        }
    });
    (port, public)
}

/// Run `wharfterm ssh <target>` with `home` as the home directory and `input`
/// on stdin, which is not a terminal: nobody can be asked anything.
async fn wharfterm_ssh(home: &Path, target: &str, input: &'static [u8]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wharfterm"));
    command.args(["ssh", target]);
    command.env("HOME", home).env("USERPROFILE", home).env_remove("SSH_AUTH_SOCK");
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // The child is waited for off the runtime thread, which serves it.
    let run = move || {
        let mut child = command.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    };
    tokio::task::spawn_blocking(run).await.unwrap()
}

#[tokio::test]
async fn logs_in_with_config_key_and_known_hosts() {
    let home: PathBuf =
        std::env::temp_dir().join(format!("wharfterm-ssh-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let ssh_dir = home.join(".ssh");
    std::fs::create_dir_all(&ssh_dir).unwrap();

    let client_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let (port, host_key) = start_server(client_key.public_key().clone()).await;
    let key_text = client_key.to_openssh(LineEnding::LF).unwrap();
    std::fs::write(ssh_dir.join("id_ed25519"), key_text.as_bytes()).unwrap();
    let config = format!("Host box\n  HostName 127.0.0.1\n  Port {port}\n  User {USER}\n");
    std::fs::write(ssh_dir.join("config"), config).unwrap();
    let known_hosts_file = ssh_dir.join("known_hosts");

    // The server's key is not known and nobody is there to accept it: refuse,
    // and do not record the key.
    let output = wharfterm_ssh(&home, "box", b"exit\r").await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("is not known"), "stderr: {stderr}");
    assert!(output.stdout.is_empty());
    assert!(!known_hosts_file.exists());

    // Once the key is known: alias, port and user from the configuration,
    // the default key file, and the remote exit status as ours.
    known_hosts::add(&known_hosts_file, "127.0.0.1", port, &host_key).unwrap();
    let output = wharfterm_ssh(&home, "box", b"exit\r").await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(7), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ready 80x24\r\n");

    // What is typed on the command line wins over the configuration.
    let output = wharfterm_ssh(&home, "someone-else@box", b"exit\r").await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("authentication failed for user someone-else"), "stderr: {stderr}");

    std::fs::remove_dir_all(&home).unwrap();
}
