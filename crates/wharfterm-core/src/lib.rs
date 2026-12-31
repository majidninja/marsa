//! Core of Wharfterm: everything that is not user interface.
//!
//! Every connection type (SSH, serial, raw TCP, Telnet, local shell) is
//! exposed to the UI as the same [`Session`]: bytes and control messages go
//! in, bytes and a final close event come out.

pub mod appearance;
pub mod bundle;
pub mod colorize;
pub mod desktop;
pub mod expect;
pub mod health;
pub mod highlight;
pub mod import;
pub mod keygen;
pub mod known_hosts;
pub mod legacy;
pub mod line_ending;
pub mod local_name;
pub mod lock;
pub mod miftah;
mod pattern;
pub mod private;
pub mod profile;
pub mod proxy;
pub mod scheme;
pub mod scp;
pub mod secrets;
pub mod session;
pub mod session_log;
pub mod sftp;
pub mod ssh_config;
pub mod tmux;
pub mod transport;
pub mod tunnel;
pub mod update;
pub mod x11;
pub mod x_server;
pub mod xmodem;
pub mod zmodem;

pub use profile::{ExpectRule, Profile, ProfileFile, Snippet, Target};
pub use session::{CloseReason, Event, Input, Session};

/// Errors produced while opening a session or loading configuration.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("connection to {0} timed out")]
    Timeout(String),
    #[error("SSH: {0}")]
    Ssh(String),
    #[error("Mosh: {0}")]
    Mosh(String),
    #[error("{0}")]
    Desktop(String),
    /// Nobody vouches for the server's certificate: the caller may show the
    /// fingerprint and, if the user accepts, connect again with it.
    #[error("the server's certificate is not known (SHA-256 {fingerprint})")]
    Certificate { fingerprint: String, changed: bool },
    #[error("SFTP: {0}")]
    Sftp(String),
    #[error("SCP: {0}")]
    Scp(String),
    #[error("proxy: {0}")]
    Proxy(String),
    #[error("XMODEM: {0}")]
    Xmodem(String),
    #[error("ZMODEM: {0}")]
    Zmodem(String),
    /// The caller may show the fingerprint to the user and, if they accept,
    /// record `key` with [`known_hosts::add`] and connect again.
    #[error("SSH: host key {fingerprint} is not known for this server")]
    HostKeyUnknown { fingerprint: String, key: Box<russh::keys::PublicKey> },
    /// Possibly an attacker in the middle: never connect without the user.
    #[error("SSH: HOST KEY CHANGED to {fingerprint} (known_hosts line {line} has another)")]
    HostKeyChanged { fingerprint: String, line: usize },
    #[error("SSH: host key {fingerprint} is revoked (known_hosts line {line})")]
    HostKeyRevoked { fingerprint: String, line: usize },
    #[error(
        "SSH: this server has no post-quantum key exchange, and this session is set to \
         connect only with one"
    )]
    NotPostQuantum,
    #[error("SSH: authentication failed for user {0}")]
    Auth(String),
    #[error("SSH: key file {path} is encrypted and needs a passphrase")]
    KeyEncrypted { path: String },
    #[error("SSH: cannot use key file {path}: {reason}")]
    KeyFile { path: String, reason: String },
    #[error("SSH agent: {0}")]
    Agent(String),
    #[error("serial port {device}: {reason}")]
    Serial { device: String, reason: String },
    #[error("cannot start local shell: {0}")]
    Pty(String),
    #[error("secret store: {0}")]
    Secrets(String),
    #[error("invalid profile file: {0}")]
    Profile(#[from] toml::de::Error),
    #[error("update check: {0}")]
    Update(String),
}

pub type Result<T> = std::result::Result<T, Error>;
