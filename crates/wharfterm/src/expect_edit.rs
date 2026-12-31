//! Editing a profile's login steps: rows of "when this shows up", "send this" and "send the
//! saved password", checked when saved.

use eframe::egui;
use wharfterm_core::ExpectRule;

/// One step as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub on: String,
    pub send: String,
    pub password: bool,
}

/// Rows showing `rules`.
pub fn rows(rules: &[ExpectRule]) -> Vec<Row> {
    let row = |r: &ExpectRule| Row { on: r.on.clone(), send: r.send.clone(), password: r.password };
    rules.iter().map(row).collect()
}

/// The steps the rows describe, kept as typed. Rows left empty are dropped; a step sends
/// either a text or the saved password, not both.
pub fn rules(rows: &[Row]) -> Result<Vec<ExpectRule>, String> {
    let mut out = Vec::new();
    for row in rows {
        if row.on.is_empty() && row.send.is_empty() && !row.password {
            continue;
        }
        if row.password && !row.send.is_empty() {
            let on = row.on.trim();
            return Err(format!("The login step on \"{on}\" sends both a text and the password"));
        }
        out.push(ExpectRule { on: row.on.clone(), send: row.send.clone(), password: row.password });
    }
    Ok(out)
}

/// Draw the rows (when, send, password, a button to remove) and an "Add step" button.
pub fn show(ui: &mut egui::Ui, rows: &mut Vec<Row>) {
    let mut remove = None;
    for (index, row) in rows.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let on = egui::TextEdit::singleline(&mut row.on).hint_text("when this shows up");
            ui.add(on.desired_width(140.0));
            ui.add_enabled_ui(!row.password, |ui| {
                let send = egui::TextEdit::multiline(&mut row.send)
                    .desired_rows(1)
                    .hint_text("send this; a line end is Enter")
                    .desired_width(250.0);
                ui.add(send.code_editor());
            });
            ui.checkbox(&mut row.password, "the saved password")
                .on_hover_text("Sends the password saved in the keychain, then Enter");
            if ui.small_button("x").on_hover_text("Remove").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        rows.remove(index);
    }
    if ui.button("Add step").clicked() {
        rows.push(Row::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(on: &str, send: &str, password: bool) -> Row {
        Row { on: on.into(), send: send.into(), password }
    }

    #[test]
    fn round_trips_and_drops_empty_rows() {
        let list = vec![
            ExpectRule { on: "login: ".into(), send: "ada\n".into(), password: false },
            ExpectRule { on: "Password: ".into(), send: String::new(), password: true },
        ];
        let mut typed = rows(&list);
        typed.insert(1, Row::default());
        assert_eq!(rules(&typed).unwrap(), list);
        assert_eq!(rules(&[]).unwrap(), []);
    }

    #[test]
    fn refuses_text_and_password_together() {
        let both = [row("Password: ", "x", true)];
        let error = "The login step on \"Password:\" sends both a text and the password";
        assert_eq!(rules(&both).unwrap_err(), error);
    }
}
