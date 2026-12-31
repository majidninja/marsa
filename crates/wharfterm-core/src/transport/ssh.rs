//! SSH: an interactive shell on a remote host, over `russh`.

pub mod hop;
mod security;

pub use security::Security;

use std::collections::HashMap;
use std::future::Future;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, AuthResult, Handle};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg};
use russh::keys::{PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, MethodKind, MethodSet};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use crate::known_hosts::{self, HostKeyStatus};
use crate::proxy::{self, Proxy};
use crate::scp;
use crate::session::Backend;
use crate::sftp::Sftp;
use crate::tunnel::{self, Forward, Spec, Traffic};
use crate::x11;
use crate::{CloseReason, Error, Event, Input, Result, Session};

/// How the user proves who they are. Passwords and passphrases are kept in
/// memory only; they are never logged or written to a profile.
#[derive(Clone)]
pub enum SshAuth {
    Password(String),
    /// A private key file (OpenSSH, PKCS#8 or legacy PEM format).
    KeyFile {
        path: PathBuf,
        passphrase: Option<String>,
    },
    /// Keys held by a running SSH agent. `socket` overrides the default: the
    /// `SSH_AUTH_SOCK` socket on Unix, the OpenSSH agent pipe on Windows.
    Agent {
        socket: Option<PathBuf>,
    },
    /// The SSH "none" method: no credential at all. Most servers refuse it
    /// (`Error::Auth`), which still proves the server is reachable and its
    /// host key known before a person is asked for a password.
    None,
}

// Written by hand so a secret can never end up in debug output.
impl std::fmt::Debug for SshAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SshAuth::Password(_) => f.write_str("Password(<hidden>)"),
            SshAuth::KeyFile { path, passphrase } => f
                .debug_struct("KeyFile")
                .field("path", path)
                .field("passphrase", &passphrase.as_ref().map(|_| "<hidden>"))
                .finish(),
            SshAuth::Agent { socket } => f.debug_struct("Agent").field("socket", socket).finish(),
            SshAuth::None => f.write_str("None"),
        }
    }
}

/// Where and how to connect.
#[derive(Clone)]
pub struct SshOptions {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
    /// Host keys the caller trusts for this server, for example one the user
    /// has just accepted for this connection only.
    pub trusted_host_keys: Vec<PublicKey>,
    /// A `known_hosts` file whose entries for this server are trusted too. A
    /// server presenting any other key is refused with `Error::HostKeyUnknown`
    /// or `Error::HostKeyChanged`: nothing is ever accepted silently.
    pub known_hosts: Option<PathBuf>,
    /// Terminal type announced to the server.
    pub term: String,
    pub cols: u16,
    pub rows: u16,
    pub connect_timeout: Duration,
    /// After this long without hearing from the server, ask it for a sign
    /// of life, which keeps idle connections open through NATs and
    /// firewalls. Unanswered asks never end the session (as OpenSSH without
    /// `ServerAliveCountMax`): a network that stalls for a while and comes
    /// back keeps it. `None`: never ask.
    pub keepalive: Option<Duration>,
    /// Connect only with a post-quantum key exchange: a server without one is
    /// refused with `Error::NotPostQuantum` before anything is sent to it.
    /// It covers this connection, not those of its `jump`s.
    pub post_quantum_only: bool,
    /// Reach the server through this one (OpenSSH's `ProxyJump`): log in
    /// there first, then run this connection over a `direct-tcpip` channel.
    /// A chain is a jump with a jump of its own (the first hop deepest).
    pub jump: Option<Box<SshOptions>>,
    /// Reach the server from one a session is on already, instead of a
    /// `jump` that would log in there again.
    pub via: Option<hop::Via>,
    /// Open the TCP connection through this proxy. Not used with a `jump`:
    /// set it on the first hop instead.
    pub proxy: Option<Proxy>,
    /// Forward X11 from the shell to this display (`ssh -X`). X11 channels
    /// are refused without it.
    pub x11: Option<x11::Forwarding>,
}

impl SshOptions {
    pub fn new(host: impl Into<String>, user: impl Into<String>) -> Self {
        SshOptions {
            host: host.into(),
            port: 22,
            user: user.into(),
            auth: SshAuth::Password(String::new()),
            trusted_host_keys: Vec::new(),
            known_hosts: None,
            term: "xterm-256color".into(),
            cols: 80,
            rows: 24,
            connect_timeout: Duration::from_secs(15),
            keepalive: None,
            post_quantum_only: false,
            jump: None,
            via: None,
            proxy: None,
            x11: None,
        }
    }
}

/// Ask for X11 forwarding on a session channel when `x11` is set.
async fn request_x11(
    channel: &russh::Channel<client::Msg>,
    x11: Option<&x11::Forwarding>,
) -> Result<()> {
    let Some(x11) = x11 else { return Ok(()) };
    let (protocol, screen) = (x11::MIT_MAGIC_COOKIE, x11.display.screen);
    channel.request_x11(false, false, protocol, x11.fake_hex(), screen).await.map_err(ssh_error)
}

impl std::fmt::Debug for SshOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshOptions")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("auth", &self.auth)
            .field("jump", &self.jump)
            .field("proxy", &self.proxy)
            .finish_non_exhaustive()
    }
}

/// Client-side callbacks: the only decision made here is the host key.
struct Client {
    host: String,
    port: u16,
    trusted: Vec<PublicKey>,
    /// Contents of the `known_hosts` file, read before connecting.
    known_hosts: String,
    /// Why the server's key was refused, to be returned by `connect`.
    refused: Arc<std::sync::Mutex<Option<Error>>>,
    remote_forwards: RemoteForwards,
    /// X11 channels are carried to this display; refused without one.
    x11: Option<x11::Forwarding>,
    /// The jump host this connection runs through, kept open as long as
    /// this connection is.
    _jump: Option<Handle<Client>>,
    /// Kept for the same reason: the session's server it runs through.
    _via: Option<hop::Via>,
    /// Why the connection ended, once it has: told to the person in place
    /// of a bare "the connection was lost".
    ended: Ended,
    /// What the connection is protected with, once agreed on.
    security: security::Shared,
}

/// Why a connection ended, filled in by [`Client`] when it does.
type Ended = Arc<std::sync::Mutex<Option<String>>>;

/// Words for why the connection ended: the server said goodbye (`Ok`,
/// with its message) or russh gave up on it (`Err`).
fn ended_text(reason: std::result::Result<&client::RemoteDisconnectInfo, &russh::Error>) -> String {
    match reason {
        Ok(info) if info.message.trim().is_empty() => {
            format!("the server closed the connection ({:?})", info.reason_code)
        }
        Ok(info) => format!("the server closed the connection: {}", info.message.trim()),
        Err(e) => format!("the connection was lost: {e}"),
    }
}

/// Remote forwards asked of the server: (address, port) it listens on to
/// the local `host:port` its connections are carried to. Channels for
/// anything else are refused.
type RemoteForwards = Arc<std::sync::Mutex<HashMap<(String, u32), (String, Traffic)>>>;

impl Client {
    /// `Ok` only for a key the user already trusts: one listed in
    /// `known_hosts`, or, for a server not listed there at all, one handed
    /// to us explicitly. A revoked key is refused even then, and so is a
    /// key other than the one `known_hosts` has for the server: what this
    /// computer knows is not overruled by what another one says.
    fn judge(&self, key: &PublicKey) -> Result<()> {
        let status = known_hosts::check(&self.known_hosts, &self.host, self.port, key);
        let explicit = self.trusted.iter().any(|trusted| trusted.key_data() == key.key_data());
        let fingerprint = key.fingerprint(Default::default()).to_string();
        match status {
            HostKeyStatus::Revoked { line } => Err(Error::HostKeyRevoked { fingerprint, line }),
            HostKeyStatus::Trusted => Ok(()),
            HostKeyStatus::Changed { line } => Err(Error::HostKeyChanged { fingerprint, line }),
            HostKeyStatus::Unknown if explicit => Ok(()),
            HostKeyStatus::Unknown => {
                Err(Error::HostKeyUnknown { fingerprint, key: Box::new(key.clone()) })
            }
        }
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> std::result::Result<(), Self::Error> {
        let (text, result) = match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => (ended_text(Ok(&info)), Ok(())),
            client::DisconnectReason::Error(e) => (ended_text(Err(&e)), Err(e)),
        };
        *self.ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
        result
    }

    /// After the first key exchange and each later one.
    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        self.security.agreed(names);
        Ok(())
    }

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let verdict = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => self.judge(key),
            // Host certificates need a trusted CA, which is not supported yet.
            PublicKeyOrCertificate::Certificate(_) => {
                Err(Error::Ssh("the server presented a host certificate (not supported)".into()))
            }
        };
        let accepted = verdict.is_ok();
        if let Err(reason) = verdict {
            *self.refused.lock().unwrap_or_else(|e| e.into_inner()) = Some(reason);
        }
        Ok(accepted)
    }

    /// A connection to a remote forward: carried to its local target, or
    /// refused (dropping `reply`) if nothing was asked for that port or the
    /// target cannot be reached.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        let key = (connected_address.to_owned(), connected_port);
        let target =
            self.remote_forwards.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
        let Some((target, traffic)) = target else { return Ok(()) };
        match tokio::net::TcpStream::connect(target).await {
            Ok(tcp) => {
                reply.accept().await;
                let stream = channel.into_stream();
                tokio::spawn(async move { traffic.carry(stream, tcp).await });
            }
            Err(_) => traffic.count_failed(),
        }
        Ok(())
    }

    /// X11 channels are carried to the forwarded display, or refused
    /// (dropping `reply`) when none was asked for: russh would accept them.
    async fn server_channel_open_x11(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        if let Some(x11) = self.x11.clone() {
            reply.accept().await;
            tokio::spawn(async move { x11.carry(channel.into_stream()).await });
        }
        Ok(())
    }
}

fn ssh_error(e: russh::Error) -> Error {
    Error::Ssh(e.to_string())
}

/// What is sent to the server once the key file, if any, has been read.
enum Credential {
    Password(String),
    Key(Arc<PrivateKey>),
    Agent(Option<PathBuf>),
    None,
}

