//! The SFTP side panel in the window: logs in with the tab's SSH target off
//! the UI thread, lists remote directories there too, and draws the
//! [`Browser`] model.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui;
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use wharfterm_core::local_name::plain;
use wharfterm_core::sftp::{Entry, EntryKind, Sftp};
use wharfterm_core::transport::ssh as transport;

use crate::dialogs::Asker;
use crate::pane::WorkingDir;
use crate::remote_edit::{self, Edit};
use crate::sftp_panel::{self, Browser, ListKey, SortBy, human_size};
use crate::ssh;
use crate::style::{self, icon};
use crate::transfer_conflict::{self, Choice, Conflicts, Planned};
use crate::transfer_queue::{Job, Queue, State, Way};

/// Where SFTP for an SSH session logs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpSource {
    /// `[user@]host[:port]`.
    pub target: String,
    /// The profile's jump hosts and proxy, if it names its own.
    pub route: ssh::Route,
    /// The saved profile whose secrets are in the keychain.
    pub profile: Option<String>,
}

/// An answer from the async runtime.
enum Reply {
    Connected(Result<Sftp, String>),
    /// A local folder chosen to download these into.
    DownloadInto(PathBuf, Vec<Item>),
    /// Local files or a folder chosen to upload.
    UploadPicked(Vec<PathBuf>),
    /// The files found under what was chosen, or why the search stopped.
    Expanded {
        jobs: Vec<Planned>,
        error: Option<String>,
    },
    /// A rename, delete or new folder ended.
    Changed(Result<(), String>),
    Listed {
        dir: String,
        result: Result<(String, Vec<Entry>), String>,
    },
    /// Bytes copied so far by transfer job `id`.
    Progress {
        id: u64,
        done: u64,
        total: u64,
    },
    /// Transfer job `id` ended.
    Finished {
        id: u64,
        result: Result<(), String>,
    },
    /// News from edit `id`.
    Edit {
        id: u64,
        edit: Edit,
    },
}

/// A remote file being edited in a local program.
struct Editing {
    id: u64,
    name: String,
    status: String,
    task: AbortHandle,
}

/// How many transfers run at once over the one SFTP connection.
const PARALLEL: usize = 2;

/// Height of a row in the listing, in points.
const ROW_HEIGHT: f32 = 24.0;

/// Width of the check box column at the left of each row, in points.
const CHECK_WIDTH: f32 = 22.0;

