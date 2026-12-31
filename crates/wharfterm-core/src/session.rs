//! The uniform session handle shared by all transports.

use std::pin::Pin;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

/// Messages from the UI to a transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Bytes to send to the remote side (keystrokes, pasted text).
    Data(Vec<u8>),
    /// The terminal was resized. Ignored by transports without a window size.
    Resize { cols: u16, rows: u16 },
    /// No more input will follow: half-close the sending direction where the
    /// transport supports it, and keep receiving.
    Eof,
    /// Send a break: a serial line held at space for [`BREAK_TIME`], Telnet's
    /// `IAC BRK`. Ignored by transports without one (SSH, raw TCP, shells).
    Break,
    /// Close the session.
    Close,
}

/// How long a serial break holds the line.
pub const BREAK_TIME: std::time::Duration = std::time::Duration::from_millis(250);

/// Sets (`true`) or clears (`false`) a break condition on the line `S`.
pub type LineBreak<S> = Box<dyn Fn(&S, bool) -> std::io::Result<()> + Send + Sync>;

/// Messages from a transport to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Bytes received from the remote side.
    Data(Vec<u8>),
    /// The session ended. This is always the last event.
    Closed(CloseReason),
}

/// Why a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// Closed cleanly by either side, with no exit status to report.
    Normal,
    /// The remote program (local shell, SSH command) exited with this status.
    Exit(u32),
    /// The session was lost to an error.
    Error(String),
}

const CHANNEL_CAPACITY: usize = 256;
const READ_BUFFER: usize = 16 * 1024;

/// UI-side handle of a running session.
#[derive(Debug)]
pub struct Session {
    input: mpsc::Sender<Input>,
    events: mpsc::Receiver<Event>,
}

/// Transport-side ends of a session's channels.
#[derive(Debug)]
pub struct Backend {
    pub input: mpsc::Receiver<Input>,
    pub events: mpsc::Sender<Event>,
}

impl Session {
    /// Create a connected `Session`/`Backend` pair for a new transport.
    pub fn channel() -> (Session, Backend) {
        let (input_tx, input_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let (event_tx, event_rx) = mpsc::channel(CHANNEL_CAPACITY);
        (
            Session { input: input_tx, events: event_rx },
            Backend { input: input_rx, events: event_tx },
        )
    }

    /// Run a session over any byte stream (TCP socket, serial port, ...).
    /// Must be called inside a Tokio runtime.
    pub fn from_stream<S>(stream: S) -> Session
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        Session::from_stream_with_break(stream, None)
    }

    /// [`Session::from_stream`] for a line that can send a break
    /// ([`Input::Break`]) through `line_break`.
    pub fn from_stream_with_break<S>(stream: S, line_break: Option<LineBreak<S>>) -> Session
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (session, backend) = Session::channel();
        tokio::spawn(pump(stream, backend, line_break));
        session
    }

    /// Send a break. See [`Input::Break`].
    pub async fn send_break(&self) -> bool {
        self.input.send(Input::Break).await.is_ok()
    }

    /// Send bytes to the remote side. Returns `false` if the session is gone.
    pub async fn send(&self, data: impl Into<Vec<u8>>) -> bool {
        self.input.send(Input::Data(data.into())).await.is_ok()
    }

    /// Tell the remote side the terminal size changed.
    pub async fn resize(&self, cols: u16, rows: u16) -> bool {
        self.input.send(Input::Resize { cols, rows }).await.is_ok()
    }

    /// Signal end of input while still receiving. See [`Input::Eof`].
    pub async fn eof(&self) -> bool {
        self.input.send(Input::Eof).await.is_ok()
    }

    /// Ask the transport to close. A `Closed` event follows.
    pub async fn close(&self) -> bool {
        self.input.send(Input::Close).await.is_ok()
    }

    /// A cloneable sender, for feeding input from other tasks or threads.
    pub fn input(&self) -> mpsc::Sender<Input> {
        self.input.clone()
    }

    /// Next event, or `None` once the transport has shut down.
    pub async fn next_event(&mut self) -> Option<Event> {
        self.events.recv().await
    }
}

