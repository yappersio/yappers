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
