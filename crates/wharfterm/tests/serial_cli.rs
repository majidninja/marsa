//! Runs the real `wharfterm serial` binary where no serial hardware is needed.

use std::process::{Command, Output, Stdio};

fn wharfterm_serial(args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wharfterm"));
    command.arg("serial").args(args).stdin(Stdio::null());
    command.output().unwrap()
}

#[test]
fn lists_ports() {
    let output = wharfterm_serial(&["--list"]);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    // One `name<TAB>description` line per port, however many there are.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.lines().all(|line| line.contains('\t')), "stdout: {stdout}");
}

#[test]
fn reports_bad_arguments_and_missing_devices() {
    let output = wharfterm_serial(&["wharfterm-no-such-serial-device", "115200"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("serial port wharfterm-no-such-serial-device"), "stderr: {stderr}");

    for baud in ["fast", "0", "-9600"] {
        let output = wharfterm_serial(&["wharfterm-no-such-serial-device", baud]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
        assert!(stderr.contains("invalid baud rate"), "stderr: {stderr}");
    }
}
