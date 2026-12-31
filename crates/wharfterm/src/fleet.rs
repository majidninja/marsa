//! The saved servers as the start page shows them: whether each answers
//! and how fast (asked only with "Ping"), and the load of those with an open
//! session (only while the page is shown and watching is switched on).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use eframe::egui;
use tokio::runtime::Handle;
use wharfterm_core::health::{self, VITALS_COMMAND, Vitals};
use wharfterm_core::ssh_config::{self, HostConfig, Query};
use wharfterm_core::transport::ssh::Connection;
use wharfterm_core::{Profile, Target};

/// What watching does, for the switch's tooltip.
pub const WATCH_HINT: &str = "While the start page is shown, on Linux servers with an open session, \
    read load, memory and disk every 5 seconds over that session's connection. Whether servers answer \
    is asked only with \"Ping\".";

/// Between two readings of a connected server.
const VITALS_EVERY: Duration = Duration::from_secs(5);
/// How long a reading may take.
const VITALS_TIMEOUT: Duration = Duration::from_secs(10);
/// How many results are kept for the small graphs.
const HISTORY: usize = 40;

/// Whether a server answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Reach {
    /// Not looked at yet.
    #[default]
    Unknown,
    /// It answers, after this many milliseconds.
    Up(f32),
    /// It does not, and why.
    Down(String),
    /// It cannot be asked directly, and why.
    Indirect(&'static str),
}

#[derive(Debug, Default)]
struct Server {
    /// What was looked at: an edited profile starts again.
    target: Option<Target>,
    /// It was asked, or is being asked, whether it answers: once is enough,
    /// servers log each connection.
    asked: bool,
    reach: Reach,
    /// Milliseconds, oldest first; `None` when there was no answer.
    history: VecDeque<Option<f32>>,
    /// The last reading over an open session, and the processor use then.
    vitals: Option<(Vitals, f32)>,
    read: Option<Instant>,
    reading: bool,
    /// This connection gave no reading: it is not asked again.
    mute: Option<Weak<Connection>>,
}

#[derive(Debug, Default)]
struct Shared {
    servers: HashMap<String, Server>,
    probing: bool,
    /// When servers were last asked.
    started: Option<Instant>,
    /// They were asked with the button: there are answers to show.
    by_hand: bool,
}

impl Shared {
    /// Forget deleted and edited profiles, and add the new ones.
    fn follow(&mut self, profiles: &[Profile]) {
        self.servers.retain(|name, _| profiles.iter().any(|p| &p.name == name));
        for profile in profiles {
            let server = self.servers.entry(profile.name.clone()).or_default();
            if server.target.as_ref() != Some(&profile.target) {
                *server = Server { target: Some(profile.target.clone()), ..Server::default() };
            }
        }
    }
}

/// The sessions open in tabs, by profile name.
pub type Open = HashMap<String, Option<Arc<Connection>>>;

/// One saved session as the page shows it.
#[derive(Debug, Clone)]
pub struct View {
    /// Its place in the list of profiles.
    pub index: usize,
    pub name: String,
    pub target: Target,
    pub reach: Reach,
    pub history: Vec<Option<f32>>,
    /// The reading and the processor use, while a session is open.
    pub vitals: Option<(Vitals, f32)>,
    pub open: bool,
}

impl View {
    /// Whether it is reached over the network at all.
    pub fn is_remote(&self) -> bool {
        address(&self.target).is_some()
    }

    pub fn gateway(&self) -> bool {
        behind_gateway(&self.target)
    }
}

/// Whether the login names a server behind the one connected to
/// (`me@server@gateway`): an answer is then the gateway's alone.
pub fn behind_gateway(target: &Target) -> bool {
    matches!(target, Target::Ssh { user: Some(user), .. } if user.contains('@'))
}

