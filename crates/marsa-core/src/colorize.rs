//! Colouring plain output: the kinds of text a line holds (numbers, quoted
//! text, words that say something went well or wrong, paths, addresses,
//! times, file modes, punctuation), so that output a program left in the
//! default colour is shown in many colours, as WindTerm does.
//!
//! Pure text in, spans out; the window picks the colours from its theme
//! and applies them only to text the program did not colour itself. The
//! user's [`Scheme`] (`[appearance.colorize]`) changes a kind's colour and
//! adds words to the lists:
//!
//! ```toml
//! [appearance.colorize]
//! good = ["healthy", "synced"]   # also shown as good
//! bad = ["degraded"]
//! warn = ["slow"]
//! keywords = ["kubectl"]
//! plain = ["no", "not"]           # never coloured
//!
//! [appearance.colorize.colors]
//! number = "#c678dd"              # kinds: number, quoted, good, bad, warn,
//! bad = "#ff5555"                 # keyword, path, address, time, mode, id,
//!                                 # key, punct
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::highlight::Color;

/// What a stretch of text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// `42`, `3.14`, `0x1f`, `88745396`, `12K`, `4.19.0-27`.
    Number,
    /// `"quoted"`, `'quoted'`, `` `quoted` ``.
    Quoted,
    /// `ok`, `success`, `active`, `done`.
    Good,
    /// `error`, `failed`, `denied`, `refused`.
    Bad,
    /// `warning`, `deprecated`, `timeout`.
    Warn,
    /// `password`, `root`, `sudo`, `ssh`: words about who and how.
    Keyword,
    /// `/home/alice_dev`, `~/notes.txt`, `./run.sh`.
    Path,
    /// `192.168.50.249`, `https://example.com`, `alice_dev@app-prod`,
    /// `fe80::1/64`, `00:1a:2b:3c:4d:5e`.
    Address,
    /// `2026-12-16`, `12:16:59`, `Dec`.
    Time,
    /// `-rw-r--r--`, `drwxr-xr-x`.
    Mode,
    /// `:`, `=`, `,`, brackets, a list's `-`.
    Punct,
    /// `3f2a9c1e-8b7d-4e21-9a0f-6c5d4b3a2e10`, `fd3beea`, sha256 sums.
    Id,
    /// The key of `key=value`: `PATH=`, `--port=`, `id=`.
    Key,
}

impl Kind {
    /// Every kind, in the order Settings lists them.
    pub const ALL: [Kind; 13] = [
        Kind::Number,
        Kind::Quoted,
        Kind::Good,
        Kind::Bad,
        Kind::Warn,
        Kind::Keyword,
        Kind::Path,
        Kind::Address,
        Kind::Time,
        Kind::Mode,
        Kind::Id,
        Kind::Key,
        Kind::Punct,
    ];

    /// The kind's name in Settings.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Number => "Numbers",
            Kind::Quoted => "Quoted text",
            Kind::Good => "Good words",
            Kind::Bad => "Bad words",
            Kind::Warn => "Warnings",
            Kind::Keyword => "Keywords",
            Kind::Path => "Paths",
            Kind::Address => "Addresses",
            Kind::Time => "Dates and times",
            Kind::Mode => "File modes",
            Kind::Punct => "Punctuation",
            Kind::Id => "Ids and hashes",
            Kind::Key => "Keys (key=value)",
        }
    }

    /// An example of the kind, shown beside its colour in Settings.
    pub fn example(self) -> &'static str {
        match self {
            Kind::Number => "88745396  4.19.0  50%",
            Kind::Quoted => "\"quoted\"",
            Kind::Good => "ok  success  active",
            Kind::Bad => "error  failed  denied",
            Kind::Warn => "warning  timeout",
            Kind::Keyword => "password  root  sudo",
            Kind::Path => "/var/log/syslog",
            Kind::Address => "10.0.0.7  root@db",
            Kind::Time => "2026-12-16  12:16:59  Dec",
            Kind::Mode => "-rw-r--r--",
            Kind::Punct => ": = , ( )",
            Kind::Id => "fd3beea  e3b0c442",
            Kind::Key => "PATH=  --port=",
        }
    }
}

