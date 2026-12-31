//! Mosh: a shell that stays through sleep, roaming and bad networks.
//!
//! The login is SSH's: [`start`] runs `mosh-server` on a [`Connection`],
//! which answers with a UDP port and a key, and the shell then runs over
//! UDP. Both sides keep numbered states (ours: what was typed; the server's:
//! its screen) and send the difference from one the other side is known to
//! have, until the newest is acknowledged. The protocol is mosh 1.2's to
//! 1.4's (State Synchronization Protocol, version 2).
//!
//! The server's differences are terminal output from one screen to the next.
//! Wharfterm takes only one that starts at the screen shown; any other is left
//! unacknowledged, and the server sends one that fits.

mod wire;

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::Instant;

use super::ssh::Connection;
use crate::session::Backend;
use crate::{CloseReason, Error, Event, Input, Result, Session};
use wire::{Act, Assembly, Instruction, Seal, acts_diff, host_output};

/// How long `mosh-server` may take to start.
const START: Duration = Duration::from_secs(20);
/// How long its first datagram may take, before UDP counts as blocked.
const FIRST_ANSWER: Duration = Duration::from_secs(12);
/// Typing is gathered this long before it is sent.
const GATHER: Duration = Duration::from_millis(8);
/// A new screen is acknowledged within this time.
const ACK_DELAY: Duration = Duration::from_millis(100);
/// A sign of life when there is nothing to say.
const HEARTBEAT: Duration = Duration::from_secs(3);
/// After this long without an answer a new local port is tried: the old one
/// may belong to a network this computer has left.
const SILENCE: Duration = Duration::from_secs(10);
/// How long the server gets to confirm the end.
const GOODBYE: Duration = Duration::from_secs(2);
/// The state that stands for the end of the session.
const END: u64 = u64::MAX;

/// The terminal as `mosh-server` expects it: empty, with cursor keys sent
/// the application way (it turns them back when the program wants that).
const OPENING: &[u8] = b"\x1b[0m\x1b[r\x1b[H\x1b[2J\x1b[?1h";
/// And as a shell expects it afterwards.
const CLOSING: &[u8] = b"\x1b[?1l\x1b[0m\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\
\x1b[?1006l\x1b[?1015l\x1b[?2004l\r\n";

/// How the link to the server is doing, for the window to show.
#[derive(Debug, Clone)]
pub struct Link(Arc<Mutex<(Instant, Option<Duration>)>>);

impl Link {
    fn new() -> Link {
        Link(Arc::new(Mutex::new((Instant::now(), None))))
    }

    fn heard(&self, round_trip: Option<Duration>) {
        let mut link = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *link = (Instant::now(), round_trip.or(link.1));
    }

    /// The time since the server was last heard. It speaks every 3 seconds.
    pub fn silent_for(&self) -> Duration {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).0.elapsed()
    }

    /// The round trip to the server, smoothed.
    pub fn round_trip(&self) -> Option<Duration> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1
    }
}

/// Where `mosh-server` waits, as it said.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Offer {
    port: u16,
    key: String,
    /// The server's own address, as its sshd saw it.
    address: Option<IpAddr>,
}

/// The command that starts it. It wants a UTF-8 locale, which a command run
/// over SSH often has not; the names differ between systems.
fn server_command() -> String {
    let start = "mosh-server new -s -c 256 -l LC_ALL";
    format!(
        "sh -c 'PATH=$PATH:/usr/local/bin:/opt/homebrew/bin:/opt/local/bin; \
         echo \"MOSH AT $SSH_CONNECTION\"; {start}=C.UTF-8 2>&1 || {start}=en_US.UTF-8 2>&1'"
    )
}

fn read_offer(answer: &str) -> Result<Offer> {
    let mut address = None;
    for line in answer.lines() {
        if let Some(connection) = line.trim().strip_prefix("MOSH AT ") {
            // client address, client port, server address, server port
            address = connection.split(' ').nth(2).and_then(|address| address.parse().ok());
        }
        if let Some(offer) = line.trim().strip_prefix("MOSH CONNECT ")
            && let Some((port, key)) = offer.split_once(' ')
            && let Ok(port) = port.parse()
        {
            return Ok(Offer { port, key: key.trim().to_owned(), address });
        }
    }
    let said: Vec<&str> = answer.lines().filter(|line| !line.starts_with("MOSH AT")).collect();
    let said = said.join(" ").trim().to_owned();
    Err(Error::Mosh(match said.is_empty() || said.contains("not found") {
        true => "mosh-server is not installed on the server (its package is called mosh)".into(),
        false => format!("mosh-server did not start: {said}"),
    }))
}

