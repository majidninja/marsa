//! How servers are doing, for the start page: whether a server's port
//! answers and how fast ([`probe`]), and the load, memory and disk of a
//! Linux server read over an open SSH connection ([`VITALS_COMMAND`],
//! [`Vitals::parse`]). Nothing is installed on the server.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use tokio::net::TcpStream;

/// How long one address has to answer.
const TIMEOUT: Duration = Duration::from_secs(4);

/// Open a TCP connection to `host`:`port` and close it again; how long the
/// connection took, name lookup not counted, or why there was none, in a few
/// words. Nothing is sent, so no login is tried.
pub async fn probe(host: &str, port: u16) -> Result<Duration, String> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let found = tokio::time::timeout(TIMEOUT, tokio::net::lookup_host((host, port))).await;
    let addresses = match found {
        Ok(Ok(addresses)) => addresses,
        Ok(Err(_)) => return Err("name not found".into()),
        Err(_) => return Err("name lookup timed out".into()),
    };
    let mut why = "name not found".to_owned();
    for address in addresses {
        let start = Instant::now();
        match tokio::time::timeout(TIMEOUT, TcpStream::connect(address)).await {
            Ok(Ok(_)) => return Ok(start.elapsed()),
            Ok(Err(e)) => why = refusal(&e),
            Err(_) => why = "no answer".into(),
        }
    }
    Err(why)
}

fn refusal(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::ConnectionRefused => "refused".into(),
        ErrorKind::HostUnreachable => "host unreachable".into(),
        ErrorKind::NetworkUnreachable => "network unreachable".into(),
        ErrorKind::TimedOut => "no answer".into(),
        _ => error.to_string(),
    }
}

/// What to run on a server to read its [`Vitals`]: only reads, in one short
/// process, whatever the login shell is.
pub const VITALS_COMMAND: &str = "exec sh -c 'LC_ALL=C; export LC_ALL; \
    cat /proc/loadavg; echo @uptime; cat /proc/uptime; echo @stat; head -n 1 /proc/stat; \
    echo @cores; grep -c ^processor /proc/cpuinfo; echo @mem; cat /proc/meminfo; \
    echo @disk; df -Pk /' 2>/dev/null";

/// A server's state at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vitals {
    /// The load average of the last minute.
    pub load: f32,
    pub cores: u32,
    pub uptime: Duration,
    /// Memory in use, 0 to 1 (what programs could still get is not in use).
    pub memory: f32,
    /// The root file system in use, 0 to 1.
    pub disk: f32,
    /// Processor time since the server started: (busy, all), in ticks.
    ticks: (u64, u64),
}

impl Vitals {
    /// Read the output of [`VITALS_COMMAND`]; `None` when it is something
    /// else (not Linux, or a server that runs no commands).
    pub fn parse(text: &str) -> Option<Vitals> {
        let mut parts = text.split("\n@");
        let load = parts.next()?.split_whitespace().next()?.parse().ok()?;
        let mut vitals = Vitals {
            load,
            cores: 1,
            uptime: Duration::ZERO,
            memory: 0.0,
            disk: 0.0,
            ticks: (0, 0),
        };
        let mut memory = None;
        for part in parts {
            let (name, body) = part.split_once('\n')?;
            match name.trim() {
                "uptime" => {
                    let seconds: f64 = body.split_whitespace().next()?.parse().ok()?;
                    vitals.uptime = Duration::try_from_secs_f64(seconds).ok()?;
                }
                "stat" => vitals.ticks = ticks(body)?,
                "cores" => vitals.cores = body.trim().parse().unwrap_or(1).max(1),
                "mem" => memory = memory_used(body),
                "disk" => vitals.disk = disk_used(body).unwrap_or(0.0),
                _ => {}
            }
        }
        vitals.memory = memory?;
        Some(vitals)
    }