/// Only RSA keys have a choice of signature hash. Asking the server which
/// ones it takes can wait up to a second, so other keys skip the question.
async fn rsa_hash(handle: &Handle<Client>, algorithm: Algorithm) -> Result<Option<HashAlg>> {
    if !algorithm.is_rsa() {
        return Ok(None);
    }
    Ok(handle.best_supported_rsa_hash().await.map_err(ssh_error)?.flatten())
}

fn agent_error(e: impl std::fmt::Display) -> Error {
    Error::Agent(e.to_string())
}

/// Offer each key the agent holds until the server accepts one.
async fn offer_agent_keys<S>(
    handle: &mut Handle<Client>,
    user: &str,
    mut agent: AgentClient<S>,
    security: &security::Shared,
) -> Result<bool>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let identities = agent.request_identities().await.map_err(agent_error)?;
    for identity in identities {
        // Certificates held by the agent are not offered yet.
        let key = match identity {
            AgentIdentity::PublicKey { key, .. } => key,
            _ => continue,
        };
        let algorithm = key.algorithm();
        let hash = rsa_hash(handle, algorithm.clone()).await?;
        let offer = handle.authenticate_publickey_with(user, key, hash, &mut agent).await;
        if offer.map_err(agent_error)?.success() {
            security.login_key(&algorithm);
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
async fn agent_auth(
    handle: &mut Handle<Client>,
    user: &str,
    socket: Option<PathBuf>,
    security: &security::Shared,
) -> Result<bool> {
    let socket = socket.or_else(|| std::env::var_os("SSH_AUTH_SOCK").map(PathBuf::from));
    let socket = socket.ok_or_else(|| agent_error("SSH_AUTH_SOCK is not set"))?;
    let agent = AgentClient::connect_uds(&socket).await.map_err(agent_error)?;
    offer_agent_keys(handle, user, agent, security).await
}

#[cfg(windows)]
async fn agent_auth(
    handle: &mut Handle<Client>,
    user: &str,
    socket: Option<PathBuf>,
    security: &security::Shared,
) -> Result<bool> {
    // The agent service that ships with Windows. Pageant is not tried yet.
    let pipe = socket.unwrap_or_else(|| PathBuf::from(r"\\.\pipe\openssh-ssh-agent"));
    let agent = AgentClient::connect_named_pipe(&pipe).await.map_err(agent_error)?;
    offer_agent_keys(handle, user, agent, security).await
}

#[cfg(not(any(unix, windows)))]
async fn agent_auth(
    _handle: &mut Handle<Client>,
    _user: &str,
    _socket: Option<PathBuf>,
    _security: &security::Shared,
) -> Result<bool> {
    Err(agent_error("SSH agents are not supported on this platform"))
}

/// What is wrong with who may read the private key file at `path`, if
/// anything: a line to warn with (OpenSSH refuses such a key; Wharfterm says
/// so and goes on). Unix only.
pub fn key_file_warning(path: &std::path::Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).ok()?.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Some(format!(
                "warning: the key file {} can be read by other users of this computer (mode \
                 {mode:o}); chmod 600 keeps it yours",
                path.display()
            ));
        }
    }
    let _ = path;
    None
}

/// Read a private key file, decrypting it with `passphrase` if it is encrypted.
pub fn load_key(path: &std::path::Path, passphrase: Option<&str>) -> Result<PrivateKey> {
    let shown = path.display().to_string();
    match russh::keys::load_secret_key(path, passphrase) {
        Ok(key) => Ok(key),
        Err(russh::keys::Error::KeyIsEncrypted) => Err(Error::KeyEncrypted { path: shown }),
        Err(e) => Err(Error::KeyFile { path: shown, reason: e.to_string() }),
    }
}

/// Connect, authenticate with a password or a key file, and start a shell in
/// a remote pseudo-terminal. The session ends with `CloseReason::Exit(status)`
/// when the remote shell reports one.
pub async fn connect(options: SshOptions) -> Result<Session> {
    let ended = Ended::default();
    let security = security::Shared::default();
    let handle = login(&options, &RemoteForwards::default(), &ended, &security).await?;
    shell_on(handle, ended, &options).await
}

/// Start the shell of `options` on a logged-in connection, which is the
/// session's from then on.
async fn shell_on(handle: Handle<Client>, ended: Ended, options: &SshOptions) -> Result<Session> {
    let channel = handle.channel_open_session().await.map_err(ssh_error)?;
    channel
        .request_pty(false, &options.term, options.cols.into(), options.rows.into(), 0, 0, &[])
        .await
        .map_err(ssh_error)?;
    request_x11(&channel, options.x11.as_ref()).await?;
    channel.request_shell(false).await.map_err(ssh_error)?;

    let (session, backend) = Session::channel();
    tokio::spawn(run(Arc::new(handle), ended, channel, backend));
    Ok(session)
}

/// Start SFTP on a logged-in connection, which lives as long as the [`Sftp`].
async fn sftp_on(handle: Handle<Client>) -> Result<Sftp> {
    let channel = handle.channel_open_session().await.map_err(ssh_error)?;
    channel.request_subsystem(true, "sftp").await.map_err(ssh_error)?;
    Sftp::over(channel.into_stream()).await.map(|sftp| sftp.keeping(Box::new(handle)))
}

/// A connection to a server whose host key was checked, where nobody is
/// logged in yet. One way of logging in after the other is tried on it with
/// [`Pending::log_in`], like OpenSSH does: a refused key or password costs an
/// exchange of two packets, not a connection of its own.
pub struct Pending {
    handle: Handle<Client>,
    /// With the `auth` that was accepted, once one was.
    options: SshOptions,
    remote_forwards: RemoteForwards,
    ended: Ended,
    security: security::Shared,
    /// The ways of logging in the server named in its last refusal.
    methods: Option<MethodSet>,
    /// How many ways were refused here, the "none" method not counted.
    refused: u32,
    opened: std::time::Instant,
}

/// Open the connection of `options` and check the host key, without logging
/// in: `options.auth` is not looked at.
pub async fn reach(options: SshOptions) -> Result<Pending> {
    let remote_forwards = RemoteForwards::default();
    let (ended, security) = (Ended::default(), security::Shared::default());
    let handle = reach_server(&options, &remote_forwards, &ended, &security).await?;
    let opened = std::time::Instant::now();
    Ok(Pending {
        handle,
        options,
        remote_forwards,
        ended,
        security,
        methods: None,
        refused: 0,
        opened,
    })
}

impl Pending {
    /// Log in with `auth`. [`Error::Auth`]: the server refused it, and
    /// another way may be tried. A key file that cannot be read fails before
    /// anything is sent.
    pub async fn log_in(&mut self, auth: SshAuth) -> Result<()> {
        let credential = read_credential(auth.clone()).await?;
        let counted = !matches!(auth, SshAuth::None);
        let user = self.options.user.clone();
        match authenticate(&mut self.handle, &user, credential, &self.security).await? {
            Answer::Accepted => {
                self.options.auth = auth;
                Ok(())
            }
            Answer::Refused(methods) => {
                self.refused += u32::from(counted);
                self.methods = methods.or(self.methods.take());
                Err(Error::Auth(user))
            }
        }
    }

    /// Whether the server takes keys at all, as far as it said: false only
    /// when its last refusal named the ways to go on and keys were not one.
    pub fn takes_keys(&self) -> bool {
        match &self.methods {
            Some(methods) if !methods.is_empty() => methods.contains(&MethodKind::PublicKey),
            _ => true,
        }
    }

    /// Whether the connection has ended, from either side.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Whether a server may have ended the connection for what happened on
    /// it, not for what is asked now: it allows only so many refused tries
    /// and so much time to log in. An error on such a connection says
    /// nothing about the same try on a new one.
    pub fn is_worn(&self) -> bool {
        self.refused > 0 || self.opened.elapsed() > Duration::from_secs(10)
    }

    /// The options of the connection; after a login, with the `auth` that
    /// was accepted.
    pub fn options(&self) -> &SshOptions {
        &self.options
    }

    /// After a login: the shell, in a remote pseudo-terminal, like
    /// [`connect`].
    pub async fn shell(self) -> Result<Session> {
        shell_on(self.handle, self.ended, &self.options).await
    }

    /// After a login: SFTP instead of a shell, like [`sftp`].
    pub async fn sftp(self) -> Result<Sftp> {
        sftp_on(self.handle).await
    }

    /// After a login: the connection without a channel yet, like [`open`].
    pub async fn connection(self) -> Result<Connection> {
        let Pending { handle, options, remote_forwards, ended, security, .. } = self;
        Ok(connection_on(handle, options, remote_forwards, ended, security).await)
    }
}