/// A running session's bytes, borrowed for a file transfer (XMODEM and
/// such): the transfer reads and writes `stream`; whoever receives the
/// session's events pushes their data into `feed` while the transfer runs,
/// instead of showing it. Writes to `stream` go to the session as
/// [`Input::Data`].
#[derive(Debug)]
pub struct Borrowed {
    pub stream: tokio::io::DuplexStream,
    pub feed: mpsc::Sender<Vec<u8>>,
}

/// Borrow the session behind `input`. Must be called inside a Tokio
/// runtime. The bridge ends when `stream` is dropped, the feed is closed
/// or the session is gone.
pub fn borrow(input: mpsc::Sender<Input>) -> Borrowed {
    let (stream, theirs) = tokio::io::duplex(READ_BUFFER);
    let (feed, fed) = mpsc::channel(CHANNEL_CAPACITY);
    tokio::spawn(bridge(theirs, fed, input));
    Borrowed { stream, feed }
}

async fn bridge(
    mut theirs: tokio::io::DuplexStream,
    mut fed: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Input>,
) {
    let mut buf = vec![0u8; READ_BUFFER];
    loop {
        tokio::select! {
            read = theirs.read(&mut buf) => match read {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if input.send(Input::Data(buf[..n].to_vec())).await.is_err() {
                        return;
                    }
                }
            },
            data = fed.recv() => match data {
                Some(data) => {
                    if theirs.write_all(&data).await.is_err() {
                        return;
                    }
                }
                None => return,
            },
        }
    }
}

/// Hold a break on the line for [`BREAK_TIME`]. A failure becomes a note in
/// the output: the session itself is still fine.
async fn hold_break<S>(
    line: &mut Pin<Box<S>>,
    line_break: &LineBreak<S>,
    events: &mpsc::Sender<Event>,
) {
    let held = match line_break(line.as_ref().get_ref(), true) {
        Ok(()) => {
            tokio::time::sleep(BREAK_TIME).await;
            line_break(line.as_ref().get_ref(), false)
        }
        Err(e) => Err(e),
    };
    if let Err(e) = held {
        let note = format!("\r\n[wharfterm: break not sent: {e}]\r\n");
        let _ = events.send(Event::Data(note.into_bytes())).await;
    }
}

