//! Servers reached by typing `ssh` inside a session: opening SFTP there
//! too, the way the typed command went.
//!
//! [`Via`] is a server with the way to it: a connection of Wharfterm's and, on
//! top of it, `ssh` commands run on the servers in between (which use the
//! keys and the `~/.ssh/config` found there).

use std::sync::Arc;
use std::time::Duration;

use russh::ChannelMsg;
use russh::keys::PublicKey;
use tokio::io::AsyncReadExt;

use super::{Boxed, Connection, shell_quote, ssh_error};
use crate::sftp::Sftp;
use crate::{Error, Result};

/// How long a question to a server on the way may take.
const PATIENCE: Duration = Duration::from_secs(15);

/// The longest answer read from one, in bytes.
const MAX_ANSWER: u64 = 256 * 1024;

/// An `ssh` command that opens a shell, as typed, less its user: who logged
/// in is seen better from the shell prompt that followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCommand {
    /// The options that matter for getting there (`-i key`, `-J host`, ...),
    /// each value as a word of its own.
    options: Vec<String>,
    /// The host as typed: a name, an address or a `Host` of the config.
    pub host: String,
    pub port: Option<u16>,
}

impl SshCommand {
    /// Read `command`. `None` when it is not a plain `ssh` to a host: also
    /// when quotes or variables would need a shell to make sense of.
    pub fn parse(command: &str) -> Option<SshCommand> {
        // Options of ssh that take a value, and those worth keeping.
        const VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";
        const KEPT: &str = "bcFiJmo";
        let mut words = command.split_whitespace();
        let mut name = words.next()?;
        while name == "exec" || is_assignment(name) {
            name = words.next()?;
        }
        if name != "ssh" && !name.ends_with("/ssh") {
            return None;
        }
        let mut options = Vec::new();
        let mut port = None;
        loop {
            let word = words.next()?;
            if !is_plain(word) {
                return None;
            }
            let Some(flags) = word.strip_prefix('-') else {
                let (host, given) = destination(word)?;
                return Some(SshCommand { options, host, port: port.or(given) });
            };
            // Flags may be grouped (`-Ap 2222`): the first one that takes a
            // value takes the rest of the word, or else the next word.
            let Some(at) = flags.find(|c| VALUED.contains(c)) else {
                for flag in flags.chars().filter(|flag| "46".contains(*flag)) {
                    options.push(format!("-{flag}"));
                }
                continue;
            };
            let flag = flags[at..].chars().next()?;
            let value = match &flags[at + 1..] {
                "" => words.next()?,
                attached => attached,
            };
            if !is_plain(value) {
                return None;
            }
            match flag {
                'p' => port = Some(value.parse().ok()?),
                // Not a shell but a forward or a control command.
                'W' | 'O' | 'Q' => return None,
                'o' if !carries_over(value) => {}
                _ if KEPT.contains(flag) => {
                    options.extend([format!("-{flag}"), value.to_owned()]);
                }
                _ => {}
            }
        }
    }

    /// The command line for the same way in as `user`, asking nobody
    /// anything: `ssh ... EXTRA user's-host REST`.
    fn line(&self, user: &str, extra: &[&str], rest: Option<&str>) -> String {
        // The first value given for an option counts, so ours come first.
        let ours = ["BatchMode=yes", "ClearAllForwardings=yes", "ConnectTimeout=10"];
        let mut words = vec!["ssh".to_owned()];
        words.extend(ours.iter().flat_map(|option| ["-o".to_owned(), (*option).to_owned()]));
        words.extend(["-l".to_owned(), user.to_owned()]);
        words.extend(self.port.iter().flat_map(|port| ["-p".to_owned(), port.to_string()]));
        words.extend(self.options.iter().cloned());
        words.extend(extra.iter().map(|word| (*word).to_owned()));
        words.push(self.host.clone());
        let mut line: Vec<String> = words.iter().map(|word| quoted(word)).collect();
        line.extend(rest.map(quoted));
        line.join(" ")
    }
}

/// `NAME=value` before a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Whether a shell takes `word` as it stands.
fn is_plain(word: &str) -> bool {
    !word.contains(|c: char| c.is_control() || "'\"\\$`;|&<>(){}*?!#".contains(c))
}

/// Whether a typed `-o` option is for getting there, not for what happens
/// once there.
fn carries_over(option: &str) -> bool {
    const LEFT: [&str; 5] =
        ["remotecommand", "localcommand", "permitlocalcommand", "requesttty", "sessiontype"];
    let name = option.split('=').next().unwrap_or(option).to_ascii_lowercase();
    !LEFT.contains(&name.as_str())
}

