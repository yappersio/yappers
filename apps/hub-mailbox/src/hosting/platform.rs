//! Native instance locking and durable no-replace private-key publication.
//! These are the existing supported-platform primitives, without protocol state.

#[cfg(not(windows))]
use std::fs;
use std::{fs::File, io, path::Path};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) fn try_lock(file: &File) -> Result<(), std::fs::TryLockError> {
    file.try_lock()
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(super) fn try_lock(file: &File) -> Result<(), std::fs::TryLockError> {
    use std::os::fd::AsRawFd;
    // SAFETY: the borrowed file owns a live descriptor; flock retains no Rust memory.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(code) if code == libc::EAGAIN || code == libc::EWOULDBLOCK)
    {
        Err(std::fs::TryLockError::WouldBlock)
    } else {
        Err(std::fs::TryLockError::Error(error))
    }
}

#[cfg(windows)]
pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW},
        core::PCWSTR,
    };
    let from = from
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let to = to
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: both owned, NUL-terminated path buffers remain live for the synchronous call.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| io::Error::from_raw_os_error((error.code().0 as u32 & 0xffff) as i32))
}

#[cfg(all(not(windows), not(any(target_os = "android", target_os = "ios"))))]
pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
    fs::hard_link(from, to)?;
    sync_parent(
        to.parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "key has no parent"))?,
    )?;
    fs::remove_file(from)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
    // The mobile app sandbox disallows hard links. The instance lock gives
    // single-writer publication, and this check never overwrites an existing key.
    if to.try_exists()? {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    fs::rename(from, to)
}

#[cfg(windows)]
pub(super) fn sync_parent(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn sync_parent(directory: &Path) -> io::Result<()> {
    File::open(directory)?.sync_all()
}
