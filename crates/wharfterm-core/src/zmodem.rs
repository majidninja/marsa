//! ZMODEM frames: headers (hex, 16-bit binary, 32-bit binary), ZDLE
//! escaping, and data subpackets with CRC-16 or CRC-32. The receiver and
//! sender are built on these.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};

use crate::Error;
use crate::xmodem::crc16_update;

type Result<T> = std::result::Result<T, Error>;

pub const ZPAD: u8 = b'*';
/// The escape byte; it is also CAN, and five in a row cancel.
pub const ZDLE: u8 = 0x18;
const ZBIN: u8 = b'A';
const ZHEX: u8 = b'B';
const ZBIN32: u8 = b'C';

// Frame types.
pub const ZRQINIT: u8 = 0;
pub const ZRINIT: u8 = 1;
pub const ZSINIT: u8 = 2;
pub const ZACK: u8 = 3;
pub const ZFILE: u8 = 4;
pub const ZSKIP: u8 = 5;
pub const ZNAK: u8 = 6;
pub const ZABORT: u8 = 7;
pub const ZFIN: u8 = 8;
pub const ZRPOS: u8 = 9;
pub const ZDATA: u8 = 10;
pub const ZEOF: u8 = 11;
pub const ZFERR: u8 = 12;

// Ends of data subpackets (after a ZDLE).
/// End of frame, no answer wanted.
pub const ZCRCE: u8 = b'h';
/// More data follows, no answer wanted.
pub const ZCRCG: u8 = b'i';
/// More data follows, ZACK wanted.
pub const ZCRCQ: u8 = b'j';
/// End of frame, ZACK wanted.
pub const ZCRCW: u8 = b'k';
const ZRUB0: u8 = b'l';
const ZRUB1: u8 = b'm';

/// ZRINIT flag: the receiver checks CRC-32.
pub const CANFC32: u8 = 0x20;

/// How long to wait for each byte.
const WAIT: Duration = Duration::from_secs(10);
/// How many bytes that are not a header may come before one.
const MAX_GARBAGE: usize = 4096;

fn failed(why: &str) -> Error {
    Error::Zmodem(why.to_owned())
}

/// CRC-32 (IEEE, reflected), as ZMODEM uses it.
pub fn crc32(data: &[u8]) -> u32 {
    !crc32_update(!0, data)
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    crc
}

/// How a header is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Hex,
    Bin16,
    Bin32,
}

/// A frame header: its type and four bytes, a position (little-endian)
/// or flags (`ZF0` is the last byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub kind: u8,
    pub data: [u8; 4],
}

impl Header {
    pub fn new(kind: u8, data: [u8; 4]) -> Header {
        Header { kind, data }
    }

    pub fn with_position(kind: u8, position: u32) -> Header {
        Header { kind, data: position.to_le_bytes() }
    }

    pub fn position(&self) -> u32 {
        u32::from_le_bytes(self.data)
    }

    /// The first flags byte, `ZF0`.
    pub fn flags(&self) -> u8 {
        self.data[3]
    }

    /// The header as it goes on the wire.
    pub fn encode(&self, encoding: Encoding) -> Vec<u8> {
        let body = [self.kind, self.data[0], self.data[1], self.data[2], self.data[3]];
        match encoding {
            Encoding::Hex => {
                let mut out = vec![ZPAD, ZPAD, ZDLE, ZHEX];
                let crc = crc16_update(0, &body).to_be_bytes();
                for byte in body.iter().chain(&crc) {
                    out.extend_from_slice(format!("{byte:02x}").as_bytes());
                }
                out.extend_from_slice(&[b'\r', b'\n' | 0x80]);
                if self.kind != ZACK && self.kind != ZFIN {
                    out.push(XON);
                }
                out
            }
            Encoding::Bin16 => {
                let mut out = vec![ZPAD, ZDLE, ZBIN];
                escape_into(&mut out, &body);
                escape_into(&mut out, &crc16_update(0, &body).to_be_bytes());
                out
            }
            Encoding::Bin32 => {
                let mut out = vec![ZPAD, ZDLE, ZBIN32];
                escape_into(&mut out, &body);
                escape_into(&mut out, &crc32(&body).to_le_bytes());
                out
            }
        }
    }
}

