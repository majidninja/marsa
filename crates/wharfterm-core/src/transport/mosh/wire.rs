//! Mosh on the wire: AES-128-OCB datagrams, fragments, and the few protobuf
//! messages inside, read and written by hand.

use aes::Aes128;
use data_encoding::BASE64;
use ocb3::aead::{Aead, KeyInit};
use ocb3::{Nonce, Ocb3};

/// Set in the sequence number of datagrams sent by the server.
const FROM_SERVER: u64 = 1 << 63;
/// Contents of one fragment: with the headers below 1280 bytes, which every
/// IPv6 link carries whole.
const FRAGMENT: usize = 1100;
/// The most a message may unpack to: a screen full of colours is far less.
const MAX_MESSAGE: usize = 8 * 1024 * 1024;
/// The protocol version of mosh 1.2 and later.
pub const VERSION: u64 = 2;

/// The session's key and one side's count of the datagrams it sent.
pub struct Seal {
    cipher: Ocb3<Aes128>,
    sent: u64,
    server: bool,
}

/// A datagram, opened.
#[derive(Debug, PartialEq, Eq)]
pub struct Datagram {
    pub seq: u64,
    /// The sender's clock (milliseconds, 16 bits) and the last one it had
    /// from us, moved on by the time it kept it; `None` when it has none.
    pub time: u16,
    pub reply: Option<u16>,
    pub payload: Vec<u8>,
}

impl Seal {
    /// `key`: the 22 letters `mosh-server` prints.
    pub fn new(key: &str, server: bool) -> Option<Seal> {
        let bytes = BASE64.decode(format!("{key}==").as_bytes()).ok()?;
        let cipher = Ocb3::<Aes128>::new_from_slice(&bytes).ok()?;
        Some(Seal { cipher, sent: 0, server })
    }

    pub fn close(&mut self, time: u16, reply: Option<u16>, payload: &[u8]) -> Option<Vec<u8>> {
        let seq = self.sent | if self.server { FROM_SERVER } else { 0 };
        // A number is never used twice, whatever becomes of the datagram.
        self.sent += 1;
        let mut plain = Vec::with_capacity(payload.len() + 4);
        plain.extend(time.to_be_bytes());
        plain.extend(reply.unwrap_or(u16::MAX).to_be_bytes());
        plain.extend(payload);
        let sealed = self.cipher.encrypt(&nonce(seq), plain.as_slice()).ok()?;
        Some([&seq.to_be_bytes()[..], &sealed].concat())
    }

    /// `None` for anything not sealed by the other side with this key.
    pub fn open(&self, datagram: &[u8]) -> Option<Datagram> {
        let (seq, sealed) = datagram.split_first_chunk::<8>()?;
        let seq = u64::from_be_bytes(*seq);
        if (seq & FROM_SERVER != 0) == self.server {
            return None;
        }
        let plain = self.cipher.decrypt(&nonce(seq), sealed).ok()?;
        let (time, rest) = plain.split_first_chunk::<2>()?;
        let (reply, payload) = rest.split_first_chunk::<2>()?;
        let reply = Some(u16::from_be_bytes(*reply)).filter(|reply| *reply != u16::MAX);
        let time = u16::from_be_bytes(*time);
        Some(Datagram { seq: seq & !FROM_SERVER, time, reply, payload: payload.to_vec() })
    }
}

fn nonce(seq: u64) -> Nonce<ocb3::consts::U12> {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&seq.to_be_bytes());
    nonce.into()
}

/// One step of the synchronisation: `diff` leads from state `old` of the
/// sender to `new`; `ack` is the newest state it has of the other side, and
/// states before `throwaway` will not be built upon again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Instruction {
    pub old: u64,
    pub new: u64,
    pub ack: u64,
    pub throwaway: u64,
    pub diff: Vec<u8>,
}

