//! XMODEM (128-byte blocks, CRC-16 or checksum; 1K blocks are accepted
//! when receiving) over any byte stream, for serial sessions.
//!
//! XMODEM cannot tell the file's real end: the last block is padded with
//! `0x1A`, and a received file keeps that padding. YMODEM batches
//! ([`send_batch`], [`receive_batch`]) announce each file's name and size
//! first, so the padding is cut.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::Error;

type Result<T> = std::result::Result<T, Error>;

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const PAD: u8 = 0x1a;
/// Sent by a receiver that wants CRC-16.
const CRC_MODE: u8 = b'C';

const BLOCK: usize = 128;
/// How often a block is sent (or the start asked for) before giving up.
const TRIES: u32 = 10;
/// How long to wait for the other side, each time.
const WAIT: Duration = Duration::from_secs(10);
/// How long the line must stay silent before a damaged block is answered.
const QUIET: Duration = Duration::from_secs(1);

/// The receiver's timing: [`WAIT`] and [`QUIET`], shorter in tests.
#[derive(Clone, Copy)]
struct Timing {
    wait: Duration,
    quiet: Duration,
}

const TIMING: Timing = Timing { wait: WAIT, quiet: QUIET };

/// CRC-16/XMODEM (polynomial 0x1021, start 0).
pub fn crc16(data: &[u8]) -> u16 {
    crc16_update(0, data)
}

/// Continue a CRC-16/XMODEM over more data.
pub(crate) fn crc16_update(mut crc: u16, data: &[u8]) -> u16 {
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

fn checksum(data: &[u8]) -> u8 {
    data.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte))
}

fn failed(why: &str) -> Error {
    Error::Xmodem(why.to_owned())
}

async fn read_byte<S: AsyncRead + Unpin>(stream: &mut S) -> Result<u8> {
    let mut byte = [0];
    match tokio::time::timeout(WAIT, stream.read_exact(&mut byte)).await {
        Ok(Ok(_)) => Ok(byte[0]),
        Ok(Err(e)) => Err(e.into()),
        Err(_) => Err(failed("the other side stopped answering")),
    }
}

async fn write<S: AsyncWrite + Unpin>(stream: &mut S, bytes: &[u8]) -> Result<()> {
    stream.write_all(bytes).await?;
    stream.flush().await?;
    Ok(())
}

/// Send all of `data`. Waits for the receiver to start (`C` for CRC-16,
/// NAK for checksums). `progress` gets the bytes sent so far. Returns the
/// number of bytes sent, padding not counted.
pub async fn send<S, R>(stream: &mut S, data: &mut R, mut progress: impl FnMut(u64)) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let crc = wait_start(stream).await?;
    send_blocks(stream, data, &mut progress, crc, BLOCK).await
}

/// Wait for the receiver to ask for blocks: `true` for CRC-16, `false` for
/// checksums.
async fn wait_start<S: AsyncRead + Unpin>(stream: &mut S) -> Result<bool> {
    loop {
        match read_byte(stream).await? {
            CRC_MODE => return Ok(true),
            NAK => return Ok(false),
            CAN => return Err(failed("the receiver cancelled")),
            // Noise before the start: keep waiting.
            _ => {}
        }
    }
}

/// Send `data` in blocks of `size` (128 or 1024) numbered from 1, then EOT.
async fn send_blocks<S, R>(
    stream: &mut S,
    data: &mut R,
    progress: &mut impl FnMut(u64),
    crc: bool,
    size: usize,
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    let mut number: u8 = 1;
    let mut sent = 0;
    loop {
        let mut block = vec![PAD; size];
        let filled = fill(data, &mut block).await?;
        if filled == 0 {
            break;
        }
        exchange(stream, &packet(number, &block, crc)).await?;
        sent += filled as u64;
        progress(sent);
        number = number.wrapping_add(1);
    }
    exchange(stream, &[EOT]).await?;
    Ok(sent)
}

/// A block as it goes on the wire: SOH (128 bytes) or STX (1024), its
/// number, the data and its CRC-16 or checksum.
fn packet(number: u8, block: &[u8], crc: bool) -> Vec<u8> {
    let start = if block.len() == BLOCK { SOH } else { STX };
    let mut packet = vec![start, number, !number];
    packet.extend_from_slice(block);
    if crc {
        packet.extend_from_slice(&crc16(block).to_be_bytes());
    } else {
        packet.push(checksum(block));
    }
    packet
}

