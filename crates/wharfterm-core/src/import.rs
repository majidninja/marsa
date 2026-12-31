//! Import of sessions saved by other programs, as Wharfterm profiles.
//!
//! Every importer turns a file's text into profiles and nothing else:
//! passwords stored by the other program are never taken over.

use std::path::Path;

use crate::profile::{Profile, Target};
use crate::ssh_config::{self, Query};

/// Folder of the session tree that imported OpenSSH hosts go to.
pub const OPENSSH_GROUP: &str = "OpenSSH";

/// One SSH profile per concrete `Host` of an OpenSSH client configuration
/// (`~/.ssh/config`), named after it, with the host name, user and port
/// the configuration gives that host (`Host *` defaults included). `home`
/// replaces `~` in `Include` paths.
pub fn openssh(text: &str, home: Option<&Path>) -> Vec<Profile> {
    ssh_config::host_aliases(text)
        .into_iter()
        .map(|alias| {
            let query = Query { home, ..Query::new(&alias) };
            let config = ssh_config::lookup(text, &query);
            let target = Target::Ssh {
                host: config.host_name.unwrap_or_else(|| alias.clone()),
                port: config.port.unwrap_or(22),
                user: config.user,
                keepalive: None,
                tunnels: Vec::new(),
                jump: None,
                proxy: None,
                key: None,
                post_quantum_only: false,
                mosh: false,
            };
            Profile::new(alias, OPENSSH_GROUP, target)
        })
        .collect()
}

/// Folder of the session tree that imported PuTTY sessions go to.
pub const PUTTY_GROUP: &str = "PuTTY";

/// Where PuTTY keeps its sessions in the registry.
const PUTTY_KEY: &str = r"HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\";

/// The text of a file written on Windows: `regedit` exports are UTF-16
/// (little endian, with a byte order mark); other files (older exports,
/// MobaXterm sessions) are UTF-8, perhaps with a byte order mark.
pub fn windows_text(bytes: &[u8]) -> String {
    match bytes {
        [0xff, 0xfe, rest @ ..] => {
            let units: Vec<u16> =
                rest.as_chunks::<2>().0.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
            String::from_utf16_lossy(&units)
        }
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The values of one PuTTY session as found in a registry export.
#[derive(Default)]
struct PuttySession {
    name: String,
    protocol: Option<String>,
    host: Option<String>,
    port: Option<u32>,
    user: Option<String>,
    serial_line: Option<String>,
    serial_speed: Option<u32>,
}

impl PuttySession {
    /// A session under the key `key` (the name, `%`-encoded, below
    /// `...\PuTTY\Sessions`); `None` for "Default Settings".
    fn new(key: &str) -> Option<PuttySession> {
        let name = percent_decode(key);
        (name != "Default Settings").then(|| PuttySession { name, ..PuttySession::default() })
    }

    /// Take a value of the session's key, if it is one Wharfterm uses.
    fn set(&mut self, name: &str, value: RegValue) {
        match (name, value) {
            ("Protocol", RegValue::Text(text)) => self.protocol = Some(text),
            ("HostName", RegValue::Text(text)) => self.host = Some(text),
            ("UserName", RegValue::Text(text)) => self.user = Some(text),
            ("SerialLine", RegValue::Text(text)) => self.serial_line = Some(text),
            ("PortNumber", RegValue::Number(number)) => self.port = Some(number),
            ("SerialSpeed", RegValue::Number(number)) => self.serial_speed = Some(number),
            _ => {}
        }
    }

    /// The profile, for the kinds of session Wharfterm has (SSH, Telnet, raw
    /// TCP, serial) with what they need filled in.
    fn profile(self) -> Option<Profile> {
        let host = self.host.filter(|host| !host.is_empty());
        // `HostName` may carry the user: `user@host`.
        let (user, host) = match host.as_deref().and_then(|host| host.rsplit_once('@')) {
            Some((user, host)) => (Some(user.to_owned()), Some(host.to_owned())),
            None => (self.user.filter(|user| !user.is_empty()), host),
        };
        let port = |default: u16| match self.port {
            Some(port) => u16::try_from(port).ok().filter(|&port| port != 0),
            None => Some(default),
        };
        let target = match self.protocol.as_deref().unwrap_or("ssh") {
            "ssh" => Target::Ssh {
                host: host?,
                port: port(22)?,
                user,
                keepalive: None,
                tunnels: Vec::new(),
                jump: None,
                proxy: None,
                key: None,
                post_quantum_only: false,
                mosh: false,
            },
            "telnet" => Target::Telnet { host: host?, port: port(23)?, proxy: None },
            "raw" => Target::Tcp { host: host?, port: port(0)?, proxy: None },
            "serial" => Target::Serial {
                device: self.serial_line.filter(|line| !line.is_empty())?,
                baud: self.serial_speed.filter(|&speed| speed > 0).unwrap_or(9600),
            },
            _ => return None,
        };
        Some(Profile::new(self.name, PUTTY_GROUP, target))
    }
}

/// The PuTTY sessions in the text of a registry export (see [`windows_text`])
/// that Wharfterm can open, as profiles. "Default Settings" and sessions of
/// other kinds (rlogin, SUPDUP ...) are left out.
pub fn putty(text: &str) -> Vec<Profile> {
    let mut sessions: Vec<PuttySession> = Vec::new();
    // Whether the lines being read belong to the last session found.
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if let Some(key) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            let name = strip_prefix_ignore_case(key, PUTTY_KEY).filter(|name| !name.contains('\\'));
            let session = name.and_then(PuttySession::new);
            inside = session.is_some();
            sessions.extend(session);
            continue;
        }
        let (Some(session), true) = (sessions.last_mut(), inside) else { continue };
        if let Some((name, value)) = reg_value(line) {
            session.set(&name, value);
        }
    }
    sessions.into_iter().filter_map(PuttySession::profile).collect()
}

