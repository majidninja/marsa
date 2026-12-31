//! `wharfterm keygen`: make an SSH key, a post-quantum one unless told otherwise.

use std::path::PathBuf;
use std::process::ExitCode;

use wharfterm_core::keygen::{self, Kind};

use crate::console;

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    kind: Kind,
    file: Option<PathBuf>,
    comment: Option<String>,
    no_passphrase: bool,
}

/// `-t`, `-f` and `-C` as `ssh-keygen` has them. A passphrase is never taken
/// from the command line, where other users of the machine could read it.
fn parse_args(args: &[&str]) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut rest = args.iter();
    while let Some(&arg) = rest.next() {
        let mut value = || rest.next().copied().ok_or_else(|| format!("{arg} needs a value"));
        match arg {
            "-t" => {
                let name = value()?;
                parsed.kind = Kind::parse(name).ok_or_else(|| {
                    let known: Vec<&str> = Kind::ALL.iter().map(|kind| kind.name()).collect();
                    format!("unknown key type {name} (known: {})", known.join(", "))
                })?;
            }
            "-f" => parsed.file = Some(value()?.into()),
            "-C" => parsed.comment = Some(value()?.to_owned()),
            "--no-passphrase" => parsed.no_passphrase = true,
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    Ok(parsed)
}

/// The comment a key gets unless one is given: the user's name here.
pub fn default_comment() -> String {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).unwrap_or_default()
}

/// The passphrase, asked twice; empty for none. `None` (after a message)
/// when nobody can be asked or the two differ.
fn new_passphrase() -> Option<String> {
    if !console::is_interactive() {
        eprintln!("wharfterm: no terminal to ask for a passphrase (or give --no-passphrase)");
        return None;
    }
    let first = console::read_secret("Passphrase for the key (empty for none): ")?;
    let second = console::read_secret("The same passphrase again: ")?;
    if first != second {
        eprintln!("wharfterm: the two passphrases differ");
        return None;
    }
    Some(first)
}

pub fn run(args: &[&str]) -> ExitCode {
    let args = match parse_args(args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("wharfterm: {message}");
            return ExitCode::from(2);
        }
    };
    let Some(path) = args.file.or_else(|| args.kind.default_path()) else {
        eprintln!("wharfterm: no home directory: say where with -f");
        return ExitCode::FAILURE;
    };
    let passphrase = match args.no_passphrase {
        true => String::new(),
        false => match new_passphrase() {
            Some(passphrase) => passphrase,
            None => return ExitCode::FAILURE,
        },
    };
    let comment = args.comment.unwrap_or_else(default_comment);
    match keygen::make(&path, args.kind, &comment, &passphrase) {
        Ok(made) => {
            println!("Private key: {} (keep it to yourself)", made.private.display());
            println!("Public key:  {}", made.public.display());
            println!("Fingerprint: {}", made.fingerprint);
            println!("Add this line to ~/.ssh/authorized_keys on the server:");
            println!("{}", made.line);
            if args.kind == Kind::PostQuantum {
                eprintln!("The server needs OpenSSH 10.6 or later for this type of key.");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("wharfterm: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        assert_eq!(parse_args(&[]), Ok(Args::default()));
        let args = ["-t", "ed25519", "-f", "k", "-C", "me", "--no-passphrase"];
        let expected = Args {
            kind: Kind::Ed25519,
            file: Some("k".into()),
            comment: Some("me".into()),
            no_passphrase: true,
        };
        assert_eq!(parse_args(&args), Ok(expected));
        let unknown = parse_args(&["-t", "rsa"]).unwrap_err();
        assert_eq!(unknown, "unknown key type rsa (known: mldsa44-ed25519, ed25519)");
        assert_eq!(parse_args(&["-f"]).unwrap_err(), "-f needs a value");
        assert_eq!(parse_args(&["-N"]).unwrap_err(), "unknown option -N");
    }
}
