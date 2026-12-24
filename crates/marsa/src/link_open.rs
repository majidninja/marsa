//! Opening an address found in the terminal text with the desktop's
//! handler (browser, mail program, file manager).
//!
//! The address comes from the remote side, so it is handed over as one
//! argument and never through a shell: on Windows `cmd /C start` (the SFTP
//! "Edit" opener) would run whatever follows an `&` in it, so links go
//! through `rundll32 url.dll,FileProtocolHandler` there instead.

use std::process::Command;

/// Start the desktop's handler for `url` without waiting for it; a
/// thread reaps it so no zombie is left. Errors are returned as text for
/// the status line.
pub fn open(url: &str) -> Result<(), String> {
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    check(url, &host).map_err(|why| format!("not opened: {why}"))?;
    let mut child = command(url).spawn().map_err(|e| format!("cannot open {url}: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Schemes opened; anything else a program links to is refused.
const SCHEMES: &[&str] = &["http", "https", "ftp", "file", "mailto"];

/// Endings of files that run when opened (on Windows the file handler runs
/// them; elsewhere refused too, the rule is the same everywhere).
const PROGRAMS: &[&str] = &[
    "exe", "com", "bat", "cmd", "msi", "msc", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh",
    "hta", "scr", "pif", "lnk", "cpl", "jar", "desktop", "sh", "command", "app",
];

/// Whether `url` may be opened on this computer, named `host`: one of
/// `SCHEMES`, and for `file:` a file of this computer that is not a
/// program. Programs in the terminal choose hyperlink addresses freely.
fn check(url: &str, host: &str) -> Result<(), String> {
    let (scheme, rest) = url.split_once(':').ok_or("no scheme")?;
    let scheme = scheme.to_ascii_lowercase();
    if !SCHEMES.contains(&scheme.as_str()) {
        return Err(format!("{scheme}: links are not opened"));
    }
    if scheme != "file" {
        return Ok(());
    }
    let rest = rest.strip_prefix("//").ok_or("not a file:// address")?;
    let (name, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let local = ["", "localhost", host].iter().any(|h| h.eq_ignore_ascii_case(name));
    if !local {
        return Err(format!("the file is on {name}, not on this computer"));
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let file = decode(path.rsplit('/').next().unwrap_or_default());
    let file = file.trim_end_matches(['.', ' ']);
    let ending = file.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase());
    if ending.is_some_and(|ending| PROGRAMS.contains(&ending.as_str())) {
        return Err(format!("{file} is a program"));
    }
    Ok(())
}

/// `text` with `%XX` escapes decoded (invalid UTF-8 replaced).
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) if bytes[i] == b'%' => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(target_os = "macos")]
fn command(url: &str) -> Command {
    let mut command = Command::new("open");
    command.arg(url);
    command
}

#[cfg(windows)]
fn command(url: &str) -> Command {
    let mut command = Command::new("rundll32");
    command.args(["url.dll,FileProtocolHandler", url]);
    command
}

#[cfg(not(any(target_os = "macos", windows)))]
fn command(url: &str) -> Command {
    let mut command = Command::new("xdg-open");
    command.arg(url);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_one_argument_and_no_shell_runs() {
        let url = "http://a.example/?x=1&calc y";
        let command = command(url);
        let program = command.get_program().to_string_lossy().into_owned();
        let args: Vec<String> =
            command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert!(!["cmd", "sh", "bash"].contains(&program.as_str()), "{program}");
        assert_eq!(args.last().map(String::as_str), Some(url));
    }

    #[test]
    fn only_known_schemes_and_local_files_that_are_not_programs() {
        for url in [
            "https://a.example/x.exe",
            "HTTP://a",
            "ftp://a/b",
            "mailto:me@example.org",
            "file:///etc/hosts",
            "file://localhost/tmp/notes.txt",
            "file://box/home/me/README",
            "file://BOX/tmp/a.tar.gz",
        ] {
            assert_eq!(check(url, "box"), Ok(()), "{url}");
        }
        for url in [
            "javascript:alert(1)",
            "ssh://a",
            "smb://server/share",
            "no-scheme",
            "file:relative",
            "file://other/tmp/notes.txt",
            "file:///C:/Windows/System32/calc.exe",
            "file:///tmp/run.BAT",
            "file:///usr/share/applications/x.desktop",
            "file:///tmp/calc%2Eexe",
            "file:///tmp/calc.exe#top",
            "file:///tmp/calc.exe.",
        ] {
            assert!(check(url, "box").is_err(), "{url}");
        }
    }
}
