//! The graphical window: tabs, each a pane on a local shell, drawn as a
//! terminal grid with keyboard, mouse, selection and scrollback search.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::SystemTime;

use eframe::egui;
use tokio::runtime::Handle;
use wharfterm_core::appearance::{self, Appearance, SftpPanel};
use wharfterm_core::colorize::Scheme;
use wharfterm_core::highlight::Highlight;
use wharfterm_core::import::{self, Source};
use wharfterm_core::line_ending::LineEnding;
use wharfterm_core::miftah::Who;
use wharfterm_core::secrets::{KeychainStore, SecretStore};
use wharfterm_core::session_log::{self, LogFormat};
use wharfterm_core::transport::shell::{self, ShellOptions};
use wharfterm_core::transport::ssh::hop::Via;
use wharfterm_core::tunnel::SavedTunnel;
use wharfterm_core::zmodem::Start;
use wharfterm_core::{CloseReason, Input, Profile, ProfileFile, Session, Snippet, Target};
use wharfterm_term::{Modes, MouseMode, Search, SelectionKind, Terminal};

use crate::appearance_edit;
use crate::boxdraw;
use crate::broadcast::{Broadcast, Mode as BroadcastMode};
use crate::bundle_view;
use crate::chrome::{self, Action};
use crate::cli_bundle;
use crate::clipboard;
use crate::connection_test::Probe;
use crate::desktop_view;
use crate::dialogs::{Asker, Prompt};
use crate::emoji;
use crate::file_drop::FileDrop;

use crate::fleet;
use crate::fonts;
use crate::highlight_edit;
use crate::home::{self, Home, Pick};
use crate::keygen_view;
use crate::keymap::{self, Keymap};
use crate::keys;
use crate::link_open;
use crate::lock_screen::{self, Guard};
use crate::marking;
use crate::miftah_watch::{Change, Label, Notice, View as MiftahView, Watch};
use crate::mouse;
use crate::open;
use crate::palette::{self, Choice, Command, Palette};
use crate::pane::{Expect, Pane};
use crate::picker::{self, Field, Picker};
use crate::profile_form::{self, Form};
use crate::quick;
use crate::render::{self, Rgb, Run, Theme};
use crate::saved::{self, Ask};
use crate::scrollbar;
use crate::session_form;
use crate::session_tree::{self, Dragged, RowKind};
use crate::sftp_hosts::Hosts;
use crate::sftp_view::{SftpSource, SftpView};
use crate::snippet_edit;
use crate::split::{self, Axis, Direction, Layout};
use crate::ssh;
use crate::style::{self, icon};
use crate::tabs::{self, Tabs};
use crate::transfer_form::{self, Outcome, TransferForm};
use crate::tunnel_form::KeyOf;
use crate::tunnel_manager::Manager;
use crate::tunnel_view;
use crate::tunnel_window::{self, TabTunnel, Tunnels};
use crate::update_check;

const APP_NAME: &str = "Wharfterm";
/// Size of the screen before the window has been laid out.
const START_SIZE: (u16, u16) = (80, 24);

/// Open the window and run until it is closed or the shell ends.
pub fn run(runtime: &Handle) -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([480.0, 300.0])
            .with_icon(app_icon()),
        ..eframe::NativeOptions::default()
    };
    let runtime = runtime.clone();
    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(App::create(cc, runtime)?))),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wharfterm: cannot open the window: {e}");
            // Started from the desktop there is no terminal to read it in.
            #[cfg(windows)]
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Wharfterm")
                .set_description(format!("Wharfterm cannot open its window: {e}"))
                .show();
            ExitCode::FAILURE
        }
    }
}

/// Wharfterm's icon for the title bar and the task switcher; without one, eframe
/// shows egui's.
fn app_icon() -> egui::IconData {
    const PNG: &[u8] = include_bytes!("../../../packaging/wharfterm-128.png");
    eframe::icon_data::from_png_bytes(PNG).unwrap_or_default()
}

impl App {
    /// The app as the window starts it: one tab on a local shell, the
    /// profiles file loaded, fonts installed.
    fn create(
        cc: &eframe::CreationContext<'_>,
        runtime: Handle,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        style::install(&cc.egui_ctx);
        let (file, profiles_error) = load_profiles();
        let ProfileFile {
            folders,
            appearance,
            updates,
            lock,
            keys,
            snippets,
            highlights,
            tunnels,
            profiles,
        } = file;
        let tabs = match appearance.start {
            appearance::Start::Home => Tabs::empty(),
            appearance::Start::Shell => {
                let shell = appearance.shell_options();
                Tabs::new(Layout::new(Term::spawn(&runtime, &cc.egui_ctx, shell, START_SIZE)?))
            }
        };
        let (has_bold, font_problem) = install_fonts(&cc.egui_ctx, appearance.font.as_deref());
        let ctx = cc.egui_ctx.clone();
        let (asker, prompts) = Asker::new(move || ctx.request_repaint());
        let saver = start_saver(&runtime, asker.clone());
        let ctx = cc.egui_ctx.clone();
        let mut tunnel_manager =
            Manager::new(runtime.clone(), asker.clone(), move || ctx.request_repaint());
        for tunnel in tunnels.iter().filter(|tunnel| tunnel.start) {
            tunnel_manager.start(tunnel, &profiles, true);
        }
        let update_found = mpsc::channel();
        if updates.check {
            update_check::start(&runtime, &cc.egui_ctx, update_found.0.clone(), false);
        }
        let (keymap, key_problems) = Keymap::new(!ALT_IS_META, &keys);
        let font_problem = match (font_problem, key_problems.first()) {
            (Some(font), _) => Some(font),
            (None, Some(first)) if key_problems.len() > 1 => {
                Some(format!("{first} (and {} more)", key_problems.len() - 1))
            }
            (None, first) => first.map(ToString::to_string),
        };
        Ok(App {
            keymap,
            update_found,
            scheme_read: mpsc::channel(),
            asker,
            prompts,
            dialog: None,
            form: None,
            form_test: None,
            import: None,
            imported: mpsc::channel(),
            palette: None,
            palette_button: egui::Rect::NOTHING,
            tmux: HashMap::new(),
            tmux_ask: None,
            broadcast: Broadcast::default(),
            saver,
            opened: mpsc::channel(),
            tunnel_text: String::new(),
            tunnel_started: mpsc::channel(),
            tunnels,
            tunnel_manager,
            tunnel_window: Tunnels::default(),
            form_aside: None,
            connecting: 0,
            notice: font_problem,
            profiles,
            folders,
            profiles_error,
            appearance,
            updates,
            keys,
            snippets,
            highlights,
            highlights_version: 1,
            highlight_window: None,
            appearance_window: None,
            bundle_window: None,
            keygen_window: None,
            guard: Guard::new(lock),
            clipboard_ask: None,
            paste_ask: None,
            snippet_window: None,
            recording: None,
            sidebar: Some(Sidebar::default()),
            quick: String::new(),
            about: false,
            sftp: HashMap::new(),
            file_drop: FileDrop::new(cc),
            picker: Picker::default(),
            transfer: None,
            home_shown: tabs.is_empty(),
            full_screen: false,
            tab_count: tabs.len(),
            tab_in_view: None,
            tabs,
            home: Home::default(),
            area: split::Rect { x: 0.0, y: 0.0, w: 800.0, h: 500.0 },
            theme: Theme::default(),
            has_bold,
            title: None,
            runtime,
            size: START_SIZE,
            typed_at: std::time::Instant::now(),
            zoom: 0.0,
            zoom_rest: 0.0,
            points: 0.0,
            renaming: None,
        })
    }
}

/// Name of the bold monospace face and of the font family built on it.
const BOLD_FONT: &str = "wharfterm-bold-mono";

/// Name of the user's font file face, put in front of the monospace family.
const USER_FONT: &str = "wharfterm-user-mono";

/// Install the fonts: the user's font file `user` (if set and usable) in
/// front of the regular monospace faces, and the system's bold monospace
/// face (if there is one) as the family `BOLD_FONT`. Returns whether a bold
/// face was found, and why the font file is not used.
fn install_fonts(ctx: &egui::Context, user: Option<&Path>) -> (bool, Option<String>) {
    let (user, problem) = match user.map(fonts::load_file) {
        Some(Ok(loaded)) => (Some(loaded), None),
        Some(Err(problem)) => (None, Some(problem)),
        None => (None, None),
    };
    let bold = fonts::load_bold_mono();
    let has_bold = bold.is_some();
    let mut definitions = font_definitions(user, bold);
    add_script_fallbacks(&mut definitions);
    ctx.set_fonts(definitions);
    (has_bold, problem)
}

/// egui's fonts plus the user's face and the bold family. The bold family
/// falls back to the regular monospace faces for glyphs it lacks.
fn font_definitions(
    user: Option<fonts::Loaded>,
    bold: Option<fonts::Loaded>,
) -> egui::FontDefinitions {
    fn add(definitions: &mut egui::FontDefinitions, name: &str, loaded: fonts::Loaded) {
        let mut data = egui::FontData::from_owned(loaded.bytes);
        data.index = loaded.index;
        definitions.font_data.insert(name.to_owned(), Arc::new(data));
    }
    let mut definitions = egui::FontDefinitions::default();
    if let Some(user) = user {
        add(&mut definitions, USER_FONT, user);
        let regular = definitions.families.entry(egui::FontFamily::Monospace).or_default();
        regular.insert(0, USER_FONT.to_owned());
    }
    if let Some(bold) = bold {
        add(&mut definitions, BOLD_FONT, bold);
        let regular = definitions.families.get(&egui::FontFamily::Monospace);
        let mut family = vec![BOLD_FONT.to_owned()];
        family.extend(regular.into_iter().flatten().cloned());
        definitions.families.insert(egui::FontFamily::Name(BOLD_FONT.into()), family);
    }
    style::add_icon_font(&mut definitions);
    definitions
}

/// System faces with Arabic and Hebrew, last in each family (bold
/// included), so those letters are drawn instead of boxes.
fn add_script_fallbacks(definitions: &mut egui::FontDefinitions) {
    let mut add = |name: String, loaded: fonts::Loaded, mono: bool| {
        let mut data = egui::FontData::from_owned(loaded.bytes);
        data.index = loaded.index;
        definitions.font_data.insert(name.clone(), Arc::new(data));
        for (family, faces) in definitions.families.iter_mut() {
            let wanted = match family {
                egui::FontFamily::Proportional => !mono,
                egui::FontFamily::Monospace => mono,
                egui::FontFamily::Name(named) => mono && named.as_ref() == BOLD_FONT,
            };
            if wanted {
                faces.push(name.clone());
            }
        }
    };
    for (n, loaded) in fonts::load_mono_fallbacks().into_iter().enumerate() {
        add(format!("wharfterm-script-mono-{n}"), loaded, true);
    }
    for (n, loaded) in fonts::load_ui_fallbacks().into_iter().enumerate() {
        add(format!("wharfterm-script-ui-{n}"), loaded, false);
    }
}

/// A colour scheme file read and parsed, or why not.
type SchemeRead = Result<Vec<wharfterm_core::scheme::UserScheme>, String>;

/// Pick the terminal colors and egui's own (dark or light) from the setting
/// and, for `system`, from the operating system; checked every frame, so a
/// switch of the system's theme is followed.
fn apply_appearance(ctx: &egui::Context, appearance: &Appearance, theme: &mut Theme) {
    let dark = appearance.is_dark(ctx.system_theme().map(|t| t == egui::Theme::Dark));
    let wanted = if dark { egui::Theme::Dark } else { egui::Theme::Light };
    if ctx.theme() != wanted {
        ctx.set_theme(wanted);
    }
    let colors = Theme::of(appearance, dark);
    if *theme != colors {
        *theme = colors;
    }
}

/// The monospace face of the style, at the size the settings ask for with
/// `zoom` points added (Ctrl+wheel), kept inside the sizes Settings allows.
fn terminal_font(style: &egui::Style, appearance: &Appearance, zoom: f32) -> egui::FontId {
    let font = egui::TextStyle::Monospace.resolve(style);
    let size = appearance.font_points().unwrap_or(font.size) + zoom;
    let (low, high) = (appearance::FONT_SIZES.start(), appearance::FONT_SIZES.end());
    egui::FontId::new(size.clamp(f32::from(*low), f32::from(*high)), font.family)
}

/// The zoom after `steps` more points, the font being `points` big now with
/// `zoom` in it; the size stays inside the sizes Settings allows.
fn zoomed(points: f32, zoom: f32, steps: i32) -> f32 {
    let (low, high) = (appearance::FONT_SIZES.start(), appearance::FONT_SIZES.end());
    let size = (points + steps as f32).clamp(f32::from(*low), f32::from(*high));
    zoom + size - points
}

/// Zoom steps (one point each) asked for by Ctrl+wheel (Cmd+wheel on macOS)
/// and trackpad pinches in `events`, with `rest`, the part of a step kept
/// from earlier frames so a touchpad's small movements add up.
fn zoom_steps(events: &[egui::Event], rest: &mut f32) -> i32 {
    for event in events {
        match event {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } if modifiers.command => {
                *rest += match unit {
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * 3.0,
                    egui::MouseWheelUnit::Point => delta.y / 50.0,
                };
            }
            egui::Event::Zoom(factor) if *factor > 0.0 => *rest += factor.ln() / 0.1,
            _ => {}
        }
    }
    let steps = rest.trunc();
    *rest -= steps;
    steps as i32
}

/// The faces a frame draws with.
struct Faces {
    regular: egui::FontId,
    /// The bold face and the extra spacing that gives its glyphs the
    /// regular face's cell width.
    bold: Option<(egui::FontId, f32)>,
}

struct App {
    /// Each tab is a layout of split panes.
    tabs: Tabs<Layout<Term>>,
    /// Which panes typed input and pastes go to besides the focused one.
    broadcast: Broadcast,
    /// Last area of the panes, for moving the focus between them.
    area: split::Rect,
    theme: Theme,
    /// Whether `install_fonts` found a bold face.
    has_bold: bool,
    /// The window title last set from the program's title.
    title: Option<String>,
    runtime: Handle,
    /// Last size of the terminal area, for new tabs.
    size: (u16, u16),
    /// When keys were last typed into a pane: a blinking cursor stays lit
    /// from then on for a while.
    typed_at: std::time::Instant,
    /// Points added to the terminal font by Ctrl+wheel or Zoom in/out, for
    /// this window only (not saved); and the part of a step not yet taken.
    zoom: f32,
    zoom_rest: f32,
    /// The terminal font size of the last frame, zoom included.
    points: f32,
    /// The tab being renamed and the name typed so far; it takes the keyboard.
    renaming: Option<(usize, String)>,
    /// Saved profiles, read once at start, and why they could not be.
    profiles: Vec<Profile>,
    /// Folders made in the session tree, kept even while empty.
    folders: Vec<String>,
    profiles_error: Option<String>,
    /// Theme and font settings, kept in the profile file.
    appearance: Appearance,
    /// The `[updates]` table, kept so saving the profile file keeps it.
    updates: wharfterm_core::update::Updates,
    /// The `[keys]` table (keyboard shortcuts), kept so saving keeps it.
    keys: std::collections::BTreeMap<String, String>,
    /// The shortcuts: the defaults with `keys` on top.
    keymap: Keymap,
    /// Answers of the update check (`update_check`).
    update_found: (mpsc::Sender<update_check::Found>, mpsc::Receiver<update_check::Found>),
    /// Colour scheme files read for the settings window, or why not.
    scheme_read: (mpsc::Sender<SchemeRead>, mpsc::Receiver<SchemeRead>),
    /// Snippets for every session, kept in the profile file.
    snippets: Vec<Snippet>,
    /// Highlight rules for every session, kept in the profile file.
    highlights: Vec<Highlight>,
    /// Counts changes to `highlights`, so panes pick up new rules.
    highlights_version: u64,
    /// The window editing `highlights`, while open, and what is wrong with them.
    highlight_window: Option<(Vec<highlight_edit::Row>, Option<String>)>,
    /// The window editing `appearance`, while open, and what is wrong with it.
    appearance_window: Option<(appearance_edit::Form, Option<String>)>,
    /// The lock screen, and when it comes up.
    guard: Guard,
    /// The encrypted export/import window, while open (palette).
    bundle_window: Option<bundle_view::Form>,
    keygen_window: Option<keygen_view::Form>,
    /// A program's request to read the clipboard, waiting for the user's
    /// answer (only with `osc52_read` on).
    clipboard_ask: Option<ClipboardAsk>,
    /// A paste of several lines, shown to be edited and confirmed first.
    paste_ask: Option<PasteAsk>,
    /// The window editing `snippets`, while open, and what is wrong with them.
    snippet_window: Option<(Vec<snippet_edit::Row>, Option<String>)>,
    /// A macro being recorded: the pane typed into and the bytes it was sent.
    recording: Option<(u64, Vec<u8>)>,
    /// The session tree sidebar, while open.
    sidebar: Option<Sidebar>,
    /// The quick connect line of the toolbar, being typed.
    quick: String,
    /// The start page is shown instead of the active tab.
    home_shown: bool,
    /// Nothing but the panes, on the whole screen.
    full_screen: bool,
    /// How many tabs there were last frame: a new one hides the start page.
    tab_count: usize,
    /// The tab last scrolled into view in the tab bar: a newly chosen tab is
    /// scrolled to once, then the wheel may move away from it.
    tab_in_view: Option<usize>,
    home: Home,
    /// The About window is open.
    about: bool,
    /// The SFTP panels of SSH panes, by pane id; the right side panel
    /// shows the focused pane's.
    sftp: HashMap<u64, Hosts>,
    /// Files dragged onto the window.
    file_drop: FileDrop,
    /// The system's file dialog, for the Browse buttons.
    picker: Picker,
    /// The XMODEM/YMODEM form, then its transfer's status.
    transfer: Option<TransferForm>,
    /// Sessions connected off the UI thread, with where they go.
    opened: (mpsc::Sender<Opened>, mpsc::Receiver<Opened>),
    /// The forward being typed in a tab's "Tunnels" menu.
    tunnel_text: String,
    /// Forwards added from that menu, started off the UI thread, with the
    /// id of their pane.
    tunnel_started: (mpsc::Sender<PaneTunnel>, mpsc::Receiver<PaneTunnel>),
    /// The saved tunnels, kept in the profile file, what runs of them, and
    /// their window.
    tunnels: Vec<SavedTunnel>,
    tunnel_manager: Manager,
    tunnel_window: Tunnels,
    /// The new session as filled in, while the New session window shows the
    /// tunnel form.
    form_aside: Option<Form>,
    /// How many connections are still under way.
    connecting: usize,
    /// The last connection error, shown in the sidebar.
    notice: Option<String>,
    /// Asks the person for passwords and host key decisions; its questions
    /// arrive at `prompts` and are shown one at a time as `dialog`.
    asker: Asker,
    prompts: mpsc::Receiver<Prompt>,
    dialog: Option<Dialog>,
    /// The profile form, while open, and what is wrong with it.
    form: Option<(Form, Option<String>)>,
    /// The form's "Test connection", while running and after.
    form_test: Option<Probe>,
    /// The form to import other programs' sessions, while open, and the
    /// profiles read for it off the UI thread.
    import: Option<ImportForm>,
    imported: (mpsc::Sender<ImportResult>, mpsc::Receiver<ImportResult>),
    /// The command palette, while open (Ctrl+Shift+P; Cmd+P or Cmd+Shift+P on macOS).
    palette: Option<Palette>,
    /// Where the toolbar's "All commands" button is: a press there is left
    /// to the button, which closes the open palette itself.
    palette_button: egui::Rect,
    /// What of each tmux is on show, by the pane it runs in.
    tmux: HashMap<u64, tmux_tabs::Shown>,
    /// The question before something in tmux is ended.
    tmux_ask: Option<tmux_tabs::Ask>,
    /// Writes `profiles.toml` off the UI thread, newest list last.
    saver: tokio::sync::mpsc::UnboundedSender<ProfileFile>,
}

/// A task that writes each profile file it gets to `profiles.toml`, in
/// order; a file overtaken by a newer one before it was written is skipped.
/// Errors are told through `asker`.
fn start_saver(runtime: &Handle, asker: Asker) -> tokio::sync::mpsc::UnboundedSender<ProfileFile> {
    let (sender, mut files) = tokio::sync::mpsc::unbounded_channel::<ProfileFile>();
    runtime.spawn(async move {
        while let Some(mut file) = files.recv().await {
            while let Ok(newer) = files.try_recv() {
                file = newer;
            }
            let Some(path) = ProfileFile::default_path() else {
                asker.tell("No configuration directory: the profiles were not saved");
                continue;
            };
            let error = match tokio::task::spawn_blocking(move || file.save(&path)).await {
                Ok(Ok(())) => continue,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            asker.tell(&format!("The profiles were not saved: {error}"));
        }
    });
    sender
}

/// The profiles read from a file to import, or why they could not be.
type ImportResult = Result<Vec<Profile>, String>;

/// The import form: which program, which file, and how it went.
struct ImportForm {
    source: Source,
    file: String,
    error: Option<String>,
    /// The file is being read.
    reading: bool,
}

impl ImportForm {
    fn new(source: Source) -> ImportForm {
        ImportForm { source, file: default_import_file(source), error: None, reading: false }
    }
}

/// The usual file of `source`, or nothing to show.
fn default_import_file(source: Source) -> String {
    source.default_file().map(|file| file.display().to_string()).unwrap_or_default()
}

/// What an import did, for the sidebar.
fn import_notice(source: Source, added: usize, found: usize) -> String {
    let skipped = found - added;
    match (found, skipped) {
        (0, _) => format!("No sessions found in the {}", source.label()),
        (_, 0) => format!("Imported {added} sessions"),
        _ => format!("Imported {added} sessions, {skipped} skipped (name taken)"),
    }
}

/// The question being shown, and the secret typed so far.
struct Dialog {
    prompt: Prompt,
    typed: String,
}

/// Where a new session is put.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// A new tab after the active one.
    NewTab,
    /// A new tab right after the tab at this index.
    After(usize),
    /// A new pane beside the focused one of the active tab.
    Split(Axis),
    /// In the pane with this id, whose session dropped (reconnecting).
    Restart(u64),
    /// The same, tried by itself: no questions are asked.
    Retry(u64),
    /// In the pane with this id, put up when the connection was asked for
    /// and waiting for it since.
    Fill(u64),
}

/// A connection made off the UI thread.
struct Opened {
    origin: Origin,
    place: Place,
    size: (u16, u16),
    result: Result<(Session, ssh::Tunnels), String>,
    /// An automatic retry needed an answer from the user (and got none).
    asked: bool,
}

/// State of the session tree sidebar.
#[derive(Default)]
struct Sidebar {
    search: String,
    /// Full paths of the folders the user closed.
    closed: HashSet<String>,
    /// A folder's new name being typed in its menu: (folder path, name).
    renaming: Option<(String, String)>,
    /// A new folder's name being typed in a menu: (parent path, name).
    naming: Option<(String, String)>,
    /// The session last clicked once: highlighted; a double click opens it.
    selected: Option<String>,
}

/// A change to a folder of the session tree, from its menu.
enum FolderChange {
    New { parent: String, name: String },
    Rename { path: String, name: String },
    Delete(String),
}

/// A session tree row as a drag source (`dragged`) and as a place to drop
/// into folder `to`: outlined while something is held over it.
fn tree_dnd(
    ui: &egui::Ui,
    row: &egui::Response,
    dragged: Dragged,
    to: &str,
    dropped: &mut Option<(Dragged, String)>,
) {
    row.dnd_set_drag_payload(dragged);
    if row.dnd_hover_payload::<Dragged>().is_some() {
        let stroke = egui::Stroke::new(1.5_f32, ui.visuals().selection.stroke.color);
        ui.painter().rect_stroke(row.rect, 6.0, stroke, egui::StrokeKind::Inside);
    }
    if let Some(payload) = row.dnd_release_payload::<Dragged>() {
        *dropped = Some(((*payload).clone(), to.to_owned()));
    }
}

/// The two "New" items of the session tree's menus, for folder `parent`
/// (`""`: the top): New session, New folder (its name typed in a submenu).
fn new_items(
    ui: &mut egui::Ui,
    parent: &str,
    bar: &mut Sidebar,
    edit: &mut Option<Form>,
    change: &mut Option<FolderChange>,
) {
    let here = if parent.is_empty() { "" } else { " here" };
    if ui.button(format!("{}  New session{here}...", icon::PLUS)).clicked() {
        *edit = Some(Form::new(parent));
        ui.close();
    }
    ui.menu_button(format!("{}  New folder{here}", icon::FOLDER_PLUS), |ui| {
        if bar.naming.as_ref().is_none_or(|(at, _)| at != parent) {
            bar.naming = Some((parent.to_owned(), String::new()));
        }
        let Some((_, typed)) = &mut bar.naming else { return };
        let edit = egui::TextEdit::singleline(typed).hint_text("Folder name").desired_width(160.0);
        let field = ui.add(edit);
        if !field.has_focus() && typed.is_empty() {
            field.request_focus();
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let valid = session_tree::valid_name(typed);
        let create = ui.add_enabled(valid, style::primary_button("Create"));
        if valid && (enter || create.clicked()) {
            *change = Some(FolderChange::New { parent: parent.to_owned(), name: typed.clone() });
            bar.naming = None;
            ui.close();
        }
    });
}

/// The right-click menu of folder `path` (named `name`, `count` sessions
/// in it): New session here, New folder here, Rename folder, Delete folder.
fn folder_menu(
    ui: &mut egui::Ui,
    path: &str,
    name: &str,
    count: usize,
    bar: &mut Sidebar,
    edit: &mut Option<Form>,
    change: &mut Option<FolderChange>,
) {
    new_items(ui, path, bar, edit, change);
    ui.separator();
    ui.menu_button(format!("{}  Rename folder", icon::PENCIL_SIMPLE), |ui| {
        if bar.renaming.as_ref().is_none_or(|(at, _)| at != path) {
            bar.renaming = Some((path.to_owned(), name.to_owned()));
        }
        let Some((_, typed)) = &mut bar.renaming else { return };
        let field = ui.add(egui::TextEdit::singleline(typed).desired_width(160.0));
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let valid = session_tree::valid_name(typed);
        let rename = ui.add_enabled(valid, style::primary_button("Rename"));
        if valid && (enter || rename.clicked()) {
            *change = Some(FolderChange::Rename { path: path.to_owned(), name: typed.clone() });
            bar.renaming = None;
            ui.close();
        }
    });
    ui.menu_button(format!("{}  Delete folder", icon::TRASH), |ui| {
        let parent = match session_tree::parent_folder(path) {
            "" => "the top".to_owned(),
            parent => format!("\"{parent}\""),
        };
        let what = match count {
            0 => "It has no sessions; its folders go".to_owned(),
            1 => "The session in it goes".to_owned(),
            _ => format!("The {count} sessions in it go"),
        };
        ui.label(format!("{what} to {parent}."));
        if ui.button(format!("Delete folder \"{name}\"")).clicked() {
            *change = Some(FolderChange::Delete(path.to_owned()));
            ui.close();
        }
    });
}

/// The saved profiles and, if they could not be read, why. Read on the UI
/// thread once before the first frame: a small local file.
fn load_profiles() -> (ProfileFile, Option<String>) {
    let Some(path) = ProfileFile::default_path() else {
        return (ProfileFile::default(), Some("No configuration directory".to_owned()));
    };
    match ProfileFile::load(&path) {
        Ok(file) => (file, None),
        Err(e) => (ProfileFile::default(), Some(format!("Cannot read {}: {e}", path.display()))),
    }
}

/// How a tab's session was made, so that it can be made again.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    /// The user's shell on this machine.
    LocalShell,
    /// A saved profile, as it was when the tab was opened; `reconnect`:
    /// try again by itself when the connection fails; `log`: log the
    /// session from the start.
    Profile { name: String, target: Target, reconnect: bool, log: Option<LogFormat> },
    /// A line typed in the quick connect bar, and what it means.
    Quick { text: String, target: Target },
}

/// What a tab's session connects to; `None` for the local shell.
fn origin_target(origin: &Origin) -> Option<&Target> {
    match origin {
        Origin::LocalShell => None,
        Origin::Profile { target, .. } | Origin::Quick { target, .. } => Some(target),
    }
}

/// The saved profile a tab was opened from.
fn profile_name(origin: &Origin) -> Option<&str> {
    match origin {
        Origin::Profile { name, .. } => Some(name),
        Origin::LocalShell | Origin::Quick { .. } => None,
    }
}

