//! Runs the real `wharfterm connect` and `wharfterm telnet` against loopback servers,
//! with the profile file in a temporary configuration directory.

use std::io::Write;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// A server that sends `greeting` to its first client and closes once the
/// client has finished sending.
fn serve_once(greeting: &'static [u8]) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.write_all(greeting).unwrap();
        // Read until the client half-closes (its stdin is empty): closing
        // with unread answers in the socket could reset the connection.
        let _ = std::io::copy(&mut socket, &mut std::io::sink());
    });
    port
}

fn config_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wharfterm-connect-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn wharfterm(config: Option<&PathBuf>, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_wharfterm"));
    command.args(args).stdin(Stdio::null());
    if let Some(dir) = config {
        command.env("WHARFTERM_CONFIG_DIR", dir);
    }
    command.output().unwrap()
}

#[test]
fn connects_to_saved_profiles_by_name() {
    let tcp_port = serve_once(b"raw hello\n");
    // IAC WILL ECHO, then text: the command must not reach the terminal.
    let telnet_port = serve_once(&[255, 251, 1, b'h', b'i', b'\n']);
    let dir = config_dir("profiles");
    let profiles = format!(
        "[[profile]]\nname = \"debug port\"\nprotocol = \"tcp\"\nhost = \"127.0.0.1\"\n\
         port = {tcp_port}\n\n[[profile]]\nname = \"router\"\nprotocol = \"telnet\"\n\
         host = \"127.0.0.1\"\nport = {telnet_port}\n"
    );
    std::fs::write(dir.join("profiles.toml"), profiles).unwrap();

    let output = wharfterm(Some(&dir), &["connect", "debug port"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(output.stdout, b"raw hello\n");

    let output = wharfterm(Some(&dir), &["connect", "router"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(output.stdout, b"hi\n");

    let output = wharfterm(Some(&dir), &["connect", "nobody"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains("no profile named \"nobody\""), "stderr: {stderr}");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn missing_and_broken_profile_files_are_reported() {
    let dir = config_dir("broken");
    let output = wharfterm(Some(&dir), &["connect", "anything"]);
    assert_eq!(output.status.code(), Some(2), "an absent file is an empty list");

    std::fs::write(dir.join("profiles.toml"), "[[profile]]\nname = \"x\"\n").unwrap();
    let output = wharfterm(Some(&dir), &["connect", "x"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("invalid profile file"), "stderr: {stderr}");

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn import_adds_other_programs_sessions_to_the_profiles() {
    let dir = config_dir("import");
    let config = dir.join("ssh_config");
    std::fs::write(&config, "Host web\n  HostName web.example.com\n  User ada\nHost *\n").unwrap();
    let config = config.to_str().unwrap();

    let output = wharfterm(Some(&dir), &["import", "openssh", config]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(stdout.starts_with("1 profiles added"), "stdout: {stdout}");
    let saved = std::fs::read_to_string(dir.join("profiles.toml")).unwrap();
    assert!(saved.contains("name = \"web\"") && saved.contains("web.example.com"), "{saved}");

    // A second import finds the name taken and changes nothing.
    let output = wharfterm(Some(&dir), &["import", "openssh", config]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("0 profiles added"), "stdout: {stdout}");
    assert!(stdout.contains("1 skipped"), "stdout: {stdout}");
    assert_eq!(std::fs::read_to_string(dir.join("profiles.toml")).unwrap(), saved);

    assert_eq!(wharfterm(Some(&dir), &["import", "mobaxterm"]).status.code(), Some(2));
    // PuTTY with no file reads the registry, which only Windows has.
    if cfg!(not(windows)) {
        let output = wharfterm(Some(&dir), &["import", "putty"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("only on Windows"));
    }
    assert_eq!(wharfterm(Some(&dir), &["import", "nothing", config]).status.code(), Some(2));
    let missing = dir.join("missing.reg");
    let output = wharfterm(Some(&dir), &["import", "putty", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn log_option_copies_the_session_to_a_file() {
    let dir = config_dir("log");
    let raw = dir.join("raw.log");
    let port = serve_once(b"\x1b[1mbold\x1b[0m\r\nnext\n");
    let output =
        wharfterm(None, &["tcp", "--log", raw.to_str().unwrap(), "127.0.0.1", &port.to_string()]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(std::fs::read(&raw).unwrap(), b"\x1b[1mbold\x1b[0m\r\nnext\n");

    let text = dir.join("text.txt");
    let port = serve_once(b"\x1b[1mbold\x1b[0m\r\nnext\n");
    let args = ["--log-text", "--log", text.to_str().unwrap()];
    let output =
        wharfterm(None, &[&args[..], &["telnet", "127.0.0.1", &port.to_string()]].concat());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    let logged = std::fs::read_to_string(&text).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(lines.len(), 2, "{logged:?}");
    // `2026-11-21T09:30:00.250Z bold`: a UTC time, then the text.
    assert!(lines[0].ends_with("Z bold") && lines[0].len() == 29, "{logged:?}");
    assert!(lines[1].ends_with("Z next"), "{logged:?}");

    let output = wharfterm(None, &["tcp", "127.0.0.1", "7", "--log-text"]);
    assert_eq!(output.status.code(), Some(2));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn telnet_command_strips_negotiation_and_checks_the_port() {
    let port = serve_once(&[255, 253, 31, b'o', b'k', b'\n']); // IAC DO NAWS
    let output = wharfterm(None, &["telnet", "127.0.0.1", &port.to_string()]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(output.stdout, b"ok\n");

    let output = wharfterm(None, &["telnet", "127.0.0.1", "seventy"]);
    assert_eq!(output.status.code(), Some(2));
}
