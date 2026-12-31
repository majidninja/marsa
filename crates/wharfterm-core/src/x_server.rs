//! The X server of this computer, for X11 forwarding where no `DISPLAY` says
//! which: one that runs, or else one that is installed, started here (VcXsrv
//! or Xming on Windows, XQuartz on macOS, Xwayland under Wayland). It stays
//! when Wharfterm ends, like one the user started.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::x11::{self, Address, AuthEntry, Forwarding};

/// How long an X server may take to start: XQuartz is slow the first time.
const PATIENCE: Duration = Duration::from_secs(20);
/// Displays looked at for one that runs, or a free one.
const DISPLAYS: std::ops::Range<u16> = 0..32;

/// An X server that can be started.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Program {
    path: PathBuf,
    /// Before the display and the file with its cookie; `None`: it takes
    /// neither (XQuartz, which `open` starts).
    args: Vec<String>,
    /// Takes `:number -auth file`.
    told: bool,
}

/// Forward to the display of `DISPLAY`, or to this computer's X server,
/// which is started if it has to be. The error is a message for the user.
pub async fn forwarding() -> Result<Forwarding, String> {
    let named = std::env::var("DISPLAY").ok().filter(|name| !name.trim().is_empty());
    if let Some(name) = named {
        // On Windows it is often set for good, whether one runs or not.
        let runs = match x11::parse(&name).filter(|_| cfg!(windows)) {
            Some(display) => x11::connect(&display.address).await.is_ok(),
            None => true,
        };
        if runs {
            return Forwarding::from_env();
        }
    }
    // Two sessions opened at once share one.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    if let Some(found) = running().await {
        return found;
    }
    let mut problem = MISSING.to_owned();
    for program in programs() {
        match start(&program).await {
            Ok(forwarding) => return Ok(forwarding),
            Err(why) => problem = format!("X11: {}: {why}", program.path.display()),
        }
    }
    Err(problem)
}

const MISSING: &str = if cfg!(windows) {
    "X11 needs an X server on this computer: install VcXsrv, and Wharfterm starts it when needed"
} else if cfg!(target_os = "macos") {
    "X11 needs an X server on this computer: install XQuartz, and Wharfterm starts it when needed"
} else {
    "X11 needs an X server on this computer: DISPLAY is not set, and there is no Xwayland to start"
};

/// The user's X server that runs already.
async fn running() -> Option<Result<Forwarding, String>> {
    let quartz = quartz_socket().into_iter().map(|path| path.to_string_lossy().into_owned());
    // On Windows any program may listen there: only where they all do.
    let numbers = if cfg!(windows) { 0..1 } else { DISPLAYS };
    let mine = |name: &String| match x11::parse(name)?.address {
        Address::Unix(path) => is_mine(&path).then_some(()),
        Address::Tcp { .. } => Some(()),
    };
    let ours = DISPLAYS.filter(|n| auth_file(*n).is_some_and(|file| file.exists()));
    let names = quartz.chain(numbers.chain(ours).map(|number| format!(":{number}")));
    for name in names.filter(|name| mine(name).is_some()) {
        let Some(display) = x11::parse(&name) else { continue };
        if x11::connect(&display.address).await.is_err() {
            continue;
        }
        let started_here = auth_file(display.number).and_then(|file| std::fs::read(file).ok());
        let theirs = || x11::xauthority_path().and_then(|path| std::fs::read(path).ok());
        let cookies = started_here.or_else(theirs);
        return Some(Forwarding::from_values(Some(&name), cookies.as_deref()));
    }
    None
}

/// Where the cookie of a server started here is kept.
fn auth_file(number: u16) -> Option<PathBuf> {
    let name = format!("x-server-{number}.auth");
    crate::ProfileFile::default_path().map(|path| path.with_file_name(name))
}

/// Start `program` and wait until it takes connections.
async fn start(program: &Program) -> Result<Forwarding, String> {
    let mut command = Command::new(&program.path);
    command.args(&program.args);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let mut number = None;
    let mut file = None;
    if program.told {
        let free = free_display().await.ok_or("every display is taken")?;
        let path = auth_file(free).ok_or("this system has no configuration directory")?;
        write_cookie(&path, free).map_err(|e| format!("{}: {e}", path.display()))?;
        command.arg(format!(":{free}")).arg("-auth").arg(&path);
        (number, file) = (Some(free), Some(path));
    }
    alone(&mut command);
    let result = match command.spawn() {
        Ok(mut child) => {
            let result = wait_for(&mut child, number).await;
            // Someone has to see it end.
            std::thread::spawn(move || child.wait());
            result
        }
        Err(e) => Err(e.to_string()),
    };
    if let (Err(_), Some(file)) = (&result, file) {
        let _ = std::fs::remove_file(file);
    }
    result
}

async fn wait_for(child: &mut Child, number: Option<u16>) -> Result<Forwarding, String> {
    let end = tokio::time::Instant::now() + PATIENCE;
    while tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(100)).await;
        match number {
            Some(number) => {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!("it ended at once ({status})"));
                }
                let name = format!(":{number}");
                let display = x11::parse(&name).ok_or("no such display")?;
                if x11::connect(&display.address).await.is_ok() {
                    let cookies = auth_file(number).and_then(|file| std::fs::read(file).ok());
                    return Forwarding::from_values(Some(&name), cookies.as_deref());
                }
            }
            None => {
                if let Some(found) = running().await {
                    return found;
                }
            }
        }
    }
    if number.is_some() {
        let _ = child.kill();
    }
    Err(format!("it did not start in {} seconds", PATIENCE.as_secs()))
}