/// What a tab holds: a pane and the state of the mouse and search over it.
struct Term {
    /// Whether the pane is on the window now: in the tab that is open, and
    /// not behind the start page. Read by the pane's waker.
    shown: Arc<AtomicBool>,
    /// The connection is still being made: the pane was put up at the
    /// click and says so, and `fill` gives it the session.
    opening: bool,
    pane: Pane,
    origin: Origin,
    /// The button whose press was reported to the program, until released.
    held: Option<mouse::Button>,
    /// The cell the pointer was last seen in.
    pointer_cell: Option<(u16, u16)>,
    /// Wheel movement smaller than a line, kept for the next event.
    wheel_rest: f32,
    /// How far the wheel has turned without a pause; the further, the faster
    /// the history scrolls.
    wheel_run: marking::WheelRun,
    /// The left button is down and drags a selection.
    selecting: bool,
    /// Where the pointer last was while selecting.
    marking_at: egui::Pos2,
    /// Lines a second the view scrolls because the pointer is past the
    /// pane's top (positive) or bottom while selecting, and the part of a
    /// line not scrolled yet.
    edge_scroll: (f32, f32),
    /// Seconds the view has scrolled that way without a stop; the longer, the
    /// faster.
    edge_held: f32,
    /// When the mouse finished a selection, for its glow and label.
    marked_at: Option<f64>,
    /// The text of a selection the mouse has just finished, for "copy on
    /// select"; taken by the caller of `mouse`.
    selected_now: Option<String>,
    /// Text a middle click pasted into this pane; taken by the caller of
    /// `mouse`, which may ask first.
    middle_paste: Option<String>,
    /// Time, cell and count of the last click that started a selection.
    last_click: Option<(f64, (u16, u16), u8)>,
    /// The search bar, while it is open; it takes the keyboard.
    search: Option<SearchBar>,
    /// Names this pane while it lives, for a reconnect to find it.
    id: u64,
    /// The session dropped with an error and may be made again.
    dropped: Option<Dropped>,
    /// The SSH profile's forwards on this pane's connection; listeners
    /// stop when this is cleared.
    tunnels: ssh::Tunnels,
    /// A notify rule's text arrived while this pane was not in view.
    alerted: bool,
    /// The version of the highlight rules this pane watches for.
    watching: u64,
    /// The address under the pointer while Ctrl (Cmd) is held: underlined,
    /// opened on click.
    link: Option<wharfterm_term::Link>,
    /// Miftah: passwords at the prompts of this pane's session.
    miftah: Watch,
    /// The program may ask for the clipboard (OSC 52 read), as last told
    /// to the pane.
    reads_clipboard: bool,
    /// This is a pane of tmux.
    tmux: Option<tmux_tabs::TmuxPane>,
    /// How the desktop is shown, when the session is one.
    view: desktop_view::View,
}

/// A program asked to read the clipboard (OSC 52): which pane, the tab's
/// name for the question, and how to reply.
struct ClipboardAsk {
    id: u64,
    tab: String,
    read: wharfterm_term::ClipboardRead,
}

/// A paste of several lines waiting in the "Paste" window: the text as
/// edited there, the pane it goes to, the panes of its tab (for broadcast),
/// and whether it goes to that pane alone (a middle click).
struct PasteAsk {
    text: String,
    pane: u64,
    tab: Vec<u64>,
    only: bool,
}

/// Whether pasting `text` should be shown first: it has more than one line
/// (one line break at the end alone does not count).
fn several_lines(text: &str) -> bool {
    text.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
}

/// A forward started from a tab's menu, with the id of its pane.
type PaneTunnel = (u64, ssh::Tunnel);

/// A pane waiting to reconnect.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dropped {
    /// A reconnect is under way.
    reconnecting: bool,
    /// Tries that failed so far.
    failed: u32,
    /// When the connection was lost, or the user last asked for it back
    /// (egui's input time): the tries by itself end some time after.
    since: f64,
    /// When to try by itself (egui's input time, seconds), if the profile
    /// asks for that.
    retry_at: Option<f64>,
}

/// Stop forward `at` of a pane; a remote one is cancelled on the server off
/// the UI thread.
fn stop_forward(runtime: &Handle, term: &mut Term, at: usize) {
    let Some((note, remote)) = tunnel_view::stop(&mut term.tunnels.list, at) else { return };
    term.pane.note(&note);
    if let (Some((address, port)), Some(connection)) = (remote, &term.tunnels.connection) {
        let connection = connection.clone();
        runtime.spawn(async move {
            let _ = connection.cancel_remote(&address, port).await;
        });
    }
}

/// How long to wait before the next automatic reconnect after `failed`
/// failed tries: 1 s, doubling, at most 30 s.
pub(crate) fn reconnect_delay(failed: u32) -> f64 {
    2_f64.powi(failed.min(5) as i32).min(30.0)
}

/// How long a pane tries to reconnect by itself, in seconds.
const RECONNECT_FOR: f64 = 10.0 * 60.0;

/// What a log of a pane of this origin is named after.
fn log_name(origin: &Origin) -> &str {
    match origin {
        Origin::LocalShell => "shell",
        Origin::Profile { name, .. } => name,
        Origin::Quick { text, .. } => text,
    }
}

/// Whether panes of this origin reconnect by themselves: quick connects
/// always, profiles unless they turned it off.
fn reconnects_by_itself(origin: &Origin) -> bool {
    match origin {
        Origin::Profile { reconnect, .. } => *reconnect,
        Origin::Quick { .. } => true,
        Origin::LocalShell => false,
    }
}

/// Whether a pane whose session ended for `reason` waits to reconnect
/// instead of closing: only connections that failed, not a local shell
/// and not a session that ended normally.
fn may_reconnect(origin: &Origin, reason: &CloseReason) -> bool {
    matches!(reason, CloseReason::Error(_)) && *origin != Origin::LocalShell
}

/// The login automation of the profile a session was opened from, if it has any; its
/// password answer comes from the keychain under the profile's name.
fn expect_for(profiles: &[Profile], origin: &Origin) -> Option<Expect> {
    let Origin::Profile { name, .. } = origin else { return None };
    let profile = profiles.iter().find(|p| &p.name == name)?;
    let script = profile.expect_script()?;
    let store: Arc<dyn SecretStore> = Arc::new(KeychainStore::new());
    Some(Expect::new(script, Some((store, name.clone()))))
}

/// What Enter sends in a session: as the profile it was opened from says, else CR.
fn line_ending_for(profiles: &[Profile], origin: &Origin) -> LineEnding {
    let Origin::Profile { name, .. } = origin else { return LineEnding::Cr };
    profiles.iter().find(|p| &p.name == name).map_or(LineEnding::Cr, |p| p.line_ending)
}

/// Whether a session forwards X11: only when the profile it was opened from says so.
fn x11_for(profiles: &[Profile], origin: &Origin) -> bool {
    let Origin::Profile { name, .. } = origin else { return false };
    profiles.iter().any(|p| &p.name == name && p.x11)
}

/// The tab colour of the profile a session was opened from, if it has one.
fn color_for(profiles: &[Profile], origin: &Origin) -> Option<Rgb> {
    let Origin::Profile { name, .. } = origin else { return None };
    profiles.iter().find(|p| &p.name == name).and_then(Profile::rgb)
}

/// For an SSH session, where SFTP logs in; `None` for anything else.
/// Whether the tab's session has a break to send (serial lines and Telnet).
fn sends_break(origin: &Origin) -> bool {
    match origin {
        Origin::Profile { target, .. } | Origin::Quick { target, .. } => {
            matches!(target, Target::Serial { .. } | Target::Telnet { .. })
        }
        Origin::LocalShell => false,
    }
}

fn sftp_source(origin: &Origin) -> Option<SftpSource> {
    let (profile, target) = match origin {
        Origin::Profile { name, target, .. } => (Some(name.clone()), target),
        Origin::Quick { target, .. } => (None, target),
        Origin::LocalShell => return None,
    };
    match target {
        Target::Ssh { host, port, user, jump, proxy, key, post_quantum_only, .. } => {
            let target = ssh::profile_target(host, *port, user.as_deref());
            let (jump, proxy, key) = (jump.clone(), proxy.clone(), key.clone());
            let route = ssh::Route {
                jump,
                proxy,
                key,
                post_quantum_only: *post_quantum_only,
                ..ssh::Route::default()
            };
            Some(SftpSource { target, route, profile })
        }
        _ => None,
    }
}

impl Term {
    /// A tab on a new local shell (`shell`, the settings' program) of `size`
    /// cells, repainting `ctx` when there is something new to show.
    fn spawn(
        runtime: &Handle,
        ctx: &egui::Context,
        shell: ShellOptions,
        size: (u16, u16),
    ) -> wharfterm_core::Result<Term> {
        let mut shell_options = shell;
        (shell_options.cols, shell_options.rows) = size;
        let session = runtime.block_on(shell::spawn(shell_options))?;
        Ok(Term::new(session, Origin::LocalShell, runtime, ctx, size, None))
    }

    /// A tab showing `session`, which was made as `origin` says; `expect`
    /// answers its first output.
    fn new(
        session: Session,
        origin: Origin,
        runtime: &Handle,
        ctx: &egui::Context,
        size: (u16, u16),
        expect: Option<Expect>,
    ) -> Term {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let wake = ctx.clone();
        let miftah = Watch::new(Arc::new(KeychainStore::new()), move || wake.request_repaint());
        // VNC mostly shares a screen that others look at too.
        let size_of_desktop = match origin_target(&origin) {
            Some(Target::Rdp { .. }) => desktop_view::Size::Follow,
            _ => desktop_view::Size::Fit,
        };
        let shown = Arc::new(AtomicBool::new(true));
        let pane = Pane::start(session, size, runtime, waker(ctx, &shown), expect);
        Term {
            miftah,
            shown,
            opening: false,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            dropped: None,
            pane,
            origin,
            held: None,
            pointer_cell: None,
            wheel_rest: 0.0,
            wheel_run: marking::WheelRun::default(),
            selecting: false,
            marking_at: egui::Pos2::ZERO,
            edge_scroll: (0.0, 0.0),
            edge_held: 0.0,
            marked_at: None,
            selected_now: None,
            middle_paste: None,
            last_click: None,
            search: None,
            tunnels: ssh::Tunnels::default(),
            alerted: false,
            watching: 0,
            link: None,
            reads_clipboard: false,
            tmux: None,
            view: desktop_view::View::new(size_of_desktop),
        }
    }

    /// Keep the forwards started with this pane's connection, saying on
    /// the screen where each one listens or why it failed.
    fn set_tunnels(&mut self, tunnels: ssh::Tunnels) {
        for tunnel in &tunnels.list {
            self.pane.note(&ssh::describe(tunnel));
        }
        self.tunnels = tunnels;
    }
}

impl Term {
    /// The desktop on show, if this is one; its note when it has ended.
    fn desktop(&self) -> Option<wharfterm_core::desktop::Desktop> {
        self.tunnels.desktop.clone().filter(|_| self.dropped.is_none())
    }

    /// Log the session to a new file in the data directory, saying where.
    fn start_log(&self, format: LogFormat, ctx: &egui::Context) {
        let Some(dir) = session_log::default_dir() else {
            self.pane.note("Cannot log: this system has no data directory");
            return;
        };
        let name = session_log::file_name(log_name(&self.origin), SystemTime::now(), format);
        let path = dir.join(name);
        self.pane.note(&format!("Logging to {}", path.display()));
        let ctx = ctx.clone();
        self.pane.start_log(path, format, move || ctx.request_repaint());
    }

    /// Wait to reconnect after `failed` failed tries, saying `what`
    /// happened and what comes next. Down since `since`, for too long or
    /// without `may_retry`, only Enter reconnects.
    fn wait(&mut self, what: &str, failed: u32, since: f64, now: f64, may_retry: bool) {
        // The connection is gone: free the listening ports for the next one.
        self.tunnels = ssh::Tunnels::default();
        let by_itself = may_retry && reconnects_by_itself(&self.origin);
        let delay = reconnect_delay(failed);
        let retry_at = Some(now + delay).filter(|at| by_itself && at - since <= RECONNECT_FOR);
        self.dropped = Some(Dropped { reconnecting: false, failed, since, retry_at });
        let next = match retry_at {
            Some(_) => format!("Reconnecting in {delay} s; Enter reconnects now."),
            None if by_itself => {
                let minutes = RECONNECT_FOR / 60.0;
                format!("Gave up after {minutes} minutes. {RECONNECT_HINT}")
            }
            None => RECONNECT_HINT.to_owned(),
        };
        self.pane.note(&format!("{what}. {next}"));
    }
}

/// How often the window is drawn for the output of panes that are not on
/// it (in another tab, or behind the start page): their tab's name and marks
/// follow at this pace, and nothing else of them is to be seen.
const HIDDEN_PACE: std::time::Duration = std::time::Duration::from_millis(250);

/// What a pane calls when its session has something new: draw the window
/// now if the pane is on it (`shown`), else within [`HIDDEN_PACE`]. A busy
/// program in a tab nobody looks at then costs four frames a second, not
/// one for each piece of its output.
fn waker(ctx: &egui::Context, shown: &Arc<AtomicBool>) -> impl Fn() + Send + 'static {
    let (ctx, shown) = (ctx.clone(), shown.clone());
    move || match shown.load(Ordering::Relaxed) {
        true => ctx.request_repaint(),
        false => ctx.request_repaint_after(HIDDEN_PACE),
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        // Closing the tab (or the window) ends its session too.
        self.pane.close();
    }
}

/// The scrollback search bar.
#[derive(Default)]
struct SearchBar {
    text: String,
    regex: bool,
    /// The pattern compiled for `text` and `regex` as they were then.
    compiled: Option<(String, bool, Search)>,
    /// "no match" or the pattern error, shown next to the field.
    status: Option<String>,
    /// The field still has to take the keyboard focus.
    focus: bool,
    /// Where the matches are, as parts of the way down the history and
    /// screen (0 top, 1 bottom) when last searched: marks on the scrollbar.
    marks: Vec<f32>,
}

/// At most this many matches are marked on the scrollbar.
const MARK_LIMIT: usize = 2000;

impl SearchBar {
    /// Find the next match (older or newer) and select it.
    fn run(&mut self, screen: &mut Terminal, older: bool) {
        self.status = None;
        self.marks.clear();
        if self.text.is_empty() {
            return;
        }
        let stale = match &self.compiled {
            Some((text, regex, _)) => *text != self.text || *regex != self.regex,
            None => true,
        };
        if stale {
            match Search::new(&self.text, self.regex) {
                Ok(search) => self.compiled = Some((self.text.clone(), self.regex, search)),
                Err(e) => {
                    self.compiled = None;
                    self.status = Some(e);
                    return;
                }
            }
        }
        let found = match &mut self.compiled {
            Some((_, _, search)) => {
                let total = (screen.history_len() + usize::from(screen.size().1)).max(1);
                let lines = screen.match_lines(search, MARK_LIMIT);
                self.marks = lines.iter().map(|&line| (line as f32 + 0.5) / total as f32).collect();
                screen.find(search, older)
            }
            None => false,
        };
        if !found {
            self.status = Some("no match".to_owned());
        }
    }
}

/// Where the grid is in the window.
struct Grid {
    area: egui::Rect,
    cell: egui::Vec2,
    cols: u16,
    rows: u16,
}

impl Grid {
    /// The cell under `pos`, clamped to the grid.
    fn cell_at(&self, pos: egui::Pos2) -> (u16, u16) {
        let offset = pos - self.area.min;
        let index = |at: f32, step: f32, count: u16| {
            if step <= 0.0 {
                return 0;
            }
            (at / step).floor().clamp(0.0, f32::from(count.saturating_sub(1))) as u16
        };
        (index(offset.x, self.cell.x, self.cols), index(offset.y, self.cell.y, self.rows))
    }

    /// Whether `pos` is on the right half of its cell.
    fn right_half(&self, pos: egui::Pos2) -> bool {
        let x = pos.x - self.area.min.x;
        self.cell.x > 0.0 && x.rem_euclid(self.cell.x) >= self.cell.x / 2.0
    }
}

/// Seconds between clicks on the same cell that make a double or triple click.
const MULTI_CLICK: f64 = 0.4;

/// The click count of a press at `cell` at time `now`: 1, 2, 3 for clicks in
/// quick succession on one cell, then 1 again.
fn click_count(last: Option<(f64, (u16, u16), u8)>, now: f64, cell: (u16, u16)) -> u8 {
    match last {
        Some((time, at, count)) if at == cell && now - time <= MULTI_CLICK => count % 3 + 1,
        _ => 1,
    }
}

/// Whether a window (or another layer above `ui`'s) is under `pos`.
fn over_window(ui: &egui::Ui, pos: egui::Pos2) -> bool {
    ui.ctx().layer_id_at(pos).is_some_and(|layer| layer != ui.layer_id())
}

impl Term {
    /// Pointer events: reported to the program when it asks for them (Shift
    /// keeps the mouse for the terminal); otherwise the wheel scrolls the
    /// history, or sends arrow keys on the alternate screen. With Ctrl (Cmd
    /// on macOS) held an address under the pointer is a link: a click opens
    /// it. Returns why opening one failed.
    fn mouse(&mut self, ui: &egui::Ui, grid: &Grid, modes: &Modes) -> Option<String> {
        let (events, mods) = ui.input(|i| (i.events.clone(), i.modifiers));
        let (wheel, hover) = ui.input(|i| (i.raw_scroll_delta.y, i.pointer.hover_pos()));
        // With Ctrl (Cmd) held the wheel zooms (see `zoom_steps`).
        let wheel = if mods.command { 0.0 } else { wheel };
        let now = ui.input(|i| i.time);
        let busy = self.selecting || self.held.is_some();
        let pointer = hover.filter(|_| !busy);
        let link = pointer.and_then(|pos| self.link_under(grid, pos));
        if link != self.link {
            // The status bar, drawn before the panes, shows it next frame.
            ui.ctx().request_repaint();
            self.link = link;
        }
        if self.link.is_some() && mods.command {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let mut failed = None;
        for event in events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if modifiers.command && !busy && self.link_under(grid, pos).is_some() => {
                    if let Some(link) = self.link_under(grid, pos) {
                        failed = link_open::open(&link.url).err();
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    let button = match button {
                        egui::PointerButton::Primary => mouse::Button::Left,
                        egui::PointerButton::Middle => mouse::Button::Middle,
                        egui::PointerButton::Secondary => mouse::Button::Right,
                        _ => continue,
                    };
                    let (col, row) = grid.cell_at(pos);
                    let m = mouse_mods(modifiers);
                    let reported = modes.mouse != MouseMode::Off && !modifiers.shift;
                    let press = pressed && grid.area.contains(pos);
                    if press && reported {
                        let action = mouse::Action::Press(button);
                        if let Some(bytes) = mouse::encode(action, col, row, m, modes) {
                            self.held = Some(button);
                            self.pane.send(bytes);
                        }
                    } else if press && button == mouse::Button::Left {
                        let count = click_count(self.last_click, now, (col, row));
                        self.last_click = Some((now, (col, row), count));
                        let kind = match count {
                            2 => SelectionKind::Word,
                            3 => SelectionKind::Line,
                            _ if modifiers.alt => SelectionKind::Block,
                            _ => SelectionKind::Simple,
                        };
                        let right = grid.right_half(pos);
                        self.pane.with_screen_mut(|s| s.start_selection(kind, col, row, right));
                        self.selecting = true;
                        self.marking_at = pos;
                        self.edge_scroll = (0.0, 0.0);
                        self.edge_held = 0.0;
                        self.marked_at = None;
                    } else if press && button == mouse::Button::Middle {
                        self.middle_paste = clipboard::middle_click_text();
                    } else if !pressed && button == mouse::Button::Left && self.selecting {
                        self.selecting = false;
                        if let Some(text) = self.pane.with_screen(|s| s.selection_text()) {
                            clipboard::set_primary(text.clone());
                            self.selected_now = Some(text);
                            self.marked_at = Some(now);
                        }
                    } else if !pressed && self.held == Some(button) {
                        self.held = None;
                        let action = mouse::Action::Release(button);
                        if let Some(bytes) = mouse::encode(action, col, row, m, modes) {
                            self.pane.send(bytes);
                        }
                    }
                }
                egui::Event::PointerMoved(pos) if self.selecting => {
                    self.marking_at = pos;
                    self.mark_to_pointer(grid);
                }
                egui::Event::PointerMoved(pos) => {
                    let cell = grid.cell_at(pos);
                    let inside = grid.area.contains(pos) || self.held.is_some();
                    if self.pointer_cell != Some(cell) && inside {
                        self.pointer_cell = Some(cell);
                        let action = mouse::Action::Motion(self.held);
                        let m = mouse_mods(mods);
                        if let Some(bytes) = mouse::encode(action, cell.0, cell.1, m, modes) {
                            self.pane.send(bytes);
                        }
                    }
                }
                _ => {}
            }
        }

        self.scroll_past_edge(ui, grid);

        // Wheel up goes back into the history. Movement below a line is
        // kept so slow touchpad scrolling adds up. Only the history scrolls
        // faster as it goes on: programs get the wheel as it turned.
        if grid.cell.y <= 0.0 {
            return failed;
        }
        let reported = modes.mouse != MouseMode::Off && !mods.shift && hover.is_some();
        let turned = wheel / grid.cell.y;
        let boost = match reported || mouse::wheel_keys(1, modes).is_some() {
            true => 1.0,
            false => self.wheel_run.boost(turned, now),
        };
        let lines = self.wheel_rest + turned * boost;
        let wheel = lines.trunc() as i32;
        self.wheel_rest = lines.fract();
        if wheel == 0 {
            return failed;
        }
        if let (true, Some(pos)) = (reported, hover) {
            let (col, row) = grid.cell_at(pos);
            let action = if wheel > 0 { mouse::Action::WheelUp } else { mouse::Action::WheelDown };
            for _ in 0..wheel.unsigned_abs() {
                if let Some(bytes) = mouse::encode(action, col, row, mouse_mods(mods), modes) {
                    self.pane.send(bytes);
                }
            }
        } else if let Some(keys) = mouse::wheel_keys(wheel, modes) {
            self.pane.send(keys);
        } else {
            self.pane.scroll(wheel);
            if self.selecting {
                self.mark_to_pointer(grid);
            }
        }
        failed
    }

    /// Extend the selection to the cell under the pointer.
    fn mark_to_pointer(&self, grid: &Grid) {
        let (col, row) = grid.cell_at(self.marking_at);
        let right = grid.right_half(self.marking_at);
        self.pane.with_screen_mut(|s| s.extend_selection(col, row, right));
    }

    /// While a selection is dragged past the pane's top or bottom, scroll
    /// that way and select on, also with the pointer held still; faster the
    /// longer it goes on.
    fn scroll_past_edge(&mut self, ui: &egui::Ui, grid: &Grid) {
        let (down, dt) = ui.input(|i| (i.pointer.primary_down(), i.stable_dt.min(0.1)));
        // A release the window never heard of ends the drag here.
        self.selecting &= down;
        let (top, bottom) = (grid.area.top(), grid.area.bottom());
        let speed = match self.selecting {
            true => marking::scroll_speed(self.marking_at.y, top, bottom, grid.cell.y),
            false => 0.0,
        };
        // Back inside the pane, or out at its other edge: slow again.
        let goes_on = speed * self.edge_scroll.0 > 0.0;
        self.edge_held = if goes_on { self.edge_held + dt } else { 0.0 };
        let speed = speed * marking::scroll_boost(self.edge_held);
        let rest = if speed == 0.0 { 0.0 } else { self.edge_scroll.1 + speed * dt };
        self.edge_scroll = (speed, rest.fract());
        if speed == 0.0 {
            return;
        }
        let lines = rest.trunc() as i32;
        if lines != 0 {
            self.pane.scroll(lines);
            self.mark_to_pointer(grid);
        }
        ui.ctx().request_repaint();
    }

    /// The address in the text at `pos`, if it is inside the pane.
    fn link_under(&self, grid: &Grid, pos: egui::Pos2) -> Option<wharfterm_term::Link> {
        if !grid.area.contains(pos) {
            return None;
        }
        let (col, row) = grid.cell_at(pos);
        self.pane.with_screen(|s| s.link_at(col, row))
    }
}

