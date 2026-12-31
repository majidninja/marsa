//! Local shell in a pseudo-terminal (ConPTY on Windows, openpty elsewhere).
//!
//! `portable-pty` is a blocking API, so three plain threads do the blocking
//! work (read, write, wait for exit) and one async task coordinates them.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::oneshot;

use crate::session::Backend;
use crate::{CloseReason, Error, Event, Input, Result, Session};

const READ_BUFFER: usize = 16 * 1024;

/// How long to keep reading output after the shell has exited. Normally the
/// read side ends by itself; the limit only matters when a background process
/// started by the shell still holds the terminal open.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// ConPTY is created with `PSEUDOCONSOLE_INHERIT_CURSOR` by `portable-pty`, so
/// it asks for the cursor position first and starts the program only after an
/// answer. Nobody answers when the output goes to a pipe, so the transport
/// answers itself and removes the query from the output.
const CURSOR_QUERY: &[u8] = b"\x1b[6n";
/// Answer to [`CURSOR_QUERY`]: the cursor is in the top-left corner.
const CURSOR_REPLY: &[u8] = b"\x1b[1;1R";
/// How much output is searched for the start-up query before giving up.
const STARTUP_SCAN: usize = 4096;

/// Remove the first cursor-position query from `data`. True if there was one.
fn strip_cursor_query(data: &mut Vec<u8>) -> bool {
    match data.windows(CURSOR_QUERY.len()).position(|w| w == CURSOR_QUERY) {
        Some(at) => {
            data.drain(at..at + CURSOR_QUERY.len());
            true
        }
        None => false,
    }
}

/// What to run in the pseudo-terminal and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellOptions {
    /// Program to run. `None` is the user's default shell (`$SHELL` on Unix,
    /// `%ComSpec%` on Windows).
    pub program: Option<String>,
    /// Arguments for `program`. Ignored when `program` is `None`.
    pub args: Vec<String>,
    /// Working directory. `None` keeps the current one.
    pub cwd: Option<PathBuf>,
    /// Extra environment variables, on top of the inherited environment.
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
}

impl Default for ShellOptions {
    fn default() -> Self {
        ShellOptions {
            program: None,
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            cols: 80,
            rows: 24,
        }
    }
}

impl ShellOptions {
    /// Run `program` with `args` instead of the default shell.
    pub fn command<I, S>(program: impl Into<String>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        ShellOptions {
            program: Some(program.into()),
            args: args.into_iter().map(Into::into).collect(),
            ..ShellOptions::default()
        }
    }

    fn builder(&self) -> CommandBuilder {
        let mut cmd = match &self.program {
            Some(program) => {
                let mut cmd = CommandBuilder::new(program);
                cmd.args(&self.args);
                cmd
            }
            None => CommandBuilder::new_default_prog(),
        };
        if let Some(cwd) = &self.cwd {
            cmd.cwd(cwd);
        }
        if cfg!(unix) {
            cmd.env("TERM", "xterm-256color");
        }
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        cmd
    }
}

/// Start a program in a new pseudo-terminal. The session ends with
/// `Event::Closed(CloseReason::Exit(status))` once the program has exited.
///
/// `Input::Close` kills the program. `Input::Eof` is ignored: a terminal has
/// no half-close (send the end-of-file key, usually Ctrl+D, as data instead).
pub async fn spawn(options: ShellOptions) -> Result<Session> {
    tokio::task::spawn_blocking(move || start(&options))
        .await
        .map_err(|e| Error::Pty(e.to_string()))?
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    // A zero-sized terminal makes programs misbehave; clamp to one cell.
    PtySize { rows: rows.max(1), cols: cols.max(1), pixel_width: 0, pixel_height: 0 }
}

fn pty_error(e: impl std::fmt::Display) -> Error {
    Error::Pty(e.to_string())
}

