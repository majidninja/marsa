//! Opening an address found in the terminal text with the desktop's
//! handler (browser, mail program, file manager).
//!
//! The address comes from the remote side, so it is handed over as one
//! argument and never through a shell: on Windows `cmd /C start` would run
//! whatever follows an `&` in it, so links (and the copies the SFTP "Edit"
//! opens) go through `rundll32 url.dll,FileProtocolHandler` there instead.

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

/// Endings of files that run, or lead somewhere, when opened (on Windows
/// and macOS the file handler does that; elsewhere refused too, the rule is
/// the same everywhere).
const PROGRAMS: &[&str] = &[
    "exe",
    "com",
    "bat",
    "cmd",
    "msi",
    "msp",
    "msc",
    "ps1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "scr",
    "pif",
    "lnk",
    "cpl",
    "jar",
    "desktop",
    "sh",
    "command",
    "app",
    "url",
    "reg",
    "chm",
    "library-ms",
    "search-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "appref-ms",
    "application",
    "appx",
    "msix",
    "terminal",
    "tool",
    "workflow",
    "action",
    "fileloc",
    "inetloc",
    "webloc",
    "pkg",
    "mpkg",
    "dmg",
    "scpt",
    "applescript",
    "appimage",
    "run",
    "py",
    "pl",
    "rb",
];

/// Whether a file called `name` is one the desktop would run, or follow to
/// somewhere else, when asked to open it.
pub fn is_program(name: &str) -> bool {
    let name = name.trim_end_matches(['.', ' ', '/', '\\']);
    let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase());
    ending.is_some_and(|ending| PROGRAMS.contains(&ending.as_str()))
}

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
    let path = decode(path.split(['?', '#']).next().unwrap_or_default());
    // `file:////server/share` and `file:///\\server\share` are another
    // computer's files after all (and asking for them gives it the login).
    let start = path.trim_start_matches('/');
    if path.starts_with("//") || path.contains('\\') || start.starts_with("\\\\") {
        return Err("the file is not on this computer".to_owned());
    }
    if path.chars().any(char::is_control) {
        return Err("not a file name".to_owned());
    }
    // The last part, also before a `/` at the end, and a macOS program
    // (a folder) anywhere on the way.
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let bundle =
        |part: &&str| part.to_ascii_lowercase().trim_end_matches(['.', ' ']).ends_with(".app");
    let program = parts.clone().find(bundle).or(parts.next_back().filter(|part| is_program(part)));
    if let Some(part) = program {
        return Err(format!("{part} is a program"));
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
            "file:///home/me/three.js/README",
            "file:///tmp/folder/",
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
            "file:///tmp/calc.exe/",
            "file:///Applications/Calculator.app/",
            "file:///Applications/Calculator.app/Contents/Info.plist",
            "file:////attacker/share/x",
            "file://///attacker/share/x",
            "file:///%5C%5Cattacker%5Cshare%5Cx",
            "file:///%2F%2Fattacker/share/x",
            "file:///tmp/a.url",
            "file:///tmp/a.library-ms",
            "file:///tmp/a.settingcontent-ms",
            "file:///tmp/a.inetloc",
            "file:///tmp/a.pkg",
        ] {
            assert!(check(url, "box").is_err(), "{url}");
        }
    }
}
