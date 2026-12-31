//! The opt-in check for a newer release, stored as the `[updates]` table of
//! the profile file. Off unless the user turns it on: Wharfterm makes no network
//! request of its own accord.
//!
//! ```toml
//! [updates]
//! check = true
//! ```
//!
//! [`latest`] asks GitHub for the newest release (one blocking HTTPS GET:
//! run it off the UI thread) and [`newer`] decides whether its tag is newer
//! than the running version. Nothing is downloaded or installed.

use std::cmp::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// GitHub's "latest release" endpoint for Wharfterm (drafts and pre-releases
/// are never "latest").
pub const LATEST_URL: &str = "https://api.github.com/repos/majidninja/wharfterm/releases/latest";

/// How long the whole request may take.
const TIMEOUT: Duration = Duration::from_secs(15);
/// The release description can be long, but not this long.
const MAX_BODY: u64 = 1 << 20;

/// The newest published release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    #[serde(rename = "tag_name")]
    pub tag: String,
    /// The release page, to show the user.
    #[serde(rename = "html_url")]
    pub url: String,
}

/// Fetches the newest release from `url` (normally [`LATEST_URL`]).
/// Blocking. `Ok(None)` when no release has been published yet (404).
pub fn latest(url: &str) -> crate::Result<Option<Release>> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("wharfterm/", env!("CARGO_PKG_VERSION")))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let fail = |e: ureq::Error| crate::Error::Update(e.to_string());
    let mut response = match agent.get(url).header("Accept", "application/vnd.github+json").call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        Err(e) => return Err(fail(e)),
    };
    let release = response.body_mut().with_config().limit(MAX_BODY).read_json().map_err(fail)?;
    Ok(Some(release))
}

/// The `[updates]` table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Updates {
    /// Look for a newer release when the window starts.
    #[serde(default)]
    pub check: bool,
}

impl Updates {
    pub fn is_default(&self) -> bool {
        *self == Updates::default()
    }
}

/// A release version: `1.2.3`, optionally with a leading `v` and a
/// pre-release suffix (`1.2.3-rc.1`). Build metadata (`+...`) is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub numbers: [u64; 3],
    /// The text after `-`, if any. A pre-release sorts before its release.
    pub pre: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_string())),
            Some(_) => return None,
            None => (text, None),
        };
        let mut numbers = [0; 3];
        let mut parts = core.split('.');
        for number in &mut numbers {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *number = part.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(Version { numbers, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.numbers.cmp(&other.numbers).then_with(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => compare_pre(a, b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Semantic-versioning order of pre-release texts: dot-separated parts,
/// numbers compared as numbers and before words, fewer parts first.
fn compare_pre(a: &str, b: &str) -> Ordering {
    let mut a = a.split('.');
    let mut b = b.split('.');
    loop {
        let (x, y) = match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => (x, y),
        };
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// The version of `tag` if it is newer than `running`; `None` when it is
/// not newer or either one cannot be read.
pub fn newer(running: &str, tag: &str) -> Option<Version> {
    let running = Version::parse(running)?;
    let tag = Version::parse(tag)?;
    (tag > running).then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse() {
        let v = Version::parse("v1.20.3").unwrap();
        assert_eq!(v, Version { numbers: [1, 20, 3], pre: None });
        let v = Version::parse("0.2.0-rc.1+build5").unwrap();
        assert_eq!(v.numbers, [0, 2, 0]);
        assert_eq!(v.pre.as_deref(), Some("rc.1"));
        for bad in ["", "v", "1.2", "1.2.3.4", "1.x.3", "1.2.3-", "1..3", "-1.2.3", "nightly"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn versions_sort_like_semver() {
        let order = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "1.0.1",
            "1.2.0",
            "1.10.0",
            "2.0.0",
        ];
        for pair in order.windows(2) {
            let (a, b) = (Version::parse(pair[0]).unwrap(), Version::parse(pair[1]).unwrap());
            assert!(a < b, "{} < {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn only_a_newer_tag_counts() {
        assert_eq!(newer("0.1.0", "v0.2.0").map(|v| v.numbers), Some([0, 2, 0]));
        assert!(newer("0.1.0-dev", "v0.1.0").is_some());
        assert_eq!(newer("0.2.0", "v0.2.0"), None);
        assert_eq!(newer("0.2.0", "v0.1.9"), None);
        assert_eq!(newer("0.2.0", "v0.3.0-rc.1").map(|v| v.pre), Some(Some("rc.1".into())));
        assert_eq!(newer("0.2.0", "latest"), None);
        assert_eq!(newer("weird", "v9.0.0"), None);
    }

    /// A one-request HTTP server on loopback: answers with `status` and
    /// `body`, and hands back the request head it read.
    fn serve(status: &str, body: String) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/releases/latest", listener.local_addr().unwrap());
        let status = status.to_string();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                head.push(byte[0]);
            }
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            // The client may stop reading early (body over the limit).
            let _ = stream.write_all(reply.as_bytes());
            String::from_utf8(head).unwrap()
        });
        (url, server)
    }

    #[test]
    fn the_latest_release_is_read_from_the_server() {
        let body = r#"{"tag_name":"v0.3.0","html_url":"https://example.invalid/r/v0.3.0",
            "name":"Wharfterm v0.3.0","assets":[{"name":"wharfterm.zip"}]}"#;
        let (url, server) = serve("200 OK", body.into());
        let release = latest(&url).unwrap().unwrap();
        assert_eq!(release.tag, "v0.3.0");
        assert_eq!(release.url, "https://example.invalid/r/v0.3.0");
        let head = server.join().unwrap().to_ascii_lowercase();
        assert!(head.starts_with("get /releases/latest http/1.1\r\n"), "{head}");
        assert!(head.contains("\r\naccept: application/vnd.github+json\r\n"), "{head}");
        assert!(head.contains(concat!("\r\nuser-agent: wharfterm/", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn no_release_yet_is_not_an_error() {
        let (url, server) = serve("404 Not Found", r#"{"message":"Not Found"}"#.into());
        assert_eq!(latest(&url).unwrap(), None);
        server.join().unwrap();
    }

    #[test]
    fn bad_answers_are_errors() {
        let (url, server) = serve("500 Internal Server Error", "{}".into());
        let e = latest(&url).unwrap_err().to_string();
        assert!(e.starts_with("update check: ") && e.contains("500"), "{e}");
        server.join().unwrap();

        let (url, server) = serve("200 OK", r#"{"tag_name":1}"#.into());
        assert!(latest(&url).is_err());
        server.join().unwrap();

        let huge = format!(r#"{{"tag_name":"v1.0.0","html_url":"{}"}}"#, "x".repeat(2 << 20));
        let (url, server) = serve("200 OK", huge);
        assert!(latest(&url).is_err());
        server.join().unwrap();
    }

    #[test]
    fn a_closed_port_is_an_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        drop(listener);
        assert!(latest(&url).is_err());
    }

    #[test]
    fn the_check_is_off_unless_turned_on() {
        let file = crate::profile::ProfileFile::parse("").unwrap();
        assert!(!file.updates.check);
        assert!(!file.to_toml().contains("[updates]"));
        let file = crate::profile::ProfileFile::parse("[updates]\ncheck = true\n").unwrap();
        assert!(file.updates.check);
        assert!(file.to_toml().contains("[updates]\ncheck = true"));
    }
}
