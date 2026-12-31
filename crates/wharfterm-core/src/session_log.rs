//! Session logs: what a session printed, written to a file as it arrives.
//!
//! `Raw` keeps every byte (replayable with `cat`). `Text` keeps what a
//! person reads: escape sequences (colors, cursor moves, titles), carriage
//! returns and other control characters are dropped, and every line starts
//! with the UTC time its first character arrived. Sequences split across
//! two writes are handled.

use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

/// How a session is written to its log (`"raw"` or `"text"` in profiles).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    Raw,
    Text,
}

/// Where the text filter is inside an escape sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strip {
    Normal,
    /// After ESC.
    Escape,
    /// Inside a control sequence (`ESC [`), until its final byte.
    Csi,
    /// Inside a string (OSC, DCS ...), until BEL or `ESC \`.
    Text,
    /// ESC inside a string.
    TextEscape,
    /// One byte naming a character set follows.
    Charset,
}

/// A log being written to `out`.
pub struct SessionLog<W: Write> {
    out: W,
    format: LogFormat,
    strip: Strip,
    /// The next visible character starts a line (and gets a time stamp).
    line_start: bool,
}

impl<W: Write> SessionLog<W> {
    pub fn new(out: W, format: LogFormat) -> Self {
        SessionLog { out, format, strip: Strip::Normal, line_start: true }
    }

    /// Log output of the session that arrived at `now`.
    pub fn write(&mut self, bytes: &[u8], now: SystemTime) -> io::Result<()> {
        if self.format == LogFormat::Raw {
            return self.out.write_all(bytes);
        }
        let mut kept = Vec::with_capacity(bytes.len() + 32);
        for &byte in bytes {
            let visible = match self.strip {
                Strip::Normal => match byte {
                    0x1b => {
                        self.strip = Strip::Escape;
                        false
                    }
                    b'\n' | b'\t' => true,
                    0x00..=0x1f | 0x7f => false,
                    _ => true,
                },
                Strip::Escape => {
                    self.strip = match byte {
                        b'[' => Strip::Csi,
                        b']' | b'P' | b'X' | b'^' | b'_' => Strip::Text,
                        b'(' | b')' | b'*' | b'+' => Strip::Charset,
                        _ => Strip::Normal,
                    };
                    false
                }
                Strip::Csi => {
                    if (0x40..=0x7e).contains(&byte) {
                        self.strip = Strip::Normal;
                    }
                    false
                }
                Strip::Text => {
                    match byte {
                        0x07 => self.strip = Strip::Normal,
                        0x1b => self.strip = Strip::TextEscape,
                        _ => {}
                    }
                    false
                }
                Strip::TextEscape => {
                    self.strip = if byte == b'\\' { Strip::Normal } else { Strip::Text };
                    false
                }
                Strip::Charset => {
                    self.strip = Strip::Normal;
                    false
                }
            };
            if !visible {
                continue;
            }
            if self.line_start {
                kept.extend_from_slice(timestamp(now).as_bytes());
                kept.push(b' ');
                self.line_start = false;
            }
            kept.push(byte);
            if byte == b'\n' {
                self.line_start = true;
            }
        }
        self.out.write_all(&kept)
    }

    /// Push what was written so far to the file.
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Puts the time (UTC, `[09:30:00.250Z] `) before every line of output shown
/// on a screen, as it arrives; a line split across chunks is stamped once.
#[derive(Debug, Clone)]
pub struct LineStamper {
    line_start: bool,
}

impl Default for LineStamper {
    fn default() -> Self {
        LineStamper { line_start: true }
    }
}

impl LineStamper {
    pub fn stamp(&mut self, bytes: &[u8], now: SystemTime) -> Vec<u8> {
        let time = &timestamp(now)[11..];
        let mut out = Vec::with_capacity(bytes.len() + 16);
        for &byte in bytes {
            if self.line_start {
                out.extend_from_slice(format!("[{time}] ").as_bytes());
                self.line_start = false;
            }
            out.push(byte);
            if byte == b'\n' {
                self.line_start = true;
            }
        }
        out
    }
}

/// Received bytes as screen lines of a hex dump: up to 16 bytes per line in
/// hex, then the printable ASCII ones (others as `.`). Each chunk starts
/// on a line of its own, so the dump also shows how the bytes arrived.
pub fn hex_dump(bytes: &[u8]) -> Vec<u8> {
    let mut out = String::new();
    for line in bytes.chunks(16) {
        let hex: Vec<String> = line.iter().map(|b| format!("{b:02x}")).collect();
        let text: String = line
            .iter()
            .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
            .collect();
        out.push_str(&format!("{:<47}  |{text}|\r\n", hex.join(" ")));
    }
    out.into_bytes()
}

/// `time` as `2026-11-21T09:30:00.250Z` (UTC, milliseconds).
pub fn timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs();
    let (year, month, day) = civil_date((seconds / 86_400) as i64);
    let of_day = seconds % 86_400;
    let (hour, minute, second) = (of_day / 3600, of_day / 60 % 60, of_day % 60);
    let millis = since.subsec_millis();
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// The directory session logs go to by default: `logs` in the operating
/// system's data directory for Wharfterm. `None` without a home directory.
pub fn default_dir() -> Option<PathBuf> {
    Some(ProjectDirs::from("", "", "wharfterm")?.data_dir().join("logs"))
}

/// A file name for a log of the session `name` started at `started`:
/// `name_2026-11-21_09-30-00.log` (`.txt` for text logs), UTC. Characters
/// that are not safe in file names on every system become `_`.
pub fn file_name(name: &str, started: SystemTime, format: LogFormat) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '-' | '.' | '@') { c } else { '_' })
        .collect();
    let safe = safe.trim_matches('.');
    let safe = if safe.is_empty() { "session" } else { safe };
    let stamp = timestamp(started);
    let (date, time) = (&stamp[..10], stamp[11..19].replace(':', "-"));
    let extension = match format {
        LogFormat::Raw => "log",
        LogFormat::Text => "txt",
    };
    format!("{safe}_{date}_{time}.{extension}")
}

