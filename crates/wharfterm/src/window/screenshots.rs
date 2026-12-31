//! Pictures of the window drawn offscreen, so the GUI can be looked at on a
//! machine without a display (a software Vulkan such as lavapipe is enough).
//!
//! Skipped unless `WHARFTERM_SCREENSHOTS` names a folder for the PNGs; run it with
//! `scripts/screenshots.sh`, which also points the profile file at the
//! sample sessions in `crates/wharfterm/screenshots/config`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui::{self, Key};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use wharfterm_core::Target;
use wharfterm_core::appearance::{Colors, CursorShape, ThemeChoice};
use wharfterm_core::colorize::Kind;

use crate::palette::{Command, Palette};
use crate::sftp_hosts::Hosts;
use crate::sftp_view::SftpView;
use crate::style::icon;
use crate::window::{App, Origin, Place, Term};

/// Window size of the pictures, in points.
const SIZE: [f32; 2] = [1280.0, 800.0];

/// Let the shell print its prompt and the app draw a few frames.
fn settle(harness: &mut Harness<'_, App>) {
    for _ in 0..5 {
        harness.run_steps(4);
        std::thread::sleep(Duration::from_millis(150));
    }
    harness.run_steps(4);
}

fn save(harness: &mut Harness<'_, App>, dir: &Path, name: &str) {
    let image = harness.render().expect("render the window");
    let path = dir.join(format!("{name}.png"));
    image.save(&path).expect("write the picture");
    eprintln!("wrote {}", path.display());
}

/// A tab is there from the moment its connection is asked for and says that
/// it connects; the session runs in it once that is there. A connection that
/// cannot be made takes the tab away again and says why, and closing the tab
/// meanwhile gives the connection up.
#[test]
#[ignore = "draws the window on a GPU; run it with --ignored"]
fn a_tab_opens_at_once_and_is_filled_when_connected() {
    use std::io::Write;
    use std::net::TcpListener;

    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    settle(&mut harness);
    let before = harness.state().tabs.len();
    let origin = |host: &str, port| {
        let target = Target::Tcp { host: host.into(), port, proxy: None };
        Origin::Quick { text: format!("tcp {host}:{port}"), target }
    };
    let focused = |app: &App| {
        let term = app.tabs.current().and_then(|tab| tab.item.focused()).expect("a pane");
        (term.opening, term.pane.with_screen(|screen| screen.text()))
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("the port").port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a connection");
        stream.write_all(b"hello from the server\r\n").expect("send");
        std::thread::sleep(Duration::from_secs(30));
    });
    harness.state_mut().open(&ctx, origin("127.0.0.1", port), Place::NewTab);
    let app = harness.state();
    assert_eq!(app.tabs.len(), before + 1, "the tab is there before the connection");
    let (opening, text) = focused(app);
    assert!(opening && text.contains("Connecting to tcp 127.0.0.1"), "{text}");
    settle(&mut harness);
    let app = harness.state();
    let (opening, text) = focused(app);
    assert_eq!((app.tabs.len(), opening, app.connecting), (before + 1, false, 0));
    assert!(text.contains("hello from the server") && !text.contains("Connecting"), "{text}");

    // Nothing listens on this port any more.
    let gone = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = gone.local_addr().expect("the port").port();
    drop(gone);
    harness.state_mut().open(&ctx, origin("127.0.0.1", port), Place::NewTab);
    assert_eq!(harness.state().tabs.len(), before + 2);
    settle(&mut harness);
    let app = harness.state();
    assert_eq!((app.tabs.len(), app.connecting), (before + 1, 0));
    let notice = app.notice.clone().unwrap_or_default();
    assert!(notice.starts_with("Cannot open tcp 127.0.0.1"), "{notice}");

    // An address nothing answers from: the connection would hang.
    harness.state_mut().open(&ctx, origin("192.0.2.1", 7), Place::NewTab);
    let app = harness.state_mut();
    assert_eq!((app.tabs.len(), app.connecting), (before + 2, 1));
    for tab in app.tabs.iter_mut() {
        drop(tab.item.close_where(|term: &Term| term.opening));
    }
    settle(&mut harness);
    let app = harness.state();
    assert_eq!((app.tabs.len(), app.connecting), (before + 1, 0), "given up with the tab");
}

/// The start page with servers watched, on readings made up here (no
/// network), in the dark and the light theme and in a narrow window.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn home_page_watching_screenshots() {
    use crate::machine::{Address, Port, Reading};
    use wharfterm_core::Profile;

    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).expect("create the picture folder");
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size([1440.0, 900.0])
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let app = harness.state_mut();
    let mut gate = Target::ssh("gate.example.com", 22, Some("alice@app-7".into()));
    app.profiles.push(Profile::new("app-7", "Production", gate.clone()));
    if let Target::Ssh { host, user, .. } = &mut gate {
        (*host, *user) = ("backup.example.com".into(), Some("root".into()));
    }
    app.profiles.push(Profile::new("backup", "Production", gate));
    let times: [&[f32]; 8] = [
        &[1.8, 2.1, 1.7, 2.4, 1.9],
        &[2.2, 2.0, 9.0, 2.6, 2.3],
        &[14.0, 12.0, 13.0, 40.0, 12.5],
        &[0.6, 0.5, 0.7, 0.6, 0.6],
        &[],
        &[95.0, 120.0, 88.0, 101.0, 97.0],
        &[21.0, 25.0, 22.0, 20.0, 24.0],
        &[31.0, 30.0, 33.0],
    ];
    let vitals = "2.1\n@cores\n8\n@uptime\n3456789 1\n@mem\nMemTotal: 100 kB\n\
        MemAvailable: 38 kB\n@disk\nhead\n/dev/vda1 100 93 7 93% /\n";
    for (profile, times) in app.profiles.iter().zip(times) {
        let mut history: Vec<Option<f32>> = (0..30)
            .filter_map(|n| times.get(n % times.len().max(1)).map(|ms| Some(ms * 1.05)))
            .collect();
        if profile.name == "backup" {
            history.extend([None, None]);
        }
        let read = (profile.name == "db-primary").then_some(vitals);
        if !matches!(profile.target, Target::Serial { .. }) {
            app.home.fleet.pretend(profile, &history, read);
        }
    }
    let wave = |n: usize, by: f32| (n as f32 / by).sin() * 0.5 + 0.5;
    let port = |port, program: &str, exposed| {
        let (program, pid) = (program.to_owned(), 4000 + u32::from(port));
        Port { port, program, pid, exposed }
    };
    let address = |interface: &str, ip: &str| {
        let ip = ip.parse().expect("an address");
        Address { ip, interface: interface.to_owned() }
    };
    app.home.machine.pretend(Reading {
        addresses: vec![
            address("eth0", "192.168.1.20"),
            address("tun0", "10.8.0.6"),
            address("eth0", "2001:db8:42:7:9c1e:5aff:fe3b:1d20"),
        ],
        cores: (0..16).map(|n| wave(n * 3, 2.0) * 0.9).collect(),
        cpu: (0..60).map(|n| 0.15 + 0.5 * wave(n, 6.0) * wave(n, 2.3)).collect(),
        memory: (19 << 30, 32 << 30),
        disk: (461 << 30, 500 << 30),
        received: (0..60).map(|n| 2.0e6 * wave(n, 5.0)).collect(),
        sent: (0..60).map(|n| 0.6e6 * wave(n, 3.0)).collect(),
        uptime: Duration::from_secs(273_000),
        ports: vec![
            port(3000, "node", true),
            port(5173, "vite", false),
            port(5432, "postgres", false),
            port(6379, "redis-server", false),
            port(8000, "python3", true),
            port(8080, "java", true),
        ],
    });
    // A tab that passes for a session of db-primary.
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    let app = harness.state_mut();
    let db = app.profiles.iter().find(|p| p.name == "db-primary").expect("a sample session");
    let (name, target) = (db.name.clone(), db.target.clone());
    let tab = app.tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    let origin = Origin::Profile { name, target, reconnect: true, log: None };
    tab.expect("the tab").origin = origin;
    app.home_shown = true;
    app.appearance.theme = ThemeChoice::Dark;
    settle(&mut harness);
    save(&mut harness, &dir, "01b-home-off");
    harness.state_mut().appearance.watch_servers = true;
    settle(&mut harness);
    save(&mut harness, &dir, "01c-home-watching");
    let start = std::time::Instant::now();
    harness.run_steps(200);
    eprintln!("one frame of the page: {:?}", start.elapsed() / 200);
    // The tooltip of a server on the radar.
    harness.get_by_label("Radar: staging").hover();
    settle(&mut harness);
    save(&mut harness, &dir, "01d-home-tooltip");
    harness.state_mut().appearance.theme = ThemeChoice::Light;
    settle(&mut harness);
    save(&mut harness, &dir, "01e-home-watching-light");
    harness.state_mut().appearance.theme = ThemeChoice::Dark;
    harness.set_size(egui::vec2(1000.0, 1250.0));
    settle(&mut harness);
    save(&mut harness, &dir, "01f-home-narrow");
    harness.get_by_label("Address 10.8.0.6").click();
    // It says "copied" for a moment only.
    harness.run_steps(3);
    save(&mut harness, &dir, "01g-home-address");
    // Without watching, "Ping" asks a server (here, on this computer) once.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("the address").port();
    let target = Target::Tcp { host: "127.0.0.1".into(), port, proxy: None };
    let app = harness.state_mut();
    app.appearance.watch_servers = false;
    app.profiles = vec![Profile::new("local", "", target)];
    app.home.fleet = Default::default();
    settle(&mut harness);
    assert!(!harness.state().home.fleet.is_shown());
    harness.get_by_label_contains("Ping").click();
    harness.run_steps(3);
    let start = std::time::Instant::now();
    while harness.state().home.fleet.is_looking() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    settle(&mut harness);
    let app = harness.state();
    let view = app.home.fleet.views(&app.profiles, &Default::default(), false).remove(0);
    assert!(matches!(view.reach, crate::fleet::Reach::Up(_)), "{:?}", view.reach);
    assert_eq!(view.history.len(), 1);
    assert!(!app.appearance.watch_servers);
    save(&mut harness, &dir, "01h-home-ping");
}