async fn pump<S>(stream: S, mut backend: Backend, line_break: Option<LineBreak<S>>)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    // Pinned so the halves can be joined again for a break.
    let (mut reader, mut writer) = tokio::io::split(Box::pin(stream));
    let mut buf = vec![0u8; READ_BUFFER];
    let reason = loop {
        tokio::select! {
            read = reader.read(&mut buf) => match read {
                Ok(0) => break CloseReason::Normal,
                Ok(n) => {
                    if backend.events.send(Event::Data(buf[..n].to_vec())).await.is_err() {
                        return; // UI dropped the session
                    }
                }
                Err(e) => break CloseReason::Error(e.to_string()),
            },
            input = backend.input.recv() => match input {
                Some(Input::Data(data)) => {
                    if let Err(e) = writer.write_all(&data).await {
                        break CloseReason::Error(e.to_string());
                    }
                }
                Some(Input::Eof) => {
                    if let Err(e) = writer.shutdown().await {
                        break CloseReason::Error(e.to_string());
                    }
                }
                Some(Input::Break) => {
                    if let Some(line_break) = &line_break {
                        // Bytes queued before the break go out first.
                        if let Err(e) = writer.flush().await {
                            break CloseReason::Error(e.to_string());
                        }
                        let mut line = reader.unsplit(writer);
                        hold_break(&mut line, line_break, &backend.events).await;
                        (reader, writer) = tokio::io::split(line);
                    }
                }
                Some(Input::Resize { .. }) => {}
                Some(Input::Close) | None => break CloseReason::Normal,
            },
        }
    };
    let _ = writer.shutdown().await;
    let _ = backend.events.send(Event::Closed(reason)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stream_round_trip_and_close() {
        let (local, mut remote) = tokio::io::duplex(64);
        let mut session = Session::from_stream(local);

        assert!(session.send("ping").await);
        let mut got = [0u8; 4];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"ping");

        remote.write_all(b"pong").await.unwrap();
        assert_eq!(session.next_event().await, Some(Event::Data(b"pong".to_vec())));

        assert!(session.resize(120, 40).await); // ignored by plain streams
        drop(remote);
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));
        assert_eq!(session.next_event().await, None);
    }

    #[tokio::test]
    async fn eof_half_closes_but_keeps_receiving() {
        let (local, mut remote) = tokio::io::duplex(64);
        let mut session = Session::from_stream(local);
        assert!(session.send("last").await);
        assert!(session.eof().await);

        let mut got = Vec::new();
        remote.read_to_end(&mut got).await.unwrap(); // returns only after EOF
        assert_eq!(got, b"last");

        remote.write_all(b"reply").await.unwrap();
        assert_eq!(session.next_event().await, Some(Event::Data(b"reply".to_vec())));
    }

    #[tokio::test]
    async fn breaks_are_held_after_earlier_bytes_or_reported() {
        use std::sync::{Arc, Mutex};

        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&calls);
        let line_break: LineBreak<tokio::io::DuplexStream> = Box::new(move |_, on| {
            seen.lock().unwrap().push(on);
            Ok(())
        });
        let (local, mut remote) = tokio::io::duplex(64);
        let session = Session::from_stream_with_break(local, Some(line_break));
        assert!(session.send("before").await);
        let started = std::time::Instant::now();
        assert!(session.send_break().await);
        assert!(session.send("after").await);
        let mut got = [0u8; 11];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"beforeafter");
        assert!(started.elapsed() >= BREAK_TIME);
        assert_eq!(*calls.lock().unwrap(), [true, false]);

        let refused: LineBreak<_> = Box::new(|_, _| Err(std::io::Error::other("no break here")));
        let (local, _remote) = tokio::io::duplex(64);
        let mut session = Session::from_stream_with_break(local, Some(refused));
        assert!(session.send_break().await);
        let Some(Event::Data(note)) = session.next_event().await else { panic!("no note") };
        assert!(String::from_utf8(note).unwrap().contains("no break here"));

        // Without a line the break is ignored.
        let (local, mut remote) = tokio::io::duplex(64);
        let session = Session::from_stream(local);
        assert!(session.send_break().await);
        assert!(session.send("x").await);
        let mut got = [0u8; 1];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"x");
    }

    /// An XMODEM send over a borrowed session reaches the far side whole;
    /// the "UI" here forwards the session's data into the feed.
    #[tokio::test]
    async fn borrowed_session_carries_a_transfer() {
        let (local, mut remote) = tokio::io::duplex(64);
        let mut session = Session::from_stream(local);
        let mut borrowed = borrow(session.input());
        let feed = borrowed.feed.clone();
        tokio::spawn(async move {
            while let Some(Event::Data(data)) = session.next_event().await {
                if feed.send(data).await.is_err() {
                    break;
                }
            }
        });
        let data: Vec<u8> = (0..1000u32).map(|i| (i % 7) as u8).collect();
        let far = async {
            let mut out = Vec::new();
            crate::xmodem::receive(&mut remote, &mut out, |_| {}).await.unwrap();
            out
        };
        let mut reader = &data[..];
        let sent = crate::xmodem::send(&mut borrowed.stream, &mut reader, |_| {});
        let (sent, out) = tokio::join!(sent, far);
        assert_eq!(sent.unwrap(), 1000);
        assert_eq!(&out[..1000], &data[..]);
    }

    #[tokio::test]
    async fn close_request_ends_session() {
        let (local, _remote) = tokio::io::duplex(64);
        let mut session = Session::from_stream(local);
        assert!(session.close().await);
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));
    }
}
