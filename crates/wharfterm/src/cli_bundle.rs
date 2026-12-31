//! `wharfterm export <file>` and `wharfterm import <file>`: the profile file (profiles,
//! snippets, highlight rules, appearance) sealed with a passphrase.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use wharfterm_core::bundle::{self, Contents};
use wharfterm_core::profile::{Absorbed, ProfileFile};
use wharfterm_core::secrets::{self, KeychainStore};

use crate::console;

/// The export as a sealed bundle.
pub fn seal(contents: &Contents, passphrase: &str) -> Result<Vec<u8>, bundle::Error> {
    bundle::seal(passphrase, contents.to_text().as_bytes())
}

/// The export inside a sealed bundle.
pub fn open(sealed: &[u8], passphrase: &str) -> Result<Contents, String> {
    let plain = bundle::open(passphrase, sealed).map_err(|e| e.to_string())?;
    let text = String::from_utf8(plain).map_err(|_| "the bundle holds no profile file")?;
    Contents::parse(&text).map_err(|e| format!("the bundle holds no profile file: {e}"))
}

/// Names of the profiles in `found` that `profiles` does not have yet: the
/// ones an import adds, and the only ones it gives saved secrets to.
pub fn new_names(profiles: &ProfileFile, found: &ProfileFile) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for profile in &found.profiles {
        if profiles.find(&profile.name).is_none() && !names.contains(&profile.name) {
            names.push(profile.name.clone());
        }
    }
    names
}

/// One line about what an import added.
fn summary(added: Absorbed, path: &Path) -> String {
    let tunnels = match added.tunnels {
        0 => String::new(),
        n => format!(", {n} tunnels"),
    };
    let appearance = if added.appearance { ", and the appearance" } else { "" };
    let left_out = match added.left_out {
        0 => String::new(),
        n => format!(
            "; {n} things that run by themselves (commands of local shells, login steps, X11 \
             forwarding) were not taken: `wharfterm import --own` takes them from a file of your own"
        ),
    };
    format!(
        "added to {}: {} profiles, {} snippets, {} highlight rules{tunnels}{appearance} (names already there are kept){left_out}",
        path.display(),
        added.profiles,
        added.snippets,
        added.highlights,
    )
}

/// The new passphrase, asked twice. `None` (after a message) when there is
/// nobody to ask, the answers differ or it is empty.
fn new_passphrase() -> Option<String> {
    let first = console::read_secret("Passphrase for the export: ")?;
    if first.is_empty() {
        eprintln!("wharfterm: the passphrase must not be empty");
        return None;
    }
    let second = console::read_secret("The same passphrase again: ")?;
    if first != second {
        eprintln!("wharfterm: the two passphrases differ");
        return None;
    }
    Some(first)
}

fn profile_path() -> Result<std::path::PathBuf, ExitCode> {
    ProfileFile::default_path().ok_or_else(|| {
        eprintln!("wharfterm: cannot determine the configuration directory");
        ExitCode::FAILURE
    })
}