/// The panel: its connection, what it shows and what is under way.
pub struct SftpView {
    /// What it is connected to, for the heading.
    pub title: String,
    browser: Browser,
    sftp: Option<Arc<Sftp>>,
    /// "Connecting..." or why the connection failed.
    status: Option<String>,
    /// The local folder the last download went to.
    download_dir: Option<PathBuf>,
    /// A question or name being typed above the list.
    asking: Option<Asking>,
    /// Files whose target exists, waiting for Overwrite / Skip / Rename.
    conflicts: Conflicts,
    /// "Do the same for the others" is ticked.
    conflict_all: bool,
    /// Selected rows being dragged onto a folder.
    moving: Option<Vec<Item>>,
    /// The parent folders' crumbs this frame: where rows can be dropped.
    crumb_targets: Vec<(egui::Rect, String)>,
    queue: Queue,
    /// The tasks of the running transfers, to stop them.
    tasks: HashMap<u64, AbortHandle>,
    /// Why the last transfer could not be queued.
    message: Option<String>,
    edits: Vec<Editing>,
    next_edit: u64,
    /// The shell of the pane the panel was opened from, to follow.
    shell: Option<WorkingDir>,
    follow: Follow,
    /// The shell is on this server now (not on one gone on to with `ssh`).
    pub following: bool,
    /// After a failed login, offer to try again with questions.
    pub can_log_in: bool,
    /// "Log in" was pressed.
    log_in: bool,
    /// The list was clicked last (not something else): it keeps the keys.
    list_focus: bool,
    /// The list's keys ([`sftp_panel::list_key`]) go to the list, not to
    /// the terminal: the pointer is over it or it has the focus.
    keys: bool,
    /// Scroll the cursor's row into view (it moved by keyboard).
    reveal: bool,
    replies: (Sender<Reply>, Receiver<Reply>),
    runtime: Handle,
    /// Wakes the window up when an answer arrives.
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl SftpView {
    /// Start logging in to SSH `source` for SFTP on `runtime`. Questions go
    /// to `asker`.
    pub fn connect(
        runtime: &Handle,
        source: SftpSource,
        asker: Asker,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> SftpView {
        let title = source.target.clone();
        let opening = async move {
            let SftpSource { target, route, profile } = source;
            ssh::sftp(&target, &route, profile.as_deref(), &asker).await
        };
        SftpView::opening(runtime, title, opening, wake)
    }

    /// SFTP over a connection already logged in (an SSH tab's): nothing
    /// is asked again.
    pub fn over(
        runtime: &Handle,
        title: String,
        connection: Arc<transport::Connection>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> SftpView {
        let opening = async move { connection.sftp().await.map_err(|e| e.to_string()) };
        SftpView::opening(runtime, title, opening, wake)
    }

    pub(crate) fn opening(
        runtime: &Handle,
        title: String,
        opening: impl Future<Output = Result<Sftp, String>> + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> SftpView {
        let replies = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let (sender, notify) = (replies.0.clone(), wake.clone());
        runtime.spawn(async move {
            let _ = sender.send(Reply::Connected(opening.await));
            notify();
        });
        SftpView {
            title,
            browser: Browser::default(),
            sftp: None,
            status: Some("Connecting...".to_owned()),
            download_dir: None,
            asking: None,
            conflicts: Conflicts::default(),
            conflict_all: false,
            moving: None,
            crumb_targets: Vec::new(),
            queue: Queue::new(PARALLEL),
            tasks: HashMap::new(),
            message: None,
            edits: Vec::new(),
            next_edit: 0,
            shell: None,
            follow: Follow { on: true, last: None },
            following: true,
            can_log_in: false,
            log_in: false,
            list_focus: false,
            keys: false,
            reveal: false,
            replies,
            runtime: runtime.clone(),
            wake,
        }
    }

    /// Follow the working directory of this shell (while "Follow shell" is
    /// ticked, the default).
    pub fn with_shell(mut self, shell: WorkingDir) -> SftpView {
        self.shell = Some(shell);
        self
    }

    /// Follow the shell `before` followed until now: it moved on to this
    /// server. The directory it was last in is of the other one.
    pub fn with_shell_of(mut self, before: &SftpView) -> SftpView {
        self.shell = before.shell.clone();
        self.follow = Follow { on: before.follow.on, last: before.follow.last.clone() };
        self
    }

    /// Something is under way that closing would stop.
    pub fn busy(&self) -> bool {
        let under_way = |job: &Job| !matches!(job.state, State::Done | State::Failed(_));
        self.queue.jobs().iter().any(under_way)
            || !self.edits.is_empty()
            || self.conflicts.question().is_some()
    }

    /// Files can be listed and copied.
    pub fn is_ready(&self) -> bool {
        self.sftp.is_some() && self.status.is_none()
    }

    /// Whether "Log in" was pressed since the last call.
    pub fn take_log_in(&mut self) -> bool {
        std::mem::take(&mut self.log_in)
    }

    /// Open the shell's directory if it changed since the last look.
    fn follow_shell(&mut self) {
        if self.sftp.is_none() || !self.following {
            return;
        }
        let dir = self.shell.as_ref().and_then(WorkingDir::get);
        if let Some(dir) = self.follow.next(dir) {
            let dir = self.browser.go(dir);
            self.list(dir);
        }
    }

    /// Take in the answers that arrived.
    pub fn poll(&mut self) {
        while let Ok(reply) = self.replies.1.try_recv() {
            match reply {
                Reply::DownloadInto(folder, items) => self.download(folder, items),
                Reply::UploadPicked(paths) => self.upload(paths),
                Reply::Expanded { jobs, error } => {
                    let count = jobs.len();
                    for (way, local, remote) in self.conflicts.take(jobs) {
                        self.queue.add(way, local, remote);
                    }
                    self.message = match error {
                        Some(e) => Some(e),
                        None if count == 0 => Some("Nothing to copy: the folders are empty".into()),
                        None => None,
                    };
                }
                Reply::Changed(result) => {
                    self.message = result.err();
                    self.refresh();
                }
                Reply::Connected(Ok(sftp)) => {
                    self.sftp = Some(Arc::new(sftp));
                    self.status = None;
                    let dir = self.browser.go(".".to_owned());
                    self.list(dir);
                }
                Reply::Connected(Err(e)) => self.status = Some(e),
                Reply::Listed { dir, result } => self.browser.listed(&dir, result),
                Reply::Progress { id, done, total } => self.queue.progress(id, done, total),
                Reply::Finished { id, result } => {
                    self.tasks.remove(&id);
                    let uploaded = result.is_ok()
                        && self.queue.job(id).is_some_and(|job| {
                            job.way == Way::Upload && job.state == State::Running
                        });
                    self.queue.finished(id, result);
                    if uploaded && self.browser.loading.is_none() {
                        let dir = self.browser.go(self.browser.dir.clone());
                        self.list(dir);
                    }
                }
                Reply::Edit { id, edit } => {
                    if let Some(editing) = self.edits.iter_mut().find(|e| e.id == id) {
                        editing.status = edit_text(&edit);
                    }
                }
            }
        }
        self.follow_shell();
        self.start_jobs();
    }

    /// Start the transfers the queue has room for.
    fn start_jobs(&mut self) {
        let Some(sftp) = &self.sftp else { return };
        for job in self.queue.start_next() {
            let (sender, wake, sftp) = (self.replies.0.clone(), self.wake.clone(), sftp.clone());
            let id = job.id;
            let task = self.runtime.spawn(async move {
                let (progress_sender, progress_wake) = (sender.clone(), wake.clone());
                let progress = move |done, total| {
                    let _ = progress_sender.send(Reply::Progress { id, done, total });
                    progress_wake();
                };
                let result = run_job(&sftp, job, progress).await.map_err(|e| e.to_string());
                let _ = sender.send(Reply::Finished { id, result });
                wake();
            });
            self.tasks.insert(id, task.abort_handle());
        }
    }

    /// Stop the task of job `id`, if it runs.
    fn stop(&mut self, id: u64) {
        if let Some(task) = self.tasks.remove(&id) {
            task.abort();
        }
    }

    /// The selected entries, captured when an action starts.
    fn chosen(&self) -> Vec<Item> {
        let chosen = self.browser.chosen().into_iter();
        chosen
            .map(|(path, entry)| Item { path, name: entry.name.clone(), kind: entry.kind })
            .collect()
    }

    /// The selected entry if it is the only one and not a folder: its
    /// remote path and name.
    fn selected_file(&self) -> Option<(String, String)> {
        match self.chosen().as_slice() {
            [item] if item.kind != EntryKind::Dir => Some((item.path.clone(), item.name.clone())),
            _ => None,
        }
    }

    /// Ask for a local folder, then download `items` into it.
    fn ask_download(&self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        let start = self.download_dir.clone().or_else(default_download_dir);
        let mut dialog = rfd::AsyncFileDialog::new().set_title("Download into folder");
        if let Some(start) = start {
            dialog = dialog.set_directory(start);
        }
        self.runtime.spawn(async move {
            if let Some(folder) = dialog.pick_folder().await {
                let _ = sender.send(Reply::DownloadInto(folder.path().to_path_buf(), items));
                wake();
            }
        });
    }

    /// Ask for local files (`folder`: one folder) to upload into the
    /// directory shown.
    fn ask_upload(&self, folder: bool) {
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        let dialog = rfd::AsyncFileDialog::new();
        self.runtime.spawn(async move {
            let picked: Vec<PathBuf> = if folder {
                let dialog = dialog.set_title("Upload a folder");
                dialog.pick_folder().await.into_iter().map(|f| f.path().to_path_buf()).collect()
            } else {
                let files = dialog.set_title("Upload files").pick_files().await;
                files.unwrap_or_default().iter().map(|f| f.path().to_path_buf()).collect()
            };
            if !picked.is_empty() {
                let _ = sender.send(Reply::UploadPicked(picked));
                wake();
            }
        });
    }

    /// Find every file under `items` (folders are walked, and made on this
    /// machine) and queue their downloads into `folder`.
    fn download(&mut self, folder: PathBuf, items: Vec<Item>) {
        let Some(sftp) = self.sftp.clone() else { return };
        self.download_dir = Some(folder.clone());
        self.message = Some("Looking for the files to download...".to_owned());
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        self.runtime.spawn(async move {
            let (jobs, error) = expand_download(&sftp, &folder, items).await;
            let _ = sender.send(Reply::Expanded { jobs, error });
            wake();
        });
    }

    /// Queue uploads of local files and folders (walked, and made on the
    /// server) into the directory shown.
    fn upload(&mut self, locals: Vec<PathBuf>) {
        let Some(sftp) = self.sftp.clone() else { return };
        self.message = Some("Looking for the files to upload...".to_owned());
        let dir = self.browser.dir.clone();
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        self.runtime.spawn(async move {
            let (jobs, error) = expand_upload(&sftp, &dir, locals).await;
            let _ = sender.send(Reply::Expanded { jobs, error });
            wake();
        });
    }

    /// Make a change on the server off the UI thread, then list the
    /// directory again.
    fn change(&mut self, change: Change) {
        let Some(sftp) = self.sftp.clone() else { return };
        self.message = Some(change.doing());
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        self.runtime.spawn(async move {
            let result = change.apply(&sftp).await.map_err(|e| e.to_string());
            let _ = sender.send(Reply::Changed(result));
            wake();
        });
    }

    /// Edit the selected file in the desktop's program for it, uploading
    /// each save, until stopped.
    fn edit(&mut self) {
        let (Some(sftp), Some((remote, name))) = (self.sftp.clone(), self.selected_file()) else {
            return;
        };
        let id = self.next_edit;
        self.next_edit += 1;
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        let task = self.runtime.spawn(async move {
            let report = move |edit| {
                let _ = sender.send(Reply::Edit { id, edit });
                wake();
            };
            let Some(base) = remote_edit::folder() else {
                return report(Edit::Failed("no folder of yours for the copy".to_owned()));
            };
            let open = remote_edit::open_with_desktop;
            remote_edit::run(&*sftp, &remote, &base, open, remote_edit::LOOK_EVERY, report).await;
        });
        let status = "downloading...".to_owned();
        self.edits.push(Editing { id, name, status, task: task.abort_handle() });
    }

    /// The files being edited, each with a Stop button.
    fn editing(&mut self, ui: &mut egui::Ui) {
        let mut stop = None;
        for editing in &self.edits {
            ui.horizontal(|ui| {
                if ui.small_button("Stop").on_hover_text("Stop uploading saves").clicked() {
                    stop = Some(editing.id);
                }
                ui.label(format!(
                    "{}  Edit {}: {}",
                    icon::PENCIL_SIMPLE,
                    editing.name,
                    editing.status
                ));
            });
        }
        if let Some(id) = stop {
            self.edits.retain(|editing| {
                if editing.id == id {
                    editing.task.abort();
                }
                editing.id != id
            });
        }
    }

    /// The directory shown.
    pub fn dir(&self) -> &str {
        &self.browser.dir
    }

    /// Files dropped on the window upload into the directory shown.
    fn dropped_files(&mut self, ui: &mut egui::Ui) {
        let dropped: Vec<PathBuf> =
            ui.input(|i| i.raw.dropped_files.iter().filter_map(|file| file.path.clone()).collect());
        if !dropped.is_empty() {
            self.upload(dropped);
        }
    }

    /// The transfers, the edits and the last message, under the list.
    fn transfers(&mut self, ui: &mut egui::Ui) {
        self.editing(ui);
        if let Some(message) = &self.message {
            ui.label(egui::RichText::new(message).small());
        }
        if self.queue.jobs().is_empty() {
            return;
        }
        let mut clear = false;
        ui.horizontal(|ui| {
            style::heading(ui, &format!("Transfers ({})", self.queue.jobs().len()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let any_done = self.queue.jobs().iter().any(|job| job.state == State::Done);
                clear = ui.add_enabled(any_done, egui::Button::new("Clear finished")).clicked();
            });
        });
        let mut action = None;
        egui::ScrollArea::vertical().id_salt("transfers").max_height(150.0).show(ui, |ui| {
            for job in self.queue.jobs() {
                if let Some(chosen) = job_row(ui, job) {
                    action = Some((job.id, chosen));
                }
            }
        });
        // A paused or cancelled job's task (if it runs) is stopped.
        match action {
            Some((id, JobAction::Pause)) => {
                self.queue.pause(id);
                self.stop(id);
            }
            Some((id, JobAction::Resume)) => self.queue.resume(id),
            Some((id, JobAction::Retry)) => self.queue.retry(id),
            Some((id, JobAction::Cancel)) => {
                self.queue.cancel(id);
                self.stop(id);
            }
            None => {}
        }
        if clear {
            self.queue.clear_done();
        }
    }

    /// List `dir` (as given by the browser) off the UI thread.
    fn list(&self, dir: String) {
        let Some(sftp) = self.sftp.clone() else { return };
        let (sender, wake) = (self.replies.0.clone(), self.wake.clone());
        self.runtime.spawn(async move {
            let result = listing(&sftp, &dir).await.map_err(|e| e.to_string());
            let _ = sender.send(Reply::Listed { dir, result });
            wake();
        });
    }

    /// The browser, for pictures of the panel with a selection.
    #[cfg(test)]
    pub(crate) fn browser_mut(&mut self) -> &mut sftp_panel::Browser {
        &mut self.browser
    }

    /// Upload `locals` as if picked, for pictures of the panel.
    #[cfg(test)]
    pub(crate) fn upload_for_test(&mut self, locals: Vec<PathBuf>) {
        self.upload(locals);
    }

    /// List the directory shown again.
    fn refresh(&mut self) {
        let dir = self.browser.go(self.browser.dir.clone());
        self.list(dir);
    }

    /// The question or name being typed, above the list: delete, rename
    /// or new folder.
    fn asking(&mut self, ui: &mut egui::Ui) {
        let renaming = matches!(self.asking, Some(Asking::Rename { .. }));
        let Some(asking) = &mut self.asking else { return };
        let mut done = None;
        let frame = egui::Frame::group(ui.style()).inner_margin(egui::Margin::same(8));
        frame.show(ui, |ui| match asking {
            Asking::Delete(items) => {
                let what = match items.as_slice() {
                    [item] => format!("\"{}\"", item.name),
                    _ => format!("{} items", items.len()),
                };
                let folders = items.iter().any(|item| item.kind == EntryKind::Dir);
                let and = if folders { " and everything in the folders" } else { "" };
                ui.label(format!("Delete {what}{and} on the server?"));
                ui.horizontal(|ui| {
                    let delete = egui::Button::new(
                        egui::RichText::new("Delete").color(egui::Color32::WHITE).strong(),
                    )
                    .fill(ui.visuals().error_fg_color);
                    if ui.add(delete).clicked() {
                        done = Some(Some(Change::Delete(std::mem::take(items))));
                    }
                    if ui.button("Cancel").clicked() {
                        done = Some(None);
                    }
                });
            }
            Asking::Move { items, to } => {
                ui.label(format!("Move {} items into {to}?", items.len()));
                ui.horizontal(|ui| {
                    if ui.add(style::primary_button("Move")).clicked() {
                        let items = std::mem::take(items);
                        done = Some(Some(Change::Move { items, to: to.clone() }));
                    }
                    if ui.button("Cancel").clicked() {
                        done = Some(None);
                    }
                });
            }
            Asking::Rename { path, name } | Asking::Mkdir { dir: path, name } => {
                ui.label(if renaming { "New name" } else { "New folder" });
                ui.horizontal(|ui| {
                    let field = ui.add(egui::TextEdit::singleline(name).desired_width(180.0));
                    if !field.has_focus() && !field.lost_focus() {
                        field.request_focus();
                    }
                    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let label = if renaming { "Rename" } else { "Create" };
                    let ok = ui.add(style::primary_button(label));
                    let typed = name.trim();
                    if (enter || ok.clicked()) && !typed.is_empty() && !typed.contains('/') {
                        done = Some(Some(if renaming {
                            let to = sftp_panel::join(&sftp_panel::parent(path), typed);
                            Change::Rename { from: path.clone(), to }
                        } else {
                            Change::Mkdir(sftp_panel::join(path, typed))
                        }));
                    }
                    let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    if ui.button("Cancel").clicked() || escape {
                        done = Some(None);
                    }
                });
            }
        });
        if let Some(change) = done {
            self.asking = None;
            if let Some(change) = change {
                self.change(change);
            }
        }
    }

    /// The question about a file whose target exists: Overwrite, Skip or
    /// Rename, for it or for every file waiting.
    fn conflict(&mut self, ui: &mut egui::Ui) {
        let Some((file, more)) = self.conflicts.question() else { return };
        let (text, renamed) = conflict_text(file);
        let mut choice = None;
        let frame = egui::Frame::group(ui.style()).inner_margin(egui::Margin::same(8));
        frame.show(ui, |ui| {
            ui.label(text);
            if more > 0 {
                let others =
                    if more == 1 { "1 other".to_owned() } else { format!("{more} others") };
                ui.checkbox(&mut self.conflict_all, format!("Do the same for the {others}"));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.add(style::primary_button("Overwrite")).clicked() {
                    choice = Some(Choice::Overwrite);
                }
                if ui.button("Skip").clicked() {
                    choice = Some(Choice::Skip);
                }
                let rename = ui.button("Rename");
                if rename.on_hover_text(format!("Copy as \"{renamed}\"")).clicked() {
                    choice = Some(Choice::Rename);
                }
            });
        });
        if let Some(choice) = choice {
            for (way, local, remote) in self.conflicts.answer(choice, self.conflict_all) {
                self.queue.add(way, local, remote);
            }
            if self.conflicts.question().is_none() {
                self.conflict_all = false;
            }
            self.start_jobs();
        }
    }

    /// The menu of the entries selected (right click).
    fn entry_menu(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let items = self.chosen();
        let one = items.len() == 1;
        let file = self.selected_file().is_some();
        if ui.button(format!("{}  Download...", icon::DOWNLOAD_SIMPLE)).clicked() {
            *action = Some(Action::Download(items.clone()));
        }
        if one
            && items[0].kind == EntryKind::Dir
            && ui.button(format!("{}  Open", icon::FOLDER_OPEN)).clicked()
        {
            *action = Some(Action::Open(items[0].path.clone()));
        }
        if file && ui.button(format!("{}  Edit on this machine", icon::PENCIL_SIMPLE)).clicked() {
            *action = Some(Action::Edit);
        }
        ui.separator();
        if one && ui.button(format!("{}  Rename...", icon::TEXT_AA)).clicked() {
            *action = Some(Action::Ask(Asking::Rename {
                path: items[0].path.clone(),
                name: items[0].name.clone(),
            }));
        }
        if ui.button(format!("{}  Delete...", icon::TRASH)).clicked() {
            *action = Some(Action::Ask(Asking::Delete(items.clone())));
        }
        ui.separator();
        if one && ui.button(format!("{}  Copy path", icon::COPY)).clicked() {
            ui.ctx().copy_text(items[0].path.clone());
        }
        if ui.button(format!("{}  Select all", icon::CHECKS)).clicked() {
            *action = Some(Action::SelectAll);
        }
        if ui.button(format!("{}  New folder...", icon::FOLDER_PLUS)).clicked() {
            *action = Some(Action::Ask(Asking::Mkdir {
                dir: self.browser.dir.clone(),
                name: String::new(),
            }));
        }
    }

    /// The column headings over the rows: a click sorts by that column,
    /// another click the other way round.
    fn header(&mut self, ui: &mut egui::Ui) {
        let surfaces = style::surfaces(ui.visuals().dark_mode);
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::hover());
        // The same columns as the rows'.
        let date_width = if width > 330.0 { 110.0 } else { 0.0 };
        let size_right = rect.right() - date_width - 8.0;
        let name_left = rect.left() + CHECK_WIDTH + 24.0;
        let columns = [
            (SortBy::Name, "Name", name_left..=size_right - 70.0, true),
            (SortBy::Size, "Size", size_right - 70.0..=size_right, false),
            (SortBy::Modified, "Modified", size_right..=rect.right() - 4.0, false),
        ];
        let (sorted, descending) = self.browser.sorting();
        for (sort, title, xs, left) in columns {
            if sort == SortBy::Modified && date_width == 0.0 {
                continue;
            }
            let area = egui::Rect::from_x_y_ranges(xs, rect.y_range());
            let response = ui.interact(area, ui.id().with(("sort", title)), egui::Sense::click());
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
            let arrow = match (sort == sorted, descending) {
                (false, _) => "",
                (true, false) => icon::CARET_UP,
                (true, true) => icon::CARET_DOWN,
            };
            let (text, at, align) = if left {
                (format!("{title} {arrow}"), area.left_center(), egui::Align2::LEFT_CENTER)
            } else {
                (format!("{arrow} {title}"), area.right_center(), egui::Align2::RIGHT_CENTER)
            };
            let hot = sort == sorted || response.hovered();
            let color = if hot { surfaces.text } else { surfaces.weak };
            let font = egui::FontId::proportional(11.5);
            ui.painter().text(at, align, text.trim(), font, color);
            let tip = format!("Sort by {} (again: the other way round)", title.to_lowercase());
            if response.on_hover_text(tip).clicked() {
                self.browser.sort_by(sort);
            }
        }
    }

    /// The list's keys pressed this frame, while it has them.
    fn list_keys(&mut self, ui: &egui::Ui, action: &mut Option<Action>) {
        if !self.keys || self.asking.is_some() || ui.ctx().wants_keyboard_input() {
            return;
        }
        let keys: Vec<ListKey> = ui.input(|i| {
            let keys = i.events.iter().filter_map(|event| match event {
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    sftp_panel::list_key(*key, *modifiers)
                }
                _ => None,
            });
            keys.collect()
        });
        for key in keys {
            let items = self.chosen();
            match key {
                ListKey::Step(by, extend) => {
                    self.browser.step(by, extend);
                    self.reveal = true;
                }
                ListKey::All => self.browser.select_all(),
                ListKey::Clear => self.browser.clear(),
                ListKey::Parent => *action = Some(Action::Up),
                ListKey::Open if items.len() == 1 => {
                    *action = Some(match items[0].kind {
                        EntryKind::Dir | EntryKind::Symlink => Action::Open(items[0].path.clone()),
                        EntryKind::File | EntryKind::Other => Action::Edit,
                    });
                }
                ListKey::Rename if items.len() == 1 => {
                    let (path, name) = (items[0].path.clone(), items[0].name.clone());
                    *action = Some(Action::Ask(Asking::Rename { path, name }));
                }
                ListKey::Delete if !items.is_empty() => {
                    *action = Some(Action::Ask(Asking::Delete(items)));
                }
                ListKey::Open | ListKey::Rename | ListKey::Delete => {}
            }
        }
    }

    /// Whether the list keeps the keys: clicked last, or under the pointer.
    fn track_focus(&mut self, ui: &egui::Ui, list: egui::Rect) {
        let (pressed, at, hover) = ui.input(|i| {
            let pointer = &i.pointer;
            (pointer.any_pressed(), pointer.interact_pos(), pointer.hover_pos())
        });
        if pressed {
            self.list_focus = at.is_some_and(|pos| list.contains(pos));
        }
        self.keys = self.list_focus || hover.is_some_and(|pos| list.contains(pos));
    }

    /// The list's keys ([`sftp_panel::list_key`]) are the list's now: the
    /// window must not send them to the terminal.
    pub fn has_keys(&self) -> bool {
        self.keys
    }

    /// The listing: a row per entry (click, Ctrl+click, Shift+click or a
    /// drag to select; double click to open a folder or edit a file; right click
    /// for the menu). Returns where the list is.
    fn rows(&mut self, ui: &mut egui::Ui, height: f32, action: &mut Option<Action>) -> egui::Rect {
        let dark = ui.visuals().dark_mode;
        let surfaces = style::surfaces(dark);
        let selection = ui.visuals().selection.bg_fill;
        let folder_color = egui::Color32::from_rgb(222, 178, 86);
        let list = egui::ScrollArea::vertical()
            .id_salt("entries")
            .max_height(height)
            .auto_shrink([false, true])
            .scroll_source(egui::scroll_area::ScrollSource { drag: false, ..Default::default() })
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let width = ui.available_width();
                let font = egui::FontId::proportional(13.0);
                let small = egui::FontId::proportional(11.5);
                let top = ui.cursor().top();
                let mut drag_started = None;
                let mut row_rects = Vec::with_capacity(self.browser.entries.len());
                for index in 0..self.browser.entries.len() {
                    let entry = &self.browser.entries[index];
                    let size = egui::vec2(width, ROW_HEIGHT);
                    let (rect, response) =
                        ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                    let label = entry.name.clone();
                    let selected = self.browser.selected.contains(&index);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            selected,
                            &label,
                        )
                    });
                    let tip = match entry.permissions {
                        Some(bits) => format!("{label}\n{}", sftp_panel::mode_string(bits)),
                        None => label,
                    };
                    let response = response.on_hover_text(tip);
                    row_rects.push(rect);
                    let cursor = self.browser.cursor() == Some(index);
                    if cursor && self.reveal {
                        ui.scroll_to_rect(rect, None);
                    }
                    let painter = ui.painter_at(rect);
                    if self.browser.selected.contains(&index) {
                        painter.rect_filled(rect, 4.0, selection);
                    } else if response.hovered() {
                        painter.rect_filled(rect, 4.0, surfaces.hover);
                    }
                    if cursor && self.keys {
                        let stroke = egui::Stroke::new(1.0_f32, surfaces.weak);
                        painter.rect_stroke(
                            rect.shrink(1.0),
                            4.0,
                            stroke,
                            egui::StrokeKind::Inside,
                        );
                    }
                    let y = rect.center().y;
                    let (glyph, tint) = match entry.kind {
                        EntryKind::Dir => (icon::FOLDER, folder_color),
                        EntryKind::Symlink => (icon::LINK, surfaces.weak),
                        EntryKind::File | EntryKind::Other => (icon::FILE, surfaces.weak),
                    };
                    // The check box: on hover and on selected rows.
                    if selected || response.hovered() {
                        let (glyph, tint) = if selected {
                            (icon::CHECK_SQUARE, surfaces.text)
                        } else {
                            (icon::SQUARE, surfaces.weak)
                        };
                        let at = egui::pos2(rect.left() + CHECK_WIDTH / 2.0, y);
                        let font = egui::FontId::proportional(15.0);
                        painter.text(at, egui::Align2::CENTER_CENTER, glyph, font, tint);
                    }
                    let at = egui::pos2(rect.left() + CHECK_WIDTH + 10.0, y);
                    painter.text(
                        at,
                        egui::Align2::CENTER_CENTER,
                        glyph,
                        egui::FontId::proportional(15.0),
                        tint,
                    );
                    let size_width = 70.0;
                    let date_width = if width > 330.0 { 110.0 } else { 0.0 };
                    let name_right = rect.right() - size_width - date_width - 8.0;
                    let name_rect = egui::Rect::from_x_y_ranges(
                        rect.left() + CHECK_WIDTH + 24.0..=name_right,
                        rect.y_range(),
                    );
                    let name = painter.with_clip_rect(name_rect);
                    let text = name.text(
                        egui::pos2(name_rect.left(), y),
                        egui::Align2::LEFT_CENTER,
                        &entry.name,
                        font.clone(),
                        surfaces.text,
                    );
                    if response.drag_started() {
                        // A press on a selected row's icon or name moves the
                        // selection; anywhere else (its box, the space after
                        // the name) selects the rows passed over.
                        let grab = rect.left() + CHECK_WIDTH..=text.right().min(name_right) + 6.0;
                        let on_name = response
                            .interact_pointer_pos()
                            .is_some_and(|pos| grab.contains(&pos.x));
                        if selected && on_name {
                            self.moving = Some(self.chosen());
                        } else {
                            drag_started = Some(index);
                        }
                    }
                    if entry.kind != EntryKind::Dir {
                        let at = egui::pos2(rect.right() - date_width - 8.0, y);
                        let size = sftp_panel::human_size(entry.size);
                        painter.text(
                            at,
                            egui::Align2::RIGHT_CENTER,
                            size,
                            small.clone(),
                            surfaces.weak,
                        );
                    }
                    if let (true, Some(modified)) = (date_width > 0.0, entry.modified) {
                        let at = egui::pos2(rect.right() - 4.0, y);
                        let text = short_date(modified);
                        painter.text(
                            at,
                            egui::Align2::RIGHT_CENTER,
                            text,
                            small.clone(),
                            surfaces.weak,
                        );
                    }
                    let kind = entry.kind;
                    let path = sftp_panel::join(&self.browser.dir, &entry.name);
                    if response.double_clicked() {
                        *action = Some(match kind {
                            EntryKind::Dir | EntryKind::Symlink => Action::Open(path),
                            EntryKind::File | EntryKind::Other => Action::Edit,
                        });
                    } else if response.clicked() {
                        let modifiers = ui.input(|i| i.modifiers);
                        let on_check = response
                            .interact_pointer_pos()
                            .is_some_and(|pos| pos.x < rect.left() + CHECK_WIDTH);
                        let toggle = modifiers.command || on_check;
                        self.browser.click(index, toggle, modifiers.shift && !on_check);
                    }
                    if response.secondary_clicked() {
                        self.browser.right_click(index);
                    }
                    response.context_menu(|ui| self.entry_menu(ui, action));
                }
                self.move_rows(ui, &row_rects);
                // Below the rows: a click clears the selection, a drag
                // selects from the last row up, a right click opens the
                // folder's own menu.
                let rest = ui.available_size_before_wrap().max(egui::vec2(width, 40.0));
                let (_, blank) = ui.allocate_exact_size(rest, egui::Sense::click_and_drag());
                if blank.clicked() {
                    self.browser.clear();
                }
                if blank.drag_started() && !self.browser.entries.is_empty() {
                    drag_started = Some(self.browser.entries.len() - 1);
                }
                self.drag_rows(ui, top, drag_started);
                blank.context_menu(|ui| {
                    let mut hidden = self.browser.show_hidden();
                    if ui.checkbox(&mut hidden, "Show hidden files").changed() {
                        self.browser.set_show_hidden(hidden);
                    }
                    if ui.button(format!("{}  Upload files...", icon::UPLOAD_SIMPLE)).clicked() {
                        *action = Some(Action::Upload(false));
                    }
                    if ui.button(format!("{}  New folder...", icon::FOLDER_PLUS)).clicked() {
                        *action = Some(Action::Ask(Asking::Mkdir {
                            dir: self.browser.dir.clone(),
                            name: String::new(),
                        }));
                    }
                    if ui.button(format!("{}  Refresh", icon::ARROWS_CLOCKWISE)).clicked() {
                        *action = Some(Action::Refresh);
                    }
                });
            });
        self.reveal = false;
        list.inner_rect
    }

    /// A press on a row dragged up or down (`started` this frame, or
    /// earlier): selects the rows passed over and draws a band from the
    /// row it started on to the pointer, scrolling while the pointer is
    /// above or below the list. `top` is where the first row starts.
    fn drag_rows(&mut self, ui: &mut egui::Ui, top: f32, started: Option<usize>) {
        let Some(from) = started.or(self.browser.drag_origin()) else {
            return;
        };
        let (pos, origin, down, add) = ui.input(|i| {
            let pointer = &i.pointer;
            let add = i.modifiers.command;
            (pointer.interact_pos(), pointer.press_origin(), pointer.primary_down(), add)
        });
        let Some(pos) = pos.filter(|_| down) else {
            self.browser.drag_end();
            return;
        };
        let row = ((pos.y - top) / ROW_HEIGHT).max(0.0) as usize;
        self.browser.drag(from, row, add);
        let clip = ui.clip_rect();
        let start_x = origin.map_or(pos.x, |origin| origin.x);
        let start = egui::pos2(start_x, top + (from as f32 + 0.5) * ROW_HEIGHT);
        let band = egui::Rect::from_two_pos(start, pos).intersect(clip);
        // Filled yellow, see-through enough to read the rows under it.
        let stroke = egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(250, 204, 21));
        let fill = egui::Color32::from_rgba_unmultiplied(250, 204, 21, 80);
        ui.painter().rect(band, 2.0, fill, stroke, egui::StrokeKind::Inside);
        let step = if pos.y < clip.top() {
            8.0
        } else if pos.y > clip.bottom() {
            -8.0
        } else {
            0.0
        };
        if step != 0.0 {
            ui.scroll_with_delta(egui::vec2(0.0, step));
        }
        ui.ctx().request_repaint();
    }

    /// Selected rows dragged onto a folder (a row of the list, `rows`, or a
    /// parent folder's crumb): the folder under the pointer is outlined,
    /// and on release the rows move there (more than one: asked first).
    fn move_rows(&mut self, ui: &mut egui::Ui, rows: &[egui::Rect]) {
        let Some(items) = &self.moving else { return };
        let (pos, down) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
        let clip = ui.clip_rect();
        let target = pos.and_then(|pos| {
            if clip.contains(pos) {
                let index = rows.iter().position(|rect| rect.contains(pos))?;
                let to = folder_target(&self.browser, index)?;
                Some((rows[index], to))
            } else {
                self.crumb_targets.iter().find(|(rect, _)| rect.contains(pos)).cloned()
            }
        });
        if down {
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("sftp-move"));
            let painter = ui.ctx().layer_painter(layer);
            let color = ui.visuals().selection.stroke.color;
            if let Some((rect, _)) = &target {
                let stroke = egui::Stroke::new(2.0_f32, color);
                painter.rect_stroke(*rect, 4.0, stroke, egui::StrokeKind::Inside);
            }
            if let Some(pos) = pos {
                let what = move_label(items, target.as_ref().map(|(_, to)| to.as_str()));
                let font = egui::FontId::proportional(12.5);
                let galley = painter.layout_no_wrap(what, font, ui.visuals().text_color());
                // Beside the pointer, on its left near the panel's edge.
                let mut at = pos + egui::vec2(14.0, 10.0);
                if at.x + galley.size().x + 8.0 > clip.right() {
                    at.x = (pos.x - galley.size().x - 14.0).max(clip.left() - 200.0);
                }
                let back = egui::Rect::from_min_size(at, galley.size()).expand(4.0);
                painter.rect_filled(back, 4.0, ui.visuals().window_fill);
                painter.rect_stroke(back, 4.0, (1.0_f32, color), egui::StrokeKind::Inside);
                painter.galley(at, galley, ui.visuals().text_color());
            }
            ui.ctx().request_repaint();
            return;
        }
        let Some(items) = self.moving.take() else { return };
        if let Some((_, to)) = target {
            if items.len() > 1 {
                self.asking = Some(Asking::Move { items, to });
            } else {
                self.change(Change::Move { items, to });
            }
        }
    }

    /// The line above the list: "N selected" with a button that clears it,
    /// or, with nothing selected, how to select (the line keeps its height
    /// so the list does not jump).
    fn selection_chip(&mut self, ui: &mut egui::Ui, selected: usize) {
        let weak = style::surfaces(ui.visuals().dark_mode).weak;
        ui.horizontal(|ui| {
            ui.set_min_height(22.0);
            if selected == 0 {
                let hint = "Click, drag or tick rows to select";
                ui.label(egui::RichText::new(hint).small().color(weak));
                return;
            }
            let chip = egui::Frame::new()
                .fill(ui.visuals().selection.bg_fill)
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(8, 2));
            chip.show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let text = ui.visuals().selection.stroke.color;
                ui.label(egui::RichText::new(format!("{selected} selected")).color(text));
                let clear = egui::Button::new(egui::RichText::new(icon::X).color(text))
                    .frame(false)
                    .small();
                if ui.add(clear).on_hover_text("Clear the selection").clicked() {
                    self.browser.clear();
                }
            });
        });
    }

    /// Draw the panel's contents; false once the person closes it.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let mut keep = true;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let accent = style::accent(ui.visuals());
            ui.label(egui::RichText::new(icon::FOLDER_OPEN).color(accent));
            ui.strong(format!("SFTP  {}", self.title));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let close = egui::Button::new(icon::X).frame(false);
                keep = !ui.add(close).on_hover_text("Close the panel").clicked();
            });
        });
        if let Some(status) = &self.status {
            ui.horizontal(|ui| {
                if status.ends_with("...") {
                    ui.spinner();
                }
                ui.label(status);
            });
            if self.can_log_in && !status.ends_with("...") {
                self.log_in |= ui.button("Log in").clicked();
            }
            return keep;
        }
        let mut action = None;
        let selected = self.browser.selected.len();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let button = |ui: &mut egui::Ui, glyph: &str, tip: &str, enabled: bool| {
                ui.add_enabled(enabled, egui::Button::new(glyph)).on_hover_text(tip).clicked()
            };
            if button(ui, icon::ARROW_UP, "Up a folder", true) {
                action = Some(Action::Up);
            }
            if button(ui, icon::ARROWS_CLOCKWISE, "Refresh", true) {
                action = Some(Action::Refresh);
            }
            if button(ui, icon::FOLDER_PLUS, "New folder", true) {
                let dir = self.browser.dir.clone();
                action = Some(Action::Ask(Asking::Mkdir { dir, name: String::new() }));
            }
            ui.separator();
            let upload = style::icon_button(icon::UPLOAD_SIMPLE, "Upload");
            if ui.add(upload).on_hover_text("Upload files into this folder").clicked() {
                action = Some(Action::Upload(false));
            }
            if button(ui, icon::FOLDER_SIMPLE_PLUS, "Upload a folder", true) {
                action = Some(Action::Upload(true));
            }
            let download = style::icon_button(icon::DOWNLOAD_SIMPLE, "Download");
            let tip = "Download the selected files and folders";
            if ui.add_enabled(selected > 0, download).on_hover_text(tip).clicked() {
                action = Some(Action::Download(self.chosen()));
            }
            if button(ui, icon::TRASH, "Delete the selected", selected > 0) {
                action = Some(Action::Ask(Asking::Delete(self.chosen())));
            }
            let hidden = self.browser.show_hidden();
            let eye = egui::Button::new(if hidden { icon::EYE } else { icon::EYE_SLASH });
            let tip =
                if hidden { "Hide hidden files" } else { "Show hidden files (names with a dot)" };
            if ui.add(eye.selected(hidden)).on_hover_text(tip).clicked() {
                self.browser.set_show_hidden(!hidden);
            }
            if self.browser.loading.is_some() {
                ui.spinner();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let crumbs = sftp_panel::crumbs(&self.browser.dir);
            let last = crumbs.len().saturating_sub(1);
            self.crumb_targets.clear();
            for (at, (name, path)) in crumbs.into_iter().enumerate() {
                let text = if at == last {
                    egui::RichText::new(name).strong()
                } else {
                    egui::RichText::new(name)
                };
                let crumb = ui.add(egui::Button::new(text).frame(false));
                if at != last {
                    self.crumb_targets.push((crumb.rect, path.clone()));
                }
                if crumb.clicked() {
                    action = Some(Action::Open(path));
                }
                if at != last && at != 0 {
                    ui.label("/");
                }
            }
        });
        if self.shell.is_some() {
            let follow = ui.checkbox(&mut self.follow.on, "Follow the shell's folder");
            let tip = "Open the directory the shell is in (the shell must report it: OSC 7)";
            if follow.on_hover_text(tip).changed() {
                // Go to the shell's directory now, even if it was seen before.
                self.follow.last = None;
            }
        }
        if let Some(error) = &self.browser.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        self.asking(ui);
        self.conflict(ui);
        ui.separator();
        self.selection_chip(ui, selected);
        let reserve = if self.queue.jobs().is_empty() { 60.0 } else { 230.0 };
        let height = (ui.available_height() - reserve).max(120.0);
        self.list_keys(ui, &mut action);
        self.header(ui);
        let list = self.rows(ui, height - 20.0, &mut action);
        self.track_focus(ui, list);
        ui.separator();
        let summary = format!("{} items", self.browser.entries.len());
        ui.label(
            egui::RichText::new(summary)
                .small()
                .color(style::surfaces(ui.visuals().dark_mode).weak),
        );
        self.transfers(ui);
        self.dropped_files(ui);
        match action {
            Some(Action::Up) => {
                let dir = self.browser.up();
                self.list(dir);
            }
            Some(Action::Refresh) => self.refresh(),
            Some(Action::Open(path)) => {
                let dir = self.browser.go(path);
                self.list(dir);
            }
            Some(Action::Edit) => self.edit(),
            Some(Action::Download(items)) => self.ask_download(items),
            Some(Action::Upload(folder)) => self.ask_upload(folder),
            Some(Action::Ask(asking)) => self.asking = Some(asking),
            Some(Action::SelectAll) => self.browser.select_all(),
            None => {}
        }
        self.start_jobs();
        keep
    }
}

