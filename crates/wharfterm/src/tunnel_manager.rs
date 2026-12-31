//! Tunnels that run without a terminal tab. Each saved tunnel is a task on
//! the async runtime: it logs in (or joins the login another tunnel has on
//! the same server), starts its forward, and connects again when the
//! connection is lost. The window reads the states; nothing here draws.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use wharfterm_core::transport::ssh::{Connection, Running};
use wharfterm_core::tunnel::{HostLogin, SavedTunnel, Spec, Traffic};
use wharfterm_core::{Profile, Target};

use crate::dialogs::Asker;
use crate::saved::{Ask, Silent};
use crate::ssh;

/// How long a stopped tunnel may take to give its port back before the next
/// start goes ahead anyway.
const ENDING: Duration = Duration::from_secs(3);

/// How a tunnel is doing.
#[derive(Debug, Clone, Default)]
pub enum State {
    #[default]
    Stopped,
    Connecting,
    Running {
        /// Where connections are taken: an address here, or on the server.
        on: String,
        traffic: Traffic,
        since: Instant,
    },
    /// Lost or not reached; tried again at `at`.
    Waiting {
        why: String,
        at: Instant,
    },
    /// Given up, until started by hand.
    Failed(String),
}

impl State {
    /// Under way in some form: Stop makes sense.
    pub fn is_on(&self) -> bool {
        !matches!(self, State::Stopped | State::Failed(_))
    }

    pub fn is_running(&self) -> bool {
        matches!(self, State::Running { .. })
    }
}

/// The server a tunnel logs in to. Tunnels whose servers are equal share
/// one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// The profile whose saved password is used.
    pub profile: Option<String>,
    /// Always `Target::Ssh`, with no tunnels of its own.
    pub target: Target,
    /// The host logged in to through that server, where the forwards run.
    pub behind: Option<(String, HostLogin)>,
}

/// The server of `tunnel`: its profile's, or the one written in it.
pub fn server(tunnel: &SavedTunnel, profiles: &[Profile]) -> Result<Server, String> {
    let behind = tunnel.second_login().map(|(host, login)| (host.to_owned(), login.clone()));
    let Some(name) = &tunnel.profile else {
        if tunnel.host.trim().is_empty() {
            return Err("No SSH server is set".into());
        }
        let mut target = Target::ssh(&tunnel.host, tunnel.port, tunnel.user.clone());
        if let Target::Ssh { key, .. } = &mut target {
            key.clone_from(&tunnel.key);
        }
        return Ok(Server { profile: None, target, behind });
    };
    let profile = profiles.iter().find(|profile| profile.name == *name);
    let profile = profile.ok_or_else(|| format!("The session \"{name}\" is not there any more"))?;
    let mut target = profile.target.clone();
    match &mut target {
        // Those belong to the session's tab.
        Target::Ssh { tunnels, key, .. } => {
            tunnels.clear();
            if tunnel.key.is_some() {
                key.clone_from(&tunnel.key);
            }
        }
        _ => return Err(format!("The session \"{name}\" is not an SSH session")),
    }
    // With a key of its own the session's saved secrets are left alone: its
    // passphrase is another key's, and would be overwritten.
    let profile = tunnel.key.is_none().then(|| name.clone());
    Ok(Server { profile, target, behind })
}

/// Who answers a login's questions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asking {
    Person,
    /// An automatic try, which no one watches.
    Nobody,
}

/// Why a login failed.
#[derive(Debug)]
struct Refused {
    why: String,
    /// It needs an answer nobody gave, so trying again by itself is no use.
    asked: bool,
}

type LoginFuture = Pin<Box<dyn Future<Output = Result<Connection, Refused>> + Send>>;
type Login = Arc<dyn Fn(Server, Asking) -> LoginFuture + Send + Sync>;

