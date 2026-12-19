//! The server password: what seals the account's data-at-rest key and both vaults.
//!
//! No OS keystore runs on a headless box, so the operator holds the password, in one of three
//! places, tried in this order:
//!
//! 1. `YAPPERS_SERVER_PASSPHRASE`: a passphrase in the environment (an operator who types it
//!    at each start, or a secrets manager that injects it);
//! 2. `YAPPERS_SERVER_KEY_FILE`: a key file at that path (a Docker or systemd secret mount);
//! 3. the default: `server.key` in the config folder, which `init` creates with 32 random
//!    bytes (64 hex characters), private to the server user (0600).
//!
//! The key file never lives inside the data folder: a copied or stolen data folder alone opens
//! nothing. A key file that is a symlink, is not private (Unix), or does not hold a full key is
//! refused. A systemd unit passes it as a credential (`LoadCredential`, read through
//! `YAPPERS_SERVER_KEY_FILE=%d/server-key`), readable by the service only.
//!
//! The passphrase is taken out of the process environment at start ([`take_passphrase`]), so
//! no later reader of the environment sees it. (Linux keeps the start-time environment in
//! `/proc/<pid>/environ`, readable by the server's own user only; scripts run as their own
//! user with `YAPPERS_SERVER_SCRIPT_USER`.)
use crate::paths::Paths;
use hub_bot_host::files::{private_directory, private_write};
use std::{io::Read, path::Path, sync::OnceLock};
use zeroize::Zeroizing;

/// The passphrase taken from the environment at start, if one was set.
static PASSPHRASE: OnceLock<Option<Zeroizing<String>>> = OnceLock::new();

/// Takes `YAPPERS_SERVER_PASSPHRASE` out of the environment and keeps it for [`read`].
///
/// # Safety
///
/// Must run before any other thread exists: it changes the process environment.
pub unsafe fn take_passphrase() {
    let value = std::env::var_os(PASSPHRASE_ENV)
        .filter(|value| !value.is_empty())
        .map(|value| Zeroizing::new(value.to_string_lossy().into_owned()));
    if value.is_some() {
        // SAFETY: the caller guarantees no other thread reads or writes the environment.
        unsafe { std::env::remove_var(PASSPHRASE_ENV) };
    }
    let _ = PASSPHRASE.set(value);
}

fn passphrase() -> Option<&'static Zeroizing<String>> {
    PASSPHRASE.get().and_then(Option::as_ref)
}

pub const PASSPHRASE_ENV: &str = "YAPPERS_SERVER_PASSPHRASE";
pub const KEY_FILE_ENV: &str = "YAPPERS_SERVER_KEY_FILE";
const MIN_PASSPHRASE: usize = 12;
const MAX_SECRET: u64 = 1024;

/// Where this run's password comes from.
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    Passphrase,
    KeyFile(std::path::PathBuf),
}

pub fn source(paths: &Paths) -> Result<Source, String> {
    source_with(paths, |name| {
        if name == PASSPHRASE_ENV {
            passphrase().map(|value| value.as_str().into())
        } else {
            std::env::var_os(name)
        }
    })
}

pub fn source_with(
    paths: &Paths,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Source, String> {
    if env(PASSPHRASE_ENV).is_some_and(|value| !value.is_empty()) {
        return Ok(Source::Passphrase);
    }
    let file = env(KEY_FILE_ENV)
        .filter(|value| !value.is_empty())
        .map_or_else(|| paths.key_file(), std::path::PathBuf::from);
    if file.starts_with(&paths.data) {
        return Err(format!(
            "the key file {} must not be inside the data folder",
            file.display()
        ));
    }
    Ok(Source::KeyFile(file))
}

/// The password for an existing server.
pub fn read(source: &Source) -> Result<Zeroizing<String>, String> {
    match source {
        Source::Passphrase => {
            let value = passphrase()
                .map(|value| value.as_str().to_owned())
                .ok_or_else(|| format!("{PASSPHRASE_ENV} is not set"))?;
            if value.chars().count() < MIN_PASSPHRASE {
                return Err(format!(
                    "{PASSPHRASE_ENV} must be at least {MIN_PASSPHRASE} characters"
                ));
            }
            Ok(Zeroizing::new(value))
        }
        Source::KeyFile(path) => read_key_file(path),
    }
}

/// `init`: the passphrase as given, or a new key file (one already there is kept and used).
pub fn create(source: &Source) -> Result<Zeroizing<String>, String> {
    if let Source::KeyFile(path) = source
        && !path.exists()
    {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut bytes[..])
            .map_err(|_| "no system randomness".to_owned())?;
        let hex = Zeroizing::new(data_encoding::HEXLOWER.encode(&bytes[..]));
        if let Some(parent) = path.parent() {
            private_directory(parent)?;
        }
        private_write(path, format!("{}\n", hex.as_str()).as_bytes())?;
    }
    read(source)
}

