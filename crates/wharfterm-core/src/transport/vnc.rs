//! VNC (RFC 6143, the RFB protocol): someone's screen, or a virtual one.
//!
//! The picture comes as ZRLE, Hextile, CopyRect or raw pixels. VNC itself
//! encrypts nothing but the password's answer: over a network that is not
//! trusted it belongs inside SSH.

use std::sync::{Arc, Mutex, MutexGuard};

use des::Des;
use des::cipher::{BlockCipherEncrypt, KeyInit};
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZFlush, MZStatus};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::desktop::{self, Act, Area, Desktop, Frame, Key, Named, Shape, Wire};
use crate::{CloseReason, Error, Event, Input, Result, Session};

pub const PORT: u16 = 5900;

const RAW: i32 = 0;
const COPY_RECT: i32 = 1;
const HEXTILE: i32 = 5;
const ZRLE: i32 = 16;
const CURSOR: i32 = -239;
const DESKTOP_SIZE: i32 = -223;
const EXTENDED_DESKTOP_SIZE: i32 = -308;
/// The clipboard as Unicode, asked for when wanted.
const EXTENDED_CLIPBOARD: i32 = 0xC0A1_E5CE_u32 as i32;

const NO_AUTH: u8 = 1;
const VNC_AUTH: u8 = 2;

/// The most text or packed data taken in one piece.
const LONGEST: usize = 64 << 20;

fn bad(what: impl Into<String>) -> Error {
    Error::Desktop(what.into())
}

/// Begin on `wire`, a fresh connection. [`Error::Auth`]: the server wants a
/// password and got none, or another one; the connection is used up then.
pub async fn connect(
    mut wire: Box<dyn Wire>,
    password: Option<&str>,
) -> Result<(Session, Desktop)> {
    log_in(&mut wire, password).await?;
    // Share the desktop with whoever sees it already.
    wire.write_all(&[1]).await?;
    let mut frame = Frame::default();
    let (width, height) = (wire.read_u16().await?, wire.read_u16().await?);
    frame.resize(width.into(), height.into())?;
    let mut theirs = [0; 16];
    wire.read_exact(&mut theirs).await?;
    frame.name = read_text(&mut wire).await?;

    let mut hello = vec![0, 0, 0, 0];
    // 32 bits, 24 of them colour, low byte first: red, green, blue, nothing.
    hello.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0]);
    let encodings = [
        ZRLE,
        HEXTILE,
        COPY_RECT,
        RAW,
        CURSOR,
        EXTENDED_DESKTOP_SIZE,
        DESKTOP_SIZE,
        EXTENDED_CLIPBOARD,
    ];
    hello.extend([2, 0, 0, encodings.len() as u8]);
    hello.extend(encodings.iter().flat_map(|encoding| encoding.to_be_bytes()));
    hello.extend(ask_update(false, width, height));
    wire.write_all(&hello).await?;

    let (desktop, acts) = Desktop::new(frame);
    let (session, backend) = Session::channel();
    let (reader, writer) = tokio::io::split(wire);
    let (say, said) = mpsc::unbounded_channel();
    let shared = Arc::new(Mutex::new(Shared::default()));
    let mut reading = Reader {
        wire: tokio::io::BufReader::with_capacity(64 * 1024, reader),
        desktop: desktop.clone(),
        say,
        shared: shared.clone(),
        news: backend.events.clone(),
        zlib: InflateState::new_boxed(DataFormat::Zlib),
    };
    let mut input = backend.input;
    tokio::spawn(async move {
        let closing = async {
            while let Some(input) = input.recv().await {
                if input == Input::Close {
                    break;
                }
            }
        };
        let reason = tokio::select! {
            error = reading.run() => CloseReason::Error(error.to_string()),
            error = write(writer, acts, said, shared) => match error {
                Some(error) => CloseReason::Error(error.to_string()),
                None => CloseReason::Normal,
            },
            () = closing => CloseReason::Normal,
        };
        let _ = backend.events.send(Event::Closed(reason)).await;
    });
    Ok((session, desktop))
}

