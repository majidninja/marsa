//! The profile form's model, without the toolkit: the fields as typed,
//! turned into a checked `Profile`, and the change applied to the list.

use wharfterm_core::line_ending::LineEnding;
use wharfterm_core::session_log::LogFormat;
use wharfterm_core::{Profile, Target};

use crate::{expect_edit, snippet_edit};

/// Ports and speed used when the field is left empty.
const SSH_PORT: u16 = 22;
const TELNET_PORT: u16 = 23;
const VNC_PORT: u16 = wharfterm_core::transport::vnc::PORT;
const RDP_PORT: u16 = wharfterm_core::transport::rdp::PORT;
const BAUD: u32 = 115_200;

/// Tab colours the form offers, by name; any other `#rrggbb` in the file is
/// kept and shown as "Custom".
pub const COLOR_PRESETS: [(&str, &str); 8] = [
    ("Red", "#d9534f"),
    ("Orange", "#e8883a"),
    ("Yellow", "#d4b13f"),
    ("Green", "#4caf50"),
    ("Teal", "#26a69a"),
    ("Blue", "#3d8bd9"),
    ("Purple", "#9b59b6"),
    ("Grey", "#8a8f98"),
];

/// The kinds of connection a profile can be, in the order offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ssh,
    Rdp,
    Vnc,
    Telnet,
    Tcp,
    Serial,
    Shell,
}

impl Kind {
    pub const ALL: [Kind; 7] =
        [Kind::Ssh, Kind::Rdp, Kind::Vnc, Kind::Telnet, Kind::Tcp, Kind::Serial, Kind::Shell];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ssh => "SSH",
            Kind::Telnet => "Telnet",
            Kind::Tcp => "Raw TCP",
            Kind::Serial => "Serial",
            Kind::Vnc => "VNC",
            Kind::Rdp => "RDP",
            Kind::Shell => "Local program",
        }
    }

    /// Which text fields this kind uses.
    pub fn uses_host(self) -> bool {
        !matches!(self, Kind::Serial | Kind::Shell)
    }

    /// Does it show a desktop, not a terminal?
    pub fn is_desktop(self) -> bool {
        matches!(self, Kind::Vnc | Kind::Rdp)
    }

    /// The port when the form names none.
    pub fn port(self) -> Option<u16> {
        match self {
            Kind::Ssh => Some(SSH_PORT),
            Kind::Telnet => Some(TELNET_PORT),
            Kind::Vnc => Some(VNC_PORT),
            Kind::Rdp => Some(RDP_PORT),
            _ => None,
        }
    }
}

/// The pages of the form, in the order of its side bar: what every session
/// needs first, what few do last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    General,
    Connection,
    Forwarding,
    Terminal,
    Automation,
}

impl Page {
    /// The pages with something for `kind`.
    pub fn of(kind: Kind) -> &'static [Page] {
        use Page::*;
        match kind {
            Kind::Ssh => &[General, Connection, Forwarding, Terminal, Automation],
            Kind::Vnc | Kind::Rdp => &[General, Connection],
            _ => &[General, Connection, Terminal, Automation],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Connection => "Connection",
            Page::Forwarding => "Forwarding",
            Page::Terminal => "Terminal",
            Page::Automation => "Automation",
        }
    }
}

