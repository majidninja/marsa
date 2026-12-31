//! Remote desktops: a picture and a pointer instead of a terminal. The
//! protocols ([`crate::transport::vnc`],
//! [`crate::transport::rdp`]) keep a [`Frame`] up to
//! date and take [`Act`]s; a [`crate::Session`] beside it tells when it ends,
//! and an empty [`crate::Event::Data`] on it that there is something new.

use std::sync::{Arc, Mutex, MutexGuard};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::{Error, Result};

/// A connection a desktop runs over: TCP, or a channel of an SSH server.
pub trait Wire: AsyncRead + AsyncWrite + Send + Sync + Unpin {}
impl<S: AsyncRead + AsyncWrite + Send + Sync + Unpin> Wire for S {}

/// Pixels a desktop may have: a server saying more is not believed.
const MOST_PIXELS: usize = 1 << 26;

/// A rectangle of the picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Area {
    pub fn new(x: usize, y: usize, w: usize, h: usize) -> Area {
        Area { x, y, w, h }
    }

    /// The smallest area holding both.
    fn with(self, other: Area) -> Area {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.w).max(other.x + other.w);
        let bottom = (self.y + self.h).max(other.y + other.h);
        Area { x, y, w: right - x, h: bottom - y }
    }
}

/// The pointer's shape as the far side draws it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shape {
    pub w: usize,
    pub h: usize,
    /// The pixel that points.
    pub hot: (usize, usize),
    /// RGBA; empty when the pointer is hidden.
    pub pixels: Vec<u8>,
}

/// The picture as last received.
#[derive(Debug, Default)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// RGBA, `width * height * 4` bytes.
    pub pixels: Vec<u8>,
    /// What changed since [`Frame::take_changed`].
    changed: Option<Area>,
    /// `None`: the far side draws its pointer into the picture, or never said.
    pub shape: Option<Arc<Shape>>,
    /// Text copied on the far side, not taken yet.
    pub copied: Option<String>,
    /// The far side can change its size to what is asked.
    pub resizable: bool,
    pub name: String,
    /// Why the far side ended it, when it said: it meant to.
    pub farewell: Option<String>,
}

impl Frame {
    /// Start over with an empty picture of this size.
    pub fn resize(&mut self, width: usize, height: usize) -> Result<()> {
        let count = width.saturating_mul(height);
        if count == 0 || count > MOST_PIXELS {
            return Err(Error::Desktop(format!("a screen of {width} x {height} is not possible")));
        }
        (self.width, self.height) = (width, height);
        self.pixels = [0, 0, 0, 255].repeat(count);
        self.changed = Some(Area::new(0, 0, width, height));
        Ok(())
    }

    /// Is `area` inside the picture?
    pub fn holds(&self, area: Area) -> bool {
        area.x + area.w <= self.width && area.y + area.h <= self.height
    }

    /// Put `pixels` (RGBA, row by row) at `area`, which must be inside.
    pub fn put(&mut self, area: Area, pixels: &[u8]) {
        if area.w == 0 || !self.holds(area) {
            return;
        }
        for (row, line) in pixels.chunks_exact(area.w * 4).take(area.h).enumerate() {
            let at = ((area.y + row) * self.width + area.x) * 4;
            self.pixels[at..at + line.len()].copy_from_slice(line);
        }
        self.touch(area);
    }

    /// Put `area` of a picture of this size (RGBA) into this one.
    pub fn put_from(&mut self, area: Area, picture: &[u8]) {
        if !self.holds(area) || picture.len() != self.pixels.len() {
            return;
        }
        for row in area.y..area.y + area.h {
            let at = (row * self.width + area.x) * 4;
            let line = &mut self.pixels[at..at + area.w * 4];
            line.copy_from_slice(&picture[at..at + area.w * 4]);
            line.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
        }
        self.touch(area);
    }

    /// Copy what is at `from` to `to`, of the same size; they may overlap.
    pub fn copy(&mut self, from: (usize, usize), to: Area) {
        if !self.holds(to) || !self.holds(Area::new(from.0, from.1, to.w, to.h)) {
            return;
        }
        let mut copy_row = |row: usize| {
            let source = ((from.1 + row) * self.width + from.0) * 4;
            let target = ((to.y + row) * self.width + to.x) * 4;
            self.pixels.copy_within(source..source + to.w * 4, target);
        };
        match to.y > from.1 {
            true => (0..to.h).rev().for_each(&mut copy_row),
            false => (0..to.h).for_each(&mut copy_row),
        }
        self.touch(to);
    }

