//! Protected reads of a local file the user picked as content to share.

use std::{
    fs::{self, File, OpenOptions},
    path::Path,
};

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

fn io_error(operation: &'static str, _path: &Path, source: std::io::Error) -> ContentStagingError {
    ContentStagingError::Io { operation, source }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentStagingError {
    #[error("content staging path is not a regular file")]
    NotRegularFile,
    #[error("content staging I/O failed during {operation}: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: std::io::Error,
    },
}
