//! The one byte-progress reader an outgoing attachment send reports through:
//! Space sends and direct-message sends count the same plaintext bytes.

use std::{
    io::{self, Read},
    sync::Arc,
};

/// Reports the plaintext bytes an outgoing attachment send has read so far,
/// as deltas: the content-free progress a status surface may show.
pub type AttachmentUploadProgress = Arc<dyn Fn(u64) + Send + Sync>;

/// Counts the plaintext bytes read through it into `progress`, when one is
/// set; without one it reads straight through.
pub(crate) struct UploadProgressReader<'a, R> {
    inner: R,
    progress: Option<&'a AttachmentUploadProgress>,
}

impl<'a, R: Read> UploadProgressReader<'a, R> {
    pub(crate) fn new(inner: R, progress: Option<&'a AttachmentUploadProgress>) -> Self {
        Self { inner, progress }
    }
}

impl<R: Read> Read for UploadProgressReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        if let Some(progress) = self.progress {
            progress(read as u64);
        }
        Ok(read)
    }
}
