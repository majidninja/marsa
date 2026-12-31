//! `wharfterm` without arguments opens the window; with unknown arguments it
//! still prints the usage.

use std::process::{Command, Stdio};

// Only Linux can be made display-less here: on the other platforms the test
// would open a real window.
#[cfg(target_os = "linux")]
#[test]
fn without_a_display_the_window_fails_with_a_message() {
    let output = Command::new(env!("CARGO_BIN_EXE_wharfterm"))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot open the window"), "stderr was: {stderr:?}");
}

#[test]
fn unknown_arguments_print_the_usage() {
    let output = Command::new(env!("CARGO_BIN_EXE_wharfterm"))
        .arg("no-such-command")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage:"));
}