/// The form's fields as typed. Fields the chosen kind does not use are kept,
/// so switching the kind back and forth loses nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    /// The name of the profile being edited; `None` for a new one.
    pub editing: Option<String>,
    pub name: String,
    pub group: String,
    pub kind: Kind,
    /// The page shown.
    pub page: Page,
    /// Reconnect by itself when the connection fails.
    pub reconnect: bool,
    /// Log every session to a file, in this format.
    pub log: Option<LogFormat>,
    /// What Enter sends.
    pub line_ending: LineEnding,
    /// SSH: forward X11 to this machine's display.
    pub x11: bool,
    /// The tab colour, `#rrggbb`, kept as it was (no field for it yet).
    pub color: Option<String>,
    pub host: String,
    pub port: String,
    pub user: String,
    /// RDP: the Windows domain of the user.
    pub domain: String,
    /// SSH keep-alive interval in seconds; empty for the default.
    pub keepalive: String,
    /// SSH forwards, one OpenSSH-style option per line (`-L 8080:db:5432`).
    pub tunnels: String,
    /// SSH jump hosts (`ops@bastion:2222,inner` or `none`); empty to
    /// follow `~/.ssh/config`. For a desktop, SSH servers to go through.
    pub jump: String,
    /// Proxy of everything on the network (`socks5://gw:1080`); empty for none.
    pub proxy: String,
    /// Log in with the key file below ("Use a key file" ticked). Off: no
    /// key file is tried, so a password-only host asks no passphrase.
    pub use_key: bool,
    /// SSH private key file, used only when `use_key` is ticked.
    pub key: String,
    /// SSH: refuse a server without a post-quantum key exchange.
    pub post_quantum_only: bool,
    /// SSH: run the shell over Mosh.
    pub mosh: bool,
    pub device: String,
    pub baud: String,
    pub program: String,
    /// The profile's snippets, as typed.
    pub snippets: Vec<snippet_edit::Row>,
    /// The profile's login steps, as typed.
    pub expect: Vec<expect_edit::Row>,
}

impl Form {
    /// An empty form for a new SSH profile in `group`.
    pub fn new(group: &str) -> Form {
        Form {
            editing: None,
            name: String::new(),
            group: group.to_owned(),
            kind: Kind::Ssh,
            page: Page::General,
            reconnect: true,
            log: None,
            line_ending: LineEnding::Cr,
            x11: false,
            color: None,
            host: String::new(),
            port: String::new(),
            user: String::new(),
            domain: String::new(),
            keepalive: String::new(),
            tunnels: String::new(),
            jump: String::new(),
            proxy: String::new(),
            use_key: false,
            key: String::new(),
            post_quantum_only: false,
            mosh: false,
            device: String::new(),
            baud: String::new(),
            program: String::new(),
            snippets: Vec::new(),
            expect: Vec::new(),
        }
    }

    /// A form showing `profile`, to edit it.
    pub fn edit(profile: &Profile) -> Form {
        let mut form = Form::new(&profile.group);
        form.editing = Some(profile.name.clone());
        form.name = profile.name.clone();
        form.reconnect = profile.reconnect;
        form.log = profile.log;
        form.line_ending = profile.line_ending;
        form.x11 = profile.x11;
        form.color = profile.color.clone();
        form.snippets = snippet_edit::rows(&profile.snippets);
        form.expect = expect_edit::rows(&profile.expect);
        match &profile.target {
            Target::Ssh {
                host,
                port,
                user,
                keepalive,
                tunnels,
                jump,
                proxy,
                key,
                post_quantum_only,
                mosh,
            } => {
                form.post_quantum_only = *post_quantum_only;
                form.mosh = *mosh;
                form.kind = Kind::Ssh;
                form.use_key = key.is_some();
                form.key = key.clone().unwrap_or_default();
                form.proxy = proxy.as_ref().map(ToString::to_string).unwrap_or_default();
                form.host = host.clone();
                form.port = if *port == SSH_PORT { String::new() } else { port.to_string() };
                form.user = user.clone().unwrap_or_default();
                form.keepalive = keepalive.map(|seconds| seconds.to_string()).unwrap_or_default();
                let lines: Vec<String> = tunnels.iter().map(ToString::to_string).collect();
                form.tunnels = lines.join("\n");
                form.jump = jump.clone().unwrap_or_default();
            }
            Target::Telnet { host, port, proxy } => {
                form.kind = Kind::Telnet;
                form.proxy = proxy.as_ref().map(ToString::to_string).unwrap_or_default();
                form.host = host.clone();
                form.port = if *port == TELNET_PORT { String::new() } else { port.to_string() };
            }
            Target::Tcp { host, port, proxy } => {
                form.kind = Kind::Tcp;
                form.proxy = proxy.as_ref().map(ToString::to_string).unwrap_or_default();
                form.host = host.clone();
                form.port = port.to_string();
            }
            Target::Vnc { host, port, jump, proxy } => {
                form.kind = Kind::Vnc;
                form.proxy = proxy.as_ref().map(ToString::to_string).unwrap_or_default();
                form.jump = jump.clone().unwrap_or_default();
                form.host = host.clone();
                form.port = if *port == VNC_PORT { String::new() } else { port.to_string() };
            }
            Target::Rdp { host, port, user, domain, jump, proxy } => {
                form.kind = Kind::Rdp;
                form.proxy = proxy.as_ref().map(ToString::to_string).unwrap_or_default();
                form.jump = jump.clone().unwrap_or_default();
                form.user = user.clone().unwrap_or_default();
                form.domain = domain.clone().unwrap_or_default();
                form.host = host.clone();
                form.port = if *port == RDP_PORT { String::new() } else { port.to_string() };
            }
            Target::Serial { device, baud } => {
                form.kind = Kind::Serial;
                form.device = device.clone();
                form.baud = if *baud == BAUD { String::new() } else { baud.to_string() };
            }
            Target::Shell { program } => {
                form.kind = Kind::Shell;
                form.program = program.clone().unwrap_or_default();
            }
        }
        form
    }

