//! Key events to terminal byte sequences (xterm conventions).
//!
//! Needed where key events arrive instead of bytes: the Windows console
//! (`encode`, from crossterm events) and the window (`window::encode_key`,
//! from egui events). On a Unix console the terminal already sends these
//! sequences and `wharfterm` passes them through untouched.

#[cfg(any(windows, test))]
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Modifier bits as xterm counts them.
pub const SHIFT: u8 = 1;
pub const ALT: u8 = 2;
pub const CTRL: u8 = 4;

/// Bytes a terminal sends for `key`, or `None` for keys with no encoding
/// (key releases, lone modifiers, media keys).
#[cfg(any(windows, test))]
pub fn encode(key: &KeyEvent) -> Option<Vec<u8>> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let crossterm_mods = key.modifiers;
    let ctrl = crossterm_mods.contains(KeyModifiers::CONTROL);
    let alt = crossterm_mods.contains(KeyModifiers::ALT);
    let shift = crossterm_mods.contains(KeyModifiers::SHIFT);
    let mods = (u8::from(shift) * SHIFT) | (u8::from(alt) * ALT) | (u8::from(ctrl) * CTRL);

    let mut out = match key.code {
        KeyCode::Char(c) => {
            // AltGr arrives as Ctrl+Alt with the final character already
            // composed, so only plain Ctrl turns a character into a control code.
            match control_code(c) {
                Some(code) if ctrl && !alt => return Some(vec![code]),
                _ => c.to_string().into_bytes(),
            }
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => return Some(b"\x1b[Z".to_vec()),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => return Some(cursor(b'A', mods, false)),
        KeyCode::Down => return Some(cursor(b'B', mods, false)),
        KeyCode::Right => return Some(cursor(b'C', mods, false)),
        KeyCode::Left => return Some(cursor(b'D', mods, false)),
        KeyCode::Home => return Some(cursor(b'H', mods, false)),
        KeyCode::End => return Some(cursor(b'F', mods, false)),
        KeyCode::Insert => return Some(tilde(2, mods)),
        KeyCode::Delete => return Some(tilde(3, mods)),
        KeyCode::PageUp => return Some(tilde(5, mods)),
        KeyCode::PageDown => return Some(tilde(6, mods)),
        KeyCode::F(n) => return function_key(n, mods),
        _ => return None,
    };
    // Alt sends the key prefixed with ESC. Ctrl+Alt+char is left alone (AltGr).
    if alt && !ctrl {
        out.insert(0, 0x1b);
    }
    Some(out)
}

