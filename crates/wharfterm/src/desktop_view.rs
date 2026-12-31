//! A remote desktop (VNC, RDP) in a pane: its picture, and what the mouse
//! and the keyboard do there. Above it a bar with its size, the keys this
//! computer keeps for itself, and full screen.

use std::sync::Arc;

use eframe::egui::{self, Color32, Pos2, Rect, Vec2, pos2, vec2};
use wharfterm_core::desktop::{Act, Area, Buttons, Desktop, Frame, Key, Named, Shape};

use crate::style::{self, icon};

/// Option composes characters on macOS, so it is no Alt with letters there.
const ALT_IS_META: bool = !cfg!(target_os = "macos");

/// Height of the bar.
const BAR: f32 = 30.0;
/// How long the pane keeps its size before the far side is asked for it.
const SETTLE: f64 = 0.4;
/// Scrolled this many points, a touchpad has turned the wheel by a step.
const WHEEL_STEP: f32 = 40.0;

/// How the picture and the pane get along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// The far side takes the size of the pane.
    Follow,
    /// The picture is made smaller or larger.
    Fit,
    /// Pixel for pixel, scrolled when it is larger than the pane.
    Actual,
}

/// What the bar was asked for that is the window's to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    FullScreen,
}

/// The picture as textures: more than one where it is larger than one can be.
#[derive(Default)]
struct Picture {
    size: (usize, usize),
    tiles: Vec<(Area, egui::TextureHandle)>,
}

impl Picture {
    /// Take over what changed in `frame`.
    fn update(&mut self, ctx: &egui::Context, frame: &mut Frame) {
        let Some(changed) = frame.take_changed() else { return };
        let options = egui::TextureOptions::LINEAR;
        if self.size != (frame.width, frame.height) {
            self.size = (frame.width, frame.height);
            let side = ctx.input(|i| i.max_texture_side).max(1);
            self.tiles.clear();
            for y in (0..frame.height).step_by(side) {
                for x in (0..frame.width).step_by(side) {
                    let (w, h) = (side.min(frame.width - x), side.min(frame.height - y));
                    let area = Area::new(x, y, w, h);
                    let texture = ctx.load_texture("desktop", part(frame, area), options);
                    self.tiles.push((area, texture));
                }
            }
            return;
        }
        for (tile, texture) in &mut self.tiles {
            let Some(area) = both(*tile, changed) else { continue };
            let at = [area.x - tile.x, area.y - tile.y];
            texture.set_partial(at, part(frame, area), options);
        }
    }

    fn paint(&self, painter: &egui::Painter, rect: Rect) {
        let scale = rect.width() / self.size.0.max(1) as f32;
        for (area, texture) in &self.tiles {
            let min = rect.min + vec2(area.x as f32, area.y as f32) * scale;
            let place = Rect::from_min_size(min, vec2(area.w as f32, area.h as f32) * scale);
            painter.image(texture.id(), place, WHOLE, Color32::WHITE);
        }
    }
}

const WHOLE: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 1.0, y: 1.0 } };

/// What two areas share.
fn both(a: Area, b: Area) -> Option<Area> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (right, bottom) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (x < right && y < bottom).then(|| Area::new(x, y, right - x, bottom - y))
}

fn part(frame: &Frame, area: Area) -> egui::ColorImage {
    let mut pixels = Vec::with_capacity(area.w * area.h);
    for row in area.y..area.y + area.h {
        let at = (row * frame.width + area.x) * 4;
        let line = &frame.pixels[at..at + area.w * 4];
        pixels.extend(line.as_chunks::<4>().0.iter().map(|p| Color32::from_rgb(p[0], p[1], p[2])));
    }
    egui::ColorImage::new([area.w, area.h], pixels)
}

/// The mouse as the far side knows it.
#[derive(Default)]
struct Mouse {
    buttons: Buttons,
    /// Parts of a wheel step not told yet.
    wheel: Vec2,
}

impl Mouse {
    /// Where `pos` is on a screen of `size` shown at `rect`.
    fn at(pos: Pos2, rect: Rect, size: (usize, usize)) -> (u16, u16) {
        let along = |at: f32, length: f32, pixels: usize| {
            let part = (at / length.max(1.0)).clamp(0.0, 1.0);
            ((part * pixels as f32) as usize).min(pixels.saturating_sub(1)) as u16
        };
        let from = pos - rect.min;
        (along(from.x, rect.width(), size.0), along(from.y, rect.height(), size.1))
    }

    fn held(&self) -> bool {
        self.buttons != Buttons::default()
    }

