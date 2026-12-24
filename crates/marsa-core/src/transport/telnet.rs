//! Telnet (RFC 854): option negotiation as a filter over a byte stream.
//!
//! [`Filter`] is the protocol with no I/O: it separates commands from data,
//! answers option requests and escapes outgoing bytes. [`over_stream`] runs a
//! session through it.
//!
//! Options: ECHO and SGA are accepted from the server; NAWS (window size) and
//! TTYPE (terminal type) are enabled when the server asks. Everything else is
//! refused. Nothing is offered before the server asks, so a server that is
//! not really Telnet sees no stray command bytes.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::proxy::Proxy;
use crate::session::Backend;
use crate::{CloseReason, Event, Input, Result, Session};

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const BRK: u8 = 243;

const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;

const TTYPE_IS: u8 = 0;
const TTYPE_SEND: u8 = 1;

const CR: u8 = b'\r';
const LF: u8 = b'\n';
const NUL: u8 = 0;

/// Longest subnegotiation kept; the rest of an oversized one is dropped.
const MAX_SUBNEGOTIATION: usize = 256;
const READ_BUFFER: usize = 16 * 1024;

/// What a Telnet session tells the server about the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelnetOptions {
    /// Terminal type reported through TTYPE, e.g. `xterm-256color`.
    pub term_type: String,
    pub cols: u16,
    pub rows: u16,
}

