//! Connection types. Each one returns a [`crate::Session`].

pub mod serial;
pub mod shell;
pub mod ssh;
pub mod tcp;
pub mod telnet;
