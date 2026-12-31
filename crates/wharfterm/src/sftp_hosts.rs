//! The SFTP panel of a pane: the session's own server and, while the user
//! has gone on from there with `ssh`, each server on the way, one shown at a
//! time.

use std::sync::Arc;

use eframe::egui;
use tokio::runtime::Handle;
use tokio::sync::watch;
use wharfterm_core::transport::ssh::hop::Via;

use crate::dialogs::Asker;
use crate::miftah_watch::Hop;
use crate::saved::Silent;
use crate::sftp_view::SftpView;
use crate::ssh;
use crate::style::{self, icon};

/// The way to a server, for the ones after it: `None` while its login runs,
/// `Some(None)` when that failed.
type Way = Option<Option<Via>>;

/// Wakes the window up when an answer arrives.
type Wake = Arc<dyn Fn() + Send + Sync>;

/// A server and its files.
struct Host {
    view: SftpView,
    /// How it was reached; `None` for the session's own server.
    hop: Option<Hop>,
    way: watch::Sender<Way>,
    /// The shell left it, but its transfers or edits still run.
    left: bool,
}

pub struct Hosts {
    /// The session's own server first, then those further on, then those
    /// that were left.
    hosts: Vec<Host>,
    shown: usize,
    runtime: Handle,
    asker: Asker,
    wake: Wake,
}