#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn screenshots() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else {
        eprintln!("WHARFTERM_SCREENSHOTS is not set: no pictures taken");
        return;
    };
    std::fs::create_dir_all(&dir).expect("create the picture folder");
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();

    settle(&mut harness);
    save(&mut harness, &dir, "01-home");

    harness.state_mut().appearance.theme = ThemeChoice::Light;
    settle(&mut harness);
    save(&mut harness, &dir, "02-home-light");
    harness.state_mut().appearance.theme = ThemeChoice::Dark;

    for _ in 0..3 {
        harness.state_mut().run_command(&ctx, Command::NewTab);
    }
    settle(&mut harness);
    save(&mut harness, &dir, "03-tabs");

    // Arabic, Persian and Hebrew in the shell: letters (not boxes), joined,
    // right to left, between Latin text.
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send("echo 'مرحبا بالعالم - سلام دنیا - שלום עולם' ok; printf 'العربية\\n'\r");
        // Numbers inside right-to-left text keep their order: 2026, 3.5, 50%.
        term.pane.send("echo 'سنة 2026 رقم 3.5 - בשנת 2026 עלה 50% ' end\r");
    }
    settle(&mut harness);
    save(&mut harness, &dir, "03b-arabic");

    // Arabic typed at the prompt (not run): the cursor sits left of the
    // last letter, where the next one appears. Ctrl+U clears the line after.
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send("echo سلام عليكم");
    }
    settle(&mut harness);
    save(&mut harness, &dir, "03c-arabic-cursor");
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send("\u{15}");
    }
    settle(&mut harness);

    // Cursor shapes a program asks for (DECSCUSR): a bar, then an underline,
    // each with a command typed but not run; the block comes back after.
    for (n, name) in [(6, "03c2-cursor-bar"), (4, "03c3-cursor-underline")] {
        let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
        if let Some(term) = tab {
            term.pane.send(format!("clear; printf '\\033[{n} q'\recho cursor"));
        }
        settle(&mut harness);
        save(&mut harness, &dir, name);
        let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
        if let Some(term) = tab {
            term.pane.send("\u{15}");
        }
    }
    // Back to no choice of the program's: the settings' shape (an underline
    // here) is drawn.
    harness.state_mut().appearance.cursor = CursorShape::Underline;
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send("clear; printf '\\033[0 q'\recho setting");
    }
    settle(&mut harness);
    save(&mut harness, &dir, "03c4-cursor-setting");
    harness.state_mut().appearance.cursor = CursorShape::Block;
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send("\u{15}");
    }
    settle(&mut harness);

    // Each built-in colour scheme: the 16 colours as text and as
    // backgrounds, and plain output coloured by Wharfterm.
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send(
            "clear; for b in 3 9; do for c in 0 1 2 3 4 5 6 7; do \
             printf '\\033[%s%sm color%s%s \\033[0m' $b $c $b $c; done; echo; done; \
             for b in 4 10; do for c in 0 1 2 3 4 5 6 7; do \
             printf '\\033[%s%sm  bg%s%s  \\033[0m' $b $c $b $c; done; echo; done; \
             printf '\\033[1mbold\\033[0m \\033[2mdim\\033[0m \\033[4munderline\\033[0m\\n'; \
             echo 'GET /api 200 OK 12ms from 10.0.0.7, error: 3 failed in /var/log/app.log'\r",
        );
    }
    settle(&mut harness);
    for colors in Colors::ALL {
        harness.state_mut().appearance.colors = colors;
        settle(&mut harness);
        let name = colors.name().to_lowercase().replace(' ', "-");
        save(&mut harness, &dir, &format!("33-scheme-{name}"));
    }
    harness.state_mut().appearance.colors = Colors::Wharfterm;
    // A user scheme (imported from an iTerm2 file) chosen instead; kept in
    // memory only.
    let text = include_str!("../../screenshots/harbour.itermcolors");
    let harbour = wharfterm_core::scheme::from_itermcolors("Harbour", text).expect("sample scheme");
    harness.state_mut().appearance.schemes = vec![harbour];
    harness.state_mut().appearance.custom_colors = Some("Harbour".into());
    settle(&mut harness);
    save(&mut harness, &dir, "33-scheme-user");
    harness.state_mut().appearance.custom_colors = None;
    harness.state_mut().appearance.schemes.clear();
    settle(&mut harness);

    // Box drawing and blocks are drawn as shapes: borders join, bars touch.
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send(
            "clear; printf '%s\\n' '┌─ cpu ──┬───────┐ ┏━━━┓' '│▁▂▃▄▅▆▇█│░▒▓█▌▐▀│ ┃ ╋ ┃' \
             '├────────┼───────┤ ┣━━━┫' '│▖▗▘▙▚▛▜▝│▞▟ ╼╾╽╿│ ┗━━━┛' '└────────┴───────┘' \
             '╔══╦══╗ ╭──╮ ┄┄┅┅ ╱╲╳ ⣀⣠⣤⣴⣶⣾⣿' '║  ║  ║ │  │ ┈┈┉┉ ┆┇┊┋ ⠁⠂⠄⡀⢀⠠⠐⠈' \
             '╠══╬══╣ ╰──╯ ╌╌╍╍ ╎╏ ╒═╤═╕ ╓─╥─╖' '╚══╩══╝ ╞═╪═╡ ╟─╫─╢ ╘═╧═╛ ╙─╨─╜'; ",
        );
        // Powerline separators as octal bytes: the shell's line editor shows
        // private-use characters typed at the prompt as `?`.
        let pl = |code: u32| {
            let c = char::from_u32(code).unwrap_or(' ');
            c.to_string().bytes().map(|b| format!("\\{b:03o}")).collect::<String>()
        };
        term.pane.send(format!(
            "printf '\\033[44;97m wharfterm \\033[34;42m{}\\033[30m ~/src \\033[32;49m{}\\033[0m \
             {} {} \\033[35m{}\\033[45;97m tag \\033[49;35m{}\\033[0m {}{} {}{} {}{}\\n\
             emoji: {}{}{}{} ok\\n'\r",
            pl(0xe0b0),
            pl(0xe0b0),
            pl(0xe0b1),
            pl(0xe0b3),
            pl(0xe0b6),
            pl(0xe0b4),
            pl(0xe0b8),
            pl(0xe0ba),
            pl(0xe0bc),
            pl(0xe0be),
            pl(0xe0b9),
            pl(0xe0bb),
            pl(0x1f600),
            pl(0x1f680),
            pl(0x2705),
            pl(0x1f427),
        ));
    }
    settle(&mut harness);
    save(&mut harness, &dir, "03d-box-drawing");

    // Links: with Ctrl (Cmd) held the address under the pointer is
    // underlined, here one wrapped over two rows (not clicked: that would
    // start a browser).
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send(
            "clear; printf '%s\\n' 'Docs: https://wharfterm.example.org/manual#links (Ctrl+click)' \
             'mailto:support@example.org, file:///etc/hosts' \
             \"Long: https://downloads.example.org/wharfterm/releases/v0.1.0/$(printf 'x%.0s' \
             {1..150})/wharfterm-x86_64.AppImage.\"\r",
        );
    }
    settle(&mut harness);
    harness.input_mut().modifiers = egui::Modifiers::COMMAND;
    harness.hover_at(egui::pos2(700.0, 140.0));
    settle(&mut harness);
    let link = harness
        .state_mut()
        .tabs
        .current_mut()
        .and_then(|tab| tab.item.focused_mut())
        .and_then(|term| term.link.clone());
    save(&mut harness, &dir, "03e-links");
    harness.input_mut().modifiers = egui::Modifiers::NONE;
    let url = link.map(|link| link.url).unwrap_or_default();
    assert!(url.ends_with("wharfterm-x86_64.AppImage"), "no link under the pointer: {url:?}");

    // A hyperlink the program set (OSC 8): pointed at without Ctrl, its
    // address shows in the status bar and nothing is underlined.
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.send(
            "clear; printf 'build: \\033]8;;https://ci.example.org/runs/4711\\033\\\\run 4711\
             \\033]8;;\\033\\\\ passed\\n'\r",
        );
    }
    settle(&mut harness);
    harness.hover_at(egui::pos2(330.0, 110.0));
    settle(&mut harness);
    save(&mut harness, &dir, "03f-hyperlink");
    harness.hover_at(egui::pos2(700.0, 300.0));
    settle(&mut harness);

    harness.get_by_label("Session").click();
    settle(&mut harness);
    save(&mut harness, &dir, "04-menu-session");
    // With one menu open, pointing at another title opens it (no click).
    let view = harness.get_by_label("View").rect().center();
    harness.hover_at(view);
    settle(&mut harness);
    save(&mut harness, &dir, "05-menu-view");
    let opened = harness.query_by_label_contains("Split pane side by side").is_some();
    assert!(opened, "View opened on hover");
    assert!(harness.query_by_label_contains("Wharfterm settings").is_none(), "not in View");
    let edit = harness.get_by_label("Edit").rect().center();
    harness.hover_at(edit);
    settle(&mut harness);
    assert!(harness.query_by_label_contains("Wharfterm settings").is_some(), "in the Edit menu");
    save(&mut harness, &dir, "05b-menu-edit");
    harness.key_press(Key::Escape);
    settle(&mut harness);

    harness.state_mut().run_command(&ctx, Command::NewProfile);
    settle(&mut harness);
    save(&mut harness, &dir, "06-new-session");
    harness.state_mut().form = None;

    harness.state_mut().run_command(&ctx, Command::Appearance);
    settle(&mut harness);
    save(&mut harness, &dir, "07-settings");
    harness.get_by_label_contains("Appearance").click();
    settle(&mut harness);
    assert!(harness.query_by_label("Font file").is_some(), "the Appearance page opened");
    save(&mut harness, &dir, "07b-settings-appearance");
    harness.get_by_label("Bar").click();
    harness.get_by_label("Blink").click();
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!((form.cursor, form.cursor_blink), (CursorShape::Bar, true), "cursor chosen");
    // An imported scheme file, as the file dialog's reader hands it over:
    // added, chosen, shown with a Delete button that takes it out again.
    let text = include_str!("../../screenshots/harbour.itermcolors");
    let harbour = wharfterm_core::scheme::from_itermcolors("Harbour", text).expect("sample scheme");
    harness.state().scheme_read.0.send(Ok(vec![harbour])).expect("send");
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!(form.custom_colors.as_deref(), Some("Harbour"), "imported and chosen");
    save(&mut harness, &dir, "07c-settings-scheme");
    harness.get_by_label_contains("Delete \"Harbour\"").click();
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert!(form.schemes.is_empty() && form.custom_colors.is_none(), "deleted");
    // Not saved through the form (Save writes the sample profile file).
    harness.state_mut().appearance_window = None;

    harness.state_mut().palette = Some(Palette::new());
    settle(&mut harness);
    save(&mut harness, &dir, "08-palette");
    harness.state_mut().palette = None;
    settle(&mut harness);
    // The toolbar button opens it and closes it again; a press on the
    // terminal closes it too, one on its own field does not.
    let press = |harness: &mut Harness<'_, _>, pos: egui::Pos2| {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerMoved(pos));
            harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
        }
        settle(harness);
    };
    let button = harness.state().palette_button.center();
    press(&mut harness, button);
    assert!(harness.state().palette.is_some(), "the button opens the palette");
    press(&mut harness, button);
    assert!(harness.state().palette.is_none(), "the button closes the palette");
    press(&mut harness, button);
    let middle = ctx.content_rect().center_top();
    press(&mut harness, middle + egui::vec2(0.0, 60.0));
    assert!(harness.state().palette.is_some(), "a press inside keeps the palette");
    press(&mut harness, ctx.content_rect().center_bottom() - egui::vec2(0.0, 60.0));
    assert!(harness.state().palette.is_none(), "a press on the terminal closes it");

    harness.state_mut().run_command(&ctx, Command::SplitSideBySide);
    settle(&mut harness);
    save(&mut harness, &dir, "09-split");

    harness.state_mut().appearance.theme = ThemeChoice::Light;
    settle(&mut harness);
    save(&mut harness, &dir, "10-split-light");
    harness.state_mut().appearance.theme = ThemeChoice::Dark;

    // More tabs than fit: the newest is scrolled into view.
    for _ in 0..12 {
        harness.state_mut().run_command(&ctx, Command::NewTab);
    }
    settle(&mut harness);
    save(&mut harness, &dir, "11-many-tabs");
    harness.get_by_label(icon::CARET_DOWN).click();
    settle(&mut harness);
    save(&mut harness, &dir, "12-all-tabs");
    harness.key_press(Key::Escape);

    // The SFTP panel of the focused pane, on an in-memory server, with
    // three entries selected (a Shift+click range and a Ctrl+click).
    let sftp = runtime.block_on(async {
        let sftp = wharfterm_core::sftp::test_client().await;
        for dir in ["/www", "/www/css", "/logs", "/backups"] {
            sftp.mkdir(dir).await.unwrap();
        }
        let files: [(&str, usize); 6] = [
            ("/.bashrc", 220),
            ("/www/index.html", 2_400),
            ("/notes.txt", 812),
            ("/deploy.sh", 1_930),
            ("/db-dump.sql.gz", 4_800_000),
            ("/config.yaml", 3_100),
        ];
        for (path, size) in files {
            sftp.write(path, &vec![b'x'; size]).await.unwrap();
        }
        sftp
    });
    let id = harness.state().tabs.current().and_then(|tab| tab.item.focused()).unwrap().id;
    let opening = async move { Ok(sftp) };
    let view = SftpView::opening(runtime.handle(), "deploy@web1".into(), opening, || {});
    let asker = harness.state().asker.clone();
    let hosts = Hosts::new(view, None, runtime.handle(), asker, || {});
    harness.state_mut().sftp.insert(id, hosts);
    settle(&mut harness);
    if let Some(view) = harness.state_mut().sftp.get_mut(&id).map(Hosts::shown_mut) {
        let browser = view.browser_mut();
        browser.click(2, false, false);
        browser.click(4, false, true);
        browser.click(6, true, false);
    }
    settle(&mut harness);
    save(&mut harness, &dir, "13-sftp");

    // Files dragged over the window: where they go is shown over the panel.
    harness.input_mut().hovered_files.push(egui::HoveredFile::default());
    harness.step();
    save(&mut harness, &dir, "13c-sftp-drop-target");
    harness.input_mut().hovered_files.clear();
    settle(&mut harness);

    // `ssh` typed in the pane went on to a second server: both in the panel.
    let further = runtime.block_on(async {
        let sftp = wharfterm_core::sftp::test_client().await;
        sftp.mkdir("/pgdata").await.unwrap();
        sftp.write("/postgresql.conf", &[b'x'; 900]).await.unwrap();
        sftp
    });
    let opening = async move { Ok(further) };
    let view = SftpView::opening(runtime.handle(), "ada@db1".into(), opening, || {});
    let before = harness.state_mut().sftp.remove(&id).unwrap();
    let asker = harness.state().asker.clone();
    let own =
        SftpView::opening(runtime.handle(), "deploy@web1".into(), std::future::pending(), || {});
    let mut hosts = Hosts::new(own, None, runtime.handle(), asker, || {});
    hosts.add_for_test(view);
    harness.state_mut().sftp.insert(id, hosts);
    settle(&mut harness);
    save(&mut harness, &dir, "13b-sftp-hosts");
    harness.state_mut().sftp.insert(id, before);
    settle(&mut harness);

    // A press on one row dragged down over others: the band and the rows
    // it passed over, before the button is released.
    let from = harness.get_by_label("logs").rect().left_center() + egui::vec2(40.0, 0.0);
    let to = harness.get_by_label("deploy.sh").rect().center() + egui::vec2(30.0, 4.0);
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(2);
    for step in 1..=4 {
        harness.hover_at(from + (to - from) * (step as f32 / 4.0));
        harness.run_steps(2);
    }
    save(&mut harness, &dir, "14-sftp-drag");
    harness.drop_at(to);
    harness.run_steps(2);

    // A press on a selected row away from its name selects too (only a
    // press on the icon or name moves the selection).
    let from = harness.get_by_label("www").rect().center() + egui::vec2(60.0, 0.0);
    let to = harness.get_by_label("backups").rect().center() + egui::vec2(20.0, -4.0);
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(2);
    for step in 1..=4 {
        harness.hover_at(from + (to - from) * (step as f32 / 4.0));
        harness.run_steps(2);
    }
    save(&mut harness, &dir, "14b-sftp-drag-from-selected");
    harness.drop_at(to);
    harness.run_steps(2);
    if let Some(view) = harness.state_mut().sftp.get_mut(&id).map(Hosts::shown_mut) {
        let browser = view.browser_mut();
        let names: Vec<&str> =
            browser.selected.iter().map(|&i| browser.entries[i].name.as_str()).collect();
        assert_eq!(names, ["backups", "logs", "www"], "the band selected the rows passed");
    }

    // A click on a row's check box adds it without Ctrl; hovering another
    // row shows its empty box.
    let tick = harness.get_by_label("notes.txt").rect().left_center() + egui::vec2(8.0, 0.0);
    harness.hover_at(tick);
    harness.run_steps(2);
    harness.drag_at(tick);
    harness.run_steps(1);
    harness.drop_at(tick);
    harness.run_steps(2);
    let backups = harness.get_by_label("backups").rect().center();
    harness.hover_at(backups);
    harness.run_steps(2);
    save(&mut harness, &dir, "15-sftp-ticked");

    // With the pointer over the list, keys move the selection: Esc clears,
    // Down twice, Shift+Down extends (the terminal gets none of them).
    for key in [Key::Escape, Key::ArrowDown, Key::ArrowDown] {
        harness.key_press(key);
        harness.run_steps(2);
    }
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::ArrowDown);
    settle(&mut harness);
    save(&mut harness, &dir, "16-sftp-keys");

    // Sorted by size, largest first, hidden files shown, a row's tooltip.
    harness.get_by_label("Size").click();
    harness.run_steps(2);
    harness.get_by_label("Size").click();
    harness.run_steps(2);
    harness.get_by_label(icon::EYE_SLASH).click();
    settle(&mut harness);
    let row = harness.get_by_label("deploy.sh").rect().center();
    harness.hover_at(row);
    settle(&mut harness);
    save(&mut harness, &dir, "17-sftp-sorted");

    // Uploading two files that are on the server already (and one that is
    // not): the panel asks what to do with the first, for both if ticked.
    let local = std::env::temp_dir().join(format!("wharfterm-shot-upload-{}", std::process::id()));
    std::fs::create_dir_all(&local).unwrap();
    let names = ["notes.txt", "deploy.sh", "new.txt"];
    for name in names {
        std::fs::write(local.join(name), b"new").unwrap();
    }
    harness.hover_at(egui::pos2(600.0, 400.0));
    if let Some(view) = harness.state_mut().sftp.get_mut(&id).map(Hosts::shown_mut) {
        view.upload_for_test(names.iter().map(|name| local.join(name)).collect());
    }
    for _ in 0..50 {
        harness.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    settle(&mut harness);
    save(&mut harness, &dir, "18-sftp-exists");
    std::fs::remove_dir_all(&local).unwrap();

    // Two selected files dragged by a name onto a folder row: the folder is outlined
    // and a note follows the pointer; on release the panel asks.
    harness.get_by_label("Skip").click();
    harness.run_steps(2);
    harness.get_by_label("Skip").click();
    settle(&mut harness);
    if let Some(view) = harness.state_mut().sftp.get_mut(&id).map(Hosts::shown_mut) {
        let browser = view.browser_mut();
        let at = |name: &str| browser.entries.iter().position(|e| e.name == name).unwrap();
        let (notes, deploy) = (at("notes.txt"), at("deploy.sh"));
        browser.click(notes, false, false);
        browser.click(deploy, true, false);
    }
    settle(&mut harness);
    let from = harness.get_by_label("deploy.sh").rect().left_center() + egui::vec2(60.0, 0.0);
    let to = harness.get_by_label("backups").rect().center();
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(2);
    for step in 1..=4 {
        harness.hover_at(from + (to - from) * (step as f32 / 4.0));
        harness.run_steps(2);
    }
    save(&mut harness, &dir, "19-sftp-move");
    harness.drop_at(to);
    settle(&mut harness);
    harness.hover_at(egui::pos2(600.0, 400.0));
    settle(&mut harness);
    save(&mut harness, &dir, "20-sftp-move-ask");
    harness.get_by_label("Cancel").click();
    settle(&mut harness);

    // A folder's right-click menu in the session tree, "Delete folder" open.
    harness.get_by_label("Web").click_secondary();
    settle(&mut harness);
    let delete = harness.get_by_label_contains("Delete folder").rect().center();
    harness.hover_at(delete);
    settle(&mut harness);
    save(&mut harness, &dir, "21-tree-folder-menu");
    harness.key_press(Key::Escape);
    settle(&mut harness);

    // Right-click on the empty part of the tree: New session, New folder
    // with its name field (nothing is made: that would write the sample
    // profiles).
    let at = egui::pos2(120.0, 700.0);
    harness.hover_at(at);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    settle(&mut harness);
    assert!(egui::Popup::is_any_open(&harness.ctx), "the tree menu did not open");
    let folder = harness.get_by_label_contains("New folder").rect().center();
    harness.hover_at(folder);
    settle(&mut harness);
    save(&mut harness, &dir, "21b-tree-blank-menu");
    harness.key_press(Key::Escape);
    settle(&mut harness);

    // A profile dragged over another folder: the folder is outlined and a
    // note follows the pointer. Released over the terminal (no drop: that
    // would write the sample profiles).
    let from = harness.get_by_label("web-2").rect().center();
    let to = harness.get_by_label("Lab").rect().center();
    harness.hover_at(from);
    harness.run_steps(2);
    harness.drag_at(from);
    harness.run_steps(2);
    for step in 1..=4 {
        harness.hover_at(from + (to - from) * (step as f32 / 4.0));
        harness.run_steps(2);
    }
    save(&mut harness, &dir, "22-tree-drag");
    harness.hover_at(egui::pos2(600.0, 400.0));
    harness.run_steps(2);
    harness.drop_at(egui::pos2(600.0, 400.0));
    settle(&mut harness);

    // One click on a session selects it; a double click opens it.
    let tabs = harness.state().tabs.len();
    harness.get_by_label("web-1").click();
    settle(&mut harness);
    save(&mut harness, &dir, "22b-tree-selected");
    assert_eq!(harness.state().tabs.len(), tabs, "one click opens nothing");

    // A new SSH profile: no key file until "Use a key file" is ticked.
    let mut form = crate::profile_form::Form::new("Production");
    (form.name, form.host, form.user) = ("web-3".into(), "web-3.test".into(), "deploy".into());
    harness.state_mut().form = Some((form, None));
    settle(&mut harness);
    save(&mut harness, &dir, "23a-form-ssh");
    harness.get_by_label("Use a key file").click();
    settle(&mut harness);
    save(&mut harness, &dir, "23b-form-ssh-key");
    // The other pages, some with settings: dots in the side bar.
    let (form, _) = harness.state_mut().form.as_mut().unwrap();
    form.tunnels = "-L 8080:db:5432\n-D 1080".into();
    form.jump = "ops@bastion".into();
    form.expect.push(crate::expect_edit::Row { on: "login: ".into(), ..Default::default() });
    form.snippets.push(Default::default());
    for (glyph, page) in [
        (icon::PATH, "Connection"),
        (icon::ARROWS_LEFT_RIGHT, "Forwarding"),
        (icon::TERMINAL_WINDOW, "Terminal"),
        (icon::ROBOT, "Automation"),
    ] {
        let label = format!("{glyph}  {page}");
        harness.query_all_by_label(&label).last().unwrap().click();
        settle(&mut harness);
        save(&mut harness, &dir, &format!("23c-form-{}", page.to_lowercase()));
    }
    // A mistake opens the page it is on.
    let (form, _) = harness.state_mut().form.as_mut().unwrap();
    form.jump = "a,,b".into();
    settle(&mut harness);
    harness.get_by_label("Save").click();
    settle(&mut harness);
    let page = harness.state().form.as_ref().map(|(form, _)| form.page);
    assert_eq!(page, Some(crate::profile_form::Page::Connection));
    save(&mut harness, &dir, "23d-form-mistake");
    let form = harness.state().form.as_ref().map(|(form, _)| form.use_key);
    assert_eq!(form, Some(true), "the box turns the key file on");
    harness.state_mut().form = None;
    settle(&mut harness);

    // The profile form's "Test connection" against a loopback listener.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut form = crate::profile_form::Form::new("Lab");
    form.kind = crate::profile_form::Kind::Tcp;
    form.name = "bench psu".into();
    form.host = "127.0.0.1".into();
    form.port = listener.local_addr().unwrap().port().to_string();
    harness.state_mut().form = Some((form, None));
    settle(&mut harness);
    harness.get_by_label_contains("Test connection").click();
    for _ in 0..50 {
        harness.run_steps(1);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    settle(&mut harness);
    save(&mut harness, &dir, "23-form-test");
    drop(listener);

    // The form's tab colour picker, then a tab and status bar in that colour.
    // The profile is only in memory and the form is not saved, so the sample
    // profile file stays as it is.
    harness.get_by_label("Blue").click();
    settle(&mut harness);
    save(&mut harness, &dir, "24-form-tab-colour");
    harness.state_mut().form = None;
    let target = wharfterm_core::Target::Shell { program: None };
    let mut tinted = wharfterm_core::Profile::new("tinted", "", target.clone());
    tinted.color = Some("#3d8bd9".into());
    harness.state_mut().profiles.push(tinted);
    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.origin =
            super::Origin::Profile { name: "tinted".into(), target, reconnect: false, log: None };
    }
    settle(&mut harness);
    save(&mut harness, &dir, "25-tab-colour");

    // Right-click in the pane: the terminal menu, with its Transfer Binary
    // submenu opened by pointing at it. The prompt's user name is selected,
    // so Copy and the highlight dots are on (none is clicked: a dot saves
    // the profile file).
    let right_click = |harness: &mut Harness<'_, App>, at: egui::Pos2| {
        harness.hover_at(at);
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run_steps(1);
        }
        settle(harness);
    };
    // With "right click pastes" on, a plain right click opens no menu.
    harness.state_mut().appearance.right_click_paste = true;
    right_click(&mut harness, egui::pos2(700.0, 300.0));
    assert!(!egui::Popup::is_any_open(&harness.ctx), "right click paste opened the menu");
    harness.state_mut().appearance.right_click_paste = false;

    let tab = harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut());
    if let Some(term) = tab {
        term.pane.with_screen_mut(|screen| {
            screen.start_selection(wharfterm_term::SelectionKind::Simple, 1, 0, false);
            screen.extend_selection(9, 0, true);
        });
    }
    let at = egui::pos2(700.0, 300.0);
    harness.hover_at(at);
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    settle(&mut harness);
    assert!(egui::Popup::is_any_open(&harness.ctx), "the terminal menu did not open");
    let transfer = harness.get_by_label_contains("Transfer Binary").rect().center();
    harness.hover_at(transfer);
    settle(&mut harness);
    save(&mut harness, &dir, "26-terminal-menu");
    let reset = harness.get_by_label_contains("Reset").rect().center();
    harness.hover_at(reset);
    settle(&mut harness);
    save(&mut harness, &dir, "26b-terminal-reset");
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
}

