//! Lookup in an OpenSSH client configuration file (`~/.ssh/config`), so that
//! hosts the user has already set up for `ssh` work in Wharfterm unchanged.
//!
//! Understood: `Host` sections with patterns, and inside them `HostName`,
//! `User`, `Port`, `IdentityFile` and `ProxyJump`. As in OpenSSH, the first
//! value found for a setting wins, and `IdentityFile` accumulates. `Include`
//! is followed, and `Match` sections are understood for the criteria `all`,
//! `host`, `originalhost`, `user` and `localuser` (each may be negated with
//! `!`). A `Match` with any other criterion (`exec`, `canonical`, ...) is
//! skipped. Unlike OpenSSH, an `Include` inside a section that does not
//! apply is not read at all.

use std::path::{Path, PathBuf};

use crate::pattern;

/// What the configuration says about one host. Anything `None` or empty was
/// not configured, and the caller's own defaults apply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostConfig {
    /// The real name or address to connect to, if the given one is an alias.
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// Private key files to try, in order.
    pub identity_files: Vec<PathBuf>,
    /// Jump hosts as written (`[user@]host[:port]`, comma separated).
    pub proxy_jump: Option<String>,
}

/// The user's own file: `~/.ssh/config`.
pub fn default_path() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".ssh").join("config"))
}

/// What is being looked up, and what the file's `~` and `Match` need to know.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    /// The host name as the user typed it.
    pub host: &'a str,
    /// The remote user, if the user named one (`user@host`). `Match user`
    /// tests this, else the `User` configured so far, else `local_user`.
    pub user: Option<&'a str>,
    /// The name of the local account, for `Match localuser`.
    pub local_user: Option<&'a str>,
    /// Replaces a leading `~` in paths; relative `Include` paths are looked
    /// up in its `.ssh` directory.
    pub home: Option<&'a Path>,
}

impl<'a> Query<'a> {
    /// A query for `host` that knows nothing else.
    pub fn new(host: &'a str) -> Self {
        Query { host, user: None, local_user: None, home: None }
    }
}

/// Files that include each other are followed this deep, as in OpenSSH.
const MAX_INCLUDE_DEPTH: usize = 16;

/// Settings for `query.host` in the configuration file at `path`.
pub fn lookup_file(path: &Path, query: &Query) -> std::io::Result<HostConfig> {
    Ok(lookup(&std::fs::read_to_string(path)?, query))
}

/// Settings for `query.host` in `text`, the contents of a configuration
/// file. Files named by `Include` are read from disk; one that is missing or
/// unreadable is skipped.
pub fn lookup(text: &str, query: &Query) -> HostConfig {
    let mut config = HostConfig::default();
    apply(text, query, &mut config, 0);
    // `ProxyJump none` exists to switch off a jump host set further down.
    config.proxy_jump = config.proxy_jump.filter(|jump| !jump.eq_ignore_ascii_case("none"));
    config
}

/// The concrete host names of `Host` lines in `text` (not patterns with
/// `*`, `?` or `!`), each once, in the order they first appear. Included
/// files are not read.
pub fn host_aliases(text: &str) -> Vec<String> {
    let mut aliases: Vec<String> = Vec::new();
    for (keyword, args) in text.lines().filter_map(parse_line) {
        if keyword != "host" {
            continue;
        }
        for arg in args {
            let concrete = !arg.contains(['*', '?', '!']);
            if concrete && !aliases.contains(&arg) {
                aliases.push(arg);
            }
        }
    }
    aliases
}