/// Lines that show every kind, for the sample in Settings.
pub const SAMPLE: &[&str] = &[
    "Last login: Wed Dec 16 12:16:59 2026 from 192.168.50.249",
    "-rw-r--r-- 1 root root 88745396 Dec 15 11:30 /srv/kub.sql",
    "passwd: password updated successfully",
    "su: Authentication failure (warning: \"retry\" in 30s)",
    "HTTP/1.1 404 Not Found  commit fd3beea",
    "id=3f2a9c1e-8b7d-4e21-9a0f-6c5d4b3a2e10",
    "link/ether 00:1a:2b:3c:4d:5e  inet6 fe80::27ff:fe4e:66a1",
];

/// The user's colours and words (`[appearance.colorize]`). Everything is
/// optional; a kind left out keeps the theme's colour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheme {
    /// Colours chosen for kinds, instead of the theme's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<Kind, Color>,
    /// Words shown as good, besides the built-in ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub good: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bad: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warn: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// Words never coloured, even built-in ones (`no`, `up`...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plain: Vec<String>,
}

impl Scheme {
    pub fn is_default(&self) -> bool {
        *self == Scheme::default()
    }

    /// The kind the user gave `word` (lower case), if any: `Some(None)`
    /// for a word kept plain.
    fn kind_of(&self, word: &str) -> Option<Option<Kind>> {
        let listed = |words: &[String]| words.iter().any(|w| w.to_lowercase() == word);
        if listed(&self.plain) {
            Some(None)
        } else if listed(&self.good) {
            Some(Some(Kind::Good))
        } else if listed(&self.bad) {
            Some(Some(Kind::Bad))
        } else if listed(&self.warn) {
            Some(Some(Kind::Warn))
        } else if listed(&self.keywords) {
            Some(Some(Kind::Keyword))
        } else {
            None
        }
    }
}

/// A stretch of a line, in characters (`start..end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

const GOOD: &[&str] = &[
    "ok",
    "okay",
    "success",
    "successful",
    "successfully",
    "succeeded",
    "done",
    "active",
    "running",
    "enabled",
    "passed",
    "pass",
    "true",
    "yes",
    "ready",
    "connected",
    "started",
    "online",
    "healthy",
    "complete",
    "completed",
    "installed",
    "accepted",
    "valid",
    "up",
    "succès",
    "réussi",
    "erfolgreich",
];

const BAD: &[&str] = &[
    "error",
    "errors",
    "err",
    "fail",
    "failed",
    "failure",
    "failures",
    "bad",
    "fatal",
    "denied",
    "refused",
    "invalid",
    "incorrect",
    "critical",
    "panic",
    "abort",
    "aborted",
    "cannot",
    "unable",
    "killed",
    "dead",
    "down",
    "unreachable",
    "forbidden",
    "unauthorized",
    "rejected",
    "missing",
    "false",
    "no",
    "not",
    "erreur",
    "échec",
    "refusé",
    "impossible",
    "fehler",
];

const WARN: &[&str] = &[
    "warn",
    "warning",
    "warnings",
    "deprecated",
    "timeout",
    "timed",
    "retry",
    "retrying",
    "skipped",
    "skip",
    "pending",
    "waiting",
    "notice",
    "caution",
    "attention",
    "inactive",
    "disabled",
    "stopped",
    "avertissement",
];

const KEYWORDS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "root",
    "sudo",
    "su",
    "ssh",
    "login",
    "logout",
    "user",
    "users",
    "username",
    "key",
    "token",
    "secret",
    "host",
    "port",
    "mot",
    "passe",
    "info",
    "debug",
    "trace",
];

const MONTHS_AND_DAYS: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec", "mon",
    "tue", "wed", "thu", "fri", "sat", "sun",
];

/// Characters that stand alone as punctuation.
fn is_punct(c: char) -> bool {
    matches!(c, ':' | ',' | ';' | '=' | '|' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}')
}

/// The kinds of text in `line`, left to right, never overlapping. Text of
/// no particular kind is left out.
pub fn spans(line: &str) -> Vec<Span> {
    spans_with(line, &Scheme::default())
}

