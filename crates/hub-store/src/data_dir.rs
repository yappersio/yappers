use std::{
    env,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
};

use crate::{StoreError, StoreResult};

pub const HUB_DATA_DIR_ENV: &str = "HUB_DATA_DIR";
const LOCK_FILE: &str = ".hub.lock";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDir(PathBuf);

impl DataDir {
    pub fn resolve(override_path: Option<&Path>) -> StoreResult<Self> {
        let path = match override_path {
            Some(path) => path.to_path_buf(),
            None => env::var_os(HUB_DATA_DIR_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(platform_default),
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

        match file.try_lock() {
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

pub(crate) struct InstanceLock {
    _file: File,
}

fn platform_default() -> PathBuf {
    #[cfg(windows)]
    if let Some(base) = env::var_os("LOCALAPPDATA") {
        return PathBuf::from(base).join("IrohHub");
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("IrohHub");
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    if let Some(base) = env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(base).join("iroh-hub");
    }

    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".hub-data")
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_default_uses_user_application_support() {
        let home = env::var_os("HOME").expect("macOS user has HOME");
        assert_eq!(
            platform_default(),
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("IrohHub")
        );
    }
}
