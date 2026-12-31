//! `wharfterm shell` end to end, with piped (non-terminal) input and output.

use std::io::Write;
use std::process::{Command, Stdio};

fn wharfterm_shell(script: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wharfterm"));
    cmd.arg("shell");
    if cfg!(windows) {
        cmd.args(["cmd.exe", "/C", script]);
    } else {
        cmd.args(["sh", "-c", script]);
    }
    cmd
}

#[test]
fn prints_output_and_passes_on_the_exit_status() {
    let script = if cfg!(windows) {
        "echo wharfterm-cli-ok& exit 7"
    } else {
        "echo wharfterm-cli-ok; exit 7"
    };
    let output = wharfterm_shell(script).stdin(Stdio::null()).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("wharfterm-cli-ok"), "stdout was: {stdout:?}");
    assert_eq!(output.status.code(), Some(7));
}

#[test]
fn piped_input_reaches_the_program() {
    let script = if cfg!(windows) {
        "set /p line= & call echo got-%line%-end"
    } else {
        "read line; echo got-$line-end"
    };
    let mut child = wharfterm_shell(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"wharfterm\r").unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("got-wharfterm-end"), "stdout was: {stdout:?}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn unknown_program_fails_with_a_message() {
    let output = Command::new(env!("CARGO_BIN_EXE_wharfterm"))
        .args(["shell", "wharfterm-no-such-program-4f1c"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot start local shell"));
}