/// The host and port of `[user@]host` or `ssh://[user@]host[:port]`.
fn destination(word: &str) -> Option<(String, Option<u16>)> {
    let (word, address) = match word.strip_prefix("ssh://") {
        Some(rest) => (rest.trim_end_matches('/'), true),
        None => (word, false),
    };
    let host = word.rsplit_once('@').map_or(word, |(_, host)| host);
    let (host, port) = match host.rsplit_once(':') {
        Some((host, port)) if address && !port.ends_with(']') => (host, Some(port.parse().ok()?)),
        _ => (host, None),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    (!host.is_empty() && !host.starts_with('-')).then(|| (host.to_owned(), port))
}

/// `word` for a shell, quoted only when it must be: so that plain commands
/// also work where the shell is not a POSIX one.
fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_=./:@%+,[]".contains(c);
    if !word.is_empty() && word.chars().all(plain) { word.to_owned() } else { shell_quote(word) }
}

/// Where an [`SshCommand`] leads, by the configuration of the server it was
/// typed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub host: String,
    pub port: u16,
    /// It goes through a jump host or proxy command of that configuration.
    pub proxied: bool,
}

impl Place {
    /// Read the answer of `ssh -G`.
    fn parse(answer: &str) -> Option<Place> {
        let value = |name: &str| {
            let mut lines = answer.lines().filter_map(|line| line.split_once(' '));
            lines.find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim())
        };
        let proxied = |name| value(name).is_some_and(|value| !value.eq_ignore_ascii_case("none"));
        // The server's own word: only what names one server is believed.
        let host = value("hostname").filter(|host| crate::known_hosts::is_host(host))?;
        Some(Place {
            host: host.to_owned(),
            port: value("port")?.parse().ok()?,
            proxied: proxied("proxyjump") || proxied("proxycommand"),
        })
    }
}

/// A server and the way to it.
#[derive(Clone)]
pub struct Via {
    connection: Arc<Connection>,
    /// The `ssh` commands from the connection's server on, with their users.
    hops: Vec<(SshCommand, String)>,
}

impl Via {
    /// The server `connection` is logged in to.
    pub fn new(connection: Arc<Connection>) -> Via {
        Via { connection, hops: Vec::new() }
    }

    /// The server `command` leads to from this one, logged in as `user`
    /// with the keys found on this one.
    pub fn next(&self, command: SshCommand, user: impl Into<String>) -> Via {
        let mut via = self.clone();
        via.hops.push((command, user.into()));
        via
    }

    /// `command` as the connection's server must be given it to run it
    /// `depth` hops further.
    fn wrapped(&self, depth: usize, command: String) -> String {
        let way = self.hops[..depth].iter().rev();
        way.fold(command, |command, (hop, user)| hop.line(user, &[], Some(&command)))
    }

    /// Start `command` on the server `depth` hops from the connection's.
    async fn start(&self, depth: usize, command: String) -> Result<Stream> {
        let opening = self.connection.handle.channel_open_session();
        let mut channel = opening.await.map_err(ssh_error)?;
        channel.exec(true, self.wrapped(depth, command)).await.map_err(ssh_error)?;
        // Not every server runs commands: a refusal comes at once.
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => return Ok(channel.into_stream()),
                Some(ChannelMsg::Failure | ChannelMsg::Close) | None => {
                    return Err(Error::Ssh("the server does not run commands".into()));
                }
                Some(_) => {}
            }
        }
    }

    /// What `command` prints on this server.
    async fn answer(&self, command: String) -> Result<String> {
        let reading = async {
            let mut stream = self.start(self.hops.len(), command).await?.take(MAX_ANSWER);
            let mut answer = Vec::new();
            stream.read_to_end(&mut answer).await?;
            Ok(String::from_utf8_lossy(&answer).into_owned())
        };
        let late = |_| Error::Timeout("a command on the server".into());
        tokio::time::timeout(PATIENCE, reading).await.map_err(late)?
    }

    /// SFTP on this server.
    pub async fn sftp(&self) -> Result<Sftp> {
        let Some((last, user)) = self.hops.last() else { return self.connection.sftp().await };
        let opening = async {
            let subsystem = last.line(user, &["-s"], Some("sftp"));
            let stream = self.start(self.hops.len() - 1, subsystem).await?;
            let sftp = Sftp::over(stream).await?;
            Ok(sftp.keeping(Box::new(self.connection.clone())))
        };
        let late = |_| Error::Timeout(last.host.clone());
        tokio::time::timeout(PATIENCE, opening).await.map_err(late)?
    }

    /// Where `command` leads from this server; as typed when its `ssh`
    /// cannot say (`-G` came with OpenSSH 6.8).
    pub async fn place(&self, command: &SshCommand, user: &str) -> Place {
        let asked = self.answer(command.line(user, &["-G"], None)).await;
        asked.ok().and_then(|answer| Place::parse(&answer)).unwrap_or_else(|| Place {
            host: command.host.clone(),
            port: command.port.unwrap_or(22),
            proxied: command.options.iter().any(|option| option == "-J"),
        })
    }

    /// The host keys the user of this server already accepted for `place`
    /// (its `~/.ssh/known_hosts`).
    pub async fn accepted_keys(&self, place: &Place) -> Vec<PublicKey> {
        let name = match place.port {
            22 => place.host.clone(),
            port => format!("[{}]:{port}", place.host),
        };
        let command = format!("ssh-keygen -F {}", quoted(&name));
        let answer = self.answer(command).await.unwrap_or_default();
        answer.lines().filter_map(accepted_key).collect()
    }

    /// A byte stream to `host`:`port` as seen from this server.
    pub(super) fn carry<'a>(&'a self, host: &'a str, port: u16) -> Boxed<'a, Result<Stream>> {
        Box::pin(async move {
            let Some((last, user)) = self.hops.last() else {
                let opening = self.connection.handle.channel_open_direct_tcpip(
                    host,
                    port.into(),
                    "127.0.0.1",
                    0,
                );
                return Ok(opening.await.map_err(ssh_error)?.into_stream());
            };
            let to = super::socket_text(host, port);
            self.start(self.hops.len() - 1, last.line(user, &["-W", &to], None)).await
        })
    }
}