/// Start `mosh-server` on the server of `connection` and a shell on it. When
/// the shell ends, the connection is closed.
pub async fn start(connection: &Connection, size: (u16, u16)) -> Result<(Session, Link)> {
    let late = |_| Error::Timeout("mosh-server".into());
    let command = server_command();
    let answer = tokio::time::timeout(START, connection.output(&command)).await.map_err(late)??;
    let offer = read_offer(&answer)?;
    let address = address_of(connection.addresses(), offer.address);
    let address = address.ok_or_else(|| Error::Mosh("the server's address is not known".into()))?;
    let server = SocketAddr::new(address, offer.port);
    connect(server, &offer.key, size, connection.closer()).await
}

/// The address to reach the server at. Of those its name has (`ours`), the
/// one its sshd was reached at, or one of that kind: `mosh-server` listens
/// there only. `theirs` can be another one behind NAT; it is all there is for
/// a server behind a jump host or proxy.
fn address_of(ours: &[IpAddr], theirs: Option<IpAddr>) -> Option<IpAddr> {
    let Some(theirs) = theirs.map(|address| address.to_canonical()) else {
        return ours.first().copied();
    };
    let same = ours.iter().find(|address| address.to_canonical() == theirs);
    let kind = || ours.iter().find(|address| address.is_ipv4() == theirs.is_ipv4());
    same.or_else(kind).or(ours.first()).copied().or(Some(theirs))
}

/// A shell on the `mosh-server` at `server`; `after` runs once it ended.
async fn connect(
    server: SocketAddr,
    key: &str,
    (cols, rows): (u16, u16),
    after: impl Future<Output = ()> + Send + 'static,
) -> Result<(Session, Link)> {
    let seal = Seal::new(key, false);
    let seal = seal.ok_or_else(|| Error::Mosh("mosh-server gave an unusable key".into()))?;
    let link = Link::new();
    let mut client = Client {
        seal,
        server,
        socket: bind(server).await?,
        link: link.clone(),
        assembly: Assembly::default(),
        sync: Sync::default(),
        clock: Clock::default(),
        messages: 0,
        started: Instant::now(),
        rebound: Instant::now(),
    };
    client.sync.act(Act::Resize { cols, rows });
    let first = tokio::time::timeout(FIRST_ANSWER, client.first()).await;
    let first = first.map_err(|_| {
        Error::Mosh(format!(
            "no answer from UDP port {} of the server: a firewall may block it (Mosh uses UDP \
             ports 60000 to 61000)",
            server.port()
        ))
    })?;
    let (session, backend) = Session::channel();
    tokio::spawn(async move {
        client.run(first, backend).await;
        after.await;
    });
    Ok((session, link))
}

async fn bind(server: SocketAddr) -> std::io::Result<UdpSocket> {
    let any: IpAddr = match server {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).await?;
    socket.connect(server).await?;
    Ok(socket)
}

/// Round trips, and what to answer to the server's clock.
#[derive(Default)]
struct Clock {
    /// Smoothed round trip and its variation, in milliseconds (RFC 6298).
    trip: Option<(f64, f64)>,
    /// The server's clock, and when it came.
    theirs: Option<(u16, Instant)>,
    newest: Option<u64>,
}

impl Clock {
    /// A datagram came: `now` is our clock.
    fn heard(&mut self, seq: u64, time: u16, reply: Option<u16>, now: u16) {
        // One that was overtaken says nothing about now.
        if self.newest.is_some_and(|newest| seq <= newest) {
            return;
        }
        self.newest = Some(seq);
        self.theirs = Some((time, Instant::now()));
        let Some(reply) = reply else { return };
        let trip = f64::from(now.wrapping_sub(reply));
        if trip < 5000.0 {
            self.trip = Some(match self.trip {
                None => (trip, trip / 2.0),
                Some((smooth, vary)) => {
                    let vary = 0.75 * vary + 0.25 * (smooth - trip).abs();
                    (0.875 * smooth + 0.125 * trip, vary)
                }
            });
        }
    }

