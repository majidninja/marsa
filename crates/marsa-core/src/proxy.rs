//! Proxies for outgoing TCP connections: SOCKS5 (RFC 1928) and HTTP
//! `CONNECT`. No proxy authentication yet: a proxy that asks for it is
//! refused with a clear error.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::transport::tcp::open_stream;
use crate::{Error, Result};

/// The kind of proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Socks5,
    Http,
}

impl Kind {
    fn scheme(self) -> &'static str {
        match self {
            Kind::Socks5 => "socks5",
            Kind::Http => "http",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Kind::Socks5 => 1080,
            Kind::Http => 8080,
        }
    }
}

/// A proxy to connect through, written `socks5://host[:port]` or
/// `http://host[:port]` (IPv6 addresses in brackets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proxy {
    pub kind: Kind,
    pub host: String,
    pub port: u16,
}

impl FromStr for Proxy {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Proxy, String> {
        let text = text.trim();
        let invalid =
            || format!("invalid proxy {text:?}: use socks5://host:port or http://host:port");
        let (scheme, rest) = text.split_once("://").ok_or_else(invalid)?;
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "socks5" | "socks5h" => Kind::Socks5,
            "http" => Kind::Http,
            _ => return Err(invalid()),
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        let (host, port) = match rest.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed.split_once(']').ok_or_else(invalid)?;
                let port = match after {
                    "" => None,
                    _ => Some(after.strip_prefix(':').ok_or_else(invalid)?),
                };
                (host, port)
            }
            None => match rest.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') => (host, Some(port)),
                _ => (rest, None),
            },
        };
        let port = match port {
            None => kind.default_port(),
            Some(port) => port.parse().ok().filter(|&port| port != 0).ok_or_else(invalid)?,
        };
        if host.is_empty() || host.contains(['/', '@', ' ']) {
            return Err(invalid());
        }
        Ok(Proxy { kind, host: host.to_owned(), port })
    }
}

impl fmt::Display for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.kind.scheme(), authority(&self.host, self.port))
    }
}

/// Stored in profiles as its text, `socks5://host:port`.
impl serde::Serialize for Proxy {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Proxy {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Proxy, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// `host:port`, with an IPv6 host in brackets.
fn authority(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

/// Connect to `host:port` through `proxy`. `timeout` covers the connection
/// to the proxy and, again, the proxy's answer.
pub async fn connect(proxy: &Proxy, host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let mut stream = open_stream(&proxy.host, proxy.port, timeout).await?;
    tokio::time::timeout(timeout, handshake(&mut stream, proxy.kind, host, port))
        .await
        .map_err(|_| Error::Timeout(format!("proxy {proxy}")))??;
    Ok(stream)
}

/// Ask the proxy at the other end of `stream` to connect to `host:port`.
/// On success the stream carries the connection, and nothing after the
/// proxy's answer has been read from it.
pub async fn handshake<S>(stream: &mut S, kind: Kind, host: &str, port: u16) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    match kind {
        Kind::Socks5 => socks5(stream, host, port).await,
        Kind::Http => http(stream, host, port).await,
    }
}

fn proxy_error(why: impl fmt::Display) -> Error {
    Error::Proxy(why.to_string())
}

async fn socks5<S>(stream: &mut S, host: &str, port: u16) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Greeting: version 5, one method, "no authentication".
    stream.write_all(&[5, 1, 0]).await?;
    let mut answer = [0; 2];
    stream.read_exact(&mut answer).await?;
    match answer {
        [5, 0] => {}
        [5, _] => return Err(proxy_error("the SOCKS5 proxy wants authentication")),
        _ => return Err(proxy_error("not a SOCKS5 proxy")),
    }
    let mut request = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            request.push(1);
            request.extend(ip.octets());
        }
        Ok(IpAddr::V6(ip)) => {
            request.push(4);
            request.extend(ip.octets());
        }
        Err(_) => {
            let len = u8::try_from(host.len())
                .map_err(|_| proxy_error("host name too long for SOCKS5"))?;
            request.extend([3, len]);
            request.extend(host.as_bytes());
        }
    }
    request.extend(port.to_be_bytes());
    stream.write_all(&request).await?;

    let mut reply = [0; 4];
    stream.read_exact(&mut reply).await?;
    if reply[0] != 5 {
        return Err(proxy_error("not a SOCKS5 proxy"));
    }
    if reply[1] != 0 {
        return Err(proxy_error(format!(
            "SOCKS5 proxy cannot reach {}: {}",
            authority(host, port),
            socks_reason(reply[1])
        )));
    }
    // The bound address, which is of no use here.
    let len = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0];
            stream.read_exact(&mut len).await?;
            usize::from(len[0])
        }
        _ => return Err(proxy_error("bad SOCKS5 reply")),
    };
    let mut bound = vec![0; len + 2];
    stream.read_exact(&mut bound).await?;
    Ok(())
}