/// The C0 control code produced by Ctrl plus `c`, if there is one.
pub fn control_code(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        ' ' | '@' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '/' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// xterm modifier parameter: 1 + the modifier bits. `None` when no modifier
/// is held, in which case the short form of the sequence is used.
fn modifier_param(mods: u8) -> Option<u8> {
    (mods != 0).then_some(mods + 1)
}

/// `ESC [ X`, or `ESC O X` in application cursor mode, or `ESC [ 1 ; m X`
/// with modifiers (in either mode).
pub fn cursor(letter: u8, mods: u8, application: bool) -> Vec<u8> {
    match modifier_param(mods) {
        None if application => vec![0x1b, b'O', letter],
        None => vec![0x1b, b'[', letter],
        Some(m) => format!("\x1b[1;{m}{}", letter as char).into_bytes(),
    }
}

/// `ESC [ n ~` or `ESC [ n ; m ~`.
pub fn tilde(number: u8, mods: u8) -> Vec<u8> {
    match modifier_param(mods) {
        None => format!("\x1b[{number}~").into_bytes(),
        Some(m) => format!("\x1b[{number};{m}~").into_bytes(),
    }
}

/// F1-F12.
pub fn function_key(n: u8, mods: u8) -> Option<Vec<u8>> {
    match n {
        // F1-F4 are SS3 sequences without modifiers, CSI 1;m with them.
        1..=4 => {
            let letter = b'P' + (n - 1);
            Some(match modifier_param(mods) {
                None => vec![0x1b, b'O', letter],
                Some(_) => cursor(letter, mods, false),
            })
        }
        5..=12 => {
            const NUMBERS: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
            Some(tilde(NUMBERS[usize::from(n - 5)], mods))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(code: KeyCode, mods: KeyModifiers) -> Option<Vec<u8>> {
        encode(&KeyEvent::new(code, mods))
    }

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const CTRL: KeyModifiers = KeyModifiers::CONTROL;
    const ALT: KeyModifiers = KeyModifiers::ALT;
    const SHIFT: KeyModifiers = KeyModifiers::SHIFT;

    #[test]
    fn printable_characters_are_utf8() {
        assert_eq!(enc(KeyCode::Char('a'), NONE), Some(b"a".to_vec()));
        assert_eq!(enc(KeyCode::Char('A'), SHIFT), Some(b"A".to_vec()));
        assert_eq!(enc(KeyCode::Char('é'), NONE), Some("é".as_bytes().to_vec()));
    }

    #[test]
    fn control_and_alt_combinations() {
        assert_eq!(enc(KeyCode::Char('c'), CTRL), Some(vec![0x03]));
        assert_eq!(enc(KeyCode::Char('D'), CTRL | SHIFT), Some(vec![0x04]));
        assert_eq!(enc(KeyCode::Char(' '), CTRL), Some(vec![0x00]));
        assert_eq!(enc(KeyCode::Char('['), CTRL), Some(vec![0x1b]));
        assert_eq!(enc(KeyCode::Char('x'), ALT), Some(b"\x1bx".to_vec()));
        // AltGr on Windows: Ctrl+Alt with the composed character.
        assert_eq!(enc(KeyCode::Char('@'), CTRL | ALT), Some(b"@".to_vec()));
    }

    #[test]
    fn editing_keys() {
        assert_eq!(enc(KeyCode::Enter, NONE), Some(b"\r".to_vec()));
        assert_eq!(enc(KeyCode::Tab, NONE), Some(b"\t".to_vec()));
        assert_eq!(enc(KeyCode::BackTab, SHIFT), Some(b"\x1b[Z".to_vec()));
        assert_eq!(enc(KeyCode::Backspace, NONE), Some(vec![0x7f]));
        assert_eq!(enc(KeyCode::Backspace, ALT), Some(vec![0x1b, 0x7f]));
        assert_eq!(enc(KeyCode::Esc, NONE), Some(vec![0x1b]));
        assert_eq!(enc(KeyCode::Delete, NONE), Some(b"\x1b[3~".to_vec()));
        assert_eq!(enc(KeyCode::PageUp, SHIFT), Some(b"\x1b[5;2~".to_vec()));
    }

    #[test]
    fn cursor_and_function_keys() {
        assert_eq!(enc(KeyCode::Up, NONE), Some(b"\x1b[A".to_vec()));
        assert_eq!(enc(KeyCode::Left, CTRL), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(enc(KeyCode::Home, NONE), Some(b"\x1b[H".to_vec()));
        assert_eq!(enc(KeyCode::End, SHIFT | ALT), Some(b"\x1b[1;4F".to_vec()));
        assert_eq!(enc(KeyCode::F(1), NONE), Some(b"\x1bOP".to_vec()));
        assert_eq!(enc(KeyCode::F(4), SHIFT), Some(b"\x1b[1;2S".to_vec()));
        assert_eq!(enc(KeyCode::F(5), NONE), Some(b"\x1b[15~".to_vec()));
        assert_eq!(enc(KeyCode::F(12), CTRL), Some(b"\x1b[24;5~".to_vec()));
        assert_eq!(enc(KeyCode::F(13), NONE), None);
    }

    #[test]
    fn releases_and_unknown_keys_send_nothing() {
        let release = KeyEvent::new_with_kind(KeyCode::Char('a'), NONE, KeyEventKind::Release);
        assert_eq!(encode(&release), None);
        assert_eq!(enc(KeyCode::CapsLock, NONE), None);
    }
}
