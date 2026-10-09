//! Account exports must never replace the account's live data, even through aliases.
use std::{
    io,
    path::{Path, PathBuf},
};

#[derive(Debug, thiserror::Error)]
pub enum AccountExportDestinationError {
    #[error("account export destination is inside protected account data")]
    Protected,
    #[error("account export destination changed")]
    Changed,
    #[error(transparent)]
    Io(#[from] io::Error),
}
/// Canonical absolute destination, with a parent identity captured before staging.
/// Callers cannot manufacture an admission token from a webview path.
pub struct AdmittedAccountExportDestination {
    path: PathBuf,
    parent_identity: FileIdentity,
}
impl AdmittedAccountExportDestination {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn revalidate(&self, data_dir: &Path) -> Result<(), AccountExportDestinationError> {
        let current = admit_account_export_destination(data_dir, &self.path)?;
        if current.path != self.path || current.parent_identity != self.parent_identity {
            return Err(AccountExportDestinationError::Changed);
        }
        Ok(())
    }
}
/// Resolve the existing parent, not a nonexistent output, and return that stable
/// absolute parent spelling. Relative paths and directory symlinks/junctions are
/// admitted against the actual directory ancestry. Existing file symlink targets
/// inside the data directory are refused too.
pub fn admit_account_export_destination(
    data_dir: &Path,
    requested: &Path,
) -> Result<AdmittedAccountExportDestination, AccountExportDestinationError> {
    let file_name = requested
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "export needs a file name"))?;
    let data = std::fs::canonicalize(data_dir)?;
    let protected_identity = file_identity(&data)?;
    let parent = requested
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = std::fs::canonicalize(parent)?;
    reject_protected(&parent, &protected_identity)?;
    let path = parent.join(file_name);
    match std::fs::symlink_metadata(&path) {
        Ok(_) => reject_protected(&std::fs::canonicalize(&path)?, &protected_identity)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(AdmittedAccountExportDestination {
        path,
        parent_identity: file_identity(&parent)?,
    })
}
fn reject_protected(
    path: &Path,
    protected: &FileIdentity,
) -> Result<(), AccountExportDestinationError> {
    // Filesystem identity comparisons cover Windows case, short names, volume
    // aliases and reparse paths without guessing Unicode case folding.
    for ancestor in path.ancestors() {
        if &file_identity(ancestor)? == protected {
            return Err(AccountExportDestinationError::Protected);
        }
    }
    Ok(())
}
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity(u64, [u8; 16]);
#[cfg(windows)]
fn file_identity(path: &Path) -> io::Result<FileIdentity> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FileIdInfo,
            GetFileInformationByHandleEx,
        },
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: file owns the live handle, and info is an aligned, correctly sized
    // FILE_ID_INFO buffer that remains alive throughout this synchronous call.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(|error| io::Error::from_raw_os_error((error.code().0 as u32 & 0xffff) as i32))?;
    Ok(FileIdentity(
        info.VolumeSerialNumber,
        info.FileId.Identifier,
    ))
}
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity(u64, u64);
#[cfg(unix)]
fn file_identity(path: &Path) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)?;
    Ok(FileIdentity(metadata.dev(), metadata.ino()))
}
#[cfg(not(any(windows, unix)))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileIdentity(PathBuf);
#[cfg(not(any(windows, unix)))]
fn file_identity(path: &Path) -> io::Result<FileIdentity> {
    Ok(FileIdentity(std::fs::canonicalize(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn data_directory_ancestry_is_protected_but_external_output_is_admitted() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("account");
        let external = root.path().join("external");
        std::fs::create_dir_all(data.join("vault")).unwrap();
        std::fs::create_dir(&external).unwrap();
        for target in [
            data.join("identity.current"),
            data.join("vault/root.vault"),
            data.join("hub.redb"),
        ] {
            std::fs::write(&target, b"protected-original").unwrap();
            assert!(matches!(
                admit_account_export_destination(&data, &target),
                Err(AccountExportDestinationError::Protected)
            ));
            assert_eq!(std::fs::read(&target).unwrap(), b"protected-original");
        }
        let output = external.join("../external/backup.hubabk");
        let admitted = admit_account_export_destination(&data, &output).unwrap();
        assert_eq!(
            admitted.path(),
            external.canonicalize().unwrap().join("backup.hubabk")
        );
        admitted.revalidate(&data).unwrap();
    }
    #[test]
    fn relative_parent_is_resolved_without_changing_process_directory() {
        let external = tempfile::tempdir_in(".").unwrap();
        let data = tempfile::tempdir().unwrap();
        let relative = external.path().join("backup.hubabk");
        let admitted = admit_account_export_destination(data.path(), &relative).unwrap();
        assert!(admitted.path().is_absolute());
    }
    #[cfg(windows)]
    #[test]
    fn windows_case_alias_cannot_target_account_data() {
        let data = tempfile::tempdir().unwrap();
        let alias = PathBuf::from(data.path().to_string_lossy().to_uppercase());
        assert!(matches!(
            admit_account_export_destination(data.path(), &alias.join("backup.hubabk")),
            Err(AccountExportDestinationError::Protected)
        ));
    }
    #[cfg(unix)]
    #[test]
    fn directory_and_file_symlinks_cannot_target_account_data() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("account");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("identity.current"), b"identity").unwrap();
        symlink(&data, root.path().join("alias")).unwrap();
        symlink(
            data.join("identity.current"),
            root.path().join("file-alias.hubabk"),
        )
        .unwrap();
        for target in [
            root.path().join("alias/backup.hubabk"),
            root.path().join("file-alias.hubabk"),
        ] {
            assert!(matches!(
                admit_account_export_destination(&data, &target),
                Err(AccountExportDestinationError::Protected)
            ));
        }
    }
}