const XON: u8 = 0x11;
const XOFF: u8 = 0x13;

/// Append `bytes`, escaping what a line or a modem could eat: ZDLE, DLE,
/// XON, XOFF and their high-bit forms.
fn escape_into(out: &mut Vec<u8>, bytes: &[u8]) {
    for &byte in bytes {
        match byte {
            ZDLE | 0x10 | XON | XOFF | 0x90 | 0x91 | 0x93 => {
                out.extend_from_slice(&[ZDLE, byte ^ 0x40])
            }
            _ => out.push(byte),
        }
    }
}

/// A data subpacket as it goes on the wire: escaped data, ZDLE, `end`,
/// and the CRC of data and `end`.
pub fn encode_subpacket(data: &[u8], end: u8, crc32: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 12);
    escape_into(&mut out, data);
    out.extend_from_slice(&[ZDLE, end]);
    if crc32 {
        let crc = !crc32_update(crc32_update(!0, data), &[end]);
        escape_into(&mut out, &crc.to_le_bytes());
    } else {
        let crc = crc16_update(crc16_update(0, data), &[end]);
        escape_into(&mut out, &crc.to_be_bytes());
    }
    out
}

async fn byte<S: AsyncRead + Unpin>(stream: &mut S) -> Result<u8> {
    match tokio::time::timeout(WAIT, stream.read_u8()).await {
        Ok(Ok(byte)) => Ok(byte),
        Ok(Err(e)) => Err(e.into()),
        Err(_) => Err(failed("the other side stopped answering")),
    }
}

/// One byte of escaped data.
enum Unescaped {
    Byte(u8),
    /// ZDLE and a subpacket end.
    End(u8),
    /// An escape that means nothing: the data is damaged.
    Bad,
}

async fn unescaped<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Unescaped> {
    loop {
        match byte(stream).await? {
            ZDLE => break,
            // Flow control from the line, not data (data has them escaped).
            XON | XOFF | 0x91 | 0x93 => {}
            other => return Ok(Unescaped::Byte(other)),
        }
    }
    let mut cans = 1;
    loop {
        let next = byte(stream).await?;
        return Ok(match next {
            ZDLE => {
                cans += 1;
                if cans == 5 {
                    return Err(failed("the other side cancelled"));
                }
                continue;
            }
            _ if cans > 1 => Unescaped::Bad,
            ZCRCE..=ZCRCW => Unescaped::End(next),
            ZRUB0 => Unescaped::Byte(0x7f),
            ZRUB1 => Unescaped::Byte(0xff),
            _ if next & 0x60 == 0x40 => Unescaped::Byte(next ^ 0x40),
            _ => Unescaped::Bad,
        });
    }
}

/// Skip to the next header and read it. `Ok(None)`: a header came but was
/// damaged. Five CANs in a row mean the other side cancelled.
pub async fn read_header<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<Option<(Encoding, Header)>> {
    let (mut garbage, mut cans) = (0, 0);
    let mut last = 0;
    loop {
        let next = byte(stream).await?;
        if next == ZDLE {
            cans += 1;
            if cans == 5 {
                return Err(failed("the other side cancelled"));
            }
        } else {
            cans = 0;
        }
        if last == ZPAD && next == ZDLE {
            let encoding = match byte(stream).await? {
                ZHEX => Encoding::Hex,
                ZBIN => Encoding::Bin16,
                ZBIN32 => Encoding::Bin32,
                _ => continue,
            };
            return read_header_body(stream, encoding).await;
        }
        last = next;
        garbage += 1;
        if garbage > MAX_GARBAGE {
            return Err(failed("no ZMODEM header came"));
        }
    }
}