/// A selected entry, as an action takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    path: String,
    name: String,
    kind: EntryKind,
}

/// A question or name being typed in the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asking {
    Delete(Vec<Item>),
    Rename {
        path: String,
        name: String,
    },
    Mkdir {
        dir: String,
        name: String,
    },
    /// Rows dropped on folder `to`.
    Move {
        items: Vec<Item>,
        to: String,
    },
}

/// What a click in the panel asks for.
enum Action {
    Up,
    Refresh,
    Open(String),
    Edit,
    Download(Vec<Item>),
    /// Upload files, or (`true`) a folder.
    Upload(bool),
    Ask(Asking),
    SelectAll,
}

/// A change made on the server.
#[derive(Debug)]
enum Change {
    Rename {
        from: String,
        to: String,
    },
    Delete(Vec<Item>),
    Mkdir(String),
    /// Move these into folder `to` (renames on the server).
    Move {
        items: Vec<Item>,
        to: String,
    },
}

impl Change {
    fn doing(&self) -> String {
        match self {
            Change::Rename { .. } => "Renaming...".to_owned(),
            Change::Move { items, .. } => format!("Moving {} items...", items.len()),
            Change::Delete(items) => format!("Deleting {} items...", items.len()),
            Change::Mkdir(_) => "Making the folder...".to_owned(),
        }
    }