/// Tab in a terminal is the shell's (completion): it must not move egui's
/// focus to a menu button, which would take every key after it.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn tab_stays_in_the_terminal() {
    if std::env::var_os("WHARFTERM_SCREENSHOTS").is_none() {
        return;
    }
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    for _ in 0..3 {
        harness.key_press(Key::Tab);
        harness.run_steps(2);
        assert!(!ctx.wants_keyboard_input(), "Tab moved the focus off the terminal");
    }
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Tab);
    harness.run_steps(2);
    assert!(!ctx.wants_keyboard_input(), "Shift+Tab moved the focus off the terminal");
}

/// Ctrl+wheel over a pane makes the terminal text bigger, then smaller,
/// without scrolling the history; the status bar shows the size and resets it.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn ctrl_wheel_zooms_the_terminal_text() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    term(&mut harness).pane.send("seq 300; ls -l / | head -20\r");
    settle(&mut harness);
    let (points, size) = (harness.state().points, harness.state().size);
    let center = harness.state().area;
    let center = egui::pos2(center.x + center.w / 2.0, center.y + center.h / 2.0);
    harness.hover_at(center);
    let wheel = |harness: &mut Harness<'_, App>, lines: f32| {
        let delta = egui::vec2(0.0, lines);
        let unit = egui::MouseWheelUnit::Line;
        let modifiers = egui::Modifiers::COMMAND;
        harness.event_modifiers(egui::Event::MouseWheel { unit, delta, modifiers }, modifiers);
        settle(harness);
    };
    wheel(&mut harness, 3.0);
    assert_eq!(harness.state().points, points + 3.0, "three notches up, three points");
    let (cols, rows) = harness.state().size;
    assert!(cols < size.0 && rows < size.1, "bigger text, fewer cells: {size:?} {cols}x{rows}");
    let scrolled = term(&mut harness).pane.with_screen(|s| s.display_offset());
    assert_eq!(scrolled, 0, "the history did not move");
    save(&mut harness, &dir, "30-zoom");
    wheel(&mut harness, -5.0);
    assert_eq!(harness.state().points, points - 2.0);
    harness.get_by_label_contains(" pt").click();
    settle(&mut harness);
    assert_eq!(harness.state().points, points, "the status bar button resets it");
    assert_eq!(harness.state().size, size);
    harness.state_mut().run_command(&ctx, Command::ZoomIn);
    settle(&mut harness);
    assert_eq!(harness.state().points, points + 1.0);
}

