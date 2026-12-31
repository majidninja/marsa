//! `wharfterm ssh`: work out where to connect and how to log in, from the
//! command line and `~/.ssh/config`, then open the session.
//!
//! Login methods are tried in the order OpenSSH uses: the agent, key files,
//! then a password typed by the user. They are tried one after the other on
//! one connection, which is opened again only if the server ended it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use wharfterm_core::proxy::Proxy;
use wharfterm_core::secrets::{KeychainStore, SecretKind};
use wharfterm_core::sftp::Sftp;
use wharfterm_core::ssh_config::{self, HostConfig, Query};
use wharfterm_core::transport::mosh;
use wharfterm_core::transport::ssh::hop::Via;
use wharfterm_core::transport::ssh::{self as transport, Pending, Running, SshAuth, SshOptions};
use wharfterm_core::tunnel::Spec;
use wharfterm_core::{Error, Session, known_hosts};

use crate::miftah_watch::Hop;
use crate::saved::{self, Ask, Question, Saved};

/// Key files tried when the configuration names none, inside `~/.ssh`.
const DEFAULT_KEYS: [&str; 4] = ["id_ed25519", "id_mldsa44_ed25519", "id_ecdsa", "id_rsa"];

/// How many times a wrong password may be typed again.
const PASSWORD_TRIES: usize = 3;

/// `[user@]host[:port]` as typed on the command line.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

pub fn parse_target(text: &str) -> Result<Target, String> {
    let invalid = || format!("invalid target: {text} (expected [user@]host[:port])");
    // The last `@` splits: a user name may contain one, a host name cannot.
    let (user, rest) = match text.rsplit_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, text),
    };
    let (host, port) = match rest.strip_prefix('[') {
        // `[address]` or `[address]:port`, for IPv6.
        Some(bracketed) => match bracketed.split_once(']') {
            Some((host, "")) => (host, None),
            Some((host, after)) => (host, Some(after.strip_prefix(':').ok_or_else(invalid)?)),
            None => return Err(invalid()),
        },
        None => match rest.rsplit_once(':') {
            // Several colons without brackets: a bare IPv6 address.
            Some((host, port)) if !host.contains(':') => (host, Some(port)),
            _ => (rest, None),
        },
    };
    let port = match port {
        Some(port) => match port.parse() {
            Ok(number) if number != 0 => Some(number),
            _ => return Err(format!("invalid port: {port}")),
        },
        None => None,
    };
    if host.is_empty() || user == Some("") {
        return Err(invalid());
    }
    Ok(Target { user: user.map(str::to_string), host: host.to_string(), port })
}

/// One way of logging in.
#[derive(Debug, PartialEq, Eq)]
enum Method {
    Agent,
    Key(PathBuf),
    Password,
}

/// Everything decided before the first packet is sent.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    host: String,
    port: u16,
    user: String,
    methods: Vec<Method>,
    /// `ProxyJump`: the hosts to go through, first hop first.
    jumps: Vec<String>,
}

/// What the plan needs to know about this machine.
struct Local<'a> {
    user: Option<&'a str>,
    home: Option<&'a Path>,
    /// Is there an SSH agent to ask?
    agent: bool,
    /// Try `~/.ssh/id_*` when `~/.ssh/config` names no key (OpenSSH does;
    /// the window does not, so a profile asks for no key it was not given).
    default_keys: bool,
}

/// Combine the command line (which wins), the configuration file and the
/// defaults. `exists` says whether a key file is there to be tried.
fn plan(
    target: &Target,
    config: &HostConfig,
    local: &Local,
    exists: impl Fn(&Path) -> bool,
) -> Result<Plan, String> {
    // `none` (also from `-J none`) means no jump host.
    let jumps = config.proxy_jump.iter().filter(|jumps| !jumps.eq_ignore_ascii_case("none"));
    let jumps = jumps.flat_map(|jumps| jumps.split(','));
    let jumps: Vec<String> =
        jumps.map(str::trim).filter(|j| !j.is_empty()).map(Into::into).collect();
    if let Some(bad) = jumps.iter().find(|jump| jump.contains("://")) {
        return Err(format!(
            "ProxyJump {bad}: ssh:// addresses are not supported, use user@host:port"
        ));
    }
    let user = target.user.as_deref().or(config.user.as_deref()).or(local.user);
    let user = user.ok_or("no user name: use user@host")?;
    let keys = if config.identity_files.is_empty() {
        let ssh_dir = local.home.filter(|_| local.default_keys).map(|home| home.join(".ssh"));
        ssh_dir.iter().flat_map(|dir| DEFAULT_KEYS.map(|name| dir.join(name))).collect()
    } else {
        config.identity_files.clone()
    };
    let mut methods = Vec::new();
    if local.agent {
        methods.push(Method::Agent);
    }
    methods.extend(keys.into_iter().filter(|key| exists(key)).map(Method::Key));
    methods.push(Method::Password);
    Ok(Plan {
        host: config.host_name.clone().unwrap_or_else(|| target.host.clone()),
        port: target.port.or(config.port).unwrap_or(22),
        user: user.to_string(),
        methods,
        jumps,
    })
}

