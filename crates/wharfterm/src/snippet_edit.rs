//! Editing a list of snippets: rows of name and text, checked when saved.

use eframe::egui;
use wharfterm_core::Snippet;

/// One snippet as typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub text: String,
}

/// Rows showing `snippets`.
pub fn rows(snippets: &[Snippet]) -> Vec<Row> {
    snippets.iter().map(|s| Row { name: s.name.clone(), text: s.text.clone() }).collect()
}

/// The snippets the rows describe. Rows left empty are dropped; a name needs a text and a
/// text a name, and no two snippets share a name. Names are trimmed, texts kept as typed.
pub fn snippets(rows: &[Row]) -> Result<Vec<Snippet>, String> {
    let mut out: Vec<Snippet> = Vec::new();
    for row in rows {
        let name = row.name.trim();
        match (name.is_empty(), row.text.is_empty()) {
            (true, true) => continue,
            (true, false) => return Err("A snippet has no name".into()),
            (false, true) => return Err(format!("Snippet \"{name}\" has no text")),
            (false, false) => {}
        }
        if out.iter().any(|s| s.name == name) {
            return Err(format!("Two snippets are called \"{name}\""));
        }
        out.push(Snippet { name: name.to_owned(), text: row.text.clone() });
    }
    Ok(out)
}

/// The text of a snippet replaying `typed` (bytes a pane was sent): Enter (`\r`) becomes a
/// line end, which a snippet sends as Enter again.
pub fn recorded(typed: &[u8]) -> String {
    String::from_utf8_lossy(typed).replace('\r', "\n")
}

/// Draw the rows (name, text, a button to remove) and an "Add snippet" button.
pub fn show(ui: &mut egui::Ui, rows: &mut Vec<Row>) {
    let mut remove = None;
    for (index, row) in rows.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let name = egui::TextEdit::singleline(&mut row.name).hint_text("name");
            ui.add(name.desired_width(120.0));
            let text = egui::TextEdit::multiline(&mut row.text)
                .desired_rows(1)
                .hint_text("text; a line end is Enter");
            ui.add(text.code_editor());
            if ui.small_button("x").on_hover_text("Remove").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        rows.remove(index);
    }
    if ui.button("Add snippet").clicked() {
        rows.push(Row::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, text: &str) -> Row {
        Row { name: name.into(), text: text.into() }
    }

    #[test]
    fn round_trips_and_drops_empty_rows() {
        let list = vec![
            Snippet { name: "disk".into(), text: "df -h\n".into() },
            Snippet { name: "logs".into(), text: " tail -f x ".into() },
        ];
        let mut typed = rows(&list);
        typed.insert(1, Row::default());
        assert_eq!(snippets(&typed).unwrap(), list);
        assert_eq!(snippets(&[row("  up ", "uptime")]).unwrap()[0].name, "up");
        assert_eq!(snippets(&[]).unwrap(), []);
    }

    #[test]
    fn a_recording_replays_the_same_bytes() {
        let typed = b"cd /tmp\rls -l\x1b[A\r\x03";
        let text = recorded(typed);
        assert_eq!(text, "cd /tmp\nls -l\x1b[A\n\x03");
        assert_eq!(Snippet { name: "m".into(), text }.bytes(), typed);
    }

    #[test]
    fn refuses_half_rows_and_twins() {
        assert_eq!(snippets(&[row(" ", "ls")]).unwrap_err(), "A snippet has no name");
        assert_eq!(snippets(&[row("x", "")]).unwrap_err(), "Snippet \"x\" has no text");
        let twins = [row("a", "1"), row("a ", "2")];
        assert_eq!(snippets(&twins).unwrap_err(), "Two snippets are called \"a\"");
    }
}