/// Selecting with the mouse held past the pane's edge scrolls and selects on
/// while the pointer keeps still, both ways; `less` is shown in colour.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn marking_past_the_edge_scrolls() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    let line = "Dec 23 12:16:59 web1 sshd[%g]: login failed for root from 10.0.0.7 port 22";
    let log = std::env::temp_dir().join(format!("wharfterm-marking-{}.log", std::process::id()));
    let made = format!("seq -f '{line}' 300 > {0}; clear; cat {0}\r", log.display());
    term(&mut harness).pane.send(made);
    settle(&mut harness);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let area = harness.state().area;
    let (left, middle) = (area.x + 200.0, area.y + area.h / 2.0);

    // Up into the history: the pointer moves out once, then keeps still.
    let start = egui::pos2(left + 200.0, middle);
    harness.event(egui::Event::PointerMoved(start));
    harness.event(button(start, true));
    harness.run_steps(2);
    let above = egui::pos2(left, area.y - 30.0);
    harness.event(egui::Event::PointerMoved(above));
    harness.run_steps(2);
    let slow = term(&mut harness).edge_scroll.0;
    harness.run_steps(58);
    let fast = term(&mut harness).edge_scroll.0;
    assert!(
        slow > 0.0 && (fast / slow - 16.0).abs() < 0.01,
        "from {slow} to {fast} lines a second"
    );
    let marked = |harness: &mut Harness<'_, App>| {
        let screen = |s: &wharfterm_term::Terminal| {
            let lines = s.selection_text().map_or(0, |text| text.lines().count());
            (s.display_offset(), lines, usize::from(s.size().1))
        };
        term(harness).pane.with_screen(screen)
    };
    let (back, lines, rows) = marked(&mut harness);
    assert!(back > 10, "scrolled back {back}");
    assert!(lines > rows / 2 + 10, "{lines} lines marked");
    save(&mut harness, &dir, "35-marking-scrolls-up");

    // Past the bottom: forward again, down to the live screen.
    let below = egui::pos2(left, area.y + area.h + 40.0);
    harness.event(egui::Event::PointerMoved(below));
    harness.run_steps(2);
    let turned = term(&mut harness).edge_scroll.0;
    assert!(turned < 0.0 && turned > -fast / 2.0, "slow again the other way: {turned}");
    harness.run_steps(118);
    assert_eq!(marked(&mut harness).0, 0, "scrolled forward to the end");
    harness.event(button(below, false));
    harness.run_steps(1);
    save(&mut harness, &dir, "35b-marking-done");
    let before = marked(&mut harness);
    harness.event(egui::Event::PointerMoved(above));
    harness.run_steps(30);
    assert_eq!(marked(&mut harness), before, "nothing moves once the button is up");

    // The wheel: one notch a frame, faster as it goes on, slow the other way.
    harness.event(egui::Event::PointerMoved(start));
    harness.run_steps(8);
    let mut notch = |y: f32| {
        let (unit, delta) = (egui::MouseWheelUnit::Line, egui::vec2(0.0, y));
        let modifiers = egui::Modifiers::NONE;
        let from = marked(&mut harness).0;
        harness.event(egui::Event::MouseWheel { unit, delta, modifiers });
        harness.run_steps(1);
        marked(&mut harness).0.abs_diff(from)
    };
    let up: Vec<usize> = (0..24).map(|_| notch(1.0)).collect();
    assert!(up[0] > 0 && up[23] > 2 * up[0], "lines a notch: {up:?}");
    let down = notch(-1.0);
    assert!(down > 0 && down <= up[0] + 1, "slow again the other way: {down}");
    term(&mut harness).pane.scroll(-10_000);
    harness.run_steps(1);

    // Both shapes a band can take between two lines, on a light theme.
    harness.state_mut().appearance.theme = ThemeChoice::Light;
    let (from, to) = (egui::pos2(left + 300.0, middle), egui::pos2(left, middle + 60.0));
    harness.event(egui::Event::PointerMoved(from));
    harness.event(button(from, true));
    harness.run_steps(2);
    harness.event(egui::Event::PointerMoved(to));
    harness.run_steps(2);
    save(&mut harness, &dir, "35c-marking-light");
    harness.event(button(to, false));
    harness.state_mut().appearance.theme = ThemeChoice::Dark;

    for (program, name) in [("less", "36-less"), ("vi -u NONE", "36b-vi")] {
        term(&mut harness).pane.send(format!("clear; {program} {}\r", log.display()));
        settle(&mut harness);
        assert!(term(&mut harness).pane.with_screen(|s| s.modes().alt_screen), "{program}");
        save(&mut harness, &dir, name);
        term(&mut harness).pane.send(if program == "less" { "q" } else { ":q!\r" });
        settle(&mut harness);
    }
    let _ = std::fs::remove_file(log);
}

/// The scrollbar at the pane's right: dragging its thumb up goes back into
/// the history, a click near the bottom comes back.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn the_scrollbar_scrolls_the_history() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    term(&mut harness).pane.send("seq 400\r");
    settle(&mut harness);
    let history = term(&mut harness).pane.with_screen(|s| s.history_len());
    assert!(history > 300, "history {history}");
    let area = harness.state().area;
    let x = area.x + area.w - crate::scrollbar::WIDTH / 2.0;
    let (bottom, top) = (area.y + area.h - 10.0, area.y + 5.0);
    harness.hover_at(egui::pos2(x, bottom));
    harness.run_steps(2);
    save(&mut harness, &dir, "32-scrollbar-hover");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness.event(button(egui::pos2(x, bottom), true));
    harness.run_steps(2);
    for step in 1..=5 {
        let y = bottom + (top - bottom) * step as f32 / 5.0;
        harness.event(egui::Event::PointerMoved(egui::pos2(x, y)));
        harness.run_steps(2);
    }
    harness.event(button(egui::pos2(x, top), false));
    settle(&mut harness);
    let offset = term(&mut harness).pane.with_screen(|s| s.display_offset());
    assert_eq!(offset, history, "dragged to the top");
    let selected = term(&mut harness).pane.with_screen(|s| s.selection_text());
    assert_eq!(selected, None, "the drag selected no text");
    save(&mut harness, &dir, "32b-scrollbar-top");
    harness.event(egui::Event::PointerMoved(egui::pos2(x, bottom)));
    harness.event(button(egui::pos2(x, bottom), true));
    harness.run_steps(2);
    harness.event(button(egui::pos2(x, bottom), false));
    settle(&mut harness);
    let offset = term(&mut harness).pane.with_screen(|s| s.display_offset());
    assert_eq!(offset, 0, "a click at the bottom comes back");
    // Search hits are marked on the strip: 77, 177, 277 and 377.
    harness.state_mut().run_command(&ctx, Command::Find);
    settle(&mut harness);
    let pane = term(&mut harness);
    let bar = pane.search.as_mut().expect("the search bar opened");
    bar.text = "77".into();
    pane.pane.with_screen_mut(|s| bar.run(s, true));
    assert_eq!(bar.marks.len(), 4, "{:?}", bar.marks);
    settle(&mut harness);
    save(&mut harness, &dir, "32c-scrollbar-marks");
    // Hidden from Settings ▸ Appearance: the text takes its strip back.
    let cols = harness.state().size.0;
    harness.state_mut().run_command(&ctx, Command::Appearance);
    settle(&mut harness);
    harness.get_by_label_contains("Appearance").click();
    settle(&mut harness);
    harness.get_by_label("At the right of the terminal").click();
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert!(!form.scrollbar, "the box unticked");
    // Not saved through the form (Save writes the sample profile file).
    harness.state_mut().appearance_window = None;
    harness.state_mut().appearance.hide_scrollbar = true;
    settle(&mut harness);
    assert_eq!(harness.state().size.0, cols + 1, "the strip went back to the text");
}

/// OSC 52 read with the setting on: the program's request is asked about,
/// Deny sends nothing, and an allowed one gets the text as the OSC 52
/// reply (base64), which the shell reads back.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn a_program_asks_to_read_the_clipboard() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().appearance.osc52_read = true;
    harness.state_mut().appearance.shell = Some("bash".into());
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    let ask = "ask() { printf '\\033]52;c;?\\a'; IFS= read -rs -t 3 -d $'\\a' r; \
               echo \"got:${r##*;}.\"; }; clear\r";
    term(&mut harness).pane.send(ask);
    settle(&mut harness);
    term(&mut harness).pane.send("ask\r");
    settle(&mut harness);
    assert!(harness.state().clipboard_ask.is_some(), "no question");
    save(&mut harness, &dir, "03g-clipboard-read");
    harness.get_by_label("Deny").click();
    settle(&mut harness);
    assert!(harness.state().clipboard_ask.is_none());
    // Nothing was sent: `read` times out with nothing.
    for _ in 0..4 {
        settle(&mut harness);
    }
    std::thread::sleep(std::time::Duration::from_secs(3));
    settle(&mut harness);
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(screen.contains("got:."), "{screen}");
    term(&mut harness).pane.send("ask\r");
    settle(&mut harness);
    assert!(harness.state().clipboard_ask.is_some(), "no second question");
    harness.state_mut().answer_clipboard(Some("hi".into()));
    settle(&mut harness);
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(screen.contains("got:aGk=."), "{screen}");
}

/// A paste of several lines opens the "Paste" window first: Cancel sends
/// nothing; the edited text is what Paste sends. One line pastes at once.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn a_paste_of_several_lines_is_shown_first() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().appearance.shell = Some("bash".into());
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    // Bash would hold a bracketed paste until Enter.
    term(&mut harness).pane.send("bind 'set enable-bracketed-paste off'; clear\r");
    settle(&mut harness);
    let text = "echo one-$((40+1))\necho two-$((40+2))\necho three-$((40+3))\n";
    harness.event(egui::Event::Paste(text.into()));
    settle(&mut harness);
    assert!(harness.state().paste_ask.is_some(), "no Paste window");
    save(&mut harness, &dir, "03h-paste-lines");
    // A drag over the window's text selects nothing in the pane behind.
    let field = harness.get_by_role(egui::accesskit::Role::MultilineTextInput).rect();
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let from = field.left_top() + egui::vec2(4.0, 6.0);
    let to = field.right_bottom() - egui::vec2(4.0, 4.0);
    harness.hover_at(from);
    harness.event(button(from, true));
    harness.run_steps(2);
    for step in 1..=4 {
        harness.event(egui::Event::PointerMoved(from.lerp(to, step as f32 / 4.0)));
        harness.run_steps(2);
    }
    harness.event(button(to, false));
    settle(&mut harness);
    let selected = term(&mut harness).pane.with_screen(|s| s.selection_text());
    assert_eq!(selected, None, "the drag in the Paste window selected in the pane");
    save(&mut harness, &dir, "03i-paste-drag");
    harness.get_by_label("Cancel").click();
    settle(&mut harness);
    assert!(harness.state().paste_ask.is_none());
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(!screen.contains("one-41"), "{screen}");

    harness.event(egui::Event::Paste(text.into()));
    settle(&mut harness);
    if let Some(ask) = &mut harness.state_mut().paste_ask {
        ask.text = ask.text.replace("two", "TWO");
    }
    harness.get_by_label("Paste").click();
    for _ in 0..4 {
        settle(&mut harness);
    }
    assert!(harness.state().paste_ask.is_none());
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(screen.contains("one-41") && screen.contains("TWO-42"), "{screen}");
    assert!(screen.contains("three-43"), "{screen}");

    // One line goes straight in.
    harness.event(egui::Event::Paste("echo single-$((5+5))\n".into()));
    for _ in 0..4 {
        settle(&mut harness);
    }
    assert!(harness.state().paste_ask.is_none());
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(screen.contains("single-10"), "{screen}");
}

/// `[keys]` in the window: F2 opens a tab, Ctrl+Shift+T is freed (no tab),
/// and the menu shows F2 for "New tab".
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn custom_keys_run_commands() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let keys = [("F2", "new-tab"), ("Ctrl+Shift+T", "none")];
    let keys = keys.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    harness.state_mut().keymap = crate::keymap::Keymap::new(false, &keys).0;
    let tabs = harness.state().tabs.len();
    harness.key_press(Key::F2);
    settle(&mut harness);
    assert_eq!(harness.state().tabs.len(), tabs + 1, "F2 opened no tab");
    let ctrl_shift =
        egui::Modifiers { ctrl: true, shift: true, command: true, ..Default::default() };
    harness.key_press_modifiers(ctrl_shift, Key::T);
    settle(&mut harness);
    assert_eq!(harness.state().tabs.len(), tabs + 1, "a freed key opened a tab");
    // Ctrl+Shift+C reaches the window as a Copy event; given to new-tab it
    // opens one.
    let keys = [("Ctrl+Shift+C", "new-tab"), ("F2", "new-tab")];
    let keys = keys.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    harness.state_mut().keymap = crate::keymap::Keymap::new(false, &keys).0;
    harness.event_modifiers(egui::Event::Copy, ctrl_shift);
    settle(&mut harness);
    assert_eq!(harness.state().tabs.len(), tabs + 2, "Copy did not run new-tab");
    harness.get_by_label("Session").click();
    settle(&mut harness);
    save(&mut harness, &dir, "30-custom-keys");
    harness.key_press(Key::Escape);
    settle(&mut harness);

    // Settings ▸ Keyboard shortcuts lists them, the changed ones with Reset
    // (not saved here: Save would write the sample profile file).
    harness.state_mut().keys = keys;
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::Appearance);
    settle(&mut harness);
    harness.get_by_label_contains("Keyboard shortcuts").click();
    settle(&mut harness);
    assert!(harness.query_by_label("Ctrl+Shift+C").is_some(), "the user's keys for New tab");
    assert!(harness.query_by_label("Split pane side by side").is_some(), "every command listed");
    save(&mut harness, &dir, "31-settings-keys");
    // New tab and Copy (whose key New tab took) are both changed.
    for _ in 0..4 {
        let Some(reset) = harness.query_all_by_label("Reset").next() else { break };
        reset.click();
        settle(&mut harness);
    }
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert!(form.keys.is_empty(), "Reset left {:?}", form.keys);
    // Click New tab's keys and press F6: taken, Ctrl+Shift+T freed, and the
    // window's own F6/Esc handling stays out of the way meanwhile.
    let tabs = harness.state().tabs.len();
    harness.get_by_label("Ctrl+Shift+T").click();
    settle(&mut harness);
    assert!(harness.query_by_label_contains("Press keys").is_some());
    save(&mut harness, &dir, "31b-settings-keys-recording");
    harness.key_press_modifiers(ctrl_shift, Key::T);
    settle(&mut harness);
    assert_eq!(harness.state().tabs.len(), tabs, "the keys pressed opened a tab");
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!(form.taking.map(|(id, _)| id), None, "New tab's own keys need no asking");
    harness.get_by_label("Ctrl+Shift+T").click();
    settle(&mut harness);
    harness.key_press(Key::F6);
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!(form.keys.get("F6").map(String::as_str), Some("new-tab"), "{:?}", form.keys);
    assert_eq!(form.keys.get("Ctrl+Shift+T").map(String::as_str), Some("none"));
    // Taking Copy's keys asks first.
    harness.get_by_label("F6").click();
    settle(&mut harness);
    harness.event_modifiers(egui::Event::Copy, ctrl_shift);
    settle(&mut harness);
    assert!(harness.query_by_label_contains("give it to New tab?").is_some());
    save(&mut harness, &dir, "31c-settings-keys-conflict");
    harness.get_by_label("Take it").click();
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!(form.keys.get("Ctrl+Shift+C").map(String::as_str), Some("new-tab"));
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(harness.state().appearance_window.is_none(), "Esc closes Settings when not recording");
}

