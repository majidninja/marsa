//! Mouse events to terminal reports (xterm conventions), and what the wheel
//! does when the program does not want the mouse.
//!
//! Toolkit-neutral: the window turns its pointer events into `Action`s and
//! cell positions (0-based column and row) before calling this.

use wharfterm_term::{Modes, MouseEncoding, MouseMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Press(Button),
    Release(Button),
    /// The pointer entered another cell, with the button held (if any).
    Motion(Option<Button>),
    WheelUp,
    WheelDown,
}

/// Modifiers held during a mouse event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// The report for `action` at `(col, row)`, or `None` if the program did not
/// ask for this kind of event or the position cannot be encoded.
pub fn encode(action: Action, col: u16, row: u16, mods: Mods, modes: &Modes) -> Option<Vec<u8>> {
    let wanted = match action {
        Action::Motion(None) => modes.mouse == MouseMode::Motion,
        Action::Motion(Some(_)) => matches!(modes.mouse, MouseMode::Drag | MouseMode::Motion),
        _ => modes.mouse != MouseMode::Off,
    };
    if !wanted {
        return None;
    }
    let sgr = modes.mouse_encoding == MouseEncoding::Sgr;
    let mut code: u32 = match action {
        // The older encodings cannot say which button was released.
        Action::Release(_) if !sgr => 3,
        Action::Press(b) | Action::Release(b) | Action::Motion(Some(b)) => button_code(b),
        Action::Motion(None) => 3,
        Action::WheelUp => 64,
        Action::WheelDown => 65,
    };
    if matches!(action, Action::Motion(_)) {
        code += 32;
    }
    code += u32::from(mods.shift) * 4 + u32::from(mods.alt) * 8 + u32::from(mods.ctrl) * 16;
    let (x, y) = (u32::from(col) + 1, u32::from(row) + 1);

    match modes.mouse_encoding {
        MouseEncoding::Sgr => {
            let end = if matches!(action, Action::Release(_)) { 'm' } else { 'M' };
            Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes())
        }
        MouseEncoding::Default => {
            let byte = |v: u32| u8::try_from(32 + v).ok();
            Some(vec![0x1b, b'[', b'M', byte(code)?, byte(x)?, byte(y)?])
        }
        MouseEncoding::Utf8 => {
            // Values up to 2015 fit in two UTF-8 bytes; xterm stops there.
            let utf8 = |v: u32| char::from_u32(32 + v).filter(|_| 32 + v < 2048);
            let mut out = String::from("\x1b[M");
            for v in [code, x, y] {
                out.push(utf8(v)?);
            }
            Some(out.into_bytes())
        }
    }
}

fn button_code(button: Button) -> u32 {
    match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
    }
}

