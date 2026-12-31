//! The "New SSH key" window: what kind of key, where it goes and its
//! passphrase; then the line to put on the server.

use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui::{self, RichText, TextEdit};
use tokio::runtime::Handle;
use wharfterm_core::keygen::{self, Kind, Made};

use crate::cli_keygen::default_comment;
use crate::style::{self, icon};

const WIDTH: f32 = 440.0;

type Done = Result<Made, String>;

pub struct Form {
    kind: Kind,
    file: String,
    comment: String,
    passphrase: String,
    again: String,
    error: Option<String>,
    busy: bool,
    done: (mpsc::Sender<Done>, mpsc::Receiver<Done>),
    /// The key, once made: the window then shows what to do with it.
    made: Option<Made>,
    copied: bool,
}

fn default_file(kind: Kind) -> String {
    kind.default_path().map(|path| path.display().to_string()).unwrap_or_default()
}

impl Form {
    pub fn new() -> Form {
        let kind = Kind::default();
        Form {
            kind,
            file: default_file(kind),
            comment: default_comment(),
            passphrase: String::new(),
            again: String::new(),
            error: None,
            busy: false,
            done: mpsc::channel(),
            made: None,
            copied: false,
        }
    }

    #[cfg(test)]
    pub fn set_file(&mut self, file: &std::path::Path) {
        self.file = file.display().to_string();
    }

    /// Another kind of key; the file follows unless it was typed.
    fn choose(&mut self, kind: Kind) {
        if self.file == default_file(self.kind) {
            self.file = default_file(kind);
        }
        self.kind = kind;
    }

    /// Where the key goes, or what is wrong with the fields.
    fn check(&self) -> Result<PathBuf, String> {
        let file = self.file.trim();
        if file.is_empty() {
            return Err("Type the path of the key file".into());
        }
        if self.passphrase != self.again {
            return Err("The two passphrases differ".into());
        }
        let home = std::env::home_dir();
        Ok(wharfterm_core::ssh_config::expand_home(file, home.as_deref()))
    }

    /// Show the window; true once it is to be closed.
    pub fn show(&mut self, ctx: &egui::Context, runtime: &Handle) -> bool {
        if let Ok(done) = self.done.1.try_recv() {
            self.busy = false;
            match done {
                Ok(made) => {
                    self.made = Some(made);
                    self.passphrase.clear();
                    self.again.clear();
                }
                Err(e) => self.error = Some(e),
            }
        }
        let mut close = false;
        let window = egui::Window::new("New SSH key").collapsible(false).resizable(false);
        window.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
            ui.set_width(WIDTH);
            close = match self.made.clone() {
                Some(made) => self.result(ui, &made),
                None => self.fields(ui, runtime),
            };
            close |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        close
    }

    fn fields(&mut self, ui: &mut egui::Ui, runtime: &Handle) -> bool {
        let weak = style::surfaces(ui.visuals().dark_mode).weak;
        for (kind, name, about) in [
            (
                Kind::PostQuantum,
                "Post-quantum (ML-DSA + Ed25519)",
                "Cannot be forged with a quantum computer. The server needs OpenSSH 10.6 or later.",
            ),
            (Kind::Ed25519, "Ed25519", "For servers that are older: nearly every one takes it."),
        ] {
            if ui.radio(self.kind == kind, RichText::new(name).strong()).clicked() {
                self.choose(kind);
            }
            ui.indent(name, |ui| ui.label(RichText::new(about).size(11.5).color(weak)));
        }
        ui.add_space(8.0);
        egui::Grid::new("keygen-form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            let width = WIDTH - 100.0;
            let field = |text, hint: &str| {
                TextEdit::singleline(text).desired_width(width).hint_text(hint.to_owned())
            };
            ui.label("File");
            ui.add(field(&mut self.file, "~/.ssh/..."));
            ui.end_row();
            ui.label("Comment");
            ui.add(field(&mut self.comment, "to tell your keys apart"));
            ui.end_row();
            ui.label("Passphrase");
            ui.add(field(&mut self.passphrase, "empty: the file alone is enough").password(true));
            ui.end_row();
            ui.label("Again");
            ui.add(field(&mut self.again, "").password(true));
            ui.end_row();
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error.as_str());
        }
        ui.add_space(6.0);
        let mut cancel = false;
        ui.horizontal(|ui| {
            let create = egui::Button::new(format!("{}  Create key", icon::KEY));
            if ui.add_enabled(!self.busy, create).clicked() {
                self.start(ui.ctx(), runtime);
            }
            cancel = ui.button("Cancel").clicked();
            if self.busy {
                ui.spinner();
            }
        });
        cancel
    }

    /// Off the UI thread: sealing with a passphrase is slow on purpose.
    fn start(&mut self, ctx: &egui::Context, runtime: &Handle) {
        let path = match self.check() {
            Ok(path) => path,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        (self.busy, self.error) = (true, None);
        let (kind, comment) = (self.kind, self.comment.clone());
        let passphrase = self.passphrase.clone();
        let (sender, ctx) = (self.done.0.clone(), ctx.clone());
        runtime.spawn_blocking(move || {
            let made = keygen::make(&path, kind, &comment, &passphrase);
            // The window may be gone; then nobody needs the answer.
            let _ = sender.send(made.map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    fn result(&mut self, ui: &mut egui::Ui, made: &Made) -> bool {
        let accent = style::accent(ui.visuals());
        ui.label(RichText::new(format!("{}  The key is ready", icon::CHECK)).color(accent));
        ui.label(format!("Private key: {}", made.private.display()));
        ui.label(format!("Fingerprint: {}", made.fingerprint));
        ui.add_space(6.0);
        ui.label("Add this line to ~/.ssh/authorized_keys on the server:");
        // A post-quantum key is long: a few lines are shown, all is copied.
        egui::ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
            let mut line = made.line.as_str();
            let text = TextEdit::multiline(&mut line).font(egui::TextStyle::Monospace);
            ui.add(text.desired_width(WIDTH - 16.0).desired_rows(4));
        });
        ui.label("Then choose the key file in the session's settings (Use a key file).");
        ui.add_space(6.0);
        let mut close = false;
        ui.horizontal(|ui| {
            let label = if self.copied { "Copied" } else { "Copy the line" };
            if ui.button(format!("{}  {label}", icon::COPY)).clicked() {
                ui.ctx().copy_text(made.line.clone());
                self.copied = true;
            }
            close = ui.button("Close").clicked();
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_follows_the_kind_until_it_is_typed() {
        let mut form = Form::new();
        assert!(form.file.ends_with("id_mldsa44_ed25519"), "{}", form.file);
        form.choose(Kind::Ed25519);
        assert!(form.file.ends_with("id_ed25519") && !form.file.contains("mldsa"));
        form.file = "~/work".into();
        form.choose(Kind::PostQuantum);
        assert_eq!(form.file, "~/work");
        assert_eq!(form.check().unwrap(), std::env::home_dir().unwrap().join("work"));
        form.passphrase = "one".into();
        assert_eq!(form.check().unwrap_err(), "The two passphrases differ");
        form.file.clear();
        assert_eq!(form.check().unwrap_err(), "Type the path of the key file");
    }
}