async fn free_display() -> Option<u16> {
    for number in DISPLAYS {
        let taken = match x11::parse(&format!(":{number}"))?.address {
            // A lock or a socket left behind is the server's to judge.
            Address::Unix(path) => {
                path.exists() || Path::new(&format!("/tmp/.X{number}-lock")).exists()
            }
            address => x11::connect(&address).await.is_ok(),
        };
        if !taken {
            return Some(number);
        }
    }
    None
}

/// A new cookie for display `number`, in a file only the user can read.
fn write_cookie(path: &Path, number: u16) -> std::io::Result<()> {
    let mut data = vec![0u8; 16];
    getrandom::fill(&mut data).map_err(std::io::Error::other)?;
    let entry = AuthEntry::for_any_host(number, data);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Made anew: an old one may have other rights.
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, &entry.to_bytes())
}

/// Ctrl+C in the terminal Wharfterm runs in is not for it.
fn alone(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(not(unix))]
    let _ = command;
}

/// Is this socket the user's own? Others on this computer have theirs.
#[cfg(unix)]
fn is_mine(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let owner = |path: &Path| std::fs::metadata(path).ok().map(|about| about.uid());
    let home = directories::BaseDirs::new().and_then(|dirs| owner(dirs.home_dir()));
    home.is_some() && owner(path) == home
}

#[cfg(not(unix))]
fn is_mine(_: &Path) -> bool {
    false
}

/// macOS starts XQuartz when something connects to this.
#[cfg(target_os = "macos")]
fn quartz_socket() -> Option<PathBuf> {
    let folders = std::fs::read_dir("/private/tmp").ok()?.flatten();
    let launchd = folders.filter(|f| f.file_name().to_string_lossy().contains("com.apple.launchd"));
    launchd.map(|folder| folder.path().join("org.xquartz:0")).find(|path| is_mine(path))
}

#[cfg(not(target_os = "macos"))]
fn quartz_socket() -> Option<PathBuf> {
    None
}

/// The X servers installed here, the best first.
#[cfg(windows)]
fn programs() -> Vec<Program> {
    let folders = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "LOCALAPPDATA"];
    let folders: Vec<PathBuf> =
        folders.iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
    let mut found: Vec<Program> = Vec::new();
    for name in ["VcXsrv/vcxsrv.exe", "Programs/VcXsrv/vcxsrv.exe", "Xming/Xming.exe"] {
        for path in folders.iter().map(|folder| folder.join(name)).filter(|path| path.is_file()) {
            // Each program in a window of its own, one clipboard.
            let args = ["-multiwindow", "-clipboard"].map(str::to_owned).to_vec();
            let program = Program { path, args, told: true };
            if !found.contains(&program) {
                found.push(program);
            }
        }
    }
    found
}

#[cfg(target_os = "macos")]
fn programs() -> Vec<Program> {
    let apps = ["/Applications/Utilities/XQuartz.app", "/Applications/XQuartz.app"];
    let there = apps.into_iter().filter(|app| Path::new(app).exists());
    let open = |app: &str| Program {
        path: "/usr/bin/open".into(),
        args: ["-g", "-a", app].map(str::to_owned).to_vec(),
        told: false,
    };
    there.map(open).collect()
}

/// Mostly the desktop runs one and sets `DISPLAY`; without, Xwayland shows
/// the programs in one window.
#[cfg(not(any(windows, target_os = "macos")))]
fn programs() -> Vec<Program> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Vec::new();
    }
    let folders = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::env::split_paths(&folders).map(|folder| folder.join("Xwayland"));
    let args = ["-nolisten", "tcp"].map(str::to_owned).to_vec();
    let found = paths.filter(|path| path.is_file()).take(1);
    found.map(|path| Program { path, args: args.clone(), told: true }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_cookie_is_readable_as_an_xauthority_file() {
        let dir = std::env::temp_dir().join(format!("wharfterm-x-server-{}", std::process::id()));
        let path = dir.join("deep/x.auth");
        write_cookie(&path, 7).unwrap();
        let first = std::fs::read(&path).unwrap();
        let forwarding = Forwarding::from_values(Some(":7"), Some(&first)).unwrap();
        assert!(forwarding.has_cookie());
        assert!(!Forwarding::from_values(Some(":8"), Some(&first)).unwrap().has_cookie());
        write_cookie(&path, 7).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), first, "a new one each time");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_that_ends_or_is_not_there_is_no_server() {
        let program = |path: &str| Program { path: path.into(), args: vec![], told: false };
        let ended = wait_for(&mut Command::new("false").spawn().unwrap(), Some(31)).await;
        assert!(ended.unwrap_err().contains("ended at once"));
        assert!(start(&program("/no/such/server")).await.is_err());
        // Somebody else's socket is left alone.
        assert!(!is_mine(Path::new("/no/such/socket")));
    }

    /// In a Wayland session with Xwayland and no `DISPLAY`: one is started,
    /// takes a client with its cookie, and is found the next time.
    #[tokio::test]
    #[ignore = "starts an X server"]
    async fn starts_the_x_server_once() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        assert!(std::env::var_os("DISPLAY").is_none());
        let first = forwarding().await.unwrap();
        let again = forwarding().await.unwrap();
        assert_eq!(first.display, again.display);
        assert!(first.has_cookie());
        // A client without the cookie is refused, one with it is let in.
        for (cookie, welcome) in [(false, 0u8), (true, 1)] {
            let mut stream = x11::connect(&first.display.address).await.unwrap();
            stream.write_all(&first.setup_for_test(cookie)).await.unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), welcome);
        }
    }
}
