//! Swap a verified file into place, and put the previous one back.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::{UpdateError, VerifiedBinary};

/// `<name>.previous`, keeping an extension such as `.exe` in `<name>`.
fn previous_path(target: &Path) -> PathBuf {
    sibling(target, ".previous")
}

fn displaced_path(target: &Path) -> PathBuf {
    sibling(target, ".rolled-back")
}

fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "yappers-server".to_owned());
    target.with_file_name(format!("{name}{suffix}"))
}

/// Rename the installed binary aside, then move the staged file onto its path.
pub(crate) fn install(verified: VerifiedBinary) -> Result<(), UpdateError> {
    let target = verified.target().to_owned();
    let staged = verified.path().to_owned();
    let previous = previous_path(&target);

    remove_if_exists(&previous)?;
    set_executable(&staged)?;
    let had_target = target.exists();
    if had_target {
        fs::rename(&target, &previous)?;
    }
    if let Err(error) = fs::rename(&staged, &target) {
        if had_target {
            let _ = fs::rename(&previous, &target);
        }
        return Err(UpdateError::Io(error));
    }
    Ok(())
}

/// Put `<name>.previous` back over the installed binary.
pub(crate) fn rollback(target: &Path) -> Result<(), UpdateError> {
    let previous = previous_path(target);
    if !previous.exists() {
        return Err(UpdateError::NothingToRollBack(
            previous.display().to_string(),
        ));
    }
    let displaced = displaced_path(target);
    remove_if_exists(&displaced)?;
    let had_target = target.exists();
    if had_target {
        fs::rename(target, &displaced)?;
    }
    if let Err(error) = fs::rename(&previous, target) {
        if had_target {
            let _ = fs::rename(&displaced, target);
        }
        return Err(UpdateError::Io(error));
    }
    // A running Windows executable cannot be deleted until it exits; leaving
    // the displaced file behind is harmless and the next rollback clears it.
    let _ = fs::remove_file(&displaced);
    Ok(())
}

fn remove_if_exists(path: &Path) -> Result<(), UpdateError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(UpdateError::Io(error)),
    }
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<(), UpdateError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(target: &Path, contents: &[u8]) -> VerifiedBinary {
        let path = target.with_file_name("yappers-server.staged");
        fs::write(&path, contents).unwrap();
        VerifiedBinary {
            path,
            target: target.to_owned(),
            version: "1.2.3".to_owned(),
        }
    }

    #[test]
    fn install_and_rollback_swap_files_in_a_temp_dir() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("yappers-server");
        fs::write(&target, b"old binary").unwrap();

        install(staged(&target, b"new binary")).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new binary");
        assert_eq!(
            fs::read(previous_path(&target)).unwrap(),
            b"old binary".to_vec()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o111,
                0
            );
        }

        rollback(&target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"old binary");
        assert!(!previous_path(&target).exists());
        assert!(!displaced_path(&target).exists());
    }

    #[test]
    fn first_install_has_nothing_to_roll_back() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("yappers-server");
        install(staged(&target, b"first binary")).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first binary");
        assert!(matches!(
            rollback(&target),
            Err(UpdateError::NothingToRollBack(_))
        ));
    }
}
