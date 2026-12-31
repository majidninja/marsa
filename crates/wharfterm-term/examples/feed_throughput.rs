//! Feed generated terminal output through `Terminal` and report the rate.
//!
//! Stands in for `cat` of a large file without a window: the bytes are what
//! a colored `ls -l`-like listing produces, fed in 64 KiB chunks as the pane
//! reader would. Run with
//! `cargo run --release -p wharfterm-term --example feed_throughput [MiB]`.

use std::time::Instant;

use wharfterm_term::Terminal;

fn main() {
    let mib: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(100);
    let data = sample(mib * 1024 * 1024);
    let mut term = Terminal::new(120, 40, 10_000);
    let start = Instant::now();
    for chunk in data.chunks(64 * 1024) {
        term.feed(chunk);
    }
    let elapsed = start.elapsed();
    let rate = data.len() as f64 / (1024.0 * 1024.0) / elapsed.as_secs_f64();
    println!(
        "fed {} bytes in {:.3} s: {rate:.1} MiB/s (120x40, 10000 lines of scrollback)",
        data.len(),
        elapsed.as_secs_f64()
    );
    assert!(term.history_len() > 0);
}

/// About `len` bytes of lines mixing plain text with SGR color changes.
fn sample(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 256);
    let mut n = 0u64;
    while out.len() < len {
        let size = n * 37 % 1_000_000;
        let head = format!("-rw-r--r--. 1 user group {size:>10} Nov 19 12:00 ");
        let name = format!("\x1b[01;34mdir{n}\x1b[0m/\x1b[32mfile_{n}.txt\x1b[0m");
        out.extend_from_slice(head.as_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b" plain text to fill the line\r\n");
        n += 1;
    }
    out
}