    /// The profile the form describes, or what is wrong with it and
    /// on which page. `others`
    /// are the saved profiles: a name must not be taken by another one.
    pub fn checked(&self, others: &[Profile]) -> Result<Profile, (Page, String)> {
        let general = |why: String| (Page::General, why);
        let connection = |why: String| (Page::Connection, why);
        let name = self.name.trim();
        if name.is_empty() {
            return Err(general("The name is empty".into()));
        }
        if wharfterm_core::secrets::is_reserved(name) {
            let why = "A name cannot start with \"miftah:\" or hold \"://\"";
            return Err(general(why.into()));
        }
        let taken = others.iter().any(|p| p.name == name && Some(&p.name) != self.editing.as_ref());
        if taken {
            return Err(general(format!("There is already a profile called \"{name}\"")));
        }
        // Folders are separated by `/`; empty parts would make nameless folders.
        let group: Vec<&str> =
            self.group.split('/').map(str::trim).filter(|p| !p.is_empty()).collect();
        let host = self.host.trim();
        if self.kind.uses_host() && host.is_empty() {
            return Err(general("The host is empty".into()));
        }
        let port = || -> Result<u16, String> {
            match (self.port.trim(), self.kind.port()) {
                ("", Some(port)) => Ok(port),
                ("", None) => Err("The port is empty".into()),
                (text, _) => match text.parse() {
                    Ok(port) if port != 0 => Ok(port),
                    _ => Err(format!("Invalid port: {text}")),
                },
            }
        };
        let optional = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        let proxy = match self.kind.uses_host() {
            true => {
                optional(&self.proxy).map(|text| text.parse()).transpose().map_err(connection)?
            }
            false => None,
        };
        let jump = || -> Result<Option<String>, (Page, String)> {
            let jump = optional(&self.jump);
            let hops = jump.iter().filter(|jump| !jump.eq_ignore_ascii_case("none"));
            for hop in hops.flat_map(|jump| jump.split(',')).map(str::trim) {
                if hop.contains("://") || crate::ssh::parse_target(hop).is_err() {
                    let why = format!("Invalid jump host: \"{hop}\" (use user@host:port)");
                    return Err(connection(why));
                }
            }
            Ok(jump)
        };
        let target = match self.kind {
            Kind::Vnc => Target::Vnc {
                host: host.to_owned(),
                port: port().map_err(general)?,
                jump: jump()?,
                proxy,
            },
            Kind::Rdp => Target::Rdp {
                host: host.to_owned(),
                port: port().map_err(general)?,
                user: optional(&self.user),
                domain: optional(&self.domain),
                jump: jump()?,
                proxy,
            },
            Kind::Ssh => {
                let keepalive = match self.keepalive.trim() {
                    "" => None,
                    text => match text.parse() {
                        Ok(seconds) => Some(seconds),
                        _ => return Err(connection(format!("Invalid keep-alive seconds: {text}"))),
                    },
                };
                let jump = jump()?;
                let lines = self.tunnels.lines().map(str::trim).filter(|line| !line.is_empty());
                let tunnels = lines.map(str::parse).collect::<Result<_, String>>();
                let tunnels = tunnels.map_err(|why| (Page::Forwarding, why))?;
                // Unticked, the path stays in the form but is not saved.
                let key = if self.use_key { optional(&self.key) } else { None };
                if self.use_key && key.is_none() {
                    let why = "Choose a key file, or untick \"Use a key file\"";
                    return Err(general(why.into()));
                }
                Target::Ssh {
                    host: host.to_owned(),
                    port: port().map_err(general)?,
                    user: optional(&self.user),
                    keepalive,
                    tunnels,
                    jump,
                    proxy,
                    key,
                    post_quantum_only: self.post_quantum_only,
                    mosh: self.mosh,
                }
            }
            Kind::Telnet => {
                Target::Telnet { host: host.to_owned(), port: port().map_err(general)?, proxy }
            }
            Kind::Tcp => {
                Target::Tcp { host: host.to_owned(), port: port().map_err(general)?, proxy }
            }
            Kind::Serial => {
                let device = self.device.trim();
                if device.is_empty() {
                    return Err(general("The device is empty".into()));
                }
                let baud = match self.baud.trim() {
                    "" => BAUD,
                    text => match text.parse() {
                        Ok(baud) if baud > 0 => baud,
                        _ => return Err(general(format!("Invalid speed: {text}"))),
                    },
                };
                Target::Serial { device: device.to_owned(), baud }
            }
            Kind::Shell => Target::Shell { program: optional(&self.program) },
        };
        let automation = |why: String| (Page::Automation, why);
        let mut profile = Profile::new(name, group.join("/"), target);
        profile.reconnect = self.reconnect;
        profile.color = self.color.clone();
        if self.kind.is_desktop() {
            // The rest is about a terminal.
            return Ok(profile);
        }
        profile.log = self.log;
        profile.line_ending = self.line_ending;
        profile.x11 = self.x11 && self.kind == Kind::Ssh;
        profile.snippets = snippet_edit::snippets(&self.snippets).map_err(automation)?;
        profile.expect = expect_edit::rules(&self.expect).map_err(automation)?;
        Ok(profile)
    }

