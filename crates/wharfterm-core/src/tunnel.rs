//! Port forwarding: a local listener whose connections are each carried
//! to the far side over a stream the caller opens (an SSH `direct-tcpip`
//! channel for local forwarding).

use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::Error;

/// A running forward. Dropping it stops listening; connections already
/// carried run until either side closes.
pub struct Forward {
    local: SocketAddr,
    traffic: Traffic,
    tasks: Vec<JoinHandle<()>>,
}

/// What a forward has carried so far. Clones share the same counts.
#[derive(Debug, Clone, Default)]
pub struct Traffic(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    opened: AtomicU64,
    failed: AtomicU64,
    active: AtomicU64,
    /// Bytes from the side that listens to the far side, and back.
    sent: AtomicU64,
    received: AtomicU64,
    cut: Notify,
}

impl Traffic {
    /// Connections carried so far.
    pub fn opened(&self) -> u64 {
        self.0.opened.load(Ordering::Relaxed)
    }

    /// Connections the far side would not open.
    pub fn failed(&self) -> u64 {
        self.0.failed.load(Ordering::Relaxed)
    }

    /// Connections open now.
    pub fn active(&self) -> u64 {
        self.0.active.load(Ordering::Relaxed)
    }

    /// Bytes from whoever connected to where the forward leads.
    pub fn sent(&self) -> u64 {
        self.0.sent.load(Ordering::Relaxed)
    }

    /// Bytes back to whoever connected.
    pub fn received(&self) -> u64 {
        self.0.received.load(Ordering::Relaxed)
    }

    /// End the connections carried now; the forward itself goes on.
    pub fn cut(&self) {
        self.0.cut.notify_waiters();
    }

    pub(crate) fn count_failed(&self) {
        self.0.failed.fetch_add(1, Ordering::Relaxed);
    }

    /// Carry one connection between `near` (whoever connected) and `far`
    /// until both sides are done, one fails, or [`Traffic::cut`].
    pub(crate) async fn carry<N, F>(&self, near: N, mut far: F)
    where
        N: AsyncRead + AsyncWrite + Unpin,
        F: AsyncRead + AsyncWrite + Unpin,
    {
        let cut = self.0.cut.notified();
        self.0.opened.fetch_add(1, Ordering::Relaxed);
        self.0.active.fetch_add(1, Ordering::Relaxed);
        let _open = Open(&self.0.active);
        let mut near = Counted { stream: near, counts: &self.0 };
        tokio::select! {
            _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
            () = cut => {}
        }
    }
}

/// Counts a connection as closed when it goes, however it ends.
struct Open<'a>(&'a AtomicU64);

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// The near side of a connection, counting what is read from it (sent to
/// the far side) and written to it (received from there).
struct Counted<'a, S> {
    stream: S,
    counts: &'a Counts,
}

impl<S: AsyncRead + Unpin> AsyncRead for Counted<'_, S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.stream).poll_read(cx, buf);
        let read = buf.filled().len() - before;
        self.counts.sent.fetch_add(read as u64, Ordering::Relaxed);
        polled
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<'_, S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let polled = Pin::new(&mut self.stream).poll_write(cx, data);
        if let Poll::Ready(Ok(written)) = polled {
            self.counts.received.fetch_add(written as u64, Ordering::Relaxed);
        }
        polled
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

impl Forward {
    /// The address actually listened on (port 0 picks a free port).
    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// Connections carried so far.
    pub fn opened(&self) -> u64 {
        self.traffic.opened()
    }

    /// Connections the far side would not open.
    pub fn failed(&self) -> u64 {
        self.traffic.failed()
    }