/// Like [`spans`], with the user's words in `scheme`.
pub fn spans_with(line: &str, scheme: &Scheme) -> Vec<Span> {
    let chars: Vec<char> = line.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    // A list's `-` or `*` at the start of a line (after spaces).
    let first = chars.iter().position(|c| !c.is_whitespace());
    if let Some(at) = first
        && matches!(chars[at], '-' | '*' | '•')
        && chars.get(at + 1) == Some(&' ')
    {
        out.push(Span { start: at, end: at + 1, kind: Kind::Punct });
        i = at + 1;
    }
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // Quoted text, when the quote opens a word (not `it's`).
        let opens = i == 0 || !chars[i - 1].is_alphanumeric();
        if matches!(c, '"' | '\'' | '`')
            && opens
            && let Some(len) = chars[i + 1..].iter().position(|&d| d == c)
        {
            let end = i + 1 + len + 1;
            out.push(Span { start: i, end, kind: Kind::Quoted });
            i = end;
            continue;
        }
        // A lone punctuation mark; `::` starts an IPv6 address (`::1`).
        let ipv6 = c == ':' && chars.get(i + 1) == Some(&':');
        if is_punct(c) && !ipv6 {
            out.push(Span { start: i, end: i + 1, kind: Kind::Punct });
            i += 1;
            continue;
        }
        // A word: up to a space, a quote or punctuation other than `:`
        // (kept for times, URLs and prompts, trimmed below).
        let start = i;
        while i < chars.len()
            && !chars[i].is_whitespace()
            && !matches!(chars[i], '"' | '`')
            && !(is_punct(chars[i]) && chars[i] != ':')
        {
            i += 1;
        }
        if i == start {
            // A quote that opens nothing: skip it.
            i += 1;
            continue;
        }
        let mut end = i;
        // Trailing `.`, `,`, `:`, `!`, `?` belong to the sentence.
        while end > start + 1 && matches!(chars[end - 1], '.' | ':' | '!' | '?' | ',') {
            end -= 1;
        }
        let word: String = chars[start..end].iter().collect();
        // `key=value`: the key, unless it is something more particular.
        let keyed = end == i && chars.get(i) == Some(&'=') && is_key(&word);
        if keyed && matches!(classify(&word, scheme), None | Some(Kind::Keyword)) {
            out.push(Span { start, end, kind: Kind::Key });
        } else if let Some(kind) = classify(&word, scheme) {
            out.push(Span { start, end, kind });
        } else if word.contains(':') {
            // `key:value`, `PermitRootLogin:yes`: the parts on their own.
            let mut from = start;
            for part in word.split(':') {
                let len = part.chars().count();
                if let Some(kind) = classify(part, scheme) {
                    out.push(Span { start: from, end: from + len, kind });
                }
                if from + len < end {
                    out.push(Span { start: from + len, end: from + len + 1, kind: Kind::Punct });
                }
                from += len + 1;
            }
        }
        let colons = (end..i).filter(|&at| chars[at] == ':');
        out.extend(colons.map(|at| Span { start: at, end: at + 1, kind: Kind::Punct }));
    }
    http_status(&chars, &mut out);
    out
}

/// After `HTTP/1.1` (a response line, `curl -I`, an access log's request),
/// the first number is the status: 1xx to 3xx good, 4xx a warning, 5xx bad.
fn http_status(chars: &[char], spans: &mut [Span]) {
    let text: String = chars.iter().collect();
    let Some(byte) = text.find("HTTP/") else { return };
    let at = text[..byte].chars().count();
    // The end of the version: the next space or quote.
    let after = (at..chars.len()).find(|&i| chars[i].is_whitespace() || chars[i] == '"');
    let after = after.unwrap_or(chars.len());
    let next = spans.iter_mut().find(|s| s.start >= after && s.kind != Kind::Punct);
    let Some(span) = next.filter(|s| s.kind == Kind::Number && s.end - s.start == 3) else {
        return;
    };
    let code: String = chars[span.start..span.end].iter().collect();
    span.kind = match code.parse::<u16>() {
        Ok(100..=399) => Kind::Good,
        Ok(400..=499) => Kind::Warn,
        Ok(500..=599) => Kind::Bad,
        _ => return,
    };
}

