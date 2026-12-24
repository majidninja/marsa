//! The system's "open file" dialog (`rfd`: the desktop portal on Linux,
//! the native dialogs on Windows and macOS), run off the UI thread; the
//! chosen file comes back tagged with the field it is for.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui;
use tokio::runtime::Handle;

use crate::profile_form;
use crate::style::icon;
use crate::tunnel_form::KeyOf;

/// The field a file is picked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// The SSH key file of the profile form.
    Key,
    /// A key file of the tunnel form.
    TunnelKey(KeyOf),
    /// The terminal font of the settings window.
    Font,
    /// The file to import sessions from.
    Import,
    /// A colour scheme file to import in the settings window.
    Scheme,
}

/// A file chosen for a field.
type Picked = (Field, PathBuf);

pub struct Picker {
    picked: (Sender<Picked>, Receiver<Picked>),
}

impl Default for Picker {
    fn default() -> Self {
        Picker { picked: mpsc::channel() }
    }
}

impl Picker {
    /// Show the dialog titled `title`, starting in `start` if given.
    pub fn pick(
        &self,
        runtime: &Handle,
        ctx: &egui::Context,
        field: Field,
        title: &str,
        start: Option<PathBuf>,
    ) {
        let sender = self.picked.0.clone();
        let ctx = ctx.clone();
        let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
        if let Some(start) = start.filter(|dir| dir.is_dir()) {
            dialog = dialog.set_directory(start);
        }
        runtime.spawn(async move {
            if let Some(file) = dialog.pick_file().await {
                let _ = sender.send((field, file.path().to_path_buf()));
                ctx.request_repaint();
            }
        });
    }

    /// The files picked since the last call.
    pub fn take(&self) -> Vec<Picked> {
        self.picked.1.try_iter().collect()
    }
}

/// `path` with the home directory written `~`, as people type it.
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A button listing the private keys in `~/.ssh`, to put one in `key`.
pub fn key_menu(ui: &mut egui::Ui, key: &mut String) {
    let pick = egui::Button::new(format!("{}  ~/.ssh", icon::KEY));
    egui::containers::menu::MenuButton::from_button(pick).ui(ui, |ui| {
        let home = std::env::home_dir();
        let keys = home.as_ref().map(|home| profile_form::private_keys(&home.join(".ssh")));
        let keys = keys.unwrap_or_default();
        if keys.is_empty() {
            ui.label("No private keys in ~/.ssh");
        }
        for path in &keys {
            let shown = tilde(path, home.as_deref());
            if ui.button(&shown).clicked() {
                *key = shown;
            }
        }
        if !key.is_empty() && ui.button("None (clear)").clicked() {
            key.clear();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_written_as_tilde() {
        let home = Path::new("/home/ada");
        assert_eq!(tilde(Path::new("/home/ada/.ssh/work"), Some(home)), "~/.ssh/work");
        assert_eq!(tilde(home, Some(home)), "~");
        assert_eq!(tilde(Path::new("/etc/keys/k"), Some(home)), "/etc/keys/k");
        assert_eq!(tilde(Path::new("/home/ada/k"), None), "/home/ada/k");
    }
}