    async fn apply(self, sftp: &Sftp) -> wharfterm_core::Result<()> {
        match self {
            Change::Rename { from, to } => sftp.rename(&from, &to).await,
            Change::Mkdir(path) => sftp.mkdir(&path).await,
            Change::Move { items, to } => {
                for item in items {
                    sftp.rename(&item.path, &sftp_panel::join(&to, &item.name)).await?;
                }
                Ok(())
            }
            Change::Delete(items) => {
                for item in items {
                    match item.kind {
                        EntryKind::Dir => remove_tree(sftp, &item.path).await?,
                        _ => sftp.remove_file(&item.path).await?,
                    }
                }
                Ok(())
            }
        }
    }
}

/// Delete remote folder `root` and everything in it.
async fn remove_tree(sftp: &Sftp, root: &str) -> wharfterm_core::Result<()> {
    // Folders in the order found: parents before children, removed last first.
    let mut folders = vec![root.to_owned()];
    let mut at = 0;
    while at < folders.len() {
        let dir = folders[at].clone();
        for entry in sftp.list(&dir).await? {
            let path = sftp_panel::join(&dir, &entry.name);
            match entry.kind {
                EntryKind::Dir => folders.push(path),
                _ => sftp.remove_file(&path).await?,
            }
        }
        at += 1;
    }
    for dir in folders.iter().rev() {
        sftp.remove_dir(dir).await?;
    }
    Ok(())
}

