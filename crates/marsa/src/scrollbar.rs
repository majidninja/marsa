//! The thin scrollbar at the right of each pane: where the view is in the
//! history, dragged or clicked to scroll. Its strip is kept out of the text
//! so it never covers the last column.

use eframe::egui;

/// Width of the strip beside the text.
pub const WIDTH: f32 = 10.0;
/// The thumb's width, and with the pointer over the strip.
const THIN: f32 = 4.0;
const WIDE: f32 = 8.0;
/// The thumb is never shorter than this, so it can be grabbed.
const MIN_THUMB: f32 = 24.0;

/// `rect` split into the text's part and the scrollbar's strip at its right.
pub fn split(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let width = WIDTH.min(rect.width());
    let x = rect.max.x - width;
    let text = egui::Rect::from_min_max(rect.min, egui::pos2(x, rect.max.y));
    (text, egui::Rect::from_min_max(egui::pos2(x, rect.min.y), rect.max))
}

/// The thumb on a `track` points tall, as its top and height: `rows` on
/// screen below `history` lines, scrolled back `offset` lines.
pub fn thumb(track: f32, rows: usize, history: usize, offset: usize) -> (f32, f32) {
    let total = (history + rows).max(1) as f32;
    let height = (track * rows as f32 / total).max(MIN_THUMB).min(track);
    let back = match history {
        0 => 0.0,
        _ => offset.min(history) as f32 / history as f32,
    };
    ((track - height) * (1.0 - back), height)
}

/// How far back to scroll for the thumb's middle at `y` down the track.
pub fn offset_at(y: f32, track: f32, rows: usize, history: usize) -> usize {
    let (_, height) = thumb(track, rows, history, 0);
    let room = track - height;
    if room <= 0.0 {
        return 0;
    }
    let down = ((y - height / 2.0) / room).clamp(0.0, 1.0);
    ((1.0 - down) * history as f32).round() as usize
}

/// What the strip shows and where the user moved it.
pub struct Bar {
    pub rows: usize,
    pub history: usize,
    pub offset: usize,
    /// Search matches, as parts of the way down (0 top, 1 bottom), drawn
    /// as ticks in `mark_color`.
    pub marks: Vec<f32>,
    pub mark_color: egui::Color32,
}

/// Where the tick for a mark `part` of the way down sits on a `track`
/// points tall: its top, kept inside the track.
pub fn mark_top(part: f32, track: f32) -> f32 {
    (part * track - MARK / 2.0).clamp(0.0, (track - MARK).max(0.0))
}

/// Height of a search mark's tick.
const MARK: f32 = 2.0;

/// Draw the scrollbar in `strip` (nothing without a history) and return
/// how many lines to scroll (positive: back into the history) for a drag
/// or a click on it.
pub fn show(
    ui: &egui::Ui,
    strip: egui::Rect,
    id: egui::Id,
    bar: &Bar,
    color: egui::Color32,
) -> i32 {
    if bar.history == 0 || strip.height() <= 0.0 {
        return 0;
    }
    let response = ui.interact(strip, id, egui::Sense::click_and_drag());
    let active = response.hovered() || response.dragged();
    let track = strip.height();
    let (top, height) = thumb(track, bar.rows, bar.history, bar.offset);
    let width = if active { WIDE } else { THIN };
    let x = strip.center().x;
    let thumb = egui::Rect::from_min_max(
        egui::pos2(x - width / 2.0, strip.min.y + top),
        egui::pos2(x + width / 2.0, strip.min.y + top + height),
    );
    let alpha = if active { 200 } else { 110 };
    let fill = egui::Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
    ui.painter().rect_filled(thumb, width / 2.0, fill);
    for &part in &bar.marks {
        let y = strip.min.y + mark_top(part, track);
        let tick = egui::Rect::from_min_max(
            egui::pos2(strip.min.x + 1.0, y),
            egui::pos2(strip.max.x - 1.0, y + MARK),
        );
        ui.painter().rect_filled(tick, 0.0, bar.mark_color);
    }
    let wanted = match response.interact_pointer_pos() {
        Some(pos) if response.dragged() || response.clicked() => {
            Some(offset_at(pos.y - strip.min.y, track, bar.rows, bar.history))
        }
        _ => None,
    };
    match wanted {
        Some(offset) => {
            ui.ctx().request_repaint();
            offset as i32 - bar.offset as i32
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_follows_the_view_and_stays_grabbable() {
        // At the bottom (offset 0) the thumb ends at the track's end.
        let (top, height) = thumb(500.0, 25, 75, 0);
        assert_eq!((top, height), (375.0, 125.0));
        // All the way back: at the top.
        assert_eq!(thumb(500.0, 25, 75, 75), (0.0, 125.0));
        assert_eq!(thumb(500.0, 25, 75, 999).0, 0.0);
        // A long history still leaves a thumb to grab.
        assert_eq!(thumb(500.0, 25, 100_000, 0).1, MIN_THUMB);
        assert_eq!(thumb(10.0, 25, 100_000, 0).1, 10.0);
        // No history: the whole track.
        assert_eq!(thumb(500.0, 25, 0, 0), (0.0, 500.0));
    }

    #[test]
    fn dragging_the_thumb_picks_the_line() {
        // The thumb's middle at the bottom: no scrolling; at the top: all.
        assert_eq!(offset_at(500.0, 500.0, 25, 75), 0);
        assert_eq!(offset_at(0.0, 500.0, 25, 75), 75);
        assert_eq!(offset_at(250.0, 500.0, 25, 75), 38);
        for offset in [0, 10, 40, 75] {
            let (top, height) = thumb(500.0, 25, 75, offset);
            assert_eq!(offset_at(top + height / 2.0, 500.0, 25, 75), offset);
        }
        assert_eq!(offset_at(100.0, 500.0, 25, 0), 0);
    }

    #[test]
    fn search_marks_sit_where_their_lines_are_and_inside_the_track() {
        assert_eq!(mark_top(0.5, 400.0), 199.0);
        assert_eq!(mark_top(0.0, 400.0), 0.0);
        assert_eq!(mark_top(1.0, 400.0), 398.0);
        assert_eq!(mark_top(0.5, 1.0), 0.0);
    }

    #[test]
    fn the_strip_is_taken_from_the_right() {
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 400.0));
        let (text, strip) = split(rect);
        assert_eq!(text.width() + strip.width(), 800.0);
        assert_eq!((strip.width(), strip.max, text.min), (WIDTH, rect.max, rect.min));
    }
}