    /// Its counts, which can be read after the forward is gone.
    pub fn traffic(&self) -> Traffic {
        self.traffic.clone()
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

/// Listen on `bind` (`host:port`) and carry each accepted connection over
/// the stream `open` gives for it. `open` gets the connection and the
/// peer's address, may talk on it first (SOCKS), and hands it back.
pub(crate) async fn listen<F, Fut, S>(bind: &str, open: F) -> Result<Forward, Error>
where
    F: Fn(TcpStream, SocketAddr) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(TcpStream, S), Error>> + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let listeners = bind_all(bind).await?;
    let local = listeners[0].local_addr()?;
    let (open, traffic) = (Arc::new(open), Traffic::default());
    let accept = |listener| tokio::spawn(accept_loop(listener, open.clone(), traffic.clone()));
    let tasks = listeners.into_iter().map(accept).collect();
    Ok(Forward { local, traffic, tasks })
}

/// The listeners for `bind`, at least one. `localhost` is both 127.0.0.1
/// and ::1, like OpenSSH: programs use either, and a listener on the name
/// would get only the one that resolves first.
async fn bind_all(bind: &str) -> Result<Vec<TcpListener>, Error> {
    let Some(port) = bind.strip_prefix("localhost:").and_then(|port| port.parse::<u16>().ok())
    else {
        return Ok(vec![TcpListener::bind(bind).await?]);
    };
    let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let picked = v4.local_addr()?.port();
    match TcpListener::bind((Ipv6Addr::LOCALHOST, picked)).await {
        Ok(v6) => Ok(vec![v4, v6]),
        // Another program has it there: `localhost` could lead to that one.
        Err(e) if port != 0 && e.kind() == std::io::ErrorKind::AddrInUse => Err(e.into()),
        // No IPv6 on this machine.
        Err(_) => Ok(vec![v4]),
    }
}

async fn accept_loop<F, Fut, S>(listener: TcpListener, open: Arc<F>, traffic: Traffic)
where
    F: Fn(TcpStream, SocketAddr) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(TcpStream, S), Error>> + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(_) => {
                // Out of file handles and the like: try again shortly.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let (open, traffic) = (open.clone(), traffic.clone());
        tokio::spawn(async move {
            match open(tcp, peer).await {
                Ok((tcp, far)) => traffic.carry(tcp, far).await,
                Err(_) => traffic.count_failed(),
            }
        });
    }
}

/// One forward to set up over SSH, written like OpenSSH's options:
/// `-L [bind:]port:host:hostport`, `-R [bind:]port:host:hostport`,
/// `-D [bind:]port`. IPv6 addresses go in brackets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    /// Listen here, connect from the server.
    Local { bind: String, port: u16, host: String, host_port: u16 },
    /// The server listens, connections come here.
    Remote { bind: String, port: u16, host: String, host_port: u16 },
    /// A SOCKS5 proxy here, connections from the server.
    Dynamic { bind: String, port: u16 },
}

/// Where a forward listens when no address is given: loopback only.
pub const DEFAULT_BIND: &str = "localhost";

impl Spec {
    /// Parse the part after `-L`, `-R` or `-D` (`flag` is `L`, `R` or `D`).
    pub fn parse(flag: char, text: &str) -> Result<Spec, String> {
        let text = text.trim();
        let parts = split_colons(text);
        let bad = || format!("-{flag} {text}: expected {}", Spec::usage(flag));
        let port = |part: &str| part.parse::<u16>().map_err(|_| bad());
        let (bind, rest) = match (flag, parts.len()) {
            ('D', 1) | ('L' | 'R', 3) => (DEFAULT_BIND.to_owned(), &parts[..]),
            ('D', 2) | ('L' | 'R', 4) => (parts[0].clone(), &parts[1..]),
            _ => return Err(bad()),
        };
        let bind = if bind.is_empty() { DEFAULT_BIND.to_owned() } else { bind };
        match (flag, rest) {
            ('D', [p]) => Ok(Spec::Dynamic { bind, port: port(p)? }),
            ('L' | 'R', [p, host, hp]) if !host.is_empty() => {
                let (port, host, host_port) = (port(p)?, host.clone(), port(hp)?);
                if flag == 'L' {
                    Ok(Spec::Local { bind, port, host, host_port })
                } else {
                    Ok(Spec::Remote { bind, port, host, host_port })
                }
            }
            _ => Err(bad()),
        }
    }

    fn usage(flag: char) -> &'static str {
        if flag == 'D' { "[bind:]port" } else { "[bind:]port:host:hostport" }
    }
}