/// The host and port of a network target.
fn address(target: &Target) -> Option<(&str, u16)> {
    match target {
        Target::Ssh { host, port, .. }
        | Target::Tcp { host, port, .. }
        | Target::Telnet { host, port, .. }
        | Target::Vnc { host, port, .. }
        | Target::Rdp { host, port, .. } => Some((host, *port)),
        Target::Serial { .. } | Target::Shell { .. } => None,
    }
}

/// Where to knock for `target`, as connecting to it would (`config`: its
/// host in `~/.ssh/config`), or why that says nothing about it.
fn endpoint(target: &Target, config: &HostConfig) -> Result<(String, u16), &'static str> {
    let (host, port) = address(target).ok_or("not on the network")?;
    let (jump, proxy) = match target {
        Target::Ssh { jump, proxy, .. }
        | Target::Vnc { jump, proxy, .. }
        | Target::Rdp { jump, proxy, .. } => (jump.as_deref(), proxy.is_some()),
        Target::Tcp { proxy, .. } | Target::Telnet { proxy, .. } => (None, proxy.is_some()),
        _ => (None, false),
    };
    if proxy {
        return Err("through a proxy");
    }
    let ssh = matches!(target, Target::Ssh { .. });
    let jump = jump.or(config.proxy_jump.as_deref().filter(|_| ssh));
    if jump.is_some_and(|jump| !jump.trim().is_empty() && !jump.eq_ignore_ascii_case("none")) {
        return Err("through a jump host");
    }
    if !ssh {
        return Ok((host.to_owned(), port));
    }
    let port = if port == 22 { config.port.unwrap_or(22) } else { port };
    Ok((config.host_name.clone().unwrap_or_else(|| host.to_owned()), port))
}

/// `target`'s settings in `text`, the user's `~/.ssh/config`.
fn configured(target: &Target, text: &str) -> HostConfig {
    let Target::Ssh { host, user, .. } = target else { return HostConfig::default() };
    let home = std::env::home_dir();
    let local_user = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok();
    let query = Query {
        host,
        user: user.as_deref(),
        local_user: local_user.as_deref(),
        home: home.as_deref(),
    };
    ssh_config::lookup(text, &query)
}

#[derive(Debug, Default)]
pub struct Fleet {
    shared: Arc<Mutex<Shared>>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

impl Fleet {
    /// Read the servers with an open session whose reading is due; called
    /// while the page is shown and watching is on. It asks no server whether
    /// it answers: only [`Fleet::ping`] does.
    pub fn tick(&self, runtime: &Handle, ctx: &egui::Context, profiles: &[Profile], open: &Open) {
        let mut shared = lock(&self.shared);
        shared.follow(profiles);
        for profile in profiles {
            let Some(Some(connection)) = open.get(&profile.name) else { continue };
            // A gateway may refuse commands, or record each as a session.
            if behind_gateway(&profile.target) || connection.is_closed() {
                continue;
            }
            let Some(server) = shared.servers.get_mut(&profile.name) else { continue };
            let muted = server.mute.as_ref().and_then(Weak::upgrade);
            let muted = muted.is_some_and(|muted| Arc::ptr_eq(&muted, connection));
            let due = server.read.is_none_or(|at| at.elapsed() >= VITALS_EVERY);
            if muted || server.reading || !due {
                continue;
            }
            (server.reading, server.read) = (true, Some(Instant::now()));
            let (name, connection) = (profile.name.clone(), connection.clone());
            runtime.spawn(read_vitals(self.shared.clone(), name, connection, ctx.clone()));
        }
    }

    /// Ask the servers not asked yet, unless some are being asked.
    fn ask(&self, runtime: &Handle, ctx: &egui::Context, profiles: &[Profile]) {
        let mut shared = lock(&self.shared);
        shared.follow(profiles);
        if shared.probing {
            return;
        }
        let mut targets = Vec::new();
        for profile in profiles.iter().filter(|p| address(&p.target).is_some()) {
            let Some(server) = shared.servers.get_mut(&profile.name) else { continue };
            if !server.asked {
                server.asked = true;
                targets.push((profile.name.clone(), profile.target.clone()));
            }
        }
        if !targets.is_empty() {
            (shared.probing, shared.started) = (true, Some(Instant::now()));
            runtime.spawn(probe_all(self.shared.clone(), targets, ctx.clone()));
        }
    }