/// The focused pane.
fn term<'a>(harness: &'a mut Harness<'_, App>) -> &'a mut crate::window::Term {
    harness.state_mut().tabs.current_mut().and_then(|tab| tab.item.focused_mut()).unwrap()
}

/// Miftah in a real pane: at the `Password:` prompt of `su - postgres` the
/// saved password of postgres is offered, Enter types it without it ever
/// showing, and a refused one is offered for forgetting.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn miftah_fills_a_saved_password() {
    use std::sync::Arc;
    use wharfterm_core::secrets::{MemoryStore, Secret, SecretKind, SecretStore};

    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    // The fakes below are bash (`read -p` reads from a coprocess in zsh).
    harness.state_mut().appearance.shell = Some("bash".into());
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    let store = Arc::new(MemoryStore::new());
    let key = "miftah:postgres@box";
    store.set(key, SecretKind::Password, Secret::new("s3cret")).unwrap();
    // A stand-in for su: reads a password without echo, says if it was right.
    let fake = "PS1='tester@box:~$ '; su() { read -rs -p 'Password: ' p; echo; \
                if [ \"$p\" = s3cret ]; then echo welcome-postgres; PS1='postgres@box:~$ '; \
                else echo 'su: Authentication failure'; fi; }; clear\r";
    term(&mut harness).pane.send(fake);
    term(&mut harness).miftah = crate::miftah_watch::Watch::new(store.clone(), || {});
    settle(&mut harness);

    let su = |harness: &mut Harness<'_, App>| {
        term(harness).pane.send("su - postgres");
        settle(harness);
        harness.key_press(Key::Enter);
        settle(harness);
    };
    su(&mut harness);
    // Saved, but never used in this session: Enter would not fill it. The
    // label says so, and Shift+Enter allows it here.
    let label = term(&mut harness).miftah.label();
    assert_eq!(label, Some(crate::miftah_watch::Label::Elsewhere("postgres @ box".into())));
    save(&mut harness, &dir, "28g-miftah-elsewhere");
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Enter);
    settle(&mut harness);
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(!screen.contains("Authentication failure"), "Shift+Enter was sent on: {screen}");
    let label = term(&mut harness).miftah.label();
    assert_eq!(label, Some(crate::miftah_watch::Label::Ready("postgres @ box".into())));
    save(&mut harness, &dir, "28-miftah");
    harness.key_press(Key::Enter);
    settle(&mut harness);
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(screen.contains("welcome-postgres"), "{screen}");
    assert!(!screen.contains("s3cret"), "the password showed: {screen}");
    // The status bar shows who the user became.
    // (The shell's own prompt may have been seen before PS1 changed.)
    let trail = term(&mut harness).miftah.trail().text().unwrap_or_default();
    assert!(trail.ends_with("tester@box → postgres@box"), "{trail}");
    save(&mut harness, &dir, "28e-miftah-trail");
    // A reconnect (what it does to Miftah) and a fresh login prompt: Wharfterm
    // walks back to postgres by itself, password filled.
    term(&mut harness).miftah.reset();
    assert!(term(&mut harness).miftah.restoring());
    term(&mut harness).pane.send("PS1='tester@box:~$ '\r");
    for _ in 0..4 {
        settle(&mut harness);
    }
    assert!(!term(&mut harness).miftah.restoring(), "{:?}", term(&mut harness).miftah.notice);
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert_eq!(screen.matches("welcome-postgres").count(), 2, "{screen}");
    assert!(!screen.contains("s3cret"), "{screen}");
    let trail = term(&mut harness).miftah.trail().text().unwrap_or_default();
    assert!(trail.ends_with("tester@box → postgres@box"), "{trail}");
    save(&mut harness, &dir, "28f-miftah-restored");
    // Back to tester (as `exit` would): the trail goes with it.
    term(&mut harness).pane.send("PS1='tester@box:~$ '\r");
    settle(&mut harness);
    let trail = term(&mut harness).miftah.trail().text().unwrap_or_default();
    assert!(!trail.contains("postgres"), "{trail}");

    // The saved password is now wrong: forgetting it is offered.
    store.set(key, SecretKind::Password, Secret::new("old")).unwrap();
    su(&mut harness);
    harness.key_press(Key::Enter);
    settle(&mut harness);
    let notice = term(&mut harness).miftah.notice.clone();
    assert!(matches!(notice, Some(crate::miftah_watch::Notice::Refused(_))), "{notice:?}");
    save(&mut harness, &dir, "28b-miftah-refused");
    harness.key_press(Key::Escape);

    // A "password prompt" that shows what is typed: one character goes,
    // is erased, and the rest never does.
    store.set("miftah:tester@box", SecretKind::Password, Secret::new("zz-secret")).unwrap();
    term(&mut harness).pane.send("sudo() { read -r -p 'Password: ' p; echo \"got-$p\"; }\r");
    settle(&mut harness);
    term(&mut harness).pane.send("sudo ls");
    settle(&mut harness);
    harness.key_press(Key::Enter);
    settle(&mut harness);
    harness.key_press_modifiers(egui::Modifiers::SHIFT, Key::Enter);
    settle(&mut harness);
    let label = term(&mut harness).miftah.label();
    assert_eq!(label, Some(crate::miftah_watch::Label::Ready("tester @ box".into())));
    harness.key_press(Key::Enter);
    settle(&mut harness);
    let notice = term(&mut harness).miftah.notice.clone();
    assert!(matches!(notice, Some(crate::miftah_watch::Notice::Echoed(_))), "{notice:?}");
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(!screen.contains("zz-secret") && !screen.contains("got-z"), "{screen}");
    assert!(screen.ends_with("Password:"), "the shown character was erased: {screen}");
    assert_eq!(term(&mut harness).miftah.label(), None, "nothing more offered at this prompt");
    save(&mut harness, &dir, "28c-miftah-echoed");

    // Settings lists whose passwords are saved, each with Delete.
    let names =
        ["postgres@db-prod", "root@web-1", "alice_dev@app-prod", "admin@10.0.0.5", "oracle@db-2"];
    harness.state_mut().appearance.miftah.saved = names.map(String::from).to_vec();
    harness.state_mut().run_command(&ctx, Command::MiftahPasswords);
    settle(&mut harness);
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!(form.tab, crate::appearance_edit::Tab::Miftah, "opened on its page");
    assert!(harness.query_by_label("app-prod").is_some(), "hosts in their own column");
    save(&mut harness, &dir, "28d-miftah-settings");
    harness.key_press(Key::Escape);
    settle(&mut harness);

    // passwd: the current password filled, a generated one typed twice and
    // saved once passwd says it worked. (The profile file is not written:
    // it is the sample one in the repository.)
    harness.state_mut().profiles_error = Some("kept out of the test".into());
    term(&mut harness).pane.send("\r"); // ends the echoing prompt above
    term(&mut harness).miftah.notice = None;
    store.set("miftah:tester@box", SecretKind::Password, Secret::new("cur-pw")).unwrap();
    let fake = "passwd() { read -rs -p 'Current password: ' c; echo; \
                if [ \"$c\" != cur-pw ]; then \
                echo 'passwd: Authentication token manipulation error'; return; fi; \
                read -rs -p 'New password: ' n; echo; read -rs -p 'Retype new password: ' r; echo; \
                if [ \"$n\" = \"$r\" ]; then \
                echo \"passwd: password updated successfully (${#n})\"; \
                else echo 'Sorry, passwords do not match.'; fi; }; clear\r";
    term(&mut harness).pane.send(fake);
    settle(&mut harness);
    term(&mut harness).pane.send("passwd");
    settle(&mut harness);
    harness.key_press(Key::Enter);
    settle(&mut harness);
    let label = term(&mut harness).miftah.label();
    assert_eq!(label, Some(crate::miftah_watch::Label::Change("tester @ box".into())));
    save(&mut harness, &dir, "28g-miftah-passwd");
    harness.key_press(Key::Enter);
    for _ in 0..4 {
        settle(&mut harness);
    }
    let notice = term(&mut harness).miftah.notice.clone();
    assert!(matches!(notice, Some(crate::miftah_watch::Notice::Changed(_))), "{notice:?}");
    let screen = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(screen.contains("updated successfully (20)"), "{screen}");
    let new = store.get("miftah:tester@box", SecretKind::Password).unwrap().unwrap();
    assert_ne!(new.expose(), "cur-pw");
    assert!(!screen.contains(new.expose()) && !screen.contains("cur-pw"), "{screen}");
    assert!(harness.state().appearance.miftah.saved.contains(&"tester@box".to_owned()));
    save(&mut harness, &dir, "28h-miftah-passwd-changed");
    harness.key_press(Key::Escape);

    // A French server: su asks "Mot de passe :". The password typed by hand
    // works, Save is clicked, and the next `su root` gets it filled.
    let fake = "su() { read -rs -p 'Mot de passe : ' p; echo; \
                if [ \"$p\" = rootpw ]; then PS1='root@box:~# '; \
                else echo \"su: Échec d'authentification\"; fi; }; clear\r";
    term(&mut harness).pane.send(fake);
    settle(&mut harness);
    let su_root = |harness: &mut Harness<'_, App>| {
        term(harness).pane.send("su root");
        settle(harness);
        harness.key_press(Key::Enter);
        settle(harness);
    };
    su_root(&mut harness);
    assert_eq!(term(&mut harness).miftah.label(), None, "nothing saved for root yet");
    harness.event(egui::Event::Text("rootpw".into()));
    harness.key_press(Key::Enter);
    settle(&mut harness);
    let notice = term(&mut harness).miftah.notice.clone();
    assert!(matches!(notice, Some(crate::miftah_watch::Notice::Save(_, _))), "{notice:?}");
    save(&mut harness, &dir, "28i-miftah-french-save");
    harness.get_by_label("Save").click();
    settle(&mut harness);
    let saved = store.get("miftah:root@box", SecretKind::Password).unwrap();
    assert_eq!(saved, Some(Secret::new("rootpw")));
    term(&mut harness).pane.send("PS1='tester@box:~$ '\r");
    settle(&mut harness);
    su_root(&mut harness);
    let label = term(&mut harness).miftah.label();
    assert_eq!(label, Some(crate::miftah_watch::Label::Ready("root @ box".into())));
    save(&mut harness, &dir, "28j-miftah-french-fill");
    harness.key_press(Key::Enter);
    settle(&mut harness);
    let here = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(here.ends_with("root@box:~#"), "{here}");
    assert!(!here.contains("rootpw"), "{here}");
}

/// Plain output in many colours, like WindTerm: the owner's Debian session
/// and some log lines, printed without colours of their own.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn output_colors() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    let text = r#"Linux app-prod.example 4.19.0-27-amd64 #1 SMP Debian 4.19.316-1 (2024-06-25) x86_64
Last login: Wed Dec 16 12:16:59 2026 from 192.168.50.249
alice_dev@app-prod:~$ su root
Password:
root@app-prod:/home/alice_dev# ls -l
total 86668
-rw-r--r-- 1 alice_dev alice_dev 88745396 Dec 15 11:30 kub.sql
drwxr-xr-x 2 root      root          4096 Dec 16 09:02 backups
root@app-prod:/home/alice_dev# systemctl status nginx
   Active: active (running) since Wed 2026-12-16 09:14:02 CET; 3h ago
2026-12-16 12:20:01 [INFO] backup done: 3.4GiB written to /var/backups/db.gz
2026-12-16 12:20:07 [WARN] disk usage at 91%, retrying cleanup
2026-12-16 12:20:09 [ERROR] connection to 192.168.50.12:5432 refused
- deploy "web-1" ok, deploy "web-2" failed: Permission denied
HTTP/1.1 502 Bad Gateway  request_id=3f2a9c1e-8b7d-4e21-9a0f-6c5d4b3a2e10
    link/ether 00:1a:2b:3c:4d:5e brd ff:ff:ff:ff:ff:ff
    inet6 fe80::a00:27ff:fe4e:66a1/64 scope link
fd3beea Zoom terminal text with Ctrl+mouse wheel
passwd: password updated successfully"#;
    let quoted = text.replace('\'', "'\\''");
    let term = harness.state_mut().tabs.current_mut().and_then(|t| t.item.focused_mut()).unwrap();
    term.pane.send(format!("clear; printf '%s\\n' '{quoted}'\r"));
    settle(&mut harness);
    term_text_check(&mut harness);
    save(&mut harness, &dir, "29-output-colors");

    // Settings: each kind's colour with an example, a sample, the user's words.
    let scheme = &mut harness.state_mut().appearance.colorize;
    scheme.colors.insert(Kind::Number, "#ff79c6".parse().unwrap());
    scheme.good.push("healthy".into());
    harness.state_mut().run_command(&ctx, Command::Appearance);
    settle(&mut harness);
    harness.get_by_label_contains("Output colours").click();
    settle(&mut harness);
    assert!(harness.query_by_label("Never coloured").is_some(), "the editor opened");
    assert!(harness.query_by_label_contains("Authentication failure").is_some(), "sample");
    let form = &harness.state().appearance_window.as_ref().unwrap().0;
    assert_eq!(form.words.good, "healthy");
    save(&mut harness, &dir, "29b-output-colors-settings");
    harness.state_mut().appearance_window = None;
}

