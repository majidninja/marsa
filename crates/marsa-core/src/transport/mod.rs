//! Connection types. Each one returns a [`crate::Session`].

pub mod mosh;
pub mod rdp;
pub mod serial;
pub mod shell;
pub mod ssh;
pub mod tcp;
pub mod telnet;
pub mod vnc;