/// Why the connection under a channel that just ended went away. The
/// session task may tell its handler a moment after the channel closes.
async fn lost(ended: &Ended) -> String {
    for _ in 0..20 {
        if let Some(text) = ended.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    "the connection was lost".into()
}

/// `host:port` as the socket functions read it (`[v6]:port`).
fn socket_text(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

/// A forward started by [`Connection::start`].
pub enum Running {
    /// Listening here (local or dynamic forwarding).
    Listener(Forward),
    /// The server listens on this address and port (remote forwarding).
    Remote { address: String, port: u16, traffic: Traffic },
}

impl Running {
    /// What it has carried so far.
    pub fn traffic(&self) -> Traffic {
        match self {
            Running::Listener(forward) => forward.traffic(),
            Running::Remote { traffic, .. } => traffic.clone(),
        }
    }
}

/// Connect and authenticate like [`connect`], then start the `sftp`
/// subsystem instead of a shell. The connection lives as long as the
/// returned [`Sftp`].
pub async fn sftp(options: SshOptions) -> Result<Sftp> {
    let (ended, security) = (Ended::default(), security::Shared::default());
    let handle = login(&options, &RemoteForwards::default(), &ended, &security).await?;
    sftp_on(handle).await
}

/// A logged-in SSH connection to run file copies on.
pub struct Connection {
    handle: Arc<Handle<Client>>,
    remote_forwards: RemoteForwards,
    x11: Option<x11::Forwarding>,
    ended: Ended,
    security: security::Shared,
    /// The server's addresses by its name; empty when it is reached through
    /// another one.
    addresses: Vec<IpAddr>,
}

/// Connect and authenticate like [`connect`], without opening a channel yet.
pub async fn open(options: SshOptions) -> Result<Connection> {
    let remote_forwards = RemoteForwards::default();
    let (ended, security) = (Ended::default(), security::Shared::default());
    let handle = login(&options, &remote_forwards, &ended, &security).await?;
    Ok(connection_on(handle, options, remote_forwards, ended, security).await)
}

/// A logged-in connection as a [`Connection`].
async fn connection_on(
    handle: Handle<Client>,
    options: SshOptions,
    remote_forwards: RemoteForwards,
    ended: Ended,
    security: security::Shared,
) -> Connection {
    let mut addresses = Vec::new();
    if options.jump.is_none() && options.via.is_none() && options.proxy.is_none() {
        let found = tokio::net::lookup_host((options.host.as_str(), options.port)).await;
        addresses.extend(found.into_iter().flatten().map(|address| address.ip()));
    }
    let handle = Arc::new(handle);
    Connection { handle, remote_forwards, x11: options.x11, ended, security, addresses }
}

impl Connection {
    /// What the connection is protected with.
    pub fn security(&self) -> Security {
        self.security.get()
    }

    /// The server's addresses as seen from here, the likeliest first; empty
    /// when it is reached through another server or a proxy.
    pub fn addresses(&self) -> &[IpAddr] {
        &self.addresses
    }

    /// Whether the connection has ended, from either side.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Wait until the connection has ended; why, as a message.
    pub async fn closed(&self) -> String {
        while !self.is_closed() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        lost(&self.ended).await
    }

    /// A future that closes the connection, with everything still running
    /// on it. It stands on its own, so it can outlive this `Connection`.
    pub fn closer(&self) -> impl Future<Output = ()> + Send + 'static {
        let handle = self.handle.clone();
        async move {
            let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        }
    }

    /// An interactive shell on this connection, like [`connect`]'s. When
    /// the shell ends the connection is closed, forwards included.
    pub async fn shell(&self, term: &str, (cols, rows): (u16, u16)) -> Result<Session> {
        let channel = self.handle.channel_open_session().await.map_err(ssh_error)?;
        let pty = channel.request_pty(false, term, cols.into(), rows.into(), 0, 0, &[]);
        pty.await.map_err(ssh_error)?;
        request_x11(&channel, self.x11.as_ref()).await?;
        channel.request_shell(false).await.map_err(ssh_error)?;
        let (session, backend) = Session::channel();
        tokio::spawn(run(self.handle.clone(), self.ended.clone(), channel, backend));
        Ok(session)
    }

    /// SFTP on this connection: no second login. The session keeps the
    /// connection alive as long as it lives.
    pub async fn sftp(&self) -> Result<Sftp> {
        let channel = self.handle.channel_open_session().await.map_err(ssh_error)?;
        channel.request_subsystem(true, "sftp").await.map_err(ssh_error)?;
        let sftp = Sftp::over(channel.into_stream()).await?;
        Ok(sftp.keeping(Box::new(self.handle.clone())))
    }

    /// Run `command` on the server, without a terminal, and return what it
    /// prints (at most 64 KiB of it; errors not included).
    pub async fn output(&self, command: &str) -> Result<String> {
        const MOST: usize = 64 * 1024;
        let mut channel = self.handle.channel_open_session().await.map_err(ssh_error)?;
        channel.exec(true, command).await.map_err(ssh_error)?;
        let mut bytes = Vec::new();
        while bytes.len() < MOST {
            match channel.wait().await {
                Some(ChannelMsg::Data { data }) => bytes.extend_from_slice(&data),
                // The channel stays open then: its end would never come.
                Some(ChannelMsg::Failure) => {
                    return Err(Error::Ssh("the server runs no commands".into()));
                }
                Some(ChannelMsg::Eof | ChannelMsg::Close) | None => break,
                Some(_) => {}
            }
        }
        bytes.truncate(MOST);
        let _ = channel.close().await;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Start the forward `spec` asks for.
    pub async fn start(&self, spec: &Spec) -> Result<Running> {
        match spec {
            Spec::Local { bind, port, host, host_port } => {
                let bind = socket_text(bind, *port);
                Ok(Running::Listener(self.forward_local(&bind, host, *host_port).await?))
            }
            Spec::Dynamic { bind, port } => {
                Ok(Running::Listener(self.forward_dynamic(&socket_text(bind, *port)).await?))
            }
            Spec::Remote { bind, port, host, host_port } => {
                let target = socket_text(host, *host_port);
                let (port, traffic) = self.forward_remote(bind, *port, &target).await?;
                Ok(Running::Remote { address: bind.clone(), port, traffic })
            }
        }
    }

    /// Remote forwarding (`ssh -R`): ask the server to listen on
    /// `address`:`port` (0: a port it picks) and carry its connections to
    /// local `target` (`host:port`). Returns the port listened on and the
    /// counts of what it carries.
    pub async fn forward_remote(
        &self,
        address: &str,
        port: u16,
        target: &str,
    ) -> Result<(u16, Traffic)> {
        let asked = self.handle.tcpip_forward(address, u32::from(port)).await;
        let picked = asked.map_err(|e| Error::Ssh(format!("remote forward refused: {e}")))?;
        let bound = if port == 0 { picked } else { u32::from(port) };
        let key = (address.to_owned(), bound);
        let traffic = Traffic::default();
        let entry = (target.to_owned(), traffic.clone());
        self.remote_forwards.lock().unwrap_or_else(|e| e.into_inner()).insert(key, entry);
        Ok((u16::try_from(bound).unwrap_or(port), traffic))
    }

    /// Stop a remote forward asked with [`Connection::forward_remote`].
    pub async fn cancel_remote(&self, address: &str, port: u16) -> Result<()> {
        let key = (address.to_owned(), u32::from(port));
        self.remote_forwards.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
        self.handle.cancel_tcpip_forward(address, u32::from(port)).await.map_err(ssh_error)
    }

    /// Local forwarding (`ssh -L`): listen on `bind` (`host:port`) and
    /// carry each connection to `host`:`port` as seen from the server.
    /// Runs while the returned [`Forward`] and the connection live.
    pub async fn forward_local(&self, bind: &str, host: &str, port: u16) -> Result<Forward> {
        let (handle, host) = (self.handle.clone(), host.to_owned());
        tunnel::listen(bind, move |tcp, peer| {
            let (handle, host) = (handle.clone(), host.clone());
            async move { Ok((tcp, direct_tcpip(&handle, host, port, peer).await?)) }
        })
        .await
    }

    /// A connection to `host`:`port` as seen from the server, without a
    /// port on this machine. It ends with this [`Connection`].
    pub async fn reach(&self, host: &str, port: u16) -> Result<Box<dyn crate::desktop::Wire>> {
        let peer = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        Ok(Box::new(direct_tcpip(&self.handle, host.to_owned(), port, peer).await?))
    }

    /// Dynamic forwarding (`ssh -D`): a SOCKS5 proxy on `bind` whose
    /// connections are opened from the server.
    pub async fn forward_dynamic(&self, bind: &str) -> Result<Forward> {
        let handle = self.handle.clone();
        tunnel::listen(bind, move |mut tcp, peer| {
            let handle = handle.clone();
            async move {
                let (host, port) = tunnel::socks_request(&mut tcp).await?;
                match direct_tcpip(&handle, host, port, peer).await {
                    Ok(far) => {
                        tunnel::socks_reply(&mut tcp, tunnel::SOCKS_OK).await?;
                        Ok((tcp, far))
                    }
                    Err(e) => {
                        tunnel::socks_reply(&mut tcp, tunnel::SOCKS_FAILED).await?;
                        Err(e)
                    }
                }
            }
        })
        .await
    }

    /// Copy local file `local` to `remote` with SCP (`scp -t`): `remote` is
    /// a file path, or a directory the file goes into under its own name.
    /// `progress` gets (bytes sent, size).
    pub async fn scp_upload(
        &self,
        local: &Path,
        remote: &str,
        progress: impl FnMut(u64, u64),
    ) -> Result<()> {
        scp_upload(&self.handle, local, remote, progress).await
    }

    /// Copy remote file `remote` to `local` with SCP (`scp -f`): into
    /// `local` if it is a directory, else as `local`. Returns the local path
    /// written; a partial file is removed on failure.
    pub async fn scp_download(
        &self,
        remote: &str,
        local: &Path,
        progress: impl FnMut(u64, u64),
    ) -> Result<PathBuf> {
        scp_download(&self.handle, remote, local, progress).await
    }
}

async fn scp_upload(
    handle: &Handle<Client>,
    local: &Path,
    remote: &str,
    progress: impl FnMut(u64, u64),
) -> Result<()> {
    let mut file = tokio::fs::File::open(local).await?;
    let meta = file.metadata().await?;
    let name = local.file_name().and_then(|name| name.to_str());
    let (true, Some(name)) = (meta.is_file(), name) else {
        return Err(Error::Scp(format!("{} is not a file", local.display())));
    };
    let header = scp::FileHeader { mode: file_mode(&meta), size: meta.len(), name: name.into() };
    let mut stream = exec(handle, &format!("scp -t {}", shell_quote(remote))).await?;
    scp::upload(&mut stream, &header, &mut file, progress).await?;
    stream.shutdown().await?;
    Ok(())
}

async fn scp_download(
    handle: &Handle<Client>,
    remote: &str,
    local: &Path,
    progress: impl FnMut(u64, u64),
) -> Result<PathBuf> {
    let target = match tokio::fs::metadata(local).await {
        Ok(meta) if meta.is_dir() => {
            let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            if name.is_empty() || name == "." || name == ".." {
                return Err(Error::Scp(format!("{remote} has no file name")));
            }
            local.join(name)
        }
        _ => local.to_path_buf(),
    };
    let mut stream = exec(handle, &format!("scp -f {}", shell_quote(remote))).await?;
    // Into a file beside the target that takes its place once it is whole:
    // a download that fails leaves the file that was there as it was.
    let mut part = target.clone().into_os_string();
    part.push(format!(".part-{}", std::process::id()));
    let part = std::path::PathBuf::from(part);
    let _ = tokio::fs::remove_file(&part).await;
    let mut file = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&part).await?;
    let result = scp::download(&mut stream, &mut file, progress).await;
    let result = match result {
        Ok(_) => file.sync_all().await.map_err(Error::from),
        Err(e) => Err(e),
    };
    drop(file);
    let result = match result {
        Ok(()) => tokio::fs::rename(&part, &target).await.map_err(Error::from),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => Ok(target),
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e)
        }
    }
}

