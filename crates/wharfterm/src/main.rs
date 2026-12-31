//! Wharfterm: with no arguments it opens the window, with arguments it is the
//! command line.

// On Windows a console program gets a terminal window of its own when it is
// started from the desktop. Released builds are therefore window programs, and
// `wharfterm.com` beside them, the same program marked as a console one
// (packaging/windows/console-copy.ps1), is the command line.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use wharfterm_core::proxy::Proxy;
use wharfterm_core::transport::serial::{self, SerialOptions};
use wharfterm_core::transport::shell::{self, ShellOptions};
use wharfterm_core::transport::telnet::{self, TelnetOptions};
use wharfterm_core::{CloseReason, Event, Input, ProfileFile, Session, Target, transport::tcp};
use wharfterm_core::{import, session_log};

mod appearance_edit;
mod boxdraw;
mod broadcast;
mod bundle_view;
mod chrome;
mod cli_bundle;
mod cli_keygen;
mod cli_log;
mod cli_scp;
mod clipboard;
mod connection_test;
mod console;
mod desktop_open;
mod desktop_view;
mod dialogs;
mod emoji;
mod expect_edit;
mod file_drop;
mod file_transfer;
mod fleet;
mod fonts;
mod highlight_edit;
mod home;
mod keygen_view;
mod keymap;
mod keys;
mod link_open;
mod lock_screen;
mod machine;
mod marking;
mod miftah_watch;
mod mouse;
mod open;
mod palette;
mod pane;
mod picker;
mod profile_form;
mod quick;
mod remote_edit;
mod render;
mod rtl;
mod saved;
mod scrollbar;
mod session_form;
mod session_tree;
mod sftp_hosts;
mod sftp_panel;
mod sftp_view;
mod snippet_edit;
mod split;
mod ssh;
mod style;
mod tabs;
mod transfer_conflict;
mod transfer_form;
mod transfer_queue;
mod tunnel_form;
mod tunnel_manager;
mod tunnel_view;
mod tunnel_window;
mod update_check;
mod window;

const USAGE: &str = "\
wharfterm - terminal and remote-access client

Usage:
  wharfterm                             open the window with the local shell
  wharfterm shell [program [args...]]   run the local shell (or a program) in a pty
  wharfterm ssh [user@]host[:port]      open an SSH session (uses ~/.ssh/config)
                [-i keyfile]            logging in with this private key first
                [-L [bind:]port:host:hostport] [-R [bind:]port:host:hostport]
                [-D [bind:]port]        with local, remote, SOCKS5 forwards
                [-J host1,host2|none]   through jump hosts (instead of ProxyJump)
                [-X]                    forwarding X11 to this machine's DISPLAY
  wharfterm mosh [user@]host[:port]     the same over Mosh, which stays through sleep and
                                        bad networks (needs mosh-server on the server)
  wharfterm keygen [-f file]            make an SSH key, post-quantum unless -t says
                [-t mldsa44-ed25519|ed25519] [-C comment] [--no-passphrase]
  wharfterm scp <from> <to>             copy one file to or from a server; the remote
                                        side is [user@]host[:port]:path
  wharfterm serial <device> [baud]      open a serial port (8N1, default 9600 baud)
  wharfterm serial --list               list the serial ports of this machine
  wharfterm telnet <host> [port]        open a Telnet session (default port 23)
  wharfterm tcp <host> <port>           open a raw TCP session (line mode)
  wharfterm connect <profile-name>      open a saved profile from profiles.toml
  wharfterm import openssh [file]       add the hosts of ~/.ssh/config (or file) as profiles
  wharfterm import putty [file.reg]     add the PuTTY sessions of a registry export
                                        (no file: from the registry, on Windows)
  wharfterm import mobaxterm <file>     add the sessions of a .mxtsessions export
  wharfterm export <file>               write profiles, snippets, highlight rules and
                                        appearance to <file>, sealed with a passphrase
  wharfterm export --with-secrets <file>  ... and their passwords saved in the keychain
  wharfterm import <file>               add what a wharfterm export holds (names already
                                        there are kept, and so are their passwords)
  wharfterm import --own <file>         ... and, as the file is your own, also what
                                        runs by itself: commands of local shells,
                                        login steps, X11 forwarding
  wharfterm --version

Options for sessions:
  --log <file>                          also write the session's output to <file>
  --log-text                            ... as text with a UTC time per line
";

/// Baud rate of `wharfterm serial` when none is given.
const DEFAULT_BAUD: &str = "9600";

/// Ctrl+]: typed in a serial or Telnet session, it ends the session.
const QUIT_KEY: u8 = 0x1d;

/// How often the terminal is checked for a size change.
const RESIZE_POLL: Duration = Duration::from_millis(250);

