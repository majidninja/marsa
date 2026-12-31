//! Opening a remote desktop (VNC, RDP): the way there, through an SSH
//! server when the profile says so, then the login with its questions.

use std::sync::Arc;
use std::time::Duration;

use wharfterm_core::desktop::{Desktop, Wire};
use wharfterm_core::proxy::Proxy;
use wharfterm_core::secrets::{KeychainStore, Secret, SecretKind, SecretStore};
use wharfterm_core::transport::rdp::{self, Login};
use wharfterm_core::transport::ssh::Connection;
use wharfterm_core::transport::{tcp, vnc};
use wharfterm_core::{Error, Session};

use crate::saved::{Ask, Question, Saved, login};
use crate::ssh;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often an SSH server on the way is asked for a sign of life.
const KEEPALIVE: Duration = Duration::from_secs(30);

/// The server, and how to get there.
pub struct Address<'a> {
    pub host: &'a str,
    pub port: u16,
    /// SSH servers to go through (`a,b`).
    pub jump: Option<&'a str>,
    pub proxy: Option<&'a Proxy>,
}

/// Who logs in to an RDP server.
pub struct User<'a> {
    pub name: Option<&'a str>,
    pub domain: Option<&'a str>,
}

/// Every try to log in needs a connection of its own; the SSH server on
/// the way stays.
struct Way<'a> {
    address: &'a Address<'a>,
    through: Option<Arc<Connection>>,
}

impl Way<'_> {
    async fn wire(&self) -> Result<Box<dyn Wire>, Error> {
        let Address { host, port, proxy, .. } = *self.address;
        match &self.through {
            Some(server) => server.reach(host, port).await,
            None => tcp::wire(proxy, host, port, CONNECT_TIMEOUT).await,
        }
    }
}

/// The SSH server to go through, and the ones before it.
fn servers(jump: Option<&str>) -> Option<(String, Option<String>)> {
    let jump = jump.map(str::trim).filter(|j| !j.is_empty() && !j.eq_ignore_ascii_case("none"))?;
    Some(match jump.rsplit_once(',') {
        Some((before, last)) => (last.trim().to_owned(), Some(before.trim().to_owned())),
        None => (jump.to_owned(), None),
    })
}

async fn way<'a, A: Ask + Sync + ?Sized>(
    address: &'a Address<'a>,
    ask: &A,
) -> Result<Way<'a>, String> {
    let through = match servers(address.jump) {
        Some((server, jump)) => {
            let route = ssh::Route { jump, proxy: address.proxy.cloned(), ..Default::default() };
            let connection = ssh::connection(&server, &route, None, Some(KEEPALIVE), ask).await;
            Some(Arc::new(connection.map_err(|e| format!("{server}: {e}"))?))
        }
        None => None,
    };
    Ok(Way { address, through })
}

fn saved(profile: Option<&str>, otherwise: String) -> Saved {
    let store: Arc<dyn SecretStore> = Arc::new(KeychainStore::new());
    // A profile is never given the secret of something that is not one.
    let profile = profile.filter(|name| !wharfterm_core::secrets::is_reserved(name));
    Saved::new(store, profile.map_or(otherwise, str::to_owned))
}

fn question(prompt: &str) -> Question<'_> {
    let wrong = |error: &Error| matches!(error, Error::Auth(_));
    Question { kind: SecretKind::Password, what: "password", prompt, tries: 3, wrong }
}

type Opened = (Session, ssh::Tunnels);

fn opened((session, desktop): (Session, Desktop), way: Way<'_>) -> Opened {
    let desktop = Some(desktop);
    (session, ssh::Tunnels { connection: way.through, desktop, ..Default::default() })
}

const NO_PASSWORD: &str = "not logged in: no password was accepted";