fn apply(text: &str, query: &Query, config: &mut HostConfig, depth: usize) {
    // Settings before the first `Host` line apply to every host.
    let mut active = true;
    for line in text.lines() {
        let (keyword, args) = match parse_line(line) {
            Some(parsed) => parsed,
            None => continue,
        };
        let value = match args.first() {
            Some(value) => value.as_str(),
            None => continue,
        };
        match keyword.as_str() {
            "host" => active = pattern::matches_any(args.iter().map(String::as_str), query.host),
            "match" => active = match_applies(&args, query, config),
            _ if !active => {}
            "include" if depth < MAX_INCLUDE_DEPTH => {
                // An included file has its own sections: they end with it.
                for file in args.iter().flat_map(|arg| include_files(arg, query.home)) {
                    if let Ok(text) = std::fs::read_to_string(&file) {
                        apply(&text, query, config, depth + 1);
                    }
                }
            }
            "hostname" => first_wins(&mut config.host_name, value.replace("%h", query.host)),
            "user" => first_wins(&mut config.user, value.to_string()),
            "port" if config.port.is_none() => config.port = value.parse().ok(),
            "identityfile" => config.identity_files.push(expand_home(value, query.home)),
            "proxyjump" => first_wins(&mut config.proxy_jump, value.to_string()),
            _ => {}
        }
    }
}

/// Does a `Match` line apply? Every criterion must hold. A criterion we
/// cannot evaluate (`exec`, `canonical`, `final`, ...) counts as not met, so
/// such a section is skipped rather than applied to everyone.
fn match_applies(args: &[String], query: &Query, config: &HostConfig) -> bool {
    let mut args = args.iter().map(String::as_str);
    let mut criteria = 0;
    while let Some(word) = args.next() {
        criteria += 1;
        let (negated, name) = match word.strip_prefix('!') {
            Some(name) => (true, name),
            None => (false, word),
        };
        let name = name.to_ascii_lowercase();
        if name == "all" {
            if negated {
                return false;
            }
            continue;
        }
        let patterns = match args.next() {
            Some(list) => list.split(','),
            None => return false,
        };
        // The name to connect to, as far as it is known at this line.
        let host_name = config.host_name.as_deref().unwrap_or(query.host);
        let matched = match name.as_str() {
            "host" => pattern::matches_any(patterns, host_name),
            "originalhost" => pattern::matches_any(patterns, query.host),
            "user" => query
                .user
                .or(config.user.as_deref())
                .or(query.local_user)
                .is_some_and(|user| pattern::matches_any_exact(patterns, user)),
            "localuser" => {
                query.local_user.is_some_and(|user| pattern::matches_any_exact(patterns, user))
            }
            _ => return false,
        };
        if matched == negated {
            return false;
        }
    }
    criteria > 0
}

/// The files an `Include` argument names: `~` is expanded, a relative path
/// is taken inside `~/.ssh`, and `*` / `?` are matched against the disk (in
/// sorted order; hidden files only if the pattern starts with a dot).
fn include_files(arg: &str, home: Option<&Path>) -> Vec<PathBuf> {
    let path = expand_home(arg, home);
    let path = match home {
        _ if path.has_root() => path,
        Some(home) if !arg.starts_with('~') => home.join(".ssh").join(path),
        _ => return Vec::new(),
    };
    let mut found = vec![PathBuf::new()];
    for component in path.components() {
        let name = component.as_os_str();
        let wildcard = match name.to_str() {
            Some(text) if text.contains(['*', '?']) => text,
            _ => {
                found.iter_mut().for_each(|base| base.push(name));
                continue;
            }
        };
        let mut next = Vec::new();
        for base in &found {
            let entries = match std::fs::read_dir(base) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for file_name in entries.flatten().map(|entry| entry.file_name()) {
                let wanted = file_name.to_str().is_some_and(|text| {
                    (wildcard.starts_with('.') || !text.starts_with('.'))
                        && pattern::wildcard_match(wildcard.as_bytes(), text.as_bytes())
                });
                if wanted {
                    next.push(base.join(file_name));
                }
            }
        }
        next.sort();
        found = next;
    }
    found
}

fn first_wins(slot: &mut Option<String>, value: String) {
    if slot.is_none() {
        *slot = Some(value);
    }
}