    /// Turn `events` into acts on a screen of `size` shown at `rect`, of
    /// which `seen` is in view. `mine`: the pointer is this pane's.
    fn acts(
        &mut self,
        events: &[egui::Event],
        (rect, seen, size): (Rect, Rect, (usize, usize)),
        pointer: Option<Pos2>,
        mine: bool,
    ) -> Vec<Act> {
        let mut acts = Vec::new();
        for event in events {
            match event {
                egui::Event::PointerMoved(pos) => {
                    if self.held() || mine && seen.contains(*pos) {
                        let (x, y) = Mouse::at(*pos, rect, size);
                        acts.push(Act::Mouse { x, y, buttons: self.buttons });
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    let held = match button {
                        egui::PointerButton::Primary => &mut self.buttons.left,
                        egui::PointerButton::Middle => &mut self.buttons.middle,
                        egui::PointerButton::Secondary => &mut self.buttons.right,
                        _ => continue,
                    };
                    // Pressed elsewhere, it is not released here.
                    if *held == *pressed || *pressed && !(mine && seen.contains(*pos)) {
                        continue;
                    }
                    *held = *pressed;
                    let (x, y) = Mouse::at(*pos, rect, size);
                    acts.push(Act::Mouse { x, y, buttons: self.buttons });
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    let Some(pos) = pointer.filter(|pos| mine && seen.contains(*pos)) else {
                        continue;
                    };
                    self.wheel += match unit {
                        egui::MouseWheelUnit::Point => *delta / WHEEL_STEP,
                        egui::MouseWheelUnit::Line => *delta,
                        egui::MouseWheelUnit::Page => *delta * 10.0,
                    };
                    let steps = vec2(self.wheel.x.trunc(), self.wheel.y.trunc());
                    self.wheel -= steps;
                    if steps != Vec2::ZERO {
                        let (x, y) = Mouse::at(pos, rect, size);
                        // egui says where the content goes, not the view.
                        let (right, down) = (-steps.x as i16, -steps.y as i16);
                        acts.push(Act::Wheel { x, y, right, down });
                    }
                }
                _ => {}
            }
        }
        acts
    }
}

/// The keys held down on the far side.
#[derive(Default)]
struct Keyboard {
    held: Vec<Named>,
    /// What the far side copied last: it need not be told that again.
    theirs: Option<String>,
}

impl Keyboard {
    fn turn(&mut self, named: Named, down: bool, acts: &mut Vec<Act>) {
        let held = self.held.contains(&named);
        match down {
            true if !held => self.held.push(named),
            false if held => self.held.retain(|other| *other != named),
            // Held down, it repeats; but not Ctrl and such.
            true if !is_modifier(named) => {}
            _ => return,
        }
        acts.push(Act::Key { key: Key::Named(named), down });
    }

    fn modifiers(&mut self, mods: egui::Modifiers, with_alt: bool, acts: &mut Vec<Act>) {
        self.turn(Named::Shift, mods.shift, acts);
        self.turn(Named::Ctrl, mods.ctrl, acts);
        self.turn(Named::Alt, mods.alt && with_alt, acts);
    }

    /// Ctrl and `letter`, also when Ctrl (Cmd on macOS) is up already.
    fn with_ctrl(&mut self, letter: char, acts: &mut Vec<Act>) {
        let held = self.held.contains(&Named::Ctrl);
        self.turn(Named::Ctrl, true, acts);
        press(Key::Char(letter), acts);
        self.turn(Named::Ctrl, held, acts);
    }