fn term_text_check(harness: &mut Harness<'_, App>) {
    let term = harness.state_mut().tabs.current_mut().and_then(|t| t.item.focused_mut()).unwrap();
    let screen = term.pane.with_screen(|s| s.text());
    assert!(screen.contains("password updated successfully"), "{screen}");
}

/// The Tunnels window: empty, the form of each kind, a tunnel made and
/// changed with the mouse, and a list with every state.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn tunnels_are_made_and_listed() {
    use crate::tunnel_form::Kind as TunnelKind;
    use crate::tunnel_manager::State;
    use std::time::Instant;

    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        // Quick enough for a double click.
        .with_step_dt(0.05)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    // The sample profile file stays as it is.
    harness.state_mut().profiles_error = Some("not written by tests".into());

    // A tunnel is one of the kinds in the New session window.
    let toolbar = format!("{}  Tunnels", icon::SUBWAY);
    assert!(harness.query_by_label(&toolbar).is_none(), "no button of its own");
    let pill = format!("{}  SSH tunnel", icon::SUBWAY);
    harness.get_by_label(&format!("{}  New session", icon::FILE_PLUS)).click();
    settle(&mut harness);
    harness.state_mut().form.as_mut().expect("the form opened").0.name = "kept".into();
    harness.get_by_label(&pill).click();
    settle(&mut harness);
    assert!(harness.state().form.is_none(), "the tunnel form took its place");
    harness.state_mut().tunnel_window.form.as_mut().unwrap().port = "77".into();
    // To another kind and back: nothing filled in is lost.
    harness.get_by_label(&format!("{}  Serial", crate::style::Kind::Serial.icon())).click();
    settle(&mut harness);
    let form = harness.state().form.as_ref().map(|(form, _)| (form.name.clone(), form.kind));
    assert_eq!(form, Some(("kept".into(), crate::profile_form::Kind::Serial)));
    assert!(harness.state().tunnel_window.form.is_none());
    save(&mut harness, &dir, "37a-new-session-kinds");
    harness.get_by_label(&pill).click();
    settle(&mut harness);
    assert_eq!(harness.state().tunnel_window.form.as_ref().unwrap().port, "77");
    harness.key_press(Key::Escape);
    settle(&mut harness);
    let app = harness.state();
    assert!(app.form.is_none() && app.tunnel_window.form.is_none() && app.form_aside.is_none());

    harness.state_mut().tunnel_window.open = true;
    settle(&mut harness);
    save(&mut harness, &dir, "37-tunnels-empty");
    harness.get_by_label("Local").click();
    settle(&mut harness);
    let form = harness.state_mut().tunnel_window.form.as_mut().expect("the form opened");
    assert!(form.port.is_empty(), "a closed form is forgotten");
    assert_eq!(form.profile.as_deref(), Some("web-1"));
    (form.port, form.host, form.host_port) = ("5432".into(), "db.internal".into(), "5432".into());
    settle(&mut harness);
    save(&mut harness, &dir, "37b-tunnel-local");
    // A key for each host.
    harness.get_by_label("Use another key file").click();
    settle(&mut harness);
    harness.get_by_label("This host needs a key or password").click();
    settle(&mut harness);
    harness.get_by_label("Use a key file").click();
    settle(&mut harness);
    let form = harness.state_mut().tunnel_window.form.as_mut().unwrap();
    assert!(form.use_key && form.host_login && form.host_use_key);
    assert_eq!(form.host, "db.internal", "a host typed before stays");
    (form.key, form.host_key) = ("~/.ssh/bastion".into(), "~/.ssh/database".into());
    form.host_user = "dba".into();
    settle(&mut harness);
    save(&mut harness, &dir, "37e-tunnel-two-keys");
    let browse = format!("{}  Browse", icon::FOLDER_OPEN);
    assert_eq!(harness.query_all_by_label(&browse).count(), 2, "one for each host");
    // The list behind has such a card too; the form is drawn last.
    harness.query_all_by_label("Remote").last().unwrap().click();
    settle(&mut harness);
    let form = harness.state_mut().tunnel_window.form.as_mut().unwrap();
    assert_eq!(form.kind, TunnelKind::Remote);
    (form.port, form.host, form.host_port) = ("9000".into(), "localhost".into(), "3000".into());
    form.bind = "0.0.0.0".into();
    settle(&mut harness);
    save(&mut harness, &dir, "37c-tunnel-remote");
    // The list behind has such a card too; the form is drawn last.
    harness.query_all_by_label("Dynamic (SOCKS)").last().unwrap().click();
    let form = harness.state_mut().tunnel_window.form.as_mut().unwrap();
    (form.port, form.bind, form.profile) = ("1080".into(), "localhost".into(), None);
    form.use_key = false;
    settle(&mut harness);
    harness.get_by_label("Save").click();
    settle(&mut harness);
    let form = harness.state().tunnel_window.form.as_ref().expect("no server: not saved");
    assert!(form.error.as_deref().is_some_and(|e| e.starts_with("Which SSH server?")));
    harness.state_mut().appearance.theme = ThemeChoice::Light;
    settle(&mut harness);
    save(&mut harness, &dir, "37d-tunnel-dynamic-light");
    harness.state_mut().appearance.theme = ThemeChoice::Dark;
    harness.state_mut().tunnel_window.form.as_mut().unwrap().ssh_host = "ops@gate".into();
    settle(&mut harness);
    harness.get_by_label("Save").click();
    settle(&mut harness);
    assert!(harness.state().tunnel_window.form.is_none(), "saved");
    assert_eq!(harness.state().tunnels[0].name, "Proxy via gate");

    // Delete asks first.
    harness.get_by_label(icon::TRASH).click();
    settle(&mut harness);
    assert_eq!(harness.state().tunnels.len(), 1);
    harness.get_by_label("Delete").click();
    settle(&mut harness);
    assert!(harness.state().tunnels.is_empty(), "deleted after the yes");

    let text = "[[tunnel]]\nname = \"Database\"\nforward = \"-L 5432:db.internal:5432\"\n\
                profile = \"web-1\"\nstart = true\n\
                [[tunnel]]\nname = \"Show my dev server\"\nforward = \"-R 9000:localhost:3000\"\n\
                profile = \"staging\"\n\
                [[tunnel]]\nname = \"Browse from the office\"\nforward = \"-D 1080\"\nhost = \"gate\"\n\
                [[tunnel]]\nname = \"Grafana\"\nforward = \"-L 3000:localhost:3000\"\n\
                profile = \"db-primary\"\n";
    let app = harness.state_mut();
    app.tunnels = wharfterm_core::ProfileFile::parse(text).unwrap().tunnels;
    let (now, minutes) = (Instant::now(), Duration::from_secs(754));
    let (on, traffic) = ("127.0.0.1:5432".into(), Default::default());
    let since = now.checked_sub(minutes).unwrap_or(now);
    app.tunnel_manager.pretend("Database", State::Running { on, traffic, since });
    let (why, at) = ("Connection reset by the server".into(), now + Duration::from_secs(20));
    app.tunnel_manager.pretend("Show my dev server", State::Waiting { why, at });
    let why = "Port 1080 is already used by another program on this computer";
    app.tunnel_manager.pretend("Browse from the office", State::Failed(why.into()));
    settle(&mut harness);
    save(&mut harness, &dir, "38-tunnels");
    // A double click on a tunnel edits it.
    let at = harness.get_by_label("Grafana").rect().center();
    harness.hover_at(at);
    for pressed in [true, false, true, false] {
        harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(1);
    }
    settle(&mut harness);
    let form = harness.state().tunnel_window.form.as_ref().expect("double click edits");
    assert_eq!(form.editing.as_deref(), Some("Grafana"));
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(harness.state().tunnel_window.form.is_none(), "Esc closes the form first");
    assert!(harness.state().tunnel_window.open, "and only the form");
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(!harness.state().tunnel_window.open);
}

/// Making a key, the setting, and what the status bar says. The last needs a
/// server: `WHARFTERM_SSHD` and `WHARFTERM_SSHD_KEY` as for `real_openssh`, with the
/// server in `~/.ssh/known_hosts` of `HOME`.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn post_quantum() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    harness.state_mut().profiles_error = Some("not written by tests".into());

    let mut form = crate::keygen_view::Form::new();
    let key = std::env::temp_dir().join(format!("wharfterm-shot-key-{}", std::process::id()));
    form.set_file(&key);
    harness.state_mut().keygen_window = Some(form);
    settle(&mut harness);
    save(&mut harness, &dir, "38-new-ssh-key");
    harness.get_by_label(&format!("{}  Create key", icon::KEY)).click();
    settle(&mut harness);
    save(&mut harness, &dir, "38b-ssh-key-made");
    assert!(key.exists());
    let _ = std::fs::remove_file(key.with_extension("pub"));
    std::fs::remove_file(&key).unwrap();
    harness.get_by_label("Close").click();
    settle(&mut harness);
    assert!(harness.state().keygen_window.is_none());

    let mut form = crate::profile_form::Form::new("");
    form.page = crate::profile_form::Page::Connection;
    form.post_quantum_only = true;
    harness.state_mut().form = Some((form, None));
    settle(&mut harness);
    save(&mut harness, &dir, "38c-post-quantum-only");
    harness.state_mut().form = None;

    let Ok(place) = std::env::var("WHARFTERM_SSHD") else { return };
    let (user, port) = place.split_once('@').unwrap();
    let mut target = Target::ssh("127.0.0.1", port.parse().unwrap(), Some(user.into()));
    if let Target::Ssh { key, post_quantum_only, .. } = &mut target {
        *key = Some(std::env::var("WHARFTERM_SSHD_KEY").unwrap());
        *post_quantum_only = std::env::var_os("WHARFTERM_SSHD_STRICT").is_some();
    }
    let ctx = harness.ctx.clone();
    let origin = Origin::Quick { text: "ssh".into(), target };
    harness.state_mut().open(&ctx, origin, Place::NewTab);
    settle(&mut harness);
    settle(&mut harness);
    let label = format!("{}  Post-quantum", icon::SHIELD_CHECK);
    harness.get_by_label(&label).hover();
    settle(&mut harness);
    save(&mut harness, &dir, "38d-post-quantum-session");
}

