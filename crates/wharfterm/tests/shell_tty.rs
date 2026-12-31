//! `wharfterm shell` with a real terminal on stdin and stdout: the binary is run
//! inside a pseudo-terminal, so it takes the raw-mode path.

use std::time::Duration;

use wharfterm_core::transport::shell::{self, ShellOptions};
use wharfterm_core::{CloseReason, Event, Session};

const TIMEOUT: Duration = Duration::from_secs(30);

/// `wharfterm shell <stock shell> <script>` in a terminal of the given size.
async fn wharfterm_in_pty(script: &str, cols: u16, rows: u16) -> Session {
    let shell_args = if cfg!(windows) { ["cmd.exe", "/C"] } else { ["sh", "-c"] };
    let mut args = vec!["shell"];
    args.extend(shell_args);
    args.push(script);
    let options =
        ShellOptions { cols, rows, ..ShellOptions::command(env!("CARGO_BIN_EXE_wharfterm"), args) };
    shell::spawn(options).await.unwrap()
}

/// Read until `needle` shows up in the output.
async fn wait_for(session: &mut Session, needle: &str) {
    let mut output = String::new();
    while !output.contains(needle) {
        match tokio::time::timeout(TIMEOUT, session.next_event()).await {
            Ok(Some(Event::Data(data))) => output.push_str(&String::from_utf8_lossy(&data)),
            other => panic!("waiting for {needle:?}, got {other:?} after output {output:?}"),
        }
    }
}

async fn wait_for_close(session: &mut Session) -> CloseReason {
    loop {
        match tokio::time::timeout(TIMEOUT, session.next_event()).await {
            Ok(Some(Event::Data(_))) => {}
            Ok(Some(Event::Closed(reason))) => return reason,
            other => panic!("waiting for close, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn typed_input_reaches_the_program_in_raw_mode() {
    let script = if cfg!(windows) {
        "set /p line= & call echo got-%line%-end"
    } else {
        "read line; echo got-$line-end"
    };
    let mut session = wharfterm_in_pty(script, 80, 24).await;
    assert!(session.send("wharfterm\r").await);
    wait_for(&mut session, "got-wharfterm-end").await;
    assert_eq!(wait_for_close(&mut session).await, CloseReason::Exit(0));
}

// `stty` exists only on Unix.
#[cfg(unix)]
#[tokio::test]
async fn terminal_size_and_resizes_are_passed_on() {
    let mut session = wharfterm_in_pty("stty size; read x; stty size; exit 4", 97, 31).await;
    wait_for(&mut session, "31 97").await;

    assert!(session.resize(110, 45).await);
    // The size is polled; give it a few polls before the program asks again.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(session.send("\r").await);
    wait_for(&mut session, "45 110").await;
    assert_eq!(wait_for_close(&mut session).await, CloseReason::Exit(4));
}