impl Hosts {
    /// The panel on the session's own server, shown by `view` and reached
    /// `via` its connection (without one, `ssh` typed there is not followed).
    pub fn new(
        view: SftpView,
        via: Option<Via>,
        runtime: &Handle,
        asker: Asker,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Hosts {
        let own = Host { view, hop: None, way: watch::Sender::new(Some(via)), left: false };
        let (runtime, wake) = (runtime.clone(), Arc::new(wake));
        Hosts { hosts: vec![own], shown: 0, runtime, asker, wake }
    }

    /// The server shown.
    pub fn shown(&self) -> &SftpView {
        &self.hosts[self.shown].view
    }

    #[cfg(test)]
    pub fn shown_mut(&mut self) -> &mut SftpView {
        &mut self.hosts[self.shown].view
    }

    /// Show `view` as a server further on, for pictures of the panel.
    #[cfg(test)]
    pub fn add_for_test(&mut self, view: SftpView) {
        let way = watch::Sender::new(None);
        self.hosts.push(Host { view, hop: None, way, left: false });
        self.shown = self.hosts.len() - 1;
    }

    /// The servers' names, the one shown marked with `*`.
    #[cfg(test)]
    fn names(&self) -> Vec<String> {
        let mark = |at| if at == self.shown { "*" } else { "" };
        let hosts = self.hosts.iter().enumerate();
        hosts.map(|(at, host)| format!("{}{}", mark(at), host.view.title)).collect()
    }

    /// The shell is now at the end of `hops`: open the servers that are new
    /// and close those it left, unless something still runs there. The last
    /// one is shown when that changed. `at_prompt`: the shell waits there,
    /// so the directory it told last is one of that server.
    pub fn follow(&mut self, hops: &[Hop], at_prompt: bool) {
        if self.hosts[0].way.borrow().as_ref().is_some_and(Option::is_none) {
            return;
        }
        let same = |host: &Host, hop: &Hop| {
            let known = host.hop.as_ref();
            known.is_some_and(|known| known.who == hop.who && known.command == hop.command)
        };
        let live = self.hosts.iter().filter(|host| !host.left).count();
        let pairs = self.hosts[1..live].iter().zip(hops);
        let kept = 1 + pairs.take_while(|(host, hop)| same(host, hop)).count();
        if kept < live || kept <= hops.len() {
            for host in &mut self.hosts[kept..live] {
                host.left = true;
            }
            for (at, hop) in hops.iter().enumerate().skip(kept - 1) {
                let at = at + 1;
                // Back where something still runs: that one again.
                let again = self.hosts[at..].iter().position(|host| same(host, hop));
                match again {
                    Some(further) => {
                        let mut host = self.hosts.remove(at + further);
                        host.left = false;
                        self.hosts.insert(at, host);
                    }
                    None => {
                        let host = self.open(at, hop.clone(), false);
                        self.hosts.insert(at, host);
                    }
                }
            }
            self.shown = hops.len();
        }
        for (at, host) in self.hosts.iter_mut().enumerate() {
            host.view.following = at == hops.len() && at_prompt;
        }
    }

    /// Log in to the server `hop` leads to from the one before place `at`.
    /// `ask`: put questions to the person.
    fn open(&self, at: usize, hop: Hop, ask: bool) -> Host {
        let before = &self.hosts[at - 1];
        let (mut from, from_name) = (before.way.subscribe(), before.view.title.clone());
        let way = watch::Sender::new(None);
        let (done, title) = (way.clone(), hop.who.name());
        let (asker, going) = (self.asker.clone(), hop.clone());
        let opening = async move {
            let via = from.wait_for(Option::is_some).await.ok().and_then(|way| way.clone());
            let result = match via.flatten() {
                None => Err(format!("Log in to {from_name} first")),
                Some(via) if ask => ssh::hop(&via, &going, &asker).await,
                Some(via) => {
                    // The user did not ask for this: no questions.
                    let silent = Silent::default();
                    let result = ssh::hop(&via, &going, &silent).await;
                    let name = going.who.name();
                    result.map_err(|e| match silent.asked() {
                        true => format!("{name} needs a password or an answer from you"),
                        false => e,
                    })
                }
            };
            match result {
                Ok((sftp, via)) => {
                    done.send_replace(Some(Some(via)));
                    Ok(sftp)
                }
                Err(e) => {
                    done.send_replace(Some(None));
                    Err(e)
                }
            }
        };
        let wake = self.wake.clone();
        let view = SftpView::opening(&self.runtime, title, opening, move || wake());
        let mut view = view.with_shell_of(&before.view);
        view.can_log_in = true;
        Host { view, hop: Some(hop), way, left: false }
    }

    /// Take in the answers that arrived, for every server.
    pub fn poll(&mut self) {
        for host in &mut self.hosts {
            host.view.poll();
        }
        for at in 1..self.hosts.len() {
            if self.hosts[at].view.take_log_in()
                && let Some(hop) = self.hosts[at].hop.clone()
            {
                self.hosts[at] = self.open(at, hop, true);
            }
        }
        let mut at = 0;
        while at < self.hosts.len() {
            if self.hosts[at].left && !self.hosts[at].view.busy() {
                self.hosts.remove(at);
                if self.shown >= at && self.shown > 0 {
                    self.shown -= 1;
                }
            } else {
                at += 1;
            }
        }
    }

    /// Draw the panel's contents; false once the person closes it.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        if self.hosts.len() > 1 {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let weak = style::surfaces(ui.visuals().dark_mode).weak;
                for (at, host) in self.hosts.iter().enumerate() {
                    if at > 0 {
                        let mark = if host.left { icon::DOTS_THREE } else { icon::CARET_RIGHT };
                        ui.label(egui::RichText::new(mark).small().color(weak));
                    }
                    let mut name = egui::RichText::new(&host.view.title);
                    if host.left {
                        name = name.color(weak);
                    }
                    let tip = match (&host.hop, host.left) {
                        (None, _) => "Files on this session's server".to_owned(),
                        (Some(_), true) => {
                            "The shell left this server; it closes when its transfers and edits end"
                                .to_owned()
                        }
                        (Some(hop), false) => {
                            format!("Files on {}, where ssh took the shell", hop.command.host)
                        }
                    };
                    let chosen = ui.selectable_label(at == self.shown, name).on_hover_text(tip);
                    if chosen.clicked() {
                        self.shown = at;
                    }
                }
            });
            ui.separator();
        }
        let host = &mut self.hosts[self.shown];
        let name = host.view.title.clone();
        ui.push_id(name, |ui| host.view.show(ui)).inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wharfterm_core::miftah::Who;
    use wharfterm_core::transport::ssh::hop::SshCommand;

    fn hop(user: &str, host: &str) -> Hop {
        let command = SshCommand::parse(&format!("ssh {host}")).unwrap();
        Hop { who: Who::new(user, host), command, password: None }
    }

    /// A panel whose own server's way never comes: nothing connects.
    fn hosts(runtime: &Handle) -> Hosts {
        let (asker, _) = Asker::new(|| {});
        let never = std::future::pending();
        let view = SftpView::opening(runtime, "me@web1".into(), never, || {});
        let hosts = Hosts::new(view, None, runtime, asker, || {});
        hosts.hosts[0].way.send_replace(None);
        hosts
    }

    #[tokio::test]
    async fn servers_come_and_go_with_the_shell() {
        let mut hosts = hosts(&Handle::current());
        hosts.follow(&[], true);
        assert_eq!(hosts.names(), ["*me@web1"]);
        let (db, cache) = (hop("ada", "db1"), hop("root", "cache1"));
        hosts.follow(std::slice::from_ref(&db), true);
        assert_eq!(hosts.names(), ["me@web1", "*ada@db1"]);
        assert!(!hosts.hosts[0].view.following && hosts.hosts[1].view.following);

        // A server chosen by hand stays shown until the shell moves on.
        hosts.shown = 0;
        hosts.follow(std::slice::from_ref(&db), false);
        assert_eq!(hosts.names(), ["*me@web1", "ada@db1"]);
        assert!(!hosts.hosts[1].view.following, "no prompt: whose directory is not known");
        hosts.follow(&[db.clone(), cache.clone()], true);
        assert_eq!(hosts.names(), ["me@web1", "ada@db1", "*root@cache1"]);

        hosts.follow(&[cache], true);
        hosts.poll();
        assert_eq!(hosts.names(), ["me@web1", "*root@cache1"]);
        hosts.follow(&[], true);
        hosts.poll();
        assert_eq!(hosts.names(), ["*me@web1"]);
        assert!(hosts.hosts[0].view.following);
    }

    #[tokio::test]
    async fn a_session_without_a_connection_is_not_followed() {
        let mut hosts = hosts(&Handle::current());
        hosts.hosts[0].way.send_replace(Some(None));
        hosts.follow(&[hop("ada", "db1")], true);
        assert_eq!(hosts.names(), ["*me@web1"]);
    }
}
