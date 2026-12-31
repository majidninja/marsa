//! How marked (selected) text looks: one rounded band from teal to violet
//! behind the text, which keeps its colours, with a bright outline that
//! glows when the mouse lets go, and a small label counting what is marked.
//! Also how fast the view scrolls while the mouse marks past its edge.

use eframe::egui::{self, Color32, Pos2, Rect, pos2, vec2};
use wharfterm_term::Selected;

use crate::render::{Rgb, Run, Theme, contrast};

/// The band's colours at its left and right, before they are mixed
/// into the background.
const LEFT: Rgb = [45, 178, 166];
const RIGHT: Rgb = [139, 92, 246];

/// Seconds the outline glows after the mouse lets go.
const GLOW: f64 = 0.45;
/// Seconds the label stays after the mouse lets go.
const LABEL: f64 = 1.5;

/// `share` of `b` mixed into `a`.
fn mix(a: Rgb, b: Rgb, share: f32) -> Rgb {
    [0, 1, 2].map(|i| (f32::from(a[i]) * (1.0 - share) + f32::from(b[i]) * share).round() as u8)
}

/// The band's colours at its left and right on `theme`: paler on a light
/// background, where the text's own colours are dark.
pub fn band_colors(theme: &Theme) -> [Rgb; 2] {
    let dark = contrast(theme.background, [255; 3]) > contrast(theme.background, [0; 3]);
    let share = if dark { 0.42 } else { 0.22 };
    [LEFT, RIGHT].map(|end| mix(theme.background, end, share))
}

/// The colour for marked text: its own, `other` (its background, for
/// inverse text), or else black or white, whichever can be read on the band.
pub fn ink(theme: &Theme, own: Rgb, other: Rgb) -> Rgb {
    let ends = band_colors(theme);
    let worst = |ink: Rgb| contrast(ink, ends[0]).min(contrast(ink, ends[1]));
    if let Some(ink) = [own, other].into_iter().find(|&ink| worst(ink) >= 3.0) {
        return ink;
    }
    let (white, black) = ([255; 3], [0; 3]);
    if worst(white) >= worst(black) { white } else { black }
}

/// Marked columns of one row, `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stretch {
    pub row: usize,
    pub start: u16,
    pub end: u16,
}

/// The marked stretches of row `row`, drawn as `runs`. Blanks after the
/// row's text shrink to one column (the line's end), except in a block.
pub fn stretches(row: usize, runs: &[Run], cols: u16, block: bool) -> Vec<Stretch> {
    let mut out: Vec<Stretch> = Vec::new();
    for run in runs.iter().filter(|run| run.style.marked) {
        let end = run.col + run.width;
        match out.last_mut() {
            Some(last) if last.end == run.col => last.end = end,
            _ => out.push(Stretch { row, start: run.col, end }),
        }
    }
    if let Some(last) = out.last_mut().filter(|last| !block && last.end == cols) {
        let text_end = runs.iter().rev().find_map(|run| {
            let blanks = run.text.chars().rev().take_while(|c| *c == ' ').count();
            let blank = blanks == run.text.chars().count();
            (!blank).then(|| run.col + run.width - blanks as u16)
        });
        last.end = (text_end.unwrap_or(0) + 1).clamp(last.start + 1, cols);
    }
    out
}

/// The parts of `from..to` that no stretch of row `row` covers.
fn uncovered(all: &[Stretch], row: Option<usize>, from: u16, to: u16) -> Vec<(u16, u16)> {
    let mut open = Vec::new();
    let mut at = from;
    for other in all.iter().filter(|other| Some(other.row) == row) {
        if other.end <= at || other.start >= to {
            continue;
        }
        if other.start > at {
            open.push((at, other.start));
        }
        at = other.end;
    }
    if at < to {
        open.push((at, to));
    }
    open
}