impl Default for TelnetOptions {
    fn default() -> Self {
        TelnetOptions { term_type: "xterm-256color".into(), cols: 80, rows: 24 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Data,
    Iac,
    Negotiate(u8),
    Sub,
    SubIac,
}

/// The Telnet protocol state of one connection, without any I/O.
#[derive(Debug)]
pub struct Filter {
    state: State,
    after_cr: bool,
    sub: Vec<u8>,
    term_type: Vec<u8>,
    cols: u16,
    rows: u16,
    echo: bool,
    sga: bool,
    naws: bool,
    ttype: bool,
}

impl Filter {
    pub fn new(options: &TelnetOptions) -> Filter {
        Filter {
            state: State::Data,
            after_cr: false,
            sub: Vec::new(),
            // Printable ASCII only: the name goes on the wire unescaped.
            term_type: options.term_type.bytes().filter(u8::is_ascii_graphic).collect(),
            cols: options.cols,
            rows: options.rows,
            echo: false,
            sga: false,
            naws: false,
            ttype: false,
        }
    }

    /// True once the server has taken over echoing (it sent WILL ECHO).
    pub fn remote_echo(&self) -> bool {
        self.echo
    }

    /// Process bytes from the server: terminal data is appended to `data`,
    /// answers to be sent back to the server are appended to `reply`.
    /// Commands may be split across calls at any byte.
    pub fn receive(&mut self, input: &[u8], data: &mut Vec<u8>, reply: &mut Vec<u8>) {
        for &byte in input {
            self.state = match self.state {
                State::Data => match byte {
                    IAC => State::Iac,
                    // The network form of a bare carriage return is CR NUL.
                    NUL if self.after_cr => {
                        self.after_cr = false;
                        State::Data
                    }
                    _ => {
                        self.after_cr = byte == CR;
                        data.push(byte);
                        State::Data
                    }
                },
                State::Iac => match byte {
                    IAC => {
                        self.after_cr = false;
                        data.push(IAC);
                        State::Data
                    }
                    WILL | WONT | DO | DONT => State::Negotiate(byte),
                    SB => {
                        self.sub.clear();
                        State::Sub
                    }
                    _ => State::Data, // NOP, GA, ...: nothing to do
                },
                State::Negotiate(command) => {
                    self.negotiate(command, byte, reply);
                    State::Data
                }
                State::Sub => match byte {
                    IAC => State::SubIac,
                    _ => {
                        self.push_sub(byte);
                        State::Sub
                    }
                },
                State::SubIac => match byte {
                    SE => {
                        self.subnegotiation(reply);
                        State::Data
                    }
                    IAC => {
                        self.push_sub(IAC);
                        State::Sub
                    }
                    _ => State::Sub,
                },
            };
        }
    }

    /// Escape bytes typed by the user for the wire: IAC is doubled and a
    /// carriage return not followed by a line feed becomes CR NUL.
    pub fn encode(data: &[u8], out: &mut Vec<u8>) {
        for (i, &byte) in data.iter().enumerate() {
            out.push(byte);
            if byte == IAC {
                out.push(IAC);
            } else if byte == CR && data.get(i + 1) != Some(&LF) {
                out.push(NUL);
            }
        }
    }

    /// Record a new window size; the NAWS message is appended to `reply` if
    /// the server asked for window sizes.
    pub fn resize(&mut self, cols: u16, rows: u16, reply: &mut Vec<u8>) {
        self.cols = cols;
        self.rows = rows;
        if self.naws {
            self.push_naws(reply);
        }
    }

    fn negotiate(&mut self, command: u8, option: u8, reply: &mut Vec<u8>) {
        let wanted = matches!(command, WILL | DO);
        // WILL/WONT is about the server's side and is answered with DO/DONT;
        // DO/DONT is about ours and is answered with WILL/WONT.
        let (yes, no) = if matches!(command, WILL | WONT) { (DO, DONT) } else { (WILL, WONT) };
        let flag = match (yes, option) {
            (DO, ECHO) => Some(&mut self.echo),
            (DO, SGA) => Some(&mut self.sga),
            (WILL, NAWS) => Some(&mut self.naws),
            (WILL, TTYPE) => Some(&mut self.ttype),
            _ => None,
        };
        match flag {
            Some(flag) if *flag != wanted => {
                *flag = wanted;
                reply.extend([IAC, if wanted { yes } else { no }, option]);
            }
            // Already in the requested state: answering again could loop.
            Some(_) => {}
            None if wanted => reply.extend([IAC, no, option]),
            None => {}
        }
        if command == DO && option == NAWS {
            self.push_naws(reply);
        }
    }

    fn push_sub(&mut self, byte: u8) {
        if self.sub.len() < MAX_SUBNEGOTIATION {
            self.sub.push(byte);
        }
    }

    fn subnegotiation(&mut self, reply: &mut Vec<u8>) {
        if self.ttype && self.sub == [TTYPE, TTYPE_SEND] {
            reply.extend([IAC, SB, TTYPE, TTYPE_IS]);
            reply.extend(&self.term_type);
            reply.extend([IAC, SE]);
        }
    }

    fn push_naws(&self, reply: &mut Vec<u8>) {
        reply.extend([IAC, SB, NAWS]);
        for byte in self.cols.to_be_bytes().into_iter().chain(self.rows.to_be_bytes()) {
            if byte == IAC {
                reply.push(IAC);
            }
            reply.push(byte);
        }
        reply.extend([IAC, SE]);
    }
}

/// Connect to a Telnet server at `host:port`.
pub async fn connect(
    host: &str,
    port: u16,
    timeout: Duration,
    options: TelnetOptions,
) -> Result<Session> {
    connect_via(None, host, port, timeout, options).await
}

/// Like [`connect`], through `proxy` when there is one.
pub async fn connect_via(
    proxy: Option<&Proxy>,
    host: &str,
    port: u16,
    timeout: Duration,
    options: TelnetOptions,
) -> Result<Session> {
    let stream = super::tcp::open_via(proxy, host, port, timeout).await?;
    Ok(over_stream(stream, options))
}

/// Run a Telnet session over any byte stream. Must be called inside a Tokio
/// runtime.
pub fn over_stream<S>(stream: S, options: TelnetOptions) -> Session
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (session, backend) = Session::channel();
    tokio::spawn(pump(stream, Filter::new(&options), backend));
    session
}

async fn pump<S>(stream: S, mut filter: Filter, mut backend: Backend)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut buf = vec![0u8; READ_BUFFER];
    let mut sending = true;
    let reason = loop {
        let mut out = Vec::new();
        tokio::select! {
            read = reader.read(&mut buf) => match read {
                Ok(0) => break CloseReason::Normal,
                Ok(n) => {
                    let mut data = Vec::new();
                    filter.receive(&buf[..n], &mut data, &mut out);
                    if !data.is_empty() && backend.events.send(Event::Data(data)).await.is_err() {
                        return; // UI dropped the session
                    }
                }
                Err(e) => break CloseReason::Error(e.to_string()),
            },
            input = backend.input.recv() => match input {
                Some(Input::Data(data)) => Filter::encode(&data, &mut out),
                Some(Input::Resize { cols, rows }) => filter.resize(cols, rows, &mut out),
                Some(Input::Break) => out.extend([IAC, BRK]),
                Some(Input::Eof) => {
                    sending = false;
                    if let Err(e) = writer.shutdown().await {
                        break CloseReason::Error(e.to_string());
                    }
                }
                Some(Input::Close) | None => break CloseReason::Normal,
            },
        }
        // After `Eof` the sending direction is closed: answers to the server
        // are dropped then, since writing them would fail the session.
        if sending && let Err(e) = writer.write_all(&out).await {
            break CloseReason::Error(e.to_string());
        }
    };
    let _ = writer.shutdown().await;
    let _ = backend.events.send(Event::Closed(reason)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter() -> Filter {
        Filter::new(&TelnetOptions { term_type: "vt100".into(), cols: 80, rows: 24 })
    }

    /// Feed `input` in one call; returns (terminal data, reply to server).
    fn feed(filter: &mut Filter, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut data, mut reply) = (Vec::new(), Vec::new());
        filter.receive(input, &mut data, &mut reply);
        (data, reply)
    }