/// Year, month and day of the day `days` after 1970-01-01 (proleptic
/// Gregorian calendar; Howard Hinnant's `civil_from_days`).
fn civil_date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(seconds: u64, millis: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds) + Duration::from_millis(millis)
    }

    #[test]
    fn timestamps_are_utc_dates() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(timestamp(at(1_700_000_000, 250)), "2023-11-14T22:13:20.250Z");
        assert_eq!(timestamp(at(951_782_400, 0)), "2000-02-29T00:00:00.000Z");
        assert_eq!(timestamp(at(4_102_444_799, 999)), "2099-12-31T23:59:59.999Z");
    }

    #[test]
    fn each_line_is_stamped_once_across_chunks() {
        let mut stamper = LineStamper::default();
        let first = stamper.stamp(b"boot\r\nrea", at(1_700_000_000, 250));
        assert_eq!(first, b"[22:13:20.250Z] boot\r\n[22:13:20.250Z] rea");
        assert_eq!(stamper.stamp(b"dy\r\n", at(1_700_000_001, 0)), b"dy\r\n");
        assert_eq!(stamper.stamp(b"$", at(1_700_000_001, 0)), b"[22:13:21.000Z] $");
        assert_eq!(stamper.stamp(b"", at(0, 0)), b"");
    }

    #[test]
    fn hex_dump_lines() {
        let dump = String::from_utf8(hex_dump(b"Hi\x1b[0m\r\n0123456789abcdef")).unwrap();
        let lines: Vec<&str> = dump.split("\r\n").collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], format!("{:<47}  |Hi.[0m..01234567|", hex_text()));
        assert_eq!(lines[1], format!("{:<47}  |89abcdef|", "38 39 61 62 63 64 65 66"));
        assert_eq!(lines[2], "");
        assert!(hex_dump(b"").is_empty());
    }

    fn hex_text() -> &'static str {
        "48 69 1b 5b 30 6d 0d 0a 30 31 32 33 34 35 36 37"
    }

    #[test]
    fn raw_keeps_every_byte() {
        let mut log = SessionLog::new(Vec::new(), LogFormat::Raw);
        log.write(b"\x1b[31mred\x1b[0m\r\n", UNIX_EPOCH).unwrap();
        assert_eq!(log.out, b"\x1b[31mred\x1b[0m\r\n");
    }

    #[test]
    fn text_drops_sequences_and_stamps_each_line() {
        let mut log = SessionLog::new(Vec::new(), LogFormat::Text);
        let input = "\x1b]0;title\x07\x1b[1;31mré\x1b[0md\r\n\x1b(Bok\tdone\x1bP+q\x1b\\\r\n";
        log.write(input.as_bytes(), at(0, 5)).unwrap();
        // A sequence split across writes, and a line that starts later.
        log.write(b"next\x1b[3", at(60, 0)).unwrap();
        log.write(b"8;5;1mline", at(61, 0)).unwrap();
        let text = String::from_utf8(log.out).unwrap();
        let first = "1970-01-01T00:00:00.005Z";
        let later = "1970-01-01T00:01:00.000Z";
        assert_eq!(text, format!("{first} réd\n{first} ok\tdone\n{later} nextline"));
    }

    #[test]
    fn file_names_are_safe_everywhere() {
        let started = at(1_700_000_000, 250);
        let name = file_name("me@host:22", started, LogFormat::Raw);
        assert_eq!(name, "me@host_22_2023-11-14_22-13-20.log");
        let name = file_name("a/b\\c *?", started, LogFormat::Text);
        assert_eq!(name, "a_b_c____2023-11-14_22-13-20.txt");
        assert_eq!(file_name("..", started, LogFormat::Raw), "session_2023-11-14_22-13-20.log");
    }
}
