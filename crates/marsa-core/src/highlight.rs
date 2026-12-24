//! Highlight rules: texts to colour wherever a session shows them, and texts that call for
//! attention (notify) when they arrive.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// One rule, `[[highlight]]` in the profile file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Highlight {
    pub text: String,
    /// Match `Error`, `ERROR` and `error` alike (ASCII letters only).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ignore_case: bool,
    /// Background colour of the matched text; `None` leaves it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Ask for the window's attention when the text arrives.
    #[serde(default, skip_serializing_if = "is_false")]
    pub notify: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

/// An RGB colour written `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 3]);

impl FromStr for Color {
    type Err = String;

    fn from_str(text: &str) -> Result<Color, String> {
        let bad = || format!("Not a colour (#rrggbb): {text}");
        let hex = text.strip_prefix('#').filter(|hex| hex.len() == 6).ok_or_else(bad)?;
        let channel = |at: usize| {
            let digits = hex.get(at..at + 2).ok_or_else(bad)?;
            u8::from_str_radix(digits, 16).map_err(|_| bad())
        };
        Ok(Color([channel(0)?, channel(2)?, channel(4)?]))
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(text: String) -> Result<Color, String> {
        text.parse()
    }
}

impl From<Color> for String {
    fn from(color: Color) -> String {
        color.to_string()
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

/// A coloured stretch of a line, in characters (`start..end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub color: Color,
}

/// The stretches of `line` that rules with a colour cover, left to right, never overlapping:
/// where two matches overlap, the one starting first wins, then the earlier rule.
pub fn spans(line: &str, rules: &[Highlight]) -> Vec<Span> {
    let chars: Vec<char> = line.chars().collect();
    let mut found: Vec<(usize, usize, usize, Color)> = Vec::new();
    for (index, rule) in rules.iter().enumerate() {
        let Some(color) = rule.color else { continue };
        let wanted: Vec<char> = rule.text.chars().collect();
        if wanted.is_empty() || wanted.len() > chars.len() {
            continue;
        }
        let mut at = 0;
        while at + wanted.len() <= chars.len() {
            if same(&chars[at..at + wanted.len()], &wanted, rule.ignore_case) {
                found.push((at, index, at + wanted.len(), color));
                at += wanted.len();
            } else {
                at += 1;
            }
        }
    }
    found.sort();
    let mut out: Vec<Span> = Vec::new();
    for (start, _, end, color) in found {
        if out.last().is_none_or(|last| last.end <= start) {
            out.push(Span { start, end, color });
        }
    }
    out
}

fn same(text: &[char], wanted: &[char], ignore_case: bool) -> bool {
    match ignore_case {
        true => text.iter().zip(wanted).all(|(a, b)| a.eq_ignore_ascii_case(b)),
        false => text == wanted,
    }
}

/// Watches output arriving in chunks for the texts of `notify` rules; a text split across
/// chunks is found.
#[derive(Debug, Clone)]
pub struct Watch {
    /// Texts to find (lowercased for `ignore_case` rules), with their rule's index.
    texts: Vec<(Vec<u8>, bool, usize)>,
    tail: Vec<u8>,
}

impl Watch {
    pub fn new(rules: &[Highlight]) -> Watch {
        let texts = rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.notify && !rule.text.is_empty())
            .map(|(index, rule)| (rule.text.as_bytes().to_vec(), rule.ignore_case, index))
            .collect();
        Watch { texts, tail: Vec::new() }
    }

    /// Nothing to watch for.
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// The rules (by index, each once) whose text shows up in `output`.
    pub fn feed(&mut self, output: &[u8]) -> Vec<usize> {
        if self.texts.is_empty() {
            return Vec::new();
        }
        let mut seen = std::mem::take(&mut self.tail);
        let old = seen.len();
        seen.extend_from_slice(output);
        let mut hits = Vec::new();
        for (text, ignore_case, index) in &self.texts {
            // Only a match ending in the new output is new.
            let hit = seen.windows(text.len()).enumerate().any(|(at, window)| {
                at + text.len() > old
                    && match ignore_case {
                        true => window.eq_ignore_ascii_case(text),
                        false => window == text.as_slice(),
                    }
            });
            if hit {
                hits.push(*index);
            }
        }
        // Keep enough to find a text that starts in this chunk and ends in the next.
        let longest = self.texts.iter().map(|(text, ..)| text.len()).max().unwrap_or(0);
        let keep = longest.saturating_sub(1).min(seen.len());
        self.tail = seen[seen.len() - keep..].to_vec();
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(text: &str, color: Option<&str>, ignore_case: bool, notify: bool) -> Highlight {
        let color = color.map(|c| c.parse().unwrap());
        Highlight { text: text.into(), ignore_case, color, notify }
    }

    #[test]
    fn colours_parse_and_print() {
        assert_eq!("#ff8000".parse(), Ok(Color([255, 128, 0])));
        assert_eq!(Color([1, 2, 254]).to_string(), "#0102fe");
        for bad in ["ff8000", "#ff80", "#gg0000", "#ff80000", "#ÿÿÿ"] {
            assert!(bad.parse::<Color>().is_err(), "{bad}");
        }
    }

    #[test]
    fn spans_leftmost_first_then_earlier_rule() {
        let rules = [
            rule("error", Some("#ff0000"), true, false),
            rule("or: d", Some("#00ff00"), false, false),
            rule("disk", Some("#0000ff"), false, false),
            rule("disk", None, false, true),
        ];
        let red = Color([255, 0, 0]);
        let blue = Color([0, 0, 255]);
        let got = spans("ERROR: disk é error", &rules);
        let want = [
            Span { start: 0, end: 5, color: red },
            Span { start: 7, end: 11, color: blue },
            Span { start: 14, end: 19, color: red },
        ];
        assert_eq!(got, want);
        assert!(spans("Error", &rules[1..]).is_empty());
        assert!(spans("", &rules).is_empty());
    }

    #[test]
    fn watch_finds_notify_texts_across_chunks() {
        let rules = [
            rule("panic", None, false, true),
            rule("FAIL", None, true, true),
            rule("quiet", None, false, false),
        ];
        let mut watch = Watch::new(&rules);
        assert!(!watch.is_empty());
        assert!(watch.feed(b"all good, quiet").is_empty());
        assert!(watch.feed(b"kernel pan").is_empty());
        assert_eq!(watch.feed(b"ic: and fail"), [0, 1]);
        // The tail ("fail" is kept for "panic") does not find the same text again.
        assert!(watch.feed(b"!").is_empty());
        assert_eq!(watch.feed(b"FAIL"), [1]);
        assert!(Watch::new(&rules[2..]).is_empty());
    }

    #[test]
    fn rules_in_toml() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct File {
            highlight: Vec<Highlight>,
        }
        let text = "[[highlight]]\ntext = \"error\"\nignore_case = true\ncolor = \"#ff0000\"\n\
                    [[highlight]]\ntext = \"done\"\nnotify = true\n";
        let file: File = toml::from_str(text).unwrap();
        assert_eq!(file.highlight[0], rule("error", Some("#ff0000"), true, false));
        assert_eq!(file.highlight[1], rule("done", None, false, true));
        assert_eq!(toml::to_string(&file).unwrap().replace("\n\n", "\n"), text);
        let bad = "[[highlight]]\ntext = \"x\"\ncolor = \"red\"\n";
        assert!(toml::from_str::<File>(bad).is_err());
    }
}