/// Try `key` before anything else: an agent holding many keys could use up
/// the server's attempts before the chosen one is offered.
fn put_key_first(methods: &mut Vec<Method>, key: PathBuf) {
    methods.retain(|method| *method != Method::Key(key.clone()));
    methods.insert(0, Method::Key(key));
}

/// The `[user@]host[:port]` text for a saved SSH profile. The default port
/// is left out so that a `Port` in `~/.ssh/config` applies.
pub fn profile_target(host: &str, port: u16, user: Option<&str>) -> String {
    let user = user.map(|user| format!("{user}@")).unwrap_or_default();
    let port = if port == 22 { String::new() } else { format!(":{port}") };
    format!("{user}{host}{port}")
}

/// Open an SSH session to `target` with a terminal of `size`, asking the
/// user (through `ask`) for whatever is needed. `profile` is the saved
/// profile being opened, if any: its password and passphrase are looked up
/// in the system keychain. `keepalive` is how often the server is asked for
/// a sign of life; `route` the jump hosts and proxy asked for. The error is
/// a message for the user.
pub async fn connect<A: Ask + Sync + ?Sized>(
    target: &str,
    route: &Route,
    profile: Option<&str>,
    keepalive: Option<Duration>,
    size: (u16, u16),
    ask: &A,
) -> Result<Session, String> {
    login::<Session, A>(target, route, profile, keepalive, size, ask, None).await
}

/// How to reach a server, beyond `~/.ssh/config`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Route {
    /// Jump hosts (`a,b` or `none`) instead of the config's `ProxyJump`.
    pub jump: Option<String>,
    /// The proxy for the TCP connection (to the first jump host if any).
    pub proxy: Option<Proxy>,
    /// Forward X11 from the shell to this machine's display (`-X`).
    pub x11: bool,
    /// A private key file to try first (`~/` is the home directory).
    pub key: Option<String>,
    /// Also try `~/.ssh/id_ed25519` and the other [`DEFAULT_KEYS`] when
    /// `~/.ssh/config` names no key, like OpenSSH (`wharfterm ssh`). Off for
    /// profiles and the window: only the key ticked in the profile is used.
    pub default_keys: bool,
    /// Refuse the server unless the key exchange is post-quantum. Jump hosts
    /// only pass on what is encrypted already, so they are not held to it.
    pub post_quantum_only: bool,
    /// Run the shell over Mosh; the SSH connection stays for files and
    /// tunnels.
    pub mosh: bool,
}

/// Like [`connect`], then start the forwards `specs` ask for on the same
/// connection. They run until the shell ends (a listener also stops when
/// its `Running` is dropped). Like OpenSSH, a forward that cannot start
/// does not stop the shell: its entry is the message for the user.
pub async fn connect_with_tunnels<A: Ask + Sync + ?Sized>(
    target: &str,
    route: &Route,
    profile: Option<&str>,
    keepalive: Option<Duration>,
    size: (u16, u16),
    ask: &A,
    specs: &[Spec],
) -> Result<(Session, Tunnels), String> {
    let login =
        login::<transport::Connection, A>(target, route, profile, keepalive, size, ask, None);
    let connection = login.await?;
    let (session, mosh) = match route.mosh {
        true => {
            let started = mosh::start(&connection, size).await.map_err(|e| e.to_string())?;
            (started.0, Some(started.1))
        }
        false => (connection.shell(TERM, size).await.map_err(|e| e.to_string())?, None),
    };
    let mut list = Vec::new();
    for spec in specs {
        let started = connection.start(spec).await.map_err(|e| e.to_string());
        list.push((spec.clone(), started));
    }
    Ok((session, Tunnels { connection: Some(Arc::new(connection)), list, mosh, desktop: None }))
}

/// A forward and how its start went.
pub type Tunnel = (Spec, Result<Running, String>);