/// Blocking part of [`spawn`]. Runs on a runtime thread, so it may spawn tasks.
fn start(options: &ShellOptions) -> Result<Session> {
    let pair =
        native_pty_system().openpty(pty_size(options.cols, options.rows)).map_err(pty_error)?;
    let mut child = pair.slave.spawn_command(options.builder()).map_err(pty_error)?;
    // Our copy of the slave side must go, or the reader never sees the end.
    drop(pair.slave);
    let master = pair.master;
    let killer = child.clone_killer();
    let io_handles = master
        .try_clone_reader()
        .and_then(|reader| master.take_writer().map(|writer| (reader, writer)));
    let (mut reader, mut writer) = match io_handles {
        Ok(handles) => handles,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(pty_error(e));
        }
    };

    let (session, backend) = Session::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let (writer_tx, writer_rx) = std_mpsc::channel::<Vec<u8>>();
    // Only ConPTY asks for the cursor position at start-up.
    let mut startup_reply = if cfg!(windows) { Some(writer_tx.clone()) } else { None };

    // Weak, so a reader stuck on a terminal that a background process keeps
    // open cannot keep the event channel alive after `Closed`.
    let events = backend.events.downgrade();
    let reader_closed = Arc::clone(&closed);
    let (reader_done_tx, reader_done_rx) = oneshot::channel::<()>();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; READ_BUFFER];
        let mut scanned = 0;
        // Ends on end-of-file or on the error Unix reports for a closed pty.
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || reader_closed.load(Ordering::SeqCst) {
                break;
            }
            let mut data = buf[..n].to_vec();
            if let Some(reply) = &startup_reply {
                scanned += n;
                if strip_cursor_query(&mut data) {
                    let _ = reply.send(CURSOR_REPLY.to_vec());
                    startup_reply = None;
                } else if scanned >= STARTUP_SCAN {
                    startup_reply = None;
                }
            }
            if data.is_empty() {
                continue;
            }
            let Some(events) = events.upgrade() else { break };
            if events.blocking_send(Event::Data(data)).is_err() {
                break;
            }
        }
        let _ = reader_done_tx.send(());
    });

    std::thread::spawn(move || {
        for data in writer_rx {
            if writer.write_all(&data).and_then(|()| writer.flush()).is_err() {
                break;
            }
        }
    });

    let (exit_tx, exit_rx) = oneshot::channel();
    std::thread::spawn(move || {
        let _ = exit_tx.send(child.wait().map(|status| status.exit_code()));
    });

    tokio::spawn(control(
        backend,
        Pty { master, writer: writer_tx, killer },
        exit_rx,
        reader_done_rx,
        closed,
    ));
    Ok(session)
}

struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: std_mpsc::Sender<Vec<u8>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

