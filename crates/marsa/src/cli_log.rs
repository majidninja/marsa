//! `--log <file>` on the command line: the one session of the process is
//! copied to a file as it is printed (`--log-text` for text with times).

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use marsa_core::session_log::{LogFormat, SessionLog};

/// Where and how to log, as asked on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogOption {
    pub path: PathBuf,
    pub format: LogFormat,
}

/// The log of this process; `None` inside once it could not be written.
static LOG: OnceLock<Mutex<Option<SessionLog<BufWriter<File>>>>> = OnceLock::new();

/// Take `--log <file>` and `--log-text` out of `args`, wherever they are.
/// The other arguments are returned in their order.
pub fn take_options<'a>(args: &[&'a str]) -> Result<(Vec<&'a str>, Option<LogOption>), String> {
    let mut rest = Vec::new();
    let mut path = None;
    let mut text = false;
    let mut args = args.iter();
    while let Some(&arg) = args.next() {
        match arg {
            "--log" => match args.next() {
                Some(file) => path = Some(PathBuf::from(file)),
                None => return Err("--log needs a file name".into()),
            },
            "--log-text" => text = true,
            _ => rest.push(arg),
        }
    }
    let format = if text { LogFormat::Text } else { LogFormat::Raw };
    match path {
        Some(path) => Ok((rest, Some(LogOption { path, format }))),
        None if text => Err("--log-text needs --log <file>".into()),
        None => Ok((rest, None)),
    }
}

/// Start logging to `option.path` (appended to if it exists). Only the
/// first call of a process takes effect.
pub fn open(option: &LogOption) -> io::Result<()> {
    let file = OpenOptions::new().create(true).append(true).open(&option.path)?;
    let log = SessionLog::new(BufWriter::new(file), option.format);
    let _ = LOG.set(Mutex::new(Some(log)));
    Ok(())
}

/// Whether a log was opened in this process.
pub fn is_open() -> bool {
    LOG.get().is_some()
}

/// Log output of the session, if a log is open. A failed write is
/// reported once and ends the log.
pub fn write(data: &[u8]) {
    let Some(log) = LOG.get() else { return };
    let mut log = log.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(open) = log.as_mut() else { return };
    let written = open.write(data, SystemTime::now()).and_then(|()| open.flush());
    if let Err(e) = written {
        eprint!("marsa: the log stopped: {e}\r\n");
        *log = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_options_are_taken_from_anywhere() {
        let (rest, log) = take_options(&["tcp", "h", "7"]).unwrap();
        assert_eq!((rest, log), (vec!["tcp", "h", "7"], None));

        let (rest, log) = take_options(&["--log", "a.log", "tcp", "h", "7"]).unwrap();
        assert_eq!(rest, ["tcp", "h", "7"]);
        assert_eq!(log, Some(LogOption { path: "a.log".into(), format: LogFormat::Raw }));

        let (rest, log) = take_options(&["ssh", "--log-text", "h", "--log", "b.txt"]).unwrap();
        assert_eq!(rest, ["ssh", "h"]);
        assert_eq!(log, Some(LogOption { path: "b.txt".into(), format: LogFormat::Text }));

        assert!(take_options(&["tcp", "--log"]).is_err());
        assert!(take_options(&["tcp", "h", "7", "--log-text"]).is_err());
    }
}
