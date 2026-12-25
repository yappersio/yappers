//! Test 0.0.1 #10: the attachment downloads running in this process, so the
//! app can show each one's progress. A fetch names its file here while it
//! transfers; the bytes it holds so far are read from the blob store
//! ([`hub_net::FilesystemBlobStore::space_blob_local_bytes`]).
//!
//! Test 0.0.1 #213: the last [`RECENT_TRANSFERS`] Space file transfers, each
//! with its rate, ranges, holders and transport, for the network diagnostic.

use std::collections::{BTreeMap, VecDeque};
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

impl From<ContentId> for AttachmentDownloadFile {
    fn from(content_id: ContentId) -> Self {
        Self::DirectMessage(content_id)
    }
}

impl From<RoomOperationId> for AttachmentDownloadFile {
    fn from(origin_operation_id: RoomOperationId) -> Self {
        Self::Space(origin_operation_id)
    }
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

/// How many finished Space file transfers the diagnostic keeps.
pub(crate) const RECENT_TRANSFERS: usize = 16;

/// The transport a transfer's blob connections ran on when it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentTransferTransport {
    Direct,
    Relay,
    /// Some holders direct, some relayed.
    Mixed,
    Unknown,
}

/// One Space file transfer (#213): the ciphertext bytes it brought in, how long it took, how
/// many ranges and holders served it, and the transport and round trip its holders' blob
/// connections had. No id, address or name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttachmentTransferStats {
    pub bytes: u64,
    pub elapsed_ms: u64,
    pub ranges: u32,
    pub holders: u16,
    pub transport: AttachmentTransferTransport,
    /// The least round trip among the holders' blob connections, when known.
    pub rtt_ms: Option<u32>,
    /// How long one span (one GET) took on average, its permit included.
    pub mean_range_ms: u32,
    /// Span attempts that ended without delivering and were planned again.
    pub retries: u32,
    /// Span attempts that stopped making progress.
    pub stalls: u32,
    /// Whether it ended with the whole file.
    pub complete: bool,
}

impl AttachmentTransferStats {
    #[must_use]
    pub fn bytes_per_second(&self) -> u64 {
        self.bytes
            .saturating_mul(1_000)
            .checked_div(self.elapsed_ms.max(1))
            .unwrap_or(0)
    }
}

#[derive(Default)]
pub(crate) struct AttachmentDownloads(Mutex<Running>, Mutex<VecDeque<AttachmentTransferStats>>);

impl AttachmentDownloads {
    /// Keeps `transfer` among the latest, dropping the oldest beyond [`RECENT_TRANSFERS`].
    pub(crate) fn record_transfer(&self, transfer: AttachmentTransferStats) {
        let mut recent = self.1.lock().unwrap_or_else(PoisonError::into_inner);
        if recent.len() == RECENT_TRANSFERS {
            recent.pop_front();
        }
        recent.push_back(transfer);
    }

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

    /// The latest Space file transfers, oldest first (#213).
    #[must_use]
    pub fn recent_attachment_transfers(&self) -> Vec<AttachmentTransferStats> {
        self.attachment_downloads
            .1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .copied()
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
    fn the_latest_transfers_are_kept_with_their_rate() {
        let downloads = AttachmentDownloads::default();
        for bytes in 0..(RECENT_TRANSFERS as u64 + 2) {
            downloads.record_transfer(AttachmentTransferStats {
                bytes,
                elapsed_ms: 0,
                ranges: 1,
                holders: 1,
                transport: AttachmentTransferTransport::Direct,
                rtt_ms: None,
                mean_range_ms: 0,
                retries: 0,
                stalls: 0,
                complete: true,
            });
        }
        let recent = downloads.1.lock().unwrap();
        assert_eq!(recent.len(), RECENT_TRANSFERS);
        assert_eq!(recent.front().unwrap().bytes, 2, "the oldest went");
        let transfer = AttachmentTransferStats {
            bytes: 52_428_800,
            elapsed_ms: 8_000,
            ..*recent.back().unwrap()
        };
        assert_eq!(transfer.bytes_per_second(), 6_553_600);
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