    pub fn touch(&mut self, area: Area) {
        self.changed = Some(self.changed.map_or(area, |changed| changed.with(area)));
    }

    /// What changed since the last call.
    pub fn take_changed(&mut self) -> Option<Area> {
        self.changed.take()
    }
}

/// A key without a character of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Named {
    Enter,
    Tab,
    Backspace,
    Escape,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    /// F1 to F24.
    F(u8),
    Shift,
    Ctrl,
    Alt,
    /// The Windows key; Cmd on a Mac.
    Super,
    PrintScreen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Named(Named),
}

/// The mouse buttons held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buttons {
    pub left: bool,
    pub middle: bool,
    pub right: bool,
}

/// What the person does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// The mouse is there, with these buttons held.
    Mouse {
        x: u16,
        y: u16,
        buttons: Buttons,
    },
    /// The wheel turned: steps to the right and down.
    Wheel {
        x: u16,
        y: u16,
        right: i16,
        down: i16,
    },
    Key {
        key: Key,
        down: bool,
    },
    /// The text to paste there.
    Copied(String),
    /// Take this size, in pixels, and draw things this large (percent).
    Resize {
        width: u16,
        height: u16,
        scale: u16,
    },
}

/// The window's end of a desktop.
#[derive(Debug, Clone)]
pub struct Desktop {
    acts: mpsc::UnboundedSender<Act>,
    frame: Arc<Mutex<Frame>>,
}

impl Desktop {
    /// A desktop, and where what is done in it arrives.
    pub fn new(frame: Frame) -> (Desktop, mpsc::UnboundedReceiver<Act>) {
        let (acts, done) = mpsc::unbounded_channel();
        (Desktop { acts, frame: Arc::new(Mutex::new(frame)) }, done)
    }

    pub fn act(&self, act: Act) {
        let _ = self.acts.send(act);
    }

    /// Press and release.
    pub fn press(&self, key: Key) {
        self.act(Act::Key { key, down: true });
        self.act(Act::Key { key, down: false });
    }

    /// Look at the picture; keep it short, what arrives waits meanwhile.
    pub fn frame(&self) -> MutexGuard<'_, Frame> {
        self.frame.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The next acts, all that wait: of moves right after each other only the
/// last counts. `None` when the window is gone.
pub(crate) async fn next_acts(acts: &mut mpsc::UnboundedReceiver<Act>) -> Option<Vec<Act>> {
    let mut all = vec![acts.recv().await?];
    while let Ok(act) = acts.try_recv() {
        if let (Some(Act::Mouse { buttons: before, .. }), Act::Mouse { buttons, .. }) =
            (all.last(), &act)
            && before == buttons
        {
            all.pop();
        }
        all.push(act);
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_put_copied_and_told_apart() {
        let mut frame = Frame::default();
        assert!(frame.resize(0, 5).is_err() && frame.resize(1 << 20, 1 << 20).is_err());
        frame.resize(4, 3).unwrap();
        assert_eq!(frame.take_changed(), Some(Area::new(0, 0, 4, 3)));
        assert_eq!(frame.take_changed(), None);
        let red = [255, 0, 0, 255];
        frame.put(Area::new(1, 0, 2, 1), &red.repeat(2));
        // Down by one row, over itself.
        frame.copy((0, 0), Area::new(0, 1, 4, 2));
        let reds: Vec<usize> = (0..12).filter(|at| frame.pixels[at * 4] == 255).collect();
        assert_eq!(reds, [1, 2, 5, 6]);
        assert_eq!(frame.take_changed(), Some(Area::new(0, 0, 4, 3)));
        // Outside: nothing happens.
        frame.put(Area::new(3, 0, 2, 1), &red.repeat(2));
        frame.copy((3, 0), Area::new(0, 0, 2, 1));
        assert_eq!(frame.take_changed(), None);
    }

    #[tokio::test]
    async fn only_the_last_of_several_moves_counts() {
        let (desktop, mut acts) = Desktop::new(Frame::default());
        let mouse =
            |x, left| Act::Mouse { x, y: 0, buttons: Buttons { left, ..Buttons::default() } };
        for act in [mouse(1, false), mouse(2, false), mouse(2, true), mouse(3, true)] {
            desktop.act(act);
        }
        desktop.press(Key::Char('a'));
        let all = next_acts(&mut acts).await.unwrap();
        assert_eq!(all[..2], [mouse(2, false), mouse(3, true)]);
        assert_eq!(all.len(), 4);
        drop(desktop);
        assert_eq!(next_acts(&mut acts).await, None);
    }
}
