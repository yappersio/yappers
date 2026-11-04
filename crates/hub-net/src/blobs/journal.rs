//! Current pre-v1 local pin-journal format. Unlike Iroh 0.103's tag-list RPC (a Vec
//! response), these range reads have a server-side row limit. Intents commit before tag writes.
use super::*;
use redb::{ReadableDatabase, ReadableTable, TableDefinition};
use std::{
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

const META: TableDefinition<&str, u64> = TableDefinition::new("meta");
const PINS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("pins");
const DIRTY: TableDefinition<&[u8], &[u8]> = TableDefinition::new("dirty");
const BLOBS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("dirty_blobs");
const HASHES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("hash_pins");
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(super) struct PinJournal {
    database: Mutex<Option<Arc<redb::Database>>>,
    pub(super) was_clean: bool,
}
impl std::fmt::Debug for PinJournal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinJournal")
            .field("was_clean", &self.was_clean)
            .finish_non_exhaustive()
    }
}
impl PinJournal {
    pub(super) async fn load(root: PathBuf) -> std::result::Result<Arc<Self>, BlobStoreError> {
        tokio::task::spawn_blocking(move || -> Result<Arc<Self>> {
            let path = root.join("pin-journal-v1.redb");
            // A missing journal cannot certify an existing blob store. Open it as an
            // unclean session so the background audit rebuilds its derived pin state.
            let existing_blobs = root.join("blobs.db").exists();
            let database = Arc::new(redb::Database::create(path)?);
            let write = database.begin_write()?;
            let was_clean;
            {
                let mut meta = write.open_table(META)?;
                let version = meta.get("version")?.map(|v| v.value());
                if version.is_some_and(|v| v != 1) {
                    return Err(std::io::Error::other("unsupported pin journal version").into());
                }
                was_clean = if version.is_none() {
                    !existing_blobs
                } else {
                    meta.get("clean")?.is_some_and(|v| v.value() == 1)
                };
                meta.insert("version", 1)?;
                meta.insert("clean", 0)?;
            }
            write.open_table(PINS)?;
            write.open_table(DIRTY)?;
            write.open_table(HASHES)?;
            write.open_table(BLOBS)?;
            write.commit()?;
            Ok(Arc::new(Self {
                database: Mutex::new(Some(database)),
                was_clean,
            }))
        })
        .await
        .map_err(|e| BlobStoreError::upstream("open pin journal task", e))?
        .map_err(|e| BlobStoreError::upstream("open pin journal", e))
    }
    async fn work<T: Send + 'static>(
        &self,
        operation: &'static str,
        f: impl FnOnce(&redb::Database) -> Result<T> + Send + 'static,
    ) -> std::result::Result<T, BlobStoreError> {
        let database = self
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .cloned()
            .ok_or_else(|| BlobStoreError::upstream(operation, "pin journal is closed"))?;
        tokio::task::spawn_blocking(move || f(&database))
            .await
            .map_err(|e| BlobStoreError::upstream(operation, e))?
            .map_err(|e| BlobStoreError::upstream(operation, e))
    }
    pub(super) async fn intent(&self, pin: ContentPin) -> std::result::Result<(), BlobStoreError> {
        self.work("record pin intent", move |db| {
            let write = db.begin_write()?;
            write
                .open_table(BLOBS)?
                .insert(pin.hash.as_bytes().as_slice(), [].as_slice())?;
            write.open_table(DIRTY)?.insert(
                pin.content_id.as_bytes().as_slice(),
                pin.hash.as_bytes().as_slice(),
            )?;
            write.commit()?;
            Ok(())
        })
        .await
    }
    pub(super) async fn installed(
        &self,
        content: ContentId,
        hash: Option<CiphertextBlobHash>,
    ) -> std::result::Result<(), BlobStoreError> {
        self.work("record pin result", move |db| {
            let write = db.begin_write()?;
            {
                let mut pins = write.open_table(PINS)?;
                let mut hashes = write.open_table(HASHES)?;
                let current = pins
                    .get(content.as_bytes().as_slice())?
                    .map(|v| v.value().to_vec());
                if current.as_deref() == hash.as_ref().map(|hash| hash.as_bytes().as_slice()) {
                    return Ok(());
                }
                let old = pins
                    .remove(content.as_bytes().as_slice())?
                    .map(|v| v.value().to_vec());
                if let Some(old) = old {
                    let key = [old.as_slice(), content.as_bytes()].concat();
                    hashes.remove(key.as_slice())?;
                }
                if let Some(hash) = hash {
                    pins.insert(content.as_bytes().as_slice(), hash.as_bytes().as_slice())?;
                    hashes.insert(
                        [hash.as_bytes().as_slice(), content.as_bytes()]
                            .concat()
                            .as_slice(),
                        [].as_slice(),
                    )?;
                }
            }
            write.commit()?;
            Ok(())
        })
        .await
    }
    pub(super) async fn acknowledge(
        &self,
        content: ContentId,
    ) -> std::result::Result<(), BlobStoreError> {
        self.work("acknowledge pin intent", move |db| {
            let write = db.begin_write()?;
            let live_hash = write
                .open_table(PINS)?
                .get(content.as_bytes().as_slice())?
                .map(|v| v.value().to_vec());
            if let Some(hash) = live_hash {
                write.open_table(BLOBS)?.remove(hash.as_slice())?;
            }
            write
                .open_table(DIRTY)?
                .remove(content.as_bytes().as_slice())?;
            write.commit()?;
            Ok(())
        })
        .await
    }
    pub(super) async fn page(
        &self,
        dirty: bool,
        after: Option<ContentId>,
        limit: usize,
    ) -> std::result::Result<(Vec<ContentPin>, Option<ContentId>), BlobStoreError> {
        self.work("page pin journal", move |db| {
            let read = db.begin_read()?;
            let table = read.open_table(if dirty { DIRTY } else { PINS })?;
            let mut start = after.map_or(Vec::new(), |id| id.as_bytes().to_vec());
            if after.is_some() {
                start.push(0);
            }
            let limit = limit.clamp(1, 64);
            let mut page = table
                .range(start.as_slice()..)?
                .take(limit + 1)
                .map(|row| -> Result<ContentPin> {
                    let (key, value) = row?;
                    Ok(ContentPin {
                        content_id: ContentId::from_bytes(key.value().try_into()?),
                        hash: CiphertextBlobHash::from_bytes(value.value().try_into()?),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let more = page.len() > limit;
            page.truncate(limit);
            let next = more.then(|| page.last().unwrap().content_id);
            Ok((page, next))
        })
        .await
    }
    pub(super) async fn close_clean(&self) -> std::result::Result<(), BlobStoreError> {
        let database = self
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(database) = database else {
            return Ok(());
        };
        // Cancellation cannot stop spawn_blocking DB work. Close admission first, then wait
        // for its bounded outstanding operations before releasing the file lock.
        while Arc::strong_count(&database) > 1 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::task::spawn_blocking(move || -> Result<()> {
            let write = database.begin_write()?;
            write.open_table(META)?.insert("clean", 1)?;
            write.commit()?;
            Ok(())
        })
        .await
        .map_err(|e| BlobStoreError::upstream("close pin journal task", e))?
        .map_err(|e| BlobStoreError::upstream("close pin journal", e))
    }
}

/// The application records its own cross-store intent before the blob store changes a tag.
/// Implementations must persist it, and must not retain the blob-store pin lock.
pub trait ContentPinMutationObserver: std::fmt::Debug + Send + Sync {
    fn will_change(&self, pin: ContentPin) -> std::result::Result<(), String>;
    fn will_change_scoped(&self, _pin: ScopedAttachmentPin) -> std::result::Result<(), String> {
        Ok(())
    }
    fn scoped_changed(
        &self,
        _pin: ScopedAttachmentPin,
        _size: Option<u64>,
    ) -> std::result::Result<(), String> {
        Ok(())
    }
}

pub struct CheckedCiphertext {
    pub(super) hash: CiphertextBlobHash,
    pub(super) status: CiphertextBlobStatus,
    _lease: CiphertextBlobLease,
}
impl CheckedCiphertext {
    pub fn status(&self) -> CiphertextBlobStatus {
        self.status
    }
}
impl FilesystemBlobStore {
    pub fn was_clean_start(&self) -> bool {
        self.pin_journal.was_clean
    }
    pub fn observe_content_pin_mutations(&self, observer: Arc<dyn ContentPinMutationObserver>) {
        let _ = self.pin_observer.set(observer);
    }
    pub(super) async fn before_pin_change(
        &self,
        pin: ContentPin,
    ) -> std::result::Result<(), BlobStoreError> {
        if let Some(observer) = self.pin_observer.get() {
            observer
                .will_change(pin)
                .map_err(|e| BlobStoreError::upstream("record application pin intent", e))?;
        }
        self.pin_journal.intent(pin).await
    }
    pub async fn content_pin(
        &self,
        content: ContentId,
    ) -> std::result::Result<Option<ContentPin>, BlobStoreError> {
        let current = self
            .inner
            .tags()
            .get(content_pin_name(content))
            .await
            .map_err(|e| BlobStoreError::upstream("read content pin", e))?;
        current
            .map(|tag| {
                if tag.format != BlobFormat::Raw {
                    return Err(BlobStoreError::UnexpectedBlobFormat);
                }
                Ok(ContentPin {
                    content_id: content,
                    hash: CiphertextBlobHash::from_bytes(*tag.hash.as_bytes()),
                })
            })
            .transpose()
    }
    pub async fn content_pin_page(
        &self,
        after: Option<ContentId>,
    ) -> std::result::Result<(Vec<ContentPin>, Option<ContentId>), BlobStoreError> {
        self.pin_journal.page(false, after, 64).await
    }
    pub async fn dirty_content_pin_page(
        &self,
        after: Option<ContentId>,
    ) -> std::result::Result<(Vec<ContentPin>, Option<ContentId>), BlobStoreError> {
        self.pin_journal.page(true, after, 64).await
    }
    pub async fn checked_ciphertext(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<CheckedCiphertext, BlobStoreError> {
        let lease = self.acquire_ciphertext_lease(hash).await?;
        let status = self.ciphertext_status(hash).await?;
        Ok(CheckedCiphertext {
            hash,
            status,
            _lease: lease,
        })
    }
    pub async fn confirm_checked_content_pin<E: std::fmt::Display>(
        &self,
        pin: ContentPin,
        exact_bytes: u64,
        checked: &CheckedCiphertext,
        confirm: impl FnOnce() -> std::result::Result<bool, E>,
    ) -> std::result::Result<bool, BlobStoreError> {
        let _pins = self.pin_writes.lock().await;
        if checked.hash != pin.hash
            || checked.status != (CiphertextBlobStatus::Complete { size: exact_bytes })
            || self.content_pin(pin.content_id).await? != Some(pin)
        {
            return Err(BlobStoreError::ContentPinChanged(pin.content_id));
        }
        let confirmed =
            confirm().map_err(|e| BlobStoreError::upstream("confirm durable content pin", e))?;
        if confirmed {
            self.pin_journal
                .installed(pin.content_id, Some(pin.hash))
                .await?;
            self.pin_journal.acknowledge(pin.content_id).await?;
        }
        Ok(confirmed)
    }
    pub async fn confirm_absent_content_pin<E: std::fmt::Display>(
        &self,
        content: ContentId,
        confirm: impl FnOnce() -> std::result::Result<bool, E>,
    ) -> std::result::Result<bool, BlobStoreError> {
        let _operation = self.operations.read().await;
        let _pins = self.pin_writes.lock().await;
        if self.content_pin(content).await?.is_some() {
            return Err(BlobStoreError::ContentPinChanged(content));
        }
        let confirmed =
            confirm().map_err(|e| BlobStoreError::upstream("confirm absent durable pin", e))?;
        if confirmed {
            self.pin_journal.installed(content, None).await?;
            self.pin_journal.acknowledge(content).await?;
        }
        Ok(confirmed)
    }

    /// Finishes an interrupted journal acknowledgement without probing the bytes again.
    /// The application rechecks its still-current verification certificate under this lock.
    pub async fn acknowledge_verified_pin<E: std::fmt::Display>(
        &self,
        pin: ContentPin,
        confirm: impl FnOnce() -> std::result::Result<bool, E>,
    ) -> std::result::Result<bool, BlobStoreError> {
        let _pins = self.pin_writes.lock().await;
        if self.content_pin(pin.content_id).await? != Some(pin) {
            return Ok(false);
        }
        if !confirm().map_err(|e| BlobStoreError::upstream("recheck verified pin", e))? {
            return Ok(false);
        }
        self.pin_journal
            .installed(pin.content_id, Some(pin.hash))
            .await?;
        self.pin_journal.acknowledge(pin.content_id).await?;
        Ok(true)
    }
}

/// One bounded server stream, retained between background turns. The upstream blob-list RPC
/// has no range argument; restarting an interrupted orphan scan replays metadata only, and
/// the durable physical registry makes already admitted hashes idempotent.
pub struct CiphertextInventory {
    done: bool,
    stream: std::pin::Pin<
        Box<
            dyn n0_future::Stream<Item = std::result::Result<CiphertextBlobHash, BlobStoreError>>
                + Send,
        >,
    >,
    #[cfg(any(test, feature = "test-support"))]
    metrics: Arc<ReconciliationMetrics>,
}
impl CiphertextInventory {
    pub async fn page(&mut self) -> std::result::Result<Vec<CiphertextBlobHash>, BlobStoreError> {
        if self.done {
            return Ok(Vec::new());
        }
        let mut page = Vec::new();
        while page.len() < 64 {
            let Some(hash) = self.stream.next().await else {
                self.done = true;
                break;
            };
            page.push(hash?);
        }
        #[cfg(any(test, feature = "test-support"))]
        self.metrics
            .inventory_rows
            .fetch_add(page.len(), std::sync::atomic::Ordering::Relaxed);
        Ok(page)
    }
}
impl FilesystemBlobStore {
    pub async fn ciphertext_inventory(
        &self,
    ) -> std::result::Result<CiphertextInventory, BlobStoreError> {
        let stream = self
            .inner
            .blobs()
            .list()
            .stream()
            .await
            .map_err(|e| BlobStoreError::upstream("open ciphertext inventory", e))?;
        #[cfg(any(test, feature = "test-support"))]
        self.reconciliation_metrics
            .inventory_streams
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(CiphertextInventory {
            done: false,
            stream: Box::pin(stream.map(|item| {
                item.map(|hash| CiphertextBlobHash::from_bytes(*hash.as_bytes()))
                    .map_err(|e| BlobStoreError::upstream("read ciphertext inventory", e))
            })),
            #[cfg(any(test, feature = "test-support"))]
            metrics: Arc::clone(&self.reconciliation_metrics),
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Default, Debug)]
pub(super) struct ReconciliationMetrics {
    calls: std::sync::atomic::AtomicUsize,
    delay_ms: std::sync::atomic::AtomicU64,
    active: std::sync::atomic::AtomicUsize,
    maximum: std::sync::atomic::AtomicUsize,
    inventory_streams: std::sync::atomic::AtomicUsize,
    inventory_rows: std::sync::atomic::AtomicUsize,
}
#[cfg(any(test, feature = "test-support"))]
pub(super) struct StatusProbe(Arc<ReconciliationMetrics>);
#[cfg(any(test, feature = "test-support"))]
impl Drop for StatusProbe {
    fn drop(&mut self) {
        self.0
            .active
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}
#[cfg(any(test, feature = "test-support"))]
impl ReconciliationMetrics {
    pub(super) async fn delay(&self) {
        let delay = self.delay_ms.load(std::sync::atomic::Ordering::Relaxed);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
    }
    pub(super) fn check(self: &Arc<Self>) -> StatusProbe {
        use std::sync::atomic::Ordering::Relaxed;
        self.calls.fetch_add(1, Relaxed);
        let active = self.active.fetch_add(1, Relaxed) + 1;
        self.maximum.fetch_max(active, Relaxed);
        StatusProbe(Arc::clone(self))
    }
}
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
pub struct BlobReconciliationMetrics {
    pub status_calls: usize,
    pub max_concurrent_status: usize,
    pub inventory_streams: usize,
    pub inventory_rows: usize,
}
#[cfg(any(test, feature = "test-support"))]
impl FilesystemBlobStore {
    pub fn set_reconciliation_status_delay_for_test(&self, ms: u64) {
        self.reconciliation_metrics
            .delay_ms
            .store(ms, std::sync::atomic::Ordering::Relaxed);
    }
    pub async fn close_unclean_for_test(&self) -> std::result::Result<(), BlobStoreError> {
        self.inner
            .shutdown()
            .await
            .map_err(|e| BlobStoreError::upstream("unclean test close", e))?;
        self.pin_journal
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Ok(())
    }
    pub fn take_reconciliation_metrics(&self) -> BlobReconciliationMetrics {
        use std::sync::atomic::Ordering::Relaxed;
        let m = &self.reconciliation_metrics;
        BlobReconciliationMetrics {
            status_calls: m.calls.swap(0, Relaxed),
            max_concurrent_status: m.maximum.swap(0, Relaxed),
            inventory_streams: m.inventory_streams.swap(0, Relaxed),
            inventory_rows: m.inventory_rows.swap(0, Relaxed),
        }
    }
}

impl PinJournal {
    pub(super) async fn record_blob(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        self.work("record blob transition", move |db| {
            let write = db.begin_write()?;
            write
                .open_table(BLOBS)?
                .insert(hash.as_bytes().as_slice(), [].as_slice())?;
            write.commit()?;
            Ok(())
        })
        .await
    }
    pub(super) async fn acknowledge_blob(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        self.work("acknowledge blob transition", move |db| {
            let write = db.begin_write()?;
            write
                .open_table(BLOBS)?
                .remove(hash.as_bytes().as_slice())?;
            write.commit()?;
            Ok(())
        })
        .await
    }
    pub(super) async fn blob_page(
        &self,
        after: Option<CiphertextBlobHash>,
    ) -> std::result::Result<(Vec<CiphertextBlobHash>, Option<CiphertextBlobHash>), BlobStoreError>
    {
        self.work("page dirty blobs", move |db| {
            let read = db.begin_read()?;
            let table = read.open_table(BLOBS)?;
            let mut from = after.map_or(Vec::new(), |hash| hash.as_bytes().to_vec());
            if after.is_some() {
                from.push(0);
            }
            let mut page = table
                .range(from.as_slice()..)?
                .take(65)
                .map(|row| -> Result<CiphertextBlobHash> {
                    let (key, _) = row?;
                    Ok(CiphertextBlobHash::from_bytes(key.value().try_into()?))
                })
                .collect::<Result<Vec<_>>>()?;
            let more = page.len() > 64;
            page.truncate(64);
            let next = more.then(|| *page.last().unwrap());
            Ok((page, next))
        })
        .await
    }
}
impl FilesystemBlobStore {
    pub async fn dirty_blob_page(
        &self,
        after: Option<CiphertextBlobHash>,
    ) -> std::result::Result<(Vec<CiphertextBlobHash>, Option<CiphertextBlobHash>), BlobStoreError>
    {
        self.pin_journal.blob_page(after).await
    }
    pub async fn acknowledge_blob_transition(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        self.pin_journal.acknowledge_blob(hash).await
    }
}

impl FilesystemBlobStore {
    pub async fn record_blob_transition(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        self.pin_journal.record_blob(hash).await
    }
}

impl FilesystemBlobStore {
    pub async fn scoped_attachment_pin(
        &self,
        content: ContentId,
    ) -> std::result::Result<Option<ScopedAttachmentPin>, BlobStoreError> {
        let tag = self
            .inner
            .tags()
            .get(scoped_attachment_pin_name(content))
            .await
            .map_err(|e| BlobStoreError::upstream("read scoped pin", e))?;
        tag.map(|tag| {
            if tag.format != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedBlobFormat);
            }
            Ok(ScopedAttachmentPin {
                content_id: content,
                hash: CiphertextBlobHash::from_bytes(*tag.hash.as_bytes()),
            })
        })
        .transpose()
    }
    pub(super) fn before_scoped_change(
        &self,
        pin: ScopedAttachmentPin,
    ) -> std::result::Result<(), BlobStoreError> {
        if let Some(observer) = self.pin_observer.get() {
            observer
                .will_change_scoped(pin)
                .map_err(|e| BlobStoreError::upstream("record scoped pin intent", e))?;
        }
        Ok(())
    }
    pub(super) fn after_scoped_change(
        &self,
        pin: ScopedAttachmentPin,
        size: Option<u64>,
    ) -> std::result::Result<(), BlobStoreError> {
        if let Some(observer) = self.pin_observer.get() {
            observer
                .scoped_changed(pin, size)
                .map_err(|e| BlobStoreError::upstream("record scoped pin result", e))?;
        }
        Ok(())
    }
}