pub async fn vnc<A: Ask + Sync + ?Sized>(
    profile: Option<&str>,
    address: &Address<'_>,
    ask: &A,
) -> Result<Opened, String> {
    let way = way(address, ask).await?;
    let attempt = async |password: Option<&str>| vnc::connect(way.wire().await?, password).await;
    // Most ask for one, but only the server knows.
    let done = match attempt(None).await {
        Err(Error::Auth(_)) => {
            let Address { host, port, .. } = address;
            let saved = saved(profile, format!("vnc://{host}:{port}"));
            let prompt = format!("VNC password for {host}: ");
            let with = |password: String| {
                let attempt = &attempt;
                async move { attempt(Some(&password)).await }
            };
            login(&saved, ask, &question(&prompt), with).await
        }
        result => result.map(Some),
    };
    let done = done.map_err(|e| e.to_string())?.ok_or(NO_PASSWORD)?;
    Ok(opened(done, way))
}

/// `size`: the desktop's to start with, in pixels.
pub async fn rdp<A: Ask + Sync + ?Sized>(
    profile: Option<&str>,
    address: &Address<'_>,
    user: &User<'_>,
    size: (u16, u16),
    ask: &A,
) -> Result<Opened, String> {
    let way = way(address, ask).await?;
    let Address { host, port, jump, .. } = *address;
    // The same address may be another server behind an SSH server.
    let server = match jump {
        Some(jump) => format!("{host}:{port} via {jump}"),
        None => format!("{host}:{port}"),
    };
    let attempt = async |password: String| {
        let mut login = Login {
            host: host.to_owned(),
            user: user.name.unwrap_or_default().to_owned(),
            domain: user.domain.map(str::to_owned),
            password: Secret::new(password),
            known: rdp::accepted(&server),
            size,
        };
        let (fingerprint, changed) = match rdp::connect(way.wire().await?, &login).await {
            Err(Error::Certificate { fingerprint, changed }) => (fingerprint, changed),
            result => return result,
        };
        if !ask.confirm(&certificate_question(&server, &fingerprint, changed)) {
            return Err(Error::Certificate { fingerprint, changed });
        }
        rdp::accept(&server, &fingerprint)?;
        login.known = Some(fingerprint);
        rdp::connect(way.wire().await?, &login).await
    };
    let Some(name) = user.name else {
        // Some show a login of their own; the others need to know who.
        let done = attempt(String::new()).await.map_err(|e| match e {
            Error::Auth(_) => "this server wants to know who logs in: give the session a user \
                               name"
                .to_owned(),
            e => e.to_string(),
        });
        return Ok(opened(done?, way));
    };
    let saved = saved(profile, format!("rdp://{name}@{host}:{port}"));
    let prompt = format!("Password for {name} on {host}: ");
    let done = login(&saved, ask, &question(&prompt), &attempt).await;
    let done = done.map_err(|e| e.to_string())?.ok_or(NO_PASSWORD)?;
    Ok(opened(done, way))
}

fn certificate_question(server: &str, fingerprint: &str, changed: bool) -> String {
    let what = match changed {
        true => format!(
            "The certificate of {server} is NOT the one you accepted before.\n\
             Windows makes a new one now and then, but someone may also be in between."
        ),
        false => format!(
            "The certificate of {server} is not signed by anyone this computer trusts, \
             which is usual for a desktop."
        ),
    };
    format!("{what}\nIts SHA-256 fingerprint is {fingerprint}.\nTrust it and log in (yes/no)? ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_ssh_server_is_the_one_to_log_in_to() {
        assert_eq!(servers(Some("a@b:2")), Some(("a@b:2".into(), None)));
        assert_eq!(servers(Some("a, b ,c")), Some(("c".into(), Some("a, b".into()))));
        assert_eq!(servers(Some("none")), None);
        assert_eq!(servers(Some(" ")).or(servers(None)), None);
    }

    #[test]
    fn a_new_and_a_changed_certificate_ask_differently() {
        let new = certificate_question("pc:3389", "ab:cd", false);
        let changed = certificate_question("pc:3389", "ab:cd", true);
        assert!(new.contains("ab:cd") && changed.contains("ab:cd"));
        assert!(changed.contains("NOT the one") && !new.contains("NOT"));
    }
}
