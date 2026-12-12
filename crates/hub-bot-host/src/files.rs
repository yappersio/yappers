//! Private folders and atomic private writes: what a server or a bot keeps is the owner's only.
use std::path::Path;

/// Creates `path` private to the server user (0700 on Unix); a symlink is refused.
pub fn private_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err(format!("{} must not be a symlink", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Makes `path` (a folder that exists) passable but not listable by other users (0711 on
/// Unix): a script running as its own user reaches its package inside, nothing else.
pub fn traversable_directory(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o711))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Makes the tree at `path` readable by every user (folders 0755, files 0644 on Unix): a
/// package or the SDKs, public code a script running as its own user reads. Links are not
/// followed.
pub fn readable_tree(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut pending = vec![path.to_path_buf()];
        while let Some(next) = pending.pop() {
            let meta = std::fs::symlink_metadata(&next).map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let mode = if meta.is_dir() { 0o755 } else { 0o644 };
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(mode))
                .map_err(|e| format!("{}: {e}", next.display()))?;
            if meta.is_dir() {
                for entry in std::fs::read_dir(&next).map_err(|e| e.to_string())? {
                    pending.push(entry.map_err(|e| e.to_string())?.path());
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Makes the tree at `path` (a bot's package) readable by the user its script runs as and by
/// no other bot's user: kept the server's, with the script user's own group (folders 0750,
/// files 0640), so the server still replaces and removes it. Without a user of its own the
/// script runs as the server user and the tree stays private (0700/0600). Links are not
/// followed. Changing the group needs CAP_CHOWN (the systemd unit and the Docker image give
/// it).
pub fn bot_readable_tree(
    path: &Path,
    run_as: Option<crate::supervisor::RunAs>,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let (dir_mode, file_mode) = if run_as.is_some() {
            (0o750, 0o640)
        } else {
            (0o700, 0o600)
        };
        let mut pending = vec![path.to_path_buf()];
        while let Some(next) = pending.pop() {
            let meta = std::fs::symlink_metadata(&next).map_err(|e| e.to_string())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if let Some(run_as) = run_as {
                std::os::unix::fs::lchown(&next, None, Some(run_as.gid))
                    .map_err(|e| format!("{}: {e}", next.display()))?;
            }
            let mode = if meta.is_dir() { dir_mode } else { file_mode };
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(mode))
                .map_err(|e| format!("{}: {e}", next.display()))?;
            if meta.is_dir() {
                for entry in std::fs::read_dir(&next).map_err(|e| e.to_string())? {
                    pending.push(entry.map_err(|e| e.to_string())?.path());
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (path, run_as);
    Ok(())
}

/// Gives the folder `path` (a script's temporary folder) to the user its script runs as:
/// owned by it, 0700. Without one it stays the server user's, 0700.
pub fn bot_owned_directory(
    path: &Path,
    run_as: Option<crate::supervisor::RunAs>,
) -> Result<(), String> {
    // Linux clears this directory in place as the bot. The non-root
    // daemon cannot chmod it again after chown (it has no CAP_FOWNER).
    #[cfg(target_os = "linux")]
    if let Some(user) = run_as
        && let Ok(meta) = path.symlink_metadata()
    {
        use std::os::unix::fs::MetadataExt;
        if meta.is_dir()
            && meta.uid() == user.uid
            && meta.gid() == user.gid
            && meta.mode() & 0o7777 == 0o700
        {
            return Ok(());
        }
    }
    private_directory(path)?;
    #[cfg(unix)]
    if let Some(run_as) = run_as {
        std::os::unix::fs::lchown(path, Some(run_as.uid), Some(run_as.gid))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = run_as;
    Ok(())
}

/// R7-5: clears a script's temporary folder without CAP_DAC_OVERRIDE. The folder is given
/// back to the server user (CAP_CHOWN, which stays), its entries are removed without
/// following symlinks, and the next start gives it to the script user again.
pub fn clear_bot_tmp(path: &Path, run_as: Option<crate::supervisor::RunAs>) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(format!("{} must be a folder", path.display()));
    }
    #[cfg(target_os = "linux")]
    if let Some(run_as) = run_as {
        // N2: a 0700 subfolder full of files is removed by the bot's own uid, recursively.
        return crate::supervisor::clear_uid_tree(run_as, path);
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    if run_as.is_some() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: `geteuid`/`getegid` have no preconditions.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        std::os::unix::fs::lchown(path, Some(uid), Some(gid))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = run_as;
    for entry in std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let entry_path = entry.path();
        let meta = entry
            .path()
            .symlink_metadata()
            .map_err(|e| format!("{}: {e}", entry_path.display()))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            std::fs::remove_dir_all(&entry_path)
                .map_err(|e| format!("{}: {e}", entry_path.display()))?;
        } else {
            std::fs::remove_file(&entry_path)
                .map_err(|e| format!("{}: {e}", entry_path.display()))?;
        }
    }
    Ok(())
}

/// Writes `bytes` to `path` atomically, private to the server user (0600 on Unix).
pub fn private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let temp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temp)
        .map_err(|e| format!("{}: {e}", temp.display()))?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
}