impl Instruction {
    /// Packed and cut into the payloads of datagrams, as message `id`.
    pub fn fragments(&self, id: u64) -> Vec<Vec<u8>> {
        let mut message = Vec::new();
        put_number(&mut message, 1, VERSION);
        put_number(&mut message, 2, self.old);
        put_number(&mut message, 3, self.new);
        put_number(&mut message, 4, self.ack);
        put_number(&mut message, 5, self.throwaway);
        put_bytes(&mut message, 6, &self.diff);
        // Random filling, so that a datagram's length says less about it.
        let mut chaff = [0u8; 17];
        if getrandom::fill(&mut chaff).is_ok() {
            let length = usize::from(chaff[16] % 17);
            put_bytes(&mut message, 7, &chaff[..length]);
        }
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&message, 6);
        let last = packed.chunks(FRAGMENT).count() - 1;
        let numbered = packed.chunks(FRAGMENT).enumerate();
        numbered
            .map(|(at, chunk)| {
                let end = if at == last { 1 << 15 } else { 0 };
                [&id.to_be_bytes()[..], &(at as u16 | end).to_be_bytes(), chunk].concat()
            })
            .collect()
    }

    fn read(message: &[u8]) -> Option<Instruction> {
        let mut instruction = Instruction::default();
        let mut version = 0;
        for field in fields(message) {
            match field? {
                (1, Value::Number(n)) => version = n,
                (2, Value::Number(n)) => instruction.old = n,
                (3, Value::Number(n)) => instruction.new = n,
                (4, Value::Number(n)) => instruction.ack = n,
                (5, Value::Number(n)) => instruction.throwaway = n,
                (6, Value::Bytes(diff)) => instruction.diff = diff.to_vec(),
                _ => {}
            }
        }
        (version == VERSION).then_some(instruction)
    }
}

/// Puts fragments together again, one message at a time.
#[derive(Default)]
pub struct Assembly {
    id: Option<u64>,
    parts: Vec<Option<Vec<u8>>>,
    /// How many there are, once the last one came.
    count: Option<usize>,
}

impl Assembly {
    pub fn add(&mut self, payload: &[u8]) -> Option<Instruction> {
        let (id, rest) = payload.split_first_chunk::<8>()?;
        let (number, contents) = rest.split_first_chunk::<2>()?;
        let (id, number) = (u64::from_be_bytes(*id), u16::from_be_bytes(*number));
        let at = usize::from(number & 0x7fff);
        if at * FRAGMENT / 4 > MAX_MESSAGE {
            return None;
        }
        if self.id != Some(id) {
            *self = Assembly { id: Some(id), ..Assembly::default() };
        }
        if self.parts.len() <= at {
            self.parts.resize(at + 1, None);
        }
        self.parts[at] = Some(contents.to_vec());
        if number & 0x8000 != 0 {
            self.count = Some(at + 1);
        }
        if self.count != Some(self.parts.len()) || self.parts.iter().any(Option::is_none) {
            return None;
        }
        let packed: Vec<u8> = std::mem::take(self).parts.into_iter().flatten().flatten().collect();
        let unpack = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
        Instruction::read(&unpack(&packed, MAX_MESSAGE).ok()?)
    }
}

/// What the person did, for the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Keys(Vec<u8>),
    Resize { cols: u16, rows: u16 },
}

/// The diff that carries `acts`, runs of keys joined.
pub fn acts_diff<'a>(acts: impl IntoIterator<Item = &'a Act>) -> Vec<u8> {
    let mut diff = Vec::new();
    let mut keys: Vec<u8> = Vec::new();
    let flush = |keys: &mut Vec<u8>, diff: &mut Vec<u8>| {
        if !keys.is_empty() {
            let mut stroke = Vec::new();
            put_bytes(&mut stroke, 4, keys);
            let mut act = Vec::new();
            put_bytes(&mut act, 2, &stroke);
            put_bytes(diff, 1, &act);
            keys.clear();
        }
    };
    for act in acts {
        match act {
            Act::Keys(more) => keys.extend(more),
            Act::Resize { cols, rows } => {
                flush(&mut keys, &mut diff);
                let mut size = Vec::new();
                put_number(&mut size, 5, u64::from(*cols));
                put_number(&mut size, 6, u64::from(*rows));
                let mut act = Vec::new();
                put_bytes(&mut act, 3, &size);
                put_bytes(&mut diff, 1, &act);
            }
        }
    }
    flush(&mut keys, &mut diff);
    diff
}

/// The terminal output in a diff from the server. Its other parts are not
/// needed: the size is the one we asked for, and the echo's number serves
/// predictions Wharfterm does not make.
pub fn host_output(diff: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    for (_, instruction) in fields(diff).flatten() {
        let Value::Bytes(instruction) = instruction else { continue };
        for (kind, body) in fields(instruction).flatten() {
            let (2, Value::Bytes(body)) = (kind, body) else { continue };
            for field in fields(body).flatten() {
                if let (4, Value::Bytes(bytes)) = field {
                    output.extend(bytes);
                }
            }
        }
    }
    output
}