    /// Their clock as it is now, once: the time it was kept is not the
    /// network's.
    fn reply(&mut self) -> Option<u16> {
        let (time, came) = self.theirs.take()?;
        let kept = came.elapsed();
        let reply = time.wrapping_add(kept.as_millis() as u16);
        (kept < Duration::from_secs(1) && reply != u16::MAX).then_some(reply)
    }

    fn trip(&self) -> Option<Duration> {
        self.trip.map(|(smooth, _)| Duration::from_secs_f64(smooth / 1000.0))
    }

    /// When something sent and not acknowledged is taken for lost.
    fn patience(&self) -> Duration {
        let (smooth, vary) = self.trip.unwrap_or((1000.0, 0.0));
        Duration::from_millis((smooth + 4.0 * vary).ceil().clamp(50.0, 1000.0) as u64) + ACK_DELAY
    }

    /// The least time between two new states.
    fn pace(&self) -> Duration {
        let (smooth, _) = self.trip.unwrap_or((500.0, 0.0));
        Duration::from_millis((smooth / 2.0).ceil().clamp(20.0, 250.0) as u64)
    }
}

/// Our states and theirs. No network and no clock here.
#[derive(Default)]
struct Sync {
    /// What was done since the state the server has for certain.
    acts: VecDeque<Act>,
    /// That state.
    known: u64,
    /// The later states sent: each one's number, and how many of `acts` it has.
    sent: VecDeque<(u64, usize)>,
    /// The server's state shown.
    shown: u64,
    ending: bool,
}

impl Sync {
    fn act(&mut self, act: Act) {
        self.acts.push_back(act);
    }

    fn last(&self) -> (u64, usize) {
        self.sent.back().copied().unwrap_or((self.known, 0))
    }

    /// Something was done that no state sent has.
    fn news(&self) -> bool {
        self.last().1 < self.acts.len()
    }

    /// The server lacks something of what was sent.
    fn waiting(&self) -> bool {
        self.sent.iter().any(|(_, acts)| *acts > 0) || self.ending
    }

    /// What to send now: the newest state, from the one the server has.
    /// `again`: with nothing new, the last one is repeated, not numbered anew.
    fn next(&mut self, again: bool) -> Instruction {
        let new = match self.last() {
            _ if self.ending => END,
            (last, _) if again && !self.news() && last > self.known => last,
            (last, _) => {
                self.sent.push_back((last + 1, self.acts.len()));
                last + 1
            }
        };
        Instruction {
            old: self.known,
            new,
            ack: self.shown,
            throwaway: self.known,
            diff: acts_diff(&self.acts),
        }
    }

    /// Take in the server's message: the output to show, if it has a new
    /// screen that starts at the one shown.
    fn take(&mut self, instruction: &Instruction) -> Option<Vec<u8>> {
        if let Some(at) = self.sent.iter().position(|(state, _)| *state == instruction.ack) {
            let acts = self.sent[at].1;
            self.sent.drain(..=at);
            self.acts.drain(..acts);
            for (_, count) in &mut self.sent {
                *count -= acts;
            }
            self.known = instruction.ack;
        }
        if instruction.new <= self.shown || instruction.old != self.shown {
            return None;
        }
        self.shown = instruction.new;
        Some(host_output(&instruction.diff))
    }
}

struct Client {
    seal: Seal,
    server: SocketAddr,
    socket: UdpSocket,
    link: Link,
    assembly: Assembly,
    sync: Sync,
    clock: Clock,
    messages: u64,
    started: Instant,
    /// When the socket was last opened.
    rebound: Instant,
}

impl Client {
    /// Our clock on the wire; its highest value stands for "none".
    fn time(&self) -> u16 {
        match self.started.elapsed().as_millis() as u16 {
            u16::MAX => 0,
            time => time,
        }
    }

