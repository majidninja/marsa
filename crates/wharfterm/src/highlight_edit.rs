//! Editing the highlight rules: rows of text, case, colour and notify, checked when saved.

use eframe::egui;
use wharfterm_core::highlight::{Color, Highlight};

/// The colour a new row starts with: a dark red that keeps light text readable.
const NEW_COLOR: [u8; 3] = [0x80, 0x20, 0x20];

/// One rule as edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub text: String,
    pub ignore_case: bool,
    /// Whether the text is coloured, and in which colour.
    pub colored: bool,
    pub color: [u8; 3],
    pub notify: bool,
}

impl Default for Row {
    fn default() -> Row {
        Row {
            text: String::new(),
            ignore_case: true,
            colored: true,
            color: NEW_COLOR,
            notify: false,
        }
    }
}

/// Rows showing `rules`.
pub fn rows(rules: &[Highlight]) -> Vec<Row> {
    let row = |rule: &Highlight| Row {
        text: rule.text.clone(),
        ignore_case: rule.ignore_case,
        colored: rule.color.is_some(),
        color: rule.color.map_or(NEW_COLOR, |color| color.0),
        notify: rule.notify,
    };
    rules.iter().map(row).collect()
}

/// Rows showing `rules`, plus a new row for `text` (the terminal's selection, from
/// "Highlight Text..."), unless a rule for it is already there.
pub fn rows_with(rules: &[Highlight], text: &str) -> Vec<Row> {
    let mut rows = rows(rules);
    if !text.is_empty() && !rows.iter().any(|row| row.text == text) {
        rows.push(Row { text: text.to_owned(), ..Row::default() });
    }
    rows
}

/// Colour every occurrence of `text` in `color` (a colour dot of the terminal menu): the
/// rule for that text gets the colour, or a new rule is added. False when there is no text.
pub fn color_text(rules: &mut Vec<Highlight>, text: &str, color: [u8; 3]) -> bool {
    if text.is_empty() {
        return false;
    }
    match rules.iter_mut().find(|rule| rule.text == text) {
        Some(rule) => rule.color = Some(Color(color)),
        None => rules.push(Highlight {
            text: text.to_owned(),
            ignore_case: false,
            color: Some(Color(color)),
            notify: false,
        }),
    }
    true
}

/// The rules the rows describe. Rows without text are dropped; a rule must colour its text,
/// notify, or both.
pub fn rules(rows: &[Row]) -> Result<Vec<Highlight>, String> {
    let mut out = Vec::new();
    for row in rows.iter().filter(|row| !row.text.is_empty()) {
        if !row.colored && !row.notify {
            return Err(format!("The rule for \"{}\" neither colours nor notifies", row.text));
        }
        out.push(Highlight {
            text: row.text.clone(),
            ignore_case: row.ignore_case,
            color: row.colored.then_some(Color(row.color)),
            notify: row.notify,
        });
    }
    Ok(out)
}

/// Draw the rows and an "Add rule" button.
pub fn show(ui: &mut egui::Ui, rows: &mut Vec<Row>) {
    let mut remove = None;
    for (index, row) in rows.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let text = egui::TextEdit::singleline(&mut row.text).hint_text("text to find");
            ui.add(text.desired_width(160.0));
            ui.checkbox(&mut row.ignore_case, "any case");
            ui.checkbox(&mut row.colored, "colour");
            ui.add_enabled_ui(row.colored, |ui| ui.color_edit_button_srgb(&mut row.color));
            ui.checkbox(&mut row.notify, "notify")
                .on_hover_text("Ask for attention when the text arrives");
            if ui.small_button("x").on_hover_text("Remove").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        rows.remove(index);
    }
    if ui.button("Add rule").clicked() {
        rows.push(Row::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_dots_add_or_recolour_a_rule() {
        let mut rules = Vec::new();
        assert!(!color_text(&mut rules, "", [1, 2, 3]));
        assert!(color_text(&mut rules, "ERROR", [1, 2, 3]));
        assert!(color_text(&mut rules, "ERROR", [4, 5, 6]));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].color, Some(Color([4, 5, 6])));
        assert!(!rules[0].ignore_case && !rules[0].notify);
        // "Highlight Text..." adds a row for new text only.
        assert_eq!(rows_with(&rules, "ERROR").len(), 1);
        let rows = rows_with(&rules, "warn");
        assert_eq!((rows.len(), rows[1].text.as_str()), (2, "warn"));
    }

    #[test]
    fn round_trips_and_drops_empty_rows() {
        let list = vec![
            Highlight {
                text: "error".into(),
                ignore_case: true,
                color: Some(Color([255, 0, 0])),
                notify: false,
            },
            Highlight { text: "DONE".into(), ignore_case: false, color: None, notify: true },
        ];
        let mut typed = rows(&list);
        typed.insert(1, Row::default());
        assert_eq!(rules(&typed).unwrap(), list);
        assert_eq!(typed[2].color, NEW_COLOR, "a rule without colour shows the default one");
    }

    #[test]
    fn a_rule_must_do_something() {
        let idle = Row { colored: false, notify: false, text: "x".into(), ..Row::default() };
        assert_eq!(rules(&[idle]).unwrap_err(), "The rule for \"x\" neither colours nor notifies");
    }
}