/// A channel's bytes.
type Stream = russh::ChannelStream<russh::client::Msg>;

/// The key in a `known_hosts` line, unless it is marked (`@revoked`,
/// `@cert-authority`) or a comment.
fn accepted_key(line: &str) -> Option<PublicKey> {
    if line.starts_with(['#', '@']) {
        return None;
    }
    let (_, key) = line.trim().split_once(' ')?;
    PublicKey::from_openssh(key.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(command: &str) -> Option<(String, Option<u16>, String)> {
        let command = SshCommand::parse(command)?;
        Some((command.host, command.port, command.options.join(" ")))
    }

    #[test]
    fn typed_commands_are_read() {
        let is = |host: &str, port, options: &str| Some((host.into(), port, options.into()));
        assert_eq!(parse("ssh db1"), is("db1", None, ""));
        assert_eq!(parse("ssh ada@10.0.0.5 -v"), is("10.0.0.5", None, ""));
        assert_eq!(parse("/usr/bin/ssh -Ap 2222 ada@db1"), is("db1", Some(2222), ""));
        assert_eq!(parse("ssh -p2222 -l ada db1 sudo -i"), is("db1", Some(2222), ""));
        assert_eq!(parse("TERM=xterm ssh db1"), is("db1", None, ""));
        assert_eq!(parse("ssh ssh://ada@db1:2200"), is("db1", Some(2200), ""));
        let options = "-i ~/.ssh/ops -J bastion -4 -o Compression=yes";
        assert_eq!(parse(&format!("ssh {options} db1")), is("db1", None, options));
        // Forwards and what runs there do not carry over.
        let forwards = "ssh -L 80:x:80 -D 1080 -o RemoteCommand=top -o RequestTTY=yes db1";
        assert_eq!(parse(forwards), is("db1", None, ""));
    }

    #[test]
    fn other_commands_are_not() {
        let commands = ["", "ssh", "ssh -V", "scp a b:", "sudo ssh db1", "ssh $HOST", "ls ssh"];
        for command in commands {
            assert_eq!(parse(command), None, "{command}");
        }
        assert_eq!(parse("ssh db1;reboot"), None);
        assert_eq!(parse("ssh -i 'my key' db1"), None);
        assert_eq!(parse("ssh -W x:22 db1"), None);
        assert_eq!(parse("ssh -p many db1"), None);
    }

    #[test]
    fn lines_ask_nothing_and_are_quoted() {
        let command = SshCommand::parse("ssh -p 2222 -i ~/.ssh/ops db1").unwrap();
        let ours = "ssh -o BatchMode=yes -o ClearAllForwardings=yes -o ConnectTimeout=10";
        assert_eq!(
            command.line("ada", &["-s"], Some("sftp")),
            format!("{ours} -l ada -p 2222 -i '~/.ssh/ops' -s db1 sftp")
        );
        assert_eq!(quoted("it's; rm"), r"'it'\''s; rm'");
    }

    #[test]
    fn answers_are_read() {
        let answer = "user ada\nhostname 10.0.0.5\nport 2222\nproxycommand none\n";
        let place = Place { host: "10.0.0.5".into(), port: 2222, proxied: false };
        assert_eq!(Place::parse(answer), Some(place));
        let jumping = "hostname db1\nport 22\nproxyjump bastion\n";
        assert!(Place::parse(jumping).unwrap().proxied);
        assert_eq!(Place::parse("unknown option -- G\n"), None);
        // Not the name of one server: not believed.
        assert_eq!(Place::parse("hostname bank.example,*\nport 22\n"), None);
        assert_eq!(Place::parse("hostname a b\nport 22\n"), None);

        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
        assert!(accepted_key(&format!("|1|salt=|hash= {key}")).is_some());
        assert!(accepted_key(&format!("db1 {key} a comment")).is_some());
        assert!(accepted_key(&format!("@revoked db1 {key}")).is_none());
        assert!(accepted_key("# Host db1 found: line 3").is_none());
    }
}
