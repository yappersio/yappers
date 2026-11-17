//! The file uploads running from this device, by plaintext bytes read: the
//! content-free progress a sync status may show. A send names its files'
//! total before staging and drops its entry when it ends, however it ends.
use hub_app::AttachmentUploadProgress;
use hub_core::sync::LockExt;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Default)]
struct Upload {
    total_bytes: u64,
    read_bytes: u64,
}

/// The uploads running now.
#[derive(Default)]
pub(super) struct SyncUploads {
    next_id: AtomicU64,
    active: Mutex<BTreeMap<u64, Upload>>,
}

/// One upload's entry, removed when the send ends.
pub(super) struct SyncUploadGuard {
    uploads: Arc<SyncUploads>,
    id: u64,
}

impl SyncUploads {
    /// Counts one upload of `total_bytes` until the guard drops.
    pub(super) fn begin(self: &Arc<Self>, total_bytes: u64) -> SyncUploadGuard {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.active.lock_unpoisoned().insert(
            id,
            Upload {
                total_bytes,
                read_bytes: 0,
            },
        );
        SyncUploadGuard {
            uploads: Arc::clone(self),
            id,
        }
    }

    /// Running uploads, their bytes read and their total bytes.
    pub(super) fn progress(&self) -> (u32, u64, u64) {
        let active = self.active.lock_unpoisoned();
        let uploads = u32::try_from(active.len()).unwrap_or(u32::MAX);
        let read = active.values().map(|upload| upload.read_bytes).sum();
        let total = active.values().map(|upload| upload.total_bytes).sum();
        (uploads, read, total)
    }
}

impl SyncUploadGuard {
    /// Receives plaintext bytes read, as deltas.
    pub(super) fn reporter(&self) -> AttachmentUploadProgress {
        let uploads = Arc::clone(&self.uploads);
        let id = self.id;
        Arc::new(move |delta| {
            if let Some(upload) = uploads.active.lock_unpoisoned().get_mut(&id) {
                upload.read_bytes = upload
                    .read_bytes
                    .saturating_add(delta)
                    .min(upload.total_bytes);
            }
        })
    }
}

impl Drop for SyncUploadGuard {
    fn drop(&mut self) {
        self.uploads.active.lock_unpoisoned().remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_counts_its_bytes_until_it_ends() {
        let uploads = Arc::new(SyncUploads::default());
        assert_eq!(uploads.progress(), (0, 0, 0));
        let first = uploads.begin(1_000);
        let report = first.reporter();
        report(250);
        report(250);
        assert_eq!(uploads.progress(), (1, 500, 1_000));
        let second = uploads.begin(2_000);
        assert_eq!(uploads.progress(), (2, 500, 3_000));
        drop(second);
        assert_eq!(uploads.progress(), (1, 500, 1_000));
        drop(first);
        assert_eq!(uploads.progress(), (0, 0, 0));
    }

    #[test]
    fn a_report_past_the_file_bytes_never_exceeds_its_total() {
        let uploads = Arc::new(SyncUploads::default());
        let guard = uploads.begin(100);
        let report = guard.reporter();
        report(90);
        report(90);
        assert_eq!(uploads.progress(), (1, 100, 100));
    }
}
