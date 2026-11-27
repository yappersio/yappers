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
const DOWNLOADS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("downloads");
const HASHES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("hash_pins");
/// E1/F7: hashes whose stored bytes failed the unclean-start check. Rows stay until the blob
/// is really gone; while a row is here no pin may name the hash again.
const BAD_BLOBS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("bad_blobs");
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// E1: the `hash_pins` keys naming `hash`: hash bytes followed by a content id.
fn hash_content_range(hash: CiphertextBlobHash) -> ([u8; 64], [u8; 64]) {
    let mut start = [0_u8; 64];
    start[..32].copy_from_slice(hash.as_bytes());
    let mut end = start;
    end[32..].fill(0xff);
    (start, end)
}

pub(super) struct PinJournal {
    database: Mutex<Option<Arc<redb::Database>>>,
    pub(super) was_clean: bool,
    /// E1/F7: hashes whose unclean-start check could not reach a verdict this session. While a
    /// hash is here no pin may name it; a later start checks it again.
    unverified: Mutex<std::collections::BTreeSet<CiphertextBlobHash>>,
    /// Test 0.0.1 #213: the download leases this store recorded lately, by hash, with the
    /// expected bytes they cover and when they were recorded. A range of a download in
    /// progress whose lease was recorded less than [`DOWNLOAD_LEASE_REFRESH`] ago needs no
    /// durable write of its own: its lease still runs for most of [`DOWNLOAD_RESUME_MS`].
    /// Every change that shortens or removes a lease forgets its entry.
    recent_leases: Mutex<std::collections::HashMap<CiphertextBlobHash, (u64, std::time::Instant)>>,
    /// Moves at every forgotten lease: a lease recorded while one was forgotten is not noted,
    /// so a shortened lease never reads fresh.
    lease_epoch: std::sync::atomic::AtomicU64,
}
/// How long a close waits for the journal work still running before it closes without the
/// clean mark; the same budget as the other per-service shutdown waits.
const JOURNAL_CLOSE_DEADLINE: Duration = Duration::from_secs(3);
/// The longest pause between two checks of that wait.
const JOURNAL_CLOSE_MAX_PAUSE: Duration = Duration::from_millis(50);
/// The pin journal's redb page cache (B14).
const PIN_JOURNAL_CACHE_BYTES: usize = 4 * 1024 * 1024;

impl std::fmt::Debug for PinJournal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinJournal")
            .field("was_clean", &self.was_clean)
            .finish_non_exhaustive()
    }
}
impl PinJournal {
    /// Opens the journal under `root` (D4, [`super::damage::open_bounded`]): a damaged file, a
    /// panic in redb and an open that outlives its deadline fail as damage.
    pub(super) async fn load(
        root: PathBuf,
        key: hub_crypto::DataAtRestKey,
    ) -> std::result::Result<Arc<Self>, BlobStoreError> {
        super::damage::open_bounded(
            "pin-journal-v1.redb",
            "open pin journal",
            move || -> Result<Arc<Self>> {
                let path = root.join("pin-journal-v1.redb");
                // A missing journal cannot certify an existing blob store. Open it as an
                // unclean session so the background audit rebuilds its derived pin state.
                let existing_blobs = root.join("blobs.db").exists();
                // B14: redb's default page cache is 1 GiB; the journal is small and its reads are
                // rare, so a few MiB hold all of it.
                let database = Arc::new(super::open_encrypted_database(
                    &path,
                    &key,
                    "pin-journal-v1.redb",
                    Some(PIN_JOURNAL_CACHE_BYTES),
                )?);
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
                write.open_table(DOWNLOADS)?;
                write.open_table(BAD_BLOBS)?;
                write.commit()?;
                Ok(Arc::new(Self {
                    database: Mutex::new(Some(database)),
                    was_clean,
                    unverified: Mutex::default(),
                    recent_leases: Mutex::default(),
                    lease_epoch: std::sync::atomic::AtomicU64::new(0),
                }))
            },
        )
        .await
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
        let released = self
            .work("acknowledge pin intent", move |db| {
                let write = db.begin_write()?;
                let live_hash = write
                    .open_table(PINS)?
                    .get(content.as_bytes().as_slice())?
                    .map(|v| v.value().to_vec());
                if let Some(hash) = &live_hash {
                    write.open_table(BLOBS)?.remove(hash.as_slice())?;
                    write.open_table(DOWNLOADS)?.remove(hash.as_slice())?;
                }
                write
                    .open_table(DIRTY)?
                    .remove(content.as_bytes().as_slice())?;
                write.commit()?;
                Ok(live_hash)
            })
            .await?;
        if let Some(hash) = released.and_then(|hash| <[u8; 32]>::try_from(hash).ok()) {
            self.forget_lease(CiphertextBlobHash::from_bytes(hash));
        }
        Ok(())
    }
    /// E1: every blob the last session recorded and did not acknowledge, as the unclean start
    /// left them.
    pub(super) async fn unacknowledged_hashes(
        &self,
    ) -> std::result::Result<Vec<CiphertextBlobHash>, BlobStoreError> {
        self.work("list unacknowledged blobs", |db| {
            let read = db.begin_read()?;
            let table = read.open_table(BLOBS)?;
            table
                .iter()?
                .map(|row| {
                    let (key, _) = row?;
                    let bytes: [u8; 32] = key.value().try_into()?;
                    Ok(CiphertextBlobHash::from_bytes(bytes))
                })
                .collect()
        })
        .await
    }