/// The forwards on an SSH session's connection, and the connection itself
/// so more can be started (none for other sessions).
#[derive(Default)]
pub struct Tunnels {
    pub connection: Option<Arc<transport::Connection>>,
    pub list: Vec<Tunnel>,
    /// How the shell's own link is doing, when it runs over Mosh.
    pub mosh: Option<mosh::Link>,
    /// The session is this desktop, not a shell.
    pub desktop: Option<wharfterm_core::desktop::Desktop>,
}

/// One line for the user about a forward: where it listens, or why not.
pub fn describe((spec, started): &Tunnel) -> String {
    match started {
        Ok(Running::Listener(forward)) => format!("{spec}: on {}", forward.local_addr()),
        Ok(Running::Remote { address, port, .. }) => {
            format!("{spec}: server port {address}:{port}")
        }
        Err(e) => format!("{spec}: failed: {e}"),
    }
}

/// The terminal type announced to the server.
const TERM: &str = "xterm-256color";

/// What `wharfterm ssh` was given.
#[derive(Debug, PartialEq, Eq)]
pub struct Args {
    /// `[user@]host[:port]`.
    pub target: String,
    /// `-J`: the hosts to go through (`a,b` or `none`), instead of the
    /// configuration file's `ProxyJump`.
    pub jump: Option<String>,
    pub specs: Vec<Spec>,
    /// `-X`: forward X11.
    pub x11: bool,
    /// `-i`: a private key file to try first.
    pub key: Option<String>,
}

/// Split `wharfterm ssh` arguments into the target, its jump hosts, key file and
/// forwards: `-J`, `-i`, `-L`, `-R`, `-D` each followed by a value, or with
/// it attached (`-D1080`); `-X` alone.
pub fn parse_args(args: &[&str]) -> Result<Args, String> {
    let mut target = None;
    let mut jump = None;
    let mut specs = Vec::new();
    let mut x11 = false;
    let mut key = None;
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        if arg == "-X" {
            x11 = true;
            continue;
        }
        let flag = match arg.strip_prefix('-').and_then(|f| f.chars().next()) {
            Some(flag @ ('J' | 'i' | 'L' | 'R' | 'D')) => flag,
            Some(_) => return Err(format!("unknown option {arg}")),
            None if target.is_none() => {
                target = Some(arg.to_owned());
                continue;
            }
            None => return Err(format!("unexpected argument {arg}")),
        };
        let attached = &arg[2..];
        // An attached value must not take the next argument with it.
        let text = match attached.is_empty() {
            false => attached,
            true => *rest.next().ok_or_else(|| format!("-{flag} needs a value"))?,
        };
        match flag {
            'J' if jump.replace(text.to_owned()).is_some() => return Err("-J given twice".into()),
            'i' if key.replace(text.to_owned()).is_some() => return Err("-i given twice".into()),
            'J' | 'i' => {}
            _ => specs.push(Spec::parse(flag, text)?),
        }
    }
    Ok(Args { target: target.ok_or("no host given")?, jump, specs, x11, key })
}

/// Open SFTP to `target`, logging in like [`connect`].
pub async fn sftp<A: Ask + Sync + ?Sized>(
    target: &str,
    route: &Route,
    profile: Option<&str>,
    ask: &A,
) -> Result<Sftp, String> {
    login::<Sftp, A>(target, route, profile, None, (80, 24), ask, None).await
}

