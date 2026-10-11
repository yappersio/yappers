use std::{
    env,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "android", target_os = "ios"))]
use std::os::fd::AsRawFd;

use crate::{StoreError, StoreResult};

pub const HUB_DATA_DIR_ENV: &str = "HUB_DATA_DIR";
const LOCK_FILE: &str = ".hub.lock";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDir(PathBuf);

/// Startup-only metadata; never persisted or part of a signed/store record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataDirNotice {
    LegacyStoreAlsoPresent { legacy_dir: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDirResolution {
    pub data_dir: DataDir,
    pub notice: Option<DataDirNotice>,
}

impl DataDir {
    pub fn resolve(override_path: Option<&Path>) -> StoreResult<Self> {
        Self::resolve_with_notice(override_path).map(|resolved| resolved.data_dir)
    }

    pub fn resolve_with_notice(override_path: Option<&Path>) -> StoreResult<DataDirResolution> {
        let (path, notice) = match override_path {
            Some(path) => (path.to_path_buf(), None),
            None => match env::var_os(HUB_DATA_DIR_ENV) {
                Some(path) => (PathBuf::from(path), None),
                None => platform_default_resolution()?,
            },
        };
        fs::create_dir_all(&path).map_err(StoreError::DataDir)?;
        let canonical = fs::canonicalize(path).map_err(StoreError::DataDir)?;
        Ok(DataDirResolution {
            data_dir: Self(canonical),
            notice,
        })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn lock(&self) -> StoreResult<InstanceLock> {
        let path = self.0.join(LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|source| StoreError::LockOpen {
                path: path.clone(),
                source,
            })?;

        match try_lock_instance(&file) {
            Ok(()) => Ok(InstanceLock { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => {
                Err(StoreError::DataDirLocked(self.0.clone()))
            }
            Err(std::fs::TryLockError::Error(source)) => {
                Err(StoreError::LockAcquire { path, source })
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn try_lock_instance(file: &File) -> Result<(), std::fs::TryLockError> {
    file.try_lock()
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn try_lock_instance(file: &File) -> Result<(), std::fs::TryLockError> {
    // Rust's standard-library file locking is not implemented on Android.
    // `flock` is released when `InstanceLock` drops its file descriptor, like
    // `File::try_lock` on the desktop targets.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return Ok(());
    }
    let source = std::io::Error::last_os_error();
    if matches!(
        source.raw_os_error(),
        Some(code) if code == libc::EAGAIN || code == libc::EWOULDBLOCK
    ) {
        Err(std::fs::TryLockError::WouldBlock)
    } else {
        Err(std::fs::TryLockError::Error(source))
    }
}

pub(crate) struct InstanceLock {
    _file: File,
}

fn platform_default_resolution() -> StoreResult<(PathBuf, Option<DataDirNotice>)> {
    #[cfg(windows)]
    if let Some(base) = env::var_os("LOCALAPPDATA") {
        return Ok((PathBuf::from(base).join("IrohHub"), None));
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME") {
        return Ok((
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("IrohHub"),
            None,
        ));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let xdg = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let home = env::var_os("HOME").map(PathBuf::from);
        let cwd = env::current_dir().ok();
        linux_default_data_dir_with_legacy_notice(
            xdg.as_deref(),
            home.as_deref(),
            cwd.as_deref(),
            |from, to| fs::rename(from, to),
        )
    }

    #[cfg(any(windows, target_os = "macos"))]
    Ok((
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".hub-data"),
        None,
    ))
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn linux_default_data_dir(xdg: Option<&Path>, home: Option<&Path>) -> std::io::Result<PathBuf> {
    if let Some(base) = xdg.filter(|path| path.is_absolute()) {
        return Ok(base.join("iroh-hub"));
    }
    home.filter(|path| path.is_absolute())
        .map(|home| home.join(".local").join("share").join("iroh-hub"))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "user data home unavailable")
        })
}

#[cfg(test)]
mod linux_tests;

#[cfg(test)]
fn linux_default_data_dir_with_legacy(
    xdg: Option<&Path>,
    home: Option<&Path>,
    cwd: Option<&Path>,
    rename: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> StoreResult<PathBuf> {
    linux_default_data_dir_with_legacy_notice(xdg, home, cwd, rename).map(|(path, _)| path)
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn linux_default_data_dir_with_legacy_notice(
    xdg: Option<&Path>,
    home: Option<&Path>,
    cwd: Option<&Path>,
    rename: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> StoreResult<(PathBuf, Option<DataDirNotice>)> {
    let preferred = linux_default_data_dir(xdg, home);
    let Some(cwd) = cwd else {
        return preferred
            .map(|path| (path, None))
            .map_err(StoreError::DataDir);
    };
    let legacy = cwd.join(".hub-data");
    if !contains_store_state(&legacy).map_err(StoreError::DataDir)? {
        return preferred
            .map(|path| (path, None))
            .map_err(StoreError::DataDir);
    }
    let preferred = match preferred {
        Ok(path) => path,
        Err(error) => {
            eprintln!(
                "Warning: Hub data home unavailable ({error}); opening existing store at {}",
                legacy.display()
            );
            return Ok((legacy, None));
        }
    };
    match contains_store_state(&preferred) {
        Ok(true) => {
            eprintln!(
                "Warning: Hub data exists at both defaults; opening {} and leaving {} untouched",
                preferred.display(),
                legacy.display()
            );
            return Ok((
                preferred,
                Some(DataDirNotice::LegacyStoreAlsoPresent { legacy_dir: legacy }),
            ));
        }
        Ok(false) => {}
        Err(error) => {
            eprintln!(
                "Warning: cannot inspect new Hub data directory ({error}); opening existing store at {}",
                legacy.display()
            );
            return Ok((legacy, None));
        }
    }
    if fs::symlink_metadata(&legacy)
        .map_err(StoreError::DataDir)?
        .file_type()
        .is_symlink()
    {
        eprintln!(
            "Warning: legacy Hub data is linked; opening it in place at {}",
            legacy.display()
        );
        return Ok((legacy, None));
    }
    // A running older build must keep its directory at the path it still writes through.
    let canonical = fs::canonicalize(&legacy).map_err(StoreError::DataDir)?;
    // Held by a running build (opened in place before) or a move in progress:
    // resolve the path it holds, so a second launch hands off to that window.
    let _migration_lock = match DataDir(canonical).lock() {
        Ok(lock) => lock,
        Err(StoreError::DataDirLocked(_)) => {
            eprintln!(
                "Warning: legacy Hub data is in use; opening it in place at {}",
                legacy.display()
            );
            return Ok((legacy, None));
        }
        Err(error) => return Err(error),
    };
    let moved = (|| {
        fs::create_dir_all(preferred.parent().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "data directory has no parent",
            )
        })?)?;
        if contains_store_state(&preferred)? {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        // remove_dir is atomic and removes only an empty directory, never another store.
        match fs::symlink_metadata(&preferred) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                fs::remove_dir(&preferred)?;
            }
            Ok(_) => return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        rename(&legacy, &preferred)
    })();
    match moved {
        Ok(()) => Ok((preferred, None)),
        Err(error) => {
            if matches!(contains_store_state(&preferred), Ok(true)) {
                eprintln!(
                    "Warning: new Hub data appeared during migration; opening {} and leaving {} untouched",
                    preferred.display(),
                    legacy.display()
                );
                return Ok((
                    preferred,
                    Some(DataDirNotice::LegacyStoreAlsoPresent { legacy_dir: legacy }),
                ));
            }
            eprintln!(
                "Warning: cannot move legacy Hub data to {} ({error}); opening existing store at {}",
                preferred.display(),
                legacy.display()
            );
            Ok((legacy, None))
        }
    }
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn contains_store_state(directory: &Path) -> std::io::Result<bool> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let is_directory = if metadata.file_type().is_symlink() {
        fs::metadata(directory)?.is_dir()
    } else {
        metadata.is_dir()
    };
    if !is_directory {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            "Hub data path is not a directory",
        ));
    }
    for name in [
        "hub.redb",
        "vault",
        "identity.current",
        "identity.current.tmp",
        "identity-init.pending",
        "identity-init.pending.tmp",
        "paired-identity.pending",
        "paired-identity.pending.tmp",
        "pairing-attempt.current",
        "pairing-attempt.current.tmp",
        "account-backup.pending",
        "account-backup.pending.tmp",
    ] {
        match fs::symlink_metadata(directory.join(name)) {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_default_uses_user_application_support() {
        let home = env::var_os("HOME").expect("macOS user has HOME");
        assert_eq!(
            platform_default_resolution().unwrap().0,
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("IrohHub")
        );
    }
}