async fn log_in(wire: &mut Box<dyn Wire>, password: Option<&str>) -> Result<()> {
    let mut version = [0; 12];
    wire.read_exact(&mut version).await?;
    let version = String::from_utf8_lossy(&version).into_owned();
    let number = version.strip_prefix("RFB 003.").and_then(|v| v.trim_end().parse::<u32>().ok());
    // Later ones (macOS says 889) and RealVNC's 4 and 5 all speak 3.8.
    let minor = match number {
        Some(..7) => 3,
        Some(7) => 7,
        Some(_) => 8,
        None if version.starts_with("RFB 00") => 8,
        None => return Err(bad("this is not a VNC server")),
    };
    wire.write_all(format!("RFB 003.{minor:03}\n").as_bytes()).await?;
    let kind = if minor == 3 {
        match wire.read_u32().await? {
            0 => return Err(bad(read_text(wire).await?)),
            kind => kind as u8,
        }
    } else {
        let count = wire.read_u8().await?;
        if count == 0 {
            return Err(bad(read_text(wire).await?));
        }
        let mut kinds = vec![0; count.into()];
        wire.read_exact(&mut kinds).await?;
        let Some(kind) = [NO_AUTH, VNC_AUTH].into_iter().find(|kind| kinds.contains(kind)) else {
            return Err(bad(format!(
                "the VNC server only takes logins Wharfterm does not know ({kinds:?}): allow VNC \
                 password authentication there"
            )));
        };
        if kind == VNC_AUTH && password.is_none() {
            return Err(Error::Auth("VNC".into()));
        }
        wire.write_u8(kind).await?;
        kind
    };
    match (kind, password) {
        // Before 3.8 nothing is said about how that went.
        (NO_AUTH, _) if minor < 8 => return Ok(()),
        (NO_AUTH, _) => {}
        (VNC_AUTH, Some(password)) => {
            let mut challenge = [0; 16];
            wire.read_exact(&mut challenge).await?;
            wire.write_all(&answer(challenge, password)).await?;
        }
        (VNC_AUTH, None) => return Err(Error::Auth("VNC".into())),
        _ => {
            return Err(bad(format!(
                "the VNC server wants a login Wharfterm does not know ({kind})"
            )));
        }
    }
    if wire.read_u32().await? == 0 {
        return Ok(());
    }
    // "Too many attempts" is worth saying; a wrong password is asked again.
    let why = if minor == 8 { read_text(wire).await.unwrap_or_default() } else { String::new() };
    match kind == VNC_AUTH && !why.to_lowercase().contains("too many") {
        true => Err(Error::Auth("VNC".into())),
        false => Err(bad(why)),
    }
}

/// The challenge encrypted with the password, whose first eight characters
/// count, each byte's bits the other way round.
fn answer(challenge: [u8; 16], password: &str) -> [u8; 16] {
    let mut key = [0; 8];
    for (key, byte) in key.iter_mut().zip(password.bytes()) {
        *key = byte.reverse_bits();
    }
    let des = Des::new(&key.into());
    let mut out = challenge;
    for block in out.as_chunks_mut::<8>().0 {
        let mut one = [0; 8];
        one.copy_from_slice(block);
        let mut one = one.into();
        des.encrypt_block(&mut one);
        block.copy_from_slice(&one);
    }
    out
}

