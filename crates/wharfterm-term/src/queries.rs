//! Answers to the queries alacritty's parser leaves unanswered, so programs
//! that wait for a reply (Claude Code, vim 9) do not hang or time out:
//! XTVERSION (`CSI > 0 q`) and XTQMODKEYS (`CSI ? 4 m`).

const ESC: u8 = 0x1b;
/// A CSI longer than this is not one of the queries.
const MAX_PARAMS: usize = 16;

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Ground,
    Esc,
    Csi,
}

/// Finds the queries in output that may be split anywhere between calls.
#[derive(Default)]
pub(crate) struct Queries {
    state: State,
    params: Vec<u8>,
}

impl Queries {
    /// The end offset in `bytes` of each query found, with its reply.
    pub(crate) fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, Vec<u8>)> {
        let mut found = Vec::new();
        for (i, &byte) in bytes.iter().enumerate() {
            match self.state {
                State::Ground => {
                    if byte == ESC {
                        self.state = State::Esc;
                    }
                }
                State::Esc => match byte {
                    b'[' => {
                        self.params.clear();
                        self.state = State::Csi;
                    }
                    ESC => {}
                    _ => self.state = State::Ground,
                },
                State::Csi => match byte {
                    0x20..=0x3f if self.params.len() < MAX_PARAMS => self.params.push(byte),
                    0x40..=0x7e => {
                        if let Some(reply) = reply(&self.params, byte) {
                            found.push((i + 1, reply));
                        }
                        self.state = State::Ground;
                    }
                    ESC => self.state = State::Esc,
                    _ => self.state = State::Ground,
                },
            }
        }
        found
    }
}

fn reply(params: &[u8], last: u8) -> Option<Vec<u8>> {
    match (params, last) {
        (b">" | b">0", b'q') => {
            Some(format!("\x1bP>|Wharfterm {}\x1b\\", env!("CARGO_PKG_VERSION")).into_bytes())
        }
        // modifyOtherKeys is not supported: report it off.
        (b"?4", b'm') => Some(b"\x1b[>4;0m".to_vec()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replies(queries: &mut Queries, bytes: &[u8]) -> Vec<Vec<u8>> {
        queries.scan(bytes).into_iter().map(|(_, reply)| reply).collect()
    }

    #[test]
    fn answers_xtversion_and_xtqmodkeys() {
        let mut q = Queries::default();
        let version = format!("\x1bP>|Wharfterm {}\x1b\\", env!("CARGO_PKG_VERSION")).into_bytes();
        assert_eq!(q.scan(b"ab\x1b[>0q"), [(7, version.clone())]);
        assert_eq!(replies(&mut q, b"\x1b[>q\x1b[?4m"), [version, b"\x1b[>4;0m".to_vec()]);
    }

    #[test]
    fn ignores_look_alikes() {
        let mut q = Queries::default();
        let input = b"\x1b[0q\x1b[>1q\x1b[ 2q\x1b[4m\x1b[?1m\x1b]0;x\x07[>0q\x1b[>\x180q";
        assert!(q.scan(input).is_empty());
        let long = [&b"\x1b[>"[..], &[b'0'; 40], b"q"].concat();
        assert!(q.scan(&long).is_empty());
    }

    #[test]
    fn split_anywhere() {
        let input = b"x\x1b[>0q\x1b\x1b[?4m";
        for split in 0..=input.len() {
            let mut q = Queries::default();
            let mut found = replies(&mut q, &input[..split]);
            found.extend(replies(&mut q, &input[split..]));
            assert_eq!(found.len(), 2, "split at {split}");
        }
    }
}
