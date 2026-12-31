//! Wharfterm's look around the terminal: the window colours and spacing for the
//! dark and light themes, the accent, a colour and an icon per kind of
//! connection, and the icon font (Phosphor, MIT licence).

use eframe::egui::{self, Color32, CornerRadius, Stroke};
use wharfterm_core::Target;

/// The Phosphor icons, as text to put in labels and buttons.
pub use egui_phosphor::regular as icon;

/// The accent: selections, the active tab, links, focus.
pub const ACCENT: Color32 = Color32::from_rgb(45, 178, 166);
/// The accent on light backgrounds, dark enough to read.
pub const ACCENT_ON_LIGHT: Color32 = Color32::from_rgb(16, 128, 118);

/// The accent for the current theme.
pub fn accent(visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode { ACCENT } else { ACCENT_ON_LIGHT }
}

/// The kinds of connection, for colours and icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Local,
    Ssh,
    Telnet,
    Tcp,
    Serial,
    Vnc,
    Rdp,
}

impl Kind {
    /// The kind of a target; `None` is the local shell.
    pub fn of(target: Option<&Target>) -> Kind {
        match target {
            None | Some(Target::Shell { .. }) => Kind::Local,
            Some(Target::Ssh { .. }) => Kind::Ssh,
            Some(Target::Telnet { .. }) => Kind::Telnet,
            Some(Target::Tcp { .. }) => Kind::Tcp,
            Some(Target::Serial { .. }) => Kind::Serial,
            Some(Target::Vnc { .. }) => Kind::Vnc,
            Some(Target::Rdp { .. }) => Kind::Rdp,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Kind::Local => icon::TERMINAL_WINDOW,
            Kind::Ssh => icon::LOCK_KEY,
            Kind::Telnet => icon::GLOBE,
            Kind::Tcp => icon::PLUGS_CONNECTED,
            Kind::Serial => icon::USB,
            Kind::Vnc => icon::MONITOR,
            Kind::Rdp => icon::WINDOWS_LOGO,
        }
    }

    /// The colour that marks this kind in tabs, the session tree and cards.
    pub fn color(self, dark: bool) -> Color32 {
        let (r, g, b) = match self {
            Kind::Local => (140, 152, 170),
            Kind::Ssh => (72, 196, 120),
            Kind::Telnet => (236, 152, 64),
            Kind::Tcp => (86, 156, 240),
            Kind::Serial => (184, 124, 240),
            Kind::Vnc => (240, 110, 150),
            Kind::Rdp => (64, 200, 224),
        };
        if dark {
            Color32::from_rgb(r, g, b)
        } else {
            // Darker on light backgrounds.
            let dim = |v: u8| (u16::from(v) * 7 / 10) as u8;
            Color32::from_rgb(dim(r), dim(g), dim(b))
        }
    }
}

/// Add the icon font behind egui's text font, so icons mix with words.
pub fn add_icon_font(definitions: &mut egui::FontDefinitions) {
    egui_phosphor::add_to_fonts(definitions, egui_phosphor::Variant::Regular);
}

/// Set Wharfterm's colours and spacing for both themes.
pub fn install(ctx: &egui::Context) {
    ctx.set_visuals_of(egui::Theme::Dark, visuals(true));
    ctx.set_visuals_of(egui::Theme::Light, visuals(false));
    ctx.all_styles_mut(|style| {
        let spacing = &mut style.spacing;
        spacing.item_spacing = egui::vec2(8.0, 5.0);
        spacing.button_padding = egui::vec2(9.0, 4.0);
        spacing.menu_margin = egui::Margin::same(8);
        spacing.window_margin = egui::Margin::same(14);
        spacing.interact_size.y = 24.0;
        spacing.scroll.floating = true;
        // Menus and popups are there at once: egui fades them in over a
        // tenth of a second, which reads as the window being slow.
        style.animation_time = 1.0 / 60.0;
    });
}

fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// Surface colours of a theme, from the darkest to the most raised.
pub struct Surfaces {
    /// Behind text fields and lists.
    pub sunken: Color32,
    /// Side panels and bars.
    pub panel: Color32,
    /// Windows, menus and cards.
    pub raised: Color32,
    /// Cards under the pointer.
    pub hover: Color32,
    /// Lines between parts.
    pub line: Color32,
    pub text: Color32,
    /// Secondary text.
    pub weak: Color32,
}

pub fn surfaces(dark: bool) -> Surfaces {
    if dark {
        Surfaces {
            sunken: rgb(19, 21, 26),
            panel: rgb(26, 28, 34),
            raised: rgb(34, 37, 45),
            hover: rgb(43, 47, 57),
            line: rgb(46, 50, 60),
            text: rgb(214, 218, 226),
            weak: rgb(132, 140, 154),
        }
    } else {
        Surfaces {
            sunken: rgb(255, 255, 255),
            panel: rgb(241, 243, 246),
            raised: rgb(250, 251, 252),
            hover: rgb(229, 233, 239),
            line: rgb(214, 219, 226),
            text: rgb(36, 40, 48),
            weak: rgb(104, 112, 126),
        }
    }
}