/// What a wheel movement of `lines` (positive: up, into the history) does
/// when it is not reported: arrow keys for full-screen programs on the
/// alternate screen, else `None` (scroll the view).
pub fn wheel_keys(lines: i32, modes: &Modes) -> Option<Vec<u8>> {
    if !modes.wheel_sends_arrows || lines == 0 {
        return None;
    }
    let intro: &[u8] = if modes.application_cursor { b"\x1bO" } else { b"\x1b[" };
    let letter = if lines > 0 { b'A' } else { b'B' };
    let mut out = Vec::new();
    for _ in 0..lines.unsigned_abs() {
        out.extend_from_slice(intro);
        out.push(letter);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(mouse: MouseMode, mouse_encoding: MouseEncoding) -> Modes {
        Modes { mouse, mouse_encoding, ..Modes::default() }
    }

    const NONE: Mods = Mods { shift: false, alt: false, ctrl: false };

    #[test]
    fn nothing_is_reported_unless_asked() {
        let off = Modes::default();
        assert_eq!(encode(Action::Press(Button::Left), 0, 0, NONE, &off), None);
        assert_eq!(encode(Action::WheelUp, 0, 0, NONE, &off), None);
        let click = modes(MouseMode::Click, MouseEncoding::Default);
        assert_eq!(encode(Action::Motion(Some(Button::Left)), 1, 1, NONE, &click), None);
        let drag = modes(MouseMode::Drag, MouseEncoding::Default);
        assert!(encode(Action::Motion(Some(Button::Left)), 1, 1, NONE, &drag).is_some());
        assert_eq!(encode(Action::Motion(None), 1, 1, NONE, &drag), None);
        let motion = modes(MouseMode::Motion, MouseEncoding::Default);
        assert!(encode(Action::Motion(None), 1, 1, NONE, &motion).is_some());
    }

    #[test]
    fn default_encoding() {
        let m = modes(MouseMode::Drag, MouseEncoding::Default);
        let press = encode(Action::Press(Button::Left), 0, 0, NONE, &m);
        assert_eq!(press.unwrap(), b"\x1b[M\x20\x21\x21");
        let release = encode(Action::Release(Button::Right), 9, 4, NONE, &m);
        assert_eq!(release.unwrap(), b"\x1b[M\x23\x2a\x25");
        let ctrl = Mods { ctrl: true, ..NONE };
        let drag = encode(Action::Motion(Some(Button::Middle)), 2, 3, ctrl, &m);
        assert_eq!(drag.unwrap(), vec![0x1b, b'[', b'M', 32 + 1 + 32 + 16, 32 + 3, 32 + 4]);
        let wheel = encode(Action::WheelDown, 0, 0, Mods { shift: true, ..NONE }, &m);
        assert_eq!(wheel.unwrap(), vec![0x1b, b'[', b'M', 32 + 65 + 4, 33, 33]);
        // Column 223 is the last one that fits in a byte.
        assert!(encode(Action::Press(Button::Left), 222, 0, NONE, &m).is_some());
        assert_eq!(encode(Action::Press(Button::Left), 223, 0, NONE, &m), None);
    }

    #[test]
    fn sgr_encoding() {
        let m = modes(MouseMode::Motion, MouseEncoding::Sgr);
        let press = encode(Action::Press(Button::Right), 299, 0, NONE, &m);
        assert_eq!(press.unwrap(), b"\x1b[<2;300;1M");
        let release = encode(Action::Release(Button::Right), 299, 0, NONE, &m);
        assert_eq!(release.unwrap(), b"\x1b[<2;300;1m");
        let alt = Mods { alt: true, ..NONE };
        assert_eq!(encode(Action::Motion(None), 4, 5, alt, &m).unwrap(), b"\x1b[<43;5;6M");
        assert_eq!(encode(Action::WheelUp, 0, 1, NONE, &m).unwrap(), b"\x1b[<64;1;2M");
    }

    #[test]
    fn utf8_encoding() {
        let m = modes(MouseMode::Click, MouseEncoding::Utf8);
        let press = encode(Action::Press(Button::Left), 299, 0, NONE, &m).unwrap();
        assert_eq!(press, "\x1b[M\u{20}\u{14c}\u{21}".as_bytes());
        assert!(encode(Action::Press(Button::Left), 2014, 0, NONE, &m).is_some());
        assert_eq!(encode(Action::Press(Button::Left), 2015, 0, NONE, &m), None);
    }

    #[test]
    fn wheel_keys_on_the_alternate_screen() {
        let normal = Modes::default();
        assert_eq!(wheel_keys(3, &normal), None);
        let alt = Modes { wheel_sends_arrows: true, ..Modes::default() };
        assert_eq!(wheel_keys(2, &alt).unwrap(), b"\x1b[A\x1b[A");
        assert_eq!(wheel_keys(-1, &alt).unwrap(), b"\x1b[B");
        assert_eq!(wheel_keys(0, &alt), None);
        let app = Modes { application_cursor: true, ..alt };
        assert_eq!(wheel_keys(-2, &app).unwrap(), b"\x1bOB\x1bOB");
    }
}
