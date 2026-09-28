//! Protected same-volume plaintext staging and no-overwrite publication.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use hub_core::ids::ContentId;
use hub_crypto::VerifiedContent;

use crate::{ContentStagingToken, durable_fs::sync_parent};

const STAGING_PREFIX: &str = ".hub-stage-";
const STAGING_SUFFIX: &str = ".part";

pub struct ContentSourceFile {
    byte_len: u64,
    file: File,
}

impl ContentSourceFile {
    pub fn open(path: &Path) -> Result<Self, ContentStagingError> {
        let file = protected_read_options()
            .open(path)
            .map_err(|source| io_error("open content source", path, source))?;
        let byte_len = ensure_regular_file(&file, path)?.len();
        Ok(Self { byte_len, file })
    }

    #[must_use]
    pub const fn byte_len(&self) -> u64 {
        self.byte_len
    }

    pub fn reader(&mut self) -> &mut File {
        &mut self.file
    }
}

pub struct ContentStagingFile {
    content_id: ContentId,
    token: ContentStagingToken,
    parent: PathBuf,
    path: PathBuf,
    file: File,
}

impl ContentStagingFile {
    pub fn create(
        destination_parent: &Path,
        content_id: ContentId,
        token: ContentStagingToken,
    ) -> Result<Self, ContentStagingError> {
        let parent = fs::canonicalize(destination_parent).map_err(|source| {
            io_error("canonicalize staging parent", destination_parent, source)
        })?;
        let path = parent.join(staging_name(token));
        let file = protected_options(true)
            .open(&path)
            .map_err(|source| io_error("create staging file", &path, source))?;
        ensure_regular_file(&file, &path)?;
        Ok(Self {
            content_id,
            token,
            parent,
            path,
            file,
        })
    }

    pub fn resume(
        destination_parent: &Path,
        content_id: ContentId,
        token: ContentStagingToken,
        expected_bytes: u64,
    ) -> Result<Self, ContentStagingError> {
        let parent = fs::canonicalize(destination_parent).map_err(|source| {
            io_error("canonicalize staging parent", destination_parent, source)
        })?;
        let path = parent.join(staging_name(token));
        let mut file = protected_options(false)
            .open(&path)
            .map_err(|source| io_error("open staging file", &path, source))?;
        let actual = ensure_regular_file(&file, &path)?.len();
        if actual != expected_bytes {
            return Err(ContentStagingError::LengthMismatch {
                expected: expected_bytes,
                actual,
            });
        }
        file.seek(SeekFrom::End(0))
            .map_err(|source| io_error("seek staging file", &path, source))?;
        Ok(Self {
            content_id,
            token,
            parent,
            path,
            file,
        })
    }

    #[must_use]
    pub const fn token(&self) -> ContentStagingToken {
        self.token
    }

    pub fn writer(&mut self) -> &mut File {
        &mut self.file
    }

    pub fn discard(self) -> Result<(), ContentStagingError> {
        let Self { path, file, .. } = self;
        drop(file);
        remove_if_present(&path)
    }

    pub fn discard_token(
        destination_parent: &Path,
        token: ContentStagingToken,
    ) -> Result<(), ContentStagingError> {
        let parent = fs::canonicalize(destination_parent).map_err(|source| {
            io_error("canonicalize staging parent", destination_parent, source)
        })?;
        remove_if_present(&parent.join(staging_name(token)))
    }

    pub fn publish(
        self,
        destination: &Path,
        verified: &VerifiedContent,
    ) -> Result<PublishedContent, ContentStagingError> {
        self.publish_cancellable(destination, verified, &AtomicBool::new(false))
    }

    pub fn publish_cancellable(
        mut self,
        destination: &Path,
        verified: &VerifiedContent,
        cancelled: &AtomicBool,
    ) -> Result<PublishedContent, ContentStagingError> {
        require_not_cancelled(cancelled)?;
        if verified.content_id() != self.content_id {
            return Err(ContentStagingError::VerificationMismatch);
        }
        let destination_parent = destination
            .parent()
            .ok_or(ContentStagingError::InvalidDestination)?;
        let destination_parent = fs::canonicalize(destination_parent).map_err(|source| {
            io_error(
                "canonicalize destination parent",
                destination_parent,
                source,
            )
        })?;
        if destination_parent != self.parent || destination.file_name().is_none() {
            return Err(ContentStagingError::DifferentVolumeOrParent);
        }
        verify_staged(&mut self.file, &self.path, verified, cancelled)?;
        require_not_cancelled(cancelled)?;
        let file = self.file;
        match fs::hard_link(&self.path, destination) {
            Ok(()) => drop(file),
            Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err(io_error("publish staging file", destination, source));
            }
            // exFAT and FAT32 -- USB sticks and external disks a folder picker
            // reaches -- have no hard links. Close the exclusive handle (which
            // blocks a rename on Windows), then move the staged file into place
            // without replacing anything.
            Err(_) => {
                drop(file);
                rename_no_replace(&self.path, destination)
                    .map_err(|source| io_error("publish staging file", destination, source))?;
            }
        }
        sync_parent(&self.parent)
            .map_err(|source| io_error("sync destination parent", &self.parent, source))?;
        remove_if_present(&self.path)?;
        sync_parent(&self.parent)
            .map_err(|source| io_error("sync destination parent", &self.parent, source))?;
        PublishedContent::recover_cancellable(
            destination,
            self.content_id,
            self.token,
            verified,
            cancelled,
        )
    }
}

pub struct PublishedContent {
    pub(crate) content_id: ContentId,
    pub(crate) staging_token: ContentStagingToken,
    _file: File,
}

