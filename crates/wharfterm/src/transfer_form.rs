//! The small window that starts a file transfer in a tab (XMODEM/YMODEM)
//! and then shows how it goes, with Cancel.

use std::path::PathBuf;

use eframe::egui;

use crate::file_transfer::Job;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    XmodemSend,
    YmodemSend,
    YmodemReceive,
    ZmodemSend,
    ZmodemReceive,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::XmodemSend,
        Kind::YmodemSend,
        Kind::YmodemReceive,
        Kind::ZmodemSend,
        Kind::ZmodemReceive,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Kind::XmodemSend => "Send a file (XMODEM)",
            Kind::YmodemSend => "Send files (YMODEM)",
            Kind::YmodemReceive => "Receive files (YMODEM)",
            Kind::ZmodemSend => "Send files (ZMODEM)",
            Kind::ZmodemReceive => "Receive files (ZMODEM)",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Kind::XmodemSend => "File to send. Start the receiver first (e.g. `rx name`).",
            Kind::YmodemSend => "Files to send, one per line. Start the receiver first (`rb`).",
            Kind::YmodemReceive => "Folder to save into. Start the sender first (`sb files`).",
            Kind::ZmodemSend => "Files to send, one per line. Start the receiver first (`rz`).",
            Kind::ZmodemReceive => "Folder to save into. Start the sender first (`sz files`).",
        }
    }

    /// Whether the path field takes several lines (files to send).
    fn many(self) -> bool {
        matches!(self, Kind::YmodemSend | Kind::ZmodemSend)
    }
}

/// What the window asks the window's owner to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Run this job in the form's tab.
    Start(Job),
    /// Stop the running transfer.
    Cancel,
    /// The form is done: drop it.
    Close,
}

pub struct TransferForm {
    /// The tab the transfer runs in.
    pub tab: usize,
    kind: Kind,
    path: String,
    error: Option<String>,
    started: bool,
    /// The far side started it (`sz`): said above the field.
    offered: bool,
}

impl TransferForm {
    pub fn new(tab: usize, kind: Kind) -> TransferForm {
        let path = match kind {
            Kind::YmodemReceive | Kind::ZmodemReceive => {
                let folder = crate::file_transfer::download_folder();
                folder.map(|dir| dir.display().to_string()).unwrap_or_default()
            }
            Kind::XmodemSend | Kind::YmodemSend | Kind::ZmodemSend => String::new(),
        };
        TransferForm { tab, kind, path, error: None, started: false, offered: false }
    }

    /// The form for files a program on the far side offers (`sz`): nothing
    /// is received before the person presses Start. Any output can start
    /// such an offer, a file shown with `cat` too.
    pub fn offered(tab: usize) -> TransferForm {
        TransferForm { offered: true, ..TransferForm::new(tab, Kind::ZmodemReceive) }
    }

    /// The job the typed path(s) ask for, or what is wrong with them.
    pub fn job(&self) -> Result<Job, String> {
        let paths: Vec<PathBuf> = self
            .path
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect();
        match (self.kind, paths.as_slice()) {
            (_, []) => Err("Type a path first".to_owned()),
            (Kind::XmodemSend, [path]) => Ok(Job::XmodemSend(path.clone())),
            (Kind::XmodemSend, _) => {
                Err("XMODEM sends one file: use YMODEM for several".to_owned())
            }
            (Kind::YmodemSend, _) => Ok(Job::YmodemSend(paths)),
            (Kind::YmodemReceive, [folder]) if folder.is_dir() => {
                Ok(Job::YmodemReceive(folder.clone()))
            }
            (Kind::ZmodemSend, _) => Ok(Job::ZmodemSend(paths)),
            (Kind::ZmodemReceive, [folder]) if folder.is_dir() => {
                Ok(Job::ZmodemReceive(folder.clone()))
            }
            (Kind::YmodemReceive | Kind::ZmodemReceive, _) => {
                Err("Type one existing folder".to_owned())
            }
        }
    }

    /// Draw the form, or the status of its transfer while `running` (the
    /// pane's transfer line) is set.
    pub fn show(&mut self, ctx: &egui::Context, running: Option<String>) -> Option<Outcome> {
        if self.started && running.is_none() {
            return Some(Outcome::Close);
        }
        let mut outcome = None;
        egui::Window::new(self.kind.title()).collapsible(false).resizable(false).show(ctx, |ui| {
            if let Some(line) = running {
                ui.label(line);
                if ui.button("Cancel").clicked() {
                    outcome = Some(Outcome::Cancel);
                }
                return;
            }
            if self.offered {
                ui.label(
                    "The other side offers files (sz). Close this if you did not ask for them.",
                );
            }
            ui.label(self.kind.hint());
            let field = if self.kind.many() {
                egui::TextEdit::multiline(&mut self.path).desired_rows(3)
            } else {
                egui::TextEdit::singleline(&mut self.path)
            };
            ui.add(field.desired_width(360.0));
            if let Some(error) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Start").clicked() {
                    match self.job() {
                        Ok(job) => outcome = Some(Outcome::Start(job)),
                        Err(why) => self.error = Some(why),
                    }
                }
                if ui.button("Close").clicked() {
                    outcome = Some(Outcome::Close);
                }
            });
        });
        if matches!(outcome, Some(Outcome::Start(_))) {
            self.started = true;
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(kind: Kind, path: &str) -> TransferForm {
        TransferForm { path: path.to_owned(), ..TransferForm::new(0, kind) }
    }

    #[test]
    fn typed_paths_become_jobs() {
        let one = form(Kind::XmodemSend, " a.bin \n");
        assert_eq!(one.job(), Ok(Job::XmodemSend("a.bin".into())));
        assert!(form(Kind::XmodemSend, "a\nb").job().is_err());
        assert!(form(Kind::YmodemSend, "  \n").job().is_err());
        let two = form(Kind::YmodemSend, "a\n\nb");
        assert_eq!(two.job(), Ok(Job::YmodemSend(vec!["a".into(), "b".into()])));
        let temp = std::env::temp_dir();
        let folder = form(Kind::YmodemReceive, &temp.display().to_string());
        assert_eq!(folder.job(), Ok(Job::YmodemReceive(temp.clone())));
        let missing = temp.join("wharfterm-no-such-folder");
        assert!(form(Kind::YmodemReceive, &missing.display().to_string()).job().is_err());
        let z = form(Kind::ZmodemSend, "a\nb");
        assert_eq!(z.job(), Ok(Job::ZmodemSend(vec!["a".into(), "b".into()])));
        let into = form(Kind::ZmodemReceive, &temp.display().to_string());
        assert_eq!(into.job(), Ok(Job::ZmodemReceive(temp.clone())));
        assert!(form(Kind::ZmodemReceive, &missing.display().to_string()).job().is_err());
    }
}
