//! OSC 7 (`ESC ] 7 ; file://host/path BEL`, or ended by `ESC \`): the
//! shell telling the terminal its working directory. The emulator ignores
//! this sequence, so the output is scanned for it separately. The same scan
//! finds OSC 133 shell-integration marks (`ESC ] 133 ; A BEL` ...).

/// Longest OSC payload kept; longer ones are dropped.
const MAX_PAYLOAD: usize = 4096;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Esc,
    Osc,
    OscEsc,
    /// Inside an OSC that is too long: skip to its end.
    Skip,
    SkipEsc,
}

/// Finds OSC 7 sequences in output that may be split anywhere between
/// calls to `scan`.
#[derive(Debug, Default)]
pub(crate) struct Osc7 {
    state: State,
    payload: Vec<u8>,
}

/// A sequence the emulator ignores but Wharfterm wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// OSC 7: the decoded working directory.
    WorkingDir(String),
    /// OSC 133: a shell-integration mark.
    Mark(crate::MarkKind),
}

impl Osc7 {
    /// The working directories announced in `bytes`, in order.
    #[cfg(test)]
    pub(crate) fn scan(&mut self, bytes: &[u8]) -> Vec<String> {
        let found = self.scan_all(bytes).into_iter();
        found
            .filter_map(|(_, found)| match found {
                Found::WorkingDir(dir) => Some(dir),
                Found::Mark(_) => None,
            })
            .collect()
    }

    /// Every wanted sequence in `bytes` with the offset just past its end,
    /// so the caller can advance the emulator up to it.
    pub(crate) fn scan_all(&mut self, bytes: &[u8]) -> Vec<(usize, Found)> {
        let mut found = Vec::new();
        for (at, &byte) in bytes.iter().enumerate() {
            if let Some(sequence) = self.step(byte) {
                found.push((at + 1, sequence));
            }
        }
        found
    }

    fn step(&mut self, byte: u8) -> Option<Found> {
        match self.state {
            State::Ground => {
                if byte == ESC {
                    self.state = State::Esc;
                }
            }
            State::Esc => {
                self.state = match byte {
                    b']' => State::Osc,
                    ESC => State::Esc,
                    _ => State::Ground,
                };
                self.payload.clear();
            }
            State::Osc => match byte {
                BEL => return self.finish(),
                ESC => self.state = State::OscEsc,
                // CAN and SUB cancel a sequence.
                0x18 | 0x1a => self.state = State::Ground,
                _ if self.payload.len() >= MAX_PAYLOAD => self.state = State::Skip,
                _ => self.payload.push(byte),
            },
            State::OscEsc => {
                if byte == b'\\' {
                    return self.finish();
                }
                self.state = State::Ground;
                return self.step(byte);
            }
            State::Skip => match byte {
                BEL | 0x18 | 0x1a => self.state = State::Ground,
                ESC => self.state = State::SkipEsc,
                _ => {}
            },
            State::SkipEsc => {
                self.state = State::Ground;
                if byte != b'\\' {
                    return self.step(byte);
                }
            }
        }
        None
    }

    fn finish(&mut self) -> Option<Found> {
        self.state = State::Ground;
        let payload = std::mem::take(&mut self.payload);
        if let Some(url) = payload.strip_prefix(b"7;") {
            return path_of(url).map(Found::WorkingDir);
        }
        mark_of(payload.strip_prefix(b"133;")?).map(Found::Mark)
    }
}

/// The mark of an OSC 133 payload after `133;`: `A`, `B`, `C`, or `D` with
/// an optional exit status (`D;1`); options after a further `;` (`A;cl=m`)
/// are ignored, as are other letters (kitty's `P`).
fn mark_of(payload: &[u8]) -> Option<crate::MarkKind> {
    let (&letter, rest) = payload.split_first()?;
    if !rest.is_empty() && rest[0] != b';' {
        return None;
    }
    Some(match letter {
        b'A' => crate::MarkKind::PromptStart,
        b'B' => crate::MarkKind::CommandStart,
        b'C' => crate::MarkKind::OutputStart,
        b'D' => {
            let status = rest.get(1..).unwrap_or_default();
            let status = status.split(|&b| b == b';').next().unwrap_or_default();
            let exit = std::str::from_utf8(status).ok().and_then(|s| s.parse().ok());
            crate::MarkKind::CommandEnd { exit }
        }
        _ => return None,
    })
}

