//! The window behind the palette's "Export profiles..." and "Import
//! profiles...": a path, a passphrase (twice for an export), and for an
//! export whether saved passwords go along. Sealing, opening and the keychain
//! run off the UI thread.

use std::io::Write;
use std::path::Path;
use std::sync::mpsc;

use eframe::egui;
use tokio::runtime::Handle;
use wharfterm_core::bundle::Contents;
use wharfterm_core::profile::ProfileFile;
use wharfterm_core::secrets::{self, KeychainStore, SecretStore};

use crate::cli_bundle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Export,
    Import,
}

/// What the window asks the app to do after a frame.
pub enum Outcome {
    /// Still open.
    Open,
    /// Closed, with a line for the sidebar if something happened.
    Closed(Option<String>),
    /// An export was opened: merge it (the window is closed), whole when
    /// the person says the file is their own. Boxed: a whole profile file
    /// is large next to the other variants.
    Import(Box<Contents>, bool),
}

/// What the work off the UI thread came back with.
type Done = Result<Finished, String>;

enum Finished {
    Exported(String),
    Opened(Box<Contents>),
}

pub struct Form {
    mode: Mode,
    file: String,
    passphrase: String,
    again: String,
    with_secrets: bool,
    /// Import: the file is the person's own (see `ProfileFile::absorb`).
    own: bool,
    error: Option<String>,
    busy: bool,
    done: (mpsc::Sender<Done>, mpsc::Receiver<Done>),
}

impl Form {
    pub fn new(mode: Mode) -> Form {
        Form {
            mode,
            file: String::new(),
            passphrase: String::new(),
            again: String::new(),
            with_secrets: false,
            own: false,
            error: None,
            busy: false,
            done: mpsc::channel(),
        }
    }

    /// What is wrong with the fields, if anything.
    fn check(&self) -> Result<(), String> {
        if self.file.trim().is_empty() {
            return Err("Type the path of the file".into());
        }
        if self.passphrase.is_empty() {
            return Err("Type the passphrase".into());
        }
        if self.mode == Mode::Export && self.passphrase != self.again {
            return Err("The two passphrases differ".into());
        }
        Ok(())
    }