fn put_varint(out: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

fn put_number(out: &mut Vec<u8>, field: u64, number: u64) {
    put_varint(out, field << 3);
    put_varint(out, number);
}

pub fn put_bytes(out: &mut Vec<u8>, field: u64, bytes: &[u8]) {
    put_varint(out, field << 3 | 2);
    put_varint(out, bytes.len() as u64);
    out.extend(bytes);
}

pub enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn take_varint(rest: &mut &[u8]) -> Option<u64> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let (byte, after) = rest.split_first()?;
        *rest = after;
        number |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(number);
        }
    }
    None
}

/// The fields of a protobuf message; a `None` ends one that is cut short.
pub fn fields(mut rest: &[u8]) -> impl Iterator<Item = Option<(u64, Value<'_>)>> {
    let mut broken = false;
    std::iter::from_fn(move || {
        if rest.is_empty() || broken {
            return None;
        }
        let mut next = || {
            let tag = take_varint(&mut rest)?;
            let mut take = |length: usize| {
                let (value, after) = rest.split_at_checked(length)?;
                rest = after;
                Some(Value::Bytes(value))
            };
            let value = match tag & 7 {
                0 => Value::Number(take_varint(&mut rest)?),
                1 => take(8)?,
                5 => take(4)?,
                2 => {
                    let length = usize::try_from(take_varint(&mut rest)?).ok()?;
                    let (value, after) = rest.split_at_checked(length)?;
                    rest = after;
                    Value::Bytes(value)
                }
                _ => return None,
            };
            Some((tag >> 3, value))
        };
        let field = next();
        broken = field.is_none();
        Some(field)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "zr0jtuYVKJnfJHP/XOOsbQ";

    #[test]
    fn datagrams_open_only_with_the_key_and_from_the_other_side() {
        let (mut client, server) = (Seal::new(KEY, false).unwrap(), Seal::new(KEY, true).unwrap());
        client.close(1, None, b"first").unwrap();
        let sealed = client.close(7, Some(9), b"hello").unwrap();
        let payload = b"hello".to_vec();
        assert_eq!(
            server.open(&sealed),
            Some(Datagram { seq: 1, time: 7, reply: Some(9), payload })
        );
        assert_eq!(client.open(&sealed), None, "our own, sent back");
        let mut bent = sealed.clone();
        *bent.last_mut().unwrap() ^= 1;
        assert_eq!(server.open(&bent), None);
        assert_eq!(server.open(&sealed[..5]), None);
        let other = Seal::new("AAAAAAAAAAAAAAAAAAAAAA", true).unwrap();
        assert_eq!(other.open(&sealed), None);
        assert!(Seal::new("short", false).is_none());
    }

    #[test]
    fn long_messages_are_cut_and_joined_in_any_order() {
        let mut noise = vec![0u8; 5000];
        getrandom::fill(&mut noise).unwrap();
        let sent = Instruction { old: 1, new: 300, ack: u64::MAX, throwaway: 1, diff: noise };
        let mut parts = sent.fragments(4);
        assert!(parts.len() > 3 && parts.iter().all(|part| part.len() <= FRAGMENT + 10));
        parts.reverse();
        let mut assembly = Assembly::default();
        // One of an older message comes in between, and one twice.
        assert_eq!(assembly.add(&sent.fragments(3)[0]), None);
        assert_eq!(assembly.add(&parts[0]), None);
        let got: Vec<_> = parts.iter().filter_map(|part| assembly.add(part)).collect();
        assert_eq!(got, [sent]);
        for cut in [&b""[..], b"1234567", &[0; 10], &[0xff; 40]] {
            assert_eq!(assembly.add(cut), None);
        }
    }

    #[test]
    fn keys_and_sizes_keep_their_order() {
        let acts = [
            Act::Keys(b"l".to_vec()),
            Act::Keys(b"s".to_vec()),
            Act::Resize { cols: 200, rows: 50 },
            Act::Keys(b"\r".to_vec()),
        ];
        let expected = [
            &[0x0a, 6, 0x12, 4, 0x22, 2, b'l', b's'][..],
            &[0x0a, 7, 0x1a, 5, 0x28, 200, 1, 0x30, 50],
            &[0x0a, 5, 0x12, 3, 0x22, 1, b'\r'],
        ];
        assert_eq!(acts_diff(&acts), expected.concat());
        // Output, a size (skipped) and more output.
        let diff = [&[0x0a, 6, 0x12, 4, 0x22, 2, b'h', b'i'][..], &[0x0a, 4, 0x1a, 2, 0x28, 80]];
        assert_eq!(host_output(&diff.concat()), b"hi");
        assert_eq!(host_output(&[0x0a, 200]), b"", "cut short");
    }
}