/// Send `packet` until the receiver acknowledges it.
async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, packet: &[u8]) -> Result<()> {
    for _ in 0..TRIES {
        write(stream, packet).await?;
        match read_byte(stream).await? {
            ACK => return Ok(()),
            CAN => return Err(failed("the receiver cancelled")),
            _ => {}
        }
    }
    Err(failed("too many errors"))
}

/// Read up to a full block; fewer bytes only at the end of `data`.
async fn fill<R: AsyncRead + Unpin>(data: &mut R, block: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < block.len() {
        let read = data.read(&mut block[filled..]).await?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

/// Receive a file into `out`, asking for CRC-16. `progress` gets the bytes
/// received so far. Returns the number of bytes written (with padding).
pub async fn receive<S, W>(stream: &mut S, out: &mut W, progress: impl FnMut(u64)) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
    W: AsyncWrite + Unpin,
{
    receive_timed(stream, out, progress, TIMING, None).await
}

/// Receive blocks numbered from 1 until EOT. With a `limit`, bytes past it
/// (the padding of the last block) are not written.
async fn receive_timed<S, W>(
    stream: &mut S,
    out: &mut W,
    mut progress: impl FnMut(u64),
    timing: Timing,
    limit: Option<u64>,
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut expected: u8 = 1;
    let mut received = 0;
    let mut errors = 0;
    let mut answer = CRC_MODE;
    loop {
        write(stream, &[answer]).await?;
        let size = match read_byte(stream).await? {
            SOH => BLOCK,
            STX => 1024,
            EOT => {
                write(stream, &[ACK]).await?;
                out.flush().await?;
                return Ok(received);
            }
            CAN => return Err(failed("the sender cancelled")),
            _ => 0,
        };
        let block = match size {
            0 => None,
            size => read_block(stream, size, timing.wait).await?,
        };
        match block {
            Some((number, data)) if number == expected => {
                let room = limit.map_or(u64::MAX, |limit| limit.saturating_sub(received));
                let keep = (data.len() as u64).min(room) as usize;
                out.write_all(&data[..keep]).await?;
                received += keep as u64;
                progress(received);
                expected = expected.wrapping_add(1);
                (answer, errors) = (ACK, 0);
            }
            // The sender missed our ACK and sent the last block again.
            Some((number, _)) if number == expected.wrapping_sub(1) => answer = ACK,
            Some(_) => {
                write(stream, &[CAN, CAN]).await?;
                return Err(failed("blocks out of order"));
            }
            None => {
                errors += 1;
                if errors >= TRIES {
                    write(stream, &[CAN, CAN]).await?;
                    return Err(failed("too many errors"));
                }
                // Whatever is still coming belongs to the damaged block (or
                // to a resend we are out of step with): drop it, so the
                // block after our NAK is read from its first byte.
                purge(stream, timing).await?;
                answer = NAK;
            }
        }
    }
}

/// Read and drop bytes until the line has been silent for `timing.quiet`.
/// Fails if it never goes silent within `timing.wait`.
async fn purge<S: AsyncRead + Unpin>(stream: &mut S, timing: Timing) -> Result<()> {
    let deadline = tokio::time::Instant::now() + timing.wait;
    let mut junk = [0; 256];
    loop {
        if tokio::time::Instant::now() >= deadline {
            return Err(failed("the line never went quiet"));
        }
        match tokio::time::timeout(timing.quiet, stream.read(&mut junk)).await {
            Ok(Ok(0)) => return Err(failed("the line was closed")),
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => return Ok(()),
        }
    }
}

/// The rest of a block after its first byte: its number and data, or `None`
/// if it arrived damaged or did not arrive whole within `wait`.
async fn read_block<S: AsyncRead + Unpin>(
    stream: &mut S,
    size: usize,
    wait: Duration,
) -> Result<Option<(u8, Vec<u8>)>> {
    let mut rest = vec![0; 2 + size + 2];
    match tokio::time::timeout(wait, stream.read_exact(&mut rest)).await {
        Ok(result) => drop(result?),
        Err(_) => return Ok(None),
    }
    let (number, inverse) = (rest[0], rest[1]);
    let data = rest[2..2 + size].to_vec();
    let crc = u16::from_be_bytes([rest[2 + size], rest[3 + size]]);
    Ok((number == !inverse && crc == crc16(&data)).then_some((number, data)))
}

/// YMODEM batch send: each file is announced in block 0 (name and size,
/// so the receiver can cut the padding), then sent in 1K blocks; an empty
/// block 0 ends the batch. `progress` gets the file name and the bytes of
/// that file sent so far. Returns the bytes sent in all.
pub async fn send_batch<S>(
    stream: &mut S,
    files: &[PathBuf],
    mut progress: impl FnMut(&str, u64),
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut total = 0;
    for path in files {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        check_name(name)?;
        let mut file = tokio::fs::File::open(path).await?;
        let size = file.metadata().await?.len();
        wait_crc(stream).await?;
        exchange(stream, &header(Some((name, size)))?).await?;
        wait_crc(stream).await?;
        let mut file_progress = |sent| progress(name, sent);
        total += send_blocks(stream, &mut file, &mut file_progress, true, 1024).await?;
    }
    wait_crc(stream).await?;
    exchange(stream, &header(None)?).await?;
    Ok(total)
}

/// YMODEM always uses CRC-16; a receiver asking for checksums is XMODEM only.
async fn wait_crc<S: AsyncRead + Unpin>(stream: &mut S) -> Result<()> {
    match wait_start(stream).await? {
        true => Ok(()),
        false => Err(failed("the receiver does not speak YMODEM (it asked for checksums)")),
    }
}

/// Block 0: `name NUL size NUL`, or all zeros to end the batch.
fn header(file: Option<(&str, u64)>) -> Result<Vec<u8>> {
    let mut content = Vec::new();
    if let Some((name, size)) = file {
        content.extend_from_slice(name.as_bytes());
        content.push(0);
        content.extend_from_slice(size.to_string().as_bytes());
        content.push(0);
    }
    let size = if content.len() <= BLOCK { BLOCK } else { 1024 };
    if content.len() > size {
        return Err(failed("file name too long"));
    }
    content.resize(size, 0);
    Ok(packet(0, &content, true))
}

/// A name the receiver can use as is: not empty, not `.` or `..`, no path
/// separators (either platform's), drive colons or NULs.
pub(crate) fn check_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
        return Err(failed(&format!("not a plain file name: {name:?}")));
    }
    Ok(())
}