/// Draw the band behind the text. `released` is the time since the mouse let
/// go of it; true while the glow still changes.
pub fn draw_band(
    painter: &egui::Painter,
    area: Rect,
    cell: egui::Vec2,
    all: &[Stretch],
    theme: &Theme,
    released: Option<f64>,
) -> bool {
    let glow = released.map_or(0.0, |since| (1.0 - since / GLOW).clamp(0.0, 1.0) as f32);
    let ends = band_colors(theme);
    let x_of = |col: u16| area.left() + f32::from(col) * cell.x;
    let from = x_of(all.iter().map(|part| part.start).min().unwrap_or(0));
    let to = x_of(all.iter().map(|part| part.end).max().unwrap_or(0));
    let along = |x: f32| ((x - from) / (to - from).max(1.0)).clamp(0.0, 1.0);
    let fill = |x: f32| {
        let [r, g, b] = mix(mix(ends[0], ends[1], along(x)), [255; 3], glow * 0.18);
        Color32::from_rgb(r, g, b)
    };
    let edge = |x: f32| {
        let [r, g, b] = mix(mix(LEFT, RIGHT, along(x)), [255; 3], glow * 0.6);
        Color32::from_rgb(r, g, b)
    };
    let radius = (cell.y * 0.28).min(cell.x * 0.7);
    for part in all {
        let top = area.top() + part.row as f32 * cell.y;
        let rect =
            Rect::from_min_max(pos2(x_of(part.start), top), pos2(x_of(part.end), top + cell.y));
        let above = uncovered(all, part.row.checked_sub(1), part.start, part.end);
        let below = uncovered(all, Some(part.row + 1), part.start, part.end);
        // A corner is round where the next row does not go on under it.
        let round = |open: &[(u16, u16)], left: bool| {
            let hit = match left {
                true => open.first().is_some_and(|o| o.0 == part.start),
                false => open.last().is_some_and(|o| o.1 == part.end),
            };
            if hit { radius } else { 0.0 }
        };
        let corners = [
            (rect.left_top(), vec2(1.0, 1.0), round(&above, true), 180.0_f32),
            (rect.right_top(), vec2(-1.0, 1.0), round(&above, false), 270.0),
            (rect.right_bottom(), vec2(-1.0, -1.0), round(&below, false), 0.0),
            (rect.left_bottom(), vec2(1.0, -1.0), round(&below, true), 90.0),
        ];
        let arcs = corners.map(|(corner, inward, radius, from)| -> Vec<Pos2> {
            if radius == 0.0 {
                return vec![corner];
            }
            let center = corner + inward * radius;
            let turn = (0..=5).map(|step| (from + 18.0 * step as f32).to_radians());
            turn.map(|angle| center + radius * vec2(angle.cos(), angle.sin())).collect()
        });

        // The fill: a fan around the middle, coloured by how far right.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(rect.center(), fill(rect.center().x));
        for point in arcs.iter().flatten() {
            mesh.colored_vertex(*point, fill(point.x));
        }
        let count = mesh.vertices.len() as u32 - 1;
        for i in 0..count {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
        }
        painter.add(mesh);

        // The outline, only where the band ends.
        let line = |points: Vec<Pos2>| {
            let x = points.iter().map(|p| p.x).sum::<f32>() / points.len() as f32;
            if glow > 0.0 {
                let halo = edge(x).gamma_multiply(0.35 * glow);
                painter.line(points.clone(), egui::Stroke::new(1.0 + 6.0 * glow, halo));
            }
            painter.line(points, egui::Stroke::new(1.25_f32, edge(x)));
        };
        let [left_top, right_top, right_bottom, left_bottom] = arcs;
        let side = |a: &[Pos2], b: &[Pos2]| [a, b].concat();
        line(side(&right_top, &right_bottom));
        line(side(&left_bottom, &left_top));
        for (open, y) in [(&above, rect.top()), (&below, rect.bottom())] {
            for &(from, to) in open {
                let mut x = x_of(from) + if from == part.start { radius } else { 0.0 };
                let end = x_of(to) - if to == part.end { radius } else { 0.0 };
                // In pieces, so the colour turns along with the band.
                while x < end {
                    let next = (x + 48.0).min(end);
                    line(vec![pos2(x, y), pos2(next, y)]);
                    x = next;
                }
            }
        }
    }
    glow > 0.0
}