    /// Is something on `page` set to other than what a new session has? Not
    /// told of the first page, which is always filled in.
    pub fn is_set(&self, page: Page) -> bool {
        let filled = |text: &str| !text.trim().is_empty();
        let ssh = self.kind == Kind::Ssh;
        match page {
            Page::General => false,
            Page::Connection => {
                !self.reconnect
                    || self.kind.uses_host() && filled(&self.proxy)
                    || self.kind.is_desktop() && filled(&self.jump)
                    || ssh
                        && (self.mosh
                            || self.post_quantum_only
                            || filled(&self.jump)
                            || filled(&self.keepalive))
            }
            Page::Forwarding => ssh && (self.x11 || filled(&self.tunnels)),
            Page::Terminal => self.log.is_some() || self.line_ending != LineEnding::Cr,
            Page::Automation => !self.snippets.is_empty() || !self.expect.is_empty(),
        }
    }

    /// [`Form::checked`] without the page.
    #[cfg(test)]
    pub fn profile(&self, others: &[Profile]) -> Result<Profile, String> {
        self.checked(others).map_err(|(_, why)| why)
    }
}

/// The private keys in `dir` (normally `~/.ssh`), sorted: files beside a
/// `.pub` of the same name, or called `id_*`; never the public keys,
/// `known_hosts`, `config` or `authorized_keys`.
pub fn private_keys(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut keys: Vec<std::path::PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_file())
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
            let skip = ["known_hosts", "known_hosts.old", "config", "authorized_keys"];
            if name.ends_with(".pub") || skip.contains(&name) {
                return false;
            }
            name.starts_with("id_") || path.with_file_name(format!("{name}.pub")).is_file()
        })
        .collect();
    keys.sort();
    keys
}

/// Put `profile` in the list: in place of the one called `editing`, or at
/// the end if that is `None` or gone.
pub fn apply(profiles: &mut Vec<Profile>, editing: Option<&str>, profile: Profile) {
    match profiles.iter_mut().find(|p| Some(p.name.as_str()) == editing) {
        Some(slot) => *slot = profile,
        None => profiles.push(profile),
    }
}