/// A `direct-tcpip` channel to `host`:`port` as seen from the server, for
/// a connection that came from `peer`.
async fn direct_tcpip(
    handle: &Handle<Client>,
    host: String,
    port: u16,
    peer: std::net::SocketAddr,
) -> Result<russh::ChannelStream<client::Msg>> {
    let (from, from_port) = (peer.ip().to_string(), u32::from(peer.port()));
    let channel = handle.channel_open_direct_tcpip(host, u32::from(port), from, from_port).await;
    Ok(channel.map_err(ssh_error)?.into_stream())
}

/// Run `command` on a new session channel; its input and output as a stream.
async fn exec(handle: &Handle<Client>, command: &str) -> Result<russh::ChannelStream<client::Msg>> {
    let channel = handle.channel_open_session().await.map_err(ssh_error)?;
    channel.exec(true, command).await.map_err(ssh_error)?;
    Ok(channel.into_stream())
}

/// `text` as one word for a POSIX shell.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The permission bits to announce for an uploaded file.
#[cfg(unix)]
fn file_mode(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o7777
}

/// The permission bits to announce for an uploaded file.
#[cfg(not(unix))]
fn file_mode(meta: &std::fs::Metadata) -> u32 {
    if meta.permissions().readonly() { 0o444 } else { 0o644 }
}

/// Open the connection, check the host key and authenticate.
/// Log in to the jump host of `options`, if it has one, and open the
/// channel to `options`' server through it.
fn through_jump(options: &SshOptions) -> Boxed<'_, Result<Option<Hop>>> {
    Box::pin(async move {
        let Some(jump) = options.jump.as_deref() else { return Ok(None) };
        let (ended, security) = (Ended::default(), security::Shared::default());
        let handle = login(jump, &RemoteForwards::default(), &ended, &security).await?;
        let to = options.host.as_str();
        let opening = handle.channel_open_direct_tcpip(to, options.port.into(), "127.0.0.1", 0);
        let channel = opening.await.map_err(|e| {
            Error::Ssh(format!("{}:{} via {}: {e}", options.host, options.port, jump.host))
        })?;
        Ok(Some((handle, channel.into_stream())))
    })
}

/// A boxed future: `through_jump` and `login` call each other.
type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The logged-in jump host and the channel through it to the next server.
type Hop = (Handle<Client>, russh::ChannelStream<client::Msg>);

async fn login(
    options: &SshOptions,
    remote_forwards: &RemoteForwards,
    ended: &Ended,
    security: &security::Shared,
) -> Result<Handle<Client>> {
    // The key is read before any network traffic, so a bad file or passphrase
    // fails fast.
    let credential = read_credential(options.auth.clone()).await?;
    let mut handle = reach_server(options, remote_forwards, ended, security).await?;
    match authenticate(&mut handle, &options.user, credential, security).await? {
        Answer::Accepted => Ok(handle),
        Answer::Refused(_) => Err(Error::Auth(options.user.clone())),
    }
}

/// Make ready what `auth` is sent as: a key file is read (and decrypted) off
/// the async threads, as that is file I/O and a deliberately slow KDF.
async fn read_credential(auth: SshAuth) -> Result<Credential> {
    Ok(match auth {
        SshAuth::Password(password) => Credential::Password(password),
        SshAuth::KeyFile { path, passphrase } => {
            let loading = move || load_key(&path, passphrase.as_deref());
            let loaded = tokio::task::spawn_blocking(loading).await;
            Credential::Key(Arc::new(loaded.map_err(|e| Error::Ssh(e.to_string()))??))
        }
        SshAuth::Agent { socket } => Credential::Agent(socket),
        SshAuth::None => Credential::None,
    })
}

/// What the server said to one way of logging in.
enum Answer {
    Accepted,
    /// Not this way. With the ways it would go on with, if it named any.
    Refused(Option<MethodSet>),
}

/// Offer `credential` on a connection that is not logged in yet. It can be
/// called again with another one after a refusal.
async fn authenticate(
    handle: &mut Handle<Client>,
    user: &str,
    credential: Credential,
    security: &security::Shared,
) -> Result<Answer> {
    let result = match credential {
        Credential::Password(password) => handle.authenticate_password(user, password).await,
        Credential::Key(key) => {
            let algorithm = key.algorithm();
            let hash = rsa_hash(handle, algorithm.clone()).await?;
            security.login_key(&algorithm);
            let key = PrivateKeyWithHashAlg::new(key, hash);
            handle.authenticate_publickey(user, key).await
        }
        Credential::Agent(socket) => {
            return Ok(match agent_auth(handle, user, socket, security).await? {
                true => Answer::Accepted,
                false => Answer::Refused(None),
            });
        }
        Credential::None => handle.authenticate_none(user).await,
    };
    Ok(match result.map_err(ssh_error)? {
        AuthResult::Success => Answer::Accepted,
        AuthResult::Failure { remaining_methods, .. } => Answer::Refused(Some(remaining_methods)),
    })
}

/// Open the connection and check the host key, without logging in.
async fn reach_server(
    options: &SshOptions,
    remote_forwards: &RemoteForwards,
    ended: &Ended,
    security: &security::Shared,
) -> Result<Handle<Client>> {
    let known_hosts = match options.known_hosts.clone() {
        None => String::new(),
        Some(path) => {
            let reading = tokio::task::spawn_blocking(move || known_hosts::read(&path));
            reading.await.map_err(|e| Error::Ssh(e.to_string()))??
        }
    };

    let (jump, stream) = match &options.via {
        Some(via) => {
            let opening = via.carry(&options.host, options.port);
            (None, Some(opening.await?))
        }
        None => through_jump(options).await?.unzip(),
    };
    let refused = Arc::new(std::sync::Mutex::new(None));
    let mut known_types = known_hosts::known_types(&known_hosts, &options.host, options.port);
    known_types.extend(options.trusted_host_keys.iter().map(PublicKey::algorithm));
    let handler = Client {
        host: options.host.clone(),
        port: options.port,
        trusted: options.trusted_host_keys.clone(),
        known_hosts,
        refused: refused.clone(),
        remote_forwards: remote_forwards.clone(),
        x11: options.x11.clone(),
        _jump: jump,
        _via: options.via.clone(),
        ended: ended.clone(),
        security: security.clone(),
    };
    let mut config = client::Config::default();
    config.keepalive_interval = options.keepalive;
    // Never give up on unanswered keep-alives: the owner wants sessions
    // that do not drop (2026-12-15).
    config.keepalive_max = 0;
    config.preferred = security::preferred(&known_types, options.post_quantum_only);
    let config = Arc::new(config);
    let address = (options.host.as_str(), options.port);

    let connecting: Pin<Box<dyn Future<Output = _> + Send>> = match (stream, &options.proxy) {
        (Some(stream), _) => Box::pin(client::connect_stream(config, stream, handler)),
        (None, Some(proxy)) => {
            let timeout = options.connect_timeout;
            let tcp = proxy::connect(proxy, &options.host, options.port, timeout).await?;
            Box::pin(client::connect_stream(config, tcp, handler))
        }
        (None, None) => Box::pin(client::connect(config, address, handler)),
    };
    match tokio::time::timeout(options.connect_timeout, connecting).await {
        Err(_) => Err(Error::Timeout(format!("{}:{}", options.host, options.port))),
        Ok(Err(e)) => {
            let refused = refused.lock().unwrap_or_else(|e| e.into_inner()).take();
            Err(refused.unwrap_or_else(|| match e {
                russh::Error::NoCommonAlgo { kind: russh::AlgorithmKind::Kex, .. }
                    if options.post_quantum_only =>
                {
                    Error::NotPostQuantum
                }
                e => ssh_error(e),
            }))
        }
        Ok(Ok(handle)) => Ok(handle),
    }
}