/// Mosh in the form and, with `WHARFTERM_SSHD=user@port`, `WHARFTERM_SSHD_KEY` and
/// a `mosh-server` there (`WHARFTERM_SSHD_MOSH=1`), a shell that waits out a
/// server that is silent, with its files over SSH beside it.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn mosh_sessions() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    harness.state_mut().profiles_error = Some("not written by tests".into());
    let mut form = crate::profile_form::Form::new("");
    form.page = crate::profile_form::Page::Connection;
    harness.state_mut().form = Some((form, None));
    settle(&mut harness);
    harness.get_by_label("Run the shell over Mosh").click();
    settle(&mut harness);
    assert!(harness.state().form.as_ref().unwrap().0.mosh);
    save(&mut harness, &dir, "39-mosh-form");
    harness.state_mut().form = None;

    if std::env::var_os("WHARFTERM_SSHD_MOSH").is_none() {
        return;
    }
    let place = std::env::var("WHARFTERM_SSHD").unwrap();
    let (user, port) = place.split_once('@').unwrap();
    let mut target = Target::ssh("127.0.0.1", port.parse().unwrap(), Some(user.into()));
    if let Target::Ssh { key, mosh, .. } = &mut target {
        *key = Some(std::env::var("WHARFTERM_SSHD_KEY").unwrap());
        *mosh = true;
    }
    let ctx = harness.ctx.clone();
    harness.state_mut().open(&ctx, Origin::Quick { text: "mosh".into(), target }, Place::NewTab);
    // Until `done`, at most `seconds`.
    let wait = |harness: &mut Harness<'_, App>, seconds: u64, done: &dyn Fn(&App) -> bool| {
        let end = std::time::Instant::now() + Duration::from_secs(seconds);
        while !done(harness.state()) {
            assert!(std::time::Instant::now() < end, "never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let term =
        |app: &App| app.tabs.current().and_then(|tab| tab.item.focused()).map(|term| term.id);
    let text = |app: &App| {
        let term = app.tabs.current().and_then(|tab| tab.item.focused());
        term.map(|term| term.pane.with_screen(|screen| screen.text())).unwrap_or_default()
    };
    let silent = |app: &App| {
        let term = app.tabs.current().and_then(|tab| tab.item.focused());
        term.and_then(|term| term.tunnels.mosh.as_ref()).unwrap().silent_for()
    };
    wait(&mut harness, 15, &|app| text(app).contains('$'));
    self::term(&mut harness).pane.send("echo pid=$PPID=; seq 5\r");
    wait(&mut harness, 5, &|app| text(app).contains("\n5"));
    settle(&mut harness);
    save(&mut harness, &dir, "39b-mosh-session");
    let id = term(harness.state()).unwrap();
    let files = |app: &App| app.sftp.get(&id).is_some_and(|hosts| hosts.shown().is_ready());
    wait(&mut harness, 10, &files);

    let shown = text(harness.state());
    let pid = shown.split("pid=").nth(2).and_then(|rest| rest.split('=').next()).unwrap();
    let signal = |name: &str| {
        let sent = std::process::Command::new("kill").args([name, pid]).status().unwrap();
        assert!(sent.success());
    };
    // Longer than it takes to try another local port.
    signal("-STOP");
    wait(&mut harness, 20, &|app| silent(app) > Duration::from_secs(12));
    self::term(&mut harness).pane.send("echo back$((40+2))\r");
    settle(&mut harness);
    save(&mut harness, &dir, "39c-mosh-silent");
    signal("-CONT");
    wait(&mut harness, 10, &|app| text(app).contains("back42"));
    assert_eq!(text(harness.state()).matches("back42").count(), 1, "run once");
    self::term(&mut harness).pane.send("exit\r");
    let closed = |app: &App| {
        let term = app.tabs.current().and_then(|tab| tab.item.focused());
        term.is_none_or(|term| term.id != id || term.pane.closed().is_some())
    };
    wait(&mut harness, 5, &closed);
}

/// The SSH connection of the focused pane.
fn term_connection(
    harness: &mut Harness<'_, App>,
) -> std::sync::Arc<wharfterm_core::transport::ssh::Connection> {
    term(harness).tunnels.connection.clone().expect("a connection")
}

/// The pages for a desktop, and with `WHARFTERM_VNC` and `WHARFTERM_RDP`
/// (`host:port`; the password in `WHARFTERM_DESKTOP_PASSWORD`, the user of RDP
/// in `WHARFTERM_RDP_USER`) real ones: the questions, typing, the mouse, the
/// sizes, full screen and the end. Set `WHARFTERM_CONFIG_DIR` too: an accepted
/// certificate is kept there.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn remote_desktops() {
    use crate::profile_form::{Form, Kind, Page};

    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    harness.state_mut().profiles_error = Some("not written by tests".into());
    for (kind, page, name) in [
        (Kind::Rdp, Page::General, "42-rdp-form"),
        (Kind::Vnc, Page::General, "42b-vnc-form"),
        (Kind::Vnc, Page::Connection, "42c-vnc-way"),
    ] {
        let mut form = Form::new("");
        (form.kind, form.page) = (kind, page);
        harness.state_mut().form = Some((form, None));
        settle(&mut harness);
        save(&mut harness, &dir, name);
    }
    harness.state_mut().form = None;

    let var = |name: &str| std::env::var(name).ok();
    let password = var("WHARFTERM_DESKTOP_PASSWORD").unwrap_or_default();
    let ctx = harness.ctx.clone();
    let until = |harness: &mut Harness<'_, App>, what: &str, done: &dyn Fn(&App) -> bool| {
        for _ in 0..300 {
            harness.run_steps(2);
            if done(harness.state()) {
                harness.run_steps(4);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("not in time: {what}; {:?}", harness.state().notice);
    };
    let desktop =
        |app: &App| app.tabs.current().and_then(|t| t.item.focused()).and_then(|t| t.desktop());
    let pane_sized = |app: &App| {
        desktop(app).is_some_and(|desktop| {
            let width = desktop.frame().width as f32;
            (width - app.area.w).abs() < 20.0
        })
    };
    // How much of the picture is lit: more than nothing.
    let lit = |app: &App| {
        desktop(app).is_some_and(|desktop| {
            let frame = desktop.frame();
            frame.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 200).count() > 2000
        })
    };
    let answer = |harness: &mut Harness<'_, App>, wrong_first: bool| {
        until(harness, "the password is asked", &|app| app.dialog.is_some());
        if wrong_first {
            harness.state_mut().dialog.as_mut().unwrap().typed = "wrong".into();
            harness.get_by_label("OK").click();
            harness.run_steps(3);
            until(harness, "it is asked again", &|app| app.dialog.is_some());
        }
        harness.state_mut().dialog.as_mut().unwrap().typed = password.clone();
        harness.get_by_label("OK").click();
        harness.run_steps(3);
    };
    // Where there is a keychain, saving the password is offered first.
    let picture = |harness: &mut Harness<'_, App>| {
        until(harness, "the picture", &|app| app.dialog.is_some() || lit(app));
        if harness.state().dialog.is_some() {
            harness.get_by_label("No").click();
            harness.run_steps(3);
        }
        until(harness, "the picture", &lit);
    };
    let type_line = |harness: &mut Harness<'_, App>, text: &str| {
        for c in text.chars() {
            harness.event(egui::Event::Text(c.to_string()));
        }
        harness.run_steps(2);
        harness.key_press(Key::Enter);
        harness.run_steps(2);
    };
    // Letters of other keyboards, in a terminal that knows them.
    let letters = |harness: &mut Harness<'_, App>, name: &str| {
        let read = format!("LANG=C.UTF-8 xterm -u8 -e 'head -1 > /tmp/wharfterm-letters-{name}'");
        type_line(harness, &read);
        settle(harness);
        type_line(harness, "\u{e9}t\u{e9} \u{416} \u{645}\u{631}\u{62d}\u{628}\u{627} \u{20ac}");
        settle(harness);
    };
    // Both ways, where the far side has `xclip`: what is pasted there is in
    // `/tmp/wharfterm-pasted-...` after the test.
    let clipboard = |harness: &mut Harness<'_, App>, name: &str| {
        harness.event(egui::Event::Paste(format!("to {name} \u{645}\u{631}\u{62d}\u{628}\u{627}")));
        settle(harness);
        harness.key_press(Key::Enter);
        type_line(harness, &format!("clear; xclip -o -sel c > /tmp/wharfterm-pasted-{name}"));
        settle(harness);
        type_line(harness, &format!("printf 'from {name}' | xclip -sel c"));
        let from = format!("from {name}");
        until(harness, "what was copied there", &|app| {
            let term = app.tabs.current().and_then(|tab| tab.item.focused());
            term.is_some_and(|term| term.view.copied_there() == Some(from.as_str()))
        });
    };
    let click = |harness: &mut Harness<'_, App>, pos: egui::Pos2| {
        harness.event(egui::Event::PointerMoved(pos));
        harness.run_steps(2);
        for pressed in [true, false] {
            let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
            harness.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
            harness.run_steps(2);
        }
    };

    if let Some(place) = var("WHARFTERM_VNC") {
        harness.state_mut().quick_connect(&ctx, format!("vnc {place}"));
        answer(&mut harness, true);
        picture(&mut harness);
        settle(&mut harness);
        save(&mut harness, &dir, "43-vnc");
        // Into the terminal there.
        let pane = harness.state().area;
        let middle = egui::pos2(pane.x + pane.w * 0.45, pane.y + pane.h * 0.3);
        click(&mut harness, middle);
        type_line(&mut harness, "clear; echo Typed-$((40+2)) > /tmp/wharfterm-vnc");
        letters(&mut harness, "vnc");
        clipboard(&mut harness, "vnc");
        harness.get_by_label("Actual size").click();
        settle(&mut harness);
        save(&mut harness, &dir, "43b-vnc-actual");
        harness.get_by_label("Match pane").click();
        until(&mut harness, "it took the size of the pane", &pane_sized);
        settle(&mut harness);
        save(&mut harness, &dir, "43c-vnc-follow");
        let full = |harness: &Harness<'_, App>| harness.state().full_screen;
        harness.get_by_label_contains("Full screen").click();
        settle(&mut harness);
        assert!(full(&harness));
        save(&mut harness, &dir, "43d-vnc-full");
        harness.get_by_label_contains("Leave full screen").click();
        settle(&mut harness);
        assert!(!full(&harness));
    }

    // The same through an SSH server, whose key and address `~/.ssh` knows.
    if let (Some(place), Some(jump)) = (var("WHARFTERM_VNC"), var("WHARFTERM_DESKTOP_JUMP")) {
        let (host, port) = place.rsplit_once(':').unwrap();
        let (host, port, jump) = (host.to_owned(), port.parse().unwrap(), Some(jump));
        let target = Target::Vnc { host, port, jump, proxy: None };
        let origin = Origin::Quick { text: "vnc behind ssh".into(), target };
        harness.state_mut().open(&ctx, origin, Place::NewTab);
        answer(&mut harness, false);
        picture(&mut harness);
        let app = harness.state();
        let term = app.tabs.current().and_then(|tab| tab.item.focused()).unwrap();
        assert!(term.tunnels.connection.is_some());
        settle(&mut harness);
        save(&mut harness, &dir, "43e-vnc-through-ssh");
        // The server goes: the pane says so, and is asked to come back.
        let connection = term_connection(&mut harness);
        runtime.block_on(connection.closer());
        until(&mut harness, "the loss is noticed", &|app| {
            let term = app.tabs.current().and_then(|tab| tab.item.focused());
            term.is_some_and(|term| term.dropped.is_some() && term.desktop().is_none())
        });
        settle(&mut harness);
        save(&mut harness, &dir, "43f-vnc-lost");
    }

    let Some(place) = var("WHARFTERM_RDP") else { return };
    let user = var("WHARFTERM_RDP_USER").unwrap();
    let tabs = harness.state().tabs.len();
    harness.state_mut().quick_connect(&ctx, format!("rdp {user}@{place}"));
    answer(&mut harness, false);
    until(&mut harness, "the certificate is asked about", &|app| app.dialog.is_some());
    save(&mut harness, &dir, "44-rdp-certificate");
    harness.get_by_label("Yes").click();
    harness.run_steps(3);
    picture(&mut harness);
    let pane = harness.state().area;
    until(&mut harness, "it took the size of the pane", &pane_sized);
    settle(&mut harness);
    save(&mut harness, &dir, "44b-rdp");
    click(&mut harness, egui::pos2(pane.x + 250.0, pane.y + 200.0));
    type_line(&mut harness, "clear; echo Typed-$((40+2)) > /tmp/wharfterm-rdp");
    letters(&mut harness, "rdp");
    clipboard(&mut harness, "rdp");
    save(&mut harness, &dir, "44c-rdp-typed");
    assert_eq!(harness.state().tabs.len(), tabs + 1);
}

/// The lock hides everything, lets nothing through to the shell, and goes
/// away with the right password only.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn the_lock_screen() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    harness.state_mut().profiles_error = Some("not written by tests".into());
    let ctx = harness.ctx.clone();
    harness.state_mut().open(&ctx, Origin::LocalShell, Place::NewTab);
    settle(&mut harness);

    // Without a password the shortcut leads to the page that sets one.
    let ctrl_shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    harness.key_press_modifiers(ctrl_shift, egui::Key::L);
    settle(&mut harness);
    assert!(!harness.state().guard.is_locked());
    save(&mut harness, &dir, "39-lock-settings-off");
    harness.get_by_label("Lock Wharfterm with a password").click();
    settle(&mut harness);
    save(&mut harness, &dir, "39b-lock-settings");
    harness.get_by_label("Cancel").click();
    settle(&mut harness);

    harness.state_mut().guard.settings.set_password("harbor").unwrap();
    harness.key_press_modifiers(ctrl_shift, egui::Key::L);
    settle(&mut harness);
    assert!(harness.state().guard.is_locked());
    assert!(harness.query_by_label_contains("Sessions").is_none());
    save(&mut harness, &dir, "39c-locked");

    let attempt = |harness: &mut Harness<'_, App>, text: &str| {
        harness.event(egui::Event::Text(text.into()));
        harness.run_steps(2);
        harness.key_press(egui::Key::Enter);
        for _ in 0..100 {
            harness.run_steps(2);
            std::thread::sleep(Duration::from_millis(50));
            if harness.query_by_label("Checking...").is_none() {
                break;
            }
        }
        harness.run_steps(3);
    };
    attempt(&mut harness, "echo intruder");
    assert!(harness.state().guard.is_locked());
    save(&mut harness, &dir, "39d-wrong-password");
    attempt(&mut harness, "harbor");
    assert!(!harness.state().guard.is_locked());
    settle(&mut harness);
    save(&mut harness, &dir, "39e-unlocked");
    let text = term(&mut harness).pane.with_screen(|s| s.text());
    assert!(!text.contains("intruder") && !text.contains("harbor"), "{text}");

    // Locked again, undo does not bring the password back.
    harness.key_press_modifiers(ctrl_shift, egui::Key::L);
    settle(&mut harness);
    assert!(harness.state().guard.is_locked());
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    attempt(&mut harness, "");
    assert!(harness.state().guard.is_locked());
    attempt(&mut harness, "harbor");
    assert!(!harness.state().guard.is_locked());

    // An hour away: what comes in first locks it, and goes nowhere.
    let feed = |harness: &mut Harness<'_, App>, text: &str| {
        let mut input = egui::RawInput { focused: true, ..Default::default() };
        input.events.push(egui::Event::Text(text.into()));
        eframe::App::raw_input_hook(harness.state_mut(), &ctx, &mut input);
        input.events.len()
    };
    harness.state_mut().guard.away(Duration::from_secs(59 * 60));
    assert_eq!(feed(&mut harness, "x"), 1);
    harness.state_mut().guard.away(Duration::from_secs(60 * 60));
    assert_eq!(feed(&mut harness, "x"), 0);
    settle(&mut harness);
    assert!(harness.query_by_label("Wharfterm is locked").is_some());
}