/// Put a copy of the profile called `name` right after it, named
/// "`name` (copy)", or "(copy 2)", "(copy 3)"... when that is taken. The
/// copy's name, or `None` if there is no such profile.
pub fn duplicate(profiles: &mut Vec<Profile>, name: &str) -> Option<String> {
    let at = profiles.iter().position(|p| p.name == name)?;
    let taken = |new: &str| profiles.iter().any(|p| p.name == new);
    let mut copy_name = format!("{name} (copy)");
    let mut n = 2;
    while taken(&copy_name) {
        copy_name = format!("{name} (copy {n})");
        n += 1;
    }
    let mut copy = profiles[at].clone();
    copy.name.clone_from(&copy_name);
    profiles.insert(at + 1, copy);
    Some(copy_name)
}

/// Take the profile called `name` out of the list. False if there was none.
pub fn remove(profiles: &mut Vec<Profile>, name: &str) -> bool {
    let before = profiles.len();
    profiles.retain(|p| p.name != name);
    profiles.len() != before
}

#[cfg(test)]
mod tests {
    use wharfterm_core::{ExpectRule, Snippet};

    use super::*;

    #[test]
    fn a_key_file_is_used_only_when_ticked() {
        let mut form = Form::new("");
        (form.name, form.host) = ("web".into(), "web.test".into());
        form.key = "~/.ssh/id_ed25519".into();
        let key = |form: &Form| match form.profile(&[]).unwrap().target {
            Target::Ssh { key, .. } => key,
            _ => unreachable!(),
        };
        assert_eq!(key(&form), None, "a new profile uses no key file");
        form.use_key = true;
        assert_eq!(key(&form).as_deref(), Some("~/.ssh/id_ed25519"));
        form.key.clear();
        assert!(form.profile(&[]).unwrap_err().contains("key file"));
        let profile = Profile::new("web", "", Target::ssh("web.test", 22, None));
        assert!(!Form::edit(&profile).use_key);
    }