/// The file announced by block 0, or `None` at the end of the batch. The
/// size is optional in YMODEM.
pub(crate) fn parse_header(block: &[u8]) -> Result<Option<(String, Option<u64>)>> {
    let mut fields = block.split(|&byte| byte == 0);
    let name = fields.next().unwrap_or_default();
    if name.is_empty() {
        return Ok(None);
    }
    let name = std::str::from_utf8(name).map_err(|_| failed("file name is not UTF-8"))?;
    check_name(name)?;
    let info = fields.next().unwrap_or_default();
    let size = info.split(|&byte| byte == b' ').next().unwrap_or_default();
    let size = std::str::from_utf8(size).ok().and_then(|size| size.parse().ok());
    Ok(Some((name.to_owned(), size)))
}

/// YMODEM batch receive into `folder` (files of the same name are
/// replaced). `progress` gets the file name and the bytes of that file
/// received so far. Returns the paths written, in order. A file cut off by
/// an error is removed.
pub async fn receive_batch<S>(
    stream: &mut S,
    folder: &Path,
    progress: impl FnMut(&str, u64),
) -> Result<Vec<PathBuf>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    receive_batch_timed(stream, folder, progress, TIMING).await
}

async fn receive_batch_timed<S>(
    stream: &mut S,
    folder: &Path,
    mut progress: impl FnMut(&str, u64),
    timing: Timing,
) -> Result<Vec<PathBuf>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut saved = Vec::new();
    loop {
        let block = read_header(stream, timing).await?;
        let (name, size) = match parse_header(&block) {
            Ok(Some(file)) => file,
            Ok(None) => {
                write(stream, &[ACK]).await?;
                return Ok(saved);
            }
            Err(e) => {
                write(stream, &[CAN, CAN]).await?;
                return Err(e);
            }
        };
        write(stream, &[ACK]).await?;
        let path = folder.join(&name);
        let mut file = tokio::fs::File::create(&path).await?;
        let file_progress = |received| progress(&name, received);
        let result = receive_timed(stream, &mut file, file_progress, timing, size).await;
        drop(file);
        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(e);
        }
        saved.push(path);
    }
}

