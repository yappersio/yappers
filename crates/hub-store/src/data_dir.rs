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

impl DataDir {
    /// `override_path`, else [`HUB_DATA_DIR_ENV`], else the platform's default, created and
    /// canonical.
    pub fn resolve(override_path: Option<&Path>) -> StoreResult<Self> {
        let path = match override_path {
            Some(path) => path.to_path_buf(),
            None => match env::var_os(HUB_DATA_DIR_ENV) {
                Some(path) => PathBuf::from(path),
                None => platform_default_data_dir()?,
            },
        };
        fs::create_dir_all(&path).map_err(StoreError::DataDir)?;
        let canonical = fs::canonicalize(path).map_err(StoreError::DataDir)?;
        Ok(Self(canonical))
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

/// Windows and macOS name the folder after the bundle identifier; Windows keeps it beside the
/// desktop's WebView data, as the desktop itself does.
fn platform_default_data_dir() -> StoreResult<PathBuf> {
    #[cfg(windows)]
    if let Some(base) = env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(base).join("io.yappers.app").join("store"));
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME") {
        return Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("io.yappers.app"));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let xdg = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let home = env::var_os("HOME").map(PathBuf::from);
        linux_default_data_dir(xdg.as_deref(), home.as_deref()).map_err(StoreError::DataDir)
    }

    #[cfg(any(windows, target_os = "macos"))]
    Ok(env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".yappers-data"))
}

#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn linux_default_data_dir(xdg: Option<&Path>, home: Option<&Path>) -> std::io::Result<PathBuf> {
    if let Some(base) = xdg.filter(|path| path.is_absolute()) {
        return Ok(base.join("yappers"));
    }
    home.filter(|path| path.is_absolute())
        .map(|home| home.join(".local").join("share").join("yappers"))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "user data home unavailable")
        })
}

#[cfg(test)]
mod linux_tests;

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_default_is_the_desktop_store() {
        let base = env::var_os("LOCALAPPDATA").expect("Windows user has LOCALAPPDATA");
        assert_eq!(
            platform_default_data_dir().unwrap(),
            PathBuf::from(base).join("io.yappers.app").join("store")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default_uses_user_application_support() {
        let home = env::var_os("HOME").expect("macOS user has HOME");
        assert_eq!(
            platform_default_data_dir().unwrap(),
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("io.yappers.app")
        );
    }
}