impl std::str::FromStr for Spec {
    type Err = String;

    /// The whole option: `-L 8080:db:5432` (the space is optional).
    fn from_str(text: &str) -> Result<Spec, String> {
        let text = text.trim();
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some('-'), Some(flag @ ('L' | 'R' | 'D'))) => Spec::parse(flag, chars.as_str()),
            _ => Err(format!("{text}: expected -L, -R or -D")),
        }
    }
}

impl std::fmt::Display for Spec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let addr = |host: &str| {
            if host.contains(':') { format!("[{host}]") } else { host.to_owned() }
        };
        match self {
            Spec::Local { bind, port, host, host_port } => {
                write!(f, "-L {}:{port}:{}:{host_port}", addr(bind), addr(host))
            }
            Spec::Remote { bind, port, host, host_port } => {
                write!(f, "-R {}:{port}:{}:{host_port}", addr(bind), addr(host))
            }
            Spec::Dynamic { bind, port } => write!(f, "-D {}:{port}", addr(bind)),
        }
    }
}

/// Stored in profiles as its option text, e.g. `"-L localhost:8080:db:5432"`.
impl serde::Serialize for Spec {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Spec {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Spec, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A tunnel kept in the tunnel manager: it runs without a terminal tab, on
/// a login shared by the tunnels to the same server.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedTunnel {
    pub name: String,
    /// What it forwards, as OpenSSH's option (`"-L 8080:db:5432"`).
    pub forward: Spec,
    /// The SSH profile whose server, login, key, jump hosts and proxy are
    /// used; `host`, `port` and `user` are not looked at then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The SSH server, when no profile is named.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(default = "ssh_port", skip_serializing_if = "is_ssh_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// A private key file tried first (`~/` is the home directory), in the
    /// place of the profile's if one is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Start when Wharfterm opens.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start: bool,
    /// Connect again by itself when the connection is lost.
    #[serde(default = "yes", skip_serializing_if = "Clone::clone")]
    pub reconnect: bool,
    /// Local forwards: also log in to the host they lead to, through the
    /// server, and connect from there. Last, as TOML wants of a table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<HostLogin>,
}

/// How to log in to the host a tunnel leads to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HostLogin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Its SSH port.
    #[serde(default = "ssh_port", skip_serializing_if = "is_ssh_port")]
    pub port: u16,
    /// A private key file tried first (`~/` is the home directory).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl SavedTunnel {
    /// The host logged in to behind the server, and how; only a local
    /// forward leads to one.
    pub fn second_login(&self) -> Option<(&str, &HostLogin)> {
        match (&self.forward, &self.login) {
            (Spec::Local { host, .. }, Some(login)) => Some((host, login)),
            _ => None,
        }
    }

    /// The forward to start on the connection. Logged in to the host it
    /// leads to, that host is `localhost`.
    pub fn spec(&self) -> Spec {
        let mut spec = self.forward.clone();
        if self.second_login().is_some()
            && let Spec::Local { host, .. } = &mut spec
        {
            *host = DEFAULT_BIND.to_owned();
        }
        spec
    }
}

fn ssh_port() -> u16 {
    22
}

fn is_ssh_port(port: &u16) -> bool {
    *port == 22
}

fn yes() -> bool {
    true
}

/// Split on `:` outside `[...]`, dropping the brackets.
fn split_colons(text: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut bracket = false;
    for c in text.chars() {
        match c {
            '[' if !bracket => bracket = true,
            ']' if bracket => bracket = false,
            ':' if !bracket => parts.push(String::new()),
            _ => parts.last_mut().expect("never empty").push(c),
        }
    }
    parts
}

/// SOCKS5 reply codes.
pub(crate) const SOCKS_OK: u8 = 0;
pub(crate) const SOCKS_FAILED: u8 = 1;
const SOCKS_BAD_COMMAND: u8 = 7;
const SOCKS_BAD_ADDRESS: u8 = 8;

fn socks_error(why: &str) -> Error {
    Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("SOCKS: {why}")))
}