    /// Send the newest state. A network that is down is tried again later.
    async fn send(&mut self, again: bool) {
        let instruction = self.sync.next(again);
        self.messages += 1;
        for payload in instruction.fragments(self.messages) {
            let (time, reply) = (self.time(), self.clock.reply());
            if let Some(datagram) = self.seal.close(time, reply, &payload) {
                let _ = self.socket.send(&datagram).await;
            }
        }
    }

    /// The server's next message. Datagrams that are not its own are
    /// dropped; an error (an ICMP answer, a network gone) means waiting.
    async fn receive(&mut self) -> Instruction {
        let mut buffer = vec![0u8; 4096];
        loop {
            let Ok(length) = self.socket.recv(&mut buffer).await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Some(datagram) = self.seal.open(&buffer[..length]) else { continue };
            self.clock.heard(datagram.seq, datagram.time, datagram.reply, self.time());
            self.link.heard(self.clock.trip());
            if let Some(instruction) = self.assembly.add(&datagram.payload) {
                return instruction;
            }
        }
    }

    /// Say hello until the server answers.
    async fn first(&mut self) -> Instruction {
        loop {
            self.send(true).await;
            let wait = Duration::from_millis(500);
            if let Ok(instruction) = tokio::time::timeout(wait, self.receive()).await {
                return instruction;
            }
        }
    }

    async fn run(mut self, first: Instruction, mut backend: Backend) {
        let _ = backend.events.send(Event::Data(OPENING.to_vec())).await;
        let mut came = Some(first);
        let mut sent = Instant::now();
        // When the news and the acknowledgement to send came up.
        let mut news: Option<Instant> = None;
        let mut ack: Option<Instant> = None;
        let mut ending: Option<Instant> = None;
        loop {
            if let Some(instruction) = came.take() {
                if self.sync.ending && instruction.ack == END {
                    break;
                }
                if let Some(output) = self.sync.take(&instruction)
                    && !output.is_empty()
                    && backend.events.send(Event::Data(output)).await.is_err()
                {
                    self.sync.ending = true;
                }
                if self.sync.shown == END {
                    // The shell ended. Told a few times, as nothing answers it.
                    for _ in 0..3 {
                        self.send(true).await;
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    break;
                }
                // Also one that did not fit: the server then learns from where.
                ack.get_or_insert_with(Instant::now);
            }
            if self.sync.ending && ending.is_none() {
                ending = Some(Instant::now());
                self.send(true).await;
                sent = Instant::now();
            }
            if ending.is_some_and(|since| since.elapsed() > GOODBYE) {
                break;
            }
            let silent = self.link.silent_for();
            if silent > SILENCE
                && self.rebound.elapsed() > SILENCE
                && let Ok(socket) = bind(self.server).await
            {
                self.socket = socket;
                self.rebound = Instant::now();
            }

            let mut due = sent + HEARTBEAT;
            if let Some(news) = news {
                due = due.min((news + GATHER).max(sent + self.clock.pace()));
            }
            if let Some(ack) = ack {
                due = due.min(ack + ACK_DELAY);
            }
            // Lost, perhaps: soon again while the server answers at all.
            if self.sync.waiting() && silent < SILENCE {
                due = due.min(sent + self.clock.patience());
            }
            tokio::select! {
                instruction = self.receive() => came = Some(instruction),
                input = backend.input.recv(), if !self.sync.ending => match input {
                    Some(Input::Data(keys)) => {
                        self.sync.act(Act::Keys(keys));
                        news.get_or_insert_with(Instant::now);
                    }
                    Some(Input::Resize { cols, rows }) => {
                        self.sync.act(Act::Resize { cols, rows });
                        news.get_or_insert_with(Instant::now);
                    }
                    Some(Input::Eof | Input::Break) => {}
                    Some(Input::Close) | None => self.sync.ending = true,
                },
                () = tokio::time::sleep_until(due) => {
                    // The heartbeat is a state of its own, as in mosh: the
                    // server counts new ones as signs of life. While it is
                    // silent, one is enough.
                    let again = self.sync.waiting() || silent > SILENCE;
                    self.send(again).await;
                    sent = Instant::now();
                    (news, ack) = (None, None);
                }
            }
        }
        let _ = backend.events.send(Event::Data(CLOSING.to_vec())).await;
        let _ = backend.events.send(Event::Closed(CloseReason::Normal)).await;
    }
}

#[cfg(test)]
mod tests;