    #[test]
    fn data_passes_and_escaped_iac_is_one_byte() {
        let mut f = filter();
        assert_eq!(feed(&mut f, b"login: "), (b"login: ".to_vec(), vec![]));
        assert_eq!(feed(&mut f, &[b'a', IAC, IAC, b'b']), (vec![b'a', IAC, b'b'], vec![]));
    }

    #[test]
    fn server_options_echo_and_sga_are_accepted_once() {
        let mut f = filter();
        let (data, reply) = feed(&mut f, &[IAC, WILL, ECHO, IAC, WILL, SGA]);
        assert!(data.is_empty());
        assert_eq!(reply, [IAC, DO, ECHO, IAC, DO, SGA]);
        assert!(f.remote_echo());
        // Repeating the current state gets no answer (no negotiation loop).
        assert_eq!(feed(&mut f, &[IAC, WILL, ECHO]).1, [0u8; 0]);
        assert_eq!(feed(&mut f, &[IAC, WONT, ECHO]).1, [IAC, DONT, ECHO]);
        assert!(!f.remote_echo());
        assert_eq!(feed(&mut f, &[IAC, WONT, ECHO]).1, [0u8; 0]);
    }

    #[test]
    fn unsupported_options_are_refused() {
        let mut f = filter();
        assert_eq!(feed(&mut f, &[IAC, WILL, 42]).1, [IAC, DONT, 42]);
        assert_eq!(feed(&mut f, &[IAC, DO, 42]).1, [IAC, WONT, 42]);
        // We never echo for the server, and it cannot report our window.
        assert_eq!(feed(&mut f, &[IAC, DO, ECHO]).1, [IAC, WONT, ECHO]);
        assert_eq!(feed(&mut f, &[IAC, WILL, NAWS]).1, [IAC, DONT, NAWS]);
        // Refusals of things that are already off need no answer.
        assert_eq!(feed(&mut f, &[IAC, WONT, 42, IAC, DONT, 42, IAC, DONT, NAWS]).1, [0u8; 0]);
    }

    #[test]
    fn window_size_is_sent_when_asked_and_on_resize() {
        let mut f = filter();
        let mut reply = Vec::new();
        f.resize(100, 30, &mut reply);
        assert!(reply.is_empty(), "no NAWS before the server asks");

        let (_, reply) = feed(&mut f, &[IAC, DO, NAWS]);
        assert_eq!(reply, [IAC, WILL, NAWS, IAC, SB, NAWS, 0, 100, 0, 30, IAC, SE]);

        // 255 columns: the byte equal to IAC is doubled inside the message.
        let mut reply = Vec::new();
        f.resize(255, 0x0102, &mut reply);
        assert_eq!(reply, [IAC, SB, NAWS, 0, IAC, IAC, 1, 2, IAC, SE]);

        assert_eq!(feed(&mut f, &[IAC, DONT, NAWS]).1, [IAC, WONT, NAWS]);
        let mut reply = Vec::new();
        f.resize(80, 24, &mut reply);
        assert!(reply.is_empty());
    }

    #[test]
    fn terminal_type_is_reported_after_negotiation() {
        let mut f = filter();
        let send = [IAC, SB, TTYPE, TTYPE_SEND, IAC, SE];
        assert_eq!(feed(&mut f, &send).1, [0u8; 0], "not agreed yet");
        assert_eq!(feed(&mut f, &[IAC, DO, TTYPE]).1, [IAC, WILL, TTYPE]);
        let mut expected = vec![IAC, SB, TTYPE, TTYPE_IS];
        expected.extend(b"vt100");
        expected.extend([IAC, SE]);
        assert_eq!(feed(&mut f, &send).1, expected);
    }