/// The server side of a SOCKS5 greeting and CONNECT request (no
/// authentication): the host and port the client wants. Anything else is
/// answered with an error reply and refused.
pub(crate) async fn socks_request<S>(client: &mut S) -> Result<(String, u16), Error>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let [version, count] = read_array(client).await?;
    if version != 5 {
        return Err(socks_error("not SOCKS version 5"));
    }
    let mut methods = vec![0; usize::from(count)];
    client.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        client.write_all(&[5, 0xff]).await?;
        return Err(socks_error("the client wants authentication"));
    }
    client.write_all(&[5, 0]).await?;
    let [version, command, _, kind] = read_array(client).await?;
    if version != 5 {
        return Err(socks_error("not SOCKS version 5"));
    }
    let host = match kind {
        1 => std::net::Ipv4Addr::from(read_array::<4, _>(client).await?).to_string(),
        4 => std::net::Ipv6Addr::from(read_array::<16, _>(client).await?).to_string(),
        3 => {
            let [len] = read_array(client).await?;
            let mut name = vec![0; usize::from(len)];
            client.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| socks_error("the host name is not UTF-8"))?
        }
        _ => {
            socks_reply(client, SOCKS_BAD_ADDRESS).await?;
            return Err(socks_error("unknown address type"));
        }
    };
    let port = u16::from_be_bytes(read_array(client).await?);
    if command != 1 {
        socks_reply(client, SOCKS_BAD_COMMAND).await?;
        return Err(socks_error("only CONNECT is supported"));
    }
    Ok((host, port))
}

/// Answer a SOCKS5 request (`SOCKS_OK` or an error code); the bound
/// address is not known through SSH, so it is sent as 0.0.0.0:0.
pub(crate) async fn socks_reply<S: AsyncWrite + Unpin>(
    client: &mut S,
    code: u8,
) -> Result<(), Error> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    Ok(())
}