async fn read_header_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    encoding: Encoding,
) -> Result<Option<(Encoding, Header)>> {
    let crc_len = if encoding == Encoding::Bin32 { 4 } else { 2 };
    let mut bytes = Vec::with_capacity(5 + crc_len);
    while bytes.len() < 5 + crc_len {
        let next = match encoding {
            Encoding::Hex => {
                let pair = [byte(stream).await?, byte(stream).await?];
                let text = std::str::from_utf8(&pair).ok();
                match text.and_then(|text| u8::from_str_radix(text, 16).ok()) {
                    Some(value) => value,
                    None => return Ok(None),
                }
            }
            Encoding::Bin16 | Encoding::Bin32 => match unescaped(stream).await? {
                Unescaped::Byte(value) => value,
                Unescaped::End(_) | Unescaped::Bad => return Ok(None),
            },
        };
        bytes.push(next);
    }
    if encoding == Encoding::Hex {
        // CR LF after a hex header; an XON may follow and is skipped as
        // garbage before the next header.
        if byte(stream).await? | 0x80 == b'\r' | 0x80 {
            byte(stream).await?;
        }
    }
    let (body, crc) = bytes.split_at(5);
    let good = match encoding {
        Encoding::Bin32 => crc32(body).to_le_bytes() == crc,
        Encoding::Hex | Encoding::Bin16 => crc16_update(0, body).to_be_bytes() == crc,
    };
    let header = Header::new(body[0], [body[1], body[2], body[3], body[4]]);
    Ok(good.then_some((encoding, header)))
}

/// Read a data subpacket of at most `max` bytes: its data and end
/// (`ZCRCE`, `ZCRCG`, `ZCRCQ` or `ZCRCW`), or `None` if it was damaged.
pub async fn read_subpacket<S: AsyncRead + Unpin>(
    stream: &mut S,
    crc32: bool,
    max: usize,
) -> Result<Option<(Vec<u8>, u8)>> {
    let mut data = Vec::new();
    let end = loop {
        match unescaped(stream).await? {
            Unescaped::Byte(_) if data.len() >= max => return Ok(None),
            Unescaped::Byte(value) => data.push(value),
            Unescaped::End(end) => break end,
            Unescaped::Bad => return Ok(None),
        }
    };
    let mut crc = Vec::with_capacity(4);
    while crc.len() < if crc32 { 4 } else { 2 } {
        match unescaped(stream).await? {
            Unescaped::Byte(value) => crc.push(value),
            Unescaped::End(_) | Unescaped::Bad => return Ok(None),
        }
    }
    let good = if crc32 {
        (!crc32_update(crc32_update(!0, &data), &[end])).to_le_bytes() == crc[..]
    } else {
        crc16_update(crc16_update(0, &data), &[end]).to_be_bytes() == crc[..]
    };
    Ok(good.then_some((data, end)))
}

/// ZRINIT flags: full duplex, can overlap disk and line, CRC-32.
const RECEIVER_FLAGS: u8 = 0x01 | 0x02 | CANFC32;
/// The longest data subpacket accepted (8K, as some senders use).
const MAX_SUBPACKET: usize = 8192;
/// How many damaged headers or subpackets in a row before giving up.
const TRIES: u32 = 10;
/// What `lrzsz` sends to abort: ten CANs, then ten backspaces to wipe
/// them off a terminal.
const ABORT: [u8; 20] = [24, 24, 24, 24, 24, 24, 24, 24, 24, 24, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8];

async fn put<S: AsyncWrite + Unpin>(stream: &mut S, bytes: &[u8]) -> Result<()> {
    stream.write_all(bytes).await?;
    stream.flush().await?;
    Ok(())
}

async fn send_hex<S: AsyncWrite + Unpin>(stream: &mut S, header: Header) -> Result<()> {
    put(stream, &header.encode(Encoding::Hex)).await
}

/// A file being received.
struct Incoming {
    name: String,
    path: PathBuf,
    file: tokio::fs::File,
    offset: u32,
}

/// Receive files (the `rz` side) into `folder`, as new files: one whose
/// name is taken gets a number (the sender chooses the names). `progress` gets the file name and the bytes of that file
/// received so far. Returns the paths written, in order. On an error the
/// other side is told to stop and a file cut off is removed.
pub async fn receive<S>(
    stream: &mut S,
    folder: &Path,
    mut progress: impl FnMut(&str, u64),
) -> Result<Vec<PathBuf>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut current = None;
    let result = receive_files(stream, folder, &mut current, &mut progress).await;
    if result.is_err() {
        let _ = put(stream, &ABORT).await;
        if let Some(incoming) = current {
            drop(incoming.file);
            let _ = tokio::fs::remove_file(&incoming.path).await;
        }
    }
    result
}