/// The downloads of `items` into local `folder`: files as they are,
/// folders walked (and made here). Stops at the first error, keeping what
/// was found. The server chooses the names: each is made one plain file
/// name first, so that nothing lands outside `folder`.
async fn expand_download(
    sftp: &Sftp,
    folder: &Path,
    items: Vec<Item>,
) -> (Vec<Planned>, Option<String>) {
    let mut jobs = Vec::new();
    let mut todo: Vec<(String, PathBuf, EntryKind)> = items
        .into_iter()
        .map(|item| (item.path, folder.join(plain(&item.name)), item.kind))
        .collect();
    while let Some((remote, local, kind)) = todo.pop() {
        if kind != EntryKind::Dir {
            let renamed = local_conflict(&local).await.map(|free| (free, remote.clone()));
            jobs.push(Planned { renamed, ..Planned::new(Way::Download, local, remote) });
            continue;
        }
        if let Err(e) = tokio::fs::create_dir_all(&local).await {
            return (jobs, Some(format!("{}: {e}", local.display())));
        }
        match sftp.list(&remote).await {
            Ok(entries) => {
                for entry in entries {
                    let path = sftp_panel::join(&remote, &entry.name);
                    todo.push((path, local.join(plain(&entry.name)), entry.kind));
                }
            }
            Err(e) => return (jobs, Some(format!("{remote}: {e}"))),
        }
    }
    jobs.reverse();
    (jobs, None)
}

