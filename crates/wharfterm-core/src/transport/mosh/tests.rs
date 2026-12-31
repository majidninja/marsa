use super::*;
use wire::{fields, put_bytes};

const KEY: &str = "zr0jtuYVKJnfJHP/XOOsbQ";

#[test]
fn the_servers_answer_is_read() {
    let answer = "Welcome!\r\nMOSH AT 192.0.2.9 50122 192.0.2.1 22\r\n\r\n\
                  MOSH CONNECT 60001 zr0jtuYVKJnfJHP/XOOsbQ\r\n\r\nmosh-server (mosh 1.4.0)\r\n";
    let address = Some("192.0.2.1".parse().unwrap());
    let expected = Offer { port: 60001, key: KEY.into(), address };
    assert_eq!(read_offer(answer).unwrap(), expected);
    let missing = "MOSH AT ::1 1 ::1 22\nsh: line 1: mosh-server: command not found\n";
    assert!(read_offer(missing).unwrap_err().to_string().contains("not installed"));
    let refused = read_offer("mosh-server needs a UTF-8 native locale to run.\n");
    assert!(refused.unwrap_err().to_string().contains("UTF-8 native locale"));
}

#[test]
fn the_address_is_one_the_server_listens_on() {
    let ip = |text: &str| -> IpAddr { text.parse().unwrap() };
    let ours = [ip("2001:db8::1"), ip("198.51.100.4"), ip("198.51.100.5")];
    assert_eq!(address_of(&ours, Some(ip("198.51.100.5"))), Some(ours[2]));
    assert_eq!(address_of(&ours, Some(ip("10.0.0.5"))), Some(ours[1]), "behind NAT");
    assert_eq!(address_of(&ours, None), Some(ours[0]));
    assert_eq!(address_of(&[], Some(ip("10.0.0.5"))), Some(ip("10.0.0.5")), "behind a jump host");
    assert_eq!(address_of(&[], None), None);
}

#[test]
fn states_are_built_on_what_the_other_side_has() {
    let mut sync = Sync::default();
    sync.act(Act::Keys(b"a".to_vec()));
    let first = sync.next(true);
    assert_eq!((first.old, first.new), (0, 1));
    assert_eq!(sync.next(true), first, "repeated as it was");
    sync.act(Act::Keys(b"b".to_vec()));
    let second = sync.next(true);
    assert_eq!((second.old, second.new), (0, 2), "still from what is certain");
    assert_eq!(second.diff, acts_diff(&[Act::Keys(b"ab".to_vec())]));

    let screen = |old, new, ack, text: &[u8]| {
        let (mut bytes, mut act, mut diff) = (Vec::new(), Vec::new(), Vec::new());
        put_bytes(&mut bytes, 4, text);
        put_bytes(&mut act, 2, &bytes);
        put_bytes(&mut diff, 1, &act);
        Instruction { old, new, ack, throwaway: 0, diff }
    };
    assert_eq!(sync.take(&screen(0, 1, 1, b"one")), Some(b"one".to_vec()));
    let third = sync.next(true);
    assert_eq!((third.old, third.new, third.ack), (1, 2, 1));
    assert_eq!(third.diff, acts_diff(&[Act::Keys(b"b".to_vec())]), "only what is missing");
    // A screen seen, one from before it, and one from a screen that was lost.
    assert_eq!(sync.take(&screen(0, 1, 1, b"one")), None);
    assert_eq!(sync.take(&screen(0, 2, 1, b"one two")), None);
    assert_eq!(sync.take(&screen(3, 4, 2, b"four")), None);
    assert!(!sync.waiting(), "but its acknowledgement counts");
    assert_eq!(sync.take(&screen(1, 5, 2, b"five")), Some(b"five".to_vec()));
}

/// What becomes of the next datagram, 0 to 99: random, but the same in
/// every run.
fn chance(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (*seed >> 33) % 100
}

/// A `mosh-server` whose shell shows what is typed, on a network that loses
/// `lose` percent of the datagrams each way and, if any, repeats some and
/// swaps others.
async fn server(socket: UdpSocket, lose: u64) {
    let mut seal = Seal::new(KEY, true).unwrap();
    let mut assembly = Assembly::default();
    // Every state of the client it had, and the screens it made: all output.
    let mut typed: Vec<(u64, Vec<u8>)> = vec![(0, Vec::new())];
    let mut screens: Vec<(u64, usize)> = vec![(0, 0)];
    let (mut acked, mut client, mut seed, mut messages) = (0u64, None, 7u64, 0u64);
    let mut held: Option<Vec<u8>> = None;
    let mut buffer = [0u8; 4096];
    loop {
        let wait = Duration::from_millis(30);
        if let Ok(got) = tokio::time::timeout(wait, socket.recv_from(&mut buffer)).await {
            let Ok((length, from)) = got else { continue };
            if chance(&mut seed) < lose {
                continue;
            }
            let Some(datagram) = seal.open(&buffer[..length]) else { continue };
            client = Some(from);
            let Some(message) = assembly.add(&datagram.payload) else { continue };
            acked = acked.max(message.ack);
            let base = typed.iter().find(|(state, _)| *state == message.old);
            let known = typed.iter().any(|(state, _)| *state == message.new);
            if let (Some((_, base)), false) = (base, known) {
                let all = [&base[..], &keys(&message.diff)].concat();
                typed.push((message.new, all));
            }
        }
        let Some(to) = client else { continue };
        let (state, text) = typed.iter().max_by_key(|(state, _)| *state).unwrap().clone();
        let mut last = *screens.last().unwrap();
        if last.1 < text.len() {
            last = (last.0 + 1, text.len());
            screens.push(last);
        }
        let ending = state == END || text.ends_with(b"exit");
        let from = screens.iter().find(|(screen, _)| *screen == acked).copied();
        let from = from.unwrap_or(last);
        let (mut bytes, mut act, mut diff) = (Vec::new(), Vec::new(), Vec::new());
        put_bytes(&mut bytes, 4, &text[from.1..last.1]);
        put_bytes(&mut act, 2, &bytes);
        put_bytes(&mut diff, 1, &act);
        let new = if ending { END } else { last.0 };
        let message = Instruction { old: from.0, new, ack: state, throwaway: from.0, diff };
        messages += 1;
        for payload in message.fragments(messages) {
            let datagram = seal.close(1, None, &payload).unwrap();
            match chance(&mut seed) {
                n if n < lose => {}
                n if lose > 0 && n > 85 => held = Some(datagram),
                n => {
                    socket.send_to(&datagram, to).await.unwrap();
                    if lose > 0 && n > 70 {
                        socket.send_to(&datagram, to).await.unwrap();
                    }
                    if let Some(late) = held.take() {
                        socket.send_to(&late, to).await.unwrap();
                    }
                }
            }
        }
    }
}