async fn receive_files<S>(
    stream: &mut S,
    folder: &Path,
    current: &mut Option<Incoming>,
    progress: &mut impl FnMut(&str, u64),
) -> Result<Vec<PathBuf>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let zrinit = Header::new(ZRINIT, [0, 0, 0, RECEIVER_FLAGS]);
    send_hex(stream, zrinit).await?;
    let mut saved = Vec::new();
    let mut errors = 0;
    loop {
        if errors >= TRIES {
            return Err(failed("too many errors"));
        }
        let Some((encoding, header)) = read_header(stream).await? else {
            errors += 1;
            send_hex(stream, Header::new(ZNAK, [0; 4])).await?;
            continue;
        };
        let crc32 = encoding == Encoding::Bin32;
        match header.kind {
            ZRQINIT => send_hex(stream, zrinit).await?,
            ZSINIT => {
                // The sender's attention string: not needed here.
                read_subpacket(stream, crc32, MAX_SUBPACKET).await?;
                send_hex(stream, Header::with_position(ZACK, 0)).await?;
            }
            ZFILE => {
                let Some((info, _)) = read_subpacket(stream, crc32, MAX_SUBPACKET).await? else {
                    errors += 1;
                    send_hex(stream, Header::new(ZNAK, [0; 4])).await?;
                    continue;
                };
                let (name, _size) = match crate::xmodem::parse_header(&info) {
                    Ok(Some(file)) => file,
                    Ok(None) => return Err(failed("a file without a name was offered")),
                    Err(Error::Xmodem(why)) => return Err(failed(&why)),
                    Err(e) => return Err(e),
                };
                let (path, file) = crate::local_name::create_new(folder, &name).await?;
                *current = Some(Incoming { name, path, file, offset: 0 });
                send_hex(stream, Header::with_position(ZRPOS, 0)).await?;
            }
            ZDATA => {
                let Some(incoming) = current.as_mut() else {
                    return Err(failed("data came before a file"));
                };
                if header.position() != incoming.offset {
                    errors += 1;
                    send_hex(stream, Header::with_position(ZRPOS, incoming.offset)).await?;
                    continue;
                }
                if receive_data(stream, incoming, crc32, progress).await? {
                    errors = 0;
                } else {
                    errors += 1;
                    send_hex(stream, Header::with_position(ZRPOS, incoming.offset)).await?;
                }
            }
            ZEOF => {
                // A ZEOF for another offset is stale: wait for the right one.
                if current.as_ref().is_some_and(|incoming| incoming.offset == header.position()) {
                    if let Some(mut incoming) = current.take() {
                        incoming.file.flush().await?;
                        saved.push(incoming.path);
                    }
                    send_hex(stream, zrinit).await?;
                }
            }
            ZFIN => {
                send_hex(stream, Header::new(ZFIN, [0; 4])).await?;
                // "OO" (over and out) may follow; nothing depends on it.
                let mut over = [0; 2];
                let _ = tokio::time::timeout(OVER, stream.read_exact(&mut over)).await;
                return Ok(saved);
            }
            ZFERR | ZABORT => return Err(failed("the sender stopped the transfer")),
            _ => {}
        }
    }
}

/// Data sent before waiting for the receiver's ZACK (the last subpacket
/// of each window is a ZCRCW).
const WINDOW: u64 = 4096;
const SUBPACKET: usize = 1024;

/// Send files (the `sz` side). `progress` gets the file name and the bytes
/// of that file acknowledged so far. Returns the bytes sent in all. On an
/// error the other side is told to stop.
pub async fn send<S>(
    stream: &mut S,
    files: &[PathBuf],
    mut progress: impl FnMut(&str, u64),
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let result = send_files(stream, files, &mut progress).await;
    if result.is_err() {
        let _ = put(stream, &ABORT).await;
    }
    result
}

/// The next good header from the receiver; damaged ones count as errors.
async fn answer<S: AsyncRead + Unpin>(stream: &mut S, errors: &mut u32) -> Result<Header> {
    loop {
        match read_header(stream).await? {
            Some((_, header)) => match header.kind {
                ZFERR | ZABORT | ZFIN => return Err(failed("the receiver stopped the transfer")),
                _ => return Ok(header),
            },
            None => *errors += 1,
        }
        if *errors >= TRIES {
            return Err(failed("too many errors"));
        }
    }
}