/// Open SFTP on the server `hop` leads to from the server of `via`, where
/// `ssh` was typed. First with the keys found there; if they are not enough,
/// by logging in from here through it, with the password that was typed, a
/// saved one or one `ask` gives. Also returns the way there, for hops
/// further on.
pub async fn hop<A: Ask + Sync + ?Sized>(
    via: &Via,
    hop: &Hop,
    ask: &A,
) -> Result<(Sftp, Via), String> {
    let next = via.next(hop.command.clone(), &hop.who.user);
    if let Ok(sftp) = next.sftp().await {
        return Ok((sftp, next));
    }
    let place = via.place(&hop.command, &hop.who.user).await;
    if place.proxied {
        return Err(format!(
            "{} is behind another jump host: files there need a key that logs in without a \
             password",
            hop.command.host
        ));
    }
    let mut options = SshOptions::new(&place.host, &hop.who.user);
    options.port = place.port;
    options.known_hosts = known_hosts::default_path();
    // Keys the user accepted on the server where they typed `ssh`.
    options.trusted_host_keys = via.accepted_keys(&place).await;
    options.via = Some(via.clone());
    let name = format!("ssh://{}@{}:{}", options.user, options.host, options.port);
    let saved = Saved::new(Arc::new(KeychainStore::new()), name);
    let typed: Result<transport::Connection, Error> = match &hop.password {
        Some(password) => {
            let door = Door::new(&options, ask);
            let auth = SshAuth::Password(password.expose().to_owned());
            let result = door.log_in(auth).await;
            door.opened(result).await
        }
        None => Err(Error::Auth(options.user.clone())),
    };
    let connection = match typed {
        // A saved password is this computer's secret, and the keys above
        // are only what the server in between says: it goes to a server
        // whose key this computer knows, or the person accepts here.
        Err(Error::Auth(_)) => {
            let options = SshOptions { trusted_host_keys: Vec::new(), ..options };
            let door = Door::new(&options, ask);
            let result = match door.log_in(SshAuth::None).await {
                Err(Error::Auth(_)) => try_password(&door, &saved).await,
                result => result,
            };
            door.opened(result).await
        }
        result => result,
    };
    let next = Via::new(Arc::new(connection.map_err(|e| e.to_string())?));
    let sftp = next.sftp().await.map_err(|e| e.to_string())?;
    Ok((sftp, next))
}

/// Log in to `target` for forwards alone, without a shell, like [`connect`].
pub async fn connection<A: Ask + Sync + ?Sized>(
    target: &str,
    route: &Route,
    profile: Option<&str>,
    keepalive: Option<Duration>,
    ask: &A,
) -> Result<transport::Connection, String> {
    login::<transport::Connection, A>(target, route, profile, keepalive, (80, 24), ask, None).await
}

/// Like [`connection`], but to `host` behind `target`: log in to `target`,
/// and through it to `host` with a login of its own (`key`: a key file to try
/// first). The error says which of the two it is about.
pub async fn connection_behind<A: Ask + Sync + ?Sized>(
    target: &str,
    route: &Route,
    profile: Option<&str>,
    (host, key): (&str, Option<String>),
    keepalive: Option<Duration>,
    ask: &A,
) -> Result<transport::Connection, String> {
    let size = (80, 24);
    let first = login::<Checked, A>(target, route, profile, keepalive, size, ask, None);
    let Checked(first) = first.await.map_err(|e| format!("{target}: {e}"))?;
    let route = &Route { key, ..Route::default() };
    let second = login::<transport::Connection, A>(
        host,
        route,
        None,
        keepalive,
        size,
        ask,
        Some(Some(first)),
    );
    second.await.map_err(|e| format!("{host}: {e}"))
}

/// Log in to `target` for file copies (SCP), like [`connect`].
pub async fn copier<A: Ask + Sync + ?Sized>(
    target: &str,
    ask: &A,
) -> Result<transport::Connection, String> {
    let route = &Route::default();
    login::<transport::Connection, A>(target, route, None, None, (80, 24), ask, None).await
}

/// What a login opens: a shell session, SFTP, or a connection for copies.
pub trait Opened: Sized + Send {
    /// On the connection `pending`, where a login was just accepted.
    fn open(pending: Pending) -> impl Future<Output = Result<Self, Error>> + Send;
}

impl Opened for transport::Connection {
    fn open(pending: Pending) -> impl Future<Output = Result<Self, Error>> + Send {
        pending.connection()
    }
}

impl Opened for Session {
    fn open(pending: Pending) -> impl Future<Output = Result<Self, Error>> + Send {
        pending.shell()
    }
}

impl Opened for Sftp {
    fn open(pending: Pending) -> impl Future<Output = Result<Self, Error>> + Send {
        pending.sftp()
    }
}

/// A login that worked, kept as the options that made it work (with the
/// host key the person accepted): a jump host, logged in to again for real
/// as the first part of the next connection.
struct Checked(SshOptions);

impl Opened for Checked {
    async fn open(pending: Pending) -> Result<Self, Error> {
        Ok(Checked(pending.options().clone()))
    }
}

/// The connection a login is tried on: opened by the first try, and used by
/// each one after it, so a refused key or password does not cost a new
/// connection. It is opened again only when the server has ended it.
struct Door<'a, A: ?Sized> {
    options: &'a SshOptions,
    ask: &'a A,
    pending: tokio::sync::Mutex<Option<Pending>>,
}

impl<'a, A: Ask + Sync + ?Sized> Door<'a, A> {
    fn new(options: &'a SshOptions, ask: &'a A) -> Self {
        Door { options, ask, pending: tokio::sync::Mutex::new(None) }
    }

