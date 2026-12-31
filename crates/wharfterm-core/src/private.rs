//! Files and folders for their owner alone: logs hold what was on the
//! screen, exports hold server names and passwords, the profile file the
//! hash of the lock's password.

use std::fs::{File, OpenOptions};
use std::path::Path;

/// `options` for a file that, when it is made now, is readable by its
/// owner alone (Unix; elsewhere the folder's rules apply).
pub fn owner_only(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

/// A new file at `path` for its owner alone; an error if something is
/// there already (a link someone left there is not followed either).
pub fn create_new(path: &Path) -> std::io::Result<File> {
    owner_only(OpenOptions::new().write(true).create_new(true)).open(path)
}

/// The file at `path` to add to at its end, made for its owner alone if it
/// is not there yet.
pub fn append(path: &Path) -> std::io::Result<File> {
    owner_only(OpenOptions::new().create(true).append(true)).open(path)
}

/// Write `bytes` to a new file at `path` in place of whatever is there:
/// what was there is removed first, so neither its permissions nor a link
/// in its place are kept.
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::io::Write::write_all(&mut create_new(path)?, bytes)
}

/// Make the folder `dir` and those above it; the ones made now are for
/// their owner alone.
pub fn create_dir_all(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn files_and_folders_are_for_their_owner_alone() {
        let dir = std::env::temp_dir().join(format!("wharfterm-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        create_dir_all(&dir.join("logs")).unwrap();
        assert_eq!(mode(&dir.join("logs")), 0o700);
        let log = dir.join("logs/a.log");
        drop(append(&log).unwrap());
        assert_eq!(mode(&log), 0o600);

        // A wide open leftover, and a link to someone else's file: neither
        // is written through.
        let target = dir.join("target");
        std::fs::write(&target, b"theirs").unwrap();
        let file = dir.join("profiles.toml.tmp");
        std::os::unix::fs::symlink(&target, &file).unwrap();
        write(&file, b"mine").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"theirs");
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        assert_eq!(mode(&file), 0o600);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
        write(&file, b"again").unwrap();
        assert_eq!(mode(&file), 0o600);
        assert!(create_new(&file).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