async fn send_files<S>(
    stream: &mut S,
    files: &[PathBuf],
    progress: &mut impl FnMut(&str, u64),
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut errors = 0;
    send_hex(stream, Header::new(ZRQINIT, [0; 4])).await?;
    let zrinit = loop {
        let header = answer(stream, &mut errors).await?;
        if header.kind == ZRINIT {
            break header;
        }
        errors += 1;
        send_hex(stream, Header::new(ZRQINIT, [0; 4])).await?;
    };
    let crc32 = zrinit.flags() & CANFC32 != 0;
    let encoding = if crc32 { Encoding::Bin32 } else { Encoding::Bin16 };
    let mut total = 0;
    for path in files {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        crate::xmodem::check_name(name).map_err(|_| failed(&format!("bad file name {name:?}")))?;
        let mut file = tokio::fs::File::open(path).await?;
        let size = file.metadata().await?.len();
        if size > u64::from(u32::MAX) {
            return Err(failed("files over 4 GiB cannot be sent"));
        }
        let mut offer = Header::new(ZFILE, [0; 4]).encode(encoding);
        let info = format!("{name}\0{size}\0");
        offer.extend(encode_subpacket(info.as_bytes(), ZCRCW, crc32));
        put(stream, &offer).await?;
        let start = loop {
            let header = answer(stream, &mut errors).await?;
            match header.kind {
                ZRPOS => break Some(u64::from(header.position())),
                ZSKIP => break None,
                // A second answer to our ZRQINIT: keep waiting.
                ZRINIT => errors += 1,
                _ => {
                    errors += 1;
                    put(stream, &offer).await?;
                }
            }
            if errors >= TRIES {
                return Err(failed("too many errors"));
            }
        };
        let Some(start) = start else { continue };
        let mut report = |sent| progress(name, sent);
        let data = (&mut file, start, size);
        total += send_data(stream, data, encoding, &mut errors, &mut report).await?;
    }
    send_hex(stream, Header::new(ZFIN, [0; 4])).await?;
    // The receiver's ZFIN; then "over and out".
    let finished = tokio::time::timeout(WAIT, read_header(stream)).await;
    if let Ok(Ok(Some((_, header)))) = finished
        && header.kind == ZFIN
    {
        put(stream, b"OO").await?;
    }
    Ok(total)
}

/// Send one file's data from `start`, then ZEOF, until the receiver is
/// ready for the next file. Returns the bytes sent.
async fn send_data<S>(
    stream: &mut S,
    (file, start, size): (&mut tokio::fs::File, u64, u64),
    encoding: Encoding,
    errors: &mut u32,
    progress: &mut impl FnMut(u64),
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let crc32 = encoding == Encoding::Bin32;
    let mut position = start;
    loop {
        if *errors >= TRIES {
            return Err(failed("too many errors"));
        }
        let at = u32::try_from(position).map_err(|_| failed("position out of range"))?;
        if position >= size {
            put(stream, &Header::with_position(ZEOF, at).encode(encoding)).await?;
            let header = answer(stream, errors).await?;
            match header.kind {
                ZRINIT => return Ok(size - start),
                ZRPOS => position = u64::from(header.position()),
                _ => {}
            }
            *errors += 1;
            continue;
        }
        file.seek(std::io::SeekFrom::Start(position)).await?;
        let mut frame = Header::with_position(ZDATA, at).encode(encoding);
        let mut window = 0;
        while window < WINDOW && position + window < size {
            let mut chunk = vec![0; SUBPACKET];
            let mut filled = 0;
            while filled < SUBPACKET {
                let read = file.read(&mut chunk[filled..]).await?;
                if read == 0 {
                    break;
                }
                filled += read;
            }
            if filled == 0 {
                return Err(failed("the file got shorter while being sent"));
            }
            window += filled as u64;
            let last = window >= WINDOW || position + window >= size;
            let end = if last { ZCRCW } else { ZCRCG };
            frame.extend(encode_subpacket(&chunk[..filled], end, crc32));
        }
        put(stream, &frame).await?;
        let header = answer(stream, errors).await?;
        match header.kind {
            ZACK if u64::from(header.position()) == position + window => {
                position += window;
                *errors = 0;
                progress(position);
            }
            ZRPOS => {
                position = u64::from(header.position());
                *errors += 1;
            }
            _ => *errors += 1,
        }
    }
}