async fn control(
    backend: Backend,
    mut pty: Pty,
    mut exit: oneshot::Receiver<std::io::Result<u32>>,
    reader_done: oneshot::Receiver<()>,
    closed: Arc<AtomicBool>,
) {
    let Backend { mut input, events } = backend;
    let mut input_open = true;
    let status = loop {
        tokio::select! {
            status = &mut exit => break status,
            message = input.recv(), if input_open => match message {
                Some(Input::Data(data)) => {
                    let _ = pty.writer.send(data);
                }
                Some(Input::Resize { cols, rows }) => {
                    let _ = pty.master.resize(pty_size(cols, rows));
                }
                Some(Input::Eof | Input::Break) => {}
                Some(Input::Close) => {
                    let _ = pty.killer.kill();
                }
                None => {
                    // The UI dropped the session: do not leave the shell behind.
                    let _ = pty.killer.kill();
                    input_open = false;
                }
            },
        }
    };

    // Closing the pty is what ends the reader on Windows (ConPTY); elsewhere
    // the reader has already seen the end when the last process went away.
    drop(pty);
    let _ = tokio::time::timeout(DRAIN_TIMEOUT, reader_done).await;
    closed.store(true, Ordering::SeqCst);

    let reason = match status {
        Ok(Ok(code)) => CloseReason::Exit(code),
        Ok(Err(e)) => CloseReason::Error(e.to_string()),
        Err(_) => CloseReason::Error("lost track of the shell process".into()),
    };
    let _ = events.send(Event::Closed(reason)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_TIMEOUT: Duration = Duration::from_secs(30);

    /// A command line for the platform's stock shell.
    fn sh(script: &str) -> ShellOptions {
        if cfg!(windows) {
            ShellOptions::command("cmd.exe", ["/C", script])
        } else {
            ShellOptions::command("sh", ["-c", script])
        }
    }

    /// Collect output until the session closes.
    async fn run_to_end(session: &mut Session) -> (String, CloseReason) {
        let mut output = Vec::new();
        let collect = async {
            loop {
                match session.next_event().await {
                    Some(Event::Data(data)) => output.extend_from_slice(&data),
                    Some(Event::Closed(reason)) => break reason,
                    None => panic!("session ended without a Closed event"),
                }
            }
        };
        let reason = tokio::time::timeout(TEST_TIMEOUT, collect).await.expect("shell timed out");
        assert_eq!(session.next_event().await, None, "Closed must be the last event");
        (String::from_utf8_lossy(&output).into_owned(), reason)
    }

    #[tokio::test]
    async fn runs_a_command_and_reports_output_and_exit_status() {
        let mut session = spawn(sh("echo wharfterm-pty-ok")).await.unwrap();
        let (output, reason) = run_to_end(&mut session).await;
        assert!(output.contains("wharfterm-pty-ok"), "output was: {output:?}");
        assert_eq!(reason, CloseReason::Exit(0));
    }

    #[tokio::test]
    async fn nonzero_exit_status_is_reported() {
        let mut session = spawn(sh("exit 3")).await.unwrap();
        let (_, reason) = run_to_end(&mut session).await;
        assert_eq!(reason, CloseReason::Exit(3));
    }

    #[tokio::test]
    async fn input_reaches_the_program() {
        // Both shells read a line into a variable and print it back.
        let script = if cfg!(windows) {
            "set /p line= & call echo got-%line%-end"
        } else {
            "read line; echo got-$line-end"
        };
        let mut session = spawn(sh(script)).await.unwrap();
        assert!(session.send("wharfterm\r").await);
        let (output, reason) = run_to_end(&mut session).await;
        assert!(output.contains("got-wharfterm-end"), "output was: {output:?}");
        assert_eq!(reason, CloseReason::Exit(0));
    }

    #[tokio::test]
    async fn close_kills_the_program() {
        let script = if cfg!(windows) { "pause >nul & pause >nul" } else { "sleep 600" };
        let mut session = spawn(sh(script)).await.unwrap();
        assert!(session.close().await);
        let (_, reason) = run_to_end(&mut session).await;
        assert!(matches!(reason, CloseReason::Exit(code) if code != 0), "reason: {reason:?}");
    }

    // A background process that outlives the shell keeps the terminal open.
    #[cfg(unix)]
    #[tokio::test]
    async fn session_closes_even_if_a_background_process_holds_the_terminal() {
        let mut session = spawn(sh("sleep 20 & exit 5")).await.unwrap();
        let (_, reason) = run_to_end(&mut session).await;
        assert_eq!(reason, CloseReason::Exit(5));
    }

    #[test]
    fn only_the_first_cursor_query_is_removed() {
        let mut data = b"\x1b[?9001h\x1b[6nhi\x1b[6n".to_vec();
        assert!(strip_cursor_query(&mut data));
        assert_eq!(data, b"\x1b[?9001hhi\x1b[6n");

        let mut data = b"\x1b[6".to_vec();
        assert!(!strip_cursor_query(&mut data));
        assert_eq!(data, b"\x1b[6");
    }

    #[tokio::test]
    async fn missing_program_is_an_error() {
        let options = ShellOptions::command("wharfterm-no-such-program-4f1c", Vec::<String>::new());
        assert!(matches!(spawn(options).await, Err(Error::Pty(_))));
    }

    // `stty` exists only on Unix; the resize path itself is the same code on
    // every platform.
    #[cfg(unix)]
    #[tokio::test]
    async fn initial_size_and_resize_reach_the_terminal() {
        let options = ShellOptions { cols: 120, rows: 40, ..sh("stty size; read x; stty size") };
        let mut session = spawn(options).await.unwrap();

        let mut output = String::new();
        while !output.contains("40 120") {
            match tokio::time::timeout(TEST_TIMEOUT, session.next_event()).await.unwrap() {
                Some(Event::Data(data)) => output.push_str(&String::from_utf8_lossy(&data)),
                other => panic!("unexpected event {other:?}, output: {output:?}"),
            }
        }

        assert!(session.resize(132, 50).await);
        assert!(session.send("\r").await);
        let (rest, reason) = run_to_end(&mut session).await;
        assert!(rest.contains("50 132"), "output was: {rest:?}");
        assert_eq!(reason, CloseReason::Exit(0));
    }
}