    #[test]
    fn a_duplicate_comes_after_its_original_with_a_free_name() {
        let mut profiles = vec![ssh("web", 2222), ssh("db", 22)];
        assert_eq!(duplicate(&mut profiles, "web").as_deref(), Some("web (copy)"));
        assert_eq!(duplicate(&mut profiles, "web").as_deref(), Some("web (copy 2)"));
        let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["web", "web (copy 2)", "web (copy)", "db"]);
        let mut copy = profiles[2].clone();
        copy.name = "web".into();
        assert_eq!(copy, profiles[0], "everything but the name is copied");
        assert_eq!(duplicate(&mut profiles, "gone"), None);
        assert_eq!(profiles.len(), 4);
    }

    #[test]
    fn color_presets_are_valid_and_distinct() {
        let mut seen = std::collections::HashSet::new();
        for (name, text) in COLOR_PRESETS {
            let rgb = wharfterm_core::profile::parse_color(text).expect(name);
            assert_eq!(wharfterm_core::profile::color_text(rgb), text, "{name} is not canonical");
            assert!(seen.insert(rgb), "{name} repeats a colour");
        }
    }

    #[test]
    fn private_keys_are_found_by_name_or_public_half() {
        let dir = std::env::temp_dir().join(format!("wharfterm-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["id_ed25519", "id_ed25519.pub", "work", "work.pub", "notes.txt"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        for name in ["known_hosts", "config", "authorized_keys"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let found = private_keys(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [dir.join("id_ed25519"), dir.join("work")]);
        assert!(private_keys(&dir).is_empty(), "a missing folder has none");
    }

    #[test]
    fn mistakes_and_settings_are_on_their_page() {
        let mut form = Form::new("");
        let page = |form: &Form| form.checked(&[]).unwrap_err().0;
        assert_eq!(page(&form), Page::General);
        (form.name, form.host) = ("web".into(), "web.test".into());
        let set = |form: &Form| -> Vec<Page> {
            Page::of(form.kind).iter().copied().filter(|page| form.is_set(*page)).collect()
        };
        assert!(set(&form).is_empty(), "a new session has no dots");
        form.snippets.push(snippet_edit::Row { name: String::new(), text: "ls".into() });
        assert_eq!(page(&form), Page::Automation);
        form.tunnels = "-L 1".into();
        assert_eq!(page(&form), Page::Forwarding);
        form.jump = "a,,b".into();
        assert_eq!(page(&form), Page::Connection);
        assert_eq!(set(&form), [Page::Connection, Page::Forwarding, Page::Automation]);
        form.kind = Kind::Serial;
        assert_eq!(set(&form), [Page::Automation], "only what this kind uses");
    }

    #[test]
    fn a_bad_snippet_is_told() {
        let mut form = Form::edit(&ssh("a", 22));
        form.snippets.push(snippet_edit::Row { name: String::new(), text: "ls".into() });
        assert_eq!(form.profile(&[]).unwrap_err(), "A snippet has no name");
    }

    fn ssh(name: &str, port: u16) -> Profile {
        // A keep-alive of its own on the non-default port, to round-trip both.
        let keepalive = (port != 22).then_some(10);
        let tunnels = if port == 22 {
            Vec::new()
        } else {
            vec!["-L 8080:db:5432".parse().unwrap(), "-D [::1]:1080".parse().unwrap()]
        };
        let (host, user) = ("web.test".into(), Some("ada".into()));
        let jump = (port != 22).then(|| "ops@bastion.test:2222,inner".to_owned());
        let proxy = (port != 22).then(|| "socks5://gw.test:1080".parse().unwrap());
        let key = (port != 22).then(|| "~/.ssh/work_ed25519".to_owned());
        let target = Target::Ssh {
            host,
            port,
            user,
            keepalive,
            tunnels,
            jump,
            proxy,
            key,
            post_quantum_only: port != 22,
            mosh: port != 22,
        };
        let mut profile = Profile::new(name, "prod/web", target);
        profile.reconnect = port == 22;
        profile.log = (port != 22).then_some(LogFormat::Text);
        profile.x11 = port != 22;
        profile.color = (port != 22).then(|| "#d9534f".to_owned());
        if port != 22 {
            profile.snippets = vec![Snippet { name: "up".into(), text: "uptime\n".into() }];
            let on = "Password: ".into();
            profile.expect = vec![ExpectRule { on, send: String::new(), password: true }];
        }
        profile
    }

    fn other(name: &str, group: &str, log: Option<LogFormat>, target: Target) -> Profile {
        let mut profile = Profile::new(name, group, target);
        profile.log = log;
        if matches!(profile.target, Target::Serial { .. }) {
            profile.line_ending = LineEnding::Crlf;
        }
        profile
    }

    #[test]
    fn every_kind_round_trips_through_the_form() {
        let profiles = [
            ssh("a", 22),
            ssh("b", 2222),
            other(
                "t",
                "",
                Some(LogFormat::Raw),
                Target::Telnet {
                    host: "sw.test".into(),
                    port: 23,
                    proxy: Some("http://[::1]:3128".parse().unwrap()),
                },
            ),
            other("r", "", None, Target::Tcp { host: "192.0.2.1".into(), port: 7, proxy: None }),
            other("s", "lab", None, Target::Serial { device: "/dev/ttyUSB0".into(), baud: 9600 }),
            other("l", "", None, Target::Shell { program: None }),
        ];
        for profile in &profiles {
            let form = Form::edit(profile);
            assert_eq!(form.editing.as_deref(), Some(profile.name.as_str()));
            assert_eq!(form.profile(&profiles).as_ref(), Ok(profile), "{form:?}");
        }
        // Default ports and speed are shown as empty fields.
        assert_eq!(Form::edit(&profiles[0]).port, "");
        assert_eq!(Form::edit(&profiles[1]).port, "2222");
        assert_eq!(Form::edit(&profiles[0]).keepalive, "");
        assert_eq!(Form::edit(&profiles[1]).keepalive, "10");
        assert_eq!(Form::edit(&profiles[1]).tunnels, "-L localhost:8080:db:5432\n-D [::1]:1080");
        assert_eq!(Form::edit(&profiles[1]).jump, "ops@bastion.test:2222,inner");
        assert_eq!(Form::edit(&profiles[1]).proxy, "socks5://gw.test:1080");
        assert_eq!(Form::edit(&profiles[2]).proxy, "http://[::1]:3128");
    }

    #[test]
    fn new_profile_is_trimmed_and_gets_defaults() {
        let mut form = Form::new("prod");
        form.name = "  web-2 ".into();
        form.group = "/prod//web/ ".into();
        form.host = " web-2.test ".into();
        form.user = "  ".into();
        let profile = form.profile(&[]).unwrap();
        assert_eq!((profile.name.as_str(), profile.group.as_str()), ("web-2", "prod/web"));
        assert_eq!(profile.target, Target::ssh("web-2.test", 22, None));

        form.kind = Kind::Serial;
        form.device = "COM3".into();
        let target = Target::Serial { device: "COM3".into(), baud: 115_200 };
        assert_eq!(form.profile(&[]).unwrap().target, target);
    }

    #[test]
    fn desktops_come_back_as_they_were_saved() {
        let text = "[[profile]]\nname = \"pc\"\nprotocol = \"rdp\"\nhost = \"pc\"\nport = 3390\n\
                    user = \"ada\"\ndomain = \"CORP\"\njump = \"me@gate\"\n\
                    [[profile]]\nname = \"pi\"\nprotocol = \"vnc\"\nhost = \"pi\"\n";
        let file = wharfterm_core::ProfileFile::parse(text).unwrap();
        for profile in &file.profiles {
            assert!(profile.target.is_desktop());
            let mut form = Form::edit(profile);
            assert_eq!(form.profile(&file.profiles).as_ref(), Ok(profile));
            // What was typed for a terminal is not kept with a desktop.
            form.line_ending = LineEnding::Lf;
            form.log = Some(LogFormat::Text);
            assert_eq!(form.profile(&file.profiles).as_ref(), Ok(profile));
            form.jump = "socks5://gate".into();
            assert_eq!(form.checked(&file.profiles).unwrap_err().0, Page::Connection);
        }
    }

    #[test]
    fn mistakes_are_reported() {
        let saved = [ssh("web-1", 22)];
        let mut form = Form::new("");
        let error = |form: &Form| form.profile(&saved).unwrap_err();
        assert!(error(&form).contains("name"));
        form.name = "web-1".into();
        form.host = "web.test".into();
        assert!(error(&form).contains("already"), "a new profile may not take a used name");
        form.editing = Some("web-1".into());
        assert!(form.profile(&saved).is_ok(), "the edited profile keeps its own name");

        for bad in ["0", "65536", "ssh", "-1"] {
            form.port = bad.into();
            assert!(error(&form).contains("port"), "{bad}");
        }
        form.port = String::new();
        form.keepalive = "often".into();
        assert!(error(&form).contains("keep-alive"));
        form.keepalive = "0".into();
        assert!(form.profile(&saved).is_ok(), "0 turns keep-alives off");
        form.tunnels = "\n -D 1080 \n\n-L 8080\n".into();
        assert!(error(&form).contains("-L 8080"), "the bad line is named");
        form.tunnels = "\n -D 1080 \n".into();
        assert!(form.profile(&saved).is_ok(), "blank lines are skipped");
        form.proxy = "socks4://gw".into();
        assert!(error(&form).contains("invalid proxy"));
        form.proxy = " http://gw:3128 ".into();
        assert!(form.profile(&saved).is_ok());
        for bad in ["a,,b", "ssh://b", "a, me@", "b:0"] {
            form.jump = bad.into();
            assert!(error(&form).contains("jump host"), "{bad}");
        }
        for good in [" none ", "NONE", " ops@a:2222 , b "] {
            form.jump = good.into();
            assert!(form.profile(&saved).is_ok(), "{good}");
        }
        form.kind = Kind::Tcp;
        assert!(error(&form).contains("port is empty"), "raw TCP has no default port");
        form.host = " ".into();
        assert!(error(&form).contains("host"));
        form.kind = Kind::Serial;
        assert!(error(&form).contains("device"));
        form.device = "COM1".into();
        form.baud = "fast".into();
        assert!(error(&form).contains("speed"));
    }

    #[test]
    fn apply_replaces_or_appends_and_remove_takes_out() {
        let mut profiles = vec![ssh("a", 22), ssh("b", 22)];
        apply(&mut profiles, Some("a"), ssh("a2", 2222));
        assert_eq!(profiles, [ssh("a2", 2222), ssh("b", 22)], "renamed in place");
        apply(&mut profiles, None, ssh("c", 22));
        apply(&mut profiles, Some("gone"), ssh("d", 22));
        assert_eq!(profiles.len(), 4);
        assert!(remove(&mut profiles, "b"));
        assert!(!remove(&mut profiles, "b"));
        let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["a2", "c", "d"]);
    }
}