async fn run(
    handle: Arc<Handle<Client>>,
    ended: Ended,
    mut channel: russh::Channel<client::Msg>,
    backend: Backend,
) {
    let Backend { mut input, events } = backend;
    let mut exit_status = None;
    let reason = loop {
        tokio::select! {
            message = channel.wait() => match message {
                Some(ChannelMsg::Data { data }) => {
                    if events.send(Event::Data(data.to_vec())).await.is_err() {
                        break None; // UI dropped the session
                    }
                }
                // A terminal shows stderr in the same stream as stdout.
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    if events.send(Event::Data(data.to_vec())).await.is_err() {
                        break None;
                    }
                }
                Some(ChannelMsg::ExitStatus { exit_status: status }) => exit_status = Some(status),
                Some(ChannelMsg::Close) => {
                    break Some(exit_status.map_or(CloseReason::Normal, CloseReason::Exit));
                }
                // The connection ended without the channel being closed:
                // the server or the network went away (or stopped answering
                // keep-alives).
                None => break Some(match exit_status {
                    Some(status) => CloseReason::Exit(status),
                    None => CloseReason::Error(lost(&ended).await),
                }),
                Some(_) => {}
            },
            message = input.recv() => {
                let sent = match message {
                    Some(Input::Data(data)) => channel.data(&data[..]).await,
                    Some(Input::Resize { cols, rows }) => {
                        channel.window_change(cols.into(), rows.into(), 0, 0).await
                    }
                    Some(Input::Eof) => channel.eof().await,
                    Some(Input::Break) => Ok(()),
                    Some(Input::Close) | None => break Some(CloseReason::Normal),
                };
                if let Err(e) = sent {
                    break Some(CloseReason::Error(e.to_string()));
                }
            }
        }
    };
    let _ = channel.close().await;
    let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    if let Some(reason) = reason {
        let _ = events.send(Event::Closed(reason)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::Algorithm;
    use russh::keys::ssh_key::LineEnding;
    use russh::server::{self, Auth, Msg, Session as ServerSession};
    use russh::{Channel, ChannelId};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::net::TcpListener;

    const USER: &str = "wharfterm";
    const PASSWORD: &str = "not-a-real-password";
    const PASSPHRASE: &str = "not-a-real-passphrase";
    const TIMEOUT: Duration = Duration::from_secs(30);

    /// A stand-in for sshd. Its "shell" announces the pty size, echoes input
    /// with a prefix, reports resizes, and exits with status 7 on `exit`.
    #[derive(Default)]
    struct TestServer {
        /// The one client key accepted for `USER`, if any.
        authorized: Option<PublicKey>,
        size: (u32, u32),
        channels: Vec<Channel<Msg>>,
        /// Channels running SFTP or SCP: their data is not the shell's.
        sftp: Vec<ChannelId>,
        /// What `scp -t` stores and `scp -f` sends.
        scp_files: crate::scp::test_remote::Files,
    }

    impl TestServer {
        fn take(&mut self, index: usize) -> russh::ChannelStream<Msg> {
            self.channels.remove(index).into_stream()
        }
    }

    const REJECT: Auth = Auth::Reject { proceed_with_methods: None, partial_success: false };

    impl server::Handler for TestServer {
        type Error = russh::Error;

        async fn auth_publickey(
            &mut self,
            user: &str,
            key: server::VerifiedPublicKey<'_>,
        ) -> std::result::Result<Auth, Self::Error> {
            let authorized = self.authorized.as_ref().map(|key| key.key_data());
            if user == USER && authorized == Some(key.public_key.key_data()) {
                Ok(Auth::Accept)
            } else {
                Ok(REJECT)
            }
        }

        async fn auth_password(
            &mut self,
            user: &str,
            password: &str,
        ) -> std::result::Result<Auth, Self::Error> {
            if user == USER && password == PASSWORD { Ok(Auth::Accept) } else { Ok(REJECT) }
        }

        async fn channel_open_session(
            &mut self,
            channel: Channel<Msg>,
            reply: server::ChannelOpenHandle,
            _session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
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
        ) -> std::result::Result<(), Self::Error> {
            self.size = (col_width, row_height);
            session.channel_success(channel)?;
            Ok(())
        }

        async fn shell_request(
            &mut self,
            channel: ChannelId,
            session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            session.channel_success(channel)?;
            let banner = format!("ready {}x{}\r\n", self.size.0, self.size.1);
            session.data(channel, banner.into_bytes())?;
            Ok(())
        }

        /// Opens an X11 channel back at once, as an X client presenting the
        /// cookie it was given, sending `hi` after its setup packet.
        async fn x11_request(
            &mut self,
            channel: ChannelId,
            _single_connection: bool,
            protocol: &str,
            cookie: &str,
            _screen: u32,
            session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            session.channel_success(channel)?;
            let cookie: Vec<u8> = (0..cookie.len() / 2)
                .filter_map(|at| u8::from_str_radix(cookie.get(2 * at..2 * at + 2)?, 16).ok())
                .collect();
            let packet = [x11_setup(protocol.as_bytes(), &cookie), b"hi".to_vec()].concat();
            let handle = session.handle();
            tokio::spawn(async move {
                let Ok(x11) = handle.channel_open_x11("127.0.0.1", 6010).await else { return };
                let mut stream = x11.into_stream();
                let _ = stream.write_all(&packet).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            });
            Ok(())
        }

        /// `sftp` runs an in-memory file system on the channel.
        async fn subsystem_request(
            &mut self,
            channel: ChannelId,
            name: &str,
            session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            let index = self.channels.iter().position(|open| open.id() == channel);
            match index {
                Some(index) if name == "sftp" => {
                    let stream = self.channels.remove(index).into_stream();
                    session.channel_success(channel)?;
                    self.sftp.push(channel);
                    let files = crate::sftp::test_server::MemoryFs::default();
                    tokio::spawn(russh_sftp::server::run(stream, files));
                }
                _ => session.channel_failure(channel)?,
            }
            Ok(())
        }

        /// `scp -t 'path'` and `scp -f 'path'` run over `scp_files`.
        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            use crate::scp::test_remote::{sink, source};
            let command = String::from_utf8_lossy(data).into_owned();
            let index = self.channels.iter().position(|open| open.id() == channel);
            let (Some(index), Some((mode, path))) = (index, command.split_at_checked(7)) else {
                session.channel_failure(channel)?;
                return Ok(());
            };
            let path = path.trim_matches('\'').to_owned();
            let files = self.scp_files.clone();
            match mode {
                "scp -t " => drop(tokio::spawn(sink(self.take(index), files, path))),
                "scp -f " => drop(tokio::spawn(source(self.take(index), files, path))),
                "printf " => {
                    session.channel_success(channel)?;
                    session.data(channel, path.into_bytes())?;
                    session.eof(channel)?;
                    session.close(channel)?;
                    return Ok(());
                }
                _ => {
                    session.channel_failure(channel)?;
                    return Ok(());
                }
            }
            self.sftp.push(channel);
            session.channel_success(channel)?;
            Ok(())
        }

        /// Listens on loopback (port 0: a free one) and opens a
        /// `forwarded-tcpip` channel for each connection, like sshd.
        async fn tcpip_forward(
            &mut self,
            address: &str,
            port: &mut u32,
            session: &mut ServerSession,
        ) -> std::result::Result<bool, Self::Error> {
            let asked = u16::try_from(*port).unwrap_or(0);
            let Ok(listener) = tokio::net::TcpListener::bind(("127.0.0.1", asked)).await else {
                return Ok(false);
            };
            *port = u32::from(listener.local_addr().map(|a| a.port()).unwrap_or(0));
            let (handle, address, bound) = (session.handle(), address.to_owned(), *port);
            tokio::spawn(async move {
                while let Ok((mut tcp, peer)) = listener.accept().await {
                    let (from, from_port) = (peer.ip().to_string(), u32::from(peer.port()));
                    let opening =
                        handle.channel_open_forwarded_tcpip(&address, bound, from, from_port);
                    let Ok(channel) = opening.await else { continue };
                    tokio::spawn(async move {
                        let mut stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                    });
                }
            });
            Ok(true)
        }

        /// Connects to the asked port on loopback, like sshd would.
        async fn channel_open_direct_tcpip(
            &mut self,
            channel: Channel<Msg>,
            host_to_connect: &str,
            port_to_connect: u32,
            _originator_address: &str,
            _originator_port: u32,
            reply: server::ChannelOpenHandle,
            _session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            let port = u16::try_from(port_to_connect).unwrap_or(0);
            match tokio::net::TcpStream::connect((host_to_connect, port)).await {
                Ok(mut tcp) => {
                    self.sftp.push(channel.id());
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    tokio::spawn(async move {
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                    });
                }
                Err(_) => drop(reply),
            }
            Ok(())
        }

        async fn window_change_request(
            &mut self,
            channel: ChannelId,
            col_width: u32,
            row_height: u32,
            _pix_width: u32,
            _pix_height: u32,
            session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            let report = format!("size {col_width}x{row_height}\r\n");
            session.data(channel, report.into_bytes())?;
            Ok(())
        }

        async fn data(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut ServerSession,
        ) -> std::result::Result<(), Self::Error> {
            if self.sftp.contains(&channel) {
                return Ok(());
            }
            if data == b"x11?\r" {
                // Opens an X11 channel to the client, unasked, and says how
                // that went.
                let handle = session.handle();
                tokio::spawn(async move {
                    let answer = match handle.channel_open_x11("127.0.0.1", 6010).await {
                        Ok(_) => "x11 opened\r\n",
                        Err(_) => "x11 refused\r\n",
                    };
                    let _ = handle.data(channel, answer.as_bytes().to_vec()).await;
                });
                return Ok(());
            }
            if data == b"exit\r" {
                session.exit_status_request(channel, 7)?;
                session.eof(channel)?;
                session.close(channel)?;
            } else {
                let mut reply = b"echo:".to_vec();
                reply.extend_from_slice(data);
                session.data(channel, reply)?;
            }
            Ok(())
        }
    }

    /// Start a server for one connection. Returns its port and host key.
    async fn start_server() -> (u16, PublicKey) {
        start_server_for(None).await
    }

    /// The same, with one client key authorized for public-key auth.
    async fn start_server_for(authorized: Option<PublicKey>) -> (u16, PublicKey) {
        start_server_with(authorized, Default::default()).await
    }

    /// The same, with the files its SCP uses on every connection.
    async fn start_server_with(
        authorized: Option<PublicKey>,
        scp_files: crate::scp::test_remote::Files,
    ) -> (u16, PublicKey) {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let public = key.public_key().clone();
        let mut config = server::Config::default();
        config.keys = vec![key];
        (start_server_as(config, authorized, scp_files).await, public)
    }

    /// The same, with a configuration of its own. Returns its port.
    async fn start_server_as(
        mut config: server::Config,
        authorized: Option<PublicKey>,
        scp_files: crate::scp::test_remote::Files,
    ) -> u16 {
        config.auth_rejection_time = Duration::from_millis(10);
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let handler = TestServer {
                    authorized: authorized.clone(),
                    scp_files: scp_files.clone(),
                    ..Default::default()
                };
                let config = config.clone();
                tokio::spawn(async move {
                    if let Ok(running) = server::run_stream(config, stream, handler).await {
                        let _ = running.await;
                    }
                });
            }
        });
        port
    }

    /// A fresh client key in a temporary file, removed again on drop.
    struct KeyFile {
        path: PathBuf,
        public: PublicKey,
    }

    impl KeyFile {
        fn new(passphrase: Option<&str>) -> Self {
            Self::of(Algorithm::Ed25519, passphrase)
        }

        fn of(kind: Algorithm, passphrase: Option<&str>) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let key = PrivateKey::random(&mut rand::rng(), kind).unwrap();
            let public = key.public_key().clone();
            let key = match passphrase {
                Some(passphrase) => key.encrypt(&mut rand::rng(), passphrase).unwrap(),
                None => key,
            };
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("wharfterm-test-key-{}-{number}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::write(&path, key.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
            KeyFile { path, public }
        }

        fn auth(&self, passphrase: Option<&str>) -> SshAuth {
            SshAuth::KeyFile { path: self.path.clone(), passphrase: passphrase.map(Into::into) }
        }
    }

    impl Drop for KeyFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn options(port: u16, key: PublicKey) -> SshOptions {
        SshOptions {
            port,
            auth: SshAuth::Password(PASSWORD.into()),
            trusted_host_keys: vec![key],
            cols: 100,
            rows: 30,
            ..SshOptions::new("127.0.0.1", USER)
        }
    }

    async fn wait_for(session: &mut Session, needle: &str) {
        let mut output = String::new();
        while !output.contains(needle) {
            match tokio::time::timeout(TIMEOUT, session.next_event()).await {
                Ok(Some(Event::Data(data))) => output.push_str(&String::from_utf8_lossy(&data)),
                other => panic!("waiting for {needle:?}, got {other:?} after {output:?}"),
            }
        }
    }

    /// A loopback relay to `port` that drops everything in both directions
    /// once `silent` is set, keeping the sockets open: a network that went
    /// quiet. Returns the relay's port.
    async fn relay(port: u16, silent: Arc<std::sync::atomic::AtomicBool>) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (client, _) = listener.accept().await.unwrap();
            let server = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let (client_read, client_write) = client.into_split();
            let (server_read, server_write) = server.into_split();
            for (mut from, mut to) in [(client_read, server_write), (server_read, client_write)] {
                let silent = silent.clone();
                tokio::spawn(async move {
                    let mut buffer = [0; 4096];
                    // A stalled network: while `silent`, nothing goes
                    // through, and it all arrives once it is not.
                    loop {
                        while silent.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        let Ok(n @ 1..) = from.read(&mut buffer).await else { break };
                        while silent.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        if to.write_all(&buffer[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        relay_port
    }

    #[test]
    fn why_a_connection_ended_is_told() {
        let info = |message: &str| client::RemoteDisconnectInfo {
            reason_code: russh::Disconnect::ByApplication,
            message: message.into(),
            lang_tag: String::new(),
        };
        let said = ended_text(Ok(&info(" Timeout, client not responding. ")));
        assert_eq!(said, "the server closed the connection: Timeout, client not responding.");
        let said = ended_text(Ok(&info("")));
        assert_eq!(said, "the server closed the connection (ByApplication)");
        let said = ended_text(Err(&russh::Error::HUP));
        assert_eq!(said, "the connection was lost: Connection closed by the remote side");
    }

    #[tokio::test]
    async fn unanswered_keepalives_do_not_end_the_session() {
        let (port, key) = start_server().await;
        let silent = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let relay_port = relay(port, silent.clone()).await;
        let options =
            SshOptions { keepalive: Some(Duration::from_millis(100)), ..options(relay_port, key) };
        let mut session = connect(options).await.unwrap();
        wait_for(&mut session, "ready 100x30").await;
        // Answered keep-alives keep the session open.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(session.send("still here").await);
        wait_for(&mut session, "echo:still here").await;

        // The network stalls for 10 keep-alive intervals, then comes back:
        // the session is still there (russh used to give up after 3).
        silent.store(true, Ordering::SeqCst);
        let stalled = tokio::time::timeout(Duration::from_millis(1000), session.next_event()).await;
        assert!(stalled.is_err(), "nothing happens while the network stalls: {stalled:?}");
        silent.store(false, Ordering::SeqCst);
        assert!(session.send("back again").await);
        wait_for(&mut session, "echo:back again").await;
    }

    #[tokio::test]
    async fn shell_through_a_chain_of_jump_hosts() {
        let (target_port, target_key) = start_server().await;
        let (first_port, first_key) = start_server().await;
        let (second_port, second_key) = start_server().await;
        // first -> second -> target, as `ProxyJump first,second` would.
        let second = SshOptions {
            jump: Some(Box::new(options(first_port, first_key.clone()))),
            ..options(second_port, second_key)
        };
        let through =
            SshOptions { jump: Some(Box::new(second)), ..options(target_port, target_key.clone()) };
        let mut session =
            tokio::time::timeout(TIMEOUT, connect(through.clone())).await.unwrap().unwrap();
        wait_for(&mut session, "ready 100x30").await;
        assert!(session.send("via jumps").await);
        wait_for(&mut session, "echo:via jumps").await;

        // The target's key is still checked, and a jump host's login too.
        let unknown = SshOptions { trusted_host_keys: Vec::new(), ..through.clone() };
        let refused = connect(unknown).await.map(drop).unwrap_err();
        assert!(matches!(refused, Error::HostKeyUnknown { .. }), "{refused:?}");
        let mut bad = options(first_port, first_key);
        bad.auth = SshAuth::Password("wrong".into());
        let through = SshOptions { jump: Some(Box::new(bad)), ..options(target_port, target_key) };
        assert!(connect(through).await.is_err());
    }

    #[tokio::test]
    async fn login_from_the_server_a_session_is_on() {
        let (target_port, target_key) = start_server().await;
        let (port, key) = start_server().await;
        let connection = Arc::new(open(options(port, key)).await.unwrap());
        let via = hop::Via::new(connection);
        // Its `ssh` cannot be asked: the place is taken as typed.
        let command = format!("ssh -p {target_port} {USER}@127.0.0.1");
        let command = hop::SshCommand::parse(&command).unwrap();
        let place = via.place(&command, USER).await;
        assert_eq!((place.host.as_str(), place.port), ("127.0.0.1", target_port));
        assert!(via.next(command, USER).sftp().await.is_err());

        let through = SshOptions { via: Some(via), ..options(target_port, target_key) };
        // The session's connection stays open as long as this one.
        let further = open(through.clone()).await.unwrap();
        let sftp = tokio::time::timeout(TIMEOUT, further.sftp()).await.unwrap().unwrap();
        assert!(sftp.list("/").await.is_ok());

        let unknown = SshOptions { trusted_host_keys: Vec::new(), ..through };
        let refused = open(unknown).await.map(drop).unwrap_err();
        assert!(matches!(refused, Error::HostKeyUnknown { .. }), "{refused:?}");
    }

    #[tokio::test]
    async fn shell_through_a_socks5_proxy() {
        let (port, key) = start_server().await;
        let (proxy_port, used) = crate::proxy::test_proxy::start().await;
        let proxy = format!("socks5://127.0.0.1:{proxy_port}").parse().unwrap();
        let through = SshOptions { proxy: Some(proxy), ..options(port, key) };
        let mut session = tokio::time::timeout(TIMEOUT, connect(through)).await.unwrap().unwrap();
        wait_for(&mut session, "ready 100x30").await;
        assert!(session.send("via proxy").await);
        wait_for(&mut session, "echo:via proxy").await;
        assert_eq!(used.load(Ordering::SeqCst), 1, "the connection went through the proxy");
    }

    #[tokio::test]
    async fn shell_session_round_trip_resize_and_exit_status() {
        let (port, key) = start_server().await;
        let mut session = connect(options(port, key)).await.unwrap();
        wait_for(&mut session, "ready 100x30").await;

        assert!(session.send("hello").await);
        wait_for(&mut session, "echo:hello").await;

        assert!(session.resize(120, 40).await);
        wait_for(&mut session, "size 120x40").await;

        assert!(session.send("exit\r").await);
        let closed = tokio::time::timeout(TIMEOUT, session.next_event()).await.unwrap();
        assert_eq!(closed, Some(Event::Closed(CloseReason::Exit(7))));
        assert_eq!(session.next_event().await, None);
    }

    /// A big-endian X11 setup packet (protocol 11.0) with this authorization.
    fn x11_setup(name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = vec![b'B', 0, 0, 11, 0, 0];
        out.extend(u16::try_from(name.len()).unwrap().to_be_bytes());
        out.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
        out.extend([0, 0]);
        for field in [name, data] {
            out.extend(field);
            out.resize(out.len().div_ceil(4) * 4, 0);
        }
        out
    }

    #[tokio::test]
    async fn x11_clients_reach_the_display_with_the_real_cookie() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let address = x11::Address::Tcp { host: "127.0.0.1".into(), port };
        let display = x11::Display { address, number: 0, screen: 0 };
        let (server_port, key) = start_server().await;
        let mut options = options(server_port, key);
        options.x11 = Some(x11::Forwarding::new(display, Some(vec![9; 16])).unwrap());
        let _session = connect(options).await.unwrap();

        let (mut display, _) =
            tokio::time::timeout(TIMEOUT, listener.accept()).await.unwrap().unwrap();
        let mit = x11::MIT_MAGIC_COOKIE.as_bytes();
        let expected = [x11_setup(mit, &[9; 16]), b"hi".to_vec()].concat();
        let mut got = vec![0u8; expected.len()];
        tokio::time::timeout(TIMEOUT, display.read_exact(&mut got)).await.unwrap().unwrap();
        assert_eq!(got, expected);
    }

    #[tokio::test]
    async fn x11_channels_nobody_asked_for_are_refused() {
        let (port, key) = start_server().await;
        let mut session = connect(options(port, key)).await.unwrap();
        wait_for(&mut session, "ready").await;
        assert!(session.send("x11?\r").await);
        wait_for(&mut session, "x11 refused").await;
    }

    #[tokio::test]
    async fn sftp_over_ssh() {
        let (port, key) = start_server().await;
        let files = tokio::time::timeout(TIMEOUT, sftp(options(port, key.clone()))).await;
        let files = files.unwrap().unwrap();
        files.write("/hello.txt", b"over ssh").await.unwrap();
        assert_eq!(files.read("/hello.txt").await.unwrap(), b"over ssh");
        let names: Vec<String> =
            files.list("/").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["hello.txt"]);

        let wrong = SshOptions { auth: SshAuth::Password("wrong".into()), ..options(port, key) };
        assert!(matches!(sftp(wrong).await, Err(Error::Auth(_))));
    }

    #[tokio::test]
    async fn sftp_on_a_shell_connection_needs_no_second_login() {
        let (port, key) = start_server().await;
        let connection = open(options(port, key)).await.unwrap();
        let mut session = connection.shell("xterm", (80, 24)).await.unwrap();
        wait_for(&mut session, "ready").await;
        let files = tokio::time::timeout(TIMEOUT, connection.sftp()).await.unwrap().unwrap();
        files.write("/beside.txt", b"same connection").await.unwrap();
        assert_eq!(files.read("/beside.txt").await.unwrap(), b"same connection");
        // The shell still answers while the files are open.
        assert!(session.send("x11?\r").await);
        wait_for(&mut session, "x11 refused").await;
    }

    /// Wait until a forward's counts are as expected.
    async fn counted(done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the counts never got there");
    }

    #[tokio::test]
    async fn local_forwarding_reaches_a_port_behind_the_server() {
        use tokio::io::AsyncReadExt;
        // The service behind the server: answers "pong:" and what it read.
        let service = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service_port = service.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = service.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0; 4];
                    tcp.read_exact(&mut buf).await.unwrap();
                    tcp.write_all(&[b"pong:", &buf[..]].concat()).await.unwrap();
                });
            }
        });
        let (port, key) = start_server().await;
        let ssh = tokio::time::timeout(TIMEOUT, open(options(port, key))).await.unwrap().unwrap();
        let forward = ssh.forward_local("127.0.0.1:0", "127.0.0.1", service_port).await.unwrap();
        for _ in 0..2 {
            let mut tcp = tokio::net::TcpStream::connect(forward.local_addr()).await.unwrap();
            tcp.write_all(b"ping").await.unwrap();
            let mut back = [0; 9];
            tokio::time::timeout(TIMEOUT, tcp.read_exact(&mut back)).await.unwrap().unwrap();
            assert_eq!(&back, b"pong:ping");
        }
        assert_eq!(forward.opened(), 2);
        let traffic = forward.traffic();
        // Counted a moment after the client has read them.
        counted(|| (traffic.sent(), traffic.received(), traffic.active()) == (8, 18, 0)).await;
        // A cut ends what is open; the listener goes on.
        let mut held = tokio::net::TcpStream::connect(forward.local_addr()).await.unwrap();
        counted(|| traffic.active() == 1).await;
        traffic.cut();
        let mut rest = Vec::new();
        let _ = tokio::time::timeout(TIMEOUT, held.read_to_end(&mut rest)).await.unwrap();
        assert!(rest.is_empty());
        counted(|| traffic.active() == 0).await;
        // The same service through the SOCKS5 proxy (`-D`).
        let socks = ssh.forward_dynamic("127.0.0.1:0").await.unwrap();
        let mut tcp = tokio::net::TcpStream::connect(socks.local_addr()).await.unwrap();
        let [high, low] = service_port.to_be_bytes();
        tcp.write_all(&[5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, high, low]).await.unwrap();
        let mut answer = [0; 12];
        tokio::time::timeout(TIMEOUT, tcp.read_exact(&mut answer)).await.unwrap().unwrap();
        assert_eq!(answer, [5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        tcp.write_all(b"sock").await.unwrap();
        let mut back = [0; 9];
        tokio::time::timeout(TIMEOUT, tcp.read_exact(&mut back)).await.unwrap().unwrap();
        assert_eq!(&back, b"pong:sock");
        // A port nobody listens on: the server refuses the channel.
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        let dead = ssh.forward_local("127.0.0.1:0", "127.0.0.1", closed_port).await.unwrap();
        let mut tcp = tokio::net::TcpStream::connect(dead.local_addr()).await.unwrap();
        let mut rest = Vec::new();
        let read = tokio::time::timeout(TIMEOUT, tcp.read_to_end(&mut rest)).await.unwrap();
        assert_eq!(read.unwrap(), 0);
        assert_eq!(dead.failed(), 1);
    }

    #[tokio::test]
    async fn remote_forwarding_carries_server_side_connections_home() {
        use tokio::io::AsyncReadExt;
        // The local service the server's port leads to.
        let service = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = service.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = service.accept().await {
                tokio::spawn(async move { tcp.write_all(b"home").await });
            }
        });
        let (port, key) = start_server().await;
        let ssh = tokio::time::timeout(TIMEOUT, open(options(port, key))).await.unwrap().unwrap();
        // A shell and the forward share the one connection.
        let mut shell = ssh.shell("xterm", (80, 24)).await.unwrap();
        wait_for(&mut shell, "ready 80x24").await;
        let spec: Spec = format!("-R 127.0.0.1:0:{target}").parse().unwrap();
        let counts;
        let bound = match ssh.start(&spec).await.unwrap() {
            Running::Remote { address, port, traffic } => {
                assert_eq!(address, "127.0.0.1");
                counts = traffic;
                port
            }
            Running::Listener(_) => panic!("a remote forward listens on the server"),
        };
        assert_ne!(bound, 0);
        let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", bound)).await.unwrap();
        let mut back = [0; 4];
        tokio::time::timeout(TIMEOUT, tcp.read_exact(&mut back)).await.unwrap().unwrap();
        assert_eq!(&back, b"home");
        // The test server answers what it gets: "echo:home" goes to the service.
        counted(|| (counts.opened(), counts.sent(), counts.received()) == (1, 9, 4)).await;
        // Once cancelled, its channels are refused by the client.
        let _ = ssh.cancel_remote("127.0.0.1", bound).await;
        let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", bound)).await.unwrap();
        let mut rest = Vec::new();
        let read = tokio::time::timeout(TIMEOUT, tcp.read_to_end(&mut rest)).await.unwrap();
        assert_eq!(read.unwrap(), 0);
    }

    #[tokio::test]
    async fn post_quantum_from_end_to_end() {
        // The server has an old and a new key; the login key is a new one.
        let new_key = |kind| PrivateKey::random(&mut rand::rng(), kind).unwrap();
        let old = new_key(Algorithm::Ed25519);
        let new = new_key(Algorithm::MlDsa44Ed25519);
        let (old_public, new_public) = (old.public_key().clone(), new.public_key().clone());
        let mut config = server::Config::default();
        config.keys = vec![old, new];
        let login = KeyFile::of(Algorithm::MlDsa44Ed25519, None);
        let port = start_server_as(config, Some(login.public.clone()), Default::default()).await;
        let auth = SshAuth::KeyFile { path: login.path.clone(), passphrase: None };

        let asked = SshOptions { auth, post_quantum_only: true, ..options(port, new_public) };
        let security = open(asked.clone()).await.unwrap().security();
        assert_eq!(security.key_exchange, "mlkem768x25519-sha256");
        assert_eq!(security.host_key, "ssh-mldsa44-ed25519");
        assert_eq!(security.login_key.as_deref(), Some("ssh-mldsa44-ed25519"));
        assert!(security.post_quantum && security.host_key_post_quantum);
        assert!(security.login_key_post_quantum);

        // Known by its old key, it is asked for that one: no new question.
        let known = SshOptions { trusted_host_keys: vec![old_public], ..asked };
        let security = open(known).await.unwrap().security();
        assert_eq!(security.host_key, "ssh-ed25519");
        assert!(security.post_quantum && !security.host_key_post_quantum);
    }

    /// Against a real OpenSSH server (10.6 or later for the whole of it):
    /// `WHARFTERM_SSHD=user@port WHARFTERM_SSHD_KEY=keyfile WHARFTERM_SSHD_HOSTS=known_hosts
    /// cargo test -p wharfterm-core real_openssh -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "needs a running sshd"]
    async fn real_openssh() {
        let set = |name| std::env::var(name).unwrap();
        let place = set("WHARFTERM_SSHD");
        let (user, port) = place.split_once('@').unwrap();
        let mut options = SshOptions::new("127.0.0.1", user);
        options.port = port.parse().unwrap();
        options.auth =
            SshAuth::KeyFile { path: set("WHARFTERM_SSHD_KEY").into(), passphrase: None };
        options.known_hosts = Some(set("WHARFTERM_SSHD_HOSTS").into());
        options.post_quantum_only = std::env::var_os("WHARFTERM_SSHD_STRICT").is_some();
        let connection = open(options).await.unwrap();
        println!("{:#?}", connection.security());
        let mut shell = connection.shell("xterm", (80, 24)).await.unwrap();
        assert!(shell.send("echo it-$((40 + 2))\r").await);
        wait_for(&mut shell, "it-42").await;
    }

    #[tokio::test]
    async fn servers_without_post_quantum() {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let public = key.public_key().clone();
        for (kex, post_quantum) in [
            (russh::kex::SNTRUP761X25519_SHA512_OPENSSH, true),
            (russh::kex::CURVE25519, false),
            (russh::kex::DH_G16_SHA512, false),
        ] {
            let mut config = server::Config::default();
            config.keys = vec![key.clone()];
            config.preferred.kex = vec![kex].into();
            let port = start_server_as(config, None, Default::default()).await;
            let security = open(options(port, public.clone())).await.unwrap().security();
            assert_eq!(
                (security.key_exchange.as_str(), security.post_quantum),
                (kex.as_ref(), post_quantum)
            );
            assert_eq!(security.login_key, None);
            let strict = SshOptions { post_quantum_only: true, ..options(port, public.clone()) };
            match open(strict).await {
                Ok(_) => assert!(post_quantum, "{kex:?}"),
                Err(e) => assert!(!post_quantum && matches!(e, Error::NotPostQuantum), "{e}"),
            }
        }
    }

    #[tokio::test]
    async fn scp_over_ssh() {
        let files = crate::scp::test_remote::Files::default();
        let (port, key) = start_server_with(None, files.clone()).await;
        let dir = std::env::temp_dir().join(format!("wharfterm-scp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("notes.txt");
        std::fs::write(&local, b"over scp").unwrap();

        let wrong =
            SshOptions { auth: SshAuth::Password("wrong".into()), ..options(port, key.clone()) };
        assert!(matches!(open(wrong).await, Err(Error::Auth(_))));
        let ssh = tokio::time::timeout(TIMEOUT, open(options(port, key))).await.unwrap().unwrap();

        // Several copies over the one connection.
        let mut last = (0, 0);
        let up = ssh.scp_upload(&local, "/srv/", |done, total| last = (done, total));
        tokio::time::timeout(TIMEOUT, up).await.unwrap().unwrap();
        assert_eq!(last, (8, 8));
        assert_eq!(files.lock().unwrap()["/srv/notes.txt"], b"over scp");

        std::fs::remove_file(&local).unwrap();
        let down = ssh.scp_download("/srv/notes.txt", &dir, |_, _| {});
        let written = tokio::time::timeout(TIMEOUT, down).await.unwrap().unwrap();
        assert_eq!(written, local);
        assert_eq!(std::fs::read(&local).unwrap(), b"over scp");

        let none = dir.join("none");
        let missing = ssh.scp_download("/srv/none", &none, |_, _| {});
        let missing = tokio::time::timeout(TIMEOUT, missing).await.unwrap();
        assert!(matches!(missing, Err(Error::Scp(m)) if m.contains("No such file")));
        assert!(!none.exists(), "the partial file is removed");
        let denied = ssh.scp_upload(&local, "/denied/x", |_, _| {});
        let denied = tokio::time::timeout(TIMEOUT, denied).await.unwrap();
        assert!(matches!(denied, Err(Error::Scp(m)) if m.contains("Permission denied")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shell_words() {
        assert_eq!(shell_quote("/srv/a b"), "'/srv/a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }

    #[tokio::test]
    async fn wrong_password_is_rejected() {
        let (port, key) = start_server().await;
        let auth = SshAuth::Password("wrong".into());
        let options = SshOptions { auth, ..options(port, key) };
        assert!(matches!(connect(options).await, Err(Error::Auth(user)) if user == USER));
    }

    #[tokio::test]
    async fn one_connection_takes_one_way_of_logging_in_after_the_other() {
        let (client_key, other_key) = (KeyFile::new(None), KeyFile::new(None));
        let (port, key) = start_server_for(Some(other_key.public.clone())).await;
        let mut pending = reach(options(port, key)).await.unwrap();
        assert!(!pending.is_worn() && pending.takes_keys());
        let refused = |result| matches!(result, Err(Error::Auth(user)) if user == USER);
        assert!(refused(pending.log_in(SshAuth::None).await));
        assert!(!pending.is_worn(), "asking with nothing is not a refused try");
        assert!(refused(pending.log_in(client_key.auth(None)).await));
        assert!(refused(pending.log_in(SshAuth::Password("wrong".into())).await));
        assert!(pending.is_worn() && pending.takes_keys() && !pending.is_closed());
        pending.log_in(SshAuth::Password(PASSWORD.into())).await.unwrap();
        assert!(matches!(&pending.options().auth, SshAuth::Password(p) if p == PASSWORD));
        let mut session = pending.shell().await.unwrap();
        wait_for(&mut session, "ready 100x30").await;
    }

    #[tokio::test]
    async fn none_method_reaches_the_server_and_is_refused() {
        let (port, key) = start_server().await;
        let options = SshOptions { auth: SshAuth::None, ..options(port, key) };
        assert!(matches!(connect(options).await, Err(Error::Auth(user)) if user == USER));
        assert_eq!(format!("{:?}", SshAuth::None), "None");
    }

    #[tokio::test]
    async fn key_file_auth_with_and_without_passphrase() {
        for passphrase in [None, Some(PASSPHRASE)] {
            let client_key = KeyFile::new(passphrase);
            let (port, key) = start_server_for(Some(client_key.public.clone())).await;
            let options = SshOptions { auth: client_key.auth(passphrase), ..options(port, key) };
            let mut session = connect(options).await.unwrap();
            wait_for(&mut session, "ready 100x30").await;
            assert!(session.send("exit\r").await);
            let closed = tokio::time::timeout(TIMEOUT, session.next_event()).await.unwrap();
            assert_eq!(closed, Some(Event::Closed(CloseReason::Exit(7))));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_auth_offers_the_keys_of_the_agent() {
        use russh::keys::agent::server;

        #[derive(Clone)]
        struct TestAgent;
        impl server::Agent for TestAgent {}

        let name = format!("wharfterm-test-agent-{}.sock", std::process::id());
        let socket = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&socket);
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let incoming = futures::stream::unfold(listener, |listener| async move {
            let stream = listener.accept().await.map(|(stream, _)| stream);
            Some((stream, listener))
        });
        tokio::spawn(server::serve(Box::pin(incoming), TestAgent));

        // The agent holds two keys; the server knows only the second one.
        let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let wanted = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let mut agent = AgentClient::connect_uds(&socket).await.unwrap();
        agent.add_identity(&other, &[]).await.unwrap();
        agent.add_identity(&wanted, &[]).await.unwrap();
        drop(agent);

        let auth = SshAuth::Agent { socket: Some(socket.clone()) };
        let (port, host_key) = start_server_for(Some(wanted.public_key().clone())).await;
        let options_for_agent = SshOptions { auth: auth.clone(), ..options(port, host_key) };
        let mut session = connect(options_for_agent).await.unwrap();
        wait_for(&mut session, "ready 100x30").await;

        // A server that knows none of the keys of the agent.
        let (port, host_key) = start_server().await;
        let error = connect(SshOptions { auth, ..options(port, host_key) }).await.err();
        assert!(matches!(&error, Some(Error::Auth(user)) if user == USER), "{error:?}");

        // No agent behind the socket.
        std::fs::remove_file(&socket).unwrap();
        let auth = SshAuth::Agent { socket: Some(socket) };
        let (port, host_key) = start_server().await;
        let error = connect(SshOptions { auth, ..options(port, host_key) }).await.err();
        assert!(matches!(error, Some(Error::Agent(_))), "{error:?}");
    }

    #[tokio::test]
    async fn key_not_authorized_on_the_server_is_rejected() {
        let (client_key, other_key) = (KeyFile::new(None), KeyFile::new(None));
        let (port, key) = start_server_for(Some(other_key.public.clone())).await;
        let options = SshOptions { auth: client_key.auth(None), ..options(port, key) };
        assert!(matches!(connect(options).await, Err(Error::Auth(user)) if user == USER));
    }

    #[tokio::test]
    async fn unusable_key_files_fail_before_connecting() {
        // Port 1 is never contacted: every case fails while reading the key.
        let with = |auth| SshOptions { auth, port: 1, ..SshOptions::new("127.0.0.1", USER) };
        let connect_with = |auth| connect(with(auth));
        let encrypted = KeyFile::new(Some(PASSPHRASE));

        let error = connect_with(encrypted.auth(None)).await.unwrap_err();
        assert!(matches!(error, Error::KeyEncrypted { .. }), "{error:?}");

        let error = connect_with(encrypted.auth(Some("wrong"))).await.unwrap_err();
        assert!(matches!(error, Error::KeyFile { .. }), "{error:?}");
        assert!(!error.to_string().contains("wrong"));

        let garbage = KeyFile::new(None);
        std::fs::write(&garbage.path, "this is not a key").unwrap();
        let error = connect_with(garbage.auth(None)).await.unwrap_err();
        assert!(matches!(error, Error::KeyFile { .. }), "{error:?}");

        std::fs::remove_file(&garbage.path).unwrap();
        let error = connect_with(garbage.auth(None)).await.unwrap_err();
        assert!(
            matches!(&error, Error::KeyFile { path, .. } if path.contains("wharfterm-test-key"))
        );
    }

    #[tokio::test]
    async fn unknown_host_key_is_refused() {
        // Once with no trusted key at all, once with some other server's key.
        let (_, other_key) = start_server().await;
        for trusted in [vec![], vec![other_key]] {
            let (port, key) = start_server().await;
            let base = options(port, key.clone());
            match connect(SshOptions { trusted_host_keys: trusted, ..base }).await {
                Err(Error::HostKeyUnknown { fingerprint, key: offered }) => {
                    assert!(fingerprint.starts_with("SHA256:"), "{fingerprint}");
                    assert_eq!(offered.key_data(), key.key_data());
                }
                other => panic!("expected an unknown host key, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn known_hosts_file_decides_and_accepted_keys_are_remembered() {
        let name = format!("wharfterm-test-ssh-known-hosts-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        let with_file = |port, key: &PublicKey| SshOptions {
            trusted_host_keys: Vec::new(),
            known_hosts: Some(path.clone()),
            ..options(port, key.clone())
        };

        // First contact: refused, and the error carries the key to show.
        let (port, key) = start_server().await;
        let offered = match connect(with_file(port, &key)).await {
            Err(Error::HostKeyUnknown { key: offered, .. }) => offered,
            other => panic!("expected an unknown host key, got {other:?}"),
        };
        assert!(!path.exists(), "nothing may be recorded without a decision");

        // The user accepts: the key is recorded, and the next connection works.
        known_hosts::add(&path, "127.0.0.1", port, &offered).unwrap();
        let mut session = connect(with_file(port, &key)).await.unwrap();
        wait_for(&mut session, "ready 100x30").await;
        drop(session);

        // A server whose recorded key is not the one it presents: refused.
        let (other_port, other_key) = start_server().await;
        known_hosts::add(&path, "127.0.0.1", other_port, &key).unwrap();
        let error = connect(with_file(other_port, &other_key)).await.unwrap_err();
        assert!(matches!(error, Error::HostKeyChanged { line: 2, .. }), "{error:?}");
        // Also when someone else vouches for the new key (the server `ssh`
        // was typed on says it knows it): what this computer knows stands.
        let vouched = SshOptions {
            trusted_host_keys: vec![other_key.clone()],
            ..with_file(other_port, &other_key)
        };
        let error = connect(vouched).await.unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(matches!(error, Error::HostKeyChanged { line: 2, .. }), "{error:?}");
    }

    #[tokio::test]
    async fn a_command_runs_beside_the_shell() {
        let (port, key) = start_server().await;
        let connection = open(options(port, key)).await.unwrap();
        assert_eq!(connection.output("printf 'load 1'").await.unwrap(), "load 1");
        assert!(connection.output("refused").await.is_err());
        // The connection is still good.
        assert_eq!(connection.output("printf 'again'").await.unwrap(), "again");
    }

    #[test]
    fn debug_output_hides_password_and_passphrase() {
        let auth = SshAuth::Password(PASSWORD.into());
        let options = SshOptions { auth, ..SshOptions::new("host", USER) };
        assert!(!format!("{options:?}").contains(PASSWORD));

        let passphrase = Some(PASSPHRASE.to_string());
        let auth = SshAuth::KeyFile { path: "id_test".into(), passphrase };
        let options = SshOptions { auth, ..SshOptions::new("host", USER) };
        let shown = format!("{options:?}");
        assert!(shown.contains("id_test") && !shown.contains(PASSPHRASE), "{shown}");
    }
}
