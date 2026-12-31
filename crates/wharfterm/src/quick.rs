//! The quick connect bar: one line such as `ssh me@web:2222`,
//! `telnet switch.lan`, `tcp 192.0.2.1:7`, `serial COM3 9600` or `shell`,
//! turned into a connection target.

use wharfterm_core::Target;
use wharfterm_core::transport::{rdp, vnc};

use crate::ssh;

/// What the bar understands, for its hint and for errors.
pub const HELP: &str = "ssh [-i keyfile] [user@]host[:port], mosh [user@]host[:port], telnet host[:port], tcp host:port, \
                        serial device [baud], vnc host[:port], rdp [user@]host[:port], shell [program]";

/// The target `text` describes, or what is wrong with it.
pub fn parse(text: &str) -> Result<Target, String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let host_port = |text: &str| -> Result<(String, Option<u16>), String> {
        let target = ssh::parse_target(text)?;
        match target.user {
            Some(_) => Err(format!("a user name makes no sense here: {text}")),
            None => Ok((target.host, target.port)),
        }
    };
    let target = match words.as_slice() {
        ["ssh", target] => {
            let target = ssh::parse_target(target)?;
            let port = target.port.unwrap_or(22);
            Target::ssh(target.host, port, target.user)
        }
        ["ssh", "-i", key, target] | ["ssh", target, "-i", key] => {
            let target = ssh::parse_target(target)?;
            let port = target.port.unwrap_or(22);
            let mut ssh = Target::ssh(target.host, port, target.user);
            if let Target::Ssh { key: slot, .. } = &mut ssh {
                *slot = Some((*key).to_owned());
            }
            ssh
        }
        ["mosh", target] => {
            let mut ssh = parse(&format!("ssh {target}"))?;
            if let Target::Ssh { mosh, .. } = &mut ssh {
                *mosh = true;
            }
            ssh
        }
        ["telnet", target] => {
            let (host, port) = host_port(target)?;
            Target::Telnet { host, port: port.unwrap_or(23), proxy: None }
        }
        ["tcp", target] => match host_port(target)? {
            (host, Some(port)) => Target::Tcp { host, port, proxy: None },
            (_, None) => return Err("raw TCP needs a port: tcp host:port".into()),
        },
        ["vnc", target] => {
            let (host, port) = host_port(target)?;
            Target::Vnc { host, port: port.unwrap_or(vnc::PORT), jump: None, proxy: None }
        }
        ["rdp", target] => {
            let target = ssh::parse_target(target)?;
            // Windows writes a domain in front: `CORP\ada`.
            let (domain, user) = match target.user {
                Some(user) => match user.split_once('\\') {
                    Some((domain, user)) => (Some(domain.to_owned()), Some(user.to_owned())),
                    None => (None, Some(user)),
                },
                None => (None, None),
            };
            let port = target.port.unwrap_or(rdp::PORT);
            Target::Rdp { host: target.host, port, user, domain, jump: None, proxy: None }
        }
        ["serial", device] => Target::Serial { device: device.to_string(), baud: 115_200 },
        ["serial", device, baud] => match baud.parse() {
            Ok(baud) if baud > 0 => Target::Serial { device: device.to_string(), baud },
            _ => return Err(format!("invalid baud rate: {baud}")),
        },
        ["shell"] => Target::Shell { program: None },
        ["shell", program] => Target::Shell { program: Some(program.to_string()) },
        _ => return Err(format!("Not understood. Try: {HELP}")),
    };
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_understood() {
        assert_eq!(parse("ssh me@web:2222"), Ok(Target::ssh("web", 2222, Some("me".into()))));
        assert_eq!(parse("  ssh   [::1] "), Ok(Target::ssh("::1", 22, None)));
        let keyed = parse("ssh -i ~/.ssh/work me@web").unwrap();
        assert!(matches!(&keyed, Target::Ssh { key: Some(key), .. } if key == "~/.ssh/work"));
        assert_eq!(parse("ssh me@web -i ~/.ssh/work"), Ok(keyed));
        let mosh = parse("mosh me@web:2222").unwrap();
        assert!(matches!(&mosh, Target::Ssh { mosh: true, port: 2222, .. }));
        let telnet = Target::Telnet { host: "sw".into(), port: 23, proxy: None };
        assert_eq!(parse("telnet sw"), Ok(telnet));
        let tcp = Target::Tcp { host: "192.0.2.1".into(), port: 7, proxy: None };
        assert_eq!(parse("tcp 192.0.2.1:7"), Ok(tcp));
        let serial = Target::Serial { device: "COM3".into(), baud: 9600 };
        assert_eq!(parse("serial COM3 9600"), Ok(serial));
        let serial = Target::Serial { device: "/dev/ttyUSB0".into(), baud: 115_200 };
        assert_eq!(parse("serial /dev/ttyUSB0"), Ok(serial));
        let vnc = |port| Target::Vnc { host: "pi".into(), port, jump: None, proxy: None };
        assert_eq!((parse("vnc pi"), parse("vnc pi:5901")), (Ok(vnc(5900)), Ok(vnc(5901))));
        let rdp = parse(r"rdp CORP\ada@pc").unwrap();
        let Target::Rdp { port: 3389, user: Some(user), domain: Some(domain), .. } = &rdp else {
            panic!("{rdp:?}")
        };
        assert_eq!((user.as_str(), domain.as_str()), ("ada", "CORP"));
        assert!(matches!(parse("rdp pc"), Ok(Target::Rdp { user: None, domain: None, .. })));
        assert_eq!(parse("shell"), Ok(Target::Shell { program: None }));
        assert_eq!(parse("shell bash"), Ok(Target::Shell { program: Some("bash".into()) }));
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(parse("").unwrap_err().contains("ssh [-i keyfile] [user@]host"));
        assert!(parse("ftp host").unwrap_err().contains("Not understood"));
        assert!(parse("tcp host").unwrap_err().contains("needs a port"));
        assert!(parse("telnet me@sw").unwrap_err().contains("user name"));
        assert!(parse("serial COM3 fast").unwrap_err().contains("baud"));
        assert!(parse("ssh web:0").unwrap_err().contains("port"));
    }
}