impl Term {
    /// The search bar at the top of the window, if open: Enter finds the
    /// next older match, Shift+Enter the next newer one, Esc closes.
    fn search_panel(&mut self, ctx: &egui::Context) {
        let Some(bar) = &mut self.search else { return };
        let mut close = false;
        let mut find = None;
        egui::TopBottomPanel::top("search").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Find:");
                let field = ui.text_edit_singleline(&mut bar.text);
                if std::mem::take(&mut bar.focus) {
                    field.request_focus();
                }
                let (enter, shift, escape) = ui.input(|i| {
                    let enter = i.key_pressed(egui::Key::Enter);
                    (enter, i.modifiers.shift, i.key_pressed(egui::Key::Escape))
                });
                if enter && field.lost_focus() {
                    find = Some(!shift);
                    field.request_focus();
                }
                ui.checkbox(&mut bar.regex, "Regex");
                if ui.button("Older").clicked() {
                    find = Some(true);
                }
                if ui.button("Newer").clicked() {
                    find = Some(false);
                }
                close = escape || ui.button("Close").clicked();
                if let Some(status) = &bar.status {
                    ui.label(status.as_str());
                }
            });
        });
        if let Some(older) = find {
            self.pane.with_screen_mut(|screen| bar.run(screen, older));
        }
        if close {
            self.search = None;
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.file_drop.feed(input);
        self.guard.feed(ctx, input);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Panes whose session ended close (dropping a `Term` closes its
        // pane), unless they wait to reconnect; so do tabs left without panes.
        let now = ctx.input(|i| i.time);
        apply_appearance(ctx, &self.appearance, &mut self.theme);
        self.mark_dropped(now);
        self.zmodem_starts();
        self.alerts(ctx);
        self.clipboard_reads();
        for tab in self.tabs.iter_mut() {
            let ended = |term: &Term| term.pane.closed().is_some() && term.dropped.is_none();
            drop(tab.item.close_where(ended));
        }
        drop(self.tabs.close_where(Layout::is_empty));
        self.follow_tmux(ctx);
        self.take_opened(ctx);
        let on_window = (!self.home_shown).then(|| self.tabs.active());
        for (index, tab) in self.tabs.iter().enumerate() {
            for term in tab.item.leaves() {
                term.shown.store(on_window == Some(index), Ordering::Relaxed);
            }
        }
        // A tab that just opened is shown; with none left, the start page is.
        if self.tabs.len() > self.tab_count {
            self.home_shown = false;
        }
        if self.tabs.is_empty() {
            self.home_shown = true;
        }
        self.tab_count = self.tabs.len();
        self.take_tunnels();
        self.take_imported();
        self.take_picked(ctx);
        while let Ok(found) = self.update_found.1.try_recv() {
            if let Some(notice) = update_check::notice(env!("CARGO_PKG_VERSION"), found) {
                self.notice = Some(notice);
            }
        }
        if self.guard.is_locked() {
            self.locked(ctx, now);
            return;
        }
        let (events, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
        let mut keyboard = Vec::with_capacity(events.len());
        // Settings ▸ Keyboard shortcuts waits for keys: they are its alone.
        let recording =
            self.appearance_window.as_ref().is_some_and(|(form, _)| form.recording.is_some());
        for event in events.into_iter().filter(|_| !recording) {
            // The keymap first: the user's `[keys]` over the defaults; a
            // freed key goes to the program in the pane untouched.
            if let Some(chord) = keymap::Chord::from_event(&event) {
                if self.keymap.is_freed(chord) {
                    keyboard.push(event);
                    continue;
                }
                if self.keymap.is_palette(chord) {
                    self.palette = match self.palette.take() {
                        Some(_) => None,
                        None => Some(Palette::new()),
                    };
                    continue;
                }
                if let Some(command) = self.keymap.command(chord) {
                    self.run_command(ctx, command);
                    continue;
                }
            }
            // Copy, Cut and Paste stand for Ctrl/Cmd+C, X, V: a freed one
            // goes to the pane as that key, one given to another command
            // runs it; otherwise they copy and paste as before.
            if let Some(chord) = keymap::Chord::from_clipboard_event(&event, mods) {
                if self.keymap.is_freed(chord) {
                    let (key, modifiers) = (chord.key, mods);
                    let physical_key = None;
                    let pressed = true;
                    let repeat = false;
                    keyboard.push(egui::Event::Key {
                        key,
                        physical_key,
                        pressed,
                        repeat,
                        modifiers,
                    });
                    continue;
                }
                match self.keymap.command(chord) {
                    None | Some(Command::Copy | Command::Paste) => {}
                    Some(command) => {
                        self.run_command(ctx, command);
                        continue;
                    }
                }
            }
            if is_shortcut(&event, egui::Key::P) {
                self.palette = match self.palette.take() {
                    Some(_) => None,
                    None => Some(Palette::new()),
                };
                continue;
            }
            match tab_action(&event) {
                Some(action) => self.tab_action(ctx, action),
                None => keyboard.push(event),
            }
        }
        // Tab belongs to the shell (completion), not to egui's focus
        // traversal: without this the first Tab focuses a menu button and
        // every key after it misses the terminal.
        if self.terminal_has_keys(ctx) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        self.keep_full_screen(ctx);
        self.release_keys();
        if !self.full_screen {
            self.top_bars(ctx);
            self.status_bar(ctx);
            self.sidebar(ctx);
            self.tab_bar(ctx);
        }
        self.about_window(ctx);
        self.sftp_panel(ctx);
        self.transfer_window(ctx);
        self.tunnels_window(ctx);
        self.dialog(ctx);
        self.profile_form(ctx);
        if self.form.is_none() && self.tunnel_window.form.is_none() {
            // Closed: what was filled in for the other kinds goes too.
            (self.form_aside, self.tunnel_window.aside) = (None, None);
        }
        self.snippet_window(ctx);
        self.highlight_window(ctx);
        self.appearance_window(ctx);
        self.clipboard_window(ctx);
        self.paste_window(ctx);
        self.tmux_window(ctx);
        self.bundle_window(ctx);
        if let Some(form) = &mut self.keygen_window
            && form.show(ctx, &self.runtime)
        {
            self.keygen_window = None;
        }
        self.import_window(ctx);
        match self.palette_window(ctx) {
            Some(Choice::Command(command)) => self.run_command(ctx, command),
            Some(Choice::Snippet(n)) => self.send_snippet(self.tabs.active(), n),
            None => {}
        }
        // Keys the SFTP list uses are its own while it has them.
        if self.sftp_has_keys() {
            keyboard.retain(|event| match event {
                egui::Event::Key { key, modifiers, .. } => {
                    crate::sftp_panel::list_key(*key, *modifiers).is_none()
                }
                _ => true,
            });
        }
        let busy = ctx.wants_keyboard_input()
            || self.home_shown
            || self.dialog.is_some()
            || self.form.is_some()
            || self.import.is_some()
            || self.palette.is_some()
            || self.snippet_window.is_some()
            || self.paste_ask.is_some()
            || self.tunnel_window.form.is_some();
        let enter = !busy
            && keyboard.iter().any(|event| {
                matches!(event, egui::Event::Key { key: egui::Key::Enter, pressed: true, .. })
            });
        let waiting = self.reconnect(ctx, enter, now);
        if self.home_shown {
            self.home_page(ctx);
            return;
        }
        let Some(tab) = self.tabs.current_mut() else { return };
        let layout = &mut tab.item;
        let Some(term) = layout.focused_mut() else { return };
        let title = term.pane.title();
        if title != self.title {
            let shown = match &title {
                Some(title) => format!("{title} - {APP_NAME}"),
                None => APP_NAME.to_owned(),
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(shown));
            self.title = title;
        }

        // Ctrl+Shift+F (Cmd+F on macOS) opens the search bar.
        let opened = keyboard.iter().any(|event| is_shortcut(event, egui::Key::F));
        if opened {
            let bar = term.search.get_or_insert_with(SearchBar::default);
            bar.focus = true;
        }
        // While the search bar is open or a tab is renamed, the keyboard
        // belongs to that field (also the Esc that closes it).
        // Text fields elsewhere (the sidebar's search) have it too.
        let field = ctx.wants_keyboard_input();
        let dialog = self.dialog.is_some()
            || self.form.is_some()
            || self.import.is_some()
            || self.palette.is_some()
            || self.snippet_window.is_some()
            || self.paste_ask.is_some()
            || self.tmux_ask.is_some();
        let elsewhere = term.search.is_some() || self.renaming.is_some() || field || dialog;
        let mut typed = if elsewhere || waiting { &[][..] } else { &keyboard[..] };
        let desktop = term.desktop();
        if let Some(desktop) = &desktop {
            // All of it is the desktop's, or nothing.
            let here = !elsewhere && ctx.input(|i| i.viewport().focused != Some(false));
            match here {
                true => term.view.keys(desktop, typed, mods),
                false => term.view.release(desktop),
            }
            typed = &[];
        }
        term.search_panel(ctx);
        let focused_id = term.id;
        let mut input = Vec::new();
        let ask_paste = !self.appearance.paste_without_asking;
        let mut big_paste = None;
        for event in typed {
            match event {
                egui::Event::Text(text) => input.push(Typed::Text(text.clone(), mods)),
                egui::Event::Paste(text) if several_lines(text) && ask_paste => {
                    big_paste = Some(text.clone());
                }
                egui::Event::Paste(text) => input.push(Typed::Paste(text.clone())),
                // Cmd+C on macOS, Ctrl+Shift+C elsewhere: copy the selection.
                egui::Event::Copy if mods.shift || !ALT_IS_META => {
                    if let Some(text) = term.pane.with_screen(|screen| screen.selection_text()) {
                        ctx.copy_text(text);
                    }
                }
                // Outside macOS egui turns Ctrl+C and Ctrl+X into these and
                // reports no key; in a terminal they are control codes.
                egui::Event::Copy if ALT_IS_META => input.push(Typed::Bytes(vec![0x03])),
                egui::Event::Cut if ALT_IS_META => input.push(Typed::Bytes(vec![0x18])),
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    input.push(Typed::Key(*key, *modifiers));
                }
                _ => {}
            }
        }
        // Miftah watches the prompt at the cursor and may fill a password.
        let view = term.pane.with_screen(MiftahView::of);
        term.miftah.offer = self.appearance.miftah.offer;
        term.miftah.offer_saving = self.appearance.miftah.offer_saving;
        term.miftah.restore = self.appearance.miftah.restore;
        if let Some(bytes) = term.miftah.update(&view, &session_who(&term.origin), now) {
            term.pane.send(bytes);
        }
        // A password changed with passwd joins Settings' list.
        let changes = term.miftah.take_changes();
        for change in &changes {
            if let Change::Saved(who) = change {
                self.appearance.miftah.remember(&who.name());
            }
        }
        let (input, filled) = miftah_input(&mut term.miftah, &view, now, input);
        if term.miftah.filling() {
            // The echo guard's wait ends without any input to wake the window.
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        let tab_ids: Vec<u64> = layout.leaves().iter().map(|term| term.id).collect();
        if let Some(text) = big_paste {
            let (pane, tab, only) = (focused_id, tab_ids.clone(), false);
            self.paste_ask = Some(PasteAsk { text, pane, tab, only });
        }
        let mac = !ALT_IS_META;
        let keys = &self.keymap;
        let mut menu_choice = None;
        let mut full_screen = self.full_screen;
        let mut miftah_changed = false;
        // Miftah's marks stay off while another window is up: they would
        // cover it.
        let windows_up = self.dialog.is_some()
            || self.form.is_some()
            || self.import.is_some()
            || self.palette.is_some()
            || self.snippet_window.is_some()
            || self.paste_ask.is_some()
            || self.tunnel_window.open
            || self.tunnel_window.form.is_some()
            || self.highlight_window.is_some()
            || self.appearance_window.is_some()
            || self.bundle_window.is_some()
            || self.keygen_window.is_some()
            || self.about;

        let frame = egui::Frame::NONE
            .fill(color(self.theme.background))
            .inner_margin(egui::Margin::symmetric(4, 2));
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let font = terminal_font(ui.style(), &self.appearance, self.zoom);
            self.points = font.size;
            let cell = ui.fonts_mut(|f| egui::vec2(f.glyph_width(&font, 'M'), f.row_height(&font)));
            let bold = self.has_bold.then(|| {
                let bold = egui::FontId::new(font.size, egui::FontFamily::Name(BOLD_FONT.into()));
                let spacing = cell.x - ui.fonts_mut(|f| f.glyph_width(&bold, 'M'));
                (bold, spacing)
            });
            let faces = Faces { regular: font, bold };
            let full = ui.max_rect();
            self.area = split_rect(full);
            // Ctrl+wheel over the terminals makes their text bigger or smaller.
            if ui.rect_contains_pointer(full) {
                let steps = ui.input(|i| zoom_steps(&i.events, &mut self.zoom_rest));
                self.zoom = zoomed(self.points, self.zoom, steps);
            }
            // Dividers can be dragged; the panes do not see the mouse then.
            let mut on_divider = false;
            // tmux divides its windows itself, in whole cells.
            let in_tmux = layout.focused().and_then(|term| term.tmux);
            let dividers = match in_tmux {
                Some(_) => Vec::new(),
                None => layout.dividers(self.area),
            };
            for (index, divider) in dividers.into_iter().enumerate() {
                let id = ui.id().with(("divider", index));
                let response = ui.interact(divider_rect(divider), id, egui::Sense::drag());
                if response.hovered() || response.dragged() {
                    on_divider = true;
                    ui.ctx().set_cursor_icon(match divider.axis {
                        Axis::Horizontal => egui::CursorIcon::ResizeHorizontal,
                        Axis::Vertical => egui::CursorIcon::ResizeVertical,
                    });
                }
                let pos = response.dragged().then(|| response.interact_pointer_pos()).flatten();
                if let Some(pos) = pos {
                    let at = if divider.axis == Axis::Horizontal { pos.x } else { pos.y };
                    layout.drag_divider(index, at, self.area);
                }
            }
            let mut rects: Vec<egui::Rect> =
                layout.rects(self.area).into_iter().map(egui_rect).collect();
            for (rect, term) in rects.iter_mut().zip(layout.leaves()) {
                if let Some(pane) = term.tmux {
                    *rect = pane.rect(full.min, cell);
                }
            }
            // A press inside another pane focuses it first.
            let pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()));
            let pressed = pressed.flatten().filter(|pos| !over_window(ui, *pos));
            let target = pressed.and_then(|pos| rects.iter().position(|r| r.contains(pos)));
            if let Some(index) = target.filter(|_| !on_divider) {
                layout.set_focus(index);
            }
            let focus = layout.focus();
            // The mouse goes to the pane under the pointer, unless the
            // focused one holds a button or a selection drag.
            let hover = ui.input(|i| i.pointer.hover_pos());
            let hovered = hover.and_then(|pos| rects.iter().position(|r| r.contains(pos)));
            let busy = layout.focused().is_some_and(|term| term.held.is_some() || term.selecting);
            // A window over the panes (the Paste window, Settings...) keeps
            // the pointer for itself: a drag in its text is not a selection
            // in the session behind it.
            let covered = hover.is_some_and(|pos| over_window(ui, pos));
            let mouse_to = match (on_divider, busy) {
                (true, _) => None,
                (false, true) => Some(focus),
                (false, false) if covered => None,
                (false, false) => hovered.or(Some(focus)),
            };
            // While a menu is open its clicks are not the panes'.
            let mouse_to = mouse_to.filter(|_| !egui::Popup::is_any_open(ui.ctx()));
            let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.ctrl));
            let several = rects.len() > 1;
            for (index, (term, rect)) in layout.leaves_mut().into_iter().zip(rects).enumerate() {
                // A pane out of focus that reconnected still walks back to
                // its user (the focused one did so above).
                if index != focus && term.miftah.restoring() {
                    term.miftah.restore = self.appearance.miftah.restore;
                    let view = term.pane.with_screen(MiftahView::of);
                    let session = session_who(&term.origin);
                    if let Some(bytes) = term.miftah.update(&view, &session, now) {
                        term.pane.send(bytes);
                    }
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                }
                // A gap of one point between panes.
                let rect = if several && term.tmux.is_none() { rect.shrink(1.0) } else { rect };
                // The scrollbar's strip is kept out of the text.
                let (rect, strip) = match self.appearance.hide_scrollbar {
                    false => scrollbar::split(rect),
                    true => (rect, egui::Rect::NOTHING),
                };
                let (rect, strip, (cols, rows)) = match term.tmux {
                    // Its size is tmux's to say; the bar is in the gap after it.
                    Some(pane) => {
                        let whole = pane.rect(full.min, cell);
                        let bar = if strip == egui::Rect::NOTHING {
                            strip
                        } else {
                            pane.strip(full, cell)
                        };
                        (whole, bar, (pane.cell.cols, pane.cell.rows))
                    }
                    None => (rect, strip, grid_size(rect.size(), cell)),
                };
                term.pane.resize(cols, rows);
                if index == focus {
                    self.size = match term.tmux {
                        Some(_) => grid_size(scrollbar::split(full).0.size(), cell),
                        None => (cols, rows),
                    };
                }
                if let Some(desktop) = term.desktop() {
                    let whole = rect.union(strip);
                    let whole = if strip == egui::Rect::NOTHING { rect } else { whole };
                    let mine = mouse_to == Some(index);
                    let (id, full) = (term.id, self.full_screen);
                    match term.view.show(ui, whole, id, &desktop, full, mine) {
                        Some(desktop_view::Choice::FullScreen) => full_screen = !full,
                        None => {}
                    }
                    if several && index == focus {
                        let stroke = egui::Stroke::new(1.0_f32, ui.visuals().selection.bg_fill);
                        let kind = egui::StrokeKind::Inside;
                        ui.painter().rect_stroke(whole, 0.0, stroke, kind);
                    }
                    continue;
                }
                if mouse_to == Some(index) {
                    let modes = term.pane.with_screen(|screen| screen.modes());
                    let grid = Grid { area: rect, cell, cols, rows };
                    if let Some(failed) = term.mouse(ui, &grid, &modes) {
                        self.notice = Some(failed);
                    }
                    if let Some(text) = term.middle_paste.take() {
                        if several_lines(&text) && !self.appearance.paste_without_asking {
                            let (pane, tab, only) = (term.id, tab_ids.clone(), true);
                            self.paste_ask = Some(PasteAsk { text, pane, tab, only });
                        } else {
                            term.pane.send(encode_paste(&text, modes.bracketed_paste));
                        }
                    }
                    let selected = term.selected_now.take();
                    if let Some(text) = selected.filter(|_| self.appearance.copy_on_select) {
                        ui.ctx().copy_text(text);
                    }
                } else {
                    term.link = None;
                }
                let painter = ui.painter_at(rect);
                let (theme, lit) = (&self.theme, &self.highlights);
                let appearance = &self.appearance;
                let colorize = (!appearance.plain_output).then_some(&appearance.colorize);
                let (lit_now, next) = blink_phase(self.typed_at.elapsed().as_secs_f64());
                let look = CursorLook {
                    shape: term_shape(appearance.cursor),
                    blink: appearance.cursor_blink,
                    may_blink: ui.input(|i| i.viewport().focused != Some(false)),
                    lit: lit_now,
                };
                if draw_pane(&painter, rect, term, &faces, theme, lit, colorize, cell, look) {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(next));
                }
                marking_label(&painter, rect, cell, term);
                let bar = term.pane.with_screen(|s| scrollbar::Bar {
                    rows: usize::from(rows),
                    history: s.history_len(),
                    offset: s.display_offset(),
                    marks: term.search.as_ref().map(|bar| bar.marks.clone()).unwrap_or_default(),
                    mark_color: color(theme.ansi[11]),
                });
                let id = ui.id().with(("scrollbar", term.id));
                let lines = scrollbar::show(ui, strip, id, &bar, color(theme.foreground));
                if lines != 0 {
                    term.pane.scroll(lines);
                }
                let held = ui.input(|i| i.modifiers.command);
                if let Some(link) = term.link.as_ref().filter(|_| held) {
                    underline_link(&painter, rect.min, cell, (cols, rows), link, theme);
                }
                let marked = index == focus && !windows_up;
                if marked && let Some(yes) = miftah_marks(ui, &painter, rect, cell, term) {
                    match term.miftah.answer(yes) {
                        Ok(Some(Change::Saved(who))) => {
                            self.appearance.miftah.remember(&who.name());
                            miftah_changed = true;
                        }
                        Ok(Some(Change::Forgot(who))) => {
                            self.appearance.miftah.forget(&who.name());
                            miftah_changed = true;
                        }
                        Ok(None) => {}
                        Err(e) => self.notice = Some(format!("Miftah: {e}")),
                    }
                }
                // Right-click menu; with mouse reporting on a plain right
                // click is the program's, Shift+right-click opens the menu.
                let reported = term.pane.with_screen(|s| s.modes().mouse) != MouseMode::Off;
                let sense = match reported && !shift {
                    true => egui::Sense::hover(),
                    false => egui::Sense::click(),
                };
                let response = ui.interact(rect, ui.id().with(("pane-menu", term.id)), sense);
                // With "right click pastes" on, the menu needs Shift (Ctrl on
                // macOS); a menu already open stays open.
                let menu_key = shift || (mac && ctrl);
                let pastes = self.appearance.right_click_paste && !menu_key;
                if pastes && !response.context_menu_opened() {
                    if response.secondary_clicked() {
                        menu_choice = Some(chrome::TermChoice::Command(Command::Paste));
                    }
                } else {
                    response.context_menu(|ui| {
                        let selected = term.pane.with_screen(|s| s.selection_text()).is_some();
                        let profile = matches!(term.origin, Origin::Profile { .. });
                        if let Some(choice) = chrome::terminal_menu(ui, keys, selected, profile) {
                            menu_choice = Some(choice);
                            ui.close();
                        }
                    });
                }
                if several && index == focus {
                    let stroke = egui::Stroke::new(1.0_f32, ui.visuals().selection.bg_fill);
                    painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
                }
                // Panes that receive broadcast input get a coloured frame.
                if self.broadcast.marks(term.id, &tab_ids) {
                    let stroke = egui::Stroke::new(2.0_f32, BROADCAST_COLOR);
                    painter.rect_stroke(rect.shrink(1.0), 0.0, stroke, egui::StrokeKind::Inside);
                }
            }
        });
        self.set_full_screen(ctx, full_screen);
        self.tell_tmux();
        match filled {
            true => self.send_only(focused_id, &input),
            false => self.send_typed(focused_id, &tab_ids, &input),
        }
        if miftah_changed || !changes.is_empty() {
            self.save_profiles();
        }
        match menu_choice {
            Some(chrome::TermChoice::Command(command)) => self.run_command(ctx, command),
            Some(chrome::TermChoice::Triggers) => self.edit_session_profile(),
            Some(chrome::TermChoice::Highlight(rgb)) => {
                let text = self.selected_text().unwrap_or_default();
                if highlight_edit::color_text(&mut self.highlights, &text, rgb) {
                    self.highlights_version += 1;
                    self.save_profiles();
                }
            }
            Some(chrome::TermChoice::HighlightText) => {
                let text = self.selected_text().unwrap_or_default();
                let rows = highlight_edit::rows_with(&self.highlights, &text);
                self.highlight_window = Some((rows, None));
            }
            Some(choice) => {
                let term = self.tabs.current_mut().and_then(|tab| tab.item.focused_mut());
                if let Some(term) = term {
                    term.pane.with_screen_mut(|screen| match choice {
                        chrome::TermChoice::SelectAll => screen.select_all(),
                        chrome::TermChoice::ClearScrollback => screen.clear_scrollback(),
                        chrome::TermChoice::ClearScreen => screen.clear_screen(),
                        chrome::TermChoice::SoftReset => screen.soft_reset(),
                        chrome::TermChoice::HardReset => screen.hard_reset(),
                        _ => screen.clear_all(),
                    });
                }
            }
            None => {}
        }
    }
}

impl App {
    /// Nothing but the tab's panes on the whole screen, or the window again.
    fn set_full_screen(&mut self, ctx: &egui::Context, on: bool) {
        if on != self.full_screen {
            self.full_screen = on;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
    }

    /// Keys held down in a desktop are let go when another pane or page has
    /// the keyboard: Ctrl+Tab must not leave Ctrl held there.
    fn release_keys(&mut self) {
        let current = self.tabs.current().and_then(|tab| tab.item.focused()).map(|term| term.id);
        let current = current.filter(|_| !self.home_shown);
        for term in self.tabs.iter_mut().flat_map(|tab| tab.item.leaves_mut()) {
            if Some(term.id) != current
                && let Some(desktop) = term.desktop()
            {
                term.view.release(&desktop);
            }
        }
    }

    /// Full screen is for desktops: their bar leads out of it.
    fn keep_full_screen(&mut self, ctx: &egui::Context) {
        let tab = self.tabs.current().filter(|_| !self.home_shown);
        let desktop =
            tab.is_some_and(|tab| tab.item.leaves().iter().any(|term| term.desktop().is_some()));
        if !desktop {
            self.set_full_screen(ctx, false);
        }
    }

    /// Send `input`, typed into pane `focused`, to it and to the panes the broadcast setting
    /// adds (`tab`: the panes of the focused tab), each encoded with its own modes.
    fn send_typed(&mut self, focused: u64, tab: &[u64], input: &[Typed]) {
        if input.is_empty() {
            return;
        }
        self.typed_at = std::time::Instant::now();
        let all: Vec<u64> =
            self.tabs.iter().flat_map(|tab| tab.item.leaves()).map(|term| term.id).collect();
        self.broadcast.retain(&all);
        for id in self.broadcast.targets(focused, tab, &all) {
            let Some(term) = self.term_mut(id) else { continue };
            let modes = term.pane.with_screen(|screen| screen.modes());
            let encoded: Vec<Vec<u8>> = input.iter().filter_map(|t| t.encode(&modes)).collect();
            for bytes in &encoded {
                term.pane.send(bytes.as_slice());
            }
            // A macro keeps what its pane is sent while typed into.
            match &mut self.recording {
                Some((pane, kept)) if *pane == focused && id == focused => {
                    kept.extend(encoded.concat());
                }
                _ => {}
            }
        }
    }

    /// Send `input` to pane `id` alone: not broadcast, not recorded.
    fn send_only(&mut self, id: u64, input: &[Typed]) {
        let Some(term) = self.term_mut(id) else { return };
        let modes = term.pane.with_screen(|screen| screen.modes());
        for bytes in input.iter().filter_map(|t| t.encode(&modes)) {
            term.pane.send(bytes);
        }
    }

    /// The focused pane's id and the ids of every pane of its tab.
    /// Open the profile the focused session came from in the form (its
    /// login automation, "Session Triggers..." in the terminal menu).
    fn edit_session_profile(&mut self) {
        let term = self.tabs.current().and_then(|tab| tab.item.focused());
        let Some(Origin::Profile { name, .. }) = term.map(|term| &term.origin) else { return };
        if let Some(profile) = self.profiles.iter().find(|p| &p.name == name) {
            self.form = Some((Form::edit(profile), None));
        }
    }

    /// The text selected in the focused pane, if any.
    fn selected_text(&self) -> Option<String> {
        let term = self.tabs.current().and_then(|tab| tab.item.focused())?;
        term.pane.with_screen(|screen| screen.selection_text())
    }

    fn focused_ids(&self) -> Option<(u64, Vec<u64>)> {
        let layout = &self.tabs.current()?.item;
        let focused = layout.focused()?.id;
        Some((focused, layout.leaves().iter().map(|term| term.id).collect()))
    }

    /// The snippets offered in tab `index`, for its focused pane.
    fn snippets_of(&self, index: usize) -> Vec<Snippet> {
        let tab = self.tabs.iter().nth(index);
        let origin = tab.and_then(|tab| tab.item.focused()).map(|term| &term.origin);
        snippets_for(origin, &self.profiles, &self.snippets)
    }

    /// Type snippet `n` of tab `index` into its focused pane (and wherever the broadcast
    /// setting sends input).
    fn send_snippet(&mut self, index: usize, n: usize) {
        let Some(snippet) = self.snippets_of(index).into_iter().nth(n) else { return };
        self.tabs.select(index);
        if let Some((focused, tab)) = self.focused_ids() {
            self.send_typed(focused, &tab, &[Typed::Bytes(snippet.bytes())]);
        }
    }
}

/// The snippets for a pane opened from `origin`: its profile's (as saved now) first, then
/// the global ones.
fn snippets_for(origin: Option<&Origin>, profiles: &[Profile], global: &[Snippet]) -> Vec<Snippet> {
    let own = match origin {
        Some(Origin::Profile { name, .. }) => profiles.iter().find(|p| &p.name == name),
        _ => None,
    };
    let own = own.map(|profile| profile.snippets.as_slice()).unwrap_or_default();
    own.iter().chain(global).cloned().collect()
}

/// The frame colour of panes receiving broadcast input.
const BROADCAST_COLOR: egui::Color32 = egui::Color32::from_rgb(0xe0, 0x8a, 0x1e);

/// Something typed or pasted, encoded for each receiving pane with its own modes.
#[derive(Debug, Clone, PartialEq)]
enum Typed {
    Text(String, egui::Modifiers),
    Paste(String),
    Bytes(Vec<u8>),
    Key(egui::Key, egui::Modifiers),
}

impl Typed {
    fn encode(&self, modes: &Modes) -> Option<Vec<u8>> {
        match self {
            Typed::Text(text, mods) => Some(encode_text(text, *mods)),
            Typed::Paste(text) => Some(encode_paste(text, modes.bracketed_paste)),
            Typed::Bytes(bytes) => Some(bytes.clone()),
            Typed::Key(key, mods) => encode_key(*key, *mods, modes.application_cursor),
        }
    }
}

/// `text` without the characters that change the direction it is drawn in
/// or hide in it (bidirectional marks, zero-width ones, controls): what the
/// far side named is shown as the letters it is made of.
fn plain_text(text: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{061C}' | '\u{FEFF}')
    };
    text.chars().filter(|c| !hidden(*c)).collect()
}

/// Who logged in to a session from `origin`, for Miftah when the shell
/// prompt does not say: the SSH user (this machine's user when the profile
/// names none) and host, or this machine's user on `localhost`.
fn session_who(origin: &Origin) -> Who {
    let local = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    let target = match origin {
        Origin::Profile { target, .. } | Origin::Quick { target, .. } => Some(target),
        Origin::LocalShell => None,
    };
    match target {
        Some(Target::Ssh { host, user, .. }) => Who::new(user.clone().unwrap_or(local), host),
        Some(Target::Rdp { host, user, .. }) => Who::new(user.clone().unwrap_or(local), host),
        Some(Target::Telnet { host, .. } | Target::Tcp { host, .. } | Target::Vnc { host, .. }) => {
            Who::new(local, host)
        }
        _ => Who::new(local, "localhost"),
    }
}

/// Let Miftah see `input`, typed into a pane showing `view`: Enter at a
/// prompt with a saved password has the password sent before it, Esc that
/// hides the label is kept from the program, and text typed at a prompt is
/// remembered (to offer saving it once it worked).
/// The second value says a password was filled: then this input goes to the
/// focused pane only (never broadcast, never into a macro).
fn miftah_input(
    watch: &mut Watch,
    view: &MiftahView,
    now: f64,
    input: Vec<Typed>,
) -> (Vec<Typed>, bool) {
    if watch.filling() {
        // Keys pressed during the echo guard's short wait would land in the
        // middle of the password.
        return (Vec::new(), false);
    }
    let mut out = Vec::with_capacity(input.len());
    // What is typed at a password prompt is a password: this pane's alone,
    // like a filled one.
    let mut filled = watch.at_password() && !input.is_empty();
    for typed in input {
        match &typed {
            // Shift+Enter at a password saved for another session: allowed here.
            Typed::Key(egui::Key::Enter, mods) if mods.shift_only() && watch.confirm() => {
                continue;
            }
            Typed::Key(egui::Key::Enter, mods) if mods.is_none() => {
                if let Some(first) = watch.enter(view, now) {
                    // The first character goes in place of Enter; the echo
                    // guard sends the rest and Enter.
                    out.push(Typed::Bytes(first));
                    filled = true;
                    continue;
                }
            }
            Typed::Key(egui::Key::Escape, mods) if mods.is_none() && watch.escape() => continue,
            Typed::Key(egui::Key::Backspace, _) => watch.backspace(),
            Typed::Key(egui::Key::C | egui::Key::U, mods) if mods.ctrl => watch.cancel_typed(),
            Typed::Bytes(bytes) if bytes.as_slice() == [0x03] => watch.cancel_typed(),
            Typed::Text(text, _) | Typed::Paste(text) => watch.typed(text),
            _ => watch.other_key(),
        }
        out.push(typed);
    }
    (out, filled)
}

/// Miftah's marks on the focused pane: the key label right of the cursor,
/// and a question after a reply (save the password that worked, forget the
/// one refused) with buttons that leave the keyboard to the terminal.
/// Returns the answer clicked: yes (Save, Forget it) or no.
fn miftah_marks(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    cell: egui::Vec2,
    term: &Term,
) -> Option<bool> {
    let cursor = term.pane.with_screen(|screen| {
        let cursor = screen.cursor();
        (screen.display_offset() == 0).then_some((cursor.col, cursor.row))
    })?;
    let at = rect.min + egui::vec2(f32::from(cursor.0 + 1) * cell.x, f32::from(cursor.1) * cell.y);
    if let Some(label) = term.miftah.label() {
        let font = egui::FontId::proportional((cell.y * 0.75).max(10.0));
        let text = match label {
            Label::Ready(who) => format!("{}  {who}  ·  Enter", crate::style::icon::KEY),
            Label::Change(who) => {
                format!("{}  {who}  ·  Enter: fill it, then set a new one", crate::style::icon::KEY)
            }
            Label::Generate(who) => {
                format!("{}  {who}  ·  Enter: set a generated password", crate::style::icon::KEY)
            }
            Label::Elsewhere(who) => format!(
                "{}  {who}  ·  not used in this session before  ·  Shift+Enter allows it here",
                crate::style::icon::KEY
            ),
        };
        let galley = painter.layout_no_wrap(text, font, egui::Color32::from_rgb(24, 24, 27));
        let size = galley.size() + egui::vec2(12.0, 0.0);
        let chip = egui::Rect::from_min_size(at, egui::vec2(size.x, cell.y));
        painter.rect_filled(chip, cell.y / 2.0, color(CURSOR_COLOR));
        let y = chip.center().y - galley.size().y / 2.0;
        painter.galley(egui::pos2(chip.min.x + 6.0, y), galley, egui::Color32::BLACK);
    }
    let notice = term.miftah.notice.clone()?;
    let (text, yes) = match &notice {
        Notice::Save(who, _) => (format!("Save the password of {}?", who.label()), "Save"),
        Notice::Refused(who) => {
            (format!("The saved password of {} was refused.", who.label()), "Forget it")
        }
        Notice::RefusedNew(who) => (
            format!(
                "The saved password of {} was refused. The one saved before it is still kept.",
                who.label()
            ),
            "Put it back",
        ),
        Notice::Echoed(who) => (
            format!(
                "This prompt showed what was typed, so the password of {} was not sent.",
                who.label()
            ),
            "OK",
        ),
        Notice::Stopped(who, why) => {
            let who = who.label();
            (format!("After the reconnect, Wharfterm could not get back to {who}: {why}."), "OK")
        }
        Notice::Changed(who) => {
            (format!("The password of {} is changed, and the new one is saved.", who.label()), "OK")
        }
        Notice::NotChanged(who, why) => {
            let who = who.label();
            (format!("The password of {who} was not changed ({why}); the saved one is kept."), "OK")
        }
    };
    let no = match notice {
        Notice::Save(..) => Some("Not now"),
        Notice::Refused(..) | Notice::RefusedNew(..) => Some("Keep it"),
        // The others only tell: one button.
        _ => None,
    };
    let below = egui::pos2(rect.min.x + 4.0, (at.y + cell.y + 2.0).min(rect.max.y - cell.y * 2.0));
    let mut answer = None;
    egui::Area::new(ui.id().with(("miftah", term.id)))
        .fixed_pos(below)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("{}  {text}", crate::style::icon::KEY));
                    let choices = [(Some(yes), true), (no, false)];
                    for (label, choice) in choices.into_iter().filter_map(|(l, c)| Some((l?, c))) {
                        let button = ui.button(label);
                        // A click must not take the keyboard from the shell.
                        button.surrender_focus();
                        if button.clicked() {
                            answer = Some(choice);
                        }
                    }
                });
            });
        });
    answer
}