/// How long to wait for "OO" after ZFIN.
const OVER: Duration = Duration::from_millis(500);

/// Read the subpackets of a ZDATA frame into the file. `false`: one was
/// damaged and the caller should ask again from the file's offset.
async fn receive_data<S>(
    stream: &mut S,
    incoming: &mut Incoming,
    crc32: bool,
    progress: &mut impl FnMut(&str, u64),
) -> Result<bool>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    loop {
        let Some((data, end)) = read_subpacket(stream, crc32, MAX_SUBPACKET).await? else {
            return Ok(false);
        };
        incoming.file.write_all(&data).await?;
        let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
        incoming.offset = incoming.offset.wrapping_add(length);
        progress(&incoming.name, u64::from(incoming.offset));
        if end == ZCRCQ || end == ZCRCW {
            send_hex(stream, Header::with_position(ZACK, incoming.offset)).await?;
        }
        if end == ZCRCE || end == ZCRCW {
            return Ok(true);
        }
    }
}

/// What a ZMODEM program on the far side of a terminal announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// A sender (`sz`) sent ZRQINIT: we should receive.
    Sender,
    /// A receiver (`rz`) sent ZRINIT: we should send.
    Receiver,
}

/// `**`, ZDLE, `B`, then 14 hex digits: type, four data bytes, CRC-16.
const HEX_HEADER: usize = 18;

/// Finds the hex ZRQINIT or ZRINIT a far-side `sz`/`rz` prints, in
/// terminal output that may be split anywhere. Only headers with a good
/// CRC count.
#[derive(Debug, Default)]
pub struct Detector {
    seen: Vec<u8>,
}

impl Detector {
    pub fn new() -> Detector {
        Detector::default()
    }

    /// Look at the next output; the first start found in it, if any.
    pub fn feed(&mut self, data: &[u8]) -> Option<Start> {
        let mut found = None;
        for &byte in data {
            self.seen.push(byte);
            while !self.seen.is_empty() && !hex_header_prefix(&self.seen) {
                self.seen.remove(0);
            }
            if self.seen.len() == HEX_HEADER {
                let start = decode_start(&self.seen);
                self.seen.clear();
                if found.is_none() {
                    found = start;
                }
            }
        }
        found
    }
}

/// Whether `seen` can still grow into a hex ZRQINIT or ZRINIT.
fn hex_header_prefix(seen: &[u8]) -> bool {
    seen.iter().enumerate().all(|(i, &byte)| match i {
        0 | 1 => byte == ZPAD,
        2 => byte == ZDLE,
        3 => byte == ZHEX,
        4 => byte == b'0',
        5 => byte == b'0' || byte == b'1',
        _ => byte.is_ascii_hexdigit(),
    })
}