impl PublishedContent {
    pub fn recover(
        destination: &Path,
        content_id: ContentId,
        staging_token: ContentStagingToken,
        verified: &VerifiedContent,
    ) -> Result<Self, ContentStagingError> {
        Self::recover_cancellable(
            destination,
            content_id,
            staging_token,
            verified,
            &AtomicBool::new(false),
        )
    }

    pub fn recover_cancellable(
        destination: &Path,
        content_id: ContentId,
        staging_token: ContentStagingToken,
        verified: &VerifiedContent,
        cancelled: &AtomicBool,
    ) -> Result<Self, ContentStagingError> {
        require_not_cancelled(cancelled)?;
        if verified.content_id() != content_id {
            return Err(ContentStagingError::VerificationMismatch);
        }
        let mut file = protected_read_options()
            .open(destination)
            .map_err(|source| io_error("open published content", destination, source))?;
        verify_file(&mut file, destination, verified, false, cancelled)?;
        Ok(Self {
            content_id,
            staging_token,
            _file: file,
        })
    }
}

fn verify_staged(
    file: &mut File,
    path: &Path,
    verified: &VerifiedContent,
    cancelled: &AtomicBool,
) -> Result<(), ContentStagingError> {
    verify_file(file, path, verified, true, cancelled)
}

fn verify_file(
    file: &mut File,
    path: &Path,
    verified: &VerifiedContent,
    sync: bool,
    cancelled: &AtomicBool,
) -> Result<(), ContentStagingError> {
    require_not_cancelled(cancelled)?;
    if sync {
        file.sync_all()
            .map_err(|source| io_error("sync staging file", path, source))?;
    }
    let actual = ensure_regular_file(file, path)?.len();
    if actual != verified.plaintext_bytes() {
        return Err(ContentStagingError::LengthMismatch {
            expected: verified.plaintext_bytes(),
            actual,
        });
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|source| io_error("rewind staging file", path, source))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        require_not_cancelled(cancelled)?;
        let read = file
            .read(&mut buffer)
            .map_err(|source| io_error("verify staging file", path, source))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    require_not_cancelled(cancelled)?;
    if hasher.finalize().as_bytes() != verified.plaintext_blake3() {
        return Err(ContentStagingError::HashMismatch);
    }
    Ok(())
}

fn require_not_cancelled(cancelled: &AtomicBool) -> Result<(), ContentStagingError> {
    if cancelled.load(Ordering::Acquire) {
        Err(ContentStagingError::Cancelled)
    } else {
        Ok(())
    }
}

fn staging_name(token: ContentStagingToken) -> String {
    let mut name = String::with_capacity(STAGING_PREFIX.len() + 32 + STAGING_SUFFIX.len());
    name.push_str(STAGING_PREFIX);
    for byte in token.as_bytes() {
        use std::fmt::Write as _;
        write!(&mut name, "{byte:02x}").expect("writing to String cannot fail");
    }
    name.push_str(STAGING_SUFFIX);
    name
}

fn protected_options(create_new: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(create_new);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        options.share_mode(0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options
}

fn protected_read_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        options.share_mode(0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options
}

/// Moves `from` to `to` in one directory, failing if `to` exists: tempfile's
/// no-clobber persist (MoveFileExW without REPLACE_EXISTING on Windows,
/// renamex_np or renameat2 NOREPLACE elsewhere). On failure the staged file
/// stays for the caller's own cleanup.
fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    tempfile::TempPath::from_path(from)
        .persist_noclobber(to)
        .map_err(|error| {
            let _ = error.path.keep();
            error.error
        })
}

fn ensure_regular_file(file: &File, path: &Path) -> Result<fs::Metadata, ContentStagingError> {
    let metadata = file
        .metadata()
        .map_err(|source| io_error("inspect content file", path, source))?;
    if !metadata.is_file() || is_reparse_point(&metadata) {
        return Err(ContentStagingError::NotRegularFile);
    }
    Ok(metadata)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

#[cfg(not(windows))]
const fn is_reparse_point(_: &fs::Metadata) -> bool {
    false
}

fn remove_if_present(path: &Path) -> Result<(), ContentStagingError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error("remove staging file", path, source)),
    }
}

fn io_error(operation: &'static str, _path: &Path, source: std::io::Error) -> ContentStagingError {
    ContentStagingError::Io { operation, source }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentStagingError {
    #[error("content staging operation was cancelled")]
    Cancelled,
    #[error("content staging destination is invalid")]
    InvalidDestination,
    #[error("content staging and destination must share the exact parent directory")]
    DifferentVolumeOrParent,
    #[error("content staging verification token does not match content id")]
    VerificationMismatch,
    #[error("content staging path is not a regular file")]
    NotRegularFile,
    #[error("content staging length mismatch: expected {expected}, found {actual}")]
    LengthMismatch { expected: u64, actual: u64 },
    #[error("content staging plaintext hash does not match verified content")]
    HashMismatch,
    #[error("content staging I/O failed during {operation}: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: std::io::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The exFAT/FAT32 publish path: the staged file moves to a new name,
    /// and a destination that exists is never replaced.
    #[test]
    fn rename_no_replace_moves_but_never_overwrites() {
        let directory = tempfile::tempdir().unwrap();
        let staged = directory.path().join(".staged");
        let destination = directory.path().join("file.txt");
        fs::write(&staged, b"new").unwrap();

        rename_no_replace(&staged, &destination).unwrap();
        assert!(!staged.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"new");

        fs::write(&staged, b"other").unwrap();
        let refused = rename_no_replace(&staged, &destination).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&destination).unwrap(), b"new");
        assert!(staged.exists(), "a refused move keeps the staged file");
    }
}