    /// E1: the content ids whose durable pin names `hash`, for dropping an import that failed
    /// its unclean-start hash check.
    pub(super) async fn content_ids_for_hash(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<Vec<ContentId>, BlobStoreError> {
        self.work("list content pins for a blob", move |db| {
            let read = db.begin_read()?;
            let table = read.open_table(HASHES)?;
            let (start, end) = hash_content_range(hash);
            let mut content_ids = Vec::new();
            for row in table.range(start.as_slice()..=end.as_slice())? {
                let (key, _) = row?;
                let key = key.value();
                let content: [u8; 32] = key[32..].try_into()?;
                content_ids.push(ContentId::from_bytes(content));
            }
            Ok(content_ids)
        })
        .await
    }

    /// E1/F7: forgets every journal row naming `hash` after the unclean-start check is done
    /// with it. When `condemn` is set its bytes failed the check, and the hash is recorded in
    /// `bad_blobs` in the same write so no later pin or reconciliation names the corrupt blob
    /// again while it is being collected. An absent download has no bytes to condemn.
    pub(super) async fn forget_unacknowledged_blob(
        &self,
        hash: CiphertextBlobHash,
        condemn: bool,
    ) -> std::result::Result<(), BlobStoreError> {
        self.work("forget an unacknowledged blob", move |db| {
            let write = db.begin_write()?;
            let (start, end) = hash_content_range(hash);
            let keys = {
                let hashes = write.open_table(HASHES)?;
                let mut keys = Vec::new();
                for row in hashes.range(start.as_slice()..=end.as_slice())? {
                    let (key, _) = row?;
                    keys.push(key.value().to_vec());
                }
                keys
            };
            {
                let mut pins = write.open_table(PINS)?;
                let mut hashes = write.open_table(HASHES)?;
                for key in keys {
                    let content = ContentId::from_bytes(key[32..].try_into()?);
                    if pins
                        .get(content.as_bytes().as_slice())?
                        .is_some_and(|value| value.value() == hash.as_bytes())
                    {
                        pins.remove(content.as_bytes().as_slice())?;
                    }
                    hashes.remove(key.as_slice())?;
                }
            }
            {
                let mut dirty = write.open_table(DIRTY)?;
                let mut stale = Vec::new();
                for row in dirty.iter()? {
                    let (key, value) = row?;
                    if value.value() == hash.as_bytes() {
                        stale.push(key.value().to_vec());
                    }
                }
                for key in stale {
                    dirty.remove(key.as_slice())?;
                }
            }
            write
                .open_table(BLOBS)?
                .remove(hash.as_bytes().as_slice())?;
            write
                .open_table(DOWNLOADS)?
                .remove(hash.as_bytes().as_slice())?;
            if condemn {
                write
                    .open_table(BAD_BLOBS)?
                    .insert(hash.as_bytes().as_slice(), [].as_slice())?;
            }
            write.commit()?;
            Ok(())
        })
        .await
    }

    /// E1/F7: records a hash whose unclean-start check reached no verdict, so no new pin may
    /// name it this session. The rows stay for the next start to check again.
    pub(super) fn mark_unverified(&self, hash: CiphertextBlobHash) {
        self.unverified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(hash);
    }

    /// Whether `hash`'s unclean-start check has no verdict yet in this session.
    pub(super) fn is_unverified(&self, hash: CiphertextBlobHash) -> bool {
        self.unverified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&hash)
    }