/// The uploads of local files and folders into remote `dir`: folders are
/// walked and made on the server. Stops at the first error, keeping what
/// was found.
async fn expand_upload(
    sftp: &Sftp,
    dir: &str,
    locals: Vec<PathBuf>,
) -> (Vec<Planned>, Option<String>) {
    let mut jobs = Vec::new();
    let mut todo: Vec<(PathBuf, String)> = Vec::new();
    for local in locals {
        match upload_target(dir, &local) {
            Some(remote) => todo.push((local, remote)),
            None => return (jobs, Some(format!("Not a file: {}", local.display()))),
        }
    }
    while let Some((local, remote)) = todo.pop() {
        let meta = match tokio::fs::metadata(&local).await {
            Ok(meta) => meta,
            Err(e) => return (jobs, Some(format!("{}: {e}", local.display()))),
        };
        if !meta.is_dir() {
            let renamed = remote_conflict(sftp, &remote).await.map(|free| (local.clone(), free));
            jobs.push(Planned { renamed, ..Planned::new(Way::Upload, local, remote) });
            continue;
        }
        // A folder that is there already is used as it is.
        if sftp.stat(&remote).await.is_err()
            && let Err(e) = sftp.mkdir(&remote).await
        {
            return (jobs, Some(format!("{remote}: {e}")));
        }
        let mut entries = match tokio::fs::read_dir(&local).await {
            Ok(entries) => entries,
            Err(e) => return (jobs, Some(format!("{}: {e}", local.display()))),
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            todo.push((entry.path(), sftp_panel::join(&remote, &name)));
        }
    }
    jobs.reverse();
    (jobs, None)
}

/// The path of row `index` if rows can be dropped on it: a folder that is
/// not itself being moved.
fn folder_target(browser: &Browser, index: usize) -> Option<String> {
    let entry = browser.entries.get(index)?;
    let free = entry.kind == EntryKind::Dir && !browser.selected.contains(&index);
    free.then(|| sftp_panel::join(&browser.dir, &entry.name))
}

/// The note beside the pointer while rows are dragged: what moves, and
/// where to if over a folder.
fn move_label(items: &[Item], to: Option<&str>) -> String {
    let what = match items {
        [item] => format!("\"{}\"", item.name),
        _ => format!("{} items", items.len()),
    };
    match to {
        Some(to) => format!("Move {what} into {to}"),
        None => format!("Move {what} onto a folder"),
    }
}

/// The question for a file whose target exists, and the name Rename gives.
fn conflict_text(file: &Planned) -> (String, String) {
    let name = file.target_name();
    let renamed = match (&file.renamed, file.way) {
        (Some((_, remote)), Way::Upload) => remote_name(remote).to_owned(),
        (Some((local, _)), Way::Download) => {
            local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        }
        (None, _) => name.clone(),
    };
    let text = match file.way {
        Way::Upload => {
            let folder = sftp_panel::parent(&file.remote);
            format!("\"{name}\" is already in {folder} on the server.")
        }
        Way::Download => {
            let folder = file.local.parent().map(Path::display);
            let folder = folder.map(|f| f.to_string()).unwrap_or_default();
            format!("\"{name}\" is already in {folder} on this machine.")
        }
    };
    (text, renamed)
}

/// When `local` exists: the first free numbered path beside it (`a (1).txt`),
/// or `local` itself if none of them is free.
async fn local_conflict(local: &Path) -> Option<PathBuf> {
    tokio::fs::symlink_metadata(local).await.ok()?;
    let name = local.file_name()?.to_string_lossy().into_owned();
    for n in 1..=transfer_conflict::MAX_TRIES {
        let free = local.with_file_name(transfer_conflict::numbered(&name, n));
        if tokio::fs::symlink_metadata(&free).await.is_err() {
            return Some(free);
        }
    }
    Some(local.to_path_buf())
}

/// When remote file `remote` exists: the first free numbered path beside
/// it, or `remote` itself if none of them is free.
async fn remote_conflict(sftp: &Sftp, remote: &str) -> Option<String> {
    sftp.stat(remote).await.ok()?;
    let dir = sftp_panel::parent(remote);
    for n in 1..=transfer_conflict::MAX_TRIES {
        let free = sftp_panel::join(&dir, &transfer_conflict::numbered(remote_name(remote), n));
        if sftp.stat(&free).await.is_err() {
            return Some(free);
        }
    }
    Some(remote.to_owned())
}

