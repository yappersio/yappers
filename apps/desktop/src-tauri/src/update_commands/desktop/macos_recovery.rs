//! A durable copy outside the plugin's auto-deleted temporary backup.
use std::{fs, io, path::Path};

pub(super) fn install(
    bundle: &Path,
    recovery: &Path,
    copy: impl Fn(&Path, &Path) -> io::Result<()>,
    install: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    // Never overwrite a previous recovery copy. A copy failure prevents installation.
    fs::create_dir(recovery).map_err(|_| "update_disk")?;
    let backup = recovery.join(bundle.file_name().ok_or("update_disk")?);
    copy(bundle, &backup).map_err(|_| "update_disk")?;
    match install() {
        Ok(()) => {
            if let Err(error) = fs::remove_dir_all(recovery) {
                tracing::warn!(%error, path = %recovery.display(), "Could not remove update recovery copy");
            }
            Ok(())
        }
        Err(error) => {
            match bundle.try_exists() {
                Ok(false) => {
                    if let Err(restore_error) = copy(&backup, bundle) {
                        tracing::error!(%restore_error, path = %backup.display(), "App restore failed; recovery copy retained");
                        return Err("update_disk".into());
                    }
                }
                Ok(true) => {}
                Err(restore_error) => {
                    tracing::error!(%restore_error, path = %backup.display(), "App path unavailable; recovery copy retained");
                    return Err("update_disk".into());
                }
            }
            // Keep the independent copy on every failure, including a failed restore.
            tracing::warn!(path = %backup.display(), "App update failed; recovery copy retained");
            Err(error)
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn copy_bundle(source: &Path, destination: &Path) -> io::Result<()> {
    // ditto preserves bundle symlinks, permissions, resources and extended attributes.
    let status = std::process::Command::new("/usr/bin/ditto")
        .args(["--rsrc", "--extattr"])
        .arg(source)
        .arg(destination)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("App bundle copy failed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_replacement_restores_missing_bundle_and_success_removes_backup() {
        fn copy(source: &Path, destination: &Path) -> io::Result<()> {
            fs::create_dir(destination)?;
            fs::copy(source.join("executable"), destination.join("executable"))?;
            Ok(())
        }
        let directory = tempfile::tempdir().unwrap();
        let bundle = directory.path().join("Yappers.app");
        fs::create_dir(&bundle).unwrap();
        fs::write(bundle.join("executable"), b"working app").unwrap();
        let backup = directory.path().join("failed");
        assert!(
            install(&bundle, &backup, copy, || {
                fs::remove_dir_all(&bundle).unwrap();
                Err("update_installer".into())
            })
            .is_err()
        );
        assert_eq!(fs::read(bundle.join("executable")).unwrap(), b"working app");
        assert_eq!(
            fs::read(backup.join("Yappers.app/executable")).unwrap(),
            b"working app"
        );
        let success = directory.path().join("success");
        install(&bundle, &success, copy, || Ok(())).unwrap();
        assert!(!success.exists());
        assert!(backup.exists());
        let failed_restore = directory.path().join("restore-failed");
        assert!(
            install(
                &bundle,
                &failed_restore,
                |src, dst| {
                    if dst == bundle {
                        return Err(io::Error::other("permission denied"));
                    }
                    copy(src, dst)
                },
                || {
                    fs::remove_dir_all(&bundle).unwrap();
                    Err("update_installer".into())
                }
            )
            .is_err()
        );
        assert_eq!(
            fs::read(failed_restore.join("Yappers.app/executable")).unwrap(),
            b"working app"
        );
    }
}