/// Session keys read from the registry: each key's name below
/// `...\PuTTY\Sessions` (still `%`-encoded) and its values.
pub type PuttyKeys = Vec<(String, Vec<(String, RegValue)>)>;

/// The PuTTY sessions of keys read from the registry itself.
pub fn putty_keys(keys: PuttyKeys) -> Vec<Profile> {
    let mut profiles = Vec::new();
    for (key, values) in keys {
        let Some(mut session) = PuttySession::new(&key) else { continue };
        for (name, value) in values {
            session.set(&name, value);
        }
        profiles.extend(session.profile());
    }
    profiles
}

/// The PuTTY sessions saved in this user's registry (`HKEY_CURRENT_USER`),
/// as profiles. Only on Windows; elsewhere an error says so.
pub fn putty_registry() -> Result<Vec<Profile>, String> {
    registry::putty_sessions().map(putty_keys)
}

#[cfg(windows)]
mod registry {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, RegType};
    use winreg::types::FromRegValue;

    use super::{PuttyKeys, RegValue};

    const SESSIONS: &str = r"Software\SimonTatham\PuTTY\Sessions";

    /// Every session key with its text and number values.
    pub(super) fn putty_sessions() -> Result<PuttyKeys, String> {
        let error = |e: std::io::Error| format!(r"HKEY_CURRENT_USER\{SESSIONS}: {e}");
        let sessions = RegKey::predef(HKEY_CURRENT_USER).open_subkey(SESSIONS).map_err(error)?;
        let mut keys = Vec::new();
        for name in sessions.enum_keys() {
            let name = name.map_err(error)?;
            let key = sessions.open_subkey(&name).map_err(error)?;
            let mut values = Vec::new();
            for value in key.enum_values() {
                let (value_name, value) = value.map_err(error)?;
                let value = match value.vtype {
                    RegType::REG_SZ | RegType::REG_EXPAND_SZ => {
                        String::from_reg_value(&value).ok().map(RegValue::Text)
                    }
                    RegType::REG_DWORD => u32::from_reg_value(&value).ok().map(RegValue::Number),
                    _ => None,
                };
                values.extend(value.map(|value| (value_name, value)));
            }
            keys.push((name, values));
        }
        Ok(keys)
    }
}

#[cfg(not(windows))]
mod registry {
    use super::PuttyKeys;

    /// There is no registry to read here.
    pub(super) fn putty_sessions() -> Result<PuttyKeys, String> {
        Err("PuTTY sessions are read from the registry only on Windows; give a .reg file".into())
    }
}

/// A registry value the PuTTY importer reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValue {
    Text(String),
    Number(u32),
}

/// `"Name"="text"` or `"Name"=dword:0000001f`; other kinds of value are
/// skipped.
fn reg_value(line: &str) -> Option<(String, RegValue)> {
    let (name, rest) = reg_string(line)?;
    let rest = rest.strip_prefix('=')?;
    let value = match rest.strip_prefix("dword:") {
        Some(hex) => RegValue::Number(u32::from_str_radix(hex.trim(), 16).ok()?),
        None => RegValue::Text(reg_string(rest)?.0),
    };
    Some((name, value))
}