/// tmux's windows as tabs, with the machine's own tmux on a server of the
/// test's (skipped without one): opened, divided, closed, detached, back.
#[test]
#[ignore = "draws the window on a GPU; run by scripts/screenshots.sh"]
fn tmux_windows_as_tabs() {
    let Some(dir) = std::env::var_os("WHARFTERM_SCREENSHOTS").map(PathBuf::from) else { return };
    if std::process::Command::new("tmux").arg("-V").output().is_err() {
        eprintln!("skipped: no tmux here");
        return;
    }
    std::fs::create_dir_all(&dir).expect("create the picture folder");
    let sockets = dir.join(format!("tmux-{}", std::process::id()));
    std::fs::create_dir_all(&sockets).expect("a folder for tmux's socket");
    let tmux = |args: &[&str]| {
        let mut command = std::process::Command::new("tmux");
        let out = command.env("TMUX_TMPDIR", &sockets).args(args).output().expect("run tmux");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    harness.state_mut().profiles_error = Some("not written by tests".into());
    let ctx = harness.ctx.clone();
    if harness.state().tabs.is_empty() {
        harness.state_mut().run_command(&ctx, Command::NewTab);
    }
    let send = |harness: &mut Harness<'_, App>, text: &str| {
        let app = harness.state_mut();
        let term = app.tabs.current().and_then(|tab| tab.item.focused()).expect("a pane");
        term.pane.send(text.as_bytes());
    };
    /// Draw until `done`, for 10 seconds.
    fn until(harness: &mut Harness<'_, App>, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..200 {
            harness.run_steps(2);
            if done(harness.state()) {
                harness.run_steps(4);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let app = harness.state();
        let term = app.tabs.current().and_then(|tab| tab.item.focused());
        let screen = term.map(|term| term.pane.with_screen(|screen| screen.text()));
        panic!("not in time: {what}; {} tabs; {screen:?}", app.tabs.len());
    }
    let text = |app: &App, pane: usize| {
        let leaves = app.tabs.current().map(|tab| tab.item.leaves()).unwrap_or_default();
        leaves.get(pane).map(|t| t.pane.with_screen(|s| s.text())).unwrap_or_default()
    };
    settle(&mut harness);
    let line = format!("export TMUX_TMPDIR='{}' PS1='$ '; clear\r", sockets.display());
    send(&mut harness, &line);
    settle(&mut harness);

    harness.state_mut().run_command(&ctx, Command::Tmux);
    until(&mut harness, "tmux's window is a tab", |app| app.tabs.len() == 2);
    assert_eq!(harness.state().tabs.active(), 1);
    send(&mut harness, "PS1='% '; clear; seq 1 200; echo h\u{e9}llo-$((40+2))\r");
    until(&mut harness, "the command ran", |app| text(app, 0).contains("h\u{e9}llo-42"));
    // The shell in tmux has exactly the size of the pane here.
    let size = &harness.state().tabs.current().unwrap().item.focused().unwrap().pane;
    let size = size.with_screen(|screen| screen.size());
    until(&mut harness, "tmux knows the size", |_| {
        tmux(&["display-message", "-p", "#{pane_width}x#{pane_height}"])
            == format!("{}x{}", size.0, size.1)
    });

    harness.state_mut().run_command(&ctx, Command::SplitSideBySide);
    until(&mut harness, "a second pane", |app| app.tabs.current().unwrap().item.len() == 2);
    harness.state_mut().run_command(&ctx, Command::SplitAboveBelow);
    until(&mut harness, "a third pane", |app| app.tabs.current().unwrap().item.len() == 3);
    assert_eq!(harness.state().tabs.current().unwrap().item.focus(), 2);
    send(&mut harness, "PS1='% '; clear; echo third-$((1+2))\r");
    until(&mut harness, "typing goes to the third", |app| text(app, 2).contains("third-3"));
    assert!(!text(harness.state(), 0).contains("third"));
    save(&mut harness, &dir, "40-tmux");
    // The focus moves here, and tmux follows.
    harness.state_mut().run_command(&ctx, Command::FocusLeft);
    until(&mut harness, "tmux has the same focus", |_| {
        tmux(&["display-message", "-p", "#{pane_index}"]) == "0"
    });
    assert_eq!(harness.state().tabs.current().unwrap().item.focus(), 0);

    // From tmux's side: a window opened, named and closed elsewhere.
    tmux(&["new-window", "-n", "logs"]);
    until(&mut harness, "the new window is a tab", |app| app.tabs.len() == 3);
    let named = |app: &App| app.tabs.iter().any(|tab| tab.name.as_deref() == Some("logs"));
    assert!(named(harness.state()) && harness.state().tabs.active() == 2);
    harness.state_mut().tmux_renamed(2, "a \"b\" c");
    until(&mut harness, "the name went to tmux", |_| {
        tmux(&["display-message", "-p", "#W"]) == "a \"b\" c"
    });
    // Closing asks first.
    harness.state_mut().run_command(&ctx, Command::ClosePane);
    settle(&mut harness);
    save(&mut harness, &dir, "41-tmux-close");
    assert_eq!(harness.state().tabs.len(), 3);
    harness.get_by_label("End it").click();
    until(&mut harness, "its tab closed", |app| app.tabs.len() == 2);

    // Detached, all goes on; opened again, all is back with its text.
    harness.state_mut().run_command(&ctx, Command::ClosePane);
    settle(&mut harness);
    harness.get_by_label("Detach").click();
    until(&mut harness, "tmux's tabs are gone", |app| app.tabs.len() == 1);
    assert_eq!(tmux(&["list-panes", "-F", "x"]).lines().count(), 3);
    harness.state_mut().run_command(&ctx, Command::Tmux);
    until(&mut harness, "three panes again", |app| {
        app.tabs.len() == 2 && app.tabs.current().unwrap().item.len() == 3
    });
    until(&mut harness, "their text too", |app| {
        text(app, 0).contains("h\u{e9}llo-42") && text(app, 2).contains("third-3")
    });
    let history = harness.state().tabs.current().unwrap().item.leaves()[0]
        .pane
        .with_screen(|s| s.history_len());
    assert!(history > 100, "the history came along: {history}");
    // The end of tmux is the end of its tabs, not of the shell.
    tmux(&["kill-server"]);
    until(&mut harness, "only the shell is left", |app| app.tabs.len() == 1);
    send(&mut harness, "echo back-$((2+3))\r");
    until(&mut harness, "the shell works", |app| text(app, 0).contains("back-5"));
    let _ = std::fs::remove_dir_all(&sockets);
}

/// The frames of the moving picture at the top of the README: the start page,
/// a command typed in a tab, a second pane beside it, the SFTP panel, the
/// command list and the light theme. Nothing here leaves this computer: the
/// "server" is the local shell with a made-up prompt and made-up output, and
/// the files are on an in-memory SFTP server.
///
/// Skipped unless `WHARFTERM_DEMO` names a folder; run it with `scripts/demo.sh`,
/// which also makes the GIF from the frames and `frames.txt` (how long each
/// one is shown, as ffmpeg's concat list).
#[test]
#[ignore = "draws the window on a GPU; run by scripts/demo.sh"]
fn demo_frames() {
    use std::fmt::Write as _;

    use crate::machine::{Address, Port, Reading};

    let Some(dir) = std::env::var_os("WHARFTERM_DEMO").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).expect("create the frame folder");
    let runtime = tokio::runtime::Runtime::new().expect("start tokio");
    let handle = runtime.handle().clone();
    let mut harness = Harness::builder()
        .with_size(SIZE)
        .wgpu()
        .build_eframe(|cc| App::create(cc, handle).expect("start the app"));
    let ctx = harness.ctx.clone();

    let mut list = String::from("ffconcat version 1.0\n");
    let mut count = 0;
    let mut frame = |harness: &mut Harness<'_, App>, seconds: f32| {
        harness.run_steps(3);
        let image = harness.render().expect("render the window");
        count += 1;
        let name = format!("frame-{count:03}.png");
        image.save(dir.join(&name)).expect("write the frame");
        let _ = writeln!(list, "file '{name}'\nduration {seconds}");
    };
    // A shell that looks like a server: its prompt, its tab title, and two
    // commands that print what the real ones would. Not kept in the history.
    let dress = |harness: &mut Harness<'_, App>, place: &str, more: &str| {
        let line = format!(
            " unset HISTFILE PROMPT_COMMAND; PS1='{place}:~$ '; {more} \
             printf '\\033]0;{place}\\007'; clear\r"
        );
        term(harness).pane.send(line);
        settle(harness);
        // Not a user this one became: the shell was dressed up.
        term(harness).miftah.forget_trail();
        settle(harness);
    };
    // Typed a key at a time, as the shell echoes it; then Enter.
    let typed = |harness: &mut Harness<'_, App>,
                 frame: &mut dyn FnMut(&mut Harness<'_, App>, f32),
                 command: &str| {
        for key in command.chars() {
            term(harness).pane.send(key.to_string());
            std::thread::sleep(Duration::from_millis(40));
            frame(harness, 0.07);
        }
        frame(harness, 0.4);
        term(harness).pane.send("\r");
        settle(harness);
    };

    // The start page on readings made up here: no server is asked, and this
    // computer's own addresses and ports stay out of the picture.
    let app = harness.state_mut();
    let times: [&[f32]; 6] = [
        &[1.8, 2.1, 1.7, 2.4, 1.9],
        &[2.2, 2.0, 9.0, 2.6, 2.3],
        &[14.0, 12.0, 13.0, 40.0, 12.5],
        &[0.6, 0.5, 0.7, 0.6, 0.6],
        &[],
        &[95.0, 120.0, 88.0, 101.0, 97.0],
    ];
    for (profile, times) in app.profiles.iter().zip(times) {
        let history: Vec<Option<f32>> =
            (0..30).filter_map(|n| times.get(n % times.len().max(1)).map(|ms| Some(*ms))).collect();
        if !matches!(profile.target, Target::Serial { .. }) {
            app.home.fleet.pretend(profile, &history, None);
        }
    }
    let wave = |n: usize, by: f32| (n as f32 / by).sin() * 0.5 + 0.5;
    let port = |port, program: &str, exposed| {
        let (program, pid) = (program.to_owned(), 4000 + u32::from(port));
        Port { port, program, pid, exposed }
    };
    let address = |interface: &str, ip: &str| {
        let ip = ip.parse().expect("an address");
        Address { ip, interface: interface.to_owned() }
    };
    app.home.machine.pretend(Reading {
        addresses: vec![address("eth0", "192.168.1.20"), address("tun0", "10.8.0.6")],
        cores: (0..16).map(|n| wave(n * 3, 2.0) * 0.9).collect(),
        cpu: (0..60).map(|n| 0.15 + 0.5 * wave(n, 6.0) * wave(n, 2.3)).collect(),
        memory: (19 << 30, 32 << 30),
        disk: (212 << 30, 500 << 30),
        received: (0..60).map(|n| 2.0e6 * wave(n, 5.0)).collect(),
        sent: (0..60).map(|n| 0.6e6 * wave(n, 3.0)).collect(),
        uptime: Duration::from_secs(273_000),
        ports: vec![
            port(3000, "node", true),
            port(5432, "postgres", false),
            port(8080, "java", true),
        ],
    });
    app.appearance.watch_servers = true;
    settle(&mut harness);
    frame(&mut harness, 2.0);

    let log = "tail() { printf '%s\\n' \
        '2026-12-16 12:19:58 [INFO] request GET /api/orders 200 in 12ms' \
        '2026-12-16 12:20:01 [INFO] backup done: 3.4GiB written to /var/backups/db.gz' \
        '2026-12-16 12:20:07 [WARN] disk usage at 91%, retrying cleanup' \
        '2026-12-16 12:20:09 [ERROR] connection to 192.168.50.12:5432 refused' \
        '2026-12-16 12:20:10 [INFO] retry 1 of 3 for db-primary' \
        '2026-12-16 12:20:12 [INFO] connection to 192.168.50.12:5432 restored'; };";
    harness.state_mut().run_command(&ctx, Command::NewTab);
    settle(&mut harness);
    dress(&mut harness, "deploy@web-1", log);
    frame(&mut harness, 0.8);
    typed(&mut harness, &mut frame, "tail -n 6 /var/log/app.log");
    frame(&mut harness, 2.2);

    let status = "systemctl() { printf '%s\\n' \
        '* postgresql.service - PostgreSQL database server' \
        '   Loaded: loaded (/lib/systemd/system/postgresql.service; enabled)' \
        '   Active: active (running) since Wed 2026-12-16 12:20:11 CET; 2min ago' \
        ' Main PID: 4127 (postgres)' \
        '    Tasks: 9 (limit: 4915)' \
        '   Memory: 212.4M'; };";
    harness.state_mut().run_command(&ctx, Command::SplitAboveBelow);
    settle(&mut harness);
    dress(&mut harness, "postgres@db-primary", status);
    frame(&mut harness, 0.8);
    typed(&mut harness, &mut frame, "systemctl status postgresql");
    frame(&mut harness, 2.2);

    // The files of the server beside its shell.
    let sftp = runtime.block_on(async {
        let sftp = wharfterm_core::sftp::test_client().await;
        for dir in ["/base", "/log", "/backups"] {
            sftp.mkdir(dir).await.unwrap();
        }
        let files: [(&str, usize); 4] = [
            ("/pg_hba.conf", 4_900),
            ("/postgresql.conf", 29_400),
            ("/orders-2026-12-16.sql.gz", 48_000_000),
            ("/restore.sh", 1_930),
        ];
        for (path, size) in files {
            sftp.write(path, &vec![b'x'; size]).await.unwrap();
        }
        sftp
    });
    let id = term(&mut harness).id;
    let opening = async move { Ok(sftp) };
    let view = SftpView::opening(runtime.handle(), "postgres@db-primary".into(), opening, || {});
    let asker = harness.state().asker.clone();
    let hosts = Hosts::new(view, None, runtime.handle(), asker, || {});
    harness.state_mut().sftp.insert(id, hosts);
    settle(&mut harness);
    frame(&mut harness, 1.2);
    for (index, range) in [(3, false), (5, true)] {
        if let Some(view) = harness.state_mut().sftp.get_mut(&id).map(Hosts::shown_mut) {
            view.browser_mut().click(index, false, range);
        }
        frame(&mut harness, 0.7);
    }
    frame(&mut harness, 1.2);

    // Every command by name.
    harness.state_mut().palette = Some(Palette::new());
    settle(&mut harness);
    frame(&mut harness, 0.9);
    for key in "tunnel".chars() {
        harness.event(egui::Event::Text(key.to_string()));
        frame(&mut harness, 0.12);
    }
    frame(&mut harness, 1.8);
    harness.state_mut().palette = None;

    harness.state_mut().appearance.theme = ThemeChoice::Light;
    settle(&mut harness);
    frame(&mut harness, 2.4);

    // ffmpeg's concat takes the last duration only when the file is named again.
    let _ = writeln!(list, "file 'frame-{count:03}.png'");
    std::fs::write(dir.join("frames.txt"), list).expect("write the frame list");
    eprintln!("wrote {count} frames to {}", dir.display());
}