    #[test]
    fn commands_split_across_reads_and_mixed_with_data() {
        let mut f = filter();
        let input = [b'a', IAC, WILL, ECHO, b'b', IAC, SB, 99, 1, IAC, IAC, 2, IAC, SE, b'c'];
        let (whole_data, whole_reply) = feed(&mut filter(), &input);
        assert_eq!(whole_data, b"abc");
        assert_eq!(whole_reply, [IAC, DO, ECHO]);

        let (mut data, mut reply) = (Vec::new(), Vec::new());
        for byte in input {
            f.receive(&[byte], &mut data, &mut reply);
        }
        assert_eq!((data, reply), (whole_data, whole_reply));
    }

    #[test]
    fn other_commands_are_dropped() {
        let mut f = filter();
        let (data, reply) = feed(&mut f, &[b'x', IAC, 249, b'y', IAC, 241, b'z']); // GA, NOP
        assert_eq!(data, b"xyz");
        assert!(reply.is_empty());
    }

    #[test]
    fn carriage_return_forms() {
        let mut f = filter();
        assert_eq!(feed(&mut f, b"a\r\0b\r\nc\0").0, b"a\rb\r\nc\0");
        // CR and its NUL in different reads.
        assert_eq!(feed(&mut f, b"x\r").0, b"x\r");
        assert_eq!(feed(&mut f, b"\0y").0, b"y");

        let mut out = Vec::new();
        Filter::encode(&[b'l', b's', CR, IAC, CR, LF], &mut out);
        assert_eq!(out, [b'l', b's', CR, NUL, IAC, IAC, CR, LF]);
    }

    #[tokio::test]
    async fn session_negotiates_and_escapes_over_a_stream() {
        let (local, mut remote) = tokio::io::duplex(256);
        let options = TelnetOptions { term_type: "vt100".into(), cols: 120, rows: 40 };
        let mut session = over_stream(local, options);

        remote.write_all(&[IAC, DO, NAWS, b'h', b'i']).await.unwrap();
        assert_eq!(session.next_event().await, Some(Event::Data(b"hi".to_vec())));
        let mut got = [0u8; 12];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [IAC, WILL, NAWS, IAC, SB, NAWS, 0, 120, 0, 40, IAC, SE]);

        assert!(session.send(vec![b'a', IAC, CR]).await);
        let mut got = [0u8; 5];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [b'a', IAC, IAC, CR, NUL]);

        assert!(session.resize(132, 50).await);
        let mut got = [0u8; 9];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [IAC, SB, NAWS, 0, 132, 0, 50, IAC, SE]);

        assert!(session.send_break().await);
        let mut got = [0u8; 2];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [IAC, BRK]);

        // A read holding only commands produces no empty data event.
        remote.write_all(&[IAC, WILL, ECHO]).await.unwrap();
        let mut got = [0u8; 3];
        remote.read_exact(&mut got).await.unwrap();
        assert_eq!(got, [IAC, DO, ECHO]);

        drop(remote);
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));
    }

    #[tokio::test]
    async fn requests_arriving_after_eof_do_not_break_the_session() {
        let (local, mut remote) = tokio::io::duplex(256);
        let mut session = over_stream(local, TelnetOptions::default());
        assert!(session.eof().await);
        let mut rest = Vec::new();
        remote.read_to_end(&mut rest).await.unwrap(); // returns once half-closed
        assert!(rest.is_empty());

        // The answer cannot be sent any more; the data must still arrive.
        remote.write_all(&[IAC, DO, NAWS, b'o', b'k']).await.unwrap();
        assert_eq!(session.next_event().await, Some(Event::Data(b"ok".to_vec())));
        drop(remote);
        assert_eq!(session.next_event().await, Some(Event::Closed(CloseReason::Normal)));
    }

    #[tokio::test]
    async fn connects_over_tcp() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(&[IAC, WILL, SGA, b'o', b'k']).await.unwrap();
            let mut got = [0u8; 3];
            socket.read_exact(&mut got).await.unwrap();
            assert_eq!(got, [IAC, DO, SGA]);
        });
        let timeout = Duration::from_secs(5);
        let mut session =
            connect("127.0.0.1", port, timeout, TelnetOptions::default()).await.unwrap();
        let mut data = Vec::new();
        while data.len() < 2 {
            match session.next_event().await {
                Some(Event::Data(bytes)) => data.extend(bytes),
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(data, b"ok");
    }
}