async fn read_array<const N: usize, S: AsyncRead + Unpin>(from: &mut S) -> Result<[u8; N], Error> {
    let mut buf = [0; N];
    from.read_exact(&mut buf).await?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A SOCKS5 client exchange: greeting, then `request`; the reply bytes.
    async fn ask(request: &[u8]) -> (Result<(String, u16), Error>, Vec<u8>) {
        let (mut near, mut far) = tokio::io::duplex(256);
        far.write_all(&[5, 2, 2, 0]).await.unwrap();
        far.write_all(request).await.unwrap();
        let asked = socks_request(&mut near).await;
        if asked.is_ok() {
            socks_reply(&mut near, SOCKS_OK).await.unwrap();
        }
        drop(near);
        let mut answer = Vec::new();
        far.read_to_end(&mut answer).await.unwrap();
        (asked, answer)
    }

    #[test]
    fn specs_read_and_write_like_openssh() {
        let local = |bind: &str, port, host: &str, host_port| Spec::Local {
            bind: bind.into(),
            port,
            host: host.into(),
            host_port,
        };
        assert_eq!("-L 8080:db:5432".parse(), Ok(local("localhost", 8080, "db", 5432)));
        assert_eq!("-L0.0.0.0:80:web:8080".parse(), Ok(local("0.0.0.0", 80, "web", 8080)));
        assert_eq!(Spec::parse('L', ":80:web:8080"), Ok(local("localhost", 80, "web", 8080)));
        assert_eq!(Spec::parse('L', "[::1]:80:[fe80::2]:22"), Ok(local("::1", 80, "fe80::2", 22)));
        let remote = Spec::parse('R', "9000:localhost:3000").unwrap();
        assert_eq!(remote.to_string(), "-R localhost:9000:localhost:3000");
        let socks: Spec = "-D 1080".parse().unwrap();
        assert_eq!(socks, Spec::Dynamic { bind: "localhost".into(), port: 1080 });
        assert_eq!(socks.to_string().parse(), Ok(socks));
        let v6 = local("::1", 80, "fe80::2", 22);
        assert_eq!(v6.to_string(), "-L [::1]:80:[fe80::2]:22");
        assert_eq!(v6.to_string().parse(), Ok(v6));
        for bad in ["-L 8080:db", "-L x:db:5432", "-L 8080::5432", "-D 70000", "-X 1", "8080"] {
            assert!(bad.parse::<Spec>().is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn localhost_is_both_loopback_addresses() {
        let listeners = bind_all("localhost:0").await.unwrap();
        let first = listeners[0].local_addr().unwrap();
        assert_eq!(first.ip(), Ipv4Addr::LOCALHOST);
        if let Some(second) = listeners.get(1) {
            let there = SocketAddr::from((Ipv6Addr::LOCALHOST, first.port()));
            assert_eq!(second.local_addr().unwrap(), there);
        }
        let taken = bind_all(&format!("localhost:{}", first.port())).await;
        assert!(taken.is_err(), "the port is in use");
        assert_eq!(bind_all("127.0.0.1:0").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn socks_requests_for_every_address_kind() {
        let ok = [5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        let (asked, answer) = ask(&[5, 1, 0, 1, 10, 0, 0, 7, 0, 80]).await;
        assert_eq!(asked.unwrap(), ("10.0.0.7".to_owned(), 80));
        assert_eq!(answer, ok);
        let (asked, _) = ask(&[
            5, 1, 0, 3, 11, b'e', b'x', b'a', b'm', b'p', b'l', b'e', b'.', b'o', b'r', b'g', 1,
            187,
        ])
        .await;
        assert_eq!(asked.unwrap(), ("example.org".to_owned(), 443));
        let mut v6 = vec![5, 1, 0, 4];
        v6.extend_from_slice(&std::net::Ipv6Addr::LOCALHOST.octets());
        v6.extend_from_slice(&[0, 22]);
        assert_eq!(ask(&v6).await.0.unwrap(), ("::1".to_owned(), 22));
        // BIND is refused with "command not supported".
        let (asked, answer) = ask(&[5, 2, 0, 1, 10, 0, 0, 7, 0, 80]).await;
        assert!(asked.is_err());
        assert_eq!(answer, [5, 0, 5, 7, 0, 1, 0, 0, 0, 0, 0, 0]);
        // A client that only offers user/password gets "no acceptable method".
        let (mut near, mut far) = tokio::io::duplex(64);
        far.write_all(&[5, 1, 2]).await.unwrap();
        assert!(socks_request(&mut near).await.is_err());
        drop(near);
        let mut answer = Vec::new();
        far.read_to_end(&mut answer).await.unwrap();
        assert_eq!(answer, [5, 0xff]);
    }

    #[tokio::test]
    async fn connections_are_carried_and_failures_counted() {
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let should_fail = fail.clone();
        let forward = listen("127.0.0.1:0", move |tcp, _peer| {
            let should_fail = should_fail.load(Ordering::Relaxed);
            async move {
                if should_fail {
                    return Err(Error::Io(std::io::ErrorKind::ConnectionRefused.into()));
                }
                // The far side: upper-cases what it reads.
                let (near, mut far) = tokio::io::duplex(64);
                tokio::spawn(async move {
                    let mut buf = [0; 5];
                    far.read_exact(&mut buf).await.unwrap();
                    far.write_all(&buf.to_ascii_uppercase()).await.unwrap();
                });
                Ok((tcp, near))
            }
        })
        .await
        .unwrap();
        let limit = Duration::from_secs(10);
        let mut tcp = TcpStream::connect(forward.local_addr()).await.unwrap();
        tcp.write_all(b"hello").await.unwrap();
        let mut back = [0; 5];
        tokio::time::timeout(limit, tcp.read_exact(&mut back)).await.unwrap().unwrap();
        assert_eq!(&back, b"HELLO");
        assert_eq!(forward.opened(), 1);
        fail.store(true, Ordering::Relaxed);
        let mut refused = TcpStream::connect(forward.local_addr()).await.unwrap();
        let mut rest = Vec::new();
        let read = tokio::time::timeout(limit, refused.read_to_end(&mut rest)).await.unwrap();
        assert_eq!(read.unwrap(), 0, "the connection is closed");
        assert_eq!(forward.failed(), 1);
    }
}