    /// Ask every server once, now: the "Ping" button.
    pub fn ping(&self, runtime: &Handle, ctx: &egui::Context, profiles: &[Profile]) {
        if self.is_looking() {
            return;
        }
        self.look_again();
        lock(&self.shared).by_hand = true;
        self.ask(runtime, ctx, profiles);
    }

    fn look_again(&self) {
        for server in lock(&self.shared).servers.values_mut() {
            server.asked = false;
        }
    }

    /// Whether there are answers to show: servers were asked with the button.
    pub fn is_shown(&self) -> bool {
        lock(&self.shared).by_hand
    }

    /// How long ago servers were last asked.
    pub fn asked_ago(&self) -> Option<Duration> {
        lock(&self.shared).started.map(|at| at.elapsed())
    }

    pub fn is_looking(&self) -> bool {
        lock(&self.shared).probing
    }

    /// Every saved session, in the order of `profiles`. Without a ping
    /// nothing is known of whether they answer; the load of the open ones is
    /// given with `watching`.
    pub fn views(&self, profiles: &[Profile], open: &Open, watching: bool) -> Vec<View> {
        let shared = lock(&self.shared);
        let view = |(index, profile): (usize, &Profile)| {
            let server = shared.servers.get(&profile.name);
            let server = server.filter(|s| s.target.as_ref() == Some(&profile.target));
            let read = server.and_then(|s| s.vitals);
            let server = server.filter(|_| shared.by_hand);
            let is_open = open.contains_key(&profile.name);
            let connection = open.get(&profile.name).and_then(Option::as_ref);
            let connected = connection.is_some_and(|connection| !connection.is_closed());
            let mut reach = server.map(|s| s.reach.clone()).unwrap_or_default();
            // It did not answer when asked, but does by now.
            if connected && matches!(reach, Reach::Down(_)) {
                reach = Reach::Unknown;
            }
            View {
                index,
                name: profile.name.clone(),
                target: profile.target.clone(),
                reach,
                history: server.map(|s| s.history.iter().copied().collect()).unwrap_or_default(),
                vitals: read.filter(|_| is_open && watching),
                open: is_open,
            }
        };
        profiles.iter().enumerate().map(view).collect()
    }

