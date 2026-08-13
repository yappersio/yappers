use std::path::Path;

#[cfg(not(windows))]
use std::fs::File;

#[derive(Clone, Copy)]
pub(crate) enum MoveFileMode {
    PublishNew,
    ReplaceExisting,
}

#[cfg(windows)]
pub(crate) fn move_file(from: &Path, to: &Path, mode: MoveFileMode) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        },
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
    let flags = match mode {
        MoveFileMode::PublishNew => MOVEFILE_WRITE_THROUGH,
        MoveFileMode::ReplaceExisting => MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
    };
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }.map_err(|error| {
        let win32_code = (error.code().0 as u32 & 0xffff) as i32;
        std::io::Error::from_raw_os_error(win32_code)
    })
}

#[cfg(not(windows))]
pub(crate) fn move_file(from: &Path, to: &Path, _: MoveFileMode) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

#[cfg(windows)]
pub(crate) fn sync_parent(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn sync_parent(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}