async fn log_in(server: Server, asking: Asking, asker: Asker) -> Result<Connection, Refused> {
    match asking {
        Asking::Person => reach(server, &asker).await.map_err(|why| Refused { why, asked: false }),
        Asking::Nobody => {
            let silent = Silent::default();
            let result = reach(server, &silent).await;
            result.map_err(|why| Refused { why, asked: silent.asked() })
        }
    }
}

/// Log in to the server, and through it to the host behind it if there is
/// one.
async fn reach<A: Ask + Sync + ?Sized>(server: Server, ask: &A) -> Result<Connection, String> {
    let keepalive = server.target.keepalive();
    let Target::Ssh { host, port, user, jump, proxy, key, post_quantum_only, .. } = server.target
    else {
        return Err("not an SSH server".into());
    };
    let target = ssh::profile_target(&host, port, user.as_deref());
    let route = ssh::Route { jump, proxy, key, post_quantum_only, ..ssh::Route::default() };
    let profile = server.profile.as_deref();
    let Some((host, login)) = server.behind else {
        return ssh::connection(&target, &route, profile, keepalive, ask).await;
    };
    // Brackets keep the port apart from an IPv6 address.
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    let host = ssh::profile_target(&host, login.port, login.user.as_deref());
    let behind = (host.as_str(), login.key);
    ssh::connection_behind(&target, &route, profile, behind, keepalive, ask).await
}

/// A connection used by any number of tunnels, closed after the last one.
struct Shared(Connection);

impl Drop for Shared {
    fn drop(&mut self) {
        // Dropped on the runtime, by the tunnel tasks; when that is going
        // away the socket closes with it. Listeners and carried connections
        // hold the handle too, so letting go of it is not enough.
        if let Ok(runtime) = Handle::try_current() {
            let close = self.0.closer();
            runtime.spawn(close);
        }
    }
}

/// The connection to a server while a tunnel uses it. Locked during a
/// login, so tunnels started together log in once.
type Slot = Arc<tokio::sync::Mutex<Weak<Shared>>>;

#[derive(Clone)]
struct Logins {
    login: Login,
    slots: Arc<Mutex<Vec<(Server, Slot)>>>,
}