    /// Put in results as if servers had been asked, for the pictures.
    #[cfg(test)]
    pub fn pretend(&self, profile: &Profile, history: &[Option<f32>], vitals: Option<&str>) {
        let mut shared = lock(&self.shared);
        (shared.started, shared.by_hand) = (Some(Instant::now()), true);
        let reach = match history.last() {
            Some(Some(ms)) => Reach::Up(*ms),
            Some(None) => Reach::Down("no answer".into()),
            None => Reach::Indirect("through a jump host"),
        };
        let vitals = vitals.and_then(Vitals::parse).map(|vitals| (vitals, vitals.cpu(None)));
        let server = Server {
            target: Some(profile.target.clone()),
            asked: true,
            reach,
            history: history.iter().copied().collect(),
            vitals,
            ..Server::default()
        };
        shared.servers.insert(profile.name.clone(), server);
    }
}

/// Ask all `targets` at once; profiles with the same address share one
/// connection.
async fn probe_all(shared: Arc<Mutex<Shared>>, targets: Vec<(String, Target)>, ctx: egui::Context) {
    let text = match ssh_config::default_path() {
        Some(path) => tokio::fs::read_to_string(path).await.unwrap_or_default(),
        None => String::new(),
    };
    let mut places: HashMap<(String, u16), Vec<(String, Target)>> = HashMap::new();
    for (name, target) in targets {
        match endpoint(&target, &configured(&target, &text)) {
            Ok(place) => places.entry(place).or_default().push((name, target)),
            Err(why) => note(&shared, &name, &target, Reach::Indirect(why)),
        }
    }
    let mut running = tokio::task::JoinSet::new();
    for ((host, port), who) in places {
        let (shared, ctx) = (shared.clone(), ctx.clone());
        running.spawn(async move {
            let reach = match health::probe(&host, port).await {
                Ok(took) => Reach::Up(took.as_secs_f32() * 1000.0),
                Err(why) => Reach::Down(why),
            };
            for (name, target) in who {
                note(&shared, &name, &target, reach.clone());
            }
            ctx.request_repaint();
        });
    }
    while running.join_next().await.is_some() {}
    lock(&shared).probing = false;
}

/// Keep a result, unless the profile was changed or deleted meanwhile.
fn note(shared: &Mutex<Shared>, name: &str, target: &Target, reach: Reach) {
    let mut shared = lock(shared);
    let server = shared.servers.get_mut(name).filter(|s| s.target.as_ref() == Some(target));
    let Some(server) = server else { return };
    let took = match &reach {
        Reach::Up(ms) => Some(Some(*ms)),
        Reach::Down(_) => Some(None),
        Reach::Unknown | Reach::Indirect(_) => None,
    };
    if let Some(took) = took {
        push(&mut server.history, took, HISTORY);
    }
    server.reach = reach;
}

/// Add to the end of a history that keeps the last `most`.
pub fn push<T>(history: &mut VecDeque<T>, value: T, most: usize) {
    history.push_back(value);
    while history.len() > most {
        history.pop_front();
    }
}

async fn read_vitals(
    shared: Arc<Mutex<Shared>>,
    name: String,
    connection: Arc<Connection>,
    ctx: egui::Context,
) {
    let output = tokio::time::timeout(VITALS_TIMEOUT, connection.output(VITALS_COMMAND)).await;
    let read = output.ok().and_then(Result::ok).and_then(|text| Vitals::parse(&text));
    let mut shared = lock(&shared);
    let Some(server) = shared.servers.get_mut(&name) else { return };
    server.reading = false;
    match read {
        Some(now) => {
            let before = server.vitals.map(|(vitals, _)| vitals);
            server.vitals = Some((now, now.cpu(before.as_ref())));
        }
        None => (server.vitals, server.mute) = (None, Some(Arc::downgrade(&connection))),
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh(host: &str, port: u16) -> Target {
        Target::ssh(host, port, Some("alice".into()))
    }

    #[test]
    fn servers_are_looked_for_where_a_session_would_connect() {
        let text = "Host web\n HostName web.internal\n Port 2222\nHost far\n ProxyJump bastion\n";
        let place = |target: &Target| endpoint(target, &configured(target, text));
        assert_eq!(place(&ssh("web", 22)), Ok(("web.internal".into(), 2222)));
        assert_eq!(place(&ssh("web", 2022)), Ok(("web.internal".into(), 2022)));
        assert_eq!(place(&ssh("other", 22)), Ok(("other".into(), 22)));
        assert_eq!(place(&ssh("far", 22)), Err("through a jump host"));
        let mut direct = ssh("far", 22);
        if let Target::Ssh { jump, .. } = &mut direct {
            *jump = Some("none".into());
        }
        assert_eq!(place(&direct), Ok(("far".into(), 22)));
        // `~/.ssh/config` is about SSH only.
        let telnet = Target::Telnet { host: "web".into(), port: 23, proxy: None };
        assert_eq!(place(&telnet), Ok(("web".into(), 23)));
        assert!(place(&Target::Shell { program: None }).is_err());
    }

    #[test]
    fn a_login_through_a_gateway_is_told_apart() {
        assert!(!behind_gateway(&ssh("web", 22)));
        assert!(behind_gateway(&Target::ssh("gate", 22, Some("alice@web1".into()))));
    }

    #[test]
    fn results_are_kept_for_the_profile_they_are_about() {
        let shared = Mutex::new(Shared::default());
        let target = ssh("web", 22);
        let server = Server { target: Some(target.clone()), ..Server::default() };
        lock(&shared).servers.insert("web".into(), server);
        for _ in 0..HISTORY + 5 {
            note(&shared, "web", &target, Reach::Up(3.0));
        }
        note(&shared, "web", &target, Reach::Down("refused".into()));
        note(&shared, "web", &ssh("old", 22), Reach::Up(1.0));
        note(&shared, "gone", &target, Reach::Up(1.0));
        let shared = lock(&shared);
        let server = &shared.servers["web"];
        assert_eq!(server.reach, Reach::Down("refused".into()));
        assert_eq!((server.history.len(), server.history.back()), (HISTORY, Some(&None)));
        assert_eq!(shared.servers.len(), 1);
    }

    #[test]
    fn a_ping_finds_a_server_that_answers_and_one_that_does_not() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let up = listener.local_addr().unwrap().port();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let down = closed.local_addr().unwrap().port();
        drop(closed);
        let tcp = |port| Target::Tcp { host: "127.0.0.1".into(), port, proxy: None };
        let profiles = [Profile::new("up", "", tcp(up)), Profile::new("down", "", tcp(down))];
        let (fleet, open) = (Fleet::default(), Open::new());
        let ctx = egui::Context::default();
        // Watching alone asks nobody.
        fleet.tick(runtime.handle(), &ctx, &profiles, &open);
        assert!(!fleet.is_looking() && !fleet.is_shown());
        assert_eq!(fleet.views(&profiles, &open, true)[0].reach, Reach::Unknown);
        lock(&fleet.shared).by_hand = true;
        let look = |profiles: &[Profile]| {
            fleet.ask(runtime.handle(), &ctx, profiles);
            let start = Instant::now();
            while fleet.is_looking() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let answers = |profiles: &[Profile]| -> Vec<usize> {
            fleet.views(profiles, &open, true).iter().map(|view| view.history.len()).collect()
        };
        look(&profiles);
        let views = fleet.views(&profiles, &open, true);
        assert!(matches!(views[0].reach, Reach::Up(_)), "{:?}", views[0].reach);
        assert!(matches!(views[1].reach, Reach::Down(_)), "{:?}", views[1].reach);
        // The answers stay without watching.
        assert!(matches!(fleet.views(&profiles, &open, false)[0].reach, Reach::Up(_)));
        // Each is asked once; a new one does not have the others asked again.
        look(&profiles);
        assert_eq!(answers(&profiles), [1, 1]);
        let [first, second] = profiles;
        let more = [first, second, Profile::new("new", "", tcp(up))];
        look(&more);
        assert_eq!(answers(&more), [1, 1, 1]);
        fleet.look_again();
        look(&more);
        assert_eq!(answers(&more), [2, 2, 2]);
    }

    #[test]
    fn a_ping_asks_once_without_watching() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = Target::Tcp { host: "127.0.0.1".into(), port, proxy: None };
        let mut profiles = [Profile::new("up", "", target)];
        let (fleet, open) = (Fleet::default(), Open::new());
        let ctx = egui::Context::default();
        assert!(!fleet.is_shown());
        for times in 1..3 {
            fleet.ping(runtime.handle(), &ctx, &profiles);
            let start = Instant::now();
            while fleet.is_looking() && start.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let view = fleet.views(&profiles, &open, false).remove(0);
            assert!(matches!(view.reach, Reach::Up(_)), "{:?}", view.reach);
            assert_eq!(view.history.len(), times);
        }
        assert!(fleet.is_shown());
        // An answer is not shown for a profile edited since.
        let before = profiles[0].target.clone();
        profiles[0].target = ssh("elsewhere", 22);
        assert_eq!(fleet.views(&profiles, &open, false)[0].reach, Reach::Unknown);
        profiles[0].target = before;
        assert!(matches!(fleet.views(&profiles, &open, false)[0].reach, Reach::Up(_)));
    }
}