    /// The share of processor time used since `before`, 0 to 1; without an
    /// earlier reading, a guess from the load.
    pub fn cpu(&self, before: Option<&Vitals>) -> f32 {
        let spent = before.and_then(|before| {
            let busy = self.ticks.0.checked_sub(before.ticks.0)?;
            let all = self.ticks.1.checked_sub(before.ticks.1)?;
            (all > 0).then_some(busy as f32 / all as f32)
        });
        spent.unwrap_or(self.load / self.cores as f32).clamp(0.0, 1.0)
    }
}

/// (busy, all) of the `cpu` line of `/proc/stat`. Its first eight numbers
/// are user, nice, system, idle, iowait, irq, softirq and steal; the guest
/// times after them are counted in user already.
fn ticks(line: &str) -> Option<(u64, u64)> {
    let numbers = line.strip_prefix("cpu")?.split_whitespace().take(8);
    let numbers: Vec<u64> = numbers.map_while(|n| n.parse().ok()).collect();
    let all: u64 = numbers.iter().fold(0, |all, &n| all.saturating_add(n));
    let idle = numbers.get(3)?.saturating_add(*numbers.get(4).unwrap_or(&0));
    Some((all.saturating_sub(idle), all))
}

fn memory_used(text: &str) -> Option<f32> {
    let value = |name: &str| -> Option<f32> {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse().ok()
    };
    let total = value("MemTotal:").filter(|total| *total > 0.0)?;
    // Kernels before 3.14 have no MemAvailable.
    let free = value("MemAvailable:").or_else(|| Some(value("MemFree:")? + value("Cached:")?))?;
    Some((1.0 - free / total).clamp(0.0, 1.0))
}

/// `df -Pk` as it counts itself: used / (used + available).
fn disk_used(text: &str) -> Option<f32> {
    let columns: Vec<&str> = text.lines().nth(1)?.split_whitespace().collect();
    let (used, free): (f32, f32) = (columns.get(2)?.parse().ok()?, columns.get(3)?.parse().ok()?);
    (used + free > 0.0).then_some(used / (used + free))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "0.50 0.40 0.30 1/200 999\n@uptime\n90061.5 1000.0\n@stat\n\
        cpu  100 0 50 800 50 0 0 0 0 0\n@cores\n4\n@mem\nMemTotal:       1000 kB\n\
        MemFree:         100 kB\nMemAvailable:    250 kB\nCached:          200 kB\n@disk\n\
        Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/vda1 1000 900 100 90% /\n";

    #[test]
    fn vitals_are_read_from_the_command_output() {
        let vitals = Vitals::parse(OUTPUT).unwrap();
        assert_eq!((vitals.load, vitals.cores), (0.5, 4));
        assert_eq!(vitals.uptime, Duration::from_millis(90_061_500));
        assert!((vitals.memory - 0.75).abs() < 1e-6 && (vitals.disk - 0.9).abs() < 1e-6);
        assert_eq!(vitals.ticks, (150, 1000));

        // No reading before: from the load. Then: what was used in between.
        assert_eq!(vitals.cpu(None), 0.125);
        let later = Vitals { ticks: (200, 1100), ..vitals };
        assert_eq!(later.cpu(Some(&vitals)), 0.5);
        // The server restarted in between: its counts began again.
        assert_eq!(vitals.cpu(Some(&later)), 0.125);
    }

    #[test]
    fn other_output_is_not_vitals() {
        for text in ["", "command not allowed\n", "0.5 0.4\n", "0.5\n@mem\nnothing\n"] {
            assert_eq!(Vitals::parse(text), None, "{text:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_command_works_in_a_real_shell() {
        let run = std::process::Command::new("sh").args(["-c", VITALS_COMMAND]).output().unwrap();
        let vitals = Vitals::parse(&String::from_utf8_lossy(&run.stdout)).unwrap();
        assert!(vitals.memory > 0.0 && vitals.uptime > Duration::ZERO && vitals.ticks.1 > 0);
    }

    #[tokio::test]
    async fn a_port_answers_or_not() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(probe("127.0.0.1", port).await.unwrap() < TIMEOUT);
        drop(listener);
        assert!(probe("127.0.0.1", port).await.is_err());
    }
}