/// The decoded path of a `file://host/path` URL (also `kitty-shell-cwd://`);
/// the host is ignored. `None` for anything else.
fn path_of(url: &[u8]) -> Option<String> {
    let rest = url.strip_prefix(b"file://").or_else(|| url.strip_prefix(b"kitty-shell-cwd://"))?;
    let start = rest.iter().position(|&b| b == b'/')?;
    let path = percent_decode(&rest[start..])?;
    String::from_utf8(path).ok()
}

fn percent_decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            let hex = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_directories_ended_by_bel_or_st() {
        let mut osc = Osc7::default();
        let found = osc.scan(b"a\x1b]7;file://box/home/me\x07b\x1b]7;file:///tmp/a%20b\x1b\\c");
        assert_eq!(found, ["/home/me", "/tmp/a b"]);
        let found = osc.scan(b"\x1b]7;kitty-shell-cwd://box/srv\x07");
        assert_eq!(found, ["/srv"]);
    }

    #[test]
    fn sequences_split_between_calls_are_found() {
        let mut osc = Osc7::default();
        let input = b"x\x1b]7;file://h/var/log\x1b\\y";
        for split in 0..input.len() {
            let mut found = osc.scan(&input[..split]);
            found.extend(osc.scan(&input[split..]));
            assert_eq!(found, ["/var/log"], "split at {split}");
        }
    }

    #[test]
    fn other_sequences_and_bad_urls_are_ignored() {
        let mut osc = Osc7::default();
        assert!(osc.scan(b"\x1b]0;title\x07\x1b]2;file:///x\x07").is_empty());
        assert!(osc.scan(b"\x1b]7;http://h/x\x07\x1b]7;file://host\x07").is_empty());
        assert!(osc.scan(b"\x1b]7;file:///bad%zz\x07\x1b]7;file:///\xff\x07").is_empty());
        // Cancelled by CAN, then a new sequence after an ESC inside the old one.
        assert!(osc.scan(b"\x1b]7;file:///a\x18\x07").is_empty());
        assert_eq!(osc.scan(b"\x1b]7;file:///a\x1b\x1b]7;file:///b\x07"), ["/b"]);
    }

    #[test]
    fn finds_shell_marks_with_their_end_offsets() {
        use crate::MarkKind::*;
        let mut osc = Osc7::default();
        let input = b"\x1b]133;A\x07$ \x1b]133;B;k=i\x1b\\ls\r\n\x1b]133;C\x07out\x1b]133;D;2\x07";
        let found = osc.scan_all(input);
        let ends: Vec<usize> = found.iter().map(|(end, _)| *end).collect();
        assert_eq!(ends, [8, 23, 35, 48]);
        assert_eq!(&input[..ends[0]], b"\x1b]133;A\x07");
        let marks: Vec<Found> = found.into_iter().map(|(_, found)| found).collect();
        let expected = [PromptStart, CommandStart, OutputStart, CommandEnd { exit: Some(2) }];
        assert_eq!(marks, expected.map(Found::Mark));
        // No status, a status with options, a bad status; unknown letters dropped.
        let found = osc.scan_all(b"\x1b]133;D\x07\x1b]133;D;0;aid=7\x07\x1b]133;D;x\x07");
        let exits: Vec<Found> = found.into_iter().map(|(_, found)| found).collect();
        let expected = [None, Some(0), None].map(|exit| Found::Mark(CommandEnd { exit }));
        assert_eq!(exits, expected);
        assert!(osc.scan_all(b"\x1b]133;P;k=i\x07\x1b]133;AB\x07\x1b]133;\x07").is_empty());
        // Marks and directories together, in order; `scan` keeps only directories.
        let found = osc.scan_all(b"\x1b]7;file:///a\x07\x1b]133;A\x07");
        assert_eq!(found[0].1, Found::WorkingDir("/a".into()));
        assert_eq!(found[1].1, Found::Mark(PromptStart));
        assert_eq!(osc.scan(b"\x1b]133;A\x07\x1b]7;file:///b\x07"), ["/b"]);
    }

    #[test]
    fn overlong_payloads_are_dropped() {
        let mut osc = Osc7::default();
        let mut input = b"\x1b]7;file:///".to_vec();
        input.extend(std::iter::repeat_n(b'a', MAX_PAYLOAD + 10));
        input.extend(b"\x07\x1b]7;file:///ok\x07");
        assert_eq!(osc.scan(&input), ["/ok"]);
    }
}