    /// Turn `events` into acts; `mods` are held after them.
    fn acts(&mut self, events: &[egui::Event], mods: egui::Modifiers) -> Vec<Act> {
        let mut acts = Vec::new();
        // Alt and a letter come as a key and as text: it is typed once.
        let mut typed: Vec<char> = Vec::new();
        for event in events {
            match event {
                egui::Event::Key { key, pressed, modifiers, .. } => {
                    if let Some(named) = named(*key) {
                        self.modifiers(*modifiers, true, &mut acts);
                        self.turn(named, *pressed, &mut acts);
                        continue;
                    }
                    self.modifiers(*modifiers, ALT_IS_META, &mut acts);
                    let alt = modifiers.alt && ALT_IS_META;
                    if !*pressed || !(alt || modifiers.ctrl || modifiers.mac_cmd) {
                        continue;
                    }
                    let Some(c) = character(*key) else { continue };
                    match modifiers.mac_cmd {
                        // What Cmd does here, Ctrl does there.
                        true => self.with_ctrl(c, &mut acts),
                        false => press(Key::Char(c), &mut acts),
                    }
                    typed.push(c);
                }
                egui::Event::Text(text) => {
                    for c in text.chars().filter(|c| !c.is_control()) {
                        let low = c.to_lowercase().next();
                        match typed.iter().position(|typed| Some(*typed) == low) {
                            Some(at) => drop(typed.remove(at)),
                            None => press(Key::Char(c), &mut acts),
                        }
                    }
                }
                egui::Event::Copy => self.with_ctrl('c', &mut acts),
                egui::Event::Cut => self.with_ctrl('x', &mut acts),
                egui::Event::Paste(text) => {
                    if self.theirs.as_ref() != Some(text) {
                        self.theirs = None;
                        acts.push(Act::Copied(text.clone()));
                    }
                    self.with_ctrl('v', &mut acts);
                }
                _ => {}
            }
        }
        self.modifiers(mods, ALT_IS_META, &mut acts);
        acts
    }

    /// Let go of everything: the keyboard is someone else's now.
    fn release(&mut self) -> Vec<Act> {
        let up = |named| Act::Key { key: Key::Named(named), down: false };
        std::mem::take(&mut self.held).into_iter().rev().map(up).collect()
    }
}

fn is_modifier(named: Named) -> bool {
    matches!(named, Named::Shift | Named::Ctrl | Named::Alt | Named::Super)
}

fn press(key: Key, acts: &mut Vec<Act>) {
    acts.extend([true, false].map(|down| Act::Key { key, down }));
}

/// Keys pressed together, and released the other way round.
fn chord(keys: &[Named], acts: &mut Vec<Act>) {
    let turn = |named: &Named, down| Act::Key { key: Key::Named(*named), down };
    acts.extend(keys.iter().map(|named| turn(named, true)));
    acts.extend(keys.iter().rev().map(|named| turn(named, false)));
}

fn named(key: egui::Key) -> Option<Named> {
    use egui::Key as K;
    Some(match key {
        K::Enter => Named::Enter,
        K::Tab => Named::Tab,
        K::Backspace => Named::Backspace,
        K::Escape => Named::Escape,
        K::Insert => Named::Insert,
        K::Delete => Named::Delete,
        K::Home => Named::Home,
        K::End => Named::End,
        K::PageUp => Named::PageUp,
        K::PageDown => Named::PageDown,
        K::ArrowLeft => Named::Left,
        K::ArrowRight => Named::Right,
        K::ArrowUp => Named::Up,
        K::ArrowDown => Named::Down,
        // "F1" to "F24"; the letter alone is no number.
        key => Named::F(key.name().strip_prefix('F')?.parse().ok().filter(|n| *n <= 24)?),
    })
}

/// The character of a key pressed together with Ctrl or Alt.
fn character(key: egui::Key) -> Option<char> {
    use egui::Key as K;
    Some(match key {
        K::Space => ' ',
        K::Colon => ':',
        K::Comma => ',',
        K::Minus => '-',
        K::Period => '.',
        K::Plus => '+',
        K::Equals => '=',
        K::Semicolon => ';',
        K::Backslash => '\\',
        K::Slash => '/',
        K::Pipe => '|',
        K::Questionmark => '?',
        K::Exclamationmark => '!',
        K::OpenBracket => '[',
        K::CloseBracket => ']',
        K::OpenCurlyBracket => '{',
        K::CloseCurlyBracket => '}',
        K::Backtick => '`',
        K::Quote => '\'',
        key => {
            let mut name = key.name().chars();
            let c = name.next().filter(|c| c.is_ascii_alphanumeric())?;
            name.next().is_none().then(|| c.to_ascii_lowercase())?
        }
    })
}

/// What a pane keeps of the desktop it shows.
pub struct View {
    size: Size,
    picture: Picture,
    pointer: Option<(Arc<Shape>, egui::TextureHandle)>,
    mouse: Mouse,
    keyboard: Keyboard,
    /// The size of the pane in pixels, and since when.
    room: ((u16, u16), f64),
    /// The size last asked for.
    asked: Option<(u16, u16)>,
}

impl View {
    pub fn new(size: Size) -> View {
        View {
            size,
            picture: Picture::default(),
            pointer: None,
            mouse: Mouse::default(),
            keyboard: Keyboard::default(),
            room: ((0, 0), 0.0),
            asked: None,
        }
    }