/// A `key=value` key: letters, digits, `_`, `-` and `.`, maybe after `--`.
fn is_key(word: &str) -> bool {
    let name = word.trim_start_matches('-');
    name.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The kind of one word, if it has one.
fn classify(word: &str, scheme: &Scheme) -> Option<Kind> {
    if word.is_empty() {
        return None;
    }
    let lower = word.to_lowercase();
    if lower.contains("://")
        || is_ipv4(word)
        || is_user_at_host(word)
        || is_mac(word)
        || is_ipv6(word)
    {
        return Some(Kind::Address);
    }
    if is_uuid(word) || is_hash(word) {
        return Some(Kind::Id);
    }
    if is_mode(word) {
        return Some(Kind::Mode);
    }
    if (word.starts_with('/') && word.len() > 1)
        || word.starts_with("~/")
        || word.starts_with("./")
        || word.starts_with("../")
    {
        return Some(Kind::Path);
    }
    if is_date(word) || is_time(word) || MONTHS_AND_DAYS.contains(&lower.as_str()) {
        return Some(Kind::Time);
    }
    if is_number(word) {
        return Some(Kind::Number);
    }
    let bare = lower.trim_end_matches(['!', '?']);
    if let Some(kind) = scheme.kind_of(bare) {
        return kind;
    }
    if GOOD.contains(&bare) {
        Some(Kind::Good)
    } else if BAD.contains(&bare) {
        Some(Kind::Bad)
    } else if WARN.contains(&bare) {
        Some(Kind::Warn)
    } else if KEYWORDS.contains(&bare) {
        Some(Kind::Keyword)
    } else {
        None
    }
}

/// `42`, `-7`, `3.14`, `0x1f`, `12K`, `3.4GiB`, `50%`, `4.19.0-27-amd64`
/// (a version: digits first, then digits, dots and dashes, maybe a tail).
fn is_number(word: &str) -> bool {
    let w = word.strip_prefix(['-', '+']).unwrap_or(word);
    if let Some(hex) = w.strip_prefix("0x") {
        return !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    let digits_end = w.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(w.len());
    let (number, tail) = w.split_at(digits_end);
    if number.is_empty() || !number.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let tail = tail.to_lowercase();
    let unit = [
        "", "%", "k", "m", "g", "t", "p", "b", "kb", "mb", "gb", "tb", "kib", "mib", "gib", "tib",
        "ms", "s", "h", "d",
    ];
    unit.contains(&tail.as_str()) || (tail.starts_with('-') && number.contains('.'))
}

fn is_ipv4(word: &str) -> bool {
    let host = word.split(['/', ':']).next().unwrap_or(word);
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit()))
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// `00:1a:2b:3c:4d:5e`, `00-1A-2B-3C-4D-5E`.
fn is_mac(word: &str) -> bool {
    [':', '-'].iter().any(|&sep| {
        let parts: Vec<&str> = word.split(sep).collect();
        parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && is_hex(p))
    })
}

/// `fe80::a00:27ff:fe4e:66a1/64`, `::1`, `2001:db8:0:0:0:0:0:1`, maybe
/// with a `%eth0` zone: eight groups, or fewer with one `::`.
fn is_ipv6(word: &str) -> bool {
    let address = word.split(['/', '%']).next().unwrap_or(word);
    let groups: Vec<&str> = address.split(':').collect();
    let gap = address.matches("::").count();
    let fits = match gap {
        0 => groups.len() == 8,
        1 => (3..=8).contains(&groups.len()),
        _ => false,
    };
    let digit = address.contains(|c: char| c.is_ascii_digit());
    let hex = groups.iter().all(|g| g.is_empty() || (g.len() <= 4 && is_hex(g)));
    fits && digit && hex
}

/// `3f2a9c1e-8b7d-4e21-9a0f-6c5d4b3a2e10`.
fn is_uuid(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    let lens = parts.iter().map(|p| p.len()).collect::<Vec<_>>();
    lens == [8, 4, 4, 4, 12] && parts.iter().all(|p| is_hex(p))
}