/// The keys in a diff of the client's.
fn keys(diff: &[u8]) -> Vec<u8> {
    // The same fields as in the server's output: 1, 2, 4.
    assert!(fields(diff).all(|field| field.is_some()));
    host_output(diff)
}

async fn session(lose: u64) -> (Session, Link) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(server(socket, lose));
    connect(address, KEY, (80, 24), async {}).await.unwrap()
}

/// All output until `end` was shown, or the session ended.
async fn output(session: &mut Session, end: &str) -> String {
    let mut seen = Vec::new();
    let reading = async {
        while let Some(event) = session.next_event().await {
            let Event::Data(data) = event else { break };
            seen.extend(data);
            if !end.is_empty() && String::from_utf8_lossy(&seen).contains(end) {
                break;
            }
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), reading).await;
    let seen = String::from_utf8_lossy(&seen).into_owned();
    ended.unwrap_or_else(|_| panic!("{end:?} never came: {seen:?}"));
    seen
}

#[tokio::test]
async fn typing_arrives_once_and_in_order_on_a_bad_network() {
    for lose in [0, 30] {
        let (mut session, link) = session(lose).await;
        let mut typed = String::new();
        for n in 0..60 {
            let word = format!("word{n} ");
            typed += &word;
            assert!(session.send(word).await);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Longer than a datagram.
        let pasted: String = (0..900).map(|n| format!("{n:x}-")).collect();
        typed += &pasted;
        typed += "end";
        assert!(session.send(pasted + "end").await);
        let seen = output(&mut session, "end").await;
        let shown = seen.strip_prefix(std::str::from_utf8(OPENING).unwrap()).unwrap();
        assert_eq!(shown, typed, "losing {lose} %");
        assert!(link.silent_for() < Duration::from_secs(2));

        assert!(session.send("exit").await);
        let rest = output(&mut session, "").await;
        assert!(rest.starts_with("exit") && rest.contains("\x1b[?1l"), "{rest:?}");
        assert_eq!(session.next_event().await, None);
    }
}

#[tokio::test]
async fn closing_tells_the_server_and_runs_what_follows() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(server(socket, 0));
    let (done, after) = tokio::sync::oneshot::channel();
    let after_end = async move {
        let _ = done.send(());
    };
    let (session, _) = connect(address, KEY, (80, 24), after_end).await.unwrap();
    assert!(session.close().await);
    tokio::time::timeout(Duration::from_secs(1), after).await.unwrap().unwrap();
}

/// A shell on a real `mosh-server`: `WHARFTERM_TEST_MOSH=/path/to/mosh-server
/// cargo test -p wharfterm-core real_mosh -- --ignored`.
#[tokio::test]
#[ignore = "needs a mosh-server"]
async fn real_mosh_server() {
    let path = std::env::var("WHARFTERM_TEST_MOSH").unwrap();
    let mut command = std::process::Command::new(path);
    command.args(["new", "-i", "127.0.0.1", "-c", "256", "-l", "LC_ALL=C.UTF-8"]);
    command.args(["--", "bash", "--norc", "--noprofile"]);
    let answer = command.output().unwrap();
    let offer = read_offer(&String::from_utf8_lossy(&answer.stdout)).unwrap();
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), offer.port);
    let (mut session, link) = connect(address, &offer.key, (100, 30), async {}).await.unwrap();
    session.send("stty size; echo a$((40+2))b\r").await;
    let seen = output(&mut session, "a42b").await;
    assert!(seen.contains("30 100"), "{seen:?}");
    session.resize(70, 20).await;
    session.send("clear; stty size; seq 1 3000 | tail -1; echo c$((40+3))d\r").await;
    let seen = output(&mut session, "c43d").await;
    assert!(seen.contains("20 70") && seen.contains("3000"), "{seen:?}");
    assert!(link.round_trip().is_some_and(|trip| trip < Duration::from_millis(500)));
    session.send("exit\r").await;
    output(&mut session, "").await;
    assert_eq!(session.next_event().await, None);
}
