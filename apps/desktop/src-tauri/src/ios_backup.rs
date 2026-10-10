//! Backup protection is best effort; a failed attribute must never prevent store startup.

use std::{fs, io, path::Path};

pub(crate) fn prepare_data_dir(
    path: &Path,
    exclude: impl FnOnce(&Path) -> bool,
) -> io::Result<bool> {
    fs::create_dir_all(path)?;
    Ok(exclude(path))
}

#[cfg(target_os = "ios")]
pub(crate) fn exclude_from_backup(path: &Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    unsafe extern "C" {
        fn hub_ios_exclude_from_backup(path: *const std::ffi::c_char) -> bool;
    }
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // A strong Cargo-linked symbol, independent of generated main.mm/Swift registration.
    unsafe { hub_ios_exclude_from_backup(path.as_ptr()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protection_failure_keeps_the_directory_and_existing_store() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("store"), b"existing").unwrap();
        assert!(!prepare_data_dir(&path, |_| false).unwrap());
        assert_eq!(fs::read(path.join("store")).unwrap(), b"existing");
    }

    #[test]
    fn creates_the_directory_before_applying_protection() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        assert!(prepare_data_dir(&path, |directory| directory.is_dir()).unwrap());
    }

    #[test]
    fn real_directory_io_failure_is_still_reported() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file");
        fs::write(&path, b"not a directory").unwrap();
        assert!(prepare_data_dir(&path, |_| panic!("must not reach protection")).is_err());
    }
}