    /// Try one way of logging in. [`Error::Auth`]: not this way.
    async fn log_in(&self, auth: SshAuth) -> Result<(), Error> {
        let mut pending = self.pending.lock().await;
        let mut again = true;
        loop {
            let open = match pending.take() {
                Some(open) if !open.is_closed() => open,
                _ => reach(self.options, self.ask).await?,
            };
            let open = pending.insert(open);
            let worn = open.is_worn();
            match open.log_in(auth.clone()).await {
                // The server's own answer, or a key file that was not sent.
                Err(e @ (Error::Auth(_) | Error::KeyFile { .. } | Error::KeyEncrypted { .. })) => {
                    return Err(e);
                }
                // A server allows a number of refused tries and some time
                // on one connection, then ends it. What it would say to
                // this try is only known on a new one.
                Err(_) if worn && again && open.is_closed() => {
                    again = false;
                    *pending = None;
                }
                result => return result,
            }
        }
    }

    /// Whether offering a key can work, as far as the server has said.
    async fn takes_keys(&self) -> bool {
        self.pending.lock().await.as_ref().is_none_or(Pending::takes_keys)
    }

    /// What the login was for, when `result` says it was accepted.
    async fn opened<T: Opened>(self, result: Result<(), Error>) -> Result<T, Error> {
        result?;
        match self.pending.into_inner() {
            Some(pending) => T::open(pending).await,
            None => Err(Error::Auth(self.options.user.clone())),
        }
    }
}