/// The meaning of a SOCKS5 reply code.
fn socks_reason(code: u8) -> &'static str {
    match code {
        1 => "general failure",
        2 => "not allowed by its rules",
        3 => "network unreachable",
        4 => "host unreachable",
        5 => "connection refused",
        6 => "TTL expired",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "unknown error",
    }
}

/// The most header bytes read from an HTTP proxy's answer.
const MAX_HTTP_HEADER: usize = 16 * 1024;

async fn http<S>(stream: &mut S, host: &str, port: u16) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let target = authority(host, port);
    let request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    // One byte at a time: what follows the header belongs to the connection.
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= MAX_HTTP_HEADER {
            return Err(proxy_error("the HTTP proxy's answer is too long"));
        }
        let mut byte = [0];
        if stream.read(&mut byte).await? == 0 {
            return Err(proxy_error("the HTTP proxy closed the connection"));
        }
        header.push(byte[0]);
    }
    let header = String::from_utf8_lossy(&header);
    let status = header.lines().next().unwrap_or_default();
    let code = status.split_whitespace().nth(1);
    if !status.starts_with("HTTP/1.") || code.is_none() {
        return Err(proxy_error("not an HTTP proxy"));
    }
    if code.is_some_and(|code| code.starts_with('2')) {
        Ok(())
    } else {
        Err(proxy_error(format!("HTTP proxy refused {target}: {status}")))
    }
}

/// A SOCKS5 proxy on loopback for tests elsewhere in the crate.
#[cfg(test)]
pub(crate) mod test_proxy {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::net::{TcpListener, TcpStream};

    use crate::tunnel::{SOCKS_FAILED, SOCKS_OK, socks_reply, socks_request};