/// Draw `term`'s screen into `rect`, cells of size `cell`, with the texts of
/// `highlights` on their colours and the cursor as `look` says. True when
/// the cursor drawn (or left out) blinks.
#[allow(clippy::too_many_arguments)]
fn draw_pane(
    painter: &egui::Painter,
    rect: egui::Rect,
    term: &Term,
    faces: &Faces,
    theme: &Theme,
    highlights: &[Highlight],
    colorize: Option<&Scheme>,
    cell: egui::Vec2,
    look: CursorLook,
) -> bool {
    // Copy what is needed and let go of the screen before drawing.
    let (lines, cursor, style, selected) = term.pane.with_screen(|screen| {
        let (_, rows) = screen.size();
        let row_runs = |row| render::row_runs_lit(screen, row, theme, highlights, colorize);
        let runs: Vec<Vec<Run>> = (0..rows).map(row_runs).collect();
        (runs, render::cursor_cell(screen), screen.cursor_style(), screen.selection())
    });
    // The program's choice wins over the settings while it runs.
    let (shape, blinks) = match style {
        Some(style) => (style.shape, style.blinking && look.may_blink),
        None => (look.shape, look.blink && look.may_blink),
    };
    let cursor = cursor.filter(|_| look.lit || !blinks);
    let origin = rect.min;
    let cell_rect = |col: u16, row: usize, width: u16| {
        let min = origin + egui::vec2(f32::from(col) * cell.x, row as f32 * cell.y);
        egui::Rect::from_min_size(min, egui::vec2(f32::from(width) * cell.x, cell.y))
    };
    // The band of the selection, behind the text.
    if let Some(selected) = selected {
        let cols = (rect.width() / cell.x) as u16;
        let row = |(row, runs): (usize, &Vec<Run>)| {
            let cols = runs.last().map_or(cols, |run| run.col + run.width);
            marking::stretches(row, runs, cols, selected.block)
        };
        let marked: Vec<marking::Stretch> = lines.iter().enumerate().flat_map(row).collect();
        let since = term.marked_at.map(|at| painter.ctx().input(|i| i.time) - at);
        if marking::draw_band(painter, rect, cell, &marked, theme, since) {
            painter.ctx().request_repaint();
        }
    }
    // The character under the cursor, drawn again over the cursor.
    let mut under: Option<Run> = None;
    for (row, runs) in lines.into_iter().enumerate() {
        for run in runs {
            if let Some((col, at)) = cursor
                && usize::from(at) == row
                && (run.col..run.col + run.width).contains(&col)
            {
                under = cursor_run(&run, col);
            }
            let rect = cell_rect(run.col, row, run.width);
            draw_run(painter, rect, run, faces, theme);
        }
    }
    if let Some((col, row)) = cursor {
        // Filled in the cursor colour: a block (the default) with its
        // character in dark ink, or a bar or underline.
        let width = under.as_ref().map_or(1, |run| run.width);
        let rect = cell_rect(col, usize::from(row), width);
        let block = cursor_box(rect, shape);
        painter.rect_filled(block, 0.0, color(CURSOR_COLOR));
        if let Some(mut run) = under.filter(|_| block == rect) {
            run.style.fg = CURSOR_INK;
            run.style.bg = theme.background;
            run.style.underline = false;
            draw_run(painter, rect, run, faces, theme);
        }
    }
    blinks
}

/// Over the SFTP `panel` while files are dragged over the window: where they
/// go. The whole window takes them, so it gets a frame too.
fn drop_target(ctx: &egui::Context, panel: egui::Rect, dir: &str) {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop-target"));
    let painter = ctx.layer_painter(layer);
    let visuals = &ctx.style().visuals;
    let accent = style::accent(visuals);
    let frame = |rect: egui::Rect, width: f32| {
        let stroke = egui::Stroke::new(width, accent);
        painter.rect_stroke(rect, 6.0, stroke, egui::StrokeKind::Inside);
    };
    frame(ctx.content_rect(), 3.0);
    painter.rect_filled(panel, 0.0, visuals.panel_fill.gamma_multiply(0.88));
    painter.rect_filled(panel.shrink(10.0), 10.0, accent.gamma_multiply(0.16));
    frame(panel.shrink(10.0), 2.5);
    let line = |y: f32, text: String, size: f32, color: egui::Color32| {
        let font = egui::FontId::proportional(size);
        let galley = painter.layout(text, font, color, panel.width() - 48.0);
        let at = egui::pos2(panel.center().x - galley.size().x / 2.0, panel.center().y + y);
        painter.galley(at, galley, color);
    };
    let ink = visuals.strong_text_color();
    line(-76.0, icon::UPLOAD_SIMPLE.to_owned(), 48.0, accent);
    line(-12.0, "Drop to upload".to_owned(), 20.0, ink);
    line(16.0, "anywhere in this window".to_owned(), 13.0, visuals.text_color());
    line(40.0, format!("to {dir}"), 14.0, accent);
}

/// While the mouse selects in `term`, and shortly after: how much, beside
/// the pointer.
fn marking_label(painter: &egui::Painter, rect: egui::Rect, cell: egui::Vec2, term: &Term) {
    let since = term.marked_at.map(|at| painter.ctx().input(|i| i.time) - at);
    if !term.selecting && since.is_none() {
        return;
    }
    let shown = term.pane.with_screen(|screen| {
        let selected = screen.selection()?;
        let text = || screen.selection_text().map_or(0, |text| text.trim_end().chars().count());
        // The view goes back for a positive speed: the arrow points up.
        let way = -term.edge_scroll.0.clamp(-1.0, 1.0) as i32;
        let at = term.marking_at;
        Some(marking::draw_label(painter, rect, cell, at, &selected, text, way, since))
    });
    if shown == Some(true) && !term.selecting {
        painter.ctx().request_repaint();
    }
}

/// The cursor as the settings want it when the program chose nothing, and
/// whether a blinking one is lit at this moment.
#[derive(Debug, Clone, Copy)]
struct CursorLook {
    shape: wharfterm_term::CursorShape,
    blink: bool,
    /// False while the window is out of focus: the cursor then stays lit.
    may_blink: bool,
    lit: bool,
}

/// Half a blink: the time a blinking cursor is lit, then dark.
const BLINK_HALF: f64 = 0.5;

/// Whether a blinking cursor is lit `since` seconds after keys were last
/// typed (lit at once, so it never blinks while typing), and the seconds
/// until that changes.
fn blink_phase(since: f64) -> (bool, f64) {
    let halves = (since.max(0.0) / BLINK_HALF).floor();
    let lit = halves % 2.0 == 0.0;
    (lit, (halves + 1.0) * BLINK_HALF - since.max(0.0))
}

/// The settings' cursor shape in the terminal's terms.
fn term_shape(shape: wharfterm_core::appearance::CursorShape) -> wharfterm_term::CursorShape {
    use wharfterm_core::appearance::CursorShape as Set;
    match shape {
        Set::Block => wharfterm_term::CursorShape::Block,
        Set::Bar => wharfterm_term::CursorShape::Bar,
        Set::Underline => wharfterm_term::CursorShape::Underline,
    }
}

/// A line under each row of `link` that is in view, in the text colour.
fn underline_link(
    painter: &egui::Painter,
    origin: egui::Pos2,
    cell: egui::Vec2,
    (cols, rows): (u16, u16),
    link: &wharfterm_term::Link,
    theme: &Theme,
) {
    let span = &link.cells;
    let stroke = egui::Stroke::new(1.0_f32, color(theme.foreground));
    for row in span.start_row.max(0)..=span.end_row.min(i32::from(rows) - 1) {
        let first = if row == span.start_row { span.start_col } else { 0 };
        let last = if row == span.end_row { span.end_col } else { cols.saturating_sub(1) };
        let y = origin.y + (row + 1) as f32 * cell.y - 1.5;
        let x0 = origin.x + f32::from(first) * cell.x;
        let x1 = origin.x + f32::from(last + 1) * cell.x;
        painter.hline(x0..=x1, y, stroke);
    }
}

/// The block cursor's fill (yellow) and the colour of the character on it.
const CURSOR_COLOR: Rgb = [250, 204, 21];
const CURSOR_INK: Rgb = [24, 24, 27];

/// The part of the cursor's cell `rect` that is filled for `shape`: all of
/// it for a block, a thin line at the left for a bar, at the bottom for an
/// underline.
fn cursor_box(rect: egui::Rect, shape: wharfterm_term::CursorShape) -> egui::Rect {
    use wharfterm_term::CursorShape;
    match shape {
        CursorShape::Block => rect,
        CursorShape::Bar => {
            let width = (rect.height() * 0.1).max(2.0).min(rect.width());
            egui::Rect::from_min_size(rect.min, egui::vec2(width, rect.height()))
        }
        CursorShape::Underline => {
            let height = (rect.height() * 0.12).max(2.0).min(rect.height());
            let min = egui::pos2(rect.min.x, rect.max.y - height);
            egui::Rect::from_min_max(min, rect.max)
        }
    }
}

/// The cell at column `col` of `run` (a wide character is a run of its own,
/// other characters take one column each), as a run of its own.
fn cursor_run(run: &Run, col: u16) -> Option<Run> {
    let (text, width) = if run.width > 1 && run.text.chars().count() == 1 {
        (run.text.clone(), run.width)
    } else {
        let c = run.text.chars().nth(usize::from(col - run.col))?;
        (c.to_string(), 1)
    };
    Some(Run { col, width, text, style: run.style })
}

fn split_rect(rect: egui::Rect) -> split::Rect {
    split::Rect { x: rect.min.x, y: rect.min.y, w: rect.width(), h: rect.height() }
}

/// The strip around a divider that can be grabbed, 6 points wide.
fn divider_rect(divider: split::Divider) -> egui::Rect {
    let area = egui_rect(divider.area);
    let strip = divider.at - 3.0..=divider.at + 3.0;
    match divider.axis {
        Axis::Horizontal => egui::Rect::from_x_y_ranges(strip, area.y_range()),
        Axis::Vertical => egui::Rect::from_x_y_ranges(area.x_range(), strip),
    }
}

fn egui_rect(rect: split::Rect) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(rect.x, rect.y), egui::vec2(rect.w, rect.h))
}

/// Label of a local shell whose program set no title.
const TAB_FALLBACK: &str = "Shell";

/// The label of a tab showing `term`: the name the user gave the tab, else
/// the profile it was opened from, else the program's title, else the
/// quick connect line (or "Shell" for a local shell).
fn tab_label<T>(tab: &tabs::Tab<T>, term: Option<&Term>) -> String {
    let title = term.and_then(|term| term.pane.title());
    origin_label(tab, term.map(|term| &term.origin), title.as_deref())
}

/// [`tab_label`] for a pane of `origin` whose program set `title`.
fn origin_label<T>(tab: &tabs::Tab<T>, origin: Option<&Origin>, title: Option<&str>) -> String {
    match origin {
        Some(Origin::Profile { name, .. }) => tab.label(Some(name), TAB_FALLBACK),
        Some(Origin::Quick { text, .. }) => tab.label(title, text),
        _ => tab.label(title, TAB_FALLBACK),
    }
}
/// Longest tab label shown, in characters.
const TAB_LABEL_MAX: usize = 24;
/// Room kept at the right of the tab bar for the "all tabs" list button.
const TAB_LIST_WIDTH: f32 = 34.0;

impl App {
    /// Make a session as `origin` says and put it at `place`. The local
    /// shell starts at once. A profile connects off the UI thread: its pane
    /// is put up now, saying that it connects, and `take_opened` gives it
    /// the session when that is ready (a desktop's pane is put up then).
    fn open(&mut self, ctx: &egui::Context, origin: Origin, place: Place) {
        let size = self.size;
        let x11 = x11_for(&self.profiles, &origin);
        let profile = match origin {
            Origin::LocalShell => {
                let shell = self.appearance.shell_options();
                match Term::spawn(&self.runtime, ctx, shell, size) {
                    Ok(term) => self.place(term, place),
                    Err(e) => self.notice = Some(format!("Cannot start a shell: {e}")),
                }
                return;
            }
            Origin::Profile { ref name, ref target, .. } => (Some(name.clone()), target.clone()),
            Origin::Quick { ref target, .. } => (None, target.clone()),
        };
        self.connecting += 1;
        let desktop = matches!(profile.1, Target::Vnc { .. } | Target::Rdp { .. });
        let (place, waiting) = match place {
            Place::NewTab | Place::After(_) | Place::Split(_) if !desktop => {
                // A session nothing comes from, until the real one is there.
                let (session, backend) = Session::channel();
                let mut term = Term::new(session, origin.clone(), &self.runtime, ctx, size, None);
                term.opening = true;
                let name = match &origin {
                    Origin::Profile { name, .. } | Origin::Quick { text: name, .. } => {
                        name.as_str()
                    }
                    Origin::LocalShell => "the shell",
                };
                term.pane.note(&format!("Connecting to {name}..."));
                let id = term.id;
                self.place(term, place);
                (Place::Fill(id), Some(backend))
            }
            place => (place, None),
        };
        let sender = self.opened.0.clone();
        let asker = self.asker.clone();
        let ctx = ctx.clone();
        self.runtime.spawn(async move {
            let (name, target) = profile;
            let connecting = async {
                // Nobody watches an automatic retry: it asks no questions.
                match place {
                    Place::Retry(_) => {
                        let silent = saved::Silent::default();
                        let result =
                            open::connect(name.as_deref(), &target, x11, size, &silent).await;
                        (result, silent.asked())
                    }
                    _ => (open::connect(name.as_deref(), &target, x11, size, &asker).await, false),
                }
            };
            let (result, asked) = match waiting {
                None => connecting.await,
                Some(mut backend) => {
                    tokio::pin!(connecting);
                    loop {
                        tokio::select! {
                            done = &mut connecting => break done,
                            // What is typed meanwhile goes nowhere. A pane
                            // closed meanwhile wants no session: the
                            // connection is given up.
                            input = backend.input.recv() => {
                                if matches!(input, Some(Input::Close) | None) {
                                    break (Err(String::new()), false);
                                }
                            }
                        }
                    }
                }
            };
            // The window may be gone already: then nobody wants the session.
            let _ = sender.send(Opened { origin, place, size, result, asked });
            ctx.request_repaint();
        });
    }

    /// Put the sessions connected since the last frame in their places.
    fn take_opened(&mut self, ctx: &egui::Context) {
        while let Ok(opened) = self.opened.1.try_recv() {
            self.connecting = self.connecting.saturating_sub(1);
            if let Place::Restart(id) | Place::Retry(id) = opened.place {
                self.restart(ctx, id, opened.result, opened.asked);
                continue;
            }
            if let Place::Fill(id) = opened.place {
                self.fill(ctx, id, opened.result);
                continue;
            }
            match opened.result {
                Ok((session, tunnels)) => {
                    let log = match opened.origin {
                        Origin::Profile { log, .. } => log,
                        _ => None,
                    };
                    let expect = expect_for(&self.profiles, &opened.origin);
                    let (runtime, size) = (&self.runtime, opened.size);
                    let ending = line_ending_for(&self.profiles, &opened.origin);
                    let mut term = Term::new(session, opened.origin, runtime, ctx, size, expect);
                    term.pane.set_line_ending(ending);
                    if let Some(format) = log {
                        term.start_log(format, ctx);
                    }
                    term.set_tunnels(tunnels);
                    let id = term.id;
                    self.place(term, opened.place);
                    self.notice = None;
                    if self.appearance.sftp == SftpPanel::Auto {
                        self.open_sftp(ctx, id);
                    }
                }
                Err(e) => {
                    let name = match &opened.origin {
                        Origin::Profile { name, .. } | Origin::Quick { text: name, .. } => {
                            name.as_str()
                        }
                        Origin::LocalShell => "the shell",
                    };
                    self.notice = Some(format!("Cannot open {name}: {e}"));
                }
            }
        }
    }

    /// The pane with this id, in whichever tab it is now.
    fn term_mut(&mut self, id: u64) -> Option<&mut Term> {
        let mut terms = self.tabs.iter_mut().flat_map(|tab| tab.item.leaves_mut());
        terms.find(|term| term.id == id)
    }

    /// The connection pane `id` was put up for is there: run the session in
    /// it. If it could not be made, the pane goes and a notice says why. A
    /// pane closed meanwhile drops the session.
    fn fill(
        &mut self,
        ctx: &egui::Context,
        id: u64,
        result: Result<(Session, ssh::Tunnels), String>,
    ) {
        let runtime = self.runtime.clone();
        let profiles = self.profiles.clone();
        let Some(term) = self.term_mut(id) else { return };
        term.opening = false;
        match result {
            Ok((session, tunnels)) => {
                let expect = expect_for(&profiles, &term.origin);
                let ending = line_ending_for(&profiles, &term.origin);
                let log = match &term.origin {
                    Origin::Profile { log, .. } => *log,
                    _ => None,
                };
                // The session starts on an empty screen, as it always did.
                term.pane.with_screen_mut(|screen| screen.feed(b"\x1b[H\x1b[2J"));
                let wake = waker(ctx, &term.shown);
                term.pane.restart(session, &runtime, wake, expect);
                term.pane.set_line_ending(ending);
                if let Some(format) = log {
                    term.start_log(format, ctx);
                }
                term.set_tunnels(tunnels);
                self.notice = None;
                if self.appearance.sftp == SftpPanel::Auto {
                    self.open_sftp(ctx, id);
                }
            }
            Err(e) => {
                let name = match &term.origin {
                    Origin::Profile { name, .. } | Origin::Quick { text: name, .. } => name.clone(),
                    Origin::LocalShell => "the shell".to_owned(),
                };
                self.notice = Some(format!("Cannot open {name}: {e}"));
                for tab in self.tabs.iter_mut() {
                    drop(tab.item.close_where(|term: &Term| term.id == id));
                }
                drop(self.tabs.close_where(Layout::is_empty));
            }
        }
    }

    /// A reconnect of pane `id` ended: run the new session there, or say
    /// why not. A pane closed meanwhile drops the new session.
    /// `asked`: an automatic try needed an answer, so the next one waits
    /// for Enter.
    fn restart(
        &mut self,
        ctx: &egui::Context,
        id: u64,
        result: Result<(Session, ssh::Tunnels), String>,
        asked: bool,
    ) {
        let runtime = self.runtime.clone();
        let now = ctx.input(|i| i.time);
        let profiles = self.profiles.clone();
        let term_ctx = ctx.clone();
        let Some(term) = self.term_mut(id) else { return };
        match result {
            Ok((session, tunnels)) => {
                let expect = expect_for(&profiles, &term.origin);
                let wake = waker(ctx, &term.shown);
                term.pane.restart(session, &runtime, wake, expect);
                term.pane.note("Reconnected");
                term.miftah.reset();
                term.set_tunnels(tunnels);
                term.dropped = None;
                // The panel's connection went with the old session.
                if self.sftp.contains_key(&id) {
                    let ctx = term_ctx.clone();
                    self.open_sftp(&ctx, id);
                }
            }
            Err(_) if asked => {
                let what = "Reconnecting needs a password or an answer from you";
                term.wait(what, 0, now, now, false);
            }
            Err(e) => {
                let (failed, since) = term.dropped.map_or((0, now), |d| (d.failed, d.since));
                term.wait(&format!("Cannot reconnect: {e}"), failed + 1, since, now, true);
            }
        }
    }

    /// Mark panes whose connection failed as waiting to reconnect: they
    /// stay open, with a note on their screen. A log that could not be
    /// written is noted too.
    fn mark_dropped(&mut self, now: f64) {
        for tab in self.tabs.iter_mut() {
            for term in tab.item.leaves_mut() {
                if let Some(error) = term.pane.take_log_error() {
                    term.pane.note(&format!("The log stopped: {error}"));
                }
                let Some(reason) = term.pane.closed() else { continue };
                if term.dropped.is_some() || !may_reconnect(&term.origin, &reason) {
                    continue;
                }
                let why = match reason {
                    CloseReason::Error(why) => why,
                    _ => String::new(),
                };
                // A desktop taken over from elsewhere is not taken back.
                let desktop = term.tunnels.desktop.as_ref();
                let sent_away = desktop.is_some_and(|d| d.frame().farewell.is_some());
                term.wait(&format!("Connection lost: {why}"), 0, now, now, !sent_away);
            }
        }
    }