async fn read_text<R: AsyncRead + Unpin>(wire: &mut R) -> Result<String> {
    let bytes = read_long(wire).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn read_long<R: AsyncRead + Unpin>(wire: &mut R) -> Result<Vec<u8>> {
    let length = wire.read_u32().await? as usize;
    read_bytes(wire, length).await
}

async fn read_bytes<R: AsyncRead + Unpin>(wire: &mut R, length: usize) -> Result<Vec<u8>> {
    if length > LONGEST {
        return Err(bad("the VNC server sent more than makes sense"));
    }
    // Grows with what arrives, not with what is announced.
    let mut bytes = Vec::new();
    wire.take(length as u64).read_to_end(&mut bytes).await?;
    match bytes.len() == length {
        true => Ok(bytes),
        false => Err(bad("the VNC server closed the connection")),
    }
}

fn ask_update(only_changes: bool, width: u16, height: u16) -> Vec<u8> {
    let mut out = vec![3, u8::from(only_changes), 0, 0, 0, 0];
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out
}

/// What reading and writing both need to know.
#[derive(Default)]
struct Shared {
    /// The first screen (id, flags) of a server that takes a new size.
    screen: Option<(u32, u32)>,
    /// The size asked for before that was known.
    wanted: Option<(u16, u16)>,
    /// The server has the clipboard as Unicode.
    unicode: bool,
    /// The text last offered to it.
    offered: String,
}

fn locked(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The clipboard's extension: what a message is, and that it is about text.
mod clip {
    pub const TEXT: u32 = 1;
    pub const CAPS: u32 = 1 << 24;
    pub const REQUEST: u32 = 1 << 25;
    pub const PEEK: u32 = 1 << 26;
    pub const NOTIFY: u32 = 1 << 27;
    pub const PROVIDE: u32 = 1 << 28;
}

fn clip_message(flags: u32, body: &[u8]) -> Vec<u8> {
    let mut out = vec![6, 0, 0, 0];
    out.extend((-(4 + body.len() as i32)).to_be_bytes());
    out.extend(flags.to_be_bytes());
    out.extend(body);
    out
}

struct Reader<R> {
    wire: R,
    desktop: Desktop,
    /// Messages for the server.
    say: mpsc::UnboundedSender<Vec<u8>>,
    shared: Arc<Mutex<Shared>>,
    news: mpsc::Sender<Event>,
    /// ZRLE is one long stream.
    zlib: Box<InflateState>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    /// Take in what the server says until that fails.
    async fn run(&mut self) -> Error {
        loop {
            if let Err(error) = self.message().await {
                return match &error {
                    Error::Io(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                        bad("the VNC server closed the connection")
                    }
                    _ => error,
                };
            }
            // Full: it is about to look anyway.
            let _ = self.news.try_send(Event::Data(Vec::new()));
        }
    }

    async fn message(&mut self) -> Result<()> {
        match self.wire.read_u8().await? {
            0 => {
                self.wire.read_u8().await?;
                for _ in 0..self.wire.read_u16().await? {
                    self.rectangle().await?;
                }
                let (width, height) = {
                    let frame = self.desktop.frame();
                    (frame.width as u16, frame.height as u16)
                };
                let _ = self.say.send(ask_update(true, width, height));
            }
            // Colour maps are for other pixel formats.
            1 => {
                read_bytes(&mut self.wire, 3).await?;
                let count = self.wire.read_u16().await?;
                read_bytes(&mut self.wire, usize::from(count) * 6).await?;
            }
            // The bell.
            2 => {}
            3 => self.cut_text().await?,
            other => return Err(bad(format!("unknown VNC message {other}"))),
        }
        Ok(())
    }

    async fn cut_text(&mut self) -> Result<()> {
        read_bytes(&mut self.wire, 3).await?;
        let length = self.wire.read_i32().await?;
        let bytes = read_bytes(&mut self.wire, length.unsigned_abs() as usize).await?;
        if length >= 0 {
            // Latin-1, by the letter of the protocol.
            let text = bytes.iter().map(|byte| char::from(*byte)).collect();
            self.desktop.frame().copied = Some(text);
            return Ok(());
        }
        let Some((flags, body)) = bytes.split_first_chunk() else { return Ok(()) };
        let flags = u32::from_be_bytes(*flags);
        if flags & clip::CAPS != 0 {
            locked(&self.shared).unicode = flags & clip::TEXT != 0;
            let ours = clip::CAPS | clip::REQUEST | clip::NOTIFY | clip::PROVIDE | clip::TEXT;
            let _ = self.say.send(clip_message(ours, &(LONGEST as u32).to_be_bytes()));
        } else if flags & clip::NOTIFY != 0 && flags & clip::TEXT != 0 {
            let _ = self.say.send(clip_message(clip::REQUEST | clip::TEXT, &[]));
        } else if flags & (clip::REQUEST | clip::PEEK) != 0 {
            let text = locked(&self.shared).offered.clone();
            if flags & clip::PEEK != 0 {
                let has = if text.is_empty() { 0 } else { clip::TEXT };
                let _ = self.say.send(clip_message(clip::NOTIFY | has, &[]));
            } else if flags & clip::TEXT != 0 {
                let text = text.replace("\r\n", "\n").replace('\n', "\r\n") + "\0";
                let mut body = (text.len() as u32).to_be_bytes().to_vec();
                body.extend(text.bytes());
                let packed = miniz_oxide::deflate::compress_to_vec_zlib(&body, 6);
                let _ = self.say.send(clip_message(clip::PROVIDE | clip::TEXT, &packed));
            }
        } else if flags & clip::PROVIDE != 0 && flags & clip::TEXT != 0 {
            // Its end may be missing: a stream that was flushed, not ended.
            let mut state = InflateState::new_boxed(DataFormat::Zlib);
            let body = unpacked(&mut state, body, LONGEST)?;
            if let Some((length, text)) = body.split_first_chunk() {
                let text = &text[..text.len().min(u32::from_be_bytes(*length) as usize)];
                let text = String::from_utf8_lossy(text);
                let text = text.trim_end_matches('\0').replace("\r\n", "\n");
                self.desktop.frame().copied = Some(text);
            }
        }
        Ok(())
    }

    async fn rectangle(&mut self) -> Result<()> {
        let mut head = [0; 12];
        self.wire.read_exact(&mut head).await?;
        let number = |at: usize| usize::from(u16::from_be_bytes([head[at], head[at + 1]]));
        let area = Area::new(number(0), number(2), number(4), number(6));
        let encoding = i32::from_be_bytes([head[8], head[9], head[10], head[11]]);
        match encoding {
            DESKTOP_SIZE => return self.new_size(area),
            EXTENDED_DESKTOP_SIZE => {
                let count = usize::from(self.wire.read_u8().await?);
                let screens = read_bytes(&mut self.wire, 3 + count * 16).await?;
                let number = |at: usize| {
                    let bytes = screens.get(at..at + 4).and_then(|b| b.try_into().ok());
                    u32::from_be_bytes(bytes.unwrap_or_default())
                };
                self.desktop.frame().resizable = true;
                let wanted = {
                    let mut shared = locked(&self.shared);
                    let screen = (number(3), number(15));
                    shared.screen = Some(screen);
                    shared.wanted.take().map(|size| set_size(size, screen))
                };
                if let Some(wanted) = wanted {
                    let _ = self.say.send(wanted);
                }
                // `y` tells how a size that was asked for went: 0 is well.
                return if area.y == 0 { self.new_size(area) } else { Ok(()) };
            }
            CURSOR => return self.cursor(area).await,
            _ => {}
        }
        if !self.desktop.frame().holds(area) {
            return Err(bad("the VNC server drew outside its screen"));
        }
        match encoding {
            RAW => {
                // In rows, to show a big one as it comes.
                for row in 0..area.h {
                    let mut line = vec![0; area.w * 4];
                    self.wire.read_exact(&mut line).await?;
                    line.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
                    let place = Area::new(area.x, area.y + row, area.w, 1);
                    self.desktop.frame().put(place, &line);
                }
            }
            COPY_RECT => {
                let from = (self.wire.read_u16().await?, self.wire.read_u16().await?);
                self.desktop.frame().copy((from.0.into(), from.1.into()), area);
            }
            HEXTILE => self.hextile(area).await?,
            ZRLE => {
                let packed = read_long(&mut self.wire).await?;
                // The most it can come to: every pixel a run of its own.
                let most = area.w * area.h * 5 + (area.w / 64 + 1) * (area.h / 64 + 1) * 512;
                let plain = unpacked(&mut self.zlib, &packed, most)?;
                zrle(&mut self.desktop.frame(), area, &plain)?;
            }
            other => return Err(bad(format!("unknown VNC encoding {other}"))),
        }
        Ok(())
    }

    fn new_size(&mut self, area: Area) -> Result<()> {
        let mut frame = self.desktop.frame();
        if (frame.width, frame.height) != (area.w, area.h) {
            frame.resize(area.w, area.h)?;
            let _ = self.say.send(ask_update(false, area.w as u16, area.h as u16));
        }
        Ok(())
    }

    async fn cursor(&mut self, area: Area) -> Result<()> {
        let mut pixels = read_bytes(&mut self.wire, area.w * area.h * 4).await?;
        let stride = area.w.div_ceil(8);
        let mask = read_bytes(&mut self.wire, stride * area.h).await?;
        for (at, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (at % area.w, at / area.w);
            let seen = mask[y * stride + x / 8] & (0x80 >> (x % 8)) != 0;
            pixel[3] = if seen { 255 } else { 0 };
        }
        let shape = Shape { w: area.w, h: area.h, hot: (area.x, area.y), pixels };
        self.desktop.frame().shape = Some(Arc::new(shape));
        Ok(())
    }

    async fn hextile(&mut self, area: Area) -> Result<()> {
        let (mut back, mut front) = ([0, 0, 0, 255], [0, 0, 0, 255]);
        for y in (0..area.h).step_by(16) {
            for x in (0..area.w).step_by(16) {
                let (w, h) = ((area.w - x).min(16), (area.h - y).min(16));
                let place = Area::new(area.x + x, area.y + y, w, h);
                let kind = self.wire.read_u8().await?;
                if kind & 1 != 0 {
                    let mut tile = read_bytes(&mut self.wire, w * h * 4).await?;
                    tile.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
                    self.desktop.frame().put(place, &tile);
                    continue;
                }
                if kind & 2 != 0 {
                    back = self.colour().await?;
                }
                if kind & 4 != 0 {
                    front = self.colour().await?;
                }
                let mut tile = back.repeat(w * h);
                let count = if kind & 8 != 0 { self.wire.read_u8().await? } else { 0 };
                for _ in 0..count {
                    let colour = if kind & 16 != 0 { self.colour().await? } else { front };
                    let (at, size) = (self.wire.read_u8().await?, self.wire.read_u8().await?);
                    let (left, top) = (usize::from(at >> 4), usize::from(at & 15));
                    let (right, bottom) = (size >> 4, size & 15);
                    for row in top..(top + usize::from(bottom) + 1).min(h) {
                        for col in left..(left + usize::from(right) + 1).min(w) {
                            let at = (row * w + col) * 4;
                            tile[at..at + 4].copy_from_slice(&colour);
                        }
                    }
                }
                self.desktop.frame().put(place, &tile);
            }
        }
        Ok(())
    }

    async fn colour(&mut self) -> Result<[u8; 4]> {
        let mut pixel = [0; 4];
        self.wire.read_exact(&mut pixel).await?;
        pixel[3] = 255;
        Ok(pixel)
    }
}

/// The next piece of a zlib stream, which may come to `most` bytes.
fn unpacked(state: &mut InflateState, mut packed: &[u8], most: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut piece = vec![0; 64 * 1024];
    loop {
        let result = inflate(state, packed, &mut piece, MZFlush::None);
        packed = &packed[result.bytes_consumed..];
        out.extend(&piece[..result.bytes_written]);
        if out.len() > most {
            return Err(bad("the VNC server sent more than makes sense"));
        }
        match result.status {
            Ok(MZStatus::StreamEnd) => return Ok(out),
            // More may be waiting inside when the piece came back full.
            Ok(_) if !packed.is_empty() || result.bytes_written == piece.len() => {}
            Ok(_) | Err(miniz_oxide::MZError::Buf) => return Ok(out),
            Err(_) => return Err(bad("the VNC server sent damaged data")),
        }
        if result.bytes_consumed == 0 && result.bytes_written == 0 {
            return Err(bad("the VNC server sent damaged data"));
        }
    }
}

/// Draw the unpacked ZRLE data of `area`.
fn zrle(frame: &mut Frame, area: Area, mut data: &[u8]) -> Result<()> {
    fn take<'a>(data: &mut &'a [u8], count: usize) -> Result<&'a [u8]> {
        let (head, rest) =
            data.split_at_checked(count).ok_or_else(|| bad("the VNC server sent damaged data"))?;
        *data = rest;
        Ok(head)
    }
    fn colour(data: &mut &[u8]) -> Result<[u8; 4]> {
        let rgb = take(data, 3)?;
        Ok([rgb[0], rgb[1], rgb[2], 255])
    }
    /// How often a pixel is repeated.
    fn run(data: &mut &[u8]) -> Result<usize> {
        let mut length = 1;
        loop {
            let byte = take(data, 1)?[0];
            length += usize::from(byte);
            if byte != 255 {
                return Ok(length);
            }
        }
    }
    for y in (0..area.h).step_by(64) {
        for x in (0..area.w).step_by(64) {
            let (w, h) = ((area.w - x).min(64), (area.h - y).min(64));
            let kind = take(&mut data, 1)?[0];
            let colours = usize::from(kind & 127);
            let mut palette = Vec::with_capacity(colours);
            if kind != 128 {
                for _ in 0..colours {
                    palette.push(colour(&mut data)?);
                }
            }
            let of = |at: usize| palette.get(at).copied().unwrap_or([0, 0, 0, 255]);
            let mut tile: Vec<u8> = Vec::with_capacity(w * h * 4);
            match kind {
                0 => {
                    for rgb in take(&mut data, w * h * 3)?.as_chunks::<3>().0 {
                        tile.extend([rgb[0], rgb[1], rgb[2], 255]);
                    }
                }
                1 => tile = of(0).repeat(w * h),
                2..=16 => {
                    let bits = match colours {
                        2 => 1,
                        3 | 4 => 2,
                        _ => 4,
                    };
                    for _ in 0..h {
                        let row = take(&mut data, (w * bits).div_ceil(8))?;
                        for col in 0..w {
                            let shift = 8 - bits - (col * bits) % 8;
                            let at = row[col * bits / 8] >> shift & ((1 << bits) - 1);
                            tile.extend(of(at.into()));
                        }
                    }
                }
                128 | 130.. => {
                    while tile.len() < w * h * 4 {
                        let (pixel, length) = if kind == 128 {
                            (colour(&mut data)?, run(&mut data)?)
                        } else {
                            let at = take(&mut data, 1)?[0];
                            let length = if at & 128 != 0 { run(&mut data)? } else { 1 };
                            (of(usize::from(at & 127)), length)
                        };
                        let left = w * h - tile.len() / 4;
                        tile.extend(pixel.repeat(length.min(left)));
                    }
                }
                _ => return Err(bad("the VNC server sent damaged data")),
            }
            frame.put(Area::new(area.x + x, area.y + y, w, h), &tile);
        }
    }
    Ok(())
}