/// Log in to `target`. `route`: the jump hosts asked for instead of the
/// configuration file's `ProxyJump`, and the proxy for the first TCP
/// connection. `jump`: `None` to follow those jump hosts, or the already
/// checked hop to go through (a hop's own `ProxyJump` is not followed: the
/// chain is the target's).
async fn login<T: Opened, A: Ask + Sync + ?Sized>(
    target: &str,
    route: &Route,
    profile: Option<&str>,
    keepalive: Option<Duration>,
    size: (u16, u16),
    ask: &A,
    jump: Option<Option<SshOptions>>,
) -> Result<T, String> {
    let target = parse_target(target)?;
    let home = std::env::home_dir();
    let local_user = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok();
    let query = Query {
        host: &target.host,
        user: target.user.as_deref(),
        local_user: local_user.as_deref(),
        home: home.as_deref(),
    };
    let mut config = match ssh_config::default_path() {
        Some(path) if path.exists() => ssh_config::lookup_file(&path, &query)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?,
        _ => HostConfig::default(),
    };
    if let Some(via) = &route.jump {
        config.proxy_jump = Some(via.clone());
    }
    let local = Local {
        user: local_user.as_deref(),
        home: home.as_deref(),
        // The Windows agent is a fixed named pipe: the only way to know is to try.
        agent: cfg!(windows) || std::env::var_os("SSH_AUTH_SOCK").is_some_and(|s| !s.is_empty()),
        default_keys: route.default_keys,
    };
    let mut plan = plan(&target, &config, &local, |key| key.exists())?;
    if let Some(key) = &route.key {
        let key = ssh_config::expand_home(key, home.as_deref());
        if !key.is_file() {
            return Err(format!("the key file {} does not exist", key.display()));
        }
        put_key_first(&mut plan.methods, key);
    }
    let jump = match jump {
        Some(given) => given,
        None => {
            // Each hop is logged in to (asking what it needs) through the
            // ones before it; the proxy only carries the first.
            let mut previous: Option<SshOptions> = None;
            for hop in &plan.jumps {
                let proxy = if previous.is_none() { route.proxy.clone() } else { None };
                let default_keys = route.default_keys;
                let route = &Route { proxy, default_keys, ..Route::default() };
                let checking =
                    login::<Checked, A>(hop, route, None, None, size, ask, Some(previous));
                let Checked(options) =
                    Box::pin(checking).await.map_err(|e| format!("{hop}: {e}"))?;
                previous = Some(options);
            }
            previous
        }
    };

    let mut options = SshOptions::new(plan.host, plan.user);
    if jump.is_none() {
        options.proxy = route.proxy.clone();
    }
    options.jump = jump.map(Box::new);
    options.port = plan.port;
    (options.cols, options.rows) = size;
    options.keepalive = keepalive;
    options.post_quantum_only = route.post_quantum_only;
    if route.x11 {
        options.x11 = Some(wharfterm_core::x_server::forwarding().await?);
    }
    options.known_hosts = known_hosts::default_path();
    if options.known_hosts.is_none() {
        return Err("no home directory, so no known_hosts file to check the host key".into());
    }

    // Secrets are filed under the profile, or under the place for a target
    // typed on the command line.
    let name = match profile {
        Some(profile) if wharfterm_core::secrets::is_reserved(profile) => {
            return Err(format!("\"{profile}\" cannot be the name of a profile"));
        }
        Some(profile) => profile.to_string(),
        None => format!("ssh://{}@{}:{}", options.user, options.host, options.port),
    };
    let saved = Saved::new(Arc::new(KeychainStore::new()), name);
    let options = &options;

    let door = Door::new(options, ask);
    // First with nothing at all, as OpenSSH does. It reaches the server and
    // settles its host key, so that an unreachable or untrusted host fails
    // without a password question, and the refusal names the ways the
    // server takes. A server that lets anybody in needs nothing more.
    let ways = std::iter::once(None).chain(plan.methods.into_iter().map(Some));
    for way in ways {
        let result = match way {
            None => door.log_in(SshAuth::None).await,
            // The server said it takes no keys: offering them only uses up
            // the tries it allows.
            Some(Method::Agent | Method::Key(_)) if !door.takes_keys().await => continue,
            Some(Method::Agent) => door.log_in(SshAuth::Agent { socket: None }).await,
            Some(Method::Key(path)) => try_key(&door, &saved, path).await,
            Some(Method::Password) => try_password(&door, &saved).await,
        };
        match result {
            Ok(()) => return door.opened(Ok(())).await.map_err(|e| e.to_string()),
            // Not this way: go on to the next method.
            Err(Error::Auth(_)) => {}
            Err(e @ (Error::Agent(_) | Error::KeyFile { .. } | Error::KeyEncrypted { .. })) => {
                ask.tell(&e.to_string());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(Error::Auth(options.user.clone()).to_string())
}

/// Log in with a key file. If it is encrypted, the saved passphrase is tried
/// before the user is asked for one.
async fn try_key<A: Ask + Sync + ?Sized>(
    door: &Door<'_, A>,
    saved: &Saved,
    path: PathBuf,
) -> Result<(), Error> {
    if let Some(warning) = transport::key_file_warning(&path) {
        door.ask.tell(&warning);
    }
    let auth = SshAuth::KeyFile { path: path.clone(), passphrase: None };
    let name = match door.log_in(auth).await {
        Err(Error::KeyEncrypted { path }) => path,
        result => return result,
    };
    let question = Question {
        kind: SecretKind::Passphrase,
        what: "passphrase",
        prompt: &format!("Passphrase for {name}: "),
        tries: 1,
        // With a passphrase, a key file that cannot be read is a wrong passphrase.
        wrong: |e| matches!(e, Error::KeyFile { .. }),
    };
    let attempt = |passphrase| {
        door.log_in(SshAuth::KeyFile { path: path.clone(), passphrase: Some(passphrase) })
    };
    let accepted = saved::login(saved, door.ask, &question, attempt).await?;
    accepted.ok_or(Error::KeyEncrypted { path: name })
}

/// Log in with the saved password, or with one the user types.
async fn try_password<A: Ask + Sync + ?Sized>(
    door: &Door<'_, A>,
    saved: &Saved,
) -> Result<(), Error> {
    let options = door.options;
    let question = Question {
        kind: SecretKind::Password,
        what: "password",
        prompt: &format!("{}@{}'s password: ", options.user, options.host),
        tries: PASSWORD_TRIES,
        wrong: |e| matches!(e, Error::Auth(_)),
    };
    let attempt = |password| door.log_in(SshAuth::Password(password));
    let accepted = saved::login(saved, door.ask, &question, attempt).await?;
    accepted.ok_or_else(|| Error::Auth(options.user.clone()))
}

/// Open the connection, without logging in. A server whose key is not in
/// `known_hosts` is connected to only after the user has seen the
/// fingerprint and said yes; the key is then recorded.
async fn reach<A: Ask + Sync + ?Sized>(options: &SshOptions, ask: &A) -> Result<Pending, Error> {
    match transport::reach(options.clone()).await {
        Err(Error::HostKeyUnknown { fingerprint, key }) => {
            // Known by a key of another type, the server was asked for that
            // one and still showed this: not the question of a new server.
            let text = options.known_hosts.as_deref().and_then(|path| known_hosts::read(path).ok());
            let known =
                text.map(|text| known_hosts::known_types(&text, &options.host, options.port));
            let known: Vec<String> =
                known.unwrap_or_default().iter().map(ToString::to_string).collect();
            let what = match known.is_empty() {
                true => "is not known".to_owned(),
                false => format!(
                    "is known by another key ({}), and now shows one of the type {} that is \
                     not known.\nA server does not change its key by itself: it was set up \
                     again, or someone sits between you and it",
                    known.join(", "),
                    key.algorithm()
                ),
            };
            let accepted = ask.confirm(&format!(
                "The server {} (port {}) {what}.\n\
                 Its host key fingerprint is {fingerprint}.\n\
                 Trust this key and continue connecting (yes/no)? ",
                options.host, options.port
            ));
            match &options.known_hosts {
                Some(path) if accepted => {
                    known_hosts::add(path, &options.host, options.port, &key)?;
                    transport::reach(options.clone()).await
                }
                _ => Err(Error::HostKeyUnknown { fingerprint, key }),
            }
        }
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(user: Option<&str>, host: &str, port: Option<u16>) -> Target {
        Target { user: user.map(str::to_string), host: host.to_string(), port }
    }

    #[test]
    fn forwards_are_described() {
        let remote: Spec = "-R 9000:localhost:22".parse().unwrap();
        let traffic = Default::default();
        let started = Ok(Running::Remote { address: "0.0.0.0".into(), port: 9000, traffic });
        assert_eq!(
            describe(&(remote, started)),
            "-R localhost:9000:localhost:22: server port 0.0.0.0:9000"
        );
        let local: Spec = "-L 8080:db:5432".parse().unwrap();
        let failed = describe(&(local, Err("address in use".into())));
        assert_eq!(failed, "-L localhost:8080:db:5432: failed: address in use");
    }

    #[test]
    fn command_line_forwards() {
        let args = parse_args(&["-L", "8080:db:5432", "me@web", "-D1080"]).unwrap();
        assert_eq!((args.target.as_str(), args.jump), ("me@web", None));
        let shown: Vec<String> = args.specs.iter().map(ToString::to_string).collect();
        assert_eq!(shown, ["-L localhost:8080:db:5432", "-D localhost:1080"]);
        let plain =
            Args { target: "web".into(), jump: None, specs: Vec::new(), x11: false, key: None };
        assert_eq!(parse_args(&["web"]), Ok(plain));
        let args = parse_args(&["-X", "web", "-D1080"]).unwrap();
        assert!(args.x11 && args.specs.len() == 1);
        assert_eq!(parse_args(&["-Xy", "web"]).unwrap_err(), "unknown option -Xy");
        let args = parse_args(&["-J", "ops@a:2222,b", "web", "-Jx"]);
        assert_eq!(args.unwrap_err(), "-J given twice");
        let args = parse_args(&["-Jnone", "web"]).unwrap();
        assert_eq!((args.target.as_str(), args.jump.as_deref()), ("web", Some("none")));
        assert!(parse_args(&["web", "-J"]).is_err());
        let args = parse_args(&["-i", "~/.ssh/work", "web"]).unwrap();
        assert_eq!(args.key.as_deref(), Some("~/.ssh/work"));
        assert_eq!(parse_args(&["-ia", "-ib", "web"]).unwrap_err(), "-i given twice");
        assert!(parse_args(&["-L"]).is_err());
        assert!(parse_args(&["web", "-X", "1"]).is_err());
        assert!(parse_args(&["web", "other"]).is_err());
        assert!(parse_args(&["-D", "1080"]).is_err(), "no host");
        assert!(parse_args(&["web", "-R", "9000"]).is_err());
    }

    #[test]
    fn a_chosen_key_is_tried_first_and_once() {
        let chosen = PathBuf::from("/keys/work");
        let mut methods =
            vec![Method::Agent, Method::Key(chosen.clone()), Method::Key("/keys/b".into())];
        put_key_first(&mut methods, chosen.clone());
        let expected = [Method::Key(chosen), Method::Agent, Method::Key("/keys/b".into())];
        assert_eq!(methods, expected);
    }

    #[test]
    fn targets() {
        assert_eq!(parse_target("web"), Ok(target(None, "web", None)));
        assert_eq!(parse_target("me@web.test:22"), Ok(target(Some("me"), "web.test", Some(22))));
        assert_eq!(parse_target("a@b@web"), Ok(target(Some("a@b"), "web", None)));
        assert_eq!(parse_target("192.0.2.1:22"), Ok(target(None, "192.0.2.1", Some(22))));
        // IPv6: bare, in brackets, and in brackets with a port.
        assert_eq!(parse_target("me@2001:db8::1"), Ok(target(Some("me"), "2001:db8::1", None)));
        assert_eq!(parse_target("[2001:db8::1]"), Ok(target(None, "2001:db8::1", None)));
        assert_eq!(parse_target("[::1]:2022"), Ok(target(None, "::1", Some(2022))));

        for bad in ["", "@web", "me@", "web:", "web:0", "web:65536", "web:ssh", "[::1", "[::1]22"] {
            assert!(parse_target(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn plan_prefers_command_line_then_config_then_defaults() {
        let home = Path::new("/home/me");
        let local = Local { user: Some("me"), home: Some(home), agent: true, default_keys: true };
        let config = HostConfig {
            host_name: Some("web.internal.test".into()),
            user: Some("deploy".into()),
            port: Some(2222),
            identity_files: vec!["/keys/work".into(), "/keys/missing".into()],
            proxy_jump: None,
        };
        let exists = |key: &Path| !key.ends_with("missing") && !key.ends_with("id_ecdsa");

        let planned = plan(&target(None, "web", None), &config, &local, exists).unwrap();
        assert_eq!(planned.host, "web.internal.test");
        assert_eq!((planned.user.as_str(), planned.port), ("deploy", 2222));
        let expected = [Method::Agent, Method::Key("/keys/work".into()), Method::Password];
        assert_eq!(planned.methods, expected);

        let typed = target(Some("root"), "web", Some(22));
        let planned = plan(&typed, &config, &local, exists).unwrap();
        assert_eq!((planned.user.as_str(), planned.port), ("root", 22));

        // Nothing configured: local user, port 22, the default keys that exist.
        let local = Local { agent: false, ..local };
        let planned = plan(&target(None, "web", None), &HostConfig::default(), &local, exists);
        let ssh_dir = home.join(".ssh");
        let expected = Plan {
            host: "web".into(),
            port: 22,
            user: "me".into(),
            methods: vec![
                Method::Key(ssh_dir.join("id_ed25519")),
                Method::Key(ssh_dir.join("id_mldsa44_ed25519")),
                Method::Key(ssh_dir.join("id_rsa")),
                Method::Password,
            ],
            jumps: Vec::new(),
        };
        assert_eq!(planned, Ok(expected));

        // Profiles and the window: no guessed keys, so no passphrase question
        // for a host that only wants a password.
        let local = Local { default_keys: false, ..local };
        let planned = plan(&target(None, "web", None), &HostConfig::default(), &local, exists);
        assert_eq!(planned.unwrap().methods, [Method::Password]);
        // A key named for the host in ~/.ssh/config is still used.
        let config = HostConfig { identity_files: vec!["/keys/work".into()], ..Default::default() };
        let planned = plan(&target(None, "web", None), &config, &local, exists).unwrap();
        assert_eq!(planned.methods, [Method::Key("/keys/work".into()), Method::Password]);
    }

    #[test]
    fn plan_refuses_what_it_cannot_do() {
        let nobody = Local { user: None, home: None, agent: false, default_keys: true };
        let planned = plan(&target(None, "web", None), &HostConfig::default(), &nobody, |_| true);
        assert!(planned.unwrap_err().contains("no user name"));
        let typed = target(Some("me"), "web", None);
        let planned = plan(&typed, &HostConfig::default(), &nobody, |_| true).unwrap();
        assert_eq!(planned.methods, [Method::Password], "no home: no default keys");

        // A ProxyJump chain is split into hops; ssh:// forms are refused,
        // not silently connected around.
        let jumps = Some(" ops@bastion.test:2222, inner ".into());
        let config = HostConfig { proxy_jump: jumps, ..Default::default() };
        let planned = plan(&typed, &config, &nobody, |_| true).unwrap();
        assert_eq!(planned.jumps, ["ops@bastion.test:2222", "inner"]);
        let config = HostConfig { proxy_jump: Some("ssh://b".into()), ..Default::default() };
        assert!(plan(&typed, &config, &nobody, |_| true).unwrap_err().contains("ssh://"));
        // `-J none` switches a configured chain off.
        let config = HostConfig { proxy_jump: Some("None".into()), ..Default::default() };
        assert_eq!(plan(&typed, &config, &nobody, |_| true).unwrap().jumps, Vec::<String>::new());
    }
}