    /// Give panes the current highlight rules to watch for, and turn notify
    /// texts that arrived into a request for the window's attention (when it
    /// is not focused) and a mark on the tabs of panes not in view.
    fn alerts(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        let in_view: Vec<u64> = match self.tabs.current() {
            Some(tab) => tab.item.leaves().iter().map(|term| term.id).collect(),
            None => Vec::new(),
        };
        let locked = self.guard.is_locked();
        let mut attention = false;
        let mut copied_by = None;
        for tab in self.tabs.iter_mut() {
            for term in tab.item.leaves_mut() {
                if term.watching != self.highlights_version {
                    term.pane.watch(&self.highlights);
                    term.watching = self.highlights_version;
                }
                let seen = focused && !locked && in_view.contains(&term.id);
                if !term.pane.take_alerts().is_empty() {
                    attention |= !focused;
                    term.alerted |= !seen;
                }
                term.alerted &= !seen;
                if term.reads_clipboard != self.appearance.osc52_read {
                    term.reads_clipboard = self.appearance.osc52_read;
                    term.pane.set_clipboard_read(term.reads_clipboard);
                }
                // OSC 52 from tmux, vim, ... in any pane. Not while the
                // window is locked, and not when the person turned it off;
                // a pane out of sight that does it is named.
                let allowed = !locked && !self.appearance.osc52_no_write;
                let copied = term.pane.take_copied().filter(|_| allowed);
                if copied.is_some() && !in_view.contains(&term.id) {
                    let title = term.pane.title().unwrap_or_else(|| "A tab".to_owned());
                    copied_by = Some(format!("{} put text on the clipboard", plain_text(&title)));
                }
                match copied {
                    Some((true, text)) => clipboard::set_primary(text),
                    Some((false, text)) => ctx.copy_text(text),
                    None => {}
                }
            }
        }
        if copied_by.is_some() {
            self.notice = copied_by;
        }
        if attention {
            let kind = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(kind));
        }
    }

    /// Take the programs' requests to read the clipboard: the first one
    /// waits for the user's answer; others that come while it waits are
    /// refused (no reply, as with the setting off).
    fn clipboard_reads(&mut self) {
        for tab in self.tabs.iter() {
            for term in tab.item.leaves() {
                let Some(read) = term.pane.take_clipboard_read() else { continue };
                if self.clipboard_ask.is_none() && self.appearance.osc52_read {
                    let tab = tab_label(tab, Some(term));
                    self.clipboard_ask = Some(ClipboardAsk { id: term.id, tab, read });
                }
            }
        }
    }

    /// Answer the waiting clipboard request: with `Some(text)` the program
    /// gets it, with `None` it gets nothing.
    fn answer_clipboard(&mut self, text: Option<String>) {
        let Some(ask) = self.clipboard_ask.take() else { return };
        let Some(text) = text else { return };
        for tab in self.tabs.iter() {
            for term in tab.item.leaves() {
                if term.id == ask.id {
                    term.pane.send(ask.read.reply(&text));
                }
            }
        }
    }

    /// The question for a program's request to read the clipboard: Allow
    /// once (the clipboard's text, or the primary selection's if that was
    /// asked for) or Deny (also Escape).
    fn clipboard_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.clipboard_ask else { return };
        let (mut allow, mut deny) = (false, false);
        let title = format!("{}  Read the clipboard?", icon::CLIPBOARD_TEXT);
        let window = egui::Window::new(title).collapsible(false).resizable(false);
        let window = window.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
        window.show(ctx, |ui| {
            let what = if ask.read.primary { "the selected text" } else { "the clipboard" };
            ui.label(format!("The program in the tab \"{}\" asks to read {what}.", ask.tab));
            ui.label("It gets whatever is there now, once.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                allow = ui.add(style::primary_button("Allow once")).clicked();
                deny = ui.button("Deny").clicked();
            });
            deny |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if allow {
            let primary = self.clipboard_ask.as_ref().is_some_and(|ask| ask.read.primary);
            let text = if primary { clipboard::middle_click_text() } else { clipboard::text() };
            self.answer_clipboard(Some(text.unwrap_or_default()));
        } else if deny {
            self.answer_clipboard(None);
        }
    }

    /// The "Paste" window: a paste of several lines, to read and edit
    /// before it is sent (each line would run as a command). Paste (or
    /// Ctrl+Enter) sends the text as it is now; Cancel (or Esc) drops it.
    fn paste_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &mut self.paste_ask else { return };
        let (mut send, mut cancel) = (false, false);
        let lines = ask.text.trim_end_matches(['\r', '\n']).lines().count();
        let title = format!("{}  Paste {lines} lines?", icon::CLIPBOARD_TEXT);
        let window = egui::Window::new(title).collapsible(false).resizable(true);
        let window = window.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
        window.default_width(640.0).show(ctx, |ui| {
            ui.label("Each line runs as a command. Change the text if needed, then paste it.");
            ui.add_space(6.0);
            // Taken before the text field sees it, which would add a line.
            let enter = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);
            send = ui.input_mut(|i| i.consume_shortcut(&enter));
            let height = (ctx.content_rect().height() * 0.5).max(120.0);
            egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                let edit = egui::TextEdit::multiline(&mut ask.text)
                    .code_editor()
                    .desired_rows(8)
                    .desired_width(f32::INFINITY);
                let field = ui.add(edit);
                if !field.has_focus() && !field.lost_focus() {
                    field.request_focus();
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                send |= ui.add(style::primary_button("Paste")).clicked();
                cancel = ui.button("Cancel").clicked();
                let key = if ALT_IS_META { "Ctrl" } else { "Cmd" };
                ui.weak(format!("{key}+Enter pastes, Esc cancels"));
            });
            cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if !send && !cancel {
            return;
        }
        let Some(ask) = self.paste_ask.take() else { return };
        if !send || ask.text.is_empty() {
            return;
        }
        let input = [Typed::Paste(ask.text)];
        match ask.only {
            true => self.send_only(ask.pane, &input),
            false => self.send_typed(ask.pane, &ask.tab, &input),
        }
    }

    /// Answer a ZMODEM program started on the far side of a pane: a sender
    /// (`sz`) gets the "Receive files (ZMODEM)" form, a receiver (`rz`) the
    /// "Send files (ZMODEM)" form. Nothing is received or sent before the
    /// person says so: the bytes that start it can be in any output. The
    /// form only opens for the focused pane of a tab while no other form is
    /// open.
    fn zmodem_starts(&mut self) {
        let mut form = None;
        for (index, tab) in self.tabs.iter().enumerate() {
            let focus = tab.item.focus();
            for (leaf, term) in tab.item.leaves().into_iter().enumerate() {
                let Some(start) = term.pane.take_zmodem_start() else { continue };
                let may_show = leaf == focus && self.transfer.is_none() && form.is_none();
                match start {
                    Start::Sender if may_show => form = Some(TransferForm::offered(index)),
                    Start::Sender => term.pane.note(
                        "The other side offers files (sz): Transfer files > Receive files (ZMODEM)",
                    ),
                    Start::Receiver if may_show => {
                        form = Some(TransferForm::new(index, transfer_form::Kind::ZmodemSend));
                    }
                    Start::Receiver => term.pane.note(
                        "The other side waits for files (rz): Transfer files > Send files (ZMODEM)",
                    ),
                }
            }
        }
        if form.is_some() {
            self.transfer = form;
        }
    }

    /// The locked window: sessions, tunnels and transfers go on, and nothing
    /// of them is shown, not even the terminal's title.
    fn locked(&mut self, ctx: &egui::Context, now: f64) {
        if self.title.take().is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(APP_NAME.to_owned()));
        }
        for hosts in self.sftp.values_mut() {
            hosts.poll();
        }
        self.reconnect(ctx, false, now);
        self.guard.show(ctx, &self.runtime);
    }

    /// Reconnect the panes whose wait is over, and the focused one if it
    /// waits and `enter` was pressed. Returns whether the focused pane
    /// waits (and so takes no typing).
    fn reconnect(&mut self, ctx: &egui::Context, enter: bool, now: f64) -> bool {
        let focused = self.tabs.current().and_then(|tab| tab.item.focused()).map(|term| term.id);
        let mut waiting = false;
        let mut due = Vec::new();
        let mut next: Option<f64> = None;
        for tab in self.tabs.iter_mut() {
            for term in tab.item.leaves_mut() {
                let Some(dropped) = &mut term.dropped else { continue };
                let is_focused = focused == Some(term.id);
                waiting |= is_focused;
                if dropped.reconnecting {
                    continue;
                }
                let over = dropped.retry_at.is_some_and(|at| at <= now);
                let pressed = is_focused && enter;
                if over || pressed {
                    dropped.reconnecting = true;
                    if pressed {
                        // The user is here and wants it: a fresh start.
                        (dropped.failed, dropped.since) = (0, now);
                    }
                    term.pane.note("Reconnecting...");
                    let place =
                        if pressed { Place::Restart(term.id) } else { Place::Retry(term.id) };
                    due.push((term.origin.clone(), place));
                } else if let Some(at) = dropped.retry_at {
                    next = Some(next.map_or(at, |next| next.min(at)));
                }
            }
        }
        for (origin, place) in due {
            self.open(ctx, origin, place);
        }
        if let Some(at) = next {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).max(0.0)));
        }
        waiting
    }

    /// Connect the remote panes of tab `index` again, in place, whatever
    /// they look like: after the computer slept a connection may seem alive
    /// and be dead. The user asked, so the new connection may ask questions.
    fn reconnect_tab(&mut self, ctx: &egui::Context, index: usize) {
        let Some(tab) = self.tabs.iter_mut().nth(index) else { return };
        let now = ctx.input(|i| i.time);
        let mut due = Vec::new();
        for term in tab.item.leaves_mut() {
            let busy = term.dropped.is_some_and(|dropped| dropped.reconnecting);
            if busy || term.opening || term.origin == Origin::LocalShell {
                continue;
            }
            // The old session goes now: it takes no typing meanwhile.
            term.pane.close();
            term.tunnels = ssh::Tunnels::default();
            term.dropped =
                Some(Dropped { reconnecting: true, failed: 0, since: now, retry_at: None });
            term.pane.note("Reconnecting...");
            due.push((term.origin.clone(), Place::Restart(term.id)));
        }
        for (origin, place) in due {
            self.open(ctx, origin, place);
        }
    }

    fn place(&mut self, term: Term, place: Place) {
        match place {
            // Handled by `restart` and `fill`.
            Place::Restart(_) | Place::Retry(_) | Place::Fill(_) => drop(term),
            Place::NewTab => self.tabs.open(Layout::new(term)),
            Place::After(index) => {
                self.tabs.select(index);
                self.tabs.open(Layout::new(term));
            }
            Place::Split(axis) => match self.tabs.current_mut() {
                Some(tab) => tab.item.split(axis, term),
                None => self.tabs.open(Layout::new(term)),
            },
        }
    }

    fn tab_action(&mut self, ctx: &egui::Context, action: TabAction) {
        if self.tmux_action(&action) {
            return;
        }
        match action {
            TabAction::New => self.open(ctx, Origin::LocalShell, Place::NewTab),
            TabAction::Duplicate(index) => {
                let Some(tab) = self.tabs.iter().nth(index) else { return };
                let Some(origin) = tab.item.focused().map(|term| term.origin.clone()) else {
                    return;
                };
                self.open(ctx, origin, Place::After(index));
            }
            TabAction::Reconnect(index) => self.reconnect_tab(ctx, index),
            TabAction::Split(axis) => {
                let Some(tab) = self.tabs.current() else { return };
                let Some(origin) = tab.item.focused().map(|term| term.origin.clone()) else {
                    return;
                };
                self.open(ctx, origin, Place::Split(axis));
            }
            TabAction::Log(index, format) => {
                let Some(tab) = self.tabs.iter().nth(index) else { return };
                let Some(term) = tab.item.focused() else { return };
                let Some(format) = format else {
                    if let Some(path) = term.pane.log_path() {
                        term.pane.stop_log();
                        term.pane.note(&format!("Log stopped: {}", path.display()));
                    }
                    return;
                };
                term.start_log(format, ctx);
            }
            TabAction::Sftp(index) => {
                let Some(tab) = self.tabs.iter().nth(index) else { return };
                let Some(id) = tab.item.focused().map(|term| term.id) else { return };
                self.tabs.select(index);
                self.home_shown = false;
                if !self.open_sftp(ctx, id) {
                    self.notice = Some("Browsing files needs an SSH tab".to_owned());
                }
            }
            TabAction::Transfer(index, kind) => {
                let running = self.transfer.as_ref().is_some_and(|form| {
                    self.tabs
                        .iter()
                        .nth(form.tab)
                        .and_then(|tab| tab.item.focused())
                        .is_some_and(|term| term.pane.transfer_line().is_some())
                });
                if running {
                    self.notice = Some("A file transfer is running already".to_owned());
                    return;
                }
                self.transfer = Some(TransferForm::new(index, kind));
            }
            TabAction::Sidebar => {
                self.sidebar = match self.sidebar.take() {
                    Some(_) => None,
                    None => Some(Sidebar::default()),
                };
            }
            TabAction::Focus(direction) => {
                if let Some(tab) = self.tabs.current_mut() {
                    tab.item.move_focus(direction, self.area);
                }
            }
            TabAction::Resize(direction) => {
                let (axis, delta) = match direction {
                    Direction::Left => (Axis::Horizontal, -RESIZE_STEP),
                    Direction::Right => (Axis::Horizontal, RESIZE_STEP),
                    Direction::Up => (Axis::Vertical, -RESIZE_STEP),
                    Direction::Down => (Axis::Vertical, RESIZE_STEP),
                };
                if let Some(tab) = self.tabs.current_mut() {
                    tab.item.resize(axis, delta);
                }
            }
            TabAction::Close => {
                // The focused pane; the tab goes with its last pane.
                if let Some(tab) = self.tabs.current_mut() {
                    drop(tab.item.close(tab.item.focus()));
                }
                if self.tabs.current().is_some_and(|tab| tab.item.is_empty()) {
                    self.renaming = None;
                    drop(self.tabs.close(self.tabs.active()));
                }
            }
            TabAction::Next => self.tabs.cycle(true),
            TabAction::Previous => self.tabs.cycle(false),
            TabAction::MoveLeft => {
                let active = self.tabs.active();
                self.tabs.move_tab(active, active.saturating_sub(1));
            }
            TabAction::MoveRight => {
                let active = self.tabs.active();
                self.tabs.move_tab(active, active + 1);
            }
        }
    }

    /// The command palette: a field and the commands matching it; Up/Down
    /// move the highlight, Enter or a click runs one (returned, the palette
    /// closed), Esc or a press anywhere else closes it.
    fn palette_window(&mut self, ctx: &egui::Context) -> Option<Choice> {
        let snippets = self.snippets_of(self.tabs.active());
        let palette = self.palette.as_mut()?;
        let just_opened = palette.focus;
        let pressed = |key| ctx.input(|i| i.key_pressed(key));
        let (up, down) = (pressed(egui::Key::ArrowUp), pressed(egui::Key::ArrowDown));
        let (enter, escape) = (pressed(egui::Key::Enter), pressed(egui::Key::Escape));
        let keymap = &self.keymap;
        let mut chosen = None;
        let window = egui::Window::new("Commands")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 40.0))
            .show(ctx, |ui| {
                let edit = egui::TextEdit::singleline(&mut palette.query)
                    .hint_text("Type a command")
                    .desired_width(PALETTE_WIDTH);
                let field = ui.add(edit);
                if palette.focus {
                    field.request_focus();
                    palette.focus = false;
                }
                if field.changed() {
                    palette.selected = 0;
                }
                let names: Vec<&str> = snippets.iter().map(|s| s.name.as_str()).collect();
                let found = palette::matches_with(&palette.query, &names);
                if up || down {
                    palette.step(down, found.len());
                }
                if enter {
                    chosen = palette.chosen(&found);
                }
                egui::ScrollArea::vertical().max_height(PALETTE_HEIGHT).show(ui, |ui| {
                    for (index, &choice) in found.iter().enumerate() {
                        let selected = index == palette.selected;
                        let (label, keys) = match choice {
                            Choice::Command(command) => (
                                command.label().to_owned(),
                                Action::Command(command).shortcut(keymap),
                            ),
                            Choice::Snippet(n) => (palette::snippet_label(names[n]), None),
                        };
                        let mut button = egui::Button::selectable(selected, label)
                            .min_size(egui::vec2(PALETTE_WIDTH, 0.0));
                        if let Some(keys) = keys {
                            button = button.shortcut_text(keys);
                        }
                        let row = ui.add(button);
                        if selected && (up || down) {
                            row.scroll_to_me(None);
                        }
                        if row.clicked() {
                            chosen = Some(choice);
                        }
                    }
                    if found.is_empty() {
                        ui.weak("No matching command");
                    }
                });
            });
        let pressed_at = ctx.input(|i| match i.pointer.any_pressed() {
            true => i.pointer.interact_pos(),
            false => None,
        });
        let outside = !just_opened
            && pressed_at.is_some_and(|at| {
                let inside = window.is_some_and(|window| window.response.rect.contains(at));
                !inside && !self.palette_button.contains(at)
            });
        if chosen.is_some() || escape || outside {
            self.palette = None;
        }
        chosen
    }

    /// Run a command chosen in the palette.
    fn run_command(&mut self, ctx: &egui::Context, command: Command) {
        let action = match command {
            Command::NewTab => TabAction::New,
            Command::ClosePane => TabAction::Close,
            Command::NextTab => TabAction::Next,
            Command::PreviousTab => TabAction::Previous,
            Command::MoveTabLeft => TabAction::MoveLeft,
            Command::MoveTabRight => TabAction::MoveRight,
            Command::DuplicateTab => TabAction::Duplicate(self.tabs.active()),
            Command::ReconnectTab => TabAction::Reconnect(self.tabs.active()),
            Command::SplitSideBySide => TabAction::Split(Axis::Horizontal),
            Command::SplitAboveBelow => TabAction::Split(Axis::Vertical),
            Command::FocusLeft => TabAction::Focus(Direction::Left),
            Command::FocusRight => TabAction::Focus(Direction::Right),
            Command::FocusUp => TabAction::Focus(Direction::Up),
            Command::FocusDown => TabAction::Focus(Direction::Down),
            Command::DividerLeft => TabAction::Resize(Direction::Left),
            Command::DividerRight => TabAction::Resize(Direction::Right),
            Command::DividerUp => TabAction::Resize(Direction::Up),
            Command::DividerDown => TabAction::Resize(Direction::Down),
            Command::SessionTree => TabAction::Sidebar,
            Command::LogRaw => TabAction::Log(self.tabs.active(), Some(LogFormat::Raw)),
            Command::LogText => TabAction::Log(self.tabs.active(), Some(LogFormat::Text)),
            Command::StopLog => TabAction::Log(self.tabs.active(), None),
            Command::BrowseFiles => TabAction::Sftp(self.tabs.active()),
            Command::SendXmodem => {
                TabAction::Transfer(self.tabs.active(), transfer_form::Kind::XmodemSend)
            }
            Command::SendYmodem => {
                TabAction::Transfer(self.tabs.active(), transfer_form::Kind::YmodemSend)
            }
            Command::ReceiveYmodem => {
                TabAction::Transfer(self.tabs.active(), transfer_form::Kind::YmodemReceive)
            }
            Command::SendZmodem => {
                TabAction::Transfer(self.tabs.active(), transfer_form::Kind::ZmodemSend)
            }
            Command::ReceiveZmodem => {
                TabAction::Transfer(self.tabs.active(), transfer_form::Kind::ZmodemReceive)
            }
            Command::NewProfile => {
                // A new tunnel is made in the same window.
                if self.tunnel_window.form.is_none() {
                    self.form = Some((Form::new(""), None));
                }
                return;
            }
            Command::RenameTab => {
                let active = self.tabs.active();
                if let Some(tab) = self.tabs.current() {
                    let label = tab_label(tab, tab.item.focused());
                    self.renaming = Some((active, label));
                }
                return;
            }
            Command::Paste => {
                let focused = self.focused_ids();
                if let (Some((focused, tab)), Some(text)) = (focused, clipboard::text()) {
                    if several_lines(&text) && !self.appearance.paste_without_asking {
                        let (pane, only) = (focused, false);
                        self.paste_ask = Some(PasteAsk { text, pane, tab, only });
                    } else {
                        self.send_typed(focused, &tab, &[Typed::Paste(text)]);
                    }
                }
                return;
            }
            Command::BroadcastTab | Command::BroadcastAll | Command::BroadcastOff => {
                self.broadcast.set(match command {
                    Command::BroadcastTab => BroadcastMode::Tab,
                    Command::BroadcastAll => BroadcastMode::AllTabs,
                    _ => BroadcastMode::Off,
                });
                return;
            }
            Command::RecordMacro => {
                self.recording = self.focused_ids().map(|(focused, _)| (focused, Vec::new()));
                self.notice =
                    Some("Recording typing in this pane; stop it from the palette".into());
                return;
            }
            Command::StopMacro => {
                let Some((_, typed)) = self.recording.take() else { return };
                let mut rows = snippet_edit::rows(&self.snippets);
                let text = snippet_edit::recorded(&typed);
                rows.push(snippet_edit::Row { name: String::new(), text });
                self.snippet_window = Some((rows, None));
                return;
            }
            Command::Tunnels => {
                self.tunnel_window.open = !self.tunnel_window.open;
                return;
            }
            Command::EditHighlights => {
                self.highlight_window = Some((highlight_edit::rows(&self.highlights), None));
                return;
            }
            // Without a password yet: the page to choose one.
            Command::Lock if self.guard.lock() => {
                ctx.request_repaint();
                return;
            }
            Command::Appearance | Command::MiftahPasswords | Command::Lock => {
                let (appearance, check) = (&self.appearance, self.updates.check);
                let mut form = appearance_edit::form(appearance, check, &self.keys, !ALT_IS_META);
                form.lock = lock_screen::Form::new(&self.guard.settings);
                match command {
                    Command::MiftahPasswords => form.tab = appearance_edit::Tab::Miftah,
                    Command::Lock => form.tab = appearance_edit::Tab::Lock,
                    _ => {}
                }
                self.appearance_window = Some((form, None));
                return;
            }
            Command::UpdateCheck => {
                self.updates.check = !self.updates.check;
                if self.updates.check {
                    self.notice = Some("Checking for a newer release...".into());
                    let sender = self.update_found.0.clone();
                    update_check::start(&self.runtime, ctx, sender, true);
                } else {
                    self.notice = Some("No more checks for a newer release".into());
                }
                self.save_profiles();
                return;
            }
            Command::ExportProfiles | Command::ImportProfiles => {
                let mode = match command {
                    Command::ExportProfiles => bundle_view::Mode::Export,
                    _ => bundle_view::Mode::Import,
                };
                self.bundle_window = Some(bundle_view::Form::new(mode));
                return;
            }
            Command::NewSshKey => {
                self.keygen_window = Some(keygen_view::Form::new());
                return;
            }
            Command::EditSnippets => {
                self.snippet_window = Some((snippet_edit::rows(&self.snippets), None));
                return;
            }
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => {
                match command {
                    Command::ZoomIn => self.zoom_by(1),
                    Command::ZoomOut => self.zoom_by(-1),
                    _ => self.zoom = 0.0,
                }
                return;
            }
            Command::OutputColors => {
                self.appearance.plain_output = !self.appearance.plain_output;
                self.save_profiles();
                return;
            }
            Command::Timestamps => {
                if let Some(term) = self.tabs.current().and_then(|tab| tab.item.focused()) {
                    term.pane.set_timestamps(!term.pane.timestamps());
                }
                return;
            }
            Command::HexView => {
                if let Some(term) = self.tabs.current().and_then(|tab| tab.item.focused()) {
                    term.pane.set_hex(!term.pane.hex());
                }
                return;
            }
            Command::Tmux => {
                self.start_tmux();
                return;
            }
            Command::SendBreak => {
                let focused = self.tabs.current().and_then(|tab| tab.item.focused());
                match focused {
                    Some(term) if sends_break(&term.origin) => term.pane.send_break(),
                    Some(_) => {
                        self.notice = Some("Only serial and Telnet tabs send a break".into())
                    }
                    None => {}
                }
                return;
            }
            Command::BroadcastPick => {
                if let Some((focused, _)) = self.focused_ids() {
                    self.broadcast.toggle_pick(focused);
                }
                return;
            }
            Command::Find | Command::Copy => {
                let focused = self.tabs.current_mut().and_then(|tab| tab.item.focused_mut());
                let Some(term) = focused else { return };
                match command {
                    Command::Find => {
                        term.search.get_or_insert_with(SearchBar::default).focus = true
                    }
                    _ => {
                        if let Some(text) = term.pane.with_screen(|screen| screen.selection_text())
                        {
                            ctx.copy_text(text);
                        }
                    }
                }
                return;
            }
        };
        self.tab_action(ctx, action);
    }

    /// The row of tabs: click to switch, drag to reorder, right click for
    /// rename, duplicate and close, double click to rename (Enter or
    /// clicking elsewhere keeps the name, Esc does not, an empty name goes
    /// back to the program's title), middle click or "x" to close, "+" for
    /// a new tab on a local shell.
    fn tab_bar(&mut self, ctx: &egui::Context) {
        let mut select = None;
        let mut close = None;
        let mut new = false;
        let mut renamed = None;
        let mut duplicate = None;
        let mut reconnect = None;
        let mut log = None;
        let mut browse = None;
        let mut transfer = None;
        let mut stop_tunnel = None;
        let mut add_tunnel = None;
        let mut broadcast = None;
        let mut send_snippet = None;
        let mut send_break = None;
        // Horizontal centre of every tab, and the tab dropped after a drag
        // with the pointer's position.
        let mut centres = Vec::new();
        let mut dropped = None;
        let dark = ctx.style().visuals.dark_mode;
        let face = (color(self.theme.background), color(self.theme.foreground));
        let mut home = false;
        let frame = egui::Frame::NONE
            .fill(style::surfaces(dark).panel)
            .inner_margin(egui::Margin { left: 6, right: 6, top: 5, bottom: 0 });
        // Every tab for the "all tabs" list, and the newly chosen tab once
        // scrolled into view.
        let mut listed = Vec::new();
        let mut in_view = None;
        egui::TopBottomPanel::top("tabs").frame(frame).show_separator_line(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                // The wheel scrolls the tabs sideways when they do not fit.
                ui.style_mut().always_scroll_the_only_direction = true;
                let width = (ui.available_width() - TAB_LIST_WIDTH).max(0.0);
                egui::ScrollArea::horizontal()
                    .max_width(width)
                    .auto_shrink([false, true])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let shown = self.home_shown;
                            let accent = style::accent(ui.visuals());
                            let start =
                                chrome::tab(ui, shown, icon::HOUSE, accent, "Home", face, false);
                            home = start.tab.on_hover_text("The start page").clicked();
                            for (index, tab) in self.tabs.iter().enumerate() {
                                let mut label = tab_label(tab, tab.item.focused());
                                // A notify rule's text arrived there, unseen.
                                if tab.item.leaves().iter().any(|term| term.alerted) {
                                    label = format!("\u{25cf} {label}");
                                }
                                match &mut self.renaming {
                                    Some((at, name)) if *at == index => {
                                        let field = ui.text_edit_singleline(name);
                                        centres.push(field.rect.center().x);
                                        if field.lost_focus() {
                                            let escape =
                                                ui.input(|i| i.key_pressed(egui::Key::Escape));
                                            renamed =
                                                Some((index, (!escape).then(|| name.clone())));
                                        } else if !field.has_focus() {
                                            // The field was just opened.
                                            field.request_focus();
                                        }
                                        continue;
                                    }
                                    _ => {}
                                }
                                let active = index == self.tabs.active() && !self.home_shown;
                                let target =
                                    tab.item.focused().and_then(|term| origin_target(&term.origin));
                                let kind = style::Kind::of(target);
                                let title = shorten(&label, TAB_LABEL_MAX);
                                // A dropped connection shows in the tab, red.
                                let lost = tab.item.leaves().iter().any(|t| t.dropped.is_some());
                                let tint = match lost {
                                    true => ui.visuals().error_fg_color,
                                    false => kind.color(dark),
                                };
                                let drawn =
                                    chrome::tab(ui, active, kind.icon(), tint, &title, face, true);
                                let button = drawn.tab;
                                let profile_color = tab
                                    .item
                                    .focused()
                                    .and_then(|term| color_for(&self.profiles, &term.origin));
                                if let Some(rgb) = profile_color {
                                    chrome::tab_stripe(ui, button.rect, color(rgb));
                                }
                                centres.push(button.rect.center().x);
                                listed.push((index, kind.icon(), title.clone(), active));
                                if active && self.tab_in_view != Some(index) {
                                    button.scroll_to_me(None);
                                    in_view = Some(index);
                                }
                                if button.clicked() || button.drag_started() {
                                    select = Some(index);
                                }
                                if button.drag_stopped() {
                                    let pointer = ui.input(|i| i.pointer.interact_pos());
                                    dropped = pointer.map(|pos| (index, pos.x));
                                }
                                let mut rename = button.double_clicked();
                                button.context_menu(|ui| {
                                    rename |= ui.button("Rename").clicked();
                                    if ui.button("Duplicate").clicked() {
                                        duplicate = Some(index);
                                    }
                                    let (leaves, local) = (tab.item.leaves(), Origin::LocalShell);
                                    let remote = leaves.iter().any(|t| t.origin != local);
                                    if remote && ui.button("Reconnect").clicked() {
                                        reconnect = Some(index);
                                    }
                                    let logging =
                                        tab.item.focused().and_then(|term| term.pane.log_path());
                                    if logging.is_some() {
                                        if ui.button("Stop logging").clicked() {
                                            log = Some((index, None));
                                        }
                                    } else {
                                        if ui.button("Log to a file (raw)").clicked() {
                                            log = Some((index, Some(LogFormat::Raw)));
                                        }
                                        if ui.button("Log to a file (text)").clicked() {
                                            log = Some((index, Some(LogFormat::Text)));
                                        }
                                    }
                                    let ssh = tab
                                        .item
                                        .focused()
                                        .and_then(|term| sftp_source(&term.origin));
                                    if ssh.is_some() && ui.button("Browse files (SFTP)").clicked() {
                                        browse = Some(index);
                                    }
                                    let focused = tab.item.focused();
                                    if focused.is_some_and(|term| sends_break(&term.origin))
                                        && ui.button("Send break").clicked()
                                    {
                                        send_break = Some(index);
                                    }
                                    let tunnels = tab.item.focused().map(|term| &term.tunnels);
                                    if let Some(tunnels) =
                                        tunnels.filter(|t| t.connection.is_some())
                                    {
                                        ui.menu_button("Tunnels", |ui| {
                                            ui.horizontal(|ui| {
                                                let field = egui::TextEdit::singleline(
                                                    &mut self.tunnel_text,
                                                )
                                                .hint_text("-L 8080:db:5432, -R ..., -D 1080");
                                                let field = ui.add(field);
                                                let enter = field.lost_focus()
                                                    && ui
                                                        .input(|i| i.key_pressed(egui::Key::Enter));
                                                if ui.button("Add").clicked() || enter {
                                                    add_tunnel = Some(index);
                                                }
                                            });
                                            for (at, tunnel) in tunnels.list.iter().enumerate() {
                                                let row = tunnel_view::row(tunnel);
                                                ui.horizontal(|ui| {
                                                    ui.label(row.text);
                                                    let action = row
                                                        .action
                                                        .map(|text| ui.small_button(text));
                                                    if action.is_some_and(|button| button.clicked())
                                                    {
                                                        stop_tunnel = Some((index, at));
                                                    }
                                                });
                                            }
                                        });
                                    }
                                    ui.menu_button("Transfer files", |ui| {
                                        for kind in transfer_form::Kind::ALL {
                                            if ui.button(kind.title()).clicked() {
                                                transfer = Some((index, kind));
                                            }
                                        }
                                    });
                                    let origin = tab.item.focused().map(|term| &term.origin);
                                    let snippets =
                                        snippets_for(origin, &self.profiles, &self.snippets);
                                    if !snippets.is_empty() {
                                        ui.menu_button("Snippets", |ui| {
                                            for (n, snippet) in snippets.iter().enumerate() {
                                                let button = ui.button(&snippet.name);
                                                if button.on_hover_text(&snippet.text).clicked() {
                                                    send_snippet = Some((index, n));
                                                }
                                            }
                                        });
                                    }
                                    let pane = tab.item.focused().map(|term| term.id);
                                    let title = match self.broadcast.is_on() {
                                        true => "Broadcast input (on)",
                                        false => "Broadcast input",
                                    };
                                    ui.menu_button(title, |ui| {
                                        let mode = self.broadcast.mode();
                                        let picked = match mode {
                                            BroadcastMode::Picked(set) => {
                                                pane.is_some_and(|p| set.contains(&p))
                                            }
                                            _ => false,
                                        };
                                        let choices = [
                                            (
                                                *mode == BroadcastMode::Off,
                                                Command::BroadcastOff,
                                                "Off",
                                            ),
                                            (
                                                *mode == BroadcastMode::Tab,
                                                Command::BroadcastTab,
                                                "This tab",
                                            ),
                                            (
                                                *mode == BroadcastMode::AllTabs,
                                                Command::BroadcastAll,
                                                "All tabs",
                                            ),
                                            (
                                                picked,
                                                Command::BroadcastPick,
                                                "Picked panes: this one",
                                            ),
                                        ];
                                        for (checked, command, text) in choices {
                                            if ui.radio(checked, text).clicked() {
                                                broadcast = Some((index, command));
                                            }
                                        }
                                    });
                                    if ui.button("Close").clicked() {
                                        close = Some(index);
                                    }
                                });
                                if rename {
                                    self.renaming = Some((index, label));
                                }
                                if button.middle_clicked() || drawn.close {
                                    close = Some(index);
                                }
                            }
                            ui.add_space(4.0);
                            let plus = egui::Button::new(icon::PLUS)
                                .frame(false)
                                .min_size(egui::vec2(28.0, 28.0));
                            new =
                                ui.add(plus).on_hover_text("New tab on the local shell").clicked();
                        });
                    });
                // Every tab in a list, for when they do not all fit.
                let list = egui::Button::new(icon::CARET_DOWN)
                    .frame(false)
                    .min_size(egui::vec2(28.0, 28.0));
                egui::containers::menu::MenuButton::from_button(list)
                    .ui(ui, |ui| {
                        let start = format!("{}  Home", icon::HOUSE);
                        if ui.selectable_label(self.home_shown, start).clicked() {
                            home = true;
                        }
                        for (index, glyph, title, active) in &listed {
                            let text = format!("{glyph}  {title}");
                            if ui.selectable_label(*active, text).clicked() {
                                select = Some(*index);
                            }
                        }
                    })
                    .0
                    .on_hover_text("All tabs");
            });
        });
        if in_view.is_some() {
            self.tab_in_view = in_view;
        }
        if home {
            self.home_shown = true;
            self.renaming = None;
        }
        if let Some((index, name)) = renamed {
            self.renaming = None;
            if let Some(name) = name {
                self.tmux_renamed(index, &name);
                self.tabs.rename(index, Some(name));
            }
        }
        if let Some(index) = select {
            self.tabs.select(index);
            self.home_shown = false;
            // Scrolled into view even when it was the last one shown.
            self.tab_in_view = None;
        }
        // The broadcast choices act on the tab whose menu it was.
        if let Some((index, command)) = broadcast {
            self.tabs.select(index);
            self.run_command(ctx, command);
        }
        if let Some((index, n)) = send_snippet {
            self.send_snippet(index, n);
        }
        if let Some((from, x)) = dropped {
            self.renaming = None;
            self.tabs.move_tab(from, tabs::drop_index(&centres, from, x));
        }
        if let Some(index) = duplicate {
            self.tab_action(ctx, TabAction::Duplicate(index));
        }
        if let Some(index) = reconnect {
            self.tab_action(ctx, TabAction::Reconnect(index));
        }
        if let Some((index, format)) = log {
            self.tab_action(ctx, TabAction::Log(index, format));
        }
        if let Some(index) = browse {
            self.tab_action(ctx, TabAction::Sftp(index));
        }
        let breaking = send_break.and_then(|index| self.tabs.iter().nth(index));
        if let Some(term) = breaking.and_then(|tab| tab.item.focused()) {
            term.pane.send_break();
        }
        if let Some((index, kind)) = transfer {
            self.tab_action(ctx, TabAction::Transfer(index, kind));
        }
        if let Some((index, at)) = stop_tunnel {
            self.stop_tunnel(index, at);
        }
        if let Some(index) = add_tunnel {
            self.add_tunnel(ctx, index);
        }
        if let Some(index) = close {
            self.renaming = None;
            if !self.ask_tmux_close(index, true) {
                drop(self.tabs.close(index));
            }
        }
        if new {
            self.tab_action(ctx, TabAction::New);
        }
    }
}

impl App {
    /// The Tunnels window and its form, and what was asked there.
    fn tunnels_window(&mut self, ctx: &egui::Context) {
        if !self.tunnel_window.open && self.tunnel_window.form.is_none() {
            return;
        }
        let mut in_tabs = Vec::new();
        for tab in self.tabs.iter() {
            for term in tab.item.leaves() {
                for (at, tunnel) in term.tunnels.list.iter().enumerate() {
                    let tab = tab_label(tab, Some(term));
                    in_tabs.push(TabTunnel {
                        pane: term.id,
                        at,
                        tab,
                        row: tunnel_view::row(tunnel),
                    });
                }
            }
        }
        let (tunnels, manager) = (&self.tunnels, &self.tunnel_manager);
        let asked = self.tunnel_window.show(ctx, tunnels, manager, &self.profiles, &in_tabs);
        let Some(action) = asked else { return };
        match action {
            tunnel_window::Action::Start(name) => {
                if let Some(tunnel) = self.tunnels.iter().find(|tunnel| tunnel.name == name) {
                    self.tunnel_manager.start(tunnel, &self.profiles, false);
                }
            }
            tunnel_window::Action::Stop(name) => self.tunnel_manager.stop(&name),
            tunnel_window::Action::StartAll => {
                for tunnel in &self.tunnels {
                    if !self.tunnel_manager.state(&tunnel.name).is_on() {
                        self.tunnel_manager.start(tunnel, &self.profiles, false);
                    }
                }
            }
            tunnel_window::Action::StopAll => self.tunnel_manager.stop_all(),
            tunnel_window::Action::Save { tunnel, old, start } => {
                self.save_tunnel(*tunnel, old, start);
            }
            tunnel_window::Action::Delete(name) => {
                self.tunnel_manager.stop(&name);
                self.tunnels.retain(|tunnel| tunnel.name != name);
                self.save_profiles();
            }
            tunnel_window::Action::Session(kind) => {
                let mut form = self.form_aside.take().unwrap_or_else(|| Form::new(""));
                form.kind = kind;
                self.form = Some((form, None));
            }
            tunnel_window::Action::BrowseKey(whose) => {
                let ssh = std::env::home_dir().map(|home| home.join(".ssh"));
                let title = "Choose a private key";
                self.picker.pick(&self.runtime, ctx, Field::TunnelKey(whose), title, ssh);
            }
            tunnel_window::Action::Browse(url) => {
                if let Err(e) = link_open::open(&url) {
                    self.notice = Some(e);
                }
            }
            tunnel_window::Action::StopInTab { pane, at } => {
                let runtime = self.runtime.clone();
                if let Some(term) = self.term_mut(pane) {
                    stop_forward(&runtime, term, at);
                }
            }
        }
    }

