//! This computer, live, for the start page: processor, memory, disk and
//! network, and the programs that listen on a TCP port. Read off the UI
//! thread, only while the page is shown.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui;
use sysinfo::{Disks, Networks, System};
use tokio::runtime::Handle;

use crate::fleet::push;

/// Between two readings.
const EVERY: Duration = Duration::from_secs(2);
/// The ports and disks change slowly and cost more to read.
const SLOW_EVERY: Duration = Duration::from_secs(6);
/// How many readings the graphs show: two minutes.
pub const HISTORY: usize = 60;

/// A program listening on a TCP port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub port: u16,
    pub program: String,
    pub pid: u32,
    /// Other computers can connect to it too, as far as the program goes
    /// (a firewall may still be in the way).
    pub exposed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Reading {
    /// Use of each processor core, 0 to 1.
    pub cores: Vec<f32>,
    /// Use of all of them, 0 to 1, oldest first.
    pub cpu: VecDeque<f32>,
    /// Bytes in use, and in all.
    pub memory: (u64, u64),
    /// The disk with the home directory: bytes in use, and in all.
    pub disk: (u64, u64),
    /// Bytes a second received and sent, oldest first.
    pub received: VecDeque<f32>,
    pub sent: VecDeque<f32>,
    pub uptime: Duration,
    pub ports: Vec<Port>,
}

struct Sampler {
    system: System,
    networks: Networks,
    last: Instant,
    slow: Option<Instant>,
}

#[derive(Default)]
struct Shared {
    /// Away while a reading is taken.
    sampler: Option<Sampler>,
    reading: Reading,
    busy: bool,
    read: Option<Instant>,
}

#[derive(Default)]
pub struct Machine {
    shared: Arc<Mutex<Shared>>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

impl Machine {
    /// Take a reading if one is due.
    pub fn tick(&self, runtime: &Handle, ctx: &egui::Context) {
        let mut shared = lock(&self.shared);
        if shared.busy || shared.read.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        (shared.busy, shared.read) = (true, Some(Instant::now()));
        let (sampler, mut reading) = (shared.sampler.take(), shared.reading.clone());
        let (shared, ctx) = (self.shared.clone(), ctx.clone());
        runtime.spawn_blocking(move || {
            let first = sampler.is_none();
            let mut sampler = sampler.unwrap_or_else(Sampler::new);
            if first {
                // Use is counted between two looks.
                std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
            }
            sampler.read(&mut reading);
            let mut shared = lock(&shared);
            (shared.sampler, shared.reading, shared.busy) = (Some(sampler), reading, false);
            ctx.request_repaint();
        });
    }

    pub fn reading(&self) -> Reading {
        lock(&self.shared).reading.clone()
    }

    /// Show this and read nothing, for the pictures.
    #[cfg(test)]
    pub fn pretend(&self, reading: Reading) {
        // A reading under way would replace it.
        while lock(&self.shared).busy {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut shared = lock(&self.shared);
        (shared.reading, shared.busy) = (reading, true);
    }
}

impl Sampler {
    fn new() -> Sampler {
        let mut system = System::new();
        system.refresh_cpu_usage();
        let networks = Networks::new_with_refreshed_list();
        Sampler { system, networks, last: Instant::now(), slow: None }
    }

    fn read(&mut self, reading: &mut Reading) {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.networks.refresh(true);
        let passed = self.last.elapsed().as_secs_f32().max(0.1);
        self.last = Instant::now();

        let cores = self.system.cpus().iter();
        reading.cores = cores.map(|c| (c.cpu_usage() / 100.0).clamp(0.0, 1.0)).collect();
        let all = reading.cores.iter().sum::<f32>() / reading.cores.len().max(1) as f32;
        push(&mut reading.cpu, all, HISTORY);
        let total = self.system.total_memory();
        reading.memory = (total.saturating_sub(self.system.available_memory()), total);
        reading.uptime = Duration::from_secs(System::uptime());

        let cards = self.networks.iter().filter(|(name, _)| is_card(name));
        let (received, sent) = cards.fold((0, 0), |(received, sent), (_, card)| {
            (received + card.received(), sent + card.transmitted())
        });
        push(&mut reading.received, received as f32 / passed, HISTORY);
        push(&mut reading.sent, sent as f32 / passed, HISTORY);

        if self.slow.is_none_or(|at| at.elapsed() >= SLOW_EVERY) {
            self.slow = Some(Instant::now());
            reading.disk = home_disk();
            reading.ports = ports();
        }
    }
}

/// Whether to count a network interface: the loopback and the bridges of
/// containers and virtual machines carry what is counted already, or never
/// leaves this computer.
fn is_card(name: &str) -> bool {
    let inner = ["lo", "docker", "veth", "br-", "virbr", "vnet", "cni", "flannel"];
    !inner.iter().any(|inner| name.to_ascii_lowercase().starts_with(inner))
}

/// The disk the home directory is on: bytes in use, and in all.
fn home_disk() -> (u64, u64) {
    let home = std::env::home_dir().unwrap_or_default();
    let disks = Disks::new_with_refreshed_list();
    let holding = disks.iter().filter(|disk| home.starts_with(disk.mount_point()));
    let disk = holding.max_by_key(|disk| disk.mount_point().components().count());
    disk.map_or((0, 0), |disk| {
        let total = disk.total_space();
        (total.saturating_sub(disk.available_space()), total)
    })
}

/// The programs listening on TCP, by port. Without administrator rights a
/// system may name only the user's own.
fn ports() -> Vec<Port> {
    let all = listeners::get_all().unwrap_or_default().into_iter();
    let listening = all.filter(|l| {
        l.protocol == listeners::Protocol::TCP && l.state == listeners::SocketState::Listen
    });
    merge(listening.map(|l| Port {
        port: l.socket.port(),
        program: l.process.name,
        pid: l.process.pid,
        exposed: !l.socket.ip().to_canonical().is_loopback(),
    }))
}

/// One entry per program and port (IPv4 and IPv6 are one), in order.
fn merge(ports: impl Iterator<Item = Port>) -> Vec<Port> {
    let mut merged: BTreeMap<(u16, u32), Port> = BTreeMap::new();
    for port in ports {
        let exposed = port.exposed;
        merged.entry((port.port, port.pid)).or_insert(port).exposed |= exposed;
    }
    merged.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_port_on_two_addresses_is_one() {
        let port = |port, pid, exposed| Port { port, program: "p".into(), pid, exposed };
        let list = [port(8080, 7, false), port(80, 9, false), port(8080, 7, true)];
        assert_eq!(merge(list.into_iter()), [port(80, 9, false), port(8080, 7, true)]);
    }

    #[test]
    fn inner_interfaces_are_not_counted() {
        for name in ["lo", "lo0", "docker0", "veth12ab", "br-9f", "Loopback Pseudo-Interface 1"] {
            assert!(!is_card(name), "{name}");
        }
        for name in ["eth0", "enp3s0", "wlan0", "en0", "Ethernet", "bridge0", "tun0"] {
            assert!(is_card(name), "{name}");
        }
    }

    #[test]
    fn this_computer_is_read() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut reading = Reading::default();
        Sampler::new().read(&mut reading);
        assert!(!reading.cores.is_empty() && reading.memory.1 > 0);
        let port = listener.local_addr().unwrap().port();
        let own = reading.ports.iter().find(|p| p.port == port).expect("our own port");
        assert_eq!((own.pid, own.exposed), (std::process::id(), false));
    }
}