/// How long background work may take to finish after the window has closed.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Settings and logs of a version before 0.5, which had another name.
    wharfterm_core::legacy::adopt();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("wharfterm: cannot start: {e}");
            return ExitCode::FAILURE;
        }
    };
    if args.is_empty() {
        // The window runs on the main thread (macOS requires it), sessions on
        // the runtime's threads.
        let code = window::run(runtime.handle());
        // A reader thread may still be blocked on a closing terminal.
        runtime.shutdown_timeout(SHUTDOWN_WAIT);
        return code;
    }
    runtime.block_on(run_command(&args))
}

/// Run the command line `args` (without the program name).
async fn run_command(args: &[String]) -> ExitCode {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let args = match cli_log::take_options(&args) {
        Ok((args, None)) => args,
        Ok((args, Some(log))) => match cli_log::open(&log) {
            Ok(()) => args,
            Err(e) => {
                eprintln!("wharfterm: cannot write the log {}: {e}", log.path.display());
                return ExitCode::FAILURE;
            }
        },
        Err(message) => {
            eprintln!("wharfterm: {message}");
            return ExitCode::from(2);
        }
    };
    match args.as_slice() {
        ["--version" | "-V"] => {
            println!("wharfterm {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["shell", command @ ..] => run_shell(command).await,
        [command @ ("ssh" | "mosh"), rest @ ..] => {
            let command = *command;
            let args = match ssh::parse_args(rest) {
                Ok(parsed) => parsed,
                Err(message) => {
                    eprintln!("wharfterm: {message}");
                    return ExitCode::from(2);
                }
            };
            let keepalive = u64::from(wharfterm_core::profile::DEFAULT_KEEPALIVE_SECS);
            let keepalive = Some(std::time::Duration::from_secs(keepalive));
            let route = ssh::Route {
                jump: args.jump,
                proxy: None,
                x11: args.x11,
                key: args.key,
                default_keys: true,
                post_quantum_only: false,
                mosh: command == "mosh",
            };
            run_ssh(&args.target, &route, None, keepalive, &args.specs).await
        }
        ["keygen", rest @ ..] => cli_keygen::run(rest),
        ["scp", from, to] => cli_scp::run(from, to).await,
        ["serial", "--list"] => list_serial_ports(),
        ["serial", device] => run_serial(device, DEFAULT_BAUD).await,
        ["serial", device, baud] => run_serial(device, baud).await,
        ["connect", name] => run_profile(name).await,
        ["export", file] => cli_bundle::export(file, false),
        ["export", "--with-secrets", file] => cli_bundle::export(file, true),
        ["import", "--own", file] => cli_bundle::import(file, true),
        ["import", file] if import::Source::parse(file).is_none() => {
            cli_bundle::import(file, false)
        }
        ["import", kind] => import(kind, None),
        ["import", kind, file] => import(kind, Some(file)),
        ["telnet", host] => run_telnet(host, 23, None).await,
        ["telnet", host, port] => match parse_port(port) {
            Ok(port) => run_telnet(host, port, None).await,
            Err(code) => code,
        },
        ["tcp", host, port] => match port.parse() {
            Ok(port) => run_tcp(host, port, None).await,
            Err(_) => {
                eprintln!("wharfterm: invalid port: {port}");
                ExitCode::from(2)
            }
        },
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

async fn run_tcp(host: &str, port: u16, proxy: Option<&Proxy>) -> ExitCode {
    let mut session = match tcp::connect_via(proxy, host, port, Duration::from_secs(10)).await {
        Ok(session) => session,
        Err(e) => {
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };

    // Stdin is read on a plain thread so a blocked read never holds up exit.
    let input = session.input();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(mut line) = line else { break };
            line.push('\n');
            if input.blocking_send(Input::Data(line.into_bytes())).is_err() {
                return;
            }
        }
        // Like `nc`: end of stdin half-closes, the remote side ends the session.
        let _ = input.blocking_send(Input::Eof);
    });

    let mut stdout = std::io::stdout();
    let mut code = ExitCode::SUCCESS;
    while let Some(event) = session.next_event().await {
        match event {
            Event::Data(data) => {
                let _ = stdout.write_all(&data);
                let _ = stdout.flush();
                cli_log::write(&data);
            }
            Event::Closed(CloseReason::Normal | CloseReason::Exit(_)) => {}
            Event::Closed(CloseReason::Error(reason)) => {
                eprintln!("wharfterm: connection lost: {reason}");
                code = ExitCode::FAILURE;
            }
        }
    }
    // `process::exit` rather than returning: the stdin thread may be blocked.
    let _ = stdout.flush();
    std::process::exit(if code == ExitCode::SUCCESS { 0 } else { 1 });
}

/// Run the local shell, or `command`, attached to this terminal. Exits with
/// the program's exit status.
async fn run_shell(command: &[&str]) -> ExitCode {
    // Raw mode only when a person is at the keyboard; with piped input the
    // bytes are passed through as they are.
    let raw = if console::is_interactive() { console::RawMode::enable().ok() } else { None };
    let size = raw.as_ref().and_then(|_| console::size()).unwrap_or(console::DEFAULT_SIZE);

    let mut options = match command {
        [] => ShellOptions::default(),
        [program, args @ ..] => ShellOptions::command(*program, args.iter().copied()),
    };
    (options.cols, options.rows) = size;
    let session = match shell::spawn(options).await {
        Ok(session) => session,
        Err(e) => {
            drop(raw);
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };
    attach(session, raw, size, None).await
}

/// Print the serial ports of this machine, one per line.
fn list_serial_ports() -> ExitCode {
    match serial::list_ports() {
        Ok(ports) => {
            for port in ports {
                println!("{}\t{}", port.name, port.description);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("wharfterm: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Open a serial device (8N1, no flow control) attached to this terminal.
async fn run_serial(device: &str, baud: &str) -> ExitCode {
    let baud = match baud.parse::<u32>() {
        Ok(baud) if baud > 0 => baud,
        _ => {
            eprintln!("wharfterm: invalid baud rate: {baud}");
            return ExitCode::from(2);
        }
    };
    let session = match serial::open(&SerialOptions::new(device, baud)).await {
        Ok(session) => session,
        Err(e) => {
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };
    let raw = if console::is_interactive() { console::RawMode::enable().ok() } else { None };
    if raw.is_some() {
        // A serial line has no `exit`: the session ends with this key.
        eprint!("wharfterm: {device} at {baud} baud, press Ctrl+] to quit\r\n");
    }
    attach(session, raw, console::DEFAULT_SIZE, Some(QUIT_KEY)).await
}

fn parse_port(port: &str) -> Result<u16, ExitCode> {
    port.parse().map_err(|_| {
        eprintln!("wharfterm: invalid port: {port}");
        ExitCode::from(2)
    })
}

/// Open a Telnet session attached to this terminal.
async fn run_telnet(host: &str, port: u16, proxy: Option<&Proxy>) -> ExitCode {
    let interactive = console::is_interactive();
    let size = console::size().filter(|_| interactive).unwrap_or(console::DEFAULT_SIZE);
    let options = TelnetOptions { cols: size.0, rows: size.1, ..TelnetOptions::default() };
    let timeout = Duration::from_secs(10);
    let session = match telnet::connect_via(proxy, host, port, timeout, options).await {
        Ok(session) => session,
        Err(e) => {
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };
    let raw = if interactive { console::RawMode::enable().ok() } else { None };
    if raw.is_some() {
        eprint!("wharfterm: connected to {host}:{port}, press Ctrl+] to quit\r\n");
    }
    attach(session, raw, size, Some(QUIT_KEY)).await
}

/// Add the sessions another program saved (`kind`, read from `file`) to
/// `profiles.toml`; names already there are kept as they are.
fn import(kind: &str, file: Option<&str>) -> ExitCode {
    let Some(source) = import::Source::parse(kind) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    if file.is_none() && source == import::Source::MobaXterm {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    }
    let file = file.map(std::path::Path::new);
    let found = match import::read(source, file, std::env::home_dir().as_deref()) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };
    let Some(path) = ProfileFile::default_path() else {
        eprintln!("wharfterm: cannot determine the configuration directory");
        return ExitCode::FAILURE;
    };
    // A file that cannot be read is never written over.
    let mut profiles = match ProfileFile::load(&path) {
        Ok(profiles) => profiles,
        Err(e) => {
            eprintln!("wharfterm: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let total = found.len();
    let added = import::merge(&mut profiles.profiles, found);
    let saved = if added > 0 { profiles.save(&path) } else { Ok(()) };
    if let Err(e) = saved {
        eprintln!("wharfterm: {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    let kept = total - added;
    println!("{added} profiles added to {}, {kept} skipped (name taken)", path.display());
    ExitCode::SUCCESS
}

/// Open the saved profile called `name`.
async fn run_profile(name: &str) -> ExitCode {
    let Some(path) = ProfileFile::default_path() else {
        eprintln!("wharfterm: cannot determine the configuration directory");
        return ExitCode::FAILURE;
    };
    let file = match ProfileFile::load(&path) {
        Ok(file) => file,
        Err(e) => {
            eprintln!("wharfterm: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let Some(profile) = file.find(name) else {
        eprintln!("wharfterm: no profile named \"{name}\" in {}", path.display());
        return ExitCode::from(2);
    };
    // A profile that always logs does so here too, unless `--log` was given.
    if let Some(format) = profile.log.filter(|_| !cli_log::is_open()) {
        let path = session_log::default_dir()
            .map(|dir| dir.join(session_log::file_name(name, SystemTime::now(), format)));
        let opened = match path {
            Some(path) => std::fs::create_dir_all(path.parent().unwrap_or(&path))
                .and_then(|()| cli_log::open(&cli_log::LogOption { path, format })),
            None => Err(std::io::Error::other("this system has no data directory")),
        };
        if let Err(e) = opened {
            eprintln!("wharfterm: cannot write the log: {e}");
        }
    }
    match &profile.target {
        Target::Ssh {
            host,
            port,
            user,
            tunnels,
            jump,
            proxy,
            key,
            post_quantum_only,
            mosh,
            ..
        } => {
            let target = ssh::profile_target(host, *port, user.as_deref());
            let keepalive = profile.target.keepalive();
            let (jump, proxy, key) = (jump.clone(), proxy.clone(), key.clone());
            let route = ssh::Route {
                jump,
                proxy,
                x11: profile.x11,
                key,
                default_keys: false,
                post_quantum_only: *post_quantum_only,
                mosh: *mosh,
            };
            run_ssh(&target, &route, Some(name), keepalive, tunnels).await
        }
        Target::Tcp { host, port, proxy } => run_tcp(host, *port, proxy.as_ref()).await,
        Target::Telnet { host, port, proxy } => run_telnet(host, *port, proxy.as_ref()).await,
        Target::Serial { device, baud } => run_serial(device, &baud.to_string()).await,
        Target::Vnc { .. } | Target::Rdp { .. } => {
            eprintln!("wharfterm: {name} is a desktop, which a terminal cannot show.");
            eprintln!("Start wharfterm without arguments and open it from the list.");
            ExitCode::FAILURE
        }
        Target::Shell { program } => {
            let command: Vec<&str> = program.as_deref().into_iter().collect();
            run_shell(&command).await
        }
    }
}

/// Open an SSH session to `[user@]host[:port]` attached to this terminal.
/// Exits with the remote shell's exit status. `profile` names the saved
/// profile this is, if it is one; `keepalive` how often the server is asked
/// for a sign of life; `route` the jump hosts and proxy.
async fn run_ssh(
    target: &str,
    route: &ssh::Route,
    profile: Option<&str>,
    keepalive: Option<std::time::Duration>,
    specs: &[wharfterm_core::tunnel::Spec],
) -> ExitCode {
    let interactive = console::is_interactive();
    let size = console::size().filter(|_| interactive).unwrap_or(console::DEFAULT_SIZE);
    // Raw mode starts only after the questions (host key, password) are over.
    let ask = &saved::Console;
    let opened = if specs.is_empty() && !route.mosh {
        let session = ssh::connect(target, route, profile, keepalive, size, ask).await;
        session.map(|s| (s, ssh::Tunnels::default()))
    } else {
        ssh::connect_with_tunnels(target, route, profile, keepalive, size, ask, specs).await
    };
    // The forwards run while `running` lives, until the shell ends.
    let (session, running) = match opened {
        Ok(opened) => opened,
        Err(message) => {
            eprintln!("wharfterm: {message}");
            return ExitCode::FAILURE;
        }
    };
    for tunnel in &running.list {
        eprintln!("{}", ssh::describe(tunnel));
    }
    let raw = if interactive { console::RawMode::enable().ok() } else { None };
    attach(session, raw, size, None).await
}

/// Connect a session to this terminal until it closes, then exit with its
/// status. `raw` is the terminal's raw mode, if a person is at the keyboard.
async fn attach(
    mut session: Session,
    raw: Option<console::RawMode>,
    mut size: (u16, u16),
    escape: Option<u8>,
) -> ExitCode {
    console::forward_input(session.input(), raw.is_some(), escape);

    let mut stdout = std::io::stdout();
    let mut poll = tokio::time::interval(RESIZE_POLL);
    let reason = loop {
        tokio::select! {
            event = session.next_event() => match event {
                Some(Event::Data(data)) => {
                    let _ = stdout.write_all(&data);
                    let _ = stdout.flush();
                    cli_log::write(&data);
                }
                Some(Event::Closed(reason)) => break reason,
                None => break CloseReason::Normal,
            },
            _ = poll.tick(), if raw.is_some() => {
                let new_size = console::size().unwrap_or(size);
                if new_size != size {
                    size = new_size;
                    session.resize(size.0, size.1).await;
                }
            }
        }
    };

    drop(raw); // restore the terminal before anything else is printed
    let code = match reason {
        CloseReason::Normal => 0,
        // A status that does not fit must still read as failure.
        CloseReason::Exit(status) => i32::try_from(status).unwrap_or(1),
        CloseReason::Error(reason) => {
            eprintln!("wharfterm: session lost: {reason}");
            1
        }
    };
    // `process::exit` rather than returning: the input thread may be blocked.
    std::process::exit(code);
}