/// "12 lines", or "34 characters" within one line.
fn count(selected: &Selected, text: impl FnOnce() -> usize) -> String {
    let lines = selected.end_row - selected.start_row + 1;
    if lines > 1 {
        return format!("{lines} lines");
    }
    match text() {
        1 => "1 character".to_owned(),
        n => format!("{n} characters"),
    }
}

/// The label beside the end of what is marked, while the mouse marks
/// (`released` none) and shortly after. `scrolling` (-1 back, 1 forward)
/// shows an arrow. True while it is shown.
#[allow(clippy::too_many_arguments)]
pub fn draw_label(
    painter: &egui::Painter,
    area: Rect,
    cell: egui::Vec2,
    pointer: Pos2,
    selected: &Selected,
    text: impl FnOnce() -> usize,
    scrolling: i32,
    released: Option<f64>,
) -> bool {
    let since = released.unwrap_or(0.0);
    if since >= LABEL {
        return false;
    }
    let fade = ((LABEL - since) / 0.3).clamp(0.0, 1.0) as f32;
    let arrow = match scrolling {
        0 => "",
        n if n < 0 => crate::style::icon::ARROW_UP,
        _ => crate::style::icon::ARROW_DOWN,
    };
    let label = format!("{arrow} {}", count(selected, text));
    let font = egui::FontId::proportional((cell.y * 0.72).clamp(11.0, 18.0));
    let galley = painter.layout_no_wrap(label.trim().to_owned(), font, Color32::WHITE);
    let size = galley.size() + vec2(16.0, 6.0);
    // Below and right of the pointer, kept inside the pane; at the right,
    // off the text, while the view scrolls.
    let mut at = pointer + vec2(14.0, cell.y);
    if scrolling != 0 {
        at.x = area.right();
    }
    at.x = at.x.min(area.right() - size.x - 6.0).max(area.left() + 6.0);
    if at.y + size.y > area.bottom() - 4.0 {
        at.y = pointer.y.min(area.bottom()) - size.y - cell.y;
    }
    at.y = at.y.clamp(area.top() + 4.0, (area.bottom() - size.y - 4.0).max(area.top() + 4.0));
    let chip = Rect::from_min_size(at, size);
    let back = Color32::from_rgb(76, 53, 150).gamma_multiply(fade);
    let [r, g, b] = RIGHT;
    let stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(r, g, b).gamma_multiply(fade));
    painter.rect(chip, size.y / 2.0, back, stroke, egui::StrokeKind::Inside);
    let ink = Color32::WHITE.gamma_multiply(fade);
    painter.galley_with_override_text_color(at + vec2(8.0, 3.0), galley, ink);
    true
}

/// Lines a second to scroll while the mouse marks with the pointer at `y`:
/// none between `top` and `bottom`, back into the history (positive) above,
/// forward below, faster the further out.
pub fn scroll_speed(y: f32, top: f32, bottom: f32, line: f32) -> f32 {
    let out = if y < top { top - y } else { (bottom - y).min(0.0) };
    if out == 0.0 || line <= 0.0 {
        return 0.0;
    }
    out.signum() * (8.0 + 14.0 * out.abs() / line).min(150.0)
}

/// How many times faster the view scrolls after `held` seconds past the same
/// edge: normal for the first second, then doubling every second up to 16.
pub fn scroll_boost(held: f32) -> f32 {
    (held - 1.0).clamp(0.0, 4.0).exp2()
}

/// Lines the wheel scrolls in one go before the speed first doubles, and
/// between doublings.
const WHEEL_STEP: f32 = 20.0;
/// Seconds without wheel movement that end a run: longer than lifting the
/// finger for the next turn, shorter than a pause to read.
const WHEEL_PAUSE: f64 = 0.3;

/// Wheel movement one way without a pause.
#[derive(Default)]
pub struct WheelRun {
    /// Lines turned so far, before any boost; positive back into the history.
    lines: f32,
    /// When the wheel last moved.
    last: f64,
}