/// `path` with a leading `~` replaced by `home`.
pub fn expand_home(path: &str, home: Option<&Path>) -> PathBuf {
    match (home, path.strip_prefix('~')) {
        (Some(home), Some("")) => home.to_path_buf(),
        (Some(home), Some(rest)) if rest.starts_with(['/', '\\']) => home.join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

/// Split `Keyword value...` or `Keyword=value...` into a lower-case keyword
/// and its arguments. Blank lines and comments give `None`.
fn parse_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let (keyword, rest) = line.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    Some((keyword.to_ascii_lowercase(), split_args(rest)))
}

/// Split on whitespace, except inside double quotes.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in text.chars() {
        if c == '"' {
            quoted = !quoted;
            started = true;
        } else if c.is_whitespace() && !quoted {
            if started {
                args.push(std::mem::take(&mut current));
            }
            started = false;
        } else {
            current.push(c);
            started = true;
        }
    }
    if started {
        args.push(current);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = r#"
# Global settings come first and apply to everything.
User fallback

Host web db-?
    HostName %h.internal.test
    User deploy
    Port 2222
    IdentityFile ~/.ssh/id_work
    IdentityFile "/keys/with space/id"
    ProxyJump bastion.test

Host=bastion.test
  hostname = 192.0.2.10
  PORT 22022
  User jump

Host *.test !secret.test
    ProxyJump none
    IdentityFile ~/.ssh/id_test

Match exec "test -e /somewhere"
    Port 1

Host *
    User everyone
    Port 2022
    ProxyJump last-resort.test
"#;

    fn lookup_in_config(host: &str) -> HostConfig {
        lookup(CONFIG, &Query { home: Some(Path::new("/home/me")), ..Query::new(host) })
    }

    /// An empty home directory with a `.ssh` inside, for `Include` tests.
    fn temp_home(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("wharfterm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join(".ssh").join("conf.d")).unwrap();
        home
    }

    #[test]
    fn match_sections() {
        let text = "\
Match originalhost gw user root,adm*
    Port 1001
Match host *.corp.test !localuser guest
    IdentityFile /keys/corp
Host gw
    HostName gw.corp.test
    User admin
Match host *.corp.test
    ProxyJump jump.test
Match user admin
    Port 1002
Match !host *.corp.test all
    Port 1003
Match host
    Port 1004
Match final host gw
    Port 1005
";
        let config = lookup(text, &Query { local_user: Some("me"), ..Query::new("gw") });
        // `Match host` sees the name only once `HostName` has set it.
        assert!(config.identity_files.is_empty());
        assert_eq!(config.proxy_jump.as_deref(), Some("jump.test"));
        // `Match user` sees the configured user.
        assert_eq!(config.port, Some(1002));

        // A user given by the caller comes before the configured one.
        let query = Query { user: Some("adm2"), local_user: Some("me"), ..Query::new("gw") };
        assert_eq!(lookup(text, &query).port, Some(1001));
        let query = Query { user: Some("Root"), ..Query::new("gw") };
        assert_eq!(lookup(text, &query).port, None, "user names are case-sensitive");

        // The local user stands in when no remote user is known yet.
        let query = Query { local_user: Some("root"), ..Query::new("gw") };
        assert_eq!(lookup(text, &query).port, Some(1001));
        let query = Query { local_user: Some("me"), ..Query::new("db.corp.test") };
        let config = lookup(text, &query);
        assert_eq!(config.identity_files, [PathBuf::from("/keys/corp")]);
        assert_eq!(config.port, None);
        let query = Query { local_user: Some("guest"), ..Query::new("db.corp.test") };
        assert!(lookup(text, &query).identity_files.is_empty());

        // Negation; a criterion without its argument or an unknown one never matches.
        assert_eq!(lookup(text, &Query::new("elsewhere.test")).port, Some(1003));
    }

    #[test]
    fn include_files_and_wildcards() {
        let home = temp_home("ssh-config-include");
        let ssh = home.join(".ssh");
        let write = |name: &str, text: &str| std::fs::write(ssh.join(name), text).unwrap();
        write("conf.d/20-b.conf", "Host web\n  Port 2002\n  IdentityFile ~/.ssh/b\n");
        write("conf.d/10-a.conf", "Host web\n  Port 2001\nHost other\n  User other\n");
        write("conf.d/.hidden.conf", "User hidden\n");
        write("conf.d/readme.txt", "User readme\n");
        write("only-db", "User dbadmin\nInclude loop\n");
        write("loop", "Include loop\nIdentityFile /keys/loop\n");
        let absolute = home.join("abs.conf");
        std::fs::write(&absolute, "HostName absolute.test\n").unwrap();
        let text = format!(
            "Include conf.d/*.conf missing/*.conf \"{}\"\n\
             Include ~/.ssh/conf.d/no-such-file\n\
             User main\n\
             Host db\n  Include only-db\n\
             Host *\n  Port 22\n",
            absolute.display()
        );
        std::fs::write(ssh.join("config"), &text).unwrap();

        let query = Query { home: Some(&home), ..Query::new("web") };
        let config = lookup_file(&ssh.join("config"), &query).unwrap();
        // Files of a wildcard are read in sorted order; hidden ones are not.
        assert_eq!(config.port, Some(2001));
        assert_eq!(config.identity_files, [ssh.join("b")]);
        assert_eq!(config.host_name.as_deref(), Some("absolute.test"));
        // The `Host other` section of the included file ended with that file.
        assert_eq!(config.user.as_deref(), Some("main"));

        // An `Include` inside a section is read only when the section applies.
        let config = lookup(&text, &Query { home: Some(&home), ..Query::new("db") });
        assert_eq!(config.user.as_deref(), Some("main"));
        assert_eq!(config.port, Some(22));
        // A file that includes itself stops at the depth limit.
        assert_eq!(config.identity_files.len(), MAX_INCLUDE_DEPTH - 1);

        // Without a home directory, relative and `~` includes are skipped.
        let config = lookup(&text, &Query::new("web"));
        assert_eq!(config.port, Some(22));
        assert_eq!(config.host_name.as_deref(), Some("absolute.test"));

        assert!(lookup_file(&ssh.join("no-config"), &query).is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn alias_with_all_settings() {
        let config = lookup_in_config("web");
        assert_eq!(config.host_name.as_deref(), Some("web.internal.test"));
        // Set before any `Host` line, so it wins over the section's `User`.
        assert_eq!(config.user.as_deref(), Some("fallback"));
        assert_eq!(config.port, Some(2222));
        let expected = [Path::new("/home/me").join(".ssh/id_work"), "/keys/with space/id".into()];
        assert_eq!(config.identity_files, expected);
        assert_eq!(config.proxy_jump.as_deref(), Some("bastion.test"));

        assert_eq!(lookup_in_config("db-3").host_name.as_deref(), Some("db-3.internal.test"));
        assert_eq!(lookup_in_config("db-30").host_name, None);
    }

    #[test]
    fn equals_signs_keyword_case_and_several_sections() {
        let config = lookup_in_config("Bastion.test");
        assert_eq!(config.host_name.as_deref(), Some("192.0.2.10"));
        assert_eq!(config.port, Some(22022));
        // Also covered by `*.test`: its `ProxyJump none` beats the one under `Host *`.
        assert_eq!(config.proxy_jump, None);
        assert_eq!(config.identity_files, [Path::new("/home/me").join(".ssh/id_test")]);
    }

    #[test]
    fn negated_patterns_and_match_sections() {
        let config = lookup_in_config("secret.test");
        assert!(config.identity_files.is_empty());
        assert_eq!(config.proxy_jump.as_deref(), Some("last-resort.test"));
        assert_eq!(config.port, Some(2022));
        // An unsupported `Match` section is skipped, not applied to everyone.
        assert_eq!(lookup_in_config("other.test").port, Some(2022));
    }

    #[test]
    fn nothing_configured() {
        assert_eq!(lookup("", &Query::new("web")), HostConfig::default());
        let text = "Host web\n  Port not-a-number\n  User\n  IdentityFile ~/key\n";
        let config = lookup(text, &Query::new("web"));
        assert_eq!(config.port, None);
        assert_eq!(config.user, None);
        assert_eq!(config.identity_files, [PathBuf::from("~/key")], "no home: left as written");
        let config = lookup("Match all\n  User everyone\n", &Query::new("web"));
        assert_eq!(config.user.as_deref(), Some("everyone"));
    }
}
