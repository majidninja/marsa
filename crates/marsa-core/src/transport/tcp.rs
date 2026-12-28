//! Raw TCP: bytes in, bytes out, no protocol on top.

use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};
use tokio::net::TcpStream;

use crate::proxy::Proxy;
use crate::{Error, Result, Session};

/// Idle time before the system starts probing a quiet TCP connection.
pub const KEEPALIVE_IDLE: Duration = Duration::from_secs(30);
/// Time between unanswered probes; the system gives up after its own count
/// of them (9 on Linux, 10 on Windows, 8 on macOS).
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);

/// Connect to `host:port` and start a session over the socket.
pub async fn connect(host: &str, port: u16, timeout: Duration) -> Result<Session> {
    connect_via(None, host, port, timeout).await
}

/// Like [`connect`], through `proxy` when there is one.
pub async fn connect_via(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<Session> {
    Ok(Session::from_stream(open_via(proxy, host, port, timeout).await?))
}

/// A connection to `host:port` for a desktop to run over.
pub async fn wire(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<Box<dyn crate::desktop::Wire>> {
    Ok(Box::new(open_via(proxy, host, port, timeout).await?))
}

/// [`open_stream`], or the same through `proxy` when there is one.
pub(crate) async fn open_via(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    match proxy {
        Some(proxy) => crate::proxy::connect(proxy, host, port, timeout).await,
        None => open_stream(host, port, timeout).await,
    }
}

/// A TCP connection to `host:port` set up for interactive use: no delay for
/// small writes, and keep-alive probes so that a peer that vanished (cable
/// pulled, NAT entry expired) ends the session with an error.
pub(crate) async fn open_stream(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let stream = tokio::time::timeout(timeout, TcpStream::connect((host, port)))
        .await
        .map_err(|_| Error::Timeout(format!("{host}:{port}")))??;
    stream.set_nodelay(true)?; // interactive traffic: latency over throughput
    let keepalive = TcpKeepalive::new().with_time(KEEPALIVE_IDLE).with_interval(KEEPALIVE_INTERVAL);
    SockRef::from(&stream).set_tcp_keepalive(&keepalive)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CloseReason, Event};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn talks_to_an_echo_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 5];
            socket.read_exact(&mut buf).await.unwrap();
            socket.write_all(&buf).await.unwrap();
        });

        let mut session = connect("127.0.0.1", port, Duration::from_secs(5)).await.unwrap();
        assert!(session.send("hello").await);
        assert_eq!(session.next_event().await, Some(Event::Data(b"hello".to_vec())));
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));
    }

    #[tokio::test]
    async fn talks_through_a_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"banner").await.unwrap();
        });
        let (proxy_port, used) = crate::proxy::test_proxy::start().await;
        let proxy = format!("socks5://127.0.0.1:{proxy_port}").parse().unwrap();
        let connecting = connect_via(Some(&proxy), "127.0.0.1", port, Duration::from_secs(5));
        let mut session = connecting.await.unwrap();
        assert_eq!(session.next_event().await, Some(Event::Data(b"banner".to_vec())));
        assert_eq!(used.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn streams_have_keepalive_and_no_delay() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let stream = open_stream("127.0.0.1", port, Duration::from_secs(5)).await.unwrap();
        assert!(SockRef::from(&stream).keepalive().unwrap());
        assert!(stream.nodelay().unwrap());
    }

    #[tokio::test]
    async fn refused_connection_is_an_error() {
        // A socket that is bound but never listens: its port refuses
        // connections and cannot be handed to another test meanwhile.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let port = socket.local_addr().unwrap().port();
        assert!(connect("127.0.0.1", port, Duration::from_secs(5)).await.is_err());
    }
}