impl WheelRun {
    /// How many times faster to scroll the `lines` the wheel turned at `now`:
    /// normal at first, then doubling up to 16; normal again after a pause or
    /// the other way.
    pub fn boost(&mut self, lines: f32, now: f64) -> f32 {
        if lines == 0.0 {
            return 1.0;
        }
        if now - self.last > WHEEL_PAUSE || self.lines * lines < 0.0 {
            self.lines = 0.0;
        }
        self.last = now;
        let boost = scroll_boost(self.lines.abs() / WHEEL_STEP);
        self.lines += lines;
        boost
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render;
    use wharfterm_term::{SelectionKind, Terminal};

    fn marked(screen: &Terminal, rows: usize) -> Vec<(u16, u16)> {
        let (theme, (cols, _)) = (Theme::default(), screen.size());
        let row = |row| stretches(row, &render::row_runs(screen, row as u16, &theme), cols, false);
        (0..rows).flat_map(row).map(|s| (s.start, s.end)).collect()
    }

    #[test]
    fn the_band_ends_one_column_after_the_text() {
        let mut screen = Terminal::new(12, 4, 10);
        screen.feed(b"hello you\r\n\r\nab\r\nlast line");
        screen.start_selection(SelectionKind::Simple, 6, 0, false);
        screen.extend_selection(3, 3, true);
        assert_eq!(marked(&screen, 4), [(6, 10), (0, 1), (0, 3), (0, 4)]);
    }

    #[test]
    fn edges_are_only_where_the_band_ends() {
        let all = [Stretch { row: 0, start: 4, end: 10 }, Stretch { row: 1, start: 0, end: 6 }];
        assert_eq!(uncovered(&all, Some(1), 4, 10), [(6, 10)]);
        assert_eq!(uncovered(&all, Some(0), 0, 6), [(0, 4)]);
        assert_eq!(uncovered(&all, None, 4, 10), [(4, 10)]);
    }

    #[test]
    fn marking_past_an_edge_scrolls_faster_further_out() {
        let speed = |y| scroll_speed(y, 100.0, 500.0, 20.0);
        assert_eq!((speed(100.0), speed(300.0), speed(500.0)), (0.0, 0.0, 0.0));
        assert!(speed(95.0) >= 8.0 && speed(505.0) <= -8.0);
        assert!(speed(560.0) < speed(505.0) && speed(5000.0) >= -150.0);
    }

    #[test]
    fn marking_past_an_edge_speeds_up_while_held() {
        assert_eq!(
            [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 60.0].map(scroll_boost),
            [1.0, 1.0, 2.0, 4.0, 8.0, 16.0, 16.0]
        );
        assert!(scroll_boost(1.5) > 1.0 && scroll_boost(1.5) < 2.0);
    }

    #[test]
    fn the_wheel_speeds_up_until_it_pauses_or_turns() {
        let mut run = WheelRun::default();
        let mut turn = |lines: f32, now: f64| run.boost(lines, now);
        // Two lines every tenth of a second.
        let boosts: Vec<f32> = (0..60).map(|n| turn(2.0, 10.0 + f64::from(n) * 0.1)).collect();
        assert_eq!(
            [0, 10, 20, 30, 40, 50, 59].map(|n| boosts[n]),
            [1.0, 1.0, 2.0, 4.0, 8.0, 16.0, 16.0]
        );
        assert_eq!(turn(-2.0, 16.0), 1.0, "the other way");
        for n in 0..60 {
            turn(-2.0, 16.1 + f64::from(n) * 0.1);
        }
        assert_eq!(turn(0.0, 22.05), 1.0, "no movement");
        assert_eq!(turn(-2.0, 22.1), 16.0);
        assert_eq!(turn(-2.0, 22.5), 1.0, "after a pause");
    }

    #[test]
    fn marked_text_can_be_read_on_every_built_in_scheme() {
        for colors in wharfterm_core::appearance::Colors::ALL {
            for dark in [true, false] {
                let theme = Theme::pick(colors, dark);
                for own in theme.ansi.into_iter().chain([theme.foreground, theme.background]) {
                    let ink = ink(&theme, own, theme.background);
                    for end in band_colors(&theme) {
                        assert!(contrast(ink, end) >= 3.0, "{colors:?} {dark} {own:?}");
                    }
                }
            }
        }
    }
}