/// Ask for a desktop of `size` with one screen.
fn set_size((width, height): (u16, u16), (id, flags): (u32, u32)) -> Vec<u8> {
    let mut out = vec![251, 0];
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.extend([1, 0]);
    out.extend(id.to_be_bytes());
    out.extend([0; 4]);
    out.extend(width.to_be_bytes());
    out.extend(height.to_be_bytes());
    out.extend(flags.to_be_bytes());
    out
}

/// Send what is done and `said` until the window is gone (`None`) or that
/// fails.
async fn write<W: AsyncWrite + Unpin>(
    mut wire: W,
    mut acts: mpsc::UnboundedReceiver<Act>,
    mut said: mpsc::UnboundedReceiver<Vec<u8>>,
    shared: Arc<Mutex<Shared>>,
) -> Option<Error> {
    loop {
        let bytes = tokio::select! {
            bytes = said.recv() => bytes?,
            acts = desktop::next_acts(&mut acts) => {
                acts?.into_iter().flat_map(|act| message_of(act, &shared)).collect()
            }
        };
        let sent = async {
            wire.write_all(&bytes).await?;
            wire.flush().await
        };
        if let Err(error) = sent.await {
            return Some(error.into());
        }
    }
}

fn message_of(act: Act, shared: &Mutex<Shared>) -> Vec<u8> {
    let mouse = |buttons: u8, x: u16, y: u16| {
        let mut out = vec![5, buttons];
        out.extend(x.to_be_bytes());
        out.extend(y.to_be_bytes());
        out
    };
    match act {
        Act::Mouse { x, y, buttons } => {
            let held = [(buttons.left, 1), (buttons.middle, 2), (buttons.right, 4)];
            mouse(held.iter().filter(|(held, _)| *held).map(|(_, bit)| bit).sum(), x, y)
        }
        Act::Wheel { x, y, right, down } => {
            // A step is a press of a button of its own.
            let step = |steps: i16, less: u8, more: u8| {
                let button = if steps < 0 { less } else { more };
                [mouse(button, x, y), mouse(0, x, y)].concat().repeat(steps.unsigned_abs().into())
            };
            [step(down, 8, 16), step(right, 32, 64)].concat()
        }
        Act::Key { key, down } => {
            let mut out = vec![4, u8::from(down), 0, 0];
            out.extend(keysym(key).to_be_bytes());
            out
        }
        Act::Copied(text) => {
            let mut shared = locked(shared);
            if shared.unicode {
                shared.offered = text;
                return clip_message(clip::NOTIFY | clip::TEXT, &[]);
            }
            let text: Vec<u8> =
                text.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect();
            let mut out = vec![6, 0, 0, 0];
            out.extend((text.len() as u32).to_be_bytes());
            out.extend(text);
            out
        }
        Act::Resize { width, height, .. } => {
            let mut shared = locked(shared);
            match shared.screen {
                Some(screen) => set_size((width, height), screen),
                None => {
                    shared.wanted = Some((width, height));
                    Vec::new()
                }
            }
        }
    }
}

/// The key's number in X11, which VNC uses.
fn keysym(key: Key) -> u32 {
    match key {
        Key::Char(c @ (' '..='~' | '\u{a0}'..='\u{ff}')) => c.into(),
        Key::Char(c) => 0x0100_0000 | u32::from(c),
        Key::Named(named) => match named {
            Named::Enter => 0xff0d,
            Named::Tab => 0xff09,
            Named::Backspace => 0xff08,
            Named::Escape => 0xff1b,
            Named::Insert => 0xff63,
            Named::Delete => 0xffff,
            Named::Home => 0xff50,
            Named::Left => 0xff51,
            Named::Up => 0xff52,
            Named::Right => 0xff53,
            Named::Down => 0xff54,
            Named::PageUp => 0xff55,
            Named::PageDown => 0xff56,
            Named::End => 0xff57,
            Named::F(n) => 0xffbd + u32::from(n),
            Named::Shift => 0xffe1,
            Named::Ctrl => 0xffe3,
            Named::Alt => 0xffe9,
            Named::Super => 0xffeb,
            Named::PrintScreen => 0xff61,
        },
    }
}

#[cfg(test)]
mod tests;