/// A hash or commit id: 7 to 128 hex digits in one case, with a digit and
/// a letter (so `1234567` stays a number and `defaced` a word).
fn is_hash(word: &str) -> bool {
    (7..=128).contains(&word.len())
        && is_hex(word)
        && word.contains(|c: char| c.is_ascii_digit())
        && word.contains(|c: char| c.is_ascii_alphabetic())
        && (word == word.to_lowercase() || word == word.to_uppercase())
}

/// `user@host`, maybe with a shell prompt's `:path$` after it.
fn is_user_at_host(word: &str) -> bool {
    let Some((user, host)) = word.split_once('@') else { return false };
    let name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
    !user.is_empty()
        && user.chars().all(name)
        && host.chars().next().is_some_and(|c| c.is_alphanumeric())
}

/// `-rw-r--r--`, `drwxr-xr-x.`, `lrwxrwxrwx`.
fn is_mode(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    (10..=11).contains(&chars.len())
        && matches!(chars[0], '-' | 'd' | 'l' | 'c' | 'b' | 'p' | 's')
        && chars[1..10].iter().all(|c| matches!(c, 'r' | 'w' | 'x' | 's' | 'S' | 't' | 'T' | '-'))
        && chars.get(10).is_none_or(|c| matches!(c, '.' | '+' | '@'))
}

/// `2026-12-16`.
fn is_date(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 4
        && parts[1..].iter().all(|p| (1..=2).contains(&p.len()))
        && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
}