/// `wharfterm export [--with-secrets] <file>`: never writes over an existing file.
pub fn export(file: &str, with_secrets: bool) -> ExitCode {
    let path = match profile_path() {
        Ok(path) => path,
        Err(code) => return code,
    };
    let profiles = match ProfileFile::load(&path) {
        Ok(profiles) => profiles,
        Err(e) => {
            eprintln!("wharfterm: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    if Path::new(file).exists() {
        eprintln!("wharfterm: {file} already exists; choose another name");
        return ExitCode::FAILURE;
    }
    let Some(passphrase) = new_passphrase() else {
        return ExitCode::FAILURE;
    };
    let secrets = if with_secrets {
        let names = profiles.profiles.iter().map(|p| p.name.as_str());
        match secrets::export(&KeychainStore::new(), names) {
            Ok(secrets) => secrets,
            Err(e) => {
                eprintln!("wharfterm: cannot read the saved passwords: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        Vec::new()
    };
    let what = if with_secrets {
        format!("{} saved passwords/passphrases", secrets.len())
    } else {
        "no saved passwords".to_string()
    };
    let count = profiles.profiles.len();
    let sealed = match seal(&Contents { file: profiles, secrets }, &passphrase) {
        Ok(sealed) => sealed,
        Err(e) => {
            eprintln!("wharfterm: {e}");
            return ExitCode::FAILURE;
        }
    };
    let written = wharfterm_core::private::create_new(Path::new(file))
        .and_then(|mut out| out.write_all(&sealed));
    if let Err(e) = written {
        eprintln!("wharfterm: {file}: {e}");
        return ExitCode::FAILURE;
    }
    println!("{count} profiles exported to {file} ({what})");
    ExitCode::SUCCESS
}

/// `wharfterm import <file>` for a file made by `wharfterm export`.
pub fn import(file: &str, own: bool) -> ExitCode {
    let sealed = match std::fs::read(file) {
        Ok(sealed) => sealed,
        Err(e) => {
            eprintln!("wharfterm: {file}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let ours = sealed.starts_with(b"WHARFTERM-BUNDLE ")
        || sealed.starts_with(wharfterm_core::legacy::BUNDLE_PREFIX);
    if !ours {
        eprintln!("wharfterm: {file} is not a file made by wharfterm export");
        return ExitCode::FAILURE;
    }
    let Some(passphrase) = console::read_secret("Passphrase of the export: ") else {
        return ExitCode::FAILURE;
    };
    let found = match open(&sealed, &passphrase) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("wharfterm: {file}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let path = match profile_path() {
        Ok(path) => path,
        Err(code) => return code,
    };
    // A file that cannot be read is never written over.
    let mut profiles = match ProfileFile::load(&path) {
        Ok(profiles) => profiles,
        Err(e) => {
            eprintln!("wharfterm: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let names = new_names(&profiles, &found.file);
    let added = profiles.absorb(found.file, own);
    if added.any()
        && let Err(e) = profiles.save(&path)
    {
        eprintln!("wharfterm: {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    println!("{}", summary(added, &path));
    // Only once the profiles are saved: secrets are filed under their names.
    if found.secrets.is_empty() {
        return ExitCode::SUCCESS;
    }
    match secrets::restore(&KeychainStore::new(), &found.secrets, &names) {
        Ok(stored) => {
            println!("{stored} saved passwords/passphrases put in the system keychain");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("wharfterm: the saved passwords were not put in the keychain: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_profiles_open_again() {
        let profiles = ProfileFile::parse(
            "[[snippet]]\nname = \"up\"\ntext = \"uptime\"\n\n\
             [[profile]]\nname = \"db\"\nprotocol = \"tcp\"\nhost = \"db.lan\"\nport = 5432\n",
        )
        .unwrap();
        let secret = secrets::Exported {
            profile: "db".into(),
            kind: secrets::SecretKind::Password,
            value: "pw".into(),
        };
        let contents = Contents { file: profiles, secrets: vec![secret] };
        let sealed = seal(&contents, "pass").unwrap();
        assert_eq!(open(&sealed, "pass").unwrap(), contents);
        let wrong = open(&sealed, "other").unwrap_err();
        assert!(wrong.contains("wrong passphrase"), "{wrong}");
    }

    #[test]
    fn only_profiles_an_import_adds_are_new() {
        let tcp = |name: &str| {
            format!(
                "[[profile]]\nname = \"{name}\"\nprotocol = \"tcp\"\nhost = \"h\"\nport = 1\n\n"
            )
        };
        let here = ProfileFile::parse(&tcp("web")).unwrap();
        let text = [tcp("web"), tcp("db"), tcp("db"), tcp("mail")].concat();
        let found = ProfileFile::parse(&text).unwrap();
        assert_eq!(new_names(&here, &found), ["db", "mail"]);
    }

    #[test]
    fn a_bundle_of_something_else_is_refused() {
        let sealed = bundle::seal("pass", &[0xff, 0xfe]).unwrap();
        assert_eq!(open(&sealed, "pass").unwrap_err(), "the bundle holds no profile file");
        let sealed = bundle::seal("pass", b"[[profile]]\nname = 3\n").unwrap();
        assert!(
            open(&sealed, "pass").unwrap_err().starts_with("the bundle holds no profile file:")
        );
    }

    #[test]
    fn summary_names_what_was_added() {
        let added = Absorbed {
            profiles: 2,
            snippets: 1,
            highlights: 0,
            tunnels: 3,
            appearance: true,
            left_out: 0,
        };
        let line = summary(added, Path::new("p.toml"));
        assert_eq!(
            line,
            "added to p.toml: 2 profiles, 1 snippets, 0 highlight rules, 3 tunnels, and the appearance \
             (names already there are kept)"
        );
    }
}
