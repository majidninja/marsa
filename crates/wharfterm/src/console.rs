//! The user's own terminal: raw mode, size, and keyboard input.
//!
//! Platform differences live here. On Unix a raw terminal delivers ready-made
//! byte sequences on stdin; the Windows console delivers key events, which
//! are encoded by [`crate::keys`].

use std::io::{IsTerminal, Read};

use tokio::sync::mpsc;
use wharfterm_core::Input;

/// Size used when there is no terminal to ask.
pub const DEFAULT_SIZE: (u16, u16) = (80, 24);

/// True when both stdin and stdout are a terminal.
pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Current `(cols, rows)` of the terminal, if there is one.
pub fn size() -> Option<(u16, u16)> {
    crossterm::terminal::size().ok().filter(|&(cols, rows)| cols > 0 && rows > 0)
}

/// Raw mode for as long as the value lives.
pub struct RawMode(());

impl RawMode {
    pub fn enable() -> std::io::Result<RawMode> {
        crossterm::terminal::enable_raw_mode()?;
        enable_vt_output();
        Ok(RawMode(()))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// Ask a question on the terminal and return true only for the answer
/// `yes`. Without a person at the terminal the answer is no.
pub fn confirm(question: &str) -> bool {
    if !is_interactive() {
        return false;
    }
    eprint!("{question}");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok() && answer.trim().eq_ignore_ascii_case("yes")
}

/// Ask for a password or passphrase without showing it. `None` when there
/// is nobody to ask or the user gave up (Ctrl+C, Ctrl+D, Esc).
pub fn read_secret(prompt: &str) -> Option<String> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

    if !is_interactive() {
        return None;
    }
    eprint!("{prompt}");
    let raw = RawMode::enable().ok()?;
    let mut secret = String::new();
    let entered = loop {
        match crossterm::event::read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => break true,
                KeyCode::Esc => break false,
                KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    break false;
                }
                KeyCode::Char(c) => secret.push(c),
                KeyCode::Backspace => {
                    secret.pop();
                }
                _ => {}
            },
            Ok(Event::Paste(text)) => secret.push_str(&text),
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    drop(raw);
    eprintln!();
    entered.then_some(secret)
}

/// Make the Windows console interpret escape sequences written to stdout.
#[cfg(windows)]
fn enable_vt_output() {
    // Asking is what switches virtual terminal processing on.
    let _ = crossterm::ansi_support::supports_ansi();
}

#[cfg(not(windows))]
fn enable_vt_output() {}

/// Forward keyboard input to a session from a background thread, until the
/// session is gone or input ends. `raw` says whether [`RawMode`] is active;
/// without it stdin is passed through as plain bytes (pipes, files).
///
/// `escape` is a byte that, typed at the keyboard, closes the session instead
/// of being sent: the way out of a connection that has no `exit`.
pub fn forward_input(input: mpsc::Sender<Input>, raw: bool, escape: Option<u8>) {
    std::thread::spawn(move || {
        if raw {
            forward_keys(&input, escape);
        } else {
            forward_bytes(&input, None);
        }
    });
}

/// Pass typed bytes on. False when forwarding is over: the session is gone,
/// or the escape byte was typed and the session has been told to close.
fn deliver(input: &mpsc::Sender<Input>, data: &[u8], escape: Option<u8>) -> bool {
    let (data, quit) = until_escape(data, escape);
    if !data.is_empty() && input.blocking_send(Input::Data(data.to_vec())).is_err() {
        return false;
    }
    if quit {
        let _ = input.blocking_send(Input::Close);
    }
    !quit
}

/// The part of `data` before the escape byte, and whether it was there.
fn until_escape(data: &[u8], escape: Option<u8>) -> (&[u8], bool) {
    match escape.and_then(|byte| data.iter().position(|&b| b == byte)) {
        Some(at) => (&data[..at], true),
        None => (data, false),
    }
}

fn forward_bytes(input: &mpsc::Sender<Input>, escape: Option<u8>) {
    let mut stdin = std::io::stdin().lock();
    let mut buf = [0u8; 4096];
    loop {
        match stdin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if !deliver(input, &buf[..n], escape) {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let _ = input.blocking_send(Input::Eof);
}

/// A raw Unix terminal already speaks the byte protocol.
#[cfg(not(windows))]
fn forward_keys(input: &mpsc::Sender<Input>, escape: Option<u8>) {
    forward_bytes(input, escape);
}

#[cfg(windows)]
fn forward_keys(input: &mpsc::Sender<Input>, escape: Option<u8>) {
    use crossterm::event::Event;

    loop {
        let data = match crossterm::event::read() {
            Ok(Event::Key(key)) => crate::keys::encode(&key),
            Ok(Event::Paste(text)) => Some(text.into_bytes()),
            Ok(_) => None, // resizes are picked up by polling `size`
            Err(_) => break,
        };
        let Some(data) = data else { continue };
        if !deliver(input, &data, escape) {
            return;
        }
    }
    let _ = input.blocking_send(Input::Eof);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_byte_ends_the_input() {
        assert_eq!(until_escape(b"abc", None), (&b"abc"[..], false));
        assert_eq!(until_escape(b"abc", Some(0x1d)), (&b"abc"[..], false));
        assert_eq!(until_escape(b"ab\x1dc", Some(0x1d)), (&b"ab"[..], true));
        assert_eq!(until_escape(b"\x1d", Some(0x1d)), (&b""[..], true));
        assert_eq!(until_escape(b"ab\x1dc", None), (&b"ab\x1dc"[..], false));
    }
}
