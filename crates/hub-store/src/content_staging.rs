//! Protected same-volume plaintext staging and no-overwrite publication.

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use hub_core::ids::ContentId;
use hub_crypto::VerifiedContent;

use crate::ContentStagingToken;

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

    /// Transfers opaque ownership of this hidden stage without attempting deletion.
    #[must_use]
    pub fn into_cleanup(self) -> ContentStagingCleanup {
        let Self {
            parent, path, file, ..
        } = self;
        drop(file);
        ContentStagingCleanup {
            staging_path: path,
            parent,
        }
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
        publish_no_replace(&self.path, destination)
            .map_err(|source| io_error("publish staging file", destination, source))?;
        sync_parent(&self.parent)
            .map_err(|source| io_error("sync destination parent", &self.parent, source))?;
        drop(self.file);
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

    /// Verifies a local export and fixes its exact same-parent destination before publication.
    pub fn verify_export_cancellable(
        mut self,
        destination: &Path,
        verified: &VerifiedContent,
        cancelled: &AtomicBool,
    ) -> Result<VerifiedContentStagingFile, ContentStagingFailure> {
        let result = (|| {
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
            Ok(destination_parent.join(
                destination
                    .file_name()
                    .expect("validated export destination has a file name"),
            ))
        })();
        match result {
            Ok(destination) => Ok(VerifiedContentStagingFile {
                staging: Some(self),
                destination,
            }),
            Err(error) => Err(ContentStagingFailure::new(error, self.into_cleanup())),
        }
    }
}

/// Fully verified plaintext staging with an exact no-replace publication destination.
pub struct VerifiedContentStagingFile {
    staging: Option<ContentStagingFile>,
    destination: PathBuf,
}

impl VerifiedContentStagingFile {
    /// Publishes an already verified export. The hard link is the final commit barrier.
    ///
    /// No file content is read here. Once the no-replace link succeeds, cancellation cannot turn
    /// publication back into a failure. Hidden-stage cleanup remains owned by the returned
    /// publication and never removes the destination.
    pub fn publish_export(mut self) -> Result<PublishedContent, ContentStagingFailure> {
        let staging = self
            .staging
            .as_ref()
            .expect("verified content staging owns its stage");
        if let Err(source) = publish_no_replace(&staging.path, &self.destination) {
            let error = io_error("publish staging file", &self.destination, source);
            return Err(ContentStagingFailure::new(error, self.into_cleanup()));
        }

        let ContentStagingFile {
            content_id,
            token,
            parent,
            path,
            file,
        } = self
            .staging
            .take()
            .expect("verified content staging owns its published stage");
        let cleanup = ContentStagingCleanup {
            staging_path: path,
            parent,
        };
        drop(file);
        let cleanup = cleanup.retry().err();
        Ok(PublishedContent {
            content_id,
            staging_token: token,
            file: None,
            cleanup,
        })
    }

    /// Transfers opaque ownership of the verified hidden stage without publishing it.
    #[must_use]
    pub fn into_cleanup(mut self) -> ContentStagingCleanup {
        self.staging
            .take()
            .expect("verified content staging owns its stage")
            .into_cleanup()
    }
}

impl Drop for VerifiedContentStagingFile {
    fn drop(&mut self) {
        if let Some(staging) = self.staging.take() {
            let _ = staging.into_cleanup().retry();
        }
    }
}

pub struct PublishedContent {
    pub(crate) content_id: ContentId,
    pub(crate) staging_token: ContentStagingToken,
    file: Option<File>,
    cleanup: Option<ContentStagingCleanup>,
}

/// Opaque ownership of hidden plaintext staging cleanup before or after publication.
///
/// This token never owns the published destination. Retrying it can only remove the opaque
/// same-parent staging name and synchronize that parent directory.
pub struct ContentStagingCleanup {
    staging_path: PathBuf,
    parent: PathBuf,
}

impl fmt::Debug for ContentStagingCleanup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ContentStagingCleanup([REDACTED])")
    }
}

impl ContentStagingCleanup {
    /// Retries hidden-stage cleanup while preserving ownership on failure.
    pub fn retry(self) -> Result<(), Self> {
        if remove_if_present(&self.staging_path).is_err() || sync_parent(&self.parent).is_err() {
            Err(self)
        } else {
            Ok(())
        }
    }
}

/// Export failure that preserves cleanup ownership for its hidden plaintext stage.
pub struct ContentStagingFailure {
    error: ContentStagingError,
    cleanup: ContentStagingCleanup,
}

impl fmt::Debug for ContentStagingFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContentStagingFailure")
            .field("error", &self.error)
            .field("cleanup", &"[REDACTED]")
            .finish()
    }
}

impl fmt::Display for ContentStagingFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, formatter)
    }
}

impl std::error::Error for ContentStagingFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl ContentStagingFailure {
    fn new(error: ContentStagingError, cleanup: ContentStagingCleanup) -> Self {
        Self { error, cleanup }
    }

    #[must_use]
    pub fn into_parts(self) -> (ContentStagingError, ContentStagingCleanup) {
        (self.error, self.cleanup)
    }
}

impl PublishedContent {
    /// Separates any pending hidden-stage cleanup from the published destination.
    ///
    /// The returned token never removes the destination. Callers supervising managed shutdown
    /// must retain it until [`ContentStagingCleanup::retry`] succeeds.
    #[must_use]
    pub fn into_cleanup(mut self) -> Option<ContentStagingCleanup> {
        drop(self.file.take());
        self.cleanup.take()
    }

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
            file: Some(file),
            cleanup: None,
        })
    }
}

impl Drop for PublishedContent {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(cleanup) = self.cleanup.take() {
            let _ = cleanup.retry();
        }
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

fn publish_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::hard_link(from, to)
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

#[cfg(windows)]
fn sync_parent(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
fn sync_parent(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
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
