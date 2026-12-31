//! Files dragged onto the window, where winit does not report them itself
//! (Wayland): handed to egui as if it had.

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android"))))]
mod imp {
    use std::sync::mpsc::{self, Receiver};

    use eframe::egui;
    use wharfterm_drop::{Drag, Listener};

    /// Must go before the window does: it uses the window's connection.
    #[derive(Default)]
    pub struct FileDrop {
        listening: Option<(Listener, Receiver<Drag>)>,
        over: bool,
    }

    impl FileDrop {
        pub fn new(cc: &eframe::CreationContext<'_>) -> FileDrop {
            let (sender, drags) = mpsc::channel();
            let ctx = cc.egui_ctx.clone();
            let listener = wharfterm_drop::listen(cc, move |drag| {
                let _ = sender.send(drag);
                ctx.request_repaint();
            });
            FileDrop { listening: listener.map(|listener| (listener, drags)), over: false }
        }

        /// Add what happened since the last frame to egui's input.
        pub fn feed(&mut self, input: &mut egui::RawInput) {
            let Some((_, drags)) = &self.listening else { return };
            for drag in drags.try_iter() {
                self.over = drag == Drag::Over;
                if let Drag::Dropped(paths) = drag {
                    if paths.is_empty() {
                        // Something else than local files: the window says so.
                        input.dropped_files.push(egui::DroppedFile::default());
                    }
                    for path in paths {
                        let file = egui::DroppedFile { path: Some(path), ..Default::default() };
                        input.dropped_files.push(file);
                    }
                }
            }
            if self.over {
                input.hovered_files.push(egui::HoveredFile::default());
            }
        }
    }
}

#[cfg(not(all(unix, not(any(target_os = "macos", target_os = "ios", target_os = "android")))))]
mod imp {
    use eframe::egui;

    #[derive(Default)]
    pub struct FileDrop;

    impl FileDrop {
        pub fn new(_: &eframe::CreationContext<'_>) -> FileDrop {
            FileDrop
        }

        pub fn feed(&mut self, _: &mut egui::RawInput) {}
    }
}

pub use imp::FileDrop;