/// A quoted registry string at the start of `text` (`\\` and `\"` escaped)
/// and what follows it.
fn reg_string(text: &str) -> Option<(String, &str)> {
    let body = text.strip_prefix('"')?;
    let mut value = String::new();
    let mut chars = body.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => value.push(chars.next()?.1),
            '"' => return Some((value, &body[at + 1..])),
            _ => value.push(c),
        }
    }
    None
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// PuTTY's session names: `%XX` stands for a byte.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|hex| std::str::from_utf8(hex).ok());
        match (bytes[i], hex.and_then(|hex| u8::from_str_radix(hex, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Folder of the session tree that imported MobaXterm sessions go to.
pub const MOBAXTERM_GROUP: &str = "MobaXterm";

/// The SSH and Telnet sessions of a MobaXterm session export
/// (`.mxtsessions`, see [`windows_text`]), as profiles in folders that
/// follow MobaXterm's (`SubRep`). A session is a line
/// `name=#109#0%host%port%user%...` (SSH) or `name=#98#1%host%port%...`
/// (Telnet); other kinds are left out.
pub fn mobaxterm(text: &str) -> Vec<Profile> {
    let mut profiles = Vec::new();
    let mut group = MOBAXTERM_GROUP.to_owned();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            group = MOBAXTERM_GROUP.to_owned();
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        if name == "SubRep" {
            let folders = value.split('\\').map(str::trim).filter(|part| !part.is_empty());
            group = std::iter::once(MOBAXTERM_GROUP).chain(folders).collect::<Vec<_>>().join("/");
            continue;
        }
        let Some(session) = value.strip_prefix('#') else { continue };
        let mut parts = session.split('#');
        let kind = parts.next().unwrap_or_default();
        let fields: Vec<&str> = parts.next().unwrap_or_default().split('%').collect();
        let host = fields.get(1).map(|host| host.trim()).filter(|host| !host.is_empty());
        let port = fields.get(2).and_then(|port| port.trim().parse::<u16>().ok());
        let user = fields.get(3).map(|user| user.trim()).filter(|user| !user.is_empty());
        let Some(host) = host.map(str::to_owned) else { continue };
        let target = match kind {
            "109" => Target::Ssh {
                host,
                port: port.filter(|&port| port != 0).unwrap_or(22),
                user: user.map(str::to_owned),
                keepalive: None,
                tunnels: Vec::new(),
                jump: None,
                proxy: None,
                key: None,
                post_quantum_only: false,
                mosh: false,
            },
            "98" => {
                let port = port.filter(|&port| port != 0).unwrap_or(23);
                Target::Telnet { host, port, proxy: None }
            }
            _ => continue,
        };
        profiles.push(Profile::new(name.trim(), group.clone(), target));
    }
    profiles
}

/// Put `imported` profiles into `profiles`, skipping any whose name is
/// already taken. Returns how many were added.
pub fn merge(profiles: &mut Vec<Profile>, imported: Vec<Profile>) -> usize {
    let before = profiles.len();
    for mut profile in imported {
        profile.name = crate::secrets::profile_name(std::mem::take(&mut profile.name));
        if !profiles.iter().any(|p| p.name == profile.name) {
            profiles.push(profile);
        }
    }
    profiles.len() - before
}

/// A program whose saved sessions can be imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    OpenSsh,
    Putty,
    MobaXterm,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::OpenSsh, Source::Putty, Source::MobaXterm];

    /// The source named on the command line: `openssh`, `putty`, `mobaxterm`.
    pub fn parse(name: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|source| source.name() == name)
    }

    /// The command line name.
    pub fn name(self) -> &'static str {
        match self {
            Source::OpenSsh => "openssh",
            Source::Putty => "putty",
            Source::MobaXterm => "mobaxterm",
        }
    }

    /// The name shown to people, with the file it reads.
    pub fn label(self) -> &'static str {
        match self {
            Source::OpenSsh => "OpenSSH config",
            Source::Putty => "PuTTY registry export (.reg)",
            Source::MobaXterm => "MobaXterm sessions (.mxtsessions)",
        }
    }

    /// The file read when none is given, if there is a usual one.
    pub fn default_file(self) -> Option<std::path::PathBuf> {
        match self {
            Source::OpenSsh => ssh_config::default_path(),
            Source::Putty | Source::MobaXterm => None,
        }
    }

    /// The profiles in `text`, a file of this kind; `home` resolves `~` in an
    /// OpenSSH config.
    pub fn profiles(self, text: &str, home: Option<&Path>) -> Vec<Profile> {
        match self {
            Source::OpenSsh => openssh(text, home),
            Source::Putty => putty(text),
            Source::MobaXterm => mobaxterm(text),
        }
    }
}