    /// Show the window; `current` is called once, when an export starts.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        runtime: &Handle,
        current: impl FnOnce() -> ProfileFile,
    ) -> Outcome {
        if let Ok(done) = self.done.1.try_recv() {
            self.busy = false;
            match done {
                Ok(Finished::Exported(notice)) => return Outcome::Closed(Some(notice)),
                Ok(Finished::Opened(contents)) => return Outcome::Import(contents, self.own),
                Err(e) => self.error = Some(e),
            }
        }
        let (mut start, mut cancel) = (false, false);
        let title = match self.mode {
            Mode::Export => "Export profiles",
            Mode::Import => "Import profiles",
        };
        let window = egui::Window::new(title).collapsible(false).resizable(false);
        window.show(ctx, |ui| {
            egui::Grid::new("bundle-form").num_columns(2).show(ui, |ui| {
                ui.label("File");
                ui.add(egui::TextEdit::singleline(&mut self.file).desired_width(320.0));
                ui.end_row();
                ui.label("Passphrase");
                ui.add(egui::TextEdit::singleline(&mut self.passphrase).password(true));
                ui.end_row();
                if self.mode == Mode::Export {
                    ui.label("Again");
                    ui.add(egui::TextEdit::singleline(&mut self.again).password(true));
                    ui.end_row();
                }
            });
            if self.mode == Mode::Export {
                let label = "Include passwords saved in the system keychain";
                ui.checkbox(&mut self.with_secrets, label);
            }
            if self.mode == Mode::Import {
                ui.checkbox(&mut self.own, "I made this file myself").on_hover_text(
                    "Then it is taken whole. From someone else's file, nothing is taken that \
                     runs by itself: commands of local shells, login steps, X11 forwarding, \
                     and settings other than the looks.",
                );
            }
            if self.busy {
                ui.label("Working...");
            }
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
            }
            ui.horizontal(|ui| {
                let label = match self.mode {
                    Mode::Export => "Export",
                    Mode::Import => "Import",
                };
                start = ui.add_enabled(!self.busy, egui::Button::new(label)).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if cancel {
            return Outcome::Closed(None);
        }
        if start {
            match self.check() {
                Err(e) => self.error = Some(e),
                Ok(()) => self.start(ctx, runtime, current),
            }
        }
        Outcome::Open
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        runtime: &Handle,
        current: impl FnOnce() -> ProfileFile,
    ) {
        self.busy = true;
        self.error = None;
        let path = std::path::PathBuf::from(self.file.trim());
        let passphrase = self.passphrase.clone();
        let sender = self.done.0.clone();
        let ctx = ctx.clone();
        let work: Box<dyn FnOnce() -> Done + Send> = match self.mode {
            Mode::Export => {
                let profiles = current();
                let with_secrets = self.with_secrets;
                Box::new(move || {
                    let store = KeychainStore::new();
                    let store = with_secrets.then_some(&store as &dyn SecretStore);
                    export(&path, &passphrase, profiles, store).map(Finished::Exported)
                })
            }
            Mode::Import => {
                Box::new(move || open(&path, &passphrase).map(|c| Finished::Opened(Box::new(c))))
            }
        };
        runtime.spawn_blocking(move || {
            // The window may be gone; then nobody needs the answer.
            _ = sender.send(work());
            ctx.request_repaint();
        });
    }
}

/// Seal `profiles` (and the saved secrets of its profiles, when `store` is
/// given) into a new file at `path`; never over an existing one.
fn export(
    path: &Path,
    passphrase: &str,
    profiles: ProfileFile,
    store: Option<&dyn SecretStore>,
) -> Result<String, String> {
    let secrets = match store {
        Some(store) => {
            let names = profiles.profiles.iter().map(|p| p.name.as_str());
            secrets::export(store, names).map_err(|e| format!("Saved passwords: {e}"))?
        }
        None => Vec::new(),
    };
    let what = match store {
        Some(_) => format!("{} saved passwords", secrets.len()),
        None => "no saved passwords".to_string(),
    };
    let count = profiles.profiles.len();
    let sealed = cli_bundle::seal(&Contents { file: profiles, secrets }, passphrase)
        .map_err(|e| e.to_string())?;
    wharfterm_core::private::create_new(path)
        .and_then(|mut out| out.write_all(&sealed))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(format!("Exported {count} profiles ({what}) to {}", path.display()))
}

/// The contents of the export at `path`.
fn open(path: &Path, passphrase: &str) -> Result<Contents, String> {
    let sealed = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    cli_bundle::open(&sealed, passphrase)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wharfterm_core::secrets::{MemoryStore, Secret, SecretKind};

    #[test]
    fn the_form_checks_its_fields() {
        let mut form = Form::new(Mode::Export);
        assert_eq!(form.check().unwrap_err(), "Type the path of the file");
        form.file = "out.bundle".into();
        assert_eq!(form.check().unwrap_err(), "Type the passphrase");
        form.passphrase = "one".into();
        assert_eq!(form.check().unwrap_err(), "The two passphrases differ");
        form.again = "one".into();
        assert_eq!(form.check(), Ok(()));
        let mut import = Form::new(Mode::Import);
        import.file = "in.bundle".into();
        import.passphrase = "one".into();
        assert_eq!(import.check(), Ok(()));
    }

    #[test]
    fn export_then_open_with_secrets_and_no_overwrite() {
        let dir =
            std::env::temp_dir().join(format!("wharfterm-bundle-view-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.bundle");
        _ = std::fs::remove_file(&path);
        let profiles = ProfileFile::parse(
            "[[profile]]\nname = \"db\"\nprotocol = \"tcp\"\nhost = \"db.lan\"\nport = 5432\n",
        )
        .unwrap();
        let store = MemoryStore::new();
        store.set("db", SecretKind::Password, Secret::new("pw")).unwrap();

        let notice = export(&path, "pass", profiles.clone(), Some(&store)).unwrap();
        assert!(notice.starts_with("Exported 1 profiles (1 saved passwords) to "), "{notice}");
        let again = export(&path, "pass", profiles.clone(), None).unwrap_err();
        assert!(again.starts_with(&path.display().to_string()), "{again}");

        let contents = open(&path, "pass").unwrap();
        assert_eq!(contents.file, profiles);
        assert_eq!(contents.secrets.len(), 1);
        assert!(open(&path, "wrong").unwrap_err().contains("wrong passphrase"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
