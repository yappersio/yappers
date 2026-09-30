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
            None => match env::var_os(HUB_DATA_DIR_ENV) {
                Some(path) => PathBuf::from(path),
                None => platform_default().map_err(StoreError::DataDir)?,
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

fn platform_default() -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    if let Some(base) = env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(base).join("IrohHub"));
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = env::var_os("HOME") {
        return Ok(PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("IrohHub"));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let xdg = env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let home = env::var_os("HOME").map(PathBuf::from);
        linux_default_data_dir(xdg.as_deref(), home.as_deref())
    }

    #[cfg(any(windows, target_os = "macos"))]
    Ok(env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".hub-data"))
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
mod linux_tests {
    use super::*;

    #[test]
    fn linux_data_dir_ignores_empty_and_relative_xdg() {
        let home = tempfile::tempdir().unwrap();
        let expected = home.path().join(".local/share/iroh-hub");
        for xdg in [None, Some(Path::new("")), Some(Path::new("relative/data"))] {
            assert_eq!(
                linux_default_data_dir(xdg, Some(home.path())).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn linux_data_dir_uses_absolute_xdg() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(
            linux_default_data_dir(Some(base.path()), None).unwrap(),
            base.path().join("iroh-hub")
        );
    }

    #[test]
    fn linux_data_dir_without_absolute_home_never_uses_cwd() {
        for home in [None, Some(Path::new("")), Some(Path::new("relative/home"))] {
            assert_eq!(
                linux_default_data_dir(None, home).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn macos_default_uses_user_application_support() {
        let home = env::var_os("HOME").expect("macOS user has HOME");
        assert_eq!(
            platform_default().unwrap(),
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("IrohHub")
        );
    }
}