    /// The keyboard is this pane's: `events` go to the desktop.
    pub fn keys(&mut self, desktop: &Desktop, events: &[egui::Event], mods: egui::Modifiers) {
        self.keyboard.acts(events, mods).into_iter().for_each(|act| desktop.act(act));
    }

    /// The text copied on the far side last.
    #[cfg(test)]
    pub fn copied_there(&self) -> Option<&str> {
        self.keyboard.theirs.as_deref()
    }

    /// The keyboard is not this pane's.
    pub fn release(&mut self, desktop: &Desktop) {
        self.keyboard.release().into_iter().for_each(|act| desktop.act(act));
    }

    /// Draw the desktop and its bar at `rect`; `mine`: the pointer is this
    /// pane's.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        id: u64,
        desktop: &Desktop,
        full: bool,
        mine: bool,
    ) -> Option<Choice> {
        let (bar, rest) = rect.split_top_bottom_at_y(rect.min.y + BAR);
        let copied = {
            let mut frame = desktop.frame();
            self.picture.update(ui.ctx(), &mut frame);
            self.pointer_shape(ui.ctx(), frame.shape.clone());
            frame.copied.take()
        };
        if let Some(text) = copied {
            ui.ctx().copy_text(text.clone());
            self.keyboard.theirs = Some(text);
        }
        self.follow(ui, rest.size(), desktop);
        ui.painter().rect_filled(rest, 0.0, Color32::BLACK);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let inside = bar.shrink2(vec2(6.0, 2.0));
        let builder = egui::UiBuilder::new().max_rect(inside).layout(layout).id_salt(("bar", id));
        let choice = ui.scope_builder(builder, |ui| self.bar(ui, desktop, full)).inner;

        let pixel = 1.0 / ui.ctx().pixels_per_point();
        let natural = vec2(self.picture.size.0 as f32, self.picture.size.1 as f32) * pixel;
        if self.size == Size::Actual && (natural.x > rest.width() || natural.y > rest.height()) {
            let builder = egui::UiBuilder::new().max_rect(rest).id_salt(("desktop", id));
            ui.scope_builder(builder, |ui| {
                // The wheel and dragging are the desktop's.
                let source = egui::scroll_area::ScrollSource {
                    mouse_wheel: false,
                    drag: false,
                    ..Default::default()
                };
                let area = egui::ScrollArea::both().auto_shrink(false).scroll_source(source);
                ui.spacing_mut().scroll.floating = false;
                area.show(ui, |ui| {
                    let room = natural.max(ui.available_size());
                    let (all, _) = ui.allocate_exact_size(room, egui::Sense::hover());
                    let place = Rect::from_center_size(all.center(), natural);
                    let seen = ui.clip_rect().intersect(rest).intersect(place);
                    self.picture(ui, place, seen, desktop, mine);
                });
            });
            return choice;
        }
        let fit = (rest.width() / natural.x).min(rest.height() / natural.y);
        let scale = match self.size {
            Size::Fit => fit,
            // It may not be able to, or not yet.
            Size::Follow | Size::Actual => fit.min(1.0),
        };
        // On whole pixels: sharp when it is not scaled.
        let free = (rest.size() - natural * scale) / 2.0;
        let min = rest.min + free.max(Vec2::ZERO);
        let min = pos2((min.x / pixel).round() * pixel, (min.y / pixel).round() * pixel);
        let place = Rect::from_min_size(min, natural * scale);
        self.picture(ui, place, place.intersect(rest), desktop, mine);
        choice
    }

    /// Ask the far side for the size of the pane once that has settled.
    fn follow(&mut self, ui: &egui::Ui, room: Vec2, desktop: &Desktop) {
        let (now, ppp) = (ui.input(|i| i.time), ui.ctx().pixels_per_point());
        // Even, as RDP wants it.
        let pixels = |points: f32| (points * ppp).clamp(200.0, 8192.0) as u16 & !1;
        let room = (pixels(room.x), pixels(room.y));
        if room != self.room.0 {
            self.room = (room, now);
        }
        if self.size != Size::Follow {
            self.asked = None;
        } else if self.asked != Some(room) {
            let left = self.room.1 + SETTLE - now;
            if left > 0.0 && self.asked.is_some() {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
                return;
            }
            self.asked = Some(room);
            let scale = (ppp * 100.0).round() as u16;
            desktop.act(Act::Resize { width: room.0, height: room.1, scale });
        }
    }

