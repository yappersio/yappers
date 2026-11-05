//! Test 0.0.1 #10: the attachment downloads running in this process, so the
//! app can show each one's progress. A fetch names its file here while it
//! transfers; the bytes it holds so far are read from the blob store
//! ([`hub_net::FilesystemBlobStore::space_blob_local_bytes`]).

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use hub_core::ids::{CiphertextBlobHash, ContentId, RoomOperationId};

use crate::HubApp;

/// Which file a running download fetches, by the id its card knows it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AttachmentDownloadFile {
    DirectMessage(ContentId),
    /// A Space channel file, by its origin operation id.
    Space(RoomOperationId),
}

/// One download running now and the ciphertext it fetches.
#[derive(Clone, Copy, Debug)]
pub struct RunningAttachmentDownload {
    pub file: AttachmentDownloadFile,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
}

/// Each running download with how many fetches of it run at once.
type Running = BTreeMap<AttachmentDownloadFile, (RunningAttachmentDownload, usize)>;

#[derive(Default)]
pub(crate) struct AttachmentDownloads(Mutex<Running>);

impl AttachmentDownloads {
    /// Names `download` as running until the returned guard drops.
    pub(crate) fn track(
        &self,
        download: RunningAttachmentDownload,
    ) -> TrackedAttachmentDownload<'_> {
        self.lock()
            .entry(download.file)
            .and_modify(|(_, fetches)| *fetches += 1)
            .or_insert((download, 1));
        TrackedAttachmentDownload {
            downloads: self,
            file: download.file,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps one fetch's file among the running downloads while it lives.
pub(crate) struct TrackedAttachmentDownload<'a> {
    downloads: &'a AttachmentDownloads,
    file: AttachmentDownloadFile,
}

impl Drop for TrackedAttachmentDownload<'_> {
    fn drop(&mut self) {
        let mut running = self.downloads.lock();
        if let Some((_, fetches)) = running.get_mut(&self.file) {
            *fetches -= 1;
            if *fetches == 0 {
                running.remove(&self.file);
            }
        }
    }
}

impl HubApp {
    /// The attachment downloads running now, oldest file id first.
    #[must_use]
    pub fn running_attachment_downloads(&self) -> Vec<RunningAttachmentDownload> {
        self.attachment_downloads
            .lock()
            .values()
            .map(|(download, _)| *download)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(byte: u8) -> RunningAttachmentDownload {
        RunningAttachmentDownload {
            file: AttachmentDownloadFile::DirectMessage(ContentId::from_bytes([byte; 32])),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([byte; 32]),
            ciphertext_bytes: 1_024,
        }
    }

    #[test]
    fn a_file_stays_running_until_its_last_fetch_ends() {
        let downloads = AttachmentDownloads::default();
        let first = downloads.track(download(1));
        let second = downloads.track(download(1));
        let other = downloads.track(download(2));
        assert_eq!(downloads.lock().len(), 2);
        drop(first);
        assert_eq!(downloads.lock().len(), 2);
        drop(second);
        assert_eq!(downloads.lock().len(), 1);
        drop(other);
        assert!(downloads.lock().is_empty());
    }
}