/// The dark colours, whatever the theme (the lock screen).
pub fn dark_visuals() -> egui::Visuals {
    visuals(true)
}

fn visuals(dark: bool) -> egui::Visuals {
    let s = surfaces(dark);
    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    let accent = if dark { ACCENT } else { ACCENT_ON_LIGHT };
    let round = CornerRadius::same(6);
    v.panel_fill = s.panel;
    v.window_fill = s.raised;
    v.extreme_bg_color = s.sunken;
    v.faint_bg_color = s.raised;
    v.code_bg_color = s.sunken;
    v.window_stroke = Stroke::new(1.0_f32, s.line);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.hyperlink_color = accent;
    v.selection.bg_fill = if dark { rgb(28, 112, 104) } else { rgb(178, 228, 222) };
    v.selection.stroke =
        Stroke::new(1.0_f32, if dark { rgb(222, 255, 250) } else { rgb(10, 70, 64) });
    v.text_cursor.stroke = Stroke::new(2.0_f32, accent);
    v.striped = false;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = s.panel;
    w.noninteractive.weak_bg_fill = s.panel;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, s.line);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, s.text);
    w.noninteractive.corner_radius = round;

    let button = if dark { rgb(42, 46, 56) } else { rgb(228, 232, 238) };
    w.inactive.bg_fill = button;
    w.inactive.weak_bg_fill = button;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, s.line);
    w.inactive.fg_stroke = Stroke::new(1.0_f32, s.text);
    w.inactive.corner_radius = round;

    w.hovered.bg_fill = s.hover;
    w.hovered.weak_bg_fill = s.hover;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, accent.gamma_multiply(0.6));
    w.hovered.fg_stroke = Stroke::new(1.5_f32, s.text);
    w.hovered.corner_radius = round;

    let pressed = if dark { rgb(52, 58, 70) } else { rgb(214, 220, 229) };
    w.active.bg_fill = pressed;
    w.active.weak_bg_fill = pressed;
    w.active.bg_stroke = Stroke::new(1.0_f32, accent);
    w.active.fg_stroke = Stroke::new(2.0_f32, s.text);
    w.active.corner_radius = round;

    w.open.bg_fill = s.hover;
    w.open.weak_bg_fill = s.hover;
    w.open.bg_stroke = Stroke::new(1.0_f32, s.line);
    w.open.fg_stroke = Stroke::new(1.0_f32, s.text);
    w.open.corner_radius = round;
    v
}

/// A section title: small capitals in the secondary text colour.
pub fn heading(ui: &mut egui::Ui, text: &str) {
    let weak = surfaces(ui.visuals().dark_mode).weak;
    ui.label(egui::RichText::new(text.to_uppercase()).size(11.0).strong().color(weak));
}

/// The button that does what a window is for (Save, Connect): accent
/// coloured, white words.
pub fn primary_button(text: &str) -> egui::Button<'static> {
    let words = egui::RichText::new(text.to_owned()).strong().color(Color32::WHITE);
    egui::Button::new(words).fill(ACCENT_ON_LIGHT).min_size(egui::vec2(84.0, 28.0))
}

/// The look of a kind of profile in the profile form.
pub fn form_kind(kind: crate::profile_form::Kind) -> Kind {
    use crate::profile_form::Kind as Form;
    match kind {
        Form::Ssh => Kind::Ssh,
        Form::Telnet => Kind::Telnet,
        Form::Tcp => Kind::Tcp,
        Form::Serial => Kind::Serial,
        Form::Vnc => Kind::Vnc,
        Form::Rdp => Kind::Rdp,
        Form::Shell => Kind::Local,
    }
}

/// A button with an icon before its words.
pub fn icon_button(icon: &str, text: &str) -> egui::Button<'static> {
    egui::Button::new(format!("{icon}  {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_its_own_colour_and_icon() {
        let kinds =
            [Kind::Local, Kind::Ssh, Kind::Telnet, Kind::Tcp, Kind::Serial, Kind::Vnc, Kind::Rdp];
        for (i, a) in kinds.iter().enumerate() {
            for b in &kinds[i + 1..] {
                assert_ne!(a.color(true), b.color(true));
                assert_ne!(a.icon(), b.icon());
            }
        }
        assert_eq!(Kind::of(None), Kind::Local);
        assert_eq!(Kind::of(Some(&Target::ssh("h", 22, None))), Kind::Ssh);
    }
}