/// Where downloads go when none was chosen yet: the Downloads folder.
fn default_download_dir() -> Option<PathBuf> {
    directories::UserDirs::new()?.download_dir().map(Path::to_path_buf)
}

/// `2026-11-21 09:30` in this machine's time zone.
fn short_date(time: std::time::SystemTime) -> String {
    date_in(time, &chrono::Local)
}

/// `time` as `2026-11-21 09:30` in time zone `zone`.
fn date_in<Zone: chrono::TimeZone>(time: std::time::SystemTime, zone: &Zone) -> String
where
    Zone::Offset: std::fmt::Display,
{
    let utc: chrono::DateTime<chrono::Utc> = time.into();
    utc.with_timezone(zone).format("%Y-%m-%d %H:%M").to_string()
}

/// Whether the panel follows the shell's directory, and where it last went.
struct Follow {
    on: bool,
    last: Option<String>,
}

impl Follow {
    /// The directory to open: the shell's `dir`, when following and it is
    /// new.
    fn next(&mut self, dir: Option<String>) -> Option<String> {
        if !self.on || dir.is_none() || dir == self.last {
            return None;
        }
        self.last = dir.clone();
        dir
    }
}

/// `dir` made absolute, and its entries.
async fn listing(sftp: &Sftp, dir: &str) -> wharfterm_core::Result<(String, Vec<Entry>)> {
    let absolute = sftp.canonicalize(dir).await?;
    let entries = sftp.list(&absolute).await?;
    Ok((absolute, entries))
}

/// Where a download of remote file `name` goes: into `local` if it is a
/// folder (under a plain name, whatever the server calls it), else to
/// `local` itself.
async fn download_target(local: &Path, name: &str) -> PathBuf {
    match tokio::fs::metadata(local).await {
        Ok(meta) if meta.is_dir() => local.join(plain(name)),
        _ => local.to_path_buf(),
    }
}

/// The remote path an upload of `local` gets in directory `dir`; `None`
/// without a file name.
fn upload_target(dir: &str, local: &Path) -> Option<String> {
    let name = local.file_name()?.to_str()?;
    Some(sftp_panel::join(dir, name))
}

impl Drop for SftpView {
    /// Closing the panel stops its transfers.
    fn drop(&mut self) {
        for task in self.tasks.values() {
            task.abort();
        }
        for editing in &self.edits {
            editing.task.abort();
        }
    }
}

/// An edit's state for its row.
fn edit_text(edit: &Edit) -> String {
    match edit {
        Edit::Opened => "open, saves are uploaded".to_owned(),
        Edit::Uploaded(1) => "uploaded".to_owned(),
        Edit::Uploaded(times) => format!("uploaded {times} times"),
        Edit::Failed(why) => why.clone(),
    }
}

/// A button pressed on a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobAction {
    Pause,
    Resume,
    Retry,
    Cancel,
}

/// Draw transfer `job`: its name and state, buttons, progress or error.
fn job_row(ui: &mut egui::Ui, job: &Job) -> Option<JobAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(job_label(job));
        for (text, chosen) in job_buttons(&job.state) {
            if ui.small_button(*text).clicked() {
                action = Some(*chosen);
            }
        }
    });
    match &job.state {
        State::Running => {
            let bar = egui::ProgressBar::new(fraction(job.done, job.total));
            ui.add(bar.text(progress_text(job.done, job.total)));
        }
        State::Failed(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        State::Waiting | State::Paused | State::Done => {}
    }
    action
}

/// The buttons a transfer in `state` has.
fn job_buttons(state: &State) -> &'static [(&'static str, JobAction)] {
    match state {
        State::Waiting | State::Running => {
            &[("Pause", JobAction::Pause), ("Cancel", JobAction::Cancel)]
        }
        State::Paused => &[("Resume", JobAction::Resume), ("Cancel", JobAction::Cancel)],
        State::Failed(_) => &[("Retry", JobAction::Retry), ("Cancel", JobAction::Cancel)],
        State::Done => &[],
    }
}

/// `Upload a.txt (waiting)`.
fn job_label(job: &Job) -> String {
    let (way, name) = match job.way {
        Way::Upload => {
            let name = job.local.file_name().map(|name| name.to_string_lossy().into_owned());
            ("Upload", name.unwrap_or_else(|| job.local.display().to_string()))
        }
        Way::Download => ("Download", remote_name(&job.remote).to_owned()),
    };
    let state = match job.state {
        State::Waiting => "waiting",
        State::Running => "running",
        State::Paused => "paused",
        State::Done => "done",
        State::Failed(_) => "failed",
    };
    format!("{way} {name} ({state})")
}

/// The last part of a remote path.
fn remote_name(remote: &str) -> &str {
    remote.rsplit('/').next().unwrap_or(remote)
}

/// Copy the file of `job`; a download into a local folder keeps the remote
/// name.
async fn run_job(
    sftp: &Sftp,
    job: Job,
    progress: impl FnMut(u64, u64),
) -> wharfterm_core::Result<()> {
    match (job.way, job.resume) {
        (Way::Upload, false) => sftp.upload(&job.local, &job.remote, progress).await?,
        (Way::Upload, true) => sftp.resume_upload(&job.local, &job.remote, progress).await?,
        (Way::Download, resume) => {
            let to = download_target(&job.local, remote_name(&job.remote)).await;
            match resume {
                false => sftp.download(&job.remote, &to, progress).await?,
                true => sftp.resume_download(&job.remote, &to, progress).await?,
            }
        }
    };
    Ok(())
}

/// `done` of `total` bytes for people.
pub(crate) fn progress_text(done: u64, total: u64) -> String {
    let percent = (fraction(done, total) * 100.0).round();
    format!("{} of {} ({percent}%)", human_size(done), human_size(total))
}