/// Read `file`, saved by `source`, as profiles (blocking: call it off the UI
/// thread). The error says which file could not be read.
pub fn read_file(source: Source, file: &Path, home: Option<&Path>) -> Result<Vec<Profile>, String> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(source.profiles(&windows_text(&bytes), home)),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// Read the sessions of `source` from `file`, or with no file from where
/// `source` keeps them: `~/.ssh/config`, or for PuTTY the Windows registry.
/// Blocking: call it off the UI thread.
pub fn read(
    source: Source,
    file: Option<&Path>,
    home: Option<&Path>,
) -> Result<Vec<Profile>, String> {
    match (file, source) {
        (Some(file), _) => read_file(source, file, home),
        (None, Source::Putty) => putty_registry(),
        (None, _) => match source.default_file() {
            Some(file) => read_file(source, &file, home),
            None => Err(format!("Which file? ({})", source.label())),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh(profile: &Profile) -> (&str, &str, u16, Option<&str>) {
        match &profile.target {
            Target::Ssh { host, port, user, .. } => {
                (profile.name.as_str(), host.as_str(), *port, user.as_deref())
            }
            other => panic!("not SSH: {other:?}"),
        }
    }

    #[test]
    fn concrete_hosts_become_ssh_profiles() {
        let config = "\
# comment
Host web db
    HostName %h.example.com
Host db
    Port 2222
Host *.internal !bastion
    User nobody
Host bastion
    HostName 192.0.2.7
    User Admin
Host web
Host *
    User me
";
        let profiles = openssh(config, None);
        let found: Vec<_> = profiles.iter().map(ssh).collect();
        assert_eq!(
            found,
            [
                ("web", "web.example.com", 22, Some("me")),
                ("db", "db.example.com", 2222, Some("me")),
                ("bastion", "192.0.2.7", 22, Some("Admin")),
            ]
        );
        assert!(profiles.iter().all(|p| p.group == OPENSSH_GROUP));
        assert!(openssh("Host *\n  User me\n", None).is_empty());
    }

    const PUTTY_REG: &str = r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions]

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Default%20Settings]
"HostName"=""
"Protocol"="ssh"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\prod%2Fweb%20%231]
"HostName"="deploy@web.example.com"
"PortNumber"=dword:00000016
"Protocol"="ssh"
"UserName"="ignored"
"Colour0"="187,187,187"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\switch]
"HostName"="10.0.0.2"
"PortNumber"=dword:00000017
"Protocol"="telnet"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\console]
"Protocol"="serial"
"SerialLine"="COM3"
"SerialSpeed"=dword:00002580

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\echo]
"HostName"="h\"x"
"PortNumber"=dword:00000007
"Protocol"="raw"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\old]
"HostName"="h"
"Protocol"="rlogin"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\SshHostKeys]
"HostName"="not a session"
"#;

    #[test]
    fn putty_sessions_from_a_registry_export() {
        let profiles = putty(PUTTY_REG);
        let names: Vec<&str> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["prod/web #1", "switch", "console", "echo"]);
        assert_eq!(ssh(&profiles[0]), ("prod/web #1", "web.example.com", 22, Some("deploy")));
        let targets: Vec<&Target> = profiles[1..].iter().map(|p| &p.target).collect();
        assert_eq!(
            targets,
            [
                &Target::Telnet { host: "10.0.0.2".into(), port: 23, proxy: None },
                &Target::Serial { device: "COM3".into(), baud: 9600 },
                &Target::Tcp { host: "h\"x".into(), port: 7, proxy: None },
            ]
        );
        assert!(profiles.iter().all(|p| p.group == PUTTY_GROUP));
    }

    #[test]
    fn putty_sessions_from_registry_keys() {
        let text = |name: &str, value: &str| (name.to_owned(), RegValue::Text(value.into()));
        let number = |name: &str, value| (name.to_owned(), RegValue::Number(value));
        let keys = vec![
            ("Default%20Settings".to_owned(), vec![text("HostName", "default")]),
            ("prod%2Fweb".to_owned(), vec![text("HostName", "me@web"), number("PortNumber", 2)]),
            ("line".to_owned(), vec![text("Protocol", "serial"), text("SerialLine", "COM4")]),
            ("odd".to_owned(), vec![text("PortNumber", "22"), text("Protocol", "rlogin")]),
        ];
        let profiles = putty_keys(keys);
        assert_eq!(profiles.len(), 2);
        assert_eq!(ssh(&profiles[0]), ("prod/web", "web", 2, Some("me")));
        assert_eq!(profiles[1].target, Target::Serial { device: "COM4".into(), baud: 9600 });
        if cfg!(not(windows)) {
            assert!(putty_registry().unwrap_err().contains("only on Windows"));
        }
    }

    #[test]
    fn registry_exports_are_read_as_utf16_or_utf8() {
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend("Windows Registry Editor ⌁".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(windows_text(&utf16), "Windows Registry Editor ⌁");
        assert_eq!(windows_text(b"\xef\xbb\xbfREGEDIT4"), "REGEDIT4");
        assert_eq!(windows_text(b"REGEDIT4"), "REGEDIT4");
        assert_eq!(putty(&windows_text(&utf16)), []);
    }

    #[test]
    fn mobaxterm_ssh_and_telnet_sessions_in_their_folders() {
        let text = "\
[Bookmarks]
SubRep=
ImgNum=42
db=#109#0%db.example.com%2222%admin%%-1%-1%%%%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0%0#0# #-1
desktop=#91#4%192.0.2.9%3389%%-1%0%0%0#MobaFont%10#0# #-1

[Bookmarks_1]
SubRep=Prod\\Web
ImgNum=41
web1=#109#0%web1.example.com%22%%%-1%-1%%#MobaFont%10#0# #-1
switch=#98#1%10.0.0.2%23%%%2%%#MobaFont%10#0# #-1
broken=#109#0%%22%%
";
        let profiles = mobaxterm(text);
        let found: Vec<(&str, &str, &Target)> =
            profiles.iter().map(|p| (p.name.as_str(), p.group.as_str(), &p.target)).collect();
        let ssh = |host: &str, port, user: Option<&str>| Target::Ssh {
            host: host.into(),
            port,
            user: user.map(Into::into),
            keepalive: None,
            tunnels: Vec::new(),
            jump: None,
            proxy: None,
            key: None,
            post_quantum_only: false,
            mosh: false,
        };
        assert_eq!(
            found,
            [
                ("db", "MobaXterm", &ssh("db.example.com", 2222, Some("admin"))),
                ("web1", "MobaXterm/Prod/Web", &ssh("web1.example.com", 22, None)),
                (
                    "switch",
                    "MobaXterm/Prod/Web",
                    &Target::Telnet { host: "10.0.0.2".into(), port: 23, proxy: None }
                ),
            ]
        );
    }

    #[test]
    fn merging_keeps_existing_names() {
        let mut profiles = openssh("Host a\nHost b\n", None);
        let more = openssh("Host b\n  Port 2\nHost c\n", None);
        assert_eq!(merge(&mut profiles, more), 1);
        let found: Vec<_> = profiles.iter().map(ssh).collect();
        assert_eq!(found, [("a", "a", 22, None), ("b", "b", 22, None), ("c", "c", 22, None)]);
    }

    #[test]
    fn sources_by_name_and_from_files() {
        for source in Source::ALL {
            assert_eq!(Source::parse(source.name()), Some(source));
        }
        assert_eq!(Source::parse("windterm"), None);
        assert_eq!(Source::Putty.default_file(), None);

        let file = std::env::temp_dir().join(format!("wharfterm-import-{}", std::process::id()));
        std::fs::write(&file, "Host a\n").unwrap();
        let hosts = read_file(Source::OpenSsh, &file, None);
        let putty = read_file(Source::Putty, &file, None);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(hosts.unwrap().iter().map(ssh).collect::<Vec<_>>(), [("a", "a", 22, None)]);
        assert_eq!(putty, Ok(Vec::new()));
        let missing = read_file(Source::MobaXterm, &file, None).unwrap_err();
        assert!(missing.starts_with(&file.display().to_string()), "{missing}");
        assert!(read(Source::MobaXterm, None, None).unwrap_err().starts_with("Which file?"));
        assert_eq!(read(Source::Putty, Some(&file), None), Err(missing.clone()));
    }
}
