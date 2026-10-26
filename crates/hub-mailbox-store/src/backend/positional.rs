//! Platform positional I/O without shared seek state or a reader mutex.

use std::{fs::File, io};

#[cfg(unix)]
pub(super) fn read_exact(file: &File, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
}

#[cfg(unix)]
pub(super) fn write_all(file: &File, offset: u64, bytes: &[u8]) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, offset)
}

#[cfg(windows)]
pub(super) fn read_exact(file: &File, mut offset: u64, mut bytes: &mut [u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !bytes.is_empty() {
        let read = match file.seek_read(bytes, offset) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        offset = advance(offset, read)?;
        bytes = bytes.get_mut(read..).ok_or_else(invalid_offset)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn write_all(file: &File, mut offset: u64, mut bytes: &[u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !bytes.is_empty() {
        let written = match file.seek_write(bytes, offset) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            Ok(written) => written,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        offset = advance(offset, written)?;
        bytes = bytes.get(written..).ok_or_else(invalid_offset)?;
    }
    Ok(())
}

#[cfg(windows)]
fn advance(offset: u64, amount: usize) -> io::Result<u64> {
    u64::try_from(amount)
        .ok()
        .and_then(|amount| offset.checked_add(amount))
        .ok_or_else(invalid_offset)
}

#[cfg(windows)]
fn invalid_offset() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid positional I/O offset")
}