impl Logins {
    async fn get(&self, server: &Server, asking: Asking) -> Result<Arc<Shared>, Refused> {
        let slot = {
            let mut slots = lock(&self.slots);
            match slots.iter().find(|(there, _)| there == server) {
                Some((_, slot)) => slot.clone(),
                None => {
                    // Servers nobody is connected to any more go.
                    slots.retain(|(_, slot)| {
                        slot.try_lock().map_or(true, |held| held.strong_count() > 0)
                    });
                    let slot = Slot::default();
                    slots.push((server.clone(), slot.clone()));
                    slot
                }
            }
        };
        let mut held = slot.lock().await;
        if let Some(shared) = held.upgrade().filter(|shared| !shared.0.is_closed()) {
            return Ok(shared);
        }
        let shared = Arc::new(Shared((self.login)(server.clone(), asking).await?));
        *held = Arc::downgrade(&shared);
        Ok(shared)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A tunnel's task, as the window holds it. Dropping `stop` ends it.
struct Entry {
    state: Arc<Mutex<State>>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// The tunnels started in this window, by name.
pub struct Manager {
    runtime: Handle,
    logins: Logins,
    wake: Arc<dyn Fn() + Send + Sync>,
    entries: HashMap<String, Entry>,
    /// Stopped tunnels still giving their ports back.
    ending: Vec<JoinHandle<()>>,
}

impl Manager {
    /// `asker` puts login questions to the person; `wake` is called when a
    /// state changes.
    pub fn new(runtime: Handle, asker: Asker, wake: impl Fn() + Send + Sync + 'static) -> Manager {
        let login = move |server: Server, asking| -> LoginFuture {
            Box::pin(log_in(server, asking, asker.clone()))
        };
        Manager::with_login(runtime, Arc::new(login), wake)
    }

    fn with_login(
        runtime: Handle,
        login: Login,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Manager {
        let logins = Logins { login, slots: Arc::default() };
        let (entries, ending) = (HashMap::new(), Vec::new());
        Manager { runtime, logins, wake: Arc::new(wake), entries, ending }
    }

    /// Start `tunnel`, again if it is on. `at_launch`: started by itself, so
    /// a server not reached yet is tried again instead of given up.
    pub fn start(&mut self, tunnel: &SavedTunnel, profiles: &[Profile], at_launch: bool) {
        self.stop(&tunnel.name);
        self.ending.retain(|task| !task.is_finished());
        let ending = std::mem::take(&mut self.ending);
        let (first, server) = match server(tunnel, profiles) {
            Ok(server) => (State::Connecting, Some(server)),
            Err(why) => (State::Failed(why), None),
        };
        let state = Arc::new(Mutex::new(first));
        let (stop, stopped) = oneshot::channel();
        let worker = Worker {
            spec: tunnel.spec(),
            reconnect: tunnel.reconnect,
            logins: self.logins.clone(),
            state: state.clone(),
            wake: self.wake.clone(),
            active: Mutex::new(None),
        };
        let task = self.runtime.spawn(async move {
            for task in ending {
                let _ = tokio::time::timeout(ENDING, task).await;
            }
            let Some(server) = server else { return };
            tokio::select! {
                () = worker.run(&server, at_launch) => {}
                _ = stopped => {}
            }
            worker.end().await;
        });
        self.entries.insert(tunnel.name.clone(), Entry { state, stop, task });
    }

    /// Stop the tunnel: its port is given back and what it carries ends.
    pub fn stop(&mut self, name: &str) {
        if let Some(Entry { stop, task, .. }) = self.entries.remove(name) {
            drop(stop);
            self.ending.push(task);
        }
    }

    pub fn stop_all(&mut self) {
        let names: Vec<String> = self.entries.keys().cloned().collect();
        for name in names {
            self.stop(&name);
        }
    }

    /// Show `state` for `name`, with nothing behind it (pictures).
    #[cfg(test)]
    pub fn pretend(&mut self, name: &str, state: State) {
        let (state, (stop, _)) = (Arc::new(Mutex::new(state)), oneshot::channel());
        let task = self.runtime.spawn(async {});
        self.entries.insert(name.to_owned(), Entry { state, stop, task });
    }

    pub fn state(&self, name: &str) -> State {
        self.entries.get(name).map(|entry| lock(&entry.state).clone()).unwrap_or_default()
    }

    /// How many tunnels are up, and how many are on but not up.
    pub fn counts(&self) -> (usize, usize) {
        let states = self.entries.values().map(|entry| lock(&entry.state));
        states.fold((0, 0), |(up, waiting), state| match (state.is_running(), state.is_on()) {
            (true, _) => (up + 1, waiting),
            (false, true) => (up, waiting + 1),
            (false, false) => (up, waiting),
        })
    }
}

/// A forward that runs, and the connection it runs on.
struct Active {
    running: Running,
    shared: Arc<Shared>,
}

struct Worker {
    spec: Spec,
    reconnect: bool,
    logins: Logins,
    state: Arc<Mutex<State>>,
    wake: Arc<dyn Fn() + Send + Sync>,
    active: Mutex<Option<Active>>,
}

impl Worker {
    fn set(&self, state: State) {
        *lock(&self.state) = state;
        (self.wake)();
    }

    /// Keep the tunnel up until there is no point in going on.
    async fn run(&self, server: &Server, at_launch: bool) {
        // A first try by hand that fails is told at once: most likely
        // something is typed wrong. Later the server is known to be good.
        let mut persistent = at_launch;
        let mut asking = Asking::Person;
        let mut failed = 0;
        loop {
            self.set(State::Connecting);
            let (why, asked) = match self.connect(server, asking).await {
                Ok(shared) => {
                    (persistent, failed) = (true, 0);
                    let why = shared.0.closed().await;
                    drop(shared);
                    self.end().await;
                    (why, false)
                }
                Err(Refused { why, asked }) => (why, asked),
            };
            if asked {
                let why = "Connecting again needs a password or an answer: press Start";
                return self.set(State::Failed(why.into()));
            }
            if !(persistent && self.reconnect) {
                return self.set(State::Failed(why));
            }
            asking = Asking::Nobody;
            let delay = Duration::from_secs_f64(crate::window::reconnect_delay(failed));
            failed += 1;
            self.set(State::Waiting { why, at: Instant::now() + delay });
            tokio::time::sleep(delay).await;
        }
    }

    /// Log in and start the forward.
    async fn connect(&self, server: &Server, asking: Asking) -> Result<Arc<Shared>, Refused> {
        let shared = self.logins.get(server, asking).await?;
        let running = shared.0.start(&self.spec).await;
        let running =
            running.map_err(|e| Refused { why: describe_error(&self.spec, &e), asked: false })?;
        let on = match &running {
            Running::Listener(forward) => forward.local_addr().to_string(),
            Running::Remote { address, port, .. } => format!("{address}:{port} on the server"),
        };
        let traffic = running.traffic();
        *lock(&self.active) = Some(Active { running, shared: shared.clone() });
        self.set(State::Running { on, traffic, since: Instant::now() });
        Ok(shared)
    }

    /// Take the forward down, if it is up. Other tunnels on the connection
    /// go on.
    async fn end(&self) {
        let active = lock(&self.active).take();
        let Some(Active { running, shared }) = active else { return };
        let traffic = running.traffic();
        if let Running::Remote { address, port, .. } = &running
            && !shared.0.is_closed()
        {
            let cancelling = shared.0.cancel_remote(address, *port);
            let _ = tokio::time::timeout(Duration::from_secs(2), cancelling).await;
        }
        // The listener first, so no new connection slips in after the cut.
        drop(running);
        traffic.cut();
    }
}

/// Why a forward did not start; a port in use is the usual reason and gets
/// a sentence saying which.
fn describe_error(spec: &Spec, error: &wharfterm_core::Error) -> String {
    use std::io::ErrorKind;
    let port = match spec {
        Spec::Local { port, .. } | Spec::Dynamic { port, .. } => port,
        Spec::Remote { port, .. } => {
            return format!("The server does not open port {port}: {error}");
        }
    };
    match error {
        wharfterm_core::Error::Io(e) if e.kind() == ErrorKind::AddrInUse => {
            format!("Port {port} is already used by another program on this computer")
        }
        wharfterm_core::Error::Io(e) if e.kind() == ErrorKind::PermissionDenied => {
            format!("This computer does not let Wharfterm open port {port}: try one above 1023")
        }
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::{Algorithm, PrivateKey, PublicKey};
    use russh::server::{self, Auth, Msg, Session};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use wharfterm_core::transport::ssh::{SshAuth, SshOptions, open};

    /// An SSH server that lets anybody in and opens `direct-tcpip`.
    struct Sshd;

    impl server::Handler for Sshd {
        type Error = russh::Error;

        async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
            Ok(Auth::Accept)
        }

        async fn channel_open_direct_tcpip(
            &mut self,
            channel: russh::Channel<Msg>,
            host: &str,
            port: u32,
            _from: &str,
            _from_port: u32,
            reply: server::ChannelOpenHandle,
            _session: &mut Session,
        ) -> Result<(), Self::Error> {
            if let Ok(mut tcp) = TcpStream::connect((host, port as u16)).await {
                reply.accept().await;
                let mut stream = channel.into_stream();
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                });
            }
            Ok(())
        }
    }

    /// Start the server: its port, its key, and a switch that drops every
    /// connection it has.
    async fn sshd() -> (u16, PublicKey, tokio::sync::broadcast::Sender<()>) {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let public = key.public_key().clone();
        let mut config = server::Config::default();
        config.keys = vec![key];
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (kick, _) = tokio::sync::broadcast::channel(1);
        let kicked = kick.clone();
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                let (config, mut kicked) = (config.clone(), kicked.subscribe());
                tokio::spawn(async move {
                    // Through a pipe, so the connection can be cut.
                    let (mut pipe, end) = tokio::io::duplex(64 * 1024);
                    tokio::spawn(async move {
                        if let Ok(running) = server::run_stream(config, end, Sshd).await {
                            let _ = running.await;
                        }
                    });
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut near, &mut pipe) => {}
                        _ = kicked.recv() => {}
                    }
                });
            }
        });
        (port, public, kick)
    }

    /// A service that answers every connection with "pong".
    async fn service() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = tcp.write_all(b"pong").await;
                    let mut rest = Vec::new();
                    let _ = tcp.read_to_end(&mut rest).await;
                });
            }
        });
        port
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    fn tunnel(name: &str, spec: &str) -> SavedTunnel {
        SavedTunnel {
            name: name.into(),
            forward: spec.parse().unwrap(),
            profile: None,
            host: "127.0.0.1".into(),
            port: 22,
            user: Some("ada".into()),
            key: None,
            start: false,
            reconnect: true,
            login: None,
        }
    }

    /// A manager whose logins go to the test server, and how many there were.
    fn manager(port: u16, key: PublicKey) -> (Manager, Arc<AtomicU32>) {
        let logins = Arc::new(AtomicU32::new(0));
        let count = logins.clone();
        let login = move |_: Server, _| -> LoginFuture {
            count.fetch_add(1, Ordering::Relaxed);
            let mut options = SshOptions::new("127.0.0.1", "ada");
            options.port = port;
            options.auth = SshAuth::None;
            options.trusted_host_keys = vec![key.clone()];
            Box::pin(async move {
                let opened = open(options).await;
                opened.map_err(|e| Refused { why: e.to_string(), asked: false })
            })
        };
        (Manager::with_login(Handle::current(), Arc::new(login), || {}), logins)
    }

    async fn until(manager: &Manager, name: &str, done: impl Fn(&State) -> bool) -> State {
        for _ in 0..1000 {
            let state = manager.state(name);
            if done(&state) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{name} never got there: {:?}", manager.state(name));
    }

    async fn pong(port: u16) -> TcpStream {
        let mut tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut answer = [0; 4];
        let read = tokio::time::timeout(Duration::from_secs(10), tcp.read_exact(&mut answer));
        read.await.unwrap().unwrap();
        assert_eq!(&answer, b"pong");
        tcp
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn tunnels_share_a_login_and_stop_on_their_own() {
        let ((port, key, _kick), to) = (sshd().await, service().await);
        let (mut manager, logins) = manager(port, key);
        let (one, two) = (free_port(), free_port());
        let first = tunnel("one", &format!("-L 127.0.0.1:{one}:127.0.0.1:{to}"));
        manager.start(&first, &[], false);
        manager.start(&tunnel("two", &format!("-L 127.0.0.1:{two}:127.0.0.1:{to}")), &[], false);
        until(&manager, "one", State::is_running).await;
        until(&manager, "two", State::is_running).await;
        assert_eq!(logins.load(Ordering::Relaxed), 1, "one login for both");
        assert_eq!(manager.counts(), (2, 0));

        let mut held = pong(one).await;
        let State::Running { traffic, .. } = manager.state("one") else { panic!("not running") };
        assert_eq!((traffic.opened(), traffic.active()), (1, 1));
        manager.stop("one");
        assert!(matches!(manager.state("one"), State::Stopped));
        // What it carried ends, and the other tunnel does not notice.
        let mut rest = Vec::new();
        let ended = tokio::time::timeout(Duration::from_secs(10), held.read_to_end(&mut rest));
        let _ = ended.await.expect("the carried connection was cut");
        pong(two).await;

        // Started again right away: the port is free by then.
        manager.start(&first, &[], false);
        until(&manager, "one", State::is_running).await;
        pong(one).await;
        assert_eq!(logins.load(Ordering::Relaxed), 1, "still the same login");

        // With the last one stopped the login goes too.
        manager.stop_all();
        manager.start(&first, &[], false);
        until(&manager, "one", State::is_running).await;
        assert_eq!(logins.load(Ordering::Relaxed), 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_lost_connection_comes_back_by_itself() {
        let ((port, key, kick), to) = (sshd().await, service().await);
        let (mut manager, logins) = manager(port, key);
        let local = free_port();
        let kept = tunnel("kept", &format!("-L 127.0.0.1:{local}:127.0.0.1:{to}"));
        manager.start(&kept, &[], false);
        until(&manager, "kept", State::is_running).await;
        kick.send(()).unwrap();
        until(&manager, "kept", |state| matches!(state, State::Waiting { .. })).await;
        assert_eq!(manager.counts(), (0, 1));
        until(&manager, "kept", State::is_running).await;
        assert_eq!(logins.load(Ordering::Relaxed), 2);
        pong(local).await;

        // Not when it is told not to.
        manager.start(&SavedTunnel { reconnect: false, ..kept }, &[], false);
        until(&manager, "kept", State::is_running).await;
        kick.send(()).unwrap();
        until(&manager, "kept", |state| matches!(state, State::Failed(_))).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_first_try_that_fails_says_why() {
        let (port, key, _kick) = sshd().await;
        let (mut manager, _) = manager(port, key);
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let used = taken.local_addr().unwrap().port();
        let busy = tunnel("busy", &format!("-D 127.0.0.1:{used}"));
        manager.start(&busy, &[], false);
        let State::Failed(why) =
            until(&manager, "busy", |state| matches!(state, State::Failed(_))).await
        else {
            unreachable!()
        };
        assert!(why.starts_with(&format!("Port {used} is already used")), "{why}");
        // Started with Wharfterm it waits for the port instead.
        manager.start(&busy, &[], true);
        until(&manager, "busy", |state| matches!(state, State::Waiting { .. })).await;
        drop(taken);
        until(&manager, "busy", State::is_running).await;
    }

    #[test]
    fn servers_come_from_the_session_or_the_tunnel() {
        let mut target = Target::ssh("web1", 2222, Some("deploy".into()));
        if let Target::Ssh { tunnels, .. } = &mut target {
            tunnels.push("-D 1080".parse().unwrap());
        }
        let tcp = Target::Tcp { host: "h".into(), port: 1, proxy: None };
        let profiles = [Profile::new("web", "", target), Profile::new("raw", "", tcp)];
        let mut wanted = tunnel("t", "-D 1080");
        assert_eq!(server(&wanted, &profiles).unwrap().profile, None);
        wanted.profile = Some("web".into());
        let found = server(&wanted, &profiles).unwrap();
        assert_eq!(found.target, Target::ssh("web1", 2222, Some("deploy".into())));
        assert_eq!(found.profile.as_deref(), Some("web"), "its saved password is used");
        wanted.key = Some("~/.ssh/other".into());
        let found = server(&wanted, &profiles).unwrap();
        assert!(matches!(&found.target, Target::Ssh { key, .. } if *key == wanted.key));
        assert_eq!(found.profile, None, "another key leaves the session's passphrase alone");
        wanted.login = Some(HostLogin { user: None, port: 22, key: Some("~/.ssh/db".into()) });
        assert_eq!(server(&wanted, &profiles).unwrap().behind, None, "a proxy leads nowhere");
        wanted.forward = "-L 1:db:2".parse().unwrap();
        let (host, login) = server(&wanted, &profiles).unwrap().behind.unwrap();
        assert_eq!((host.as_str(), Some(login)), ("db", wanted.login.clone()));
        wanted.profile = Some("raw".into());
        assert!(server(&wanted, &profiles).unwrap_err().contains("not an SSH session"));
        wanted.profile = Some("gone".into());
        assert!(server(&wanted, &profiles).unwrap_err().contains("not there any more"));
        (wanted.profile, wanted.host) = (None, " ".into());
        assert!(server(&wanted, &profiles).is_err());
    }
}