/// `12:16`, `12:16:59`, `11:30:00.123`.
fn is_time(word: &str) -> bool {
    let parts: Vec<&str> = word.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts.iter().all(|p| {
            let p = p.split('.').next().unwrap_or(p);
            (1..=2).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texts of the spans of `line`, with their kinds.
    fn kinds(line: &str) -> Vec<(String, Kind)> {
        let chars: Vec<char> = line.chars().collect();
        let text = |s: &Span| chars[s.start..s.end].iter().collect::<String>();
        spans(line).iter().map(|s| (text(s), s.kind)).collect()
    }

    fn has(line: &str, text: &str, kind: Kind) -> bool {
        kinds(line).contains(&(text.to_owned(), kind))
    }

    #[test]
    fn ls_l() {
        let line = "-rw-r--r-- 1 alice_dev alice_dev 88745396 Dec 15 11:30 kub.sql";
        assert!(has(line, "-rw-r--r--", Kind::Mode));
        assert!(has(line, "1", Kind::Number));
        assert!(has(line, "88745396", Kind::Number));
        assert!(has(line, "Dec", Kind::Time));
        assert!(has(line, "15", Kind::Number));
        assert!(has(line, "11:30", Kind::Time));
        assert!(!kinds(line).iter().any(|(t, _)| t == "kub.sql"), "a file name stays plain");
    }

    #[test]
    fn a_login_banner() {
        let line = "Last login: Wed Dec 16 12:16:59 2026 from 192.168.50.249";
        assert!(has(line, "login", Kind::Keyword));
        assert!(has(line, ":", Kind::Punct));
        assert!(has(line, "Wed", Kind::Time));
        assert!(has(line, "12:16:59", Kind::Time));
        assert!(has(line, "2026", Kind::Number));
        assert!(has(line, "192.168.50.249", Kind::Address));
        let line = "Linux app-prod.example 4.19.0-27-amd64 #1 SMP Debian 4.19.316-1 (2024-06-25)";
        assert!(has(line, "4.19.0-27-amd64", Kind::Number));
        assert!(has(line, "2024-06-25", Kind::Time));
        assert!(has(line, "(", Kind::Punct) && has(line, ")", Kind::Punct));
    }

    #[test]
    fn good_bad_and_warnings() {
        let line = "passwd: password updated successfully";
        assert!(has(line, "passwd", Kind::Keyword) && has(line, ":", Kind::Punct));
        assert!(has(line, "password", Kind::Keyword));
        assert!(has(line, "successfully", Kind::Good));
        assert!(has("su: Authentication failure", "failure", Kind::Bad));
        assert!(has("Permission denied, please try again.", "denied", Kind::Bad));
        assert!(has("WARNING: deprecated option", "WARNING", Kind::Warn));
        assert!(has("Active: active (running)", "running", Kind::Good));
        assert!(has("su: Échec d'authentification", "Échec", Kind::Bad));
        assert!(has("12:20:09 [ERROR] connection", "ERROR", Kind::Bad));
        assert!(has("12:20:01 [INFO] backup", "INFO", Kind::Keyword));
    }

    #[test]
    fn quotes_paths_and_addresses() {
        let line = r#"Saved "notes.txt" to /home/ada/notes.txt and ~/backup, see https://x.org"#;
        assert!(has(line, "\"notes.txt\"", Kind::Quoted));
        assert!(has(line, "/home/ada/notes.txt", Kind::Path));
        assert!(has(line, "~/backup", Kind::Path), "{:?}", kinds(line));
        assert!(has(line, "https://x.org", Kind::Address));
        let prompt = "root@app-prod:/home/alice_dev#";
        assert!(has(prompt, prompt, Kind::Address));
        assert!(!kinds("it's here").iter().any(|(_, k)| *k == Kind::Quoted), "an apostrophe");
    }

    #[test]
    fn lists_and_plain_words() {
        assert!(has("- Only one failed try", "-", Kind::Punct));
        assert!(has("- Only one failed try", "failed", Kind::Bad));
        assert!(kinds("The programs included with the system are free software").is_empty());
        assert!(has("total 86668", "86668", Kind::Number));
        assert!(has("Used 50% of 3.4GiB", "50%", Kind::Number));
        assert!(has("Used 50% of 3.4GiB", "3.4GiB", Kind::Number));
        assert!(has("PermitRootLogin=no", "=", Kind::Punct));
    }

    #[test]
    fn spans_do_not_overlap_and_stay_in_the_line() {
        for line in ["a:b:c", "::", "\"open", "x@", "- ", "'", "1.2.3.4:22/x", "ä:ö", ""] {
            let all = spans(line);
            let len = line.chars().count();
            for pair in all.windows(2) {
                assert!(pair[0].end <= pair[1].start, "{line:?}: {all:?}");
            }
            assert!(all.iter().all(|s| s.start < s.end && s.end <= len), "{line:?}: {all:?}");
        }
    }

    #[test]
    fn the_users_words_come_before_the_built_in_ones() {
        let scheme = Scheme {
            good: vec!["Healthy".into()],
            bad: vec!["degraded".into(), "ok".into()],
            warn: vec!["slow".into()],
            keywords: vec!["kubectl".into()],
            plain: vec!["no".into()],
            ..Scheme::default()
        };
        let line = "kubectl: pod healthy, disk degraded, net slow, ok? no";
        let chars: Vec<char> = line.chars().collect();
        let text = |s: &Span| chars[s.start..s.end].iter().collect::<String>();
        let found = spans_with(line, &scheme);
        let with = |word: &str| found.iter().find(|s| text(s) == word).map(|s| s.kind);
        assert_eq!(with("kubectl"), Some(Kind::Keyword));
        assert_eq!(with("healthy"), Some(Kind::Good), "any case");
        assert_eq!(with("degraded"), Some(Kind::Bad));
        assert_eq!(with("slow"), Some(Kind::Warn));
        assert_eq!(with("ok"), Some(Kind::Bad), "the user's list wins");
        assert_eq!(with("no"), None, "kept plain");
        assert!(has(line, "no", Kind::Bad), "built in without the scheme");
    }

    #[test]
    fn the_scheme_is_read_and_written_as_a_toml_table() {
        let text = "good = [\"synced\"]\nplain = [\"up\"]\n\n\
                    [colors]\nnumber = \"#c678dd\"\npunct = \"#808080\"\n";
        let scheme: Scheme = toml::from_str(text).expect("parse");
        assert_eq!(scheme.colors[&Kind::Number].0, [0xc6, 0x78, 0xdd]);
        assert_eq!(scheme.colors[&Kind::Punct].0, [0x80; 3]);
        assert_eq!(scheme.good, ["synced"]);
        assert_eq!(toml::to_string(&scheme).expect("write"), text);
        assert_eq!(toml::to_string(&Scheme::default()).expect("write"), "");
        assert!(toml::from_str::<Scheme>("[colors]\nnumbers = \"#000000\"\n").is_err());
        let kinds: std::collections::BTreeSet<_> = Kind::ALL.iter().collect();
        assert_eq!(kinds.len(), Kind::ALL.len());
    }

    #[test]
    fn the_sample_shows_every_kind() {
        let found: std::collections::BTreeSet<Kind> =
            SAMPLE.iter().flat_map(|line| spans(line)).map(|s| s.kind).collect();
        for kind in Kind::ALL {
            assert!(found.contains(&kind), "{kind:?} is not in the sample");
        }
    }

    #[test]
    fn mac_and_ipv6_addresses() {
        let line = "    link/ether 00:1a:2b:3c:4d:5e brd ff:ff:ff:ff:ff:ff";
        assert!(has(line, "00:1a:2b:3c:4d:5e", Kind::Address));
        assert!(has(line, "ff:ff:ff:ff:ff:ff", Kind::Address));
        let line = "    inet6 fe80::a00:27ff:fe4e:66a1/64 scope link";
        assert!(has(line, "fe80::a00:27ff:fe4e:66a1/64", Kind::Address));
        assert!(has("tcp6  0  0 ::1:631  :::*  LISTEN", "::1:631", Kind::Address));
        let line = "Physical Address. . . . . . . . . : 00-1A-2B-3C-4D-5E";
        assert!(has(line, "00-1A-2B-3C-4D-5E", Kind::Address));
        assert!(has("2001:db8:0:0:0:0:0:1", "2001:db8:0:0:0:0:0:1", Kind::Address));
        // Times and C++ names are not addresses.
        assert!(has("at 12:16:59 now", "12:16:59", Kind::Time));
        assert!(!kinds("std::vector").iter().any(|(_, k)| *k == Kind::Address));
    }

    #[test]
    fn ids_and_hashes() {
        let line = "fd3beea Zoom terminal text with Ctrl+mouse wheel";
        assert!(has(line, "fd3beea", Kind::Id));
        let line = "UUID=3f2a9c1e-8b7d-4e21-9a0f-6c5d4b3a2e10 /boot ext4 defaults 0 2";
        assert!(has(line, "3f2a9c1e-8b7d-4e21-9a0f-6c5d4b3a2e10", Kind::Id));
        let sum = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert!(has(&format!("{sum}  empty.txt"), sum, Kind::Id));
        assert!(has("Digest: sha256:9a0f6c5d4b3a2e10", "9a0f6c5d4b3a2e10", Kind::Id));
        // Plain numbers and hex-looking words stay what they were.
        assert!(has("total 1234567", "1234567", Kind::Number));
        assert!(!kinds("a defaced wall").iter().any(|(_, k)| *k == Kind::Id));
        assert!(!kinds("Deadbeef1").iter().any(|(_, k)| *k == Kind::Id), "mixed case");
    }

    #[test]
    fn keys_of_key_value() {
        let line = "PATH=/usr/bin LANG=en_US.UTF-8 --port=8080 password=x";
        assert!(has(line, "PATH", Kind::Key) && has(line, "=", Kind::Punct));
        assert!(has(line, "/usr/bin", Kind::Path));
        assert!(has(line, "LANG", Kind::Key));
        assert!(has(line, "--port", Kind::Key) && has(line, "8080", Kind::Number));
        assert!(has(line, "password", Kind::Key), "a keyword as a key is a key");
        assert!(!has("a = b", "a", Kind::Key), "a space before = is not a key");
        assert!(has("if [ 1 == 2 ]", "1", Kind::Number));
    }

    #[test]
    fn http_status_codes_by_meaning() {
        assert!(has("HTTP/1.1 200 OK", "200", Kind::Good));
        assert!(has("HTTP/2 301", "301", Kind::Good));
        assert!(has("HTTP/1.1 404 Not Found", "404", Kind::Warn));
        let line = r#"10.0.0.7 - - [16/Dec/2026:12:20:01 +0100] "GET /api HTTP/1.1" 502 157 "-""#;
        assert!(has(line, "502", Kind::Bad));
        assert!(has(line, "157", Kind::Number), "only the status");
        // Without HTTP a number is a number.
        assert!(has("waited 404 ms", "404", Kind::Number));
    }
}