    /// A later definitive verdict makes the hash pinnable again.
    pub(super) fn clear_unverified(&self, hash: CiphertextBlobHash) {
        self.unverified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&hash);
    }

    /// Whether `hash` is condemned: its stored bytes failed the unclean-start check and have
    /// not been collected yet.
    pub(super) async fn is_bad(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<bool, BlobStoreError> {
        self.work("read a condemned blob", move |db| {
            let read = db.begin_read()?;
            Ok(read
                .open_table(BAD_BLOBS)?
                .get(hash.as_bytes().as_slice())?
                .is_some())
        })
        .await
    }

    /// Up to 64 condemned hashes after `after`, with the next cursor.
    pub(super) async fn bad_page(
        &self,
        after: Option<CiphertextBlobHash>,
    ) -> std::result::Result<(Vec<CiphertextBlobHash>, Option<CiphertextBlobHash>), BlobStoreError>
    {
        self.work("page condemned blobs", move |db| {
            let read = db.begin_read()?;
            let table = read.open_table(BAD_BLOBS)?;
            let mut start = after.map_or(Vec::new(), |hash| hash.as_bytes().to_vec());
            if after.is_some() {
                start.push(0);
            }
            let mut page = table
                .range(start.as_slice()..)?
                .take(65)
                .map(|row| -> Result<CiphertextBlobHash> {
                    let (key, _) = row?;
                    Ok(CiphertextBlobHash::from_bytes(key.value().try_into()?))
                })
                .collect::<Result<Vec<_>>>()?;
            let more = page.len() > 64;
            page.truncate(64);
            let next = more.then(|| *page.last().expect("a full page has a last hash"));
            Ok((page, next))
        })
        .await
    }

    /// Stops refusing `hash` once its bytes are really gone.
    pub(super) async fn clear_bad(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        self.work("clear a condemned blob", move |db| {
            let write = db.begin_write()?;
            write
                .open_table(BAD_BLOBS)?
                .remove(hash.as_bytes().as_slice())?;
            write.commit()?;
            Ok(())
        })
        .await
    }

    /// Whether this store recorded `hash`'s download lease for at least `expected_bytes` less
    /// than [`DOWNLOAD_LEASE_REFRESH`] ago.
    pub(super) fn lease_is_fresh(&self, hash: CiphertextBlobHash, expected_bytes: u64) -> bool {
        self.recent_leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&hash)
            .is_some_and(|(bytes, recorded)| {
                *bytes >= expected_bytes && recorded.elapsed() < DOWNLOAD_LEASE_REFRESH
            })
    }
    fn lease_epoch(&self) -> u64 {
        self.lease_epoch.load(std::sync::atomic::Ordering::Acquire)
    }
    /// Notes the lease of `hash` recorded at `recorded`, whose write began at `epoch`, unless a
    /// lease was forgotten since.
    fn note_lease(
        &self,
        hash: CiphertextBlobHash,
        expected_bytes: u64,
        recorded: std::time::Instant,
        epoch: u64,
    ) {
        let mut leases = self
            .recent_leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.lease_epoch() != epoch {
            return;
        }
        leases.retain(|_, (_, at)| at.elapsed() < DOWNLOAD_LEASE_REFRESH);
        leases.insert(hash, (expected_bytes, recorded));
    }
    fn forget_lease(&self, hash: CiphertextBlobHash) {
        let mut leases = self
            .recent_leases
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.lease_epoch
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        leases.remove(&hash);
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
        self.close_clean_within(JOURNAL_CLOSE_DEADLINE).await
    }
    /// [`Self::close_clean`] with its wait bounded by `deadline`. Past it the journal is
    /// closed without the clean mark, so the next open runs the unclean-start check.
    async fn close_clean_within(
        &self,
        deadline: Duration,
    ) -> std::result::Result<(), BlobStoreError> {
        let database = self
            .database
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(database) = database else {
            return Ok(());
        };
        // Cancellation cannot stop spawn_blocking DB work. Close admission first, then wait
        // for its outstanding operations before marking the session clean. A job stuck on
        // the disk keeps its own clone; the file lock goes when it ends.
        let give_up = tokio::time::Instant::now() + deadline;
        let mut pause = Duration::from_millis(1);
        while Arc::strong_count(&database) > 1 {
            if tokio::time::Instant::now() >= give_up {
                tracing::warn!(
                    holders = Arc::strong_count(&database) - 1,
                    "pin journal: closed without the clean mark; work on it did not end in time"
                );
                return Ok(());
            }
            tokio::time::sleep(
                pause.min(give_up.saturating_duration_since(tokio::time::Instant::now())),
            )
            .await;
            pause = (pause * 2).min(JOURNAL_CLOSE_MAX_PAUSE);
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
    download: Option<(u64, u64)>,
    _lease: CiphertextBlobLease,
}
impl CheckedCiphertext {
    /// Conservative allocation charge for a journaled partial after its resume lease expires.
    pub fn expired_partial_bytes(&self, now: u64) -> Option<u64> {
        let (bytes, until) = self.download?;
        if until > now {
            return None;
        }
        match self.status {
            CiphertextBlobStatus::Partial { size } => {
                Some(size.filter(|size| *size > 0).unwrap_or(bytes))
            }
            _ => None,
        }
    }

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
            download: self.download_lease(hash).await?,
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
            if let Some(value) = write
                .open_table(DOWNLOADS)?
                .get(hash.as_bytes().as_slice())?
            {
                let value = value.value();
                if value.len() != 16 {
                    return Err(std::io::Error::other("invalid download lease").into());
                }
                let now = hub_core::time::unix_now_ms_saturating();
                let until = resume_deadline(u64::from_be_bytes(value[8..].try_into()?), now);
                if until > now {
                    return Ok(());
                }
            }
            write
                .open_table(BLOBS)?
                .remove(hash.as_bytes().as_slice())?;
            write
                .open_table(DOWNLOADS)?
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

/// An interrupted download may resume for one hour; live transfers also hold the
/// operation barrier, so expiry never collects a GET still writing.
const DOWNLOAD_RESUME_MS: u64 = 60 * 60 * 1_000;

/// E2: a stored resume deadline as it stands at `now_ms`: never past one resume window from
/// now. A deadline written while the wall clock ran ahead would otherwise hold the partial
/// download from collection, and keep it unacknowledged, for as long as the clock was ahead.
fn resume_deadline(stored_ms: u64, now_ms: u64) -> u64 {
    stored_ms.min(now_ms.saturating_add(DOWNLOAD_RESUME_MS))
}
/// How long a recorded download lease serves the ranges after it without a durable write of
/// their own (test 0.0.1 #213): each would cost a disk sync, and the lease runs on for most of
/// its hour.
const DOWNLOAD_LEASE_REFRESH: std::time::Duration = std::time::Duration::from_secs(60);
impl FilesystemBlobStore {
    /// Records that `hash` is being downloaded, for at most `expected_bytes`, so its partial
    /// survives collection for [`DOWNLOAD_RESUME_MS`]. A lease this store recorded less than
    /// [`DOWNLOAD_LEASE_REFRESH`] ago for as many bytes stands as it is.
    pub(super) async fn begin_download(
        &self,
        hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> std::result::Result<(), BlobStoreError> {
        if self.pin_journal.lease_is_fresh(hash, expected_bytes) {
            return Ok(());
        }
        let recorded = std::time::Instant::now();
        let epoch = self.pin_journal.lease_epoch();
        let until = hub_core::time::unix_now_ms_saturating().saturating_add(DOWNLOAD_RESUME_MS);
        self.pin_journal
            .work("record download lease", move |db| {
                let write = db.begin_write()?;
                let mut expected_bytes = expected_bytes;
                let mut until = until;
                if let Some(value) = write
                    .open_table(DOWNLOADS)?
                    .get(hash.as_bytes().as_slice())?
                {
                    let value = value.value();
                    if value.len() != 16 {
                        return Err(std::io::Error::other("invalid download lease").into());
                    }
                    expected_bytes = expected_bytes.max(u64::from_be_bytes(value[..8].try_into()?));
                    until = until.max(resume_deadline(
                        u64::from_be_bytes(value[8..].try_into()?),
                        hub_core::time::unix_now_ms_saturating(),
                    ));
                }
                let value = [expected_bytes.to_be_bytes(), until.to_be_bytes()].concat();
                write
                    .open_table(DOWNLOADS)?
                    .insert(hash.as_bytes().as_slice(), value.as_slice())?;
                write
                    .open_table(BLOBS)?
                    .insert(hash.as_bytes().as_slice(), [].as_slice())?;
                write.commit()?;
                Ok(())
            })
            .await?;
        self.pin_journal
            .note_lease(hash, expected_bytes, recorded, epoch);
        Ok(())
    }
    /// Expected allocation bound and resume deadline of a durable download intent.
    pub async fn download_lease(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<Option<(u64, u64)>, BlobStoreError> {
        self.pin_journal
            .work("read download lease", move |db| {
                let read = db.begin_read()?;
                let table = read.open_table(DOWNLOADS)?;
                table
                    .get(hash.as_bytes().as_slice())?
                    .map(|value| {
                        let bytes = value.value();
                        if bytes.len() != 16 {
                            return Err(std::io::Error::other("invalid download lease").into());
                        }
                        Ok((
                            u64::from_be_bytes(bytes[..8].try_into()?),
                            resume_deadline(
                                u64::from_be_bytes(bytes[8..].try_into()?),
                                hub_core::time::unix_now_ms_saturating(),
                            ),
                        ))
                    })
                    .transpose()
            })
            .await
    }
}

impl FilesystemBlobStore {
    pub(super) async fn finish_download(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        // Forgotten before and after the write: a range whose lease write raced it never reads
        // fresh, and records its lease again.
        self.pin_journal.forget_lease(hash);
        let ended = self
            .pin_journal
            .work("complete download lease", move |db| {
                let write = db.begin_write()?;
                {
                    let mut table = write.open_table(DOWNLOADS)?;
                    let previous = table
                        .get(hash.as_bytes().as_slice())?
                        .map(|v| v.value().to_vec());
                    if let Some(mut value) = previous {
                        value[8..].copy_from_slice(&0_u64.to_be_bytes());
                        table.insert(hash.as_bytes().as_slice(), value.as_slice())?;
                    }
                }
                write.commit()?;
                Ok(())
            })
            .await;
        self.pin_journal.forget_lease(hash);
        ended
    }
    #[cfg(any(test, feature = "test-support"))]
    pub async fn expire_download_for_test(
        &self,
        hash: CiphertextBlobHash,
    ) -> std::result::Result<(), BlobStoreError> {
        self.finish_download(hash).await
    }
}

#[cfg(any(test, feature = "test-support"))]
impl FilesystemBlobStore {
    /// Writes a real incomplete verified BAO prefix through the same durable
    /// intent used by GET, without a transport or a test timing dependency.
    pub async fn import_partial_for_test(
        &self,
        source: &Self,
        hash: CiphertextBlobHash,
        bytes: u64,
    ) -> std::result::Result<(), BlobStoreError> {
        let _operation = self.operations.read().await;
        self.begin_download(hash, bytes).await?;
        let ranges = iroh_blobs::protocol::ChunkRanges::chunks(0..16);
        let raw = Hash::from_bytes(*hash.as_bytes());
        let encoded = source
            .inner
            .blobs()
            .export_bao(raw, ranges.clone())
            .bao_to_vec()
            .await
            .map_err(|e| BlobStoreError::upstream("export partial test blob", e))?;
        self.inner
            .blobs()
            .import_bao_bytes(raw, ranges, encoded)
            .await
            .map_err(|e| BlobStoreError::upstream("import partial test blob", e))?;
        Ok(())
    }
}

#[cfg(test)]
mod close_tests {
    use crate::blobs::FilesystemBlobStore;
    use std::time::{Duration, Instant};

    /// F4: journal work that never ends cannot hold a close: it returns by its deadline
    /// without the clean mark, the next open takes the unclean-start path and recovers, and
    /// a close with nothing running marks the journal clean again.
    #[tokio::test]
    async fn a_held_journal_closes_by_its_deadline_and_reopens_unclean() {
        let directory = tempfile::tempdir().unwrap();
        let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
        let stuck = store
            .pin_journal
            .database
            .lock()
            .unwrap()
            .clone()
            .expect("the journal is open");
        store.inner.shutdown().await.unwrap();
        let started = Instant::now();
        store
            .pin_journal
            .close_clean_within(Duration::from_millis(200))
            .await
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the close waited past its deadline"
        );
        drop(stuck);
        drop(store);

        let reopened = FilesystemBlobStore::load(directory.path()).await.unwrap();
        assert!(
            !reopened.pin_journal.was_clean,
            "a close that gave up must not read clean"
        );
        reopened.shutdown().await.unwrap();
        drop(reopened);

        let again = FilesystemBlobStore::load(directory.path()).await.unwrap();
        assert!(
            again.pin_journal.was_clean,
            "the recovered session closed clean"
        );
        again.shutdown().await.unwrap();
    }
}

#[cfg(test)]
mod hash_pin_key_tests {
    use super::*;
    use crate::blobs::FilesystemBlobStore;

    async fn store_with_key(key: Vec<u8>) -> (tempfile::TempDir, FilesystemBlobStore) {
        let directory = tempfile::tempdir().unwrap();
        let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
        store
            .pin_journal
            .work("write a malformed hash pin", move |db| {
                let write = db.begin_write()?;
                write
                    .open_table(HASHES)?
                    .insert(key.as_slice(), [].as_slice())?;
                write.commit()?;
                Ok(())
            })
            .await
            .unwrap();
        (directory, store)
    }

    /// A key shorter than the 32-byte hash is outside [`hash_content_range`], so recovery never
    /// slices it and never panics; it is simply left for the damaged-store cleanup.
    #[tokio::test]
    async fn a_key_shorter_than_the_hash_is_not_read() {
        let hash = CiphertextBlobHash::from_bytes([231; 32]);
        let (_directory, store) = store_with_key(vec![231; 20]).await;
        assert!(
            store
                .pin_journal
                .content_ids_for_hash(hash)
                .await
                .unwrap()
                .is_empty()
        );
        store
            .pin_journal
            .forget_unacknowledged_blob(hash, false)
            .await
            .unwrap();
        store.shutdown().await.unwrap();
    }

    /// A key in range with too few content-id bytes returns an error, not a panic.
    #[tokio::test]
    async fn a_short_content_id_suffix_fails_content_lookup() {
        let hash = CiphertextBlobHash::from_bytes([232; 32]);
        let key = [hash.as_bytes().as_slice(), [1, 2, 3].as_slice()].concat();
        let (_directory, store) = store_with_key(key).await;
        assert!(store.pin_journal.content_ids_for_hash(hash).await.is_err());
        store.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_short_content_id_suffix_fails_forgetting_the_blob() {
        let hash = CiphertextBlobHash::from_bytes([233; 32]);
        let key = [hash.as_bytes().as_slice(), [1, 2, 3].as_slice()].concat();
        let (_directory, store) = store_with_key(key).await;
        assert!(
            store
                .pin_journal
                .forget_unacknowledged_blob(hash, false)
                .await
                .is_err()
        );
        store.shutdown().await.unwrap();
    }
}

#[cfg(test)]
mod resume_deadline_tests {
    use super::{BLOBS, DOWNLOAD_RESUME_MS, DOWNLOADS, resume_deadline};
    use crate::blobs::FilesystemBlobStore;
    use hub_core::ids::CiphertextBlobHash;

    /// E2: a deadline stored while the clock ran a day ahead counts one resume window from
    /// now at most; one within the window stands.
    #[test]
    fn a_deadline_from_a_clock_ahead_is_held_to_one_window() {
        let now = 1_000_000_000;
        let ahead = now + 24 * 60 * 60 * 1_000;
        assert_eq!(resume_deadline(ahead, now), now + DOWNLOAD_RESUME_MS);
        assert_eq!(resume_deadline(now + 5, now), now + 5);
        assert_eq!(resume_deadline(0, now), 0);
    }

    /// E2: the stored deadline is clamped on the read other code makes, not only in the helper:
    /// a partial held by a clock that once ran ahead becomes collectable within one window.
    #[tokio::test]
    async fn a_stored_deadline_from_a_clock_ahead_is_read_within_one_window() {
        let directory = tempfile::tempdir().unwrap();
        let hash = CiphertextBlobHash::from_bytes([232; 32]);
        let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
        let ahead = hub_core::time::unix_now_ms_saturating() + 24 * 60 * 60 * 1_000;
        let value = [1_024_u64.to_be_bytes(), ahead.to_be_bytes()].concat();
        store
            .pin_journal
            .work("write a lease from a clock ahead", move |db| {
                let write = db.begin_write()?;
                write
                    .open_table(DOWNLOADS)?
                    .insert(hash.as_bytes().as_slice(), value.as_slice())?;
                write
                    .open_table(BLOBS)?
                    .insert(hash.as_bytes().as_slice(), [].as_slice())?;
                write.commit()?;
                Ok(())
            })
            .await
            .unwrap();

        let (expected_bytes, until) = store.download_lease(hash).await.unwrap().unwrap();
        assert_eq!(expected_bytes, 1_024);
        let read_at = hub_core::time::unix_now_ms_saturating();
        assert!(until > read_at);
        assert!(until <= read_at + DOWNLOAD_RESUME_MS);
        store.shutdown().await.unwrap();
    }
}