fn decode_start(header: &[u8]) -> Option<Start> {
    let mut bytes = [0u8; 7];
    for (i, pair) in header[4..].chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).ok()?;
        bytes[i] = u8::from_str_radix(text, 16).ok()?;
    }
    let crc = u16::from_be_bytes([bytes[5], bytes[6]]);
    if crc16_update(0, &bytes[..5]) != crc {
        return None;
    }
    match bytes[0] {
        ZRQINIT => Some(Start::Sender),
        ZRINIT => Some(Start::Receiver),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detector_finds_split_starts_with_good_crcs() {
        let zrqinit = Header::new(ZRQINIT, [0; 4]).encode(Encoding::Hex);
        let zrinit = Header::new(ZRINIT, [0, 0, 0, CANFC32]).encode(Encoding::Hex);
        let mut detector = Detector::new();
        assert_eq!(detector.feed(b"$ sz a.txt\r\nrz\r***"), None);
        assert_eq!(detector.feed(&zrqinit[1..9]), None);
        assert_eq!(detector.feed(&zrqinit[9..]), Some(Start::Sender));
        let mut text = b"$ rz\r\n".to_vec();
        text.extend_from_slice(&zrinit);
        assert_eq!(detector.feed(&text), Some(Start::Receiver));
        // One wrong digit breaks the CRC; other frame types do not count.
        let mut bad = zrinit.clone();
        bad[10] = if bad[10] == b'0' { b'1' } else { b'0' };
        assert_eq!(detector.feed(&bad), None);
        let zfin = Header::new(ZFIN, [0; 4]).encode(Encoding::Hex);
        assert_eq!(detector.feed(&zfin), None);
        assert_eq!(detector.feed(b"**\x18B0 plain text"), None);
        assert_eq!(detector.feed(&zrqinit), Some(Start::Sender));
    }

    #[test]
    fn crc32_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    /// The well-known start of `sz`: a hex ZRQINIT.
    #[test]
    fn hex_zrqinit_is_the_well_known_one() {
        let header = Header::new(ZRQINIT, [0; 4]).encode(Encoding::Hex);
        assert_eq!(header, b"**\x18B00000000000000\r\x8a\x11");
        let ack = Header::with_position(ZACK, 0).encode(Encoding::Hex);
        assert_eq!(ack.last(), Some(&0x8a), "no XON after ZACK");
    }

    #[tokio::test]
    async fn headers_round_trip_in_every_encoding() {
        let header = Header::new(ZDATA, [0x18, 0x11, 0x7f, 0x93]);
        for encoding in [Encoding::Hex, Encoding::Bin16, Encoding::Bin32] {
            let mut wire = b"rz waiting...\r\n".to_vec();
            wire.extend(header.encode(encoding));
            let got = read_header(&mut &wire[..]).await.unwrap();
            assert_eq!(got, Some((encoding, header)), "{encoding:?}");
        }
        let mut damaged = header.encode(Encoding::Bin32);
        damaged[4] ^= 0x01;
        assert_eq!(read_header(&mut &damaged[..]).await.unwrap(), None);
        assert_eq!(Header::with_position(ZRPOS, 70_000).position(), 70_000);
    }

    #[tokio::test]
    async fn subpackets_round_trip_and_damage_is_seen() {
        let data: Vec<u8> = (0..=255).collect();
        for crc32 in [false, true] {
            let wire = encode_subpacket(&data, ZCRCG, crc32);
            let got = read_subpacket(&mut &wire[..], crc32, 1024).await.unwrap();
            assert_eq!(got, Some((data.clone(), ZCRCG)));
            let mut damaged = wire.clone();
            damaged[100] ^= 0x01;
            assert_eq!(read_subpacket(&mut &damaged[..], crc32, 1024).await.unwrap(), None);
            assert_eq!(read_subpacket(&mut &wire[..], crc32, 100).await.unwrap(), None);
        }
    }

    #[tokio::test]
    async fn five_cans_cancel() {
        let wire = [b'x', ZDLE, ZDLE, ZDLE, ZDLE, ZDLE];
        let error = read_header(&mut &wire[..]).await.unwrap_err();
        assert!(error.to_string().contains("cancelled"), "{error}");
        let mut data = encode_subpacket(b"ab", ZCRCE, false);
        data.splice(1..1, [ZDLE; 5]);
        assert!(read_subpacket(&mut &data[..], false, 10).await.is_err());
    }

    fn folder(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("wharfterm-zmodem-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn expect(wire: &mut tokio::io::DuplexStream, kind: u8, position: u32) {
        let (_, header) = read_header(wire).await.unwrap().expect("a good header");
        assert_eq!((header.kind, header.position()), (kind, position));
    }

    /// The receiver against a hand-made sender: a file offered, data with
    /// one damaged subpacket (asked again from where it broke), EOF, end.
    #[tokio::test]
    async fn receives_a_file_and_asks_again_after_damage() {
        let to = folder("receive");
        let (mut wire, mut far) = tokio::io::duplex(4096);
        let dir = to.clone();
        let receiver = tokio::spawn(async move { receive(&mut far, &dir, |_, _| {}).await });
        let (_, zrinit) = read_header(&mut wire).await.unwrap().unwrap();
        assert_eq!(zrinit.kind, ZRINIT);
        assert_ne!(zrinit.flags() & CANFC32, 0);

        let mut offer = Header::new(ZFILE, [0; 4]).encode(Encoding::Bin32);
        offer.extend(encode_subpacket(b"a.txt\x005 0 100644\x00", ZCRCW, true));
        wire.write_all(&offer).await.unwrap();
        expect(&mut wire, ZRPOS, 0).await;

        let mut data = Header::with_position(ZDATA, 0).encode(Encoding::Bin32);
        data.extend(encode_subpacket(b"hel", ZCRCG, true));
        let mut damaged = encode_subpacket(b"lo", ZCRCE, true);
        damaged[0] ^= 0x01;
        data.extend(damaged);
        wire.write_all(&data).await.unwrap();
        expect(&mut wire, ZRPOS, 3).await;

        let mut again = Header::with_position(ZDATA, 3).encode(Encoding::Bin32);
        again.extend(encode_subpacket(b"lo", ZCRCE, true));
        again.extend(Header::with_position(ZEOF, 5).encode(Encoding::Hex));
        wire.write_all(&again).await.unwrap();
        // Ready for the next file (ZRINIT carries flags, not a position).
        assert_eq!(read_header(&mut wire).await.unwrap().unwrap().1, zrinit);

        wire.write_all(&Header::new(ZFIN, [0; 4]).encode(Encoding::Hex)).await.unwrap();
        expect(&mut wire, ZFIN, 0).await;
        wire.write_all(b"OO").await.unwrap();
        assert_eq!(receiver.await.unwrap().unwrap(), [to.join("a.txt")]);
        assert_eq!(std::fs::read(to.join("a.txt")).unwrap(), b"hello");
        let _ = std::fs::remove_dir_all(&to);
    }

    /// Our sender and receiver together: several windows, an empty file.
    #[tokio::test]
    async fn send_and_receive_round_trip() {
        let (from, to) = (folder("send-from"), folder("send-to"));
        let big: Vec<u8> = (0..10_000u32).map(|i| (i * 7 % 256) as u8).collect();
        std::fs::write(from.join("big.bin"), &big).unwrap();
        std::fs::write(from.join("empty"), b"").unwrap();
        let files = [from.join("big.bin"), from.join("empty")];
        let (mut near, mut far) = tokio::io::duplex(2048);
        let mut acked = Vec::new();
        let both = async {
            tokio::join!(
                send(&mut near, &files, |_, n| acked.push(n)),
                receive(&mut far, &to, |_, _| {}),
            )
        };
        let (sent, saved) =
            tokio::time::timeout(Duration::from_secs(30), both).await.expect("finished in time");
        assert_eq!(sent.unwrap(), 10_000);
        assert_eq!(acked, [4096, 8192, 10_000]);
        assert_eq!(saved.unwrap(), [to.join("big.bin"), to.join("empty")]);
        assert_eq!(std::fs::read(to.join("big.bin")).unwrap(), big);
        assert_eq!(std::fs::read(to.join("empty")).unwrap(), b"");
        let _ = std::fs::remove_dir_all(&from);
        let _ = std::fs::remove_dir_all(&to);
    }

    /// A name with a path in it is refused and the sender told to stop.
    #[tokio::test]
    async fn a_bad_name_aborts() {
        let to = folder("bad-name");
        let (mut wire, mut far) = tokio::io::duplex(4096);
        let dir = to.clone();
        let receiver = tokio::spawn(async move { receive(&mut far, &dir, |_, _| {}).await });
        read_header(&mut wire).await.unwrap().unwrap();
        let mut offer = Header::new(ZFILE, [0; 4]).encode(Encoding::Bin16);
        offer.extend(encode_subpacket(b"../evil\x001\x00", ZCRCW, false));
        wire.write_all(&offer).await.unwrap();
        let error = receiver.await.unwrap().unwrap_err();
        assert!(error.to_string().contains("not a plain file name"), "{error}");
        // The XON after the ZRINIT hex header, then the abort.
        let mut abort = [0; 21];
        wire.read_exact(&mut abort).await.unwrap();
        assert_eq!(abort[1..], ABORT);
        assert!(std::fs::read_dir(&to).unwrap().next().is_none(), "nothing written");
        let _ = std::fs::remove_dir_all(&to);
    }
}