    /// Start the proxy; its port and how many connections it relayed.
    pub(crate) async fn start() -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let used = Arc::new(AtomicUsize::new(0));
        let counter = used.clone();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let counter = counter.clone();
                tokio::spawn(async move {
                    let Ok((host, port)) = socks_request(&mut client).await else { return };
                    let Ok(mut server) = TcpStream::connect((host.as_str(), port)).await else {
                        let _ = socks_reply(&mut client, SOCKS_FAILED).await;
                        return;
                    };
                    counter.fetch_add(1, Ordering::SeqCst);
                    if socks_reply(&mut client, SOCKS_OK).await.is_ok() {
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                    }
                });
            }
        });
        (port, used)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::{SOCKS_FAILED, SOCKS_OK, socks_reply, socks_request};
    use tokio::io::{DuplexStream, duplex};
    use tokio::net::TcpListener;

    const LIMIT: Duration = Duration::from_secs(5);

    /// Run `handshake` against a SOCKS5 server that answers `code`, then
    /// sends "hi"; what the server was asked and what the client read.
    async fn through_socks(host: &str, code: u8) -> (Result<String>, (String, u16)) {
        let (mut near, mut far) = duplex(512);
        let server = tokio::spawn(async move {
            let asked = socks_request(&mut far).await.unwrap();
            socks_reply(&mut far, code).await.unwrap();
            far.write_all(b"hi").await.unwrap();
            asked
        });
        let read = async {
            handshake(&mut near, Kind::Socks5, host, 22).await?;
            let mut hi = [0; 2];
            near.read_exact(&mut hi).await?;
            Ok(String::from_utf8_lossy(&hi).into_owned())
        };
        let read = tokio::time::timeout(LIMIT, read).await.unwrap();
        (read, server.await.unwrap())
    }

    #[tokio::test]
    async fn socks5_for_every_address_kind() {
        for host in ["db.internal.test", "192.0.2.7", "2001:db8::1"] {
            let (read, asked) = through_socks(host, SOCKS_OK).await;
            assert_eq!(read.unwrap(), "hi", "{host}");
            assert_eq!(asked, (host.to_owned(), 22));
        }
    }

    #[tokio::test]
    async fn socks5_refusals_are_explained() {
        let (read, _) = through_socks("db.test", SOCKS_FAILED).await;
        let message = read.unwrap_err().to_string();
        assert!(message.contains("db.test:22") && message.contains("general failure"), "{message}");

        // A proxy that only takes a user name and password.
        let (mut near, mut far) = duplex(64);
        tokio::spawn(async move {
            let mut greeting = [0; 3];
            far.read_exact(&mut greeting).await.unwrap();
            far.write_all(&[5, 0xff]).await.unwrap();
        });
        let refused = handshake(&mut near, Kind::Socks5, "db.test", 22).await;
        assert!(refused.unwrap_err().to_string().contains("authentication"));
    }

    /// An HTTP proxy that reads the request, answers `answer` and closes;
    /// the request it read.
    fn http_proxy(mut far: DuplexStream, answer: &'static str) -> tokio::task::JoinHandle<String> {
        tokio::spawn(async move {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                far.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
            }
            far.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        })
    }

    #[tokio::test]
    async fn http_connect_leaves_the_data_after_the_header() {
        let (mut near, far) = duplex(512);
        let answer = "HTTP/1.1 200 Connection established\r\nVia: test\r\n\r\nSSH-2.0-x";
        let proxy = http_proxy(far, answer);
        handshake(&mut near, Kind::Http, "2001:db8::1", 22).await.unwrap();
        let mut rest = String::new();
        near.read_to_string(&mut rest).await.unwrap();
        assert_eq!(rest, "SSH-2.0-x");
        let request = proxy.await.unwrap();
        assert_eq!(request, "CONNECT [2001:db8::1]:22 HTTP/1.1\r\nHost: [2001:db8::1]:22\r\n\r\n");
    }

    #[tokio::test]
    async fn http_refusals_are_explained() {
        let cases = [
            ("HTTP/1.1 407 Proxy Authentication Required\r\n\r\n", "407"),
            ("SSH-2.0-OpenSSH\r\n\r\n", "not an HTTP proxy"),
            ("HTTP/1.1 200 OK\r\n", "closed"),
        ];
        for (answer, expected) in cases {
            let (mut near, far) = duplex(512);
            let _proxy = http_proxy(far, answer);
            let result = tokio::time::timeout(LIMIT, handshake(&mut near, Kind::Http, "h", 22));
            let message = result.await.unwrap().unwrap_err().to_string();
            assert!(message.contains(expected), "{message}");
        }
    }

    #[tokio::test]
    async fn connect_over_loopback_and_time_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            // The first client gets a working proxy, the second no answer.
            let (mut socket, _) = listener.accept().await.unwrap();
            socks_request(&mut socket).await.unwrap();
            socks_reply(&mut socket, SOCKS_OK).await.unwrap();
            socket.write_all(b"ok").await.unwrap();
            let (_silent, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let proxy: Proxy = format!("socks5://127.0.0.1:{port}").parse().unwrap();
        let mut stream = connect(&proxy, "target.test", 22, LIMIT).await.unwrap();
        let mut ok = [0; 2];
        stream.read_exact(&mut ok).await.unwrap();
        assert_eq!(&ok, b"ok");
        let silent = connect(&proxy, "target.test", 22, Duration::from_millis(200)).await;
        assert!(matches!(silent, Err(Error::Timeout(_))), "{silent:?}");
    }

    #[test]
    fn proxies_read_and_write() {
        let proxy = |kind, host: &str, port| Proxy { kind, host: host.into(), port };
        assert_eq!("socks5://gw.test".parse(), Ok(proxy(Kind::Socks5, "gw.test", 1080)));
        assert_eq!(" HTTP://gw.test:3128/ ".parse(), Ok(proxy(Kind::Http, "gw.test", 3128)));
        assert_eq!("socks5h://[::1]:9050".parse(), Ok(proxy(Kind::Socks5, "::1", 9050)));
        assert_eq!("http://[::1]".parse(), Ok(proxy(Kind::Http, "::1", 8080)));
        for text in ["socks5://gw.test:1080", "http://[2001:db8::1]:3128"] {
            assert_eq!(text.parse::<Proxy>().unwrap().to_string(), text);
        }
        for bad in ["gw.test:1080", "socks4://gw", "http://", "http://gw:0", "http://gw:x"] {
            assert!(bad.parse::<Proxy>().is_err(), "{bad}");
        }
        for bad in ["http://[::1", "http://[::1]x", "http://u@gw", "socks5://gw/path"] {
            assert!(bad.parse::<Proxy>().is_err(), "{bad}");
        }
    }
}