    /// Keep `tunnel` in the place of `old`, or at the end. One that was on
    /// goes on with the new settings.
    fn save_tunnel(&mut self, tunnel: SavedTunnel, old: Option<String>, start: bool) {
        let place = old.and_then(|old| self.tunnels.iter().position(|t| t.name == old));
        let mut start = start;
        match place {
            Some(at) => {
                let before = std::mem::replace(&mut self.tunnels[at], tunnel.clone());
                start |= self.tunnel_manager.state(&before.name).is_on();
                self.tunnel_manager.stop(&before.name);
            }
            None => self.tunnels.push(tunnel.clone()),
        }
        self.save_profiles();
        if start {
            self.tunnel_manager.start(&tunnel, &self.profiles, false);
        }
        self.tunnel_window.open = true;
    }

    /// Stop forward `at` of the focused pane of tab `index`; a remote one is
    /// cancelled on the server off the UI thread.
    fn stop_tunnel(&mut self, index: usize, at: usize) {
        let term = self.tabs.iter_mut().nth(index).and_then(|tab| tab.item.focused_mut());
        if let Some(term) = term {
            stop_forward(&self.runtime, term, at);
        }
    }

    /// Start the forward typed in the "Tunnels" menu on the connection of
    /// the focused pane of tab `index`; `take_tunnels` adds it when started.
    fn add_tunnel(&mut self, ctx: &egui::Context, index: usize) {
        let term = self.tabs.iter().nth(index).and_then(|tab| tab.item.focused());
        let Some(term) = term else { return };
        let Some(connection) = term.tunnels.connection.clone() else { return };
        let spec = match tunnel_view::parse_typed(&self.tunnel_text) {
            Ok(spec) => spec,
            Err(e) => {
                term.pane.note(&e);
                return;
            }
        };
        self.tunnel_text.clear();
        let (id, sender, ctx) = (term.id, self.tunnel_started.0.clone(), ctx.clone());
        self.runtime.spawn(async move {
            let started = connection.start(&spec).await.map_err(|e| e.to_string());
            let _ = sender.send((id, (spec, started)));
            ctx.request_repaint();
        });
    }

    /// Put the forwards started from the menu in their panes' lists. A pane
    /// closed or reconnected meanwhile drops it (a listener stops).
    fn take_tunnels(&mut self) {
        while let Ok((id, tunnel)) = self.tunnel_started.1.try_recv() {
            let Some(term) = self.term_mut(id) else { continue };
            if term.tunnels.connection.is_some() && term.dropped.is_none() {
                term.pane.note(&ssh::describe(&tunnel));
                term.tunnels.list.push(tunnel);
            }
        }
    }
}