fn read_key_file(path: &Path) -> Result<Zeroizing<String>, String> {
    let credentials = std::env::var_os("CREDENTIALS_DIRECTORY").map(std::path::PathBuf::from);
    read_key_from(path, credentials.as_deref())
}

fn read_key_from(path: &Path, _credentials: Option<&Path>) -> Result<Zeroizing<String>, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| {
        format!(
            "cannot read the key file {}: {e} (run `yappers-server init` first)",
            path.display()
        )
    })?;
    if metadata.file_type().is_symlink() && !is_secret_mount(path) {
        return Err(format!(
            "the key file {} must not be a symlink",
            path.display()
        ));
    }
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    if !is_secret_mount(path) {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if !meta.is_file()
            || (meta.mode() & 0o077 != 0 && !is_credential(path, _credentials, &meta))
        {
            return Err(format!(
                "the key file {} must be private to its owner (chmod 600)",
                path.display()
            ));
        }
    }
    let mut text = Zeroizing::new(String::new());
    file.take(MAX_SECRET)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let trimmed = Zeroizing::new(text.trim().to_owned());
    if trimmed.chars().count() < MIN_PASSPHRASE {
        return Err(format!(
            "the key file {} holds no usable key",
            path.display()
        ));
    }
    Ok(trimmed)
}

/// LoadCredential can expose an ACL read grant as the group read bit. Limit that
/// exception to a direct, read-only credential in the service's protected directory.
#[cfg(unix)]
fn is_credential(path: &Path, credentials: Option<&Path>, file: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(dir) = credentials else { return false };
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let trusted = |owner| owner == 0 || owner == uid;
    dir.is_absolute()
        && path.parent() == Some(dir)
        && file.mode() & 0o7777 == 0o440
        && trusted(file.uid())
        && dir.canonicalize().is_ok_and(|resolved| resolved == dir)
        && dir
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_dir() && trusted(meta.uid()) && meta.mode() & 0o027 == 0)
}

/// Docker and Kubernetes mount secrets through symlinks under `/run/secrets`.
fn is_secret_mount(path: &Path) -> bool {
    path.starts_with("/run/secrets")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn paths(root: &Path) -> Paths {
        Paths {
            config: root.join("config"),
            data: root.join("data"),
        }
    }

    #[test]
    fn init_makes_a_private_random_key_and_reuses_it() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        let source = source_with(&paths, |_| None).unwrap();
        assert_eq!(source, Source::KeyFile(paths.key_file()));
        assert!(read(&source).is_err());
        let first = create(&source).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(*create(&source).unwrap(), *first);
        assert_eq!(*read(&source).unwrap(), *first);
        let other = tempfile::tempdir().unwrap();
        let other = paths_for(other.path());
        assert_ne!(
            *create(&source_with(&other, |_| None).unwrap()).unwrap(),
            *first
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(paths.key_file())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    fn paths_for(root: &Path) -> Paths {
        paths(root)
    }

    #[test]
    fn a_passphrase_wins_and_a_key_file_in_the_data_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let paths = paths(root.path());
        let with_passphrase = |name: &str| {
            (name == PASSPHRASE_ENV).then(|| OsString::from("a long enough passphrase"))
        };
        assert_eq!(
            source_with(&paths, with_passphrase).unwrap(),
            Source::Passphrase
        );
        let inside = paths.data.join("server.key");
        let inside_os = inside.clone().into_os_string();
        let in_data = move |name: &str| (name == KEY_FILE_ENV).then(|| inside_os.clone());
        assert!(source_with(&paths, in_data).is_err());
    }

    #[test]
    fn a_short_key_file_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("short.key");
        private_write(&file, b"short\n").unwrap();
        assert!(read(&Source::KeyFile(file)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn only_a_protected_direct_credential_can_be_group_readable() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().canonicalize().unwrap();
        let file = dir.join("server-key");
        let chmod = |path: &Path, mode| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        private_write(&file, b"a long enough test value").unwrap();
        chmod(&dir, 0o700);
        chmod(&file, 0o440);
        assert!(read_key_from(&file, Some(&dir)).is_ok());
        assert!(read_key_from(&file, None).is_err());
        assert!(read_key_from(&file, dir.parent()).is_err());
        let link = dir.join("link");
        symlink(&file, &link).unwrap();
        assert!(read_key_from(&link, Some(&dir)).is_err());
        chmod(&dir, 0o777);
        assert!(read_key_from(&file, Some(&dir)).is_err());
        chmod(&dir, 0o700);
        for mode in [0o444, 0o460, 0o640] {
            chmod(&file, mode);
            assert!(read_key_from(&file, Some(&dir)).is_err());
        }
    }
}