/// The part done, 0 to 1 (an empty file is done).
fn fraction(done: u64, total: u64) -> f32 {
    if total == 0 { 1.0 } else { (done as f64 / total as f64).min(1.0) as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, kind: EntryKind) -> Item {
        let name = remote_name(path).to_owned();
        Item { path: path.to_owned(), name, kind }
    }

    /// A fresh local folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wharfterm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn folders_download_and_upload_whole_and_delete_whole() {
        let sftp = wharfterm_core::sftp::test_client().await;
        sftp.mkdir("/site").await.unwrap();
        sftp.mkdir("/site/css").await.unwrap();
        sftp.write("/site/index.html", b"<p>").await.unwrap();
        sftp.write("/site/css/a.css", b"p{}").await.unwrap();
        sftp.write("/notes.txt", b"hi").await.unwrap();

        // Download a folder and a file: the folders are made here.
        let here = scratch("download");
        let chosen = vec![item("/site", EntryKind::Dir), item("/notes.txt", EntryKind::File)];
        let (jobs, error) = expand_download(&sftp, &here, chosen).await;
        assert_eq!(error, None);
        let mut found: Vec<(PathBuf, String)> = jobs
            .into_iter()
            .map(|file| {
                assert_eq!((file.way, &file.renamed), (Way::Download, &None));
                (file.local, file.remote)
            })
            .collect();
        found.sort();
        let expected = [
            (here.join("notes.txt"), "/notes.txt".to_owned()),
            (here.join("site/css/a.css"), "/site/css/a.css".to_owned()),
            (here.join("site/index.html"), "/site/index.html".to_owned()),
        ];
        assert_eq!(found, expected);
        assert!(here.join("site/css").is_dir());

        // A server that names its files as paths gets them as plain names,
        // inside the chosen folder.
        let named = |name: &str| Item {
            path: "/notes.txt".to_owned(),
            name: name.to_owned(),
            kind: EntryKind::File,
        };
        let odd =
            vec![named("../../.config/autostart/x.desktop"), named("/etc/passwd"), named("..")];
        let (jobs, error) = expand_download(&sftp, &here, odd).await;
        assert_eq!(error, None);
        assert_eq!(jobs.len(), 3);
        for job in &jobs {
            assert_eq!(job.local.parent(), Some(here.as_path()), "{}", job.local.display());
        }

        // Upload a local folder: its folders are made on the server.
        let there = scratch("upload");
        std::fs::create_dir_all(there.join("pics/raw")).unwrap();
        std::fs::write(there.join("pics/a.png"), b"png").unwrap();
        std::fs::write(there.join("pics/raw/b.raw"), b"raw").unwrap();
        let (jobs, error) = expand_upload(&sftp, "/site", vec![there.join("pics")]).await;
        assert_eq!(error, None);
        let mut remotes: Vec<String> = jobs.into_iter().map(|file| file.remote).collect();
        remotes.sort();
        assert_eq!(remotes, ["/site/pics/a.png", "/site/pics/raw/b.raw"]);
        assert_eq!(sftp.stat("/site/pics/raw").await.unwrap().kind, EntryKind::Dir);

        // Delete the folder and everything in it, and a file.
        let delete = Change::Delete(vec![
            item("/site", EntryKind::Dir),
            item("/notes.txt", EntryKind::File),
        ]);
        delete.apply(&sftp).await.unwrap();
        assert!(sftp.list("/").await.unwrap().is_empty());

        // Rename and new folder.
        // (The test server renames files only.)
        Change::Mkdir("/new".into()).apply(&sftp).await.unwrap();
        sftp.write("/new/a.txt", b"a").await.unwrap();
        let rename = Change::Rename { from: "/new/a.txt".into(), to: "/new/b.txt".into() };
        rename.apply(&sftp).await.unwrap();
        let inside: Vec<String> =
            sftp.list("/new").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(inside, ["b.txt"]);
        let names: Vec<String> =
            sftp.list("/").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["new"]);
        std::fs::remove_dir_all(&here).unwrap();
        std::fs::remove_dir_all(&there).unwrap();
    }

    #[tokio::test]
    async fn targets_that_exist_are_held_with_a_free_name() {
        let sftp = wharfterm_core::sftp::test_client().await;
        sftp.mkdir("/srv").await.unwrap();
        sftp.write("/srv/a.txt", b"old").await.unwrap();
        sftp.write("/srv/a (1).txt", b"old too").await.unwrap();
        sftp.write("/srv/b.txt", b"b").await.unwrap();

        // Upload a.txt and c.txt: only a.txt is there, (1) is taken too.
        let here = scratch("conflict-up");
        std::fs::write(here.join("a.txt"), b"new").unwrap();
        std::fs::write(here.join("c.txt"), b"c").unwrap();
        let locals = vec![here.join("a.txt"), here.join("c.txt")];
        let (jobs, error) = expand_upload(&sftp, "/srv", locals).await;
        assert_eq!(error, None);
        let mut conflicts = Conflicts::default();
        let now = conflicts.take(jobs);
        assert_eq!(now, [(Way::Upload, here.join("c.txt"), "/srv/c.txt".to_owned())]);
        let (file, more) = conflicts.question().unwrap();
        assert_eq!(more, 0);
        let (text, renamed) = conflict_text(file);
        assert_eq!(text, "\"a.txt\" is already in /srv on the server.");
        assert_eq!(renamed, "a (2).txt");
        let copies = conflicts.answer(Choice::Rename, false);
        assert_eq!(copies, [(Way::Upload, here.join("a.txt"), "/srv/a (2).txt".to_owned())]);

        // Download b.txt into a folder that has it: Skip copies nothing.
        std::fs::write(here.join("b.txt"), b"mine").unwrap();
        let chosen = vec![item("/srv/b.txt", EntryKind::File)];
        let (jobs, _) = expand_download(&sftp, &here, chosen).await;
        assert!(conflicts.take(jobs).is_empty());
        let (file, _) = conflicts.question().unwrap();
        let renamed = file.renamed.clone().unwrap();
        assert_eq!(renamed, (here.join("b (1).txt"), "/srv/b.txt".to_owned()));
        assert!(conflict_text(file).0.starts_with("\"b.txt\" is already in "));
        assert!(conflicts.answer(Choice::Skip, true).is_empty());
        std::fs::remove_dir_all(&here).unwrap();
    }

    #[tokio::test]
    async fn rows_dropped_on_a_folder_move_into_it() {
        let sftp = wharfterm_core::sftp::test_client().await;
        sftp.mkdir("/srv").await.unwrap();
        sftp.mkdir("/srv/old").await.unwrap();
        sftp.write("/srv/a.txt", b"a").await.unwrap();
        sftp.write("/srv/b.txt", b"b").await.unwrap();

        let mut browser = Browser::default();
        let dir = browser.go("/srv".into());
        browser.listed(&dir, listing(&sftp, "/srv").await.map_err(|e| e.to_string()));
        let names: Vec<&str> = browser.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["old", "a.txt", "b.txt"]);
        // Files and selected folders are no place to drop.
        assert_eq!(folder_target(&browser, 0).as_deref(), Some("/srv/old"));
        assert_eq!(folder_target(&browser, 1), None);
        assert_eq!(folder_target(&browser, 9), None);
        browser.click(0, false, false);
        assert_eq!(folder_target(&browser, 0), None);

        let items = vec![item("/srv/a.txt", EntryKind::File), item("/srv/b.txt", EntryKind::File)];
        assert_eq!(move_label(&items, Some("/srv/old")), "Move 2 items into /srv/old");
        assert_eq!(move_label(&items[..1], None), "Move \"a.txt\" onto a folder");
        let change = Change::Move { items, to: "/srv/old".into() };
        assert_eq!(change.doing(), "Moving 2 items...");
        change.apply(&sftp).await.unwrap();
        let inside: Vec<String> =
            sftp.list("/srv/old").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(inside, ["a.txt", "b.txt"]);
        let left: Vec<String> =
            sftp.list("/srv").await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(left, ["old"]);
    }

    #[test]
    fn dates_are_short_and_local() {
        let time = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(date_in(time, &chrono::Utc), "2023-11-14 22:13");
        let east = chrono::FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(date_in(time, &east), "2023-11-15 00:13", "the day can change too");
        let local: chrono::DateTime<chrono::Local> = time.into();
        assert_eq!(short_date(time), local.format("%Y-%m-%d %H:%M").to_string());
    }
    use std::time::Duration;

    #[test]
    fn transfer_paths_and_progress() {
        let local = Path::new("notes").join("a.txt");
        assert_eq!(upload_target("/srv", &local).as_deref(), Some("/srv/a.txt"));
        assert_eq!(upload_target("/", &local).as_deref(), Some("/a.txt"));
        assert_eq!(upload_target("/srv", Path::new("")), None);
        assert_eq!(progress_text(512, 2048), "512 B of 2.0 KiB (25%)");
        assert_eq!(fraction(0, 0), 1.0);
        assert_eq!(fraction(5, 4), 1.0);
    }

    #[test]
    fn job_rows() {
        let mut queue = Queue::new(1);
        let up = queue.add(Way::Upload, Path::new("docs").join("a.txt"), "/srv/a.txt".into());
        let down = queue.add(Way::Download, PathBuf::from("dl"), "/srv/b.tar".into());
        queue.start_next();
        queue.finished(up, Err("SFTP: denied".into()));
        assert_eq!(job_label(queue.job(up).unwrap()), "Upload a.txt (failed)");
        assert_eq!(job_label(queue.job(down).unwrap()), "Download b.tar (waiting)");
        let labels = |state| job_buttons(&state).iter().map(|(text, _)| *text).collect::<Vec<_>>();
        assert_eq!(labels(State::Running), ["Pause", "Cancel"]);
        assert_eq!(labels(State::Paused), ["Resume", "Cancel"]);
        assert_eq!(labels(State::Failed(String::new())), ["Retry", "Cancel"]);
        assert!(labels(State::Done).is_empty());
        assert_eq!(remote_name("/srv/b.tar"), "b.tar");
        assert_eq!(remote_name("b.tar"), "b.tar");
    }

    #[test]
    fn edit_rows() {
        assert_eq!(edit_text(&Edit::Opened), "open, saves are uploaded");
        assert_eq!(edit_text(&Edit::Uploaded(1)), "uploaded");
        assert_eq!(edit_text(&Edit::Uploaded(3)), "uploaded 3 times");
        assert_eq!(edit_text(&Edit::Failed("upload failed: x".into())), "upload failed: x");
    }

    #[test]
    fn follows_only_new_directories_while_on() {
        let mut follow = Follow { on: true, last: None };
        let dir = |path: &str| Some(path.to_owned());
        assert_eq!(follow.next(None), None);
        assert_eq!(follow.next(dir("/srv")), dir("/srv"));
        assert_eq!(follow.next(dir("/srv")), None);
        assert_eq!(follow.next(dir("/tmp")), dir("/tmp"));
        follow.on = false;
        assert_eq!(follow.next(dir("/var")), None);
        follow.on = true;
        follow.last = None;
        assert_eq!(follow.next(dir("/tmp")), dir("/tmp"));
    }

    #[tokio::test]
    async fn downloads_go_into_folders() {
        let dir = std::env::temp_dir();
        assert_eq!(download_target(&dir, "a.txt").await, dir.join("a.txt"));
        let file = dir.join("wharfterm-no-such-file.txt");
        assert_eq!(download_target(&file, "a.txt").await, file);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_login_is_shown() {
        // Nothing listens on a port that was just freed.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let (asker, _prompts) = Asker::new(|| {});
        let target = ssh::profile_target("127.0.0.1", port, Some("ada"));
        let source = SftpSource { target, route: ssh::Route::default(), profile: None };
        let mut view = SftpView::connect(&Handle::current(), source, asker, || {});
        assert_eq!(view.status.as_deref(), Some("Connecting..."));
        for _ in 0..500 {
            view.poll();
            if view.status.as_deref() != Some("Connecting...") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let status = view.status.clone().unwrap();
        assert!(status != "Connecting..." && !status.is_empty(), "{status}");
        assert!(view.sftp.is_none());
    }
}