impl App {
    /// The questions of connections being made (password, passphrase,
    /// unknown host key), one at a time in a window of their own. Esc or
    /// Cancel/No answers no; messages go to the sidebar's notice.
    fn dialog(&mut self, ctx: &egui::Context) {
        while self.dialog.is_none() {
            match self.prompts.try_recv() {
                Ok(Prompt::Tell { text }) => self.notice = Some(text),
                Ok(prompt) => self.dialog = Some(Dialog { prompt, typed: String::new() }),
                Err(_) => return,
            }
        }
        let Some(dialog) = &mut self.dialog else { return };
        let mut answer = None;
        egui::Window::new("Connecting")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
                match &dialog.prompt {
                    Prompt::Secret { text, .. } => {
                        ui.label(text.as_str());
                        let edit = egui::TextEdit::singleline(&mut dialog.typed).password(true);
                        let field = ui.add(edit);
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if !field.has_focus() && !field.lost_focus() {
                            field.request_focus();
                        }
                        ui.horizontal(|ui| {
                            if ui.button("OK").clicked() || enter {
                                answer = Some(true);
                            }
                            if ui.button("Cancel").clicked() || escape {
                                answer = Some(false);
                            }
                        });
                    }
                    Prompt::Confirm { text, .. } => {
                        ui.label(text.as_str());
                        ui.horizontal(|ui| {
                            if ui.button("Yes").clicked() {
                                answer = Some(true);
                            }
                            if ui.button("No").clicked() || escape {
                                answer = Some(false);
                            }
                        });
                    }
                    Prompt::Tell { .. } => answer = Some(false),
                }
            });
        let Some(answer) = answer else { return };
        let Some(Dialog { prompt, typed }) = self.dialog.take() else { return };
        // The connection may have given up meanwhile: then nobody listens.
        match prompt {
            Prompt::Secret { reply, .. } => _ = reply.send(answer.then_some(typed)),
            Prompt::Confirm { reply, .. } => _ = reply.send(answer),
            Prompt::Tell { .. } => {}
        }
    }

    /// The session tree on the left, while open: a search field and the
    /// saved profiles by folder; clicking a folder opens or closes it.
    /// The SFTP panel on the right, while open.
    /// The focused terminal gets the keys this frame: a pane is shown and
    /// no text field, dialog, search bar or tab rename has them.
    fn terminal_has_keys(&self, ctx: &egui::Context) -> bool {
        let Some(term) = self.tabs.current().and_then(|tab| tab.item.focused()) else {
            return false;
        };
        !self.home_shown
            && !ctx.wants_keyboard_input()
            && term.search.is_none()
            && self.renaming.is_none()
            && self.dialog.is_none()
            && self.form.is_none()
            && self.import.is_none()
            && self.palette.is_none()
            && self.snippet_window.is_none()
            && self.paste_ask.is_none()
            && self.tunnel_window.form.is_none()
    }

    /// The focused pane's SFTP list has the keyboard (pointer over it, or
    /// clicked last).
    fn sftp_has_keys(&self) -> bool {
        let focused = self.tabs.current().and_then(|tab| tab.item.focused()).map(|t| t.id);
        !self.home_shown
            && focused.and_then(|id| self.sftp.get(&id)).is_some_and(|h| h.shown().has_keys())
    }

    fn sftp_panel(&mut self, ctx: &egui::Context) {
        // Panels of panes that are gone go with them.
        let live: HashSet<u64> =
            self.tabs.iter().flat_map(|tab| tab.item.leaves().into_iter().map(|t| t.id)).collect();
        self.sftp.retain(|id, _| live.contains(id));
        let focused = self.tabs.current().and_then(|tab| tab.item.focused());
        // `ssh` typed in the pane goes on to another server: its files too.
        if let Some(term) = focused
            && let Some(hosts) = self.sftp.get_mut(&term.id)
            && let Some(hops) = term.miftah.hops()
        {
            hosts.follow(&hops, term.miftah.at_prompt());
        }
        let focused = focused.map(|term| term.id);
        for hosts in self.sftp.values_mut() {
            hosts.poll();
        }
        let shown = focused.filter(|_| !self.home_shown);
        let ready = shown.and_then(|id| self.sftp.get(&id)).is_some_and(|h| h.shown().is_ready());
        if !ready && ctx.input(|i| !i.raw.dropped_files.is_empty()) {
            let text = "Dropped files go to the SFTP panel: open one on a connected SSH tab first";
            self.notice = Some(text.to_owned());
        } else if ctx.input(|i| i.raw.dropped_files.iter().any(|file| file.path.is_none())) {
            let text = "Nothing uploaded: what was dropped is not a file on this computer";
            self.notice = Some(text.to_owned());
        }
        let Some(id) = shown else { return };
        let Some(view) = self.sftp.get_mut(&id) else { return };
        let mut keep = true;
        let panel = egui::SidePanel::right("sftp").default_width(340.0).width_range(240.0..=720.0);
        let panel = panel.show(ctx, |ui| keep = view.show(ui));
        if ready && ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            drop_target(ctx, panel.response.rect, view.shown().dir());
        }
        if !keep {
            self.sftp.remove(&id);
        }
    }

    /// Put the files chosen in the file dialog in their fields.
    fn take_picked(&mut self, ctx: &egui::Context) {
        let home = std::env::home_dir();
        for (field, path) in self.picker.take() {
            match field {
                Field::Key => {
                    if let Some((form, _)) = &mut self.form {
                        form.key = picker::tilde(&path, home.as_deref());
                    }
                }
                Field::TunnelKey(whose) => {
                    if let Some(form) = &mut self.tunnel_window.form {
                        let key = match whose {
                            KeyOf::Server => &mut form.key,
                            KeyOf::Host => &mut form.host_key,
                        };
                        *key = picker::tilde(&path, home.as_deref());
                    }
                }
                Field::Font => {
                    if let Some((form, _)) = &mut self.appearance_window {
                        form.font = path.display().to_string();
                    }
                }
                Field::Import => {
                    if let Some(form) = &mut self.import {
                        form.file = path.display().to_string();
                    }
                }
                Field::Scheme => {
                    // Read and parsed off the UI thread; the settings window
                    // takes the result.
                    let sender = self.scheme_read.0.clone();
                    let ctx = ctx.clone();
                    self.runtime.spawn(async move {
                        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                        let read = tokio::fs::read_to_string(&path).await;
                        let read = read.map_err(|error| format!("{}: {error}", path.display()));
                        let name = name.unwrap_or_else(|| "Imported".into());
                        let _ = sender.send(
                            read.and_then(|text| wharfterm_core::scheme::from_file(&name, &text)),
                        );
                        ctx.request_repaint();
                    });
                }
            }
        }
    }

    /// Open the SFTP panel of the SSH pane `id`: over the pane's own
    /// connection when it has one (nothing asked again), else by logging in
    /// anew. False when the pane is not an SSH one.
    fn open_sftp(&mut self, ctx: &egui::Context, id: u64) -> bool {
        let runtime = self.runtime.clone();
        let asker = self.asker.clone();
        let Some(term) = self.term_mut(id) else { return false };
        let Some(source) = sftp_source(&term.origin) else { return false };
        let shell = term.pane.working_dir();
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        let connection = term.tunnels.connection.clone();
        let via = connection.clone().map(Via::new);
        let view = match connection {
            Some(connection) => SftpView::over(&runtime, source.target, connection, wake.clone()),
            None => SftpView::connect(&runtime, source, asker.clone(), wake.clone()),
        };
        let hosts = Hosts::new(view.with_shell(shell), via, &runtime, asker, wake);
        self.sftp.insert(id, hosts);
        true
    }

    /// The file transfer form, then its transfer's status, while open.
    fn transfer_window(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.transfer else { return };
        let pane = self.tabs.iter().nth(form.tab).and_then(|tab| tab.item.focused());
        let Some(pane) = pane.map(|term| &term.pane) else {
            self.transfer = None;
            return;
        };
        match form.show(ctx, pane.transfer_line()) {
            Some(Outcome::Start(job)) => {
                let ctx = ctx.clone();
                pane.start_transfer(job, &self.runtime, move || ctx.request_repaint());
            }
            Some(Outcome::Cancel) => pane.cancel_transfer(),
            Some(Outcome::Close) => self.transfer = None,
            None => {}
        }
    }

    /// The menu bar and the toolbar, across the top of the window.
    fn top_bars(&mut self, ctx: &egui::Context) {
        let keys = self.keymap.clone();
        let mut chosen = None;
        egui::TopBottomPanel::top("menu").show(ctx, |ui| {
            chosen = chrome::menu_bar(ui, &keys);
        });
        let mut quick = None;
        let margin = egui::Margin::symmetric(8, 6);
        let frame = egui::Frame::side_top_panel(&ctx.style()).inner_margin(margin);
        egui::TopBottomPanel::top("toolbar").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let tip = |action: Action| match action.shortcut(&keys) {
                    Some(keys) => format!("{} ({keys})", action.label()),
                    None => action.label().to_owned(),
                };
                let command = |c| Action::Command(c);
                let shown = self.sidebar.is_some();
                let sessions =
                    ui.selectable_label(shown, format!("{}  Sessions", icon::SIDEBAR_SIMPLE));
                if sessions.on_hover_text(tip(command(Command::SessionTree))).clicked() {
                    chosen = Some(command(Command::SessionTree));
                }
                ui.separator();
                let buttons = [
                    (icon::PLUS, "New tab", Command::NewTab),
                    (icon::FILE_PLUS, "New session", Command::NewProfile),
                ];
                for (glyph, text, c) in buttons {
                    let button = ui.add(style::icon_button(glyph, text));
                    if button.on_hover_text(tip(command(c))).clicked() {
                        chosen = Some(command(c));
                    }
                }
                ui.separator();
                let accent = style::accent(ui.visuals());
                ui.label(egui::RichText::new(icon::LIGHTNING).color(accent));
                let field = egui::TextEdit::singleline(&mut self.quick)
                    .hint_text("Quick connect: ssh user@host")
                    .desired_width(196.0);
                let field = ui.add(field).on_hover_text(quick::HELP);
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let go = ui.button("Connect").clicked();
                if (enter || go) && !self.quick.trim().is_empty() {
                    quick = Some(std::mem::take(&mut self.quick));
                }
                ui.separator();
                let ssh = self
                    .tabs
                    .current()
                    .and_then(|tab| tab.item.focused())
                    .is_some_and(|term| sftp_source(&term.origin).is_some());
                let tab = !self.home_shown && !self.tabs.is_empty();
                let buttons = [
                    (icon::SQUARE_SPLIT_HORIZONTAL, "Split right", Command::SplitSideBySide, tab),
                    (icon::SQUARE_SPLIT_VERTICAL, "Split down", Command::SplitAboveBelow, tab),
                    (icon::FOLDER_OPEN, "SFTP", Command::BrowseFiles, ssh && tab),
                    (icon::MAGNIFYING_GLASS, "Find", Command::Find, tab),
                ];
                for (glyph, text, c, enabled) in buttons {
                    let button = ui.add_enabled(enabled, style::icon_button(glyph, text));
                    let button = match enabled {
                        true => button.on_hover_text(tip(command(c))),
                        false => button.on_disabled_hover_text(match c {
                            Command::BrowseFiles => "Files of an SSH tab",
                            _ => "Open a tab first",
                        }),
                    };
                    if button.clicked() {
                        chosen = Some(command(c));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let settings = ui.add(egui::Button::new(icon::GEAR_SIX));
                    if settings.on_hover_text("Wharfterm settings").clicked() {
                        chosen = Some(command(Command::Appearance));
                    }
                    let all = ui.add(style::icon_button(icon::COMMAND, "All commands"));
                    self.palette_button = all.rect;
                    if all.on_hover_text(tip(Action::Palette)).clicked() {
                        chosen = Some(Action::Palette);
                    }
                });
            });
        });
        if let Some(text) = quick {
            self.quick_connect(ctx, text);
        }
        match chosen {
            Some(Action::Command(command)) => self.run_command(ctx, command),
            Some(Action::Palette) => {
                self.palette = match self.palette.take() {
                    Some(_) => None,
                    None => Some(Palette::new()),
                };
            }
            Some(Action::ImportSessions) => {
                if self.import.is_none() {
                    self.import = Some(ImportForm::new(Source::OpenSsh));
                }
            }
            Some(Action::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Some(Action::About) => self.about = true,
            None => {}
        }
    }

    /// Open a tab for a quick connect line; a line that means nothing is
    /// put back in the field, and the reason shown.
    fn quick_connect(&mut self, ctx: &egui::Context, text: String) {
        match quick::parse(&text) {
            Ok(target) => self.open(ctx, Origin::Quick { text, target }, Place::NewTab),
            Err(e) => {
                self.quick = text;
                self.notice = Some(e);
            }
        }
    }

    /// The line along the bottom: what the focused pane is connected to,
    /// logging and broadcast, messages, and the size of the terminal.
    fn status_bar(&mut self, ctx: &egui::Context) {
        let mut dismiss = false;
        let tunnels = self.tunnel_manager.counts();
        let mut show_tunnels = false;
        let margin = egui::Margin::symmetric(8, 3);
        let frame = egui::Frame::side_top_panel(&ctx.style()).inner_margin(margin);
        egui::TopBottomPanel::bottom("status").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let dark = ui.visuals().dark_mode;
                let term = self.tabs.current().and_then(|tab| tab.item.focused());
                match term.filter(|_| !self.home_shown) {
                    None => {
                        let accent = style::accent(ui.visuals());
                        ui.label(egui::RichText::new(icon::HOUSE).color(accent));
                        ui.label("Start page");
                    }
                    Some(term) => {
                        let target = origin_target(&term.origin);
                        let kind = style::Kind::of(target);
                        if let Some(rgb) = color_for(&self.profiles, &term.origin) {
                            let tip = "This profile's tab colour";
                            ui.label(egui::RichText::new("\u{25a0}").color(color(rgb)))
                                .on_hover_text(tip);
                        }
                        ui.label(egui::RichText::new(kind.icon()).color(kind.color(dark)));
                        ui.label(chrome::describe(target));
                        let connection = term.tunnels.connection.as_ref();
                        if let Some(connection) = connection.filter(|_| term.dropped.is_none()) {
                            ui.separator();
                            chrome::security_label(ui, &connection.security());
                        }
                        if let Some(link) = term.tunnels.mosh.as_ref()
                            && term.pane.closed().is_none()
                        {
                            ui.separator();
                            chrome::mosh_label(ui, link);
                        }
                        // Miftah's trail: who the user became in this pane.
                        if let Some(trail) = term.miftah.trail().text() {
                            ui.separator();
                            let accent = style::accent(ui.visuals());
                            ui.label(egui::RichText::new(icon::KEY).color(accent))
                                .on_hover_text("Who you became in this pane (Miftah)");
                            ui.label(trail);
                        }
                        if term.dropped.is_some() {
                            ui.separator();
                            let text = format!("{}  Disconnected", icon::PLUGS);
                            ui.colored_label(ui.visuals().warn_fg_color, text);
                        }
                        if let Some(path) = term.pane.log_path() {
                            ui.separator();
                            let text = format!("{}  Logging to {}", icon::RECORD, path.display());
                            ui.colored_label(ui.visuals().error_fg_color, text);
                        }
                    }
                }
                // The address under the pointer, in any pane of the tab.
                let tab = self.tabs.current().filter(|_| !self.home_shown);
                let leaves = tab.map(|tab| tab.item.leaves()).unwrap_or_default();
                if let Some(link) = leaves.iter().find_map(|term| term.link.as_ref()) {
                    ui.separator();
                    let open = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
                    // As it is, letter by letter: marks that turn the text
                    // around would show another address than the one opened.
                    let url = plain_text(&link.url);
                    let text = format!("{}  {url}  ({open}+click opens)", icon::LINK);
                    ui.add(egui::Label::new(text).truncate());
                }
                if self.broadcast.is_on() {
                    ui.separator();
                    let text = format!("{}  Broadcasting input", icon::BROADCAST);
                    ui.colored_label(BROADCAST_COLOR, text);
                }
                if tunnels != (0, 0) {
                    ui.separator();
                    let (text, color) = match tunnels {
                        (1, 0) => ("1 tunnel".to_owned(), style::accent(ui.visuals())),
                        (up, 0) => (format!("{up} tunnels"), style::accent(ui.visuals())),
                        (up, waiting) => {
                            let s = if up == 1 { "" } else { "s" };
                            let text = format!("{up} tunnel{s}, {waiting} waiting");
                            (text, ui.visuals().warn_fg_color)
                        }
                    };
                    let text = egui::RichText::new(format!("{}  {text}", icon::SUBWAY));
                    let button = egui::Button::new(text.color(color)).frame(false);
                    show_tunnels = ui.add(button).on_hover_text("Show the tunnels").clicked();
                }
                if self.connecting > 0 {
                    ui.separator();
                    ui.spinner();
                    ui.label("Connecting...");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.home_shown && !self.tabs.is_empty() {
                        let (cols, rows) = self.size;
                        ui.label(format!("{cols} \u{d7} {rows}"));
                        if self.zoom != 0.0 {
                            let text = format!("{} {} pt", icon::MAGNIFYING_GLASS, self.points);
                            let zoom = ui.small_button(text).on_hover_text("Reset zoom");
                            if zoom.clicked() {
                                self.zoom = 0.0;
                            }
                        }
                    }
                    let count = match self.tabs.len() {
                        0 => String::new(),
                        1 => "1 tab".to_owned(),
                        n => format!("{n} tabs"),
                    };
                    if !count.is_empty() {
                        ui.label(count);
                        ui.separator();
                    }
                    if let Some(notice) = &self.notice {
                        ui.separator();
                        let x = egui::Button::new(icon::X).frame(false);
                        dismiss = ui.add(x).on_hover_text("Dismiss").clicked();
                        ui.label(notice.as_str());
                    }
                });
            });
        });
        if dismiss {
            self.notice = None;
        }
        self.tunnel_window.open |= show_tunnels;
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        let mut open = self.about;
        egui::Window::new("About Wharfterm")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.heading(format!("Wharfterm {}", env!("CARGO_PKG_VERSION")));
                ui.label("Terminal and remote-access client.");
                ui.label("SSH, SFTP, serial, Telnet and raw TCP.");
                ui.label("Copyright (C) 2026 Majid Ali");
                ui.label("Licensed under the GNU GPL, version 3 or later.");
                ui.hyperlink(env!("CARGO_PKG_REPOSITORY"));
            });
        self.about = open;
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let Some(bar) = &mut self.sidebar else { return };
        let mut open = None;
        let mut edit = None;
        let mut delete = None;
        let mut duplicate = None;
        let mut folder = None;
        let mut dropped: Option<(Dragged, String)> = None;
        let mut import = false;
        let panel = egui::SidePanel::left("sessions").default_width(250.0);
        panel.width_range(180.0..=480.0).show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                style::heading(ui, "Sessions");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let hint = "Import the sessions of OpenSSH, PuTTY or MobaXterm";
                    let button = egui::Button::new(icon::DOWNLOAD_SIMPLE).frame(false);
                    import |= ui.add(button).on_hover_text(hint).clicked();
                    let button = egui::Button::new(icon::PLUS).frame(false);
                    let new = ui.add(button).on_hover_text("New saved session");
                    if new.clicked() {
                        edit = Some(Form::new(""));
                    }
                });
            });
            ui.add_space(4.0);
            let search = egui::TextEdit::singleline(&mut bar.search)
                .hint_text(format!("{}  Search sessions", icon::MAGNIFYING_GLASS))
                .margin(egui::Margin::symmetric(8, 5))
                .desired_width(f32::INFINITY);
            ui.add(search);
            ui.add_space(4.0);
            ui.separator();
            if let Some(error) = &self.profiles_error {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
            } else if self.profiles.is_empty() {
                ui.add_space(8.0);
                ui.label("No saved sessions yet.");
                ui.add_space(4.0);
                if ui.add(style::icon_button(icon::PLUS, "New session...")).clicked() {
                    edit = Some(Form::new(""));
                }
                if ui.button("Import from OpenSSH, PuTTY or MobaXterm...").clicked() {
                    import = true;
                }
            }
            let rows = session_tree::rows(&self.profiles, &self.folders, &bar.closed, &bar.search);
            let dark = ui.visuals().dark_mode;
            let folder_color = style::surfaces(dark).weak;
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for row in rows {
                    let depth = row.depth;
                    {
                        match row.kind {
                            RowKind::Folder { path, name, open } => {
                                let mark = if open { icon::FOLDER_OPEN } else { icon::FOLDER };
                                let row = chrome::tree_row(
                                    ui,
                                    depth,
                                    mark,
                                    folder_color,
                                    &name,
                                    true,
                                    false,
                                );
                                let count = session_tree::folder_count(&self.profiles, &path);
                                let plural = if count == 1 { "" } else { "s" };
                                let row = row.on_hover_text(format!(
                                    "{count} session{plural}\nDrag onto a folder to move it\n\
                                     Right-click: New session or folder here, Rename, Delete"
                                ));
                                let dragged = Dragged::Folder(path.clone());
                                tree_dnd(ui, &row, dragged, &path, &mut dropped);
                                row.context_menu(|ui| {
                                    folder_menu(
                                        ui,
                                        &path,
                                        &name,
                                        count,
                                        bar,
                                        &mut edit,
                                        &mut folder,
                                    )
                                });
                                if row.clicked() && !bar.closed.remove(&path) {
                                    bar.closed.insert(path);
                                }
                            }
                            RowKind::Profile(index) => {
                                let profile = &self.profiles[index];
                                let kind = style::Kind::of(Some(&profile.target));
                                let (glyph, tint) = (kind.icon(), kind.color(dark));
                                let name = profile.name.as_str();
                                let picked = bar.selected.as_deref() == Some(name);
                                let row =
                                    chrome::tree_row(ui, depth, glyph, tint, name, false, picked);
                                let place = chrome::describe(Some(&profile.target));
                                let tip = format!(
                                    "{place}\nDouble-click to open in a new tab, drag onto a \
                                     folder to move it"
                                );
                                let row = row.on_hover_text(tip);
                                let here = session_tree::folder_path(&profile.group);
                                let dragged = Dragged::Profile(profile.name.clone());
                                tree_dnd(ui, &row, dragged, &here, &mut dropped);
                                if row.clicked() || row.secondary_clicked() {
                                    bar.selected = Some(profile.name.clone());
                                }
                                if row.double_clicked() {
                                    open = Some(index);
                                }
                                row.context_menu(|ui| {
                                    if ui.button("Open").clicked() {
                                        open = Some(index);
                                    }
                                    if ui.button("Edit...").clicked() {
                                        edit = Some(Form::edit(profile));
                                    }
                                    if ui.button("Duplicate").clicked() {
                                        duplicate = Some(profile.name.clone());
                                    }
                                    ui.menu_button("Delete", |ui| {
                                        let sure = format!("Delete \"{}\"", profile.name);
                                        if ui.button(sure).clicked() {
                                            delete = Some(profile.name.clone());
                                        }
                                    });
                                });
                            }
                        }
                    }
                }
                // Below the rows: drop here for the top level.
                let rest = ui.available_size_before_wrap().max(egui::vec2(10.0, 40.0));
                let (rect, blank) = ui.allocate_exact_size(rest, egui::Sense::click());
                blank.context_menu(|ui| new_items(ui, "", bar, &mut edit, &mut folder));
                if blank.dnd_hover_payload::<Dragged>().is_some() {
                    let color = ui.visuals().selection.stroke.color;
                    let area = rect.with_max_y(rect.top() + 32.0).shrink(2.0);
                    let stroke = egui::Stroke::new(1.5_f32, color);
                    ui.painter().rect_stroke(area, 6.0, stroke, egui::StrokeKind::Inside);
                    let font = egui::FontId::proportional(12.5);
                    let text = "Drop here: top level";
                    let at = area.center();
                    ui.painter().text(at, egui::Align2::CENTER_CENTER, text, font, color);
                }
                if let Some(payload) = blank.dnd_release_payload::<Dragged>() {
                    dropped = Some(((*payload).clone(), String::new()));
                }
            });
            if let Some(payload) = egui::DragAndDrop::payload::<Dragged>(ui.ctx())
                && let Some(pos) = ui.ctx().pointer_interact_pos()
            {
                let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tree-move"));
                let painter = ui.ctx().layer_painter(layer);
                let text = format!("Move \"{}\"", payload.name());
                let font = egui::FontId::proportional(12.5);
                let galley = painter.layout_no_wrap(text, font, ui.visuals().text_color());
                let at = pos + egui::vec2(14.0, 10.0);
                let back = egui::Rect::from_min_size(at, galley.size()).expand(4.0);
                painter.rect_filled(back, 4.0, ui.visuals().window_fill);
                let stroke = (1.0_f32, ui.visuals().selection.stroke.color);
                painter.rect_stroke(back, 4.0, stroke, egui::StrokeKind::Inside);
                painter.galley(at, galley, ui.visuals().text_color());
            }
        });
        if let Some(index) = open {
            self.open_profile(ctx, index);
        }
        if let Some(form) = edit {
            self.form = Some((form, None));
        }
        if import && self.import.is_none() {
            self.import = Some(ImportForm::new(Source::OpenSsh));
        }
        if let Some(name) = duplicate
            && let Some(copy) = profile_form::duplicate(&mut self.profiles, &name)
            && self.save_profiles()
        {
            if let Some(bar) = &mut self.sidebar {
                bar.selected = Some(copy.clone());
            }
            self.copy_secrets(name, copy);
        }
        if let Some(name) = delete
            && profile_form::remove(&mut self.profiles, &name)
            && self.save_profiles()
        {
            self.profile_renamed(name, None);
        }
        let (profiles, folders) = (&mut self.profiles, &mut self.folders);
        let moved = match folder {
            Some(FolderChange::New { parent, name }) => {
                match session_tree::add_folder(profiles, folders, &parent, &name) {
                    Some(_) => {
                        // Open the folders on the way to it.
                        if let Some(bar) = &mut self.sidebar {
                            let mut at = parent.as_str();
                            while !at.is_empty() {
                                bar.closed.remove(at);
                                at = session_tree::parent_folder(at);
                            }
                        }
                        1
                    }
                    None => {
                        self.notice = Some(format!("Folder \"{}\" is there already", name.trim()));
                        0
                    }
                }
            }
            Some(FolderChange::Rename { path, name }) => {
                session_tree::rename_folder(profiles, folders, &path, &name)
            }
            Some(FolderChange::Delete(path)) => {
                session_tree::remove_folder(profiles, folders, &path)
            }
            None => 0,
        };
        let dropped = dropped.map_or(0, |(dragged, to)| {
            session_tree::drop_into(&mut self.profiles, &mut self.folders, &dragged, &to)
        });
        if moved + dropped > 0 {
            self.save_profiles();
        }
    }

    /// Open the saved profile at `index` in a new tab.
    fn open_profile(&mut self, ctx: &egui::Context, index: usize) {
        let Some(Profile { name, target, reconnect, log, .. }) = self.profiles.get(index) else {
            return;
        };
        let (name, target, reconnect) = (name.clone(), target.clone(), *reconnect);
        let origin = Origin::Profile { name, target, reconnect, log: *log };
        self.open(ctx, origin, Place::NewTab);
    }

    /// A profile was renamed (`to`) or deleted: its saved secrets
    /// follow.
    fn profile_renamed(&mut self, from: String, to: Option<String>) {
        // Tunnels that log in with it follow a new name; those of a deleted
        // profile say that it is gone.
        if let Some(to) = &to {
            let mut followed = false;
            for tunnel in &mut self.tunnels {
                if tunnel.profile.as_ref() == Some(&from) {
                    tunnel.profile = Some(to.clone());
                    followed = true;
                }
            }
            if followed {
                self.save_profiles();
            }
        }
        self.move_secrets(from, to);
    }

    /// The saved profiles open in tabs, each with its SSH connection if it
    /// has one. A dropped session is not open.
    fn open_profiles(&self) -> fleet::Open {
        let mut open = fleet::Open::new();
        for term in self.tabs.iter().flat_map(|tab| tab.item.leaves()) {
            let Some(name) = profile_name(&term.origin) else { continue };
            if term.dropped.is_none() {
                let connection = open.entry(name.to_owned()).or_default();
                *connection = connection.take().or_else(|| term.tunnels.connection.clone());
            }
        }
        open
    }

    /// The start page, in the place of the terminal.
    fn home_page(&mut self, ctx: &egui::Context) {
        if self.title.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(APP_NAME.to_owned()));
            self.title = None;
        }
        let open = self.open_profiles();
        let watching = self.appearance.watch_servers;
        let fill = style::surfaces(ctx.style().visuals.dark_mode).sunken;
        let frame = egui::Frame::NONE.fill(fill).inner_margin(egui::Margin::symmetric(24, 0));
        let mut pick = None;
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            let (home, runtime) = (&mut self.home, &self.runtime);
            pick = home::show(ui, home, runtime, &self.profiles, &open, watching);
        });
        match pick {
            Some(Pick::Profile(index)) => self.open_profile(ctx, index),
            Some(Pick::EditProfile(index)) => {
                if let Some(profile) = self.profiles.get(index) {
                    self.form = Some((Form::edit(profile), None));
                }
            }
            Some(Pick::GoTo(name)) => {
                let shows = |term: &&Term| profile_name(&term.origin) == Some(&name);
                let found = self.tabs.iter().position(|t| t.item.leaves().iter().any(shows));
                if let Some(index) = found {
                    self.tabs.select(index);
                    self.home_shown = false;
                }
            }
            Some(Pick::New(kind)) => {
                let mut form = Form::new("");
                form.kind = kind;
                self.form = Some((form, None));
            }
            Some(Pick::Serial(device)) => {
                self.quick_connect(ctx, format!("serial {device} 115200"))
            }
            Some(Pick::Import) => {
                if self.import.is_none() {
                    self.import = Some(ImportForm::new(Source::OpenSsh));
                }
            }
            Some(Pick::Ping) => {
                self.home.ping(&self.runtime, ctx, &self.profiles);
            }
            Some(Pick::Watch(on)) => {
                self.appearance.watch_servers = on;
                self.save_profiles();
            }
            Some(Pick::Browse(address)) => {
                if let Err(e) = link_open::open(&address) {
                    self.notice = Some(e);
                }
            }
            None => {}
        }
    }

    /// Write the profiles to disk, off the UI thread. Not when they could not
    /// be read: that would replace the user's file with what little we have.
    /// False if they are not written.
    fn save_profiles(&mut self) -> bool {
        if self.profiles_error.is_some() {
            self.notice = Some("The profile file could not be read, so it is not written".into());
            return false;
        }
        // The saver lives as long as the runtime, which outlives the window.
        self.saver.send(self.profile_file()).is_ok()
    }

    /// Everything the profile file holds, as the window has it now.
    fn profile_file(&self) -> ProfileFile {
        ProfileFile {
            folders: self.folders.clone(),
            appearance: self.appearance.clone(),
            updates: self.updates.clone(),
            lock: self.guard.settings.clone(),
            keys: self.keys.clone(),
            snippets: self.snippets.clone(),
            highlights: self.highlights.clone(),
            tunnels: self.tunnels.clone(),
            profiles: self.profiles.clone(),
        }
    }

    /// The encrypted export/import window. An opened export is merged like
    /// `wharfterm import <file>`: profiles saved first, then the saved secrets of
    /// the profiles it added put in the keychain off the UI thread.
    fn bundle_window(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.bundle_window else { return };
        let file = || ProfileFile {
            folders: self.folders.clone(),
            appearance: self.appearance.clone(),
            updates: self.updates.clone(),
            lock: self.guard.settings.clone(),
            keys: self.keys.clone(),
            snippets: self.snippets.clone(),
            highlights: self.highlights.clone(),
            tunnels: self.tunnels.clone(),
            profiles: self.profiles.clone(),
        };
        let (contents, own) = match form.show(ctx, &self.runtime, file) {
            bundle_view::Outcome::Open => return,
            bundle_view::Outcome::Closed(notice) => {
                self.bundle_window = None;
                if notice.is_some() {
                    self.notice = notice;
                }
                return;
            }
            bundle_view::Outcome::Import(contents, own) => (*contents, own),
        };
        self.bundle_window = None;
        if self.profiles_error.is_some() {
            self.notice = Some("The profile file could not be read, so it is not written".into());
            return;
        }
        let mut current = self.profile_file();
        let names = cli_bundle::new_names(&current, &contents.file);
        let added = current.absorb(contents.file, own);
        if current.appearance.font != self.appearance.font {
            let (has_bold, _) = install_fonts(ctx, current.appearance.font.as_deref());
            self.has_bold = has_bold;
        }
        let ProfileFile {
            folders,
            appearance,
            updates: _,
            lock: _,
            keys: _,
            snippets,
            highlights,
            tunnels,
            profiles,
        } = current;
        self.tunnels = tunnels;
        (self.folders, self.appearance, self.snippets, self.highlights, self.profiles) =
            (folders, appearance, snippets, highlights, profiles);
        let left_out = match added.left_out {
            0 => String::new(),
            n => format!("; {n} things that run by themselves were not taken"),
        };
        self.notice = Some(format!(
            "Imported {} profiles, {} snippets, {} highlight rules, {} tunnels{left_out}",
            added.profiles, added.snippets, added.highlights, added.tunnels
        ));
        if added.any() && !self.save_profiles() {
            return;
        }
        if contents.secrets.is_empty() || names.is_empty() {
            return;
        }
        let asker = self.asker.clone();
        let secrets = contents.secrets;
        self.runtime.spawn_blocking(move || {
            let store = KeychainStore::new();
            if let Err(e) = wharfterm_core::secrets::restore(&store, &secrets, &names) {
                asker.tell(&format!("The saved passwords were not put in the keychain: {e}"));
            }
        });
    }

    /// File the saved secrets of profile `from` under `to`, or forget them
    /// when `to` is `None`; off the UI thread (the keychain may block).
    fn move_secrets(&self, from: String, to: Option<String>) {
        let asker = self.asker.clone();
        self.runtime.spawn(async move {
            let store = KeychainStore::new();
            let moved = move || saved::move_secrets(&store, &from, to.as_deref());
            if let Ok(Err(e)) = tokio::task::spawn_blocking(moved).await {
                asker.tell(&format!("The saved password or passphrase was not updated: {e}"));
            }
        });
    }

    /// Give the duplicate `to` of profile `from` its saved password and
    /// passphrase.
    fn copy_secrets(&self, from: String, to: String) {
        let asker = self.asker.clone();
        self.runtime.spawn(async move {
            let store = KeychainStore::new();
            let copied = move || saved::copy_secrets(&store, &from, &to);
            if let Ok(Err(e)) = tokio::task::spawn_blocking(copied).await {
                asker.tell(&format!("The saved password or passphrase was not copied: {e}"));
            }
        });
    }

    /// The form to create or edit a profile, in a window of its own.
    fn profile_form(&mut self, ctx: &egui::Context) {
        let Some((form, error)) = &mut self.form else { return };
        let title = if form.editing.is_some() { "Edit session" } else { "New session" };
        let window = egui::Window::new(title).collapsible(false).resizable(false);
        let window = window.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
        // The window keeps its size between kinds and pages; Save and Cancel
        // stay in sight in a small one.
        let height = (ctx.content_rect().height() - 220.0).clamp(120.0, 389.0);
        let mut folders = self.folders.clone();
        folders.extend(self.profiles.iter().map(|p| p.group.clone()).filter(|g| !g.is_empty()));
        folders.sort_by_key(|folder| folder.to_lowercase());
        folders.dedup();
        let tested = self.form_test.as_ref().map(Probe::outcome);
        let mut asked = session_form::Asked::default();
        window.show(ctx, |ui| {
            let error = error.as_deref();
            asked = session_form::show(ui, form, error, &folders, tested.as_ref(), height);
        });
        let session_form::Asked { save, cancel, test, browse_key, tunnel } = asked;
        if test {
            match form.checked(&self.profiles) {
                Ok(profile) => {
                    *error = None;
                    let saved = form.editing.clone();
                    let ctx = ctx.clone();
                    let wake = move || ctx.request_repaint();
                    let (runtime, asker) = (&self.runtime, self.asker.clone());
                    self.form_test =
                        Some(Probe::start(runtime, saved, profile.target, asker, wake));
                }
                Err((page, why)) => {
                    form.page = page;
                    *error = Some(why);
                }
            }
        }
        if browse_key {
            let ssh = std::env::home_dir().map(|home| home.join(".ssh"));
            let title = "Choose a private key";
            self.picker.pick(&self.runtime, ctx, Field::Key, title, ssh);
        }
        if tunnel {
            self.form_aside = self.form.take().map(|(form, _)| form);
            self.form_test = None;
            self.tunnel_window.new_form(&self.profiles);
        } else if cancel {
            self.form = None;
            self.form_test = None;
        } else if save {
            self.form_test = None;
            match form.checked(&self.profiles) {
                Ok(profile) => {
                    let old = form.editing.take();
                    let new_name = profile.name.clone();
                    profile_form::apply(&mut self.profiles, old.as_deref(), profile);
                    let renamed = old.filter(|old| *old != new_name);
                    self.form = None;
                    if self.save_profiles()
                        && let Some(old) = renamed
                    {
                        self.profile_renamed(old, Some(new_name));
                    }
                }
                Err((page, why)) => {
                    form.page = page;
                    *error = Some(why);
                }
            }
        }
    }

    /// The window editing the snippets of every session; Save writes the profile file.
    fn snippet_window(&mut self, ctx: &egui::Context) {
        let Some((rows, error)) = &mut self.snippet_window else { return };
        let (mut save, mut cancel) = (false, false);
        let window = egui::Window::new("Snippets for every session").collapsible(false);
        window.show(ctx, |ui| {
            snippet_edit::show(ui, rows);
            if let Some(error) = error {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
            }
            ui.horizontal(|ui| {
                save = ui.add(style::primary_button("Save")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if cancel {
            self.snippet_window = None;
        } else if save {
            match snippet_edit::snippets(rows) {
                Ok(snippets) => {
                    self.snippets = snippets;
                    self.snippet_window = None;
                    self.save_profiles();
                }
                Err(e) => *error = Some(e),
            }
        }
    }

    /// The window editing the highlight and notify rules; Save writes the
    /// profile file and hands the rules to every pane.
    fn highlight_window(&mut self, ctx: &egui::Context) {
        let Some((rows, error)) = &mut self.highlight_window else { return };
        let (mut save, mut cancel) = (false, false);
        let window = egui::Window::new("Highlight and notify rules").collapsible(false);
        window.show(ctx, |ui| {
            highlight_edit::show(ui, rows);
            if let Some(error) = error {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
            }
            ui.horizontal(|ui| {
                save = ui.add(style::primary_button("Save")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if cancel {
            self.highlight_window = None;
        } else if save {
            match highlight_edit::rules(rows) {
                Ok(rules) => {
                    self.highlights = rules;
                    self.highlights_version += 1;
                    self.highlight_window = None;
                    self.save_profiles();
                }
                Err(e) => *error = Some(e),
            }
        }
    }

    /// Make the terminal text `steps` points bigger (smaller when negative),
    /// within the sizes Settings allows.
    fn zoom_by(&mut self, steps: i32) {
        self.zoom = zoomed(self.points, self.zoom, steps);
    }

    /// The window editing the theme and font. Save checks a new font file,
    /// installs the fonts again if it changed, and writes the profile file;
    /// the theme and size take effect from the next frame.
    fn appearance_window(&mut self, ctx: &egui::Context) {
        let Some((form, error)) = &mut self.appearance_window else { return };
        let (mut save, mut cancel) = (false, false);
        let title = format!("{}  Wharfterm settings", icon::GEAR_SIX);
        let window = egui::Window::new(title).collapsible(false).resizable(false);
        let window = window.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
        let mut browse = false;
        // Every page is as tall, so the window keeps its size between them;
        // a taller page scrolls, so that Save and Cancel stay in sight.
        let height = (ctx.content_rect().height() - 160.0).clamp(200.0, 480.0);
        // Esc then cancels the keys being recorded, not the window.
        let recording = form.recording.is_some();
        window.show(ctx, |ui| {
            browse = appearance_edit::show(ui, form, &self.theme, height);
            if let Some(error) = error {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
            }
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                save = ui.add(style::primary_button("Save")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            cancel |= !recording && ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if browse {
            let title = "Choose a font file (.ttf, .otf)";
            self.picker.pick(&self.runtime, ctx, Field::Font, title, None);
        }
        if std::mem::take(&mut form.import_scheme) {
            let title = "Choose a colour scheme (iTerm2 .itermcolors or Windows Terminal .json)";
            self.picker.pick(&self.runtime, ctx, Field::Scheme, title, None);
        }
        for read in self.scheme_read.1.try_iter() {
            match read {
                Ok(schemes) => appearance_edit::add_schemes(form, schemes),
                Err(why) => *error = Some(why),
            }
        }
        if cancel {
            self.appearance_window = None;
        } else if save {
            let checked =
                appearance_edit::appearance(form).and_then(|appearance| match &appearance.font {
                    Some(path) => fonts::load_file(path).map(|_| appearance),
                    None => Ok(appearance),
                });
            let checked = checked
                .and_then(|appearance| Ok((appearance, form.lock.checked(&self.guard.settings)?)));
            match checked {
                Ok((appearance, lock)) => {
                    self.guard.settings = lock;
                    if appearance.font != self.appearance.font {
                        let (has_bold, _) = install_fonts(ctx, appearance.font.as_deref());
                        self.has_bold = has_bold;
                    }
                    self.appearance = appearance;
                    let check = form.updates;
                    if check && !self.updates.check {
                        let sender = self.update_found.0.clone();
                        update_check::start(&self.runtime, ctx, sender, true);
                    }
                    self.updates.check = check;
                    if form.keys != self.keys {
                        // Entries with problems were reported at start;
                        // the page writes only entries that read.
                        (self.keymap, _) = Keymap::new(!ALT_IS_META, &form.keys);
                        self.keys = form.keys.clone();
                    }
                    // Passwords deleted in the form leave the keychain (off
                    // the UI thread: it may block).
                    let deleted = std::mem::take(&mut form.miftah_deleted);
                    if !deleted.is_empty() {
                        std::thread::spawn(move || {
                            let store = KeychainStore::new();
                            let kind = wharfterm_core::secrets::SecretKind::Password;
                            for name in deleted {
                                let key = format!("{}{name}", wharfterm_core::miftah::KEY_PREFIX);
                                let _ = store.delete(&key, kind);
                            }
                        });
                    }
                    self.appearance_window = None;
                    self.save_profiles();
                }
                Err(e) => *error = Some(e),
            }
        }
    }

    /// The form to import another program's sessions, in a window of its
    /// own; the file is read off the UI thread (`take_imported`).
    fn import_window(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.import else { return };
        let (mut start, mut cancel) = (false, false);
        let mut browse_import = false;
        let window = egui::Window::new("Import sessions").collapsible(false).resizable(false);
        window.show(ctx, |ui| {
            egui::Grid::new("import-form").num_columns(2).show(ui, |ui| {
                ui.label("From");
                let before = form.source;
                egui::ComboBox::from_id_salt("import-source")
                    .selected_text(form.source.label())
                    .show_ui(ui, |ui| {
                        for source in Source::ALL {
                            ui.selectable_value(&mut form.source, source, source.label());
                        }
                    });
                if form.source != before {
                    form.file = default_import_file(form.source);
                }
                ui.end_row();
                ui.label("File");
                let hint = match form.source {
                    Source::Putty => "empty: from the registry (Windows)",
                    _ => "",
                };
                ui.horizontal(|ui| {
                    let field = egui::TextEdit::singleline(&mut form.file).hint_text(hint);
                    ui.add(field.desired_width(320.0));
                    let browse = format!("{}  Browse", icon::FOLDER_OPEN);
                    browse_import = ui.button(browse).clicked();
                });
                ui.end_row();
            });
            if form.reading {
                ui.label("Reading...");
            }
            if let Some(error) = &form.error {
                ui.colored_label(ui.visuals().error_fg_color, error.as_str());
            }
            ui.horizontal(|ui| {
                start = ui.add_enabled(!form.reading, egui::Button::new("Import")).clicked();
                cancel = ui.button("Cancel").clicked();
            });
            cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if browse_import {
            let title = "Choose the file to import";
            self.picker.pick(&self.runtime, ctx, Field::Import, title, std::env::home_dir());
        }
        if cancel {
            self.import = None;
            return;
        }
        if !start {
            return;
        }
        if self.profiles_error.is_some() {
            form.error = Some("The profile file could not be read, so it is not written".into());
            return;
        }
        form.reading = true;
        form.error = None;
        // No file: where the program keeps them (PuTTY: the Windows registry).
        let file = Some(form.file.trim()).filter(|file| !file.is_empty());
        let (source, file) = (form.source, file.map(std::path::PathBuf::from));
        let sender = self.imported.0.clone();
        let ctx = ctx.clone();
        self.runtime.spawn_blocking(move || {
            let home = std::env::home_dir();
            // The window may be gone; then nobody needs the profiles.
            _ = sender.send(import::read(source, file.as_deref(), home.as_deref()));
            ctx.request_repaint();
        });
    }

    /// Add the profiles read for the import form, and save them. A result
    /// that comes after the form was closed is dropped.
    fn take_imported(&mut self) {
        while let Ok(result) = self.imported.1.try_recv() {
            let Some(form) = &mut self.import else { continue };
            form.reading = false;
            match result {
                Err(e) => form.error = Some(e),
                Ok(found) => {
                    let total = found.len();
                    let added = import::merge(&mut self.profiles, found);
                    self.notice = Some(import_notice(form.source, added, total));
                    self.import = None;
                    if added > 0 {
                        self.save_profiles();
                    }
                }
            }
        }
    }
}

/// `text` cut to `max` characters, with "..." when cut.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max.saturating_sub(3)).collect();
    format!("{kept}...")
}

/// What a tab shortcut asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabAction {
    New,
    Close,
    Next,
    Previous,
    MoveLeft,
    MoveRight,
    /// Open a tab made like tab `0`, right after it.
    Duplicate(usize),
    /// Connect the remote panes of tab `0` again, in place.
    Reconnect(usize),
    /// Split the focused pane, the new one made like it.
    Split(Axis),
    /// Focus the pane beside the focused one.
    Focus(Direction),
    /// Move the divider next to the focused pane.
    Resize(Direction),
    /// Show or hide the session tree.
    Sidebar,
    /// Start logging the focused pane of tab `0` in this format, or stop
    /// (`None`).
    Log(usize, Option<LogFormat>),
    /// Open the SFTP panel for the SSH session of tab `0`'s focused pane.
    Sftp(usize),
    /// Open the file transfer form for this tab.
    Transfer(usize, transfer_form::Kind),
}

/// How far one resize shortcut moves a divider, as a share of the split.
const RESIZE_STEP: f32 = 0.05;

/// What a pane waiting to reconnect tells the user.
const RECONNECT_HINT: &str = "Press Enter to reconnect, or close the pane.";

/// Width of the command palette's field and rows, in points.
const PALETTE_WIDTH: f32 = 360.0;
/// Height of the palette's list before it scrolls, in points.
const PALETTE_HEIGHT: f32 = 320.0;

/// The tab or pane shortcut `event` is, if any: Ctrl+Shift+T (Cmd+T on
/// macOS) opens a tab, Ctrl+Shift+W (Cmd+W) closes the focused pane (and
/// its tab with the last one), Ctrl+Shift+E (Cmd+E) splits it side by side
/// and Ctrl+Shift+O (Cmd+O) one above the other, Ctrl+Shift+B (Cmd+B)
/// shows or hides the session tree; Ctrl+PageDown and
/// Ctrl+PageUp switch to the next and previous tab, with Shift they move
/// the active tab right and left; Alt+arrows move the focus between panes,
/// Alt+Shift+arrows move the divider.
fn tab_action(event: &egui::Event) -> Option<TabAction> {
    if is_shortcut(event, egui::Key::T) {
        return Some(TabAction::New);
    }
    if is_shortcut(event, egui::Key::W) {
        return Some(TabAction::Close);
    }
    if is_shortcut(event, egui::Key::E) {
        return Some(TabAction::Split(Axis::Horizontal));
    }
    if is_shortcut(event, egui::Key::O) {
        return Some(TabAction::Split(Axis::Vertical));
    }
    if is_shortcut(event, egui::Key::B) {
        return Some(TabAction::Sidebar);
    }
    let (key, modifiers) = match event {
        egui::Event::Key { key, pressed: true, modifiers, .. } => (*key, *modifiers),
        _ => return None,
    };
    if modifiers.alt && !modifiers.ctrl && !modifiers.command {
        let direction = match key {
            egui::Key::ArrowLeft => Direction::Left,
            egui::Key::ArrowRight => Direction::Right,
            egui::Key::ArrowUp => Direction::Up,
            egui::Key::ArrowDown => Direction::Down,
            _ => return None,
        };
        let action = if modifiers.shift { TabAction::Resize } else { TabAction::Focus };
        return Some(action(direction));
    }
    if !modifiers.ctrl || modifiers.alt {
        return None;
    }
    match (key, modifiers.shift) {
        (egui::Key::PageDown, false) => Some(TabAction::Next),
        (egui::Key::PageUp, false) => Some(TabAction::Previous),
        (egui::Key::PageDown, true) => Some(TabAction::MoveRight),
        (egui::Key::PageUp, true) => Some(TabAction::MoveLeft),
        _ => None,
    }
}

/// Whether `event` presses `wanted` with Ctrl+Shift (Cmd on macOS), the
/// window's own shortcuts that the shell never sees.
fn is_shortcut(event: &egui::Event, wanted: egui::Key) -> bool {
    match event {
        egui::Event::Key { key, pressed: true, modifiers, .. } => {
            *key == wanted && modifiers.command && (modifiers.shift || !ALT_IS_META)
        }
        _ => false,
    }
}

fn mouse_mods(m: egui::Modifiers) -> mouse::Mods {
    mouse::Mods { shift: m.shift, alt: m.alt, ctrl: m.ctrl }
}

fn color([r, g, b]: Rgb) -> egui::Color32 {
    egui::Color32::from_rgb(r, g, b)
}

/// Draw one run of cells: its background (unless it is the window's) and
/// its text. Bold uses the bold face when the system has one, besides the
/// brighter color `render` picks.
fn draw_run(painter: &egui::Painter, rect: egui::Rect, mut run: Run, faces: &Faces, theme: &Theme) {
    let style = run.style;
    if style.bg != theme.background {
        painter.rect_filled(rect, 0.0, color(style.bg));
    }
    // A wide character the colour emoji font has: its picture, centred.
    let mut chars = run.text.chars();
    if run.width == 2
        && let (Some(c), None) = (chars.next(), chars.next())
        && let Some(texture) = emoji::texture(painter.ctx(), c)
    {
        let size = texture.size_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let shown = egui::Rect::from_center_size(rect.center(), size * scale);
        let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(texture.id(), shown, whole, egui::Color32::WHITE);
        return;
    }
    // Box drawing and blocks as shapes; each such character is one column.
    let cols = run.text.chars().count();
    if usize::from(run.width) == cols && cols > 0 {
        let cell = egui::vec2(rect.width() / cols as f32, rect.height());
        let mut drawn = false;
        for (i, c) in run.text.chars().enumerate() {
            let Some(shapes) = boxdraw::shapes(c, cell.x, cell.y) else { continue };
            let origin = rect.min + egui::vec2(cell.x * i as f32, 0.0);
            let [red, green, blue] = style.fg;
            for shape in shapes {
                match shape {
                    boxdraw::Shape::Rect([l, t, r, b], alpha) => {
                        let fill = egui::Color32::from_rgba_unmultiplied(red, green, blue, alpha);
                        let min = origin + egui::vec2(l, t);
                        painter.rect_filled(
                            egui::Rect::from_min_max(min, origin + egui::vec2(r, b)),
                            0.0,
                            fill,
                        );
                    }
                    boxdraw::Shape::Path(points, width) => {
                        let points = points.iter().map(|&[x, y]| origin + egui::vec2(x, y));
                        let stroke = egui::Stroke::new(width, color(style.fg));
                        painter.add(egui::Shape::line(points.collect(), stroke));
                    }
                    boxdraw::Shape::Fill(points) => {
                        let points = points.iter().map(|&[x, y]| origin + egui::vec2(x, y));
                        let fill = color(style.fg);
                        let shape =
                            egui::Shape::convex_polygon(points.collect(), fill, egui::Stroke::NONE);
                        painter.add(shape);
                    }
                }
            }
            drawn = true;
        }
        if drawn {
            let text = run
                .text
                .chars()
                .map(|c| if boxdraw::shapes(c, 1.0, 1.0).is_some() { ' ' } else { c });
            run.text = text.collect();
        }
    }
    if run.text.trim().is_empty() && !style.underline {
        return;
    }
    let fg = color(style.fg);
    let (font_id, extra_letter_spacing) = match &faces.bold {
        Some((bold, spacing)) if style.bold => (bold.clone(), *spacing),
        _ => (faces.regular.clone(), 0.0),
    };
    let format = egui::TextFormat {
        font_id,
        extra_letter_spacing,
        color: fg,
        italics: style.italic,
        underline: if style.underline {
            egui::Stroke::new(1.0_f32, fg)
        } else {
            egui::Stroke::NONE
        },
        ..egui::TextFormat::default()
    };
    let galley = painter.layout_job(egui::text::LayoutJob::single_section(run.text, format));
    painter.galley(rect.min, galley, fg);
}

/// How many cells of size `cell` fit in `area`; at least one of each.
fn grid_size(area: egui::Vec2, cell: egui::Vec2) -> (u16, u16) {
    (fit(area.x, cell.x), fit(area.y, cell.y))
}

fn fit(space: f32, step: f32) -> u16 {
    if step > 0.0 { (space / step).floor().clamp(1.0, f32::from(u16::MAX)) as u16 } else { 1 }
}

/// On macOS Option composes characters; elsewhere Alt is the Meta key.
const ALT_IS_META: bool = !cfg!(target_os = "macos");

/// What typed text sends: with Alt as Meta, prefixed with ESC.
fn encode_text(text: &str, mods: egui::Modifiers) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 1);
    if ALT_IS_META && mods.alt && !mods.ctrl {
        out.push(0x1b);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

const FUNCTION_KEYS: [egui::Key; 12] = {
    use egui::Key::*;
    [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12]
};

/// Bytes for a key press, for keys whose text does not arrive as text:
/// editing and cursor keys, function keys and Ctrl combinations. `None` for
/// keys that send nothing or arrive as `Event::Text`.
fn encode_key(key: egui::Key, mods: egui::Modifiers, application_cursor: bool) -> Option<Vec<u8>> {
    use egui::Key;
    let bits = (u8::from(mods.shift) * keys::SHIFT)
        | (u8::from(mods.alt) * keys::ALT)
        | (u8::from(mods.ctrl) * keys::CTRL);
    let cursor = |letter| Some(keys::cursor(letter, bits, application_cursor));
    let bytes: &[u8] = match key {
        Key::ArrowUp => return cursor(b'A'),
        Key::ArrowDown => return cursor(b'B'),
        Key::ArrowRight => return cursor(b'C'),
        Key::ArrowLeft => return cursor(b'D'),
        Key::Home => return cursor(b'H'),
        Key::End => return cursor(b'F'),
        Key::Insert => return Some(keys::tilde(2, bits)),
        Key::Delete => return Some(keys::tilde(3, bits)),
        Key::PageUp => return Some(keys::tilde(5, bits)),
        Key::PageDown => return Some(keys::tilde(6, bits)),
        Key::Tab if mods.shift => return Some(b"\x1b[Z".to_vec()),
        Key::Enter => b"\r",
        Key::Tab => b"\t",
        Key::Backspace => b"\x7f",
        Key::Escape => b"\x1b",
        Key::Space if mods.ctrl => b"\0",
        _ => {
            if let Some(n) = FUNCTION_KEYS.iter().position(|&k| k == key) {
                return keys::function_key(n as u8 + 1, bits);
            }
            // Ctrl+Alt is AltGr on Windows: that arrives as text.
            if !mods.ctrl || mods.alt {
                return None;
            }
            let mut chars = key.symbol_or_name().chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => keys::control_code(c).map(|code| vec![code]),
                _ => None,
            };
        }
    };
    let mut out = bytes.to_vec();
    if ALT_IS_META && mods.alt && !mods.ctrl {
        out.insert(0, 0x1b);
    }
    Some(out)
}

/// What a paste sends: line ends as Enter, and in bracketed-paste mode the
/// text between the brackets, with any end bracket inside it removed so the
/// pasted text cannot end the paste early and run as typed commands.
fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed {
        return text.into_bytes();
    }
    format!("\x1b[200~{}\x1b[201~", text.replace("\x1b[201~", "")).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_icon_is_readable() {
        let icon = super::app_icon();
        assert_eq!((icon.width, icon.height), (128, 128));
    }

    #[test]
    fn grid_size_counts_whole_cells_and_never_zero() {
        assert_eq!(grid_size(egui::vec2(805.0, 490.0), egui::vec2(10.0, 20.0)), (80, 24));
        assert_eq!(grid_size(egui::vec2(3.0, 0.0), egui::vec2(10.0, 20.0)), (1, 1));
        assert_eq!(grid_size(egui::vec2(100.0, 100.0), egui::vec2(0.0, -1.0)), (1, 1));
        assert_eq!(grid_size(egui::vec2(1e9, 1e9), egui::vec2(1.0, 1.0)), (u16::MAX, u16::MAX));
    }

    /// A server that stays away: the tries by itself end after ten minutes,
    /// and the pane stays, waiting for Enter.
    #[test]
    fn reconnecting_gives_up_after_ten_minutes() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (ctx, shell) = (egui::Context::default(), Appearance::default().shell_options());
        let mut term = Term::spawn(runtime.handle(), &ctx, shell, START_SIZE).unwrap();
        let target = Target::Tcp { host: "192.0.2.1".into(), port: 7, proxy: None };
        term.origin = Origin::Quick { text: "tcp 192.0.2.1:7".into(), target };

        let lost = 5000.0;
        term.wait("Connection lost", 0, lost, lost, true);
        let mut tries = 0;
        while let Some(at) = term.dropped.unwrap().retry_at {
            assert!(at <= lost + 600.0, "a try {} s after the loss", at - lost);
            tries += 1;
            term.wait("Cannot reconnect", tries, lost, at, true);
        }
        assert!((20..=30).contains(&tries), "{tries}");
        let text = term.pane.with_screen(|screen| screen.text()).replace('\n', "");
        assert!(text.contains("Gave up after 10 minutes. Press Enter to reconnect"), "{text}");

        // One try that hangs past the ten minutes is the last one as well.
        term.wait("Cannot reconnect", 1, lost, lost + 700.0, true);
        assert_eq!(term.dropped.unwrap().retry_at, None);
        // Enter counts from there again.
        term.wait("Cannot reconnect", 1, lost + 900.0, lost + 901.0, true);
        assert_eq!(term.dropped.unwrap().retry_at, Some(lost + 903.0));
    }

    #[test]
    fn import_form_and_notice() {
        assert_eq!(ImportForm::new(Source::Putty).file, "");
        assert_eq!(import_notice(Source::Putty, 3, 3), "Imported 3 sessions");
        assert_eq!(
            import_notice(Source::Putty, 1, 3),
            "Imported 1 sessions, 2 skipped (name taken)"
        );
        let none = import_notice(Source::MobaXterm, 0, 0);
        assert_eq!(none, "No sessions found in the MobaXterm sessions (.mxtsessions)");
    }

    fn press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn tab_shortcuts() {
        let command_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let ctrl = egui::Modifiers::CTRL;
        assert_eq!(tab_action(&press(egui::Key::T, command_shift)), Some(TabAction::New));
        assert_eq!(tab_action(&press(egui::Key::W, command_shift)), Some(TabAction::Close));
        assert_eq!(tab_action(&press(egui::Key::PageDown, ctrl)), Some(TabAction::Next));
        assert_eq!(tab_action(&press(egui::Key::PageUp, ctrl)), Some(TabAction::Previous));
        let ctrl_shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        assert_eq!(tab_action(&press(egui::Key::PageUp, ctrl_shift)), Some(TabAction::MoveLeft));
        assert_eq!(tab_action(&press(egui::Key::PageDown, ctrl_shift)), Some(TabAction::MoveRight));
        // Plain keys, Ctrl+Alt+PageUp and releases go to the shell.
        assert_eq!(tab_action(&press(egui::Key::T, egui::Modifiers::NONE)), None);
        let ctrl_alt = egui::Modifiers::CTRL | egui::Modifiers::ALT;
        assert_eq!(tab_action(&press(egui::Key::PageUp, ctrl_alt)), None);
        let release = egui::Event::Key {
            key: egui::Key::T,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: command_shift,
        };
        assert_eq!(tab_action(&release), None);
        assert!(is_shortcut(&press(egui::Key::F, command_shift), egui::Key::F));
    }

    #[test]
    fn pane_shortcuts() {
        let command_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let split = |key| tab_action(&press(key, command_shift));
        assert_eq!(split(egui::Key::E), Some(TabAction::Split(Axis::Horizontal)));
        assert_eq!(split(egui::Key::O), Some(TabAction::Split(Axis::Vertical)));
        assert_eq!(split(egui::Key::B), Some(TabAction::Sidebar));
        let alt = egui::Modifiers::ALT;
        let alt_shift = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        let left = tab_action(&press(egui::Key::ArrowLeft, alt));
        assert_eq!(left, Some(TabAction::Focus(Direction::Left)));
        let down = tab_action(&press(egui::Key::ArrowDown, alt_shift));
        assert_eq!(down, Some(TabAction::Resize(Direction::Down)));
        // Alt with other keys, and Ctrl+Alt+arrows, stay with the shell.
        assert_eq!(tab_action(&press(egui::Key::B, alt)), None);
        let ctrl_alt = egui::Modifiers::CTRL | egui::Modifiers::ALT;
        assert_eq!(tab_action(&press(egui::Key::ArrowUp, ctrl_alt)), None);
    }

    #[test]
    fn only_failed_connections_wait_to_reconnect() {
        let target = Target::Tcp { host: "192.0.2.1".into(), port: 7, proxy: None };
        let profile = Origin::Profile { name: "r".into(), target, reconnect: false, log: None };
        let lost = CloseReason::Error("the connection was lost".into());
        assert!(may_reconnect(&profile, &lost));
        assert!(!may_reconnect(&profile, &CloseReason::Normal));
        assert!(!may_reconnect(&profile, &CloseReason::Exit(0)));
        assert!(!may_reconnect(&Origin::LocalShell, &lost));
    }

    #[test]
    fn only_ssh_tabs_browse_files() {
        let mut ssh = Target::ssh("h", 22, Some("me".into()));
        let proxy: Option<wharfterm_core::proxy::Proxy> = Some("http://gw:3128".parse().unwrap());
        if let Target::Ssh { jump: j, proxy: p, post_quantum_only: only, .. } = &mut ssh {
            (*j, *p, *only) = (Some("b".to_owned()), proxy.clone(), true);
        }
        let profile =
            Origin::Profile { name: "db".into(), target: ssh.clone(), reconnect: false, log: None };
        let target = ssh::profile_target("h", 22, Some("me"));
        let route = ssh::Route {
            jump: Some("b".into()),
            proxy,
            x11: false,
            key: None,
            default_keys: false,
            post_quantum_only: true,
            mosh: false,
        };
        let expected = SftpSource { target, route, profile: Some("db".into()) };
        let quick = Origin::Quick { text: "ssh me@h".into(), target: ssh };
        assert_eq!(sftp_source(&quick), Some(SftpSource { profile: None, ..expected.clone() }));
        assert_eq!(sftp_source(&profile), Some(expected));
        let tcp = Origin::Quick {
            text: "tcp h:7".into(),
            target: Target::Tcp { host: "h".into(), port: 7, proxy: None },
        };
        assert_eq!(sftp_source(&tcp), None);
        assert_eq!(sftp_source(&Origin::LocalShell), None);
    }

    #[test]
    fn x11_follows_the_profile_it_was_opened_from() {
        let target = Target::ssh("h", 22, None);
        let mut on = Profile::new("on", "", target.clone());
        on.x11 = true;
        let profiles = [on, Profile::new("off", "", target.clone())];
        let from = |name: &str| Origin::Profile {
            name: name.into(),
            target: target.clone(),
            reconnect: false,
            log: None,
        };
        assert!(x11_for(&profiles, &from("on")));
        assert!(!x11_for(&profiles, &from("off")));
        assert!(!x11_for(
            &profiles,
            &Origin::Quick { text: "ssh h".into(), target: target.clone() }
        ));
        assert!(!x11_for(&profiles, &Origin::LocalShell));
    }

    #[test]
    fn only_serial_and_telnet_tabs_send_a_break() {
        let quick = |target| Origin::Quick { text: String::new(), target };
        let serial = Target::Serial { device: "COM3".into(), baud: 9600 };
        let profile =
            Origin::Profile { name: "s".into(), target: serial, reconnect: false, log: None };
        assert!(sends_break(&profile));
        assert!(sends_break(&quick(Target::Telnet { host: "h".into(), port: 23, proxy: None })));
        assert!(!sends_break(&quick(Target::Tcp { host: "h".into(), port: 7, proxy: None })));
        assert!(!sends_break(&quick(Target::ssh("h", 22, None))));
        assert!(!sends_break(&Origin::LocalShell));
    }

    #[test]
    fn tabs_take_the_colour_of_their_profile() {
        let target = Target::Shell { program: None };
        let mut red = Profile::new("red", "", target.clone());
        red.color = Some("#d9534f".into());
        let mut bad = Profile::new("bad", "", target.clone());
        bad.color = Some("not a colour".into());
        let plain = Profile::new("plain", "", target.clone());
        let profiles = [red, bad, plain];
        let from = |name: &str| Origin::Profile {
            name: name.into(),
            target: target.clone(),
            reconnect: false,
            log: None,
        };
        assert_eq!(color_for(&profiles, &from("red")), Some([0xd9, 0x53, 0x4f]));
        assert_eq!(color_for(&profiles, &from("bad")), None);
        assert_eq!(color_for(&profiles, &from("plain")), None);
        assert_eq!(color_for(&profiles, &from("gone")), None);
        assert_eq!(color_for(&profiles, &Origin::LocalShell), None);
    }

    #[test]
    fn automatic_reconnects_wait_longer_each_time_up_to_30_s() {
        let waits: Vec<f64> = (0..8).map(reconnect_delay).collect();
        assert_eq!(waits, [1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0, 30.0]);
        assert_eq!(reconnect_delay(u32::MAX), 30.0);
        let target = Target::Shell { program: None };
        let origin = |reconnect| Origin::Profile {
            name: "p".into(),
            target: target.clone(),
            reconnect,
            log: None,
        };
        assert!(reconnects_by_itself(&origin(true)));
        assert!(!reconnects_by_itself(&origin(false)));
        let quick = Origin::Quick { text: "shell".into(), target: target.clone() };
        assert!(reconnects_by_itself(&quick));
        assert!(!reconnects_by_itself(&Origin::LocalShell));
    }

    #[test]
    fn logs_are_named_after_the_profile_or_what_was_typed() {
        let target = Target::Shell { program: None };
        let log = Some(LogFormat::Text);
        let profile =
            Origin::Profile { name: "db".into(), target: target.clone(), reconnect: false, log };
        assert_eq!(log_name(&profile), "db");
        assert_eq!(log_name(&Origin::Quick { text: "ssh me@h".into(), target }), "ssh me@h");
        assert_eq!(log_name(&Origin::LocalShell), "shell");
    }

    #[test]
    fn long_tab_labels_are_shortened() {
        assert_eq!(shorten("bash", 6), "bash");
        assert_eq!(shorten("abcdef", 6), "abcdef");
        assert_eq!(shorten("abcdefg", 6), "abc...");
        assert_eq!(shorten("äöüäöüä", 5), "äö...");
    }

    #[test]
    fn search_bar_finds_reports_and_recompiles() {
        let mut screen = Terminal::new(20, 3, 100);
        screen.feed(b"foo 1\r\nbar\r\nfoo 2");
        let mut bar = SearchBar { text: "foo".to_owned(), ..SearchBar::default() };
        bar.run(&mut screen, true);
        assert_eq!((screen.selection_text().as_deref(), &bar.status), (Some("foo"), &None));
        assert_eq!(screen.selection().unwrap().start_row, 2);
        // Marks for the scrollbar: the first and last of three lines.
        assert_eq!(bar.marks, vec![0.5 / 3.0, 2.5 / 3.0]);
        bar.text = "fo+ 1".to_owned();
        bar.regex = true;
        bar.run(&mut screen, true);
        assert_eq!(screen.selection_text().as_deref(), Some("foo 1"));
        bar.text = "zzz".to_owned();
        bar.run(&mut screen, true);
        assert_eq!(bar.status.as_deref(), Some("no match"));
        assert!(bar.marks.is_empty());
        bar.text = "(".to_owned();
        bar.run(&mut screen, true);
        assert!(bar.status.is_some() && bar.compiled.is_none());
        bar.text.clear();
        bar.run(&mut screen, true);
        assert_eq!(bar.status, None);
    }

    #[test]
    fn clicks_count_up_to_three_on_one_cell() {
        assert_eq!(click_count(None, 5.0, (1, 1)), 1);
        assert_eq!(click_count(Some((5.0, (1, 1), 1)), 5.2, (1, 1)), 2);
        assert_eq!(click_count(Some((5.2, (1, 1), 2)), 5.4, (1, 1)), 3);
        assert_eq!(click_count(Some((5.4, (1, 1), 3)), 5.5, (1, 1)), 1);
        assert_eq!(click_count(Some((5.0, (1, 1), 1)), 6.0, (1, 1)), 1);
        assert_eq!(click_count(Some((5.0, (1, 1), 1)), 5.1, (2, 1)), 1);
    }

    #[test]
    fn right_half_of_a_cell() {
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(100.0, 20.0));
        let grid = Grid { area, cell: egui::vec2(10.0, 20.0), cols: 10, rows: 1 };
        assert!(!grid.right_half(egui::pos2(24.0, 5.0)));
        assert!(grid.right_half(egui::pos2(26.0, 5.0)));
    }

    #[test]
    fn pointer_positions_map_to_cells_inside_the_grid() {
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(100.0, 60.0));
        let grid = Grid { area, cell: egui::vec2(10.0, 20.0), cols: 10, rows: 3 };
        assert_eq!(grid.cell_at(egui::pos2(10.0, 20.0)), (0, 0));
        assert_eq!(grid.cell_at(egui::pos2(39.9, 41.0)), (2, 1));
        assert_eq!(grid.cell_at(egui::pos2(500.0, 500.0)), (9, 2));
        assert_eq!(grid.cell_at(egui::pos2(-5.0, 0.0)), (0, 0));
        let empty = Grid { area, cell: egui::vec2(0.0, 0.0), cols: 0, rows: 0 };
        assert_eq!(empty.cell_at(egui::pos2(50.0, 50.0)), (0, 0));
    }

    #[test]
    fn appearance_picks_colors_follows_the_system_and_sizes_the_font() {
        use wharfterm_core::appearance::ThemeChoice;
        let ctx = egui::Context::default();
        let mut theme = Theme::default();
        let mut frame = |system, choice| {
            let appearance = Appearance { theme: choice, ..Appearance::default() };
            let input = egui::RawInput { system_theme: system, ..Default::default() };
            let _ = ctx.run(input, |ctx| apply_appearance(ctx, &appearance, &mut theme));
            (theme.clone(), ctx.theme())
        };
        let light = (Theme::wharfterm_light(), egui::Theme::Light);
        let dark = (Theme::wharfterm_dark(), egui::Theme::Dark);
        assert_eq!(frame(Some(egui::Theme::Light), ThemeChoice::System), light);
        // The system switched.
        assert_eq!(frame(Some(egui::Theme::Dark), ThemeChoice::System), dark);
        assert_eq!(frame(None, ThemeChoice::System), dark);
        assert_eq!(frame(Some(egui::Theme::Dark), ThemeChoice::Light), light);
        assert_eq!(frame(Some(egui::Theme::Light), ThemeChoice::Dark), dark);

        let style = egui::Style::default();
        let plain = terminal_font(&style, &Appearance::default(), 0.0);
        assert_eq!(plain, egui::TextStyle::Monospace.resolve(&style));
        let big = Appearance { font_size: Some(20), ..Appearance::default() };
        assert_eq!(terminal_font(&style, &big, 0.0), egui::FontId::monospace(20.0));
        // Zoom adds to the size, within the sizes Settings allows.
        assert_eq!(terminal_font(&style, &big, 3.0), egui::FontId::monospace(23.0));
        assert_eq!(terminal_font(&style, &big, -40.0), egui::FontId::monospace(6.0));
        assert_eq!(terminal_font(&style, &big, 90.0), egui::FontId::monospace(72.0));
    }

    #[test]
    fn ctrl_wheel_and_pinches_are_zoom_steps() {
        let wheel = |unit, y: f32, modifiers| egui::Event::MouseWheel {
            unit,
            delta: egui::vec2(0.0, y),
            modifiers,
        };
        let (line, point) = (egui::MouseWheelUnit::Line, egui::MouseWheelUnit::Point);
        let ctrl = egui::Modifiers::COMMAND;
        let mut rest = 0.0;
        assert_eq!(zoom_steps(&[wheel(line, 2.0, ctrl)], &mut rest), 2);
        assert_eq!(zoom_steps(&[wheel(line, -1.0, ctrl)], &mut rest), -1);
        assert_eq!(zoom_steps(&[wheel(line, 3.0, egui::Modifiers::NONE)], &mut rest), 0);
        // A touchpad's small movements add up to a step.
        assert_eq!(zoom_steps(&[wheel(point, 30.0, ctrl)], &mut rest), 0);
        assert_eq!(zoom_steps(&[wheel(point, 30.0, ctrl)], &mut rest), 1);
        // A pinch: about a step per tenth bigger.
        rest = 0.0;
        assert_eq!(zoom_steps(&[egui::Event::Zoom(1.25)], &mut rest), 2);
        // The size stays in 6..=72 points.
        assert_eq!(zoomed(14.0, 0.0, 3), 3.0);
        assert_eq!(zoomed(17.0, 3.0, -20), -8.0);
        assert_eq!(zoomed(72.0, 58.0, 1), 58.0);
    }

    #[test]
    fn a_font_file_goes_in_front_of_the_monospace_faces() {
        let face = |tag: &[u8]| fonts::Loaded { bytes: tag.to_vec(), index: 0 };
        let monospace =
            |d: &egui::FontDefinitions| d.families[&egui::FontFamily::Monospace].clone();
        let plain = monospace(&egui::FontDefinitions::default());
        let both = font_definitions(Some(face(b"OTTO")), Some(face(b"ttcf")));
        assert_eq!(monospace(&both)[0], USER_FONT);
        assert_eq!(monospace(&both)[1..], plain[..]);
        let bold = &both.families[&egui::FontFamily::Name(BOLD_FONT.into())];
        assert_eq!(bold[..2], [BOLD_FONT.to_owned(), USER_FONT.to_owned()]);
        let none = font_definitions(None, None);
        assert_eq!(monospace(&none), plain);
        assert!(!none.font_data.contains_key(USER_FONT));

        let ctx = egui::Context::default();
        let missing = std::env::temp_dir().join("wharfterm-no-such-font.ttf");
        let (_, problem) = install_fonts(&ctx, Some(&missing));
        assert!(problem.unwrap().starts_with("Cannot read the font"));
    }

    /// Installs the system's bold face (where there is one) into a headless
    /// context and lays out bold text with it.
    #[test]
    fn bold_face_loads_and_lays_out() {
        let ctx = egui::Context::default();
        if !install_fonts(&ctx, None).0 {
            eprintln!("no bold monospace face on this system; nothing to check");
            return;
        }
        let mut widths = None;
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                let bold = egui::FontId::new(14.0, egui::FontFamily::Name(BOLD_FONT.into()));
                let regular = egui::FontId::monospace(14.0);
                let bold = ctx.fonts_mut(|f| f.glyph_width(&bold, 'M'));
                let regular = ctx.fonts_mut(|f| f.glyph_width(&regular, 'M'));
                widths = Some((bold, regular));
            });
        }
        let (bold, regular) = widths.unwrap();
        assert!(bold > 0.0 && regular > 0.0, "bold {bold}, regular {regular}");
        // Monospace faces differ by a few percent at most.
        assert!((bold - regular).abs() < regular * 0.2, "bold {bold}, regular {regular}");
    }

    const NONE: egui::Modifiers = egui::Modifiers::NONE;
    const CTRL: egui::Modifiers = egui::Modifiers::CTRL;
    const SHIFT: egui::Modifiers = egui::Modifiers::SHIFT;
    const ALT: egui::Modifiers = egui::Modifiers::ALT;

    fn key(key: egui::Key, mods: egui::Modifiers) -> Option<Vec<u8>> {
        encode_key(key, mods, false)
    }

    #[test]
    fn cursor_shapes_fill_their_part_of_the_cell() {
        use wharfterm_term::CursorShape;
        let cell = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(8.0, 20.0));
        assert_eq!(cursor_box(cell, CursorShape::Block), cell);
        let bar = cursor_box(cell, CursorShape::Bar);
        assert_eq!((bar.min, bar.width(), bar.height()), (cell.min, 2.0, 20.0));
        let line = cursor_box(cell, CursorShape::Underline);
        assert_eq!((line.max, line.width()), (cell.max, 8.0));
        assert!((line.height() - 2.4).abs() < 1e-4);
    }

    #[test]
    fn a_blinking_cursor_is_lit_right_after_typing() {
        assert_eq!(blink_phase(0.0), (true, 0.5));
        assert_eq!(blink_phase(0.2), (true, 0.3));
        assert_eq!(blink_phase(0.5), (false, 0.5));
        assert_eq!(blink_phase(1.25), (true, 0.25));
        assert_eq!(blink_phase(1.75), (false, 0.25));
    }

    #[test]
    fn cursor_cell_is_cut_from_its_run() {
        let style = render::Style {
            fg: [1, 1, 1],
            bg: [0, 0, 0],
            bold: false,
            italic: false,
            underline: false,
            marked: false,
        };
        let run = Run { col: 3, width: 5, text: "ls -l".into(), style };
        let cell = cursor_run(&run, 6).unwrap();
        assert_eq!((cell.col, cell.width, cell.text.as_str()), (6, 1, "-"));
        let wide = Run { col: 0, width: 2, text: "漢".into(), style };
        let cell = cursor_run(&wide, 0).unwrap();
        assert_eq!((cell.width, cell.text.as_str()), (2, "漢"));
    }

    #[test]
    fn editing_and_cursor_keys() {
        use egui::Key;
        assert_eq!(key(Key::Enter, NONE), Some(b"\r".to_vec()));
        assert_eq!(key(Key::Backspace, NONE), Some(b"\x7f".to_vec()));
        assert_eq!(key(Key::Tab, SHIFT), Some(b"\x1b[Z".to_vec()));
        assert_eq!(key(Key::ArrowUp, NONE), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode_key(Key::ArrowUp, NONE, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(encode_key(Key::ArrowLeft, CTRL, true), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(key(Key::Delete, SHIFT), Some(b"\x1b[3;2~".to_vec()));
        assert_eq!(key(Key::PageDown, NONE), Some(b"\x1b[6~".to_vec()));
        assert_eq!(key(Key::F1, NONE), Some(b"\x1bOP".to_vec()));
        assert_eq!(key(Key::F12, NONE), Some(b"\x1b[24~".to_vec()));
        assert_eq!(key(Key::F5, CTRL), Some(b"\x1b[15;5~".to_vec()));
    }

    #[test]
    fn control_combinations_and_text() {
        use egui::Key;
        assert_eq!(key(Key::A, CTRL), Some(vec![0x01]));
        assert_eq!(key(Key::OpenBracket, CTRL), Some(vec![0x1b]));
        assert_eq!(key(Key::Space, CTRL), Some(vec![0x00]));
        // Plain letters and AltGr (Ctrl+Alt) arrive as text.
        assert_eq!(key(Key::A, NONE), None);
        assert_eq!(key(Key::Q, CTRL | ALT), None);
        assert_eq!(encode_text("é", NONE), "é".as_bytes());
        if ALT_IS_META {
            assert_eq!(encode_text("x", ALT), b"\x1bx");
            assert_eq!(key(Key::Backspace, ALT), Some(b"\x1b\x7f".to_vec()));
        }
    }

    #[test]
    fn pastes_of_several_lines_are_shown_first() {
        assert!(!several_lines("ls -l"));
        assert!(!several_lines("ls -l\n"));
        assert!(!several_lines("ls -l\r\n"));
        assert!(several_lines("cd /tmp\nls"));
        assert!(several_lines("cd /tmp\r\nls\r\n"));
        assert!(several_lines("a\rb"));
    }

    #[test]
    fn pastes() {
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc");
        assert_eq!(encode_paste("ls\n", true), b"\x1b[200~ls\r\x1b[201~");
        // A pasted end bracket cannot end the paste early.
        assert_eq!(encode_paste("x\x1b[201~rm", true), b"\x1b[200~xrm\x1b[201~");
    }

    #[test]
    fn snippets_of_the_profile_come_before_global_ones() {
        let snippet = |name: &str| Snippet { name: name.into(), text: format!("{name}\n") };
        let target = Target::Tcp { host: "h".into(), port: 1, proxy: None };
        let mut web = Profile::new("web", "", target.clone());
        web.snippets = vec![snippet("logs")];
        let profiles = [Profile::new("db", "", target.clone()), web];
        let global = [snippet("disk")];
        let names = |origin: Option<&Origin>| -> Vec<String> {
            snippets_for(origin, &profiles, &global).into_iter().map(|s| s.name).collect()
        };
        let from = |name: &str| Origin::Profile {
            name: name.into(),
            target: target.clone(),
            reconnect: false,
            log: None,
        };
        assert_eq!(names(Some(&from("web"))), ["logs", "disk"]);
        assert_eq!(names(Some(&from("db"))), ["disk"]);
        // A profile deleted since the tab opened has no snippets of its own.
        assert_eq!(names(Some(&from("gone"))), ["disk"]);
        assert_eq!(names(Some(&Origin::LocalShell)), ["disk"]);
        assert_eq!(names(None), ["disk"]);
    }

    #[test]
    fn tabs_are_named_after_their_profile() {
        let target = Target::Serial { device: "COM3".into(), baud: 9600 };
        let name = "DB-CLONE".to_owned();
        let profile = Origin::Profile { name, target: target.clone(), reconnect: false, log: None };
        let quick = Origin::Quick { text: "ssh root@db".into(), target };
        let mut tab = tabs::Tab { item: (), name: None };
        let label = origin_label::<()>;
        // A server that sets no title leaves the profile's name, not "Shell".
        assert_eq!(label(&tab, Some(&profile), None), "DB-CLONE");
        assert_eq!(label(&tab, Some(&profile), Some("root@db: ~")), "DB-CLONE");
        assert_eq!(label(&tab, Some(&quick), None), "ssh root@db");
        assert_eq!(label(&tab, Some(&quick), Some("root@db: ~")), "root@db: ~");
        assert_eq!(label(&tab, Some(&Origin::LocalShell), None), "Shell");
        assert_eq!(label(&tab, Some(&Origin::LocalShell), Some("vim")), "vim");
        // The user's own name wins over everything.
        tab.name = Some("mine".into());
        assert_eq!(label(&tab, Some(&profile), Some("root@db: ~")), "mine");
    }

    #[test]
    fn broadcast_input_is_encoded_with_each_panes_modes() {
        let plain = Modes::default();
        let special = Modes { application_cursor: true, bracketed_paste: true, ..plain };
        let none = egui::Modifiers::NONE;
        let up = Typed::Key(egui::Key::ArrowUp, none);
        assert_eq!(up.encode(&plain).unwrap(), b"\x1b[A");
        assert_eq!(up.encode(&special).unwrap(), b"\x1bOA");
        let paste = Typed::Paste("ls\n".to_owned());
        assert_eq!(paste.encode(&plain).unwrap(), b"ls\r");
        assert_eq!(paste.encode(&special).unwrap(), b"\x1b[200~ls\r\x1b[201~");
        assert_eq!(Typed::Text("a".to_owned(), none).encode(&special).unwrap(), b"a");
        assert_eq!(Typed::Bytes(vec![3]).encode(&special).unwrap(), [3]);
    }
}

mod tmux_tabs;

#[cfg(test)]
mod screenshots;