    fn pointer_shape(&mut self, ctx: &egui::Context, shape: Option<Arc<Shape>>) {
        let Some(shape) = shape else {
            self.pointer = None;
            return;
        };
        if self.pointer.as_ref().is_some_and(|(shown, _)| Arc::ptr_eq(shown, &shape)) {
            return;
        }
        let whole = shape.w * shape.h > 0 && shape.pixels.len() == shape.w * shape.h * 4;
        let image = match whole {
            true => egui::ColorImage::from_rgba_unmultiplied([shape.w, shape.h], &shape.pixels),
            // Hidden.
            false => egui::ColorImage::filled([1, 1], Color32::TRANSPARENT),
        };
        let texture = ctx.load_texture("desktop pointer", image, egui::TextureOptions::LINEAR);
        self.pointer = Some((shape, texture));
    }

    /// The picture at `rect`, of which `seen` is in view, and the mouse in it.
    fn picture(&mut self, ui: &egui::Ui, rect: Rect, seen: Rect, desktop: &Desktop, mine: bool) {
        let painter = ui.painter_at(seen);
        self.picture.paint(&painter, rect);
        let (events, pointer) = ui.input(|i| (i.events.clone(), i.pointer.latest_pos()));
        let place = (rect, seen, self.picture.size);
        let acts = self.mouse.acts(&events, place, pointer, mine);
        acts.into_iter().for_each(|act| desktop.act(act));
        let over = pointer.filter(|pos| mine && seen.contains(*pos));
        if let (Some(pos), Some((shape, texture))) = (over, &self.pointer) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            let scale = rect.width() / self.picture.size.0.max(1) as f32;
            let min = pos - vec2(shape.hot.0 as f32, shape.hot.1 as f32) * scale;
            let size = vec2(shape.w as f32, shape.h as f32) * scale;
            painter.image(texture.id(), Rect::from_min_size(min, size), WHOLE, Color32::WHITE);
        }
    }

    fn bar(&mut self, ui: &mut egui::Ui, desktop: &Desktop, full: bool) -> Option<Choice> {
        let mut choice = None;
        let (resizable, size) = {
            let frame = desktop.frame();
            (frame.resizable, (frame.width, frame.height))
        };
        let follow = match resizable {
            true => "The desktop takes the size of this pane",
            false => "The desktop takes the size of this pane, if the server can do that",
        };
        for (value, name, tip) in [
            (Size::Follow, "Match pane", follow),
            (Size::Fit, "Fit", "The picture is scaled to this pane"),
            (Size::Actual, "Actual size", "Pixel for pixel; scroll with the bars"),
        ] {
            let pill = egui::Button::selectable(self.size == value, name);
            if ui.add(pill).on_hover_text(tip).clicked() {
                self.size = value;
            }
        }
        ui.separator();
        let mut acts = Vec::new();
        let tip = "Keys this computer would keep for itself";
        ui.menu_button(format!("{}  Send keys", icon::KEYBOARD), |ui| {
            const CHORDS: [(&str, &[Named]); 6] = [
                ("Ctrl+Alt+Del", &[Named::Ctrl, Named::Alt, Named::Delete]),
                ("Windows key", &[Named::Super]),
                ("Alt+Tab", &[Named::Alt, Named::Tab]),
                ("Alt+F4", &[Named::Alt, Named::F(4)]),
                ("Ctrl+Shift+Esc", &[Named::Ctrl, Named::Shift, Named::Escape]),
                ("Print Screen", &[Named::PrintScreen]),
            ];
            for (name, keys) in CHORDS {
                if ui.button(name).clicked() {
                    chord(keys, &mut acts);
                    ui.close();
                }
            }
        })
        .response
        .on_hover_text(tip);
        acts.into_iter().for_each(|act| desktop.act(act));
        let (glyph, name) = match full {
            true => (icon::CORNERS_IN, "Leave full screen"),
            false => (icon::CORNERS_OUT, "Full screen"),
        };
        if ui.add(style::icon_button(glyph, name)).clicked() {
            choice = Some(Choice::FullScreen);
        }
        ui.weak(format!("{} x {}", size.0, size.1));
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    /// Acts as short words: `+Ctrl`, `-Ctrl`, `a` (pressed and released).
    fn words(acts: &[Act]) -> String {
        let mut words: Vec<String> = Vec::new();
        for act in acts {
            words.push(match act {
                Act::Key { key: Key::Char(c), down: true } => c.to_string(),
                Act::Key { key: Key::Char(_), down: false } => continue,
                Act::Key { key: Key::Named(named), down } => {
                    format!("{}{named:?}", if *down { '+' } else { '-' })
                }
                Act::Copied(text) => format!("copied:{text}"),
                other => format!("{other:?}"),
            });
        }
        words.join(" ")
    }

    #[test]
    fn typing_goes_as_text_and_shortcuts_as_keys() {
        const NONE: egui::Modifiers = egui::Modifiers::NONE;
        const CTRL: egui::Modifiers = egui::Modifiers::CTRL;
        let mut keyboard = Keyboard::default();
        // A letter comes twice, as a key and as text.
        let a = [key(egui::Key::A, true, NONE), egui::Event::Text("a".into())];
        assert_eq!(words(&keyboard.acts(&a, NONE)), "a");
        let shifted = [egui::Event::Text("É".into())];
        assert_eq!(words(&keyboard.acts(&shifted, egui::Modifiers::SHIFT)), "É +Shift");
        // Ctrl+A over two frames, then let go.
        assert_eq!(words(&keyboard.acts(&[key(egui::Key::A, true, CTRL)], CTRL)), "-Shift +Ctrl a");
        assert_eq!(words(&keyboard.acts(&[], NONE)), "-Ctrl");
        // Named keys go down and up, and repeat while held.
        let enter = |pressed| key(egui::Key::Enter, pressed, NONE);
        let held = [enter(true), enter(true), enter(false), key(egui::Key::F5, true, NONE)];
        assert_eq!(words(&keyboard.acts(&held, NONE)), "+Enter +Enter -Enter +F(5)");
        assert_eq!(words(&keyboard.release()), "-F(5)");
        assert_eq!(words(&keyboard.release()), "");
        if ALT_IS_META {
            let alt = egui::Modifiers::ALT;
            let menu = [key(egui::Key::F, true, alt), egui::Event::Text("f".into())];
            assert_eq!(words(&keyboard.acts(&menu, alt)), "+Alt f");
        }
    }

    #[test]
    fn pasting_brings_the_text_unless_it_came_from_there() {
        let mut keyboard = Keyboard::default();
        let none = egui::Modifiers::NONE;
        let paste = [egui::Event::Paste("hi".into())];
        assert_eq!(words(&keyboard.acts(&paste, none)), "copied:hi +Ctrl v -Ctrl");
        keyboard.theirs = Some("hi".into());
        assert_eq!(words(&keyboard.acts(&paste, none)), "+Ctrl v -Ctrl");
        assert_eq!(words(&keyboard.acts(&[egui::Event::Copy], none)), "+Ctrl c -Ctrl");
    }

    #[test]
    fn the_mouse_is_told_in_the_far_sides_pixels() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), vec2(400.0, 300.0));
        let place = (rect, rect, (800, 600));
        let button = |x: f32, pressed| egui::Event::PointerButton {
            pos: pos2(x, 60.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let left = |left| Buttons { left, ..Buttons::default() };
        let mut mouse = Mouse::default();
        // Outside, or on a window above: not told.
        assert!(mouse.acts(&[button(90.0, true)], place, None, true).is_empty());
        assert!(mouse.acts(&[button(150.0, true)], place, None, false).is_empty());
        let acts = mouse.acts(&[button(150.0, true)], place, None, true);
        assert_eq!(acts, [Act::Mouse { x: 100, y: 20, buttons: left(true) }]);
        // Dragged out: held at the edge until released.
        let out = [egui::Event::PointerMoved(pos2(900.0, 0.0)), button(900.0, false)];
        let acts = mouse.acts(&out, place, None, false);
        assert_eq!(acts[0], Act::Mouse { x: 799, y: 0, buttons: left(true) });
        assert_eq!(acts[1], Act::Mouse { x: 799, y: 20, buttons: left(false) });

        let wheel = |y: f32| egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, y),
            modifiers: egui::Modifiers::NONE,
        };
        let over = Some(pos2(150.0, 60.0));
        assert!(mouse.acts(&[wheel(-30.0)], place, over, true).is_empty());
        let acts = mouse.acts(&[wheel(-30.0)], place, over, true);
        assert_eq!(acts, [Act::Wheel { x: 100, y: 20, right: 0, down: 1 }]);
    }

    #[test]
    fn keys_have_their_names_and_characters() {
        assert_eq!(named(egui::Key::F12), Some(Named::F(12)));
        assert_eq!((named(egui::Key::F), named(egui::Key::F35)), (None, None));
        assert_eq!((character(egui::Key::Num7), character(egui::Key::Q)), (Some('7'), Some('q')));
        assert_eq!(character(egui::Key::Escape), None);
    }
}