/// Ask for block 0 (with `C`, NAK after damage) and return its data.
async fn read_header<S>(stream: &mut S, timing: Timing) -> Result<Vec<u8>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut answer = CRC_MODE;
    for _ in 0..TRIES {
        write(stream, &[answer]).await?;
        let size = match read_byte(stream).await? {
            SOH => BLOCK,
            STX => 1024,
            CAN => return Err(failed("the sender cancelled")),
            _ => 0,
        };
        let block = match size {
            0 => None,
            size => read_block(stream, size, timing.wait).await?,
        };
        match block {
            Some((0, data)) => return Ok(data),
            _ => {
                purge(stream, timing).await?;
                answer = NAK;
            }
        }
    }
    write(stream, &[CAN, CAN]).await?;
    Err(failed("too many errors"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc16(b"123456789"), 0x31c3);
        assert_eq!(checksum(&[0xff, 0x02]), 0x01);
    }

    #[tokio::test]
    async fn round_trip() {
        let data: Vec<u8> = (0..300u32).map(|i| i as u8).collect();
        let (mut a, mut b) = tokio::io::duplex(64);
        let sender = async {
            let mut seen = Vec::new();
            let sent = send(&mut a, &mut &data[..], |n| seen.push(n)).await.unwrap();
            (sent, seen)
        };
        let mut out = Vec::new();
        let ((sent, seen), received) = tokio::join!(sender, receive(&mut b, &mut out, |_| {}));
        assert_eq!((sent, seen), (300, vec![128, 256, 300]));
        assert_eq!(received.unwrap(), 384);
        assert_eq!(&out[..300], &data[..]);
        assert!(out[300..].iter().all(|&byte| byte == PAD));
    }

    /// A 128-byte block of `fill` as a sender puts it on the wire, with CRC-16.
    fn block(number: u8, fill: u8) -> Vec<u8> {
        packet(number, &[fill; BLOCK], true)
    }

    const FAST: Timing =
        Timing { wait: Duration::from_millis(300), quiet: Duration::from_millis(50) };

    /// A receiver with [`FAST`] timing on the far end of a pipe, filling a
    /// `Vec`.
    fn spawn_receiver(
        mut far: tokio::io::DuplexStream,
    ) -> tokio::task::JoinHandle<Result<Vec<u8>>> {
        tokio::spawn(async move {
            let mut out = Vec::new();
            receive_timed(&mut far, &mut out, |_| {}, FAST, None).await.map(|_| out)
        })
    }

    async fn answer(wire: &mut tokio::io::DuplexStream) -> u8 {
        let mut byte = [0];
        wire.read_exact(&mut byte).await.unwrap();
        byte[0]
    }

    #[tokio::test]
    async fn damaged_and_repeated_blocks() {
        let (mut wire, far) = tokio::io::duplex(1024);
        let receiver = spawn_receiver(far);
        assert_eq!(answer(&mut wire).await, CRC_MODE);
        let mut damaged = block(1, b'a');
        damaged[10] ^= 0xff;
        wire.write_all(&damaged).await.unwrap();
        assert_eq!(answer(&mut wire).await, NAK);
        wire.write_all(&block(1, b'a')).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK);
        wire.write_all(&block(1, b'a')).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK, "a repeat is acknowledged");
        wire.write_all(&[EOT]).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK);
        assert_eq!(receiver.await.unwrap().unwrap(), vec![b'a'; BLOCK]);
    }

    /// The tail of a damaged block (here: noise after it) is dropped before
    /// the one NAK, so the resent block is read from its first byte.
    #[tokio::test]
    async fn noise_after_a_damaged_block_is_purged() {
        let (mut wire, far) = tokio::io::duplex(1024);
        let receiver = spawn_receiver(far);
        assert_eq!(answer(&mut wire).await, CRC_MODE);
        let mut damaged = block(1, b'a');
        damaged[10] ^= 0xff;
        damaged.extend_from_slice(&[0; 40]);
        wire.write_all(&damaged).await.unwrap();
        assert_eq!(answer(&mut wire).await, NAK);
        wire.write_all(&block(1, b'a')).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK, "one NAK, then the resend is taken");
        wire.write_all(&[EOT]).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK);
        assert_eq!(receiver.await.unwrap().unwrap(), vec![b'a'; BLOCK]);
    }

    /// A block cut short is answered with NAK once the wait runs out.
    #[tokio::test]
    async fn block_cut_short_is_asked_again() {
        let (mut wire, far) = tokio::io::duplex(1024);
        let receiver = spawn_receiver(far);
        assert_eq!(answer(&mut wire).await, CRC_MODE);
        wire.write_all(&block(1, b'b')[..100]).await.unwrap();
        assert_eq!(answer(&mut wire).await, NAK);
        wire.write_all(&block(1, b'b')).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK);
        wire.write_all(&[EOT]).await.unwrap();
        assert_eq!(answer(&mut wire).await, ACK);
        assert_eq!(receiver.await.unwrap().unwrap(), vec![b'b'; BLOCK]);
    }

    /// A fresh, empty folder under the temp dir for one test.
    fn folder(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("marsa-ymodem-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn batch_round_trip_cuts_the_padding() {
        let from = folder("from");
        let to = folder("to");
        let big: Vec<u8> = (0..1500u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(from.join("big file.bin"), &big).unwrap();
        std::fs::write(from.join("empty"), b"").unwrap();
        let files = [from.join("big file.bin"), from.join("empty")];
        let (mut a, mut b) = tokio::io::duplex(256);
        let sender = async {
            let mut seen = Vec::new();
            let sent = send_batch(&mut a, &files, |name, n| seen.push((name.to_owned(), n)));
            (sent.await.unwrap(), seen)
        };
        let receiver = receive_batch_timed(&mut b, &to, |_, _| {}, FAST);
        let ((sent, seen), saved) = tokio::join!(sender, receiver);
        assert_eq!(sent, 1500);
        assert_eq!(seen, [("big file.bin".to_owned(), 1024), ("big file.bin".to_owned(), 1500)]);
        assert_eq!(saved.unwrap(), [to.join("big file.bin"), to.join("empty")]);
        assert_eq!(std::fs::read(to.join("big file.bin")).unwrap(), big);
        assert_eq!(std::fs::read(to.join("empty")).unwrap(), b"");
        let _ = std::fs::remove_dir_all(&from);
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn headers() {
        let block = header(Some(("a.txt", 300))).unwrap();
        assert_eq!(&block[..3], &[SOH, 0, 0xff]);
        let data = &block[3..3 + BLOCK];
        assert_eq!(parse_header(data).unwrap(), Some(("a.txt".to_owned(), Some(300))));
        // Size followed by a date and mode, as `sb` sends them; no size at all.
        let with_date = b"b\x00300 14527405121 100644\x00\x00";
        assert_eq!(parse_header(with_date).unwrap(), Some(("b".to_owned(), Some(300))));
        assert_eq!(parse_header(b"c\x00\x00").unwrap(), Some(("c".to_owned(), None)));
        assert_eq!(parse_header(&[0; BLOCK]).unwrap(), None);
        let long = "n".repeat(200);
        assert_eq!(header(Some((&long, 1))).unwrap()[0], STX);
        for bad in ["../x", "dir/x", "c:x", "a\\b", ".."] {
            let block = [bad.as_bytes(), b"\x001\x00"].concat();
            assert!(parse_header(&block).is_err(), "{bad} must be refused");
        }
    }

    /// A damaged block 0 is asked again; a bad name cancels the batch.
    #[tokio::test]
    async fn damaged_header_and_bad_name() {
        let (mut wire, mut far) = tokio::io::duplex(1024);
        let to = folder("bad");
        let dir = to.clone();
        let receiver =
            tokio::spawn(async move { receive_batch_timed(&mut far, &dir, |_, _| {}, FAST).await });
        assert_eq!(answer(&mut wire).await, CRC_MODE);
        let mut damaged = header(Some(("ok", 1))).unwrap();
        damaged[5] ^= 0xff;
        wire.write_all(&damaged).await.unwrap();
        assert_eq!(answer(&mut wire).await, NAK);
        let bad = [b"../evil".as_slice(), &[0; BLOCK - 7]].concat();
        wire.write_all(&packet(0, &bad, true)).await.unwrap();
        assert_eq!(answer(&mut wire).await, CAN);
        let error = receiver.await.unwrap().unwrap_err();
        assert!(error.to_string().contains("not a plain file name"), "{error}");
        assert!(std::fs::read_dir(&to).unwrap().next().is_none(), "nothing written");
        let _ = std::fs::remove_dir_all(&to);
    }
}
