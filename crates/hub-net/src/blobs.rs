//! Maintained Iroh Blobs adapter for immutable ciphertext.

mod bounded_get;
mod damage;
mod journal;
#[cfg(any(test, feature = "test-support"))]
pub use journal::BlobReconciliationMetrics;
pub use journal::{CheckedCiphertext, CiphertextInventory, ContentPinMutationObserver};
pub mod providers;
use bounded_get::BoundedGet;

use std::{
    collections::HashSet,
    ops::Deref,
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;

use hub_core::{
    content::CONTENT_MAX_CIPHERTEXT_BYTES,
    ids::{CiphertextBlobHash, ContentId},
};
use iroh::{Endpoint, EndpointAddr, endpoint::Connection};
use iroh_blobs::{
    BlobFormat, Hash, HashAndFormat,
    api::{
        TempTag,
        blobs::{BlobReader, BlobStatus},
        remote::GetProgressItem,
    },
    protocol::ChunkRangesExt,
    provider::events::EventSender,
    store::fs::{FsStore, options::Options},
};
use n0_future::{Stream, StreamExt};
use tokio::io::{AsyncRead, ReadBuf};

use crate::{
    blob_gc::{BlobGcController, BlobGcControllerError},
    blob_protocol::{BlobProtocol, MAX_CONCURRENT_BLOB_CONNECTIONS, MAX_CONCURRENT_BLOB_STREAMS},
    space_blob_request::{PreparedSpaceBlobGet, prepare_space_blob_get, split_space_blob_get},
};

const CONTENT_PIN_PREFIX: &[u8] = b"hub/content/";
/// ADR 0055 plan slice S23b2, decision 21: scoped attachments keep
/// their own prefix (rather than reusing `hub/content/`, whose
/// [`PhysicalBlobPin::Content`] pins a functionally unrelated,
/// single-recipient content-DM blob) so a
/// scoped attachment's custody stays distinguishable and independently
/// accountable in both this store's tag namespace and hub-store's own
/// `PhysicalBlobTag`/`PhysicalBlobOwnerKind::ScopedAttachment` ledger.
const SCOPED_ATTACHMENT_PIN_PREFIX: &[u8] = b"hub/scoped-attachment/";
pub const SPACE_BLOB_GET_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// One BLAKE3 chunk, the unit a GET's ranges count in.
const BLAKE3_CHUNK_BYTES: u64 = 1_024;
/// How long a collection waits for the reads in flight -- a serve's lease, an
/// open reader, a fetch's transfer -- to end before it is deferred
/// ([`BlobStoreError::GcContentInUse`]). It polls for exclusive access rather
/// than queueing for it: a queued writer would hold every later read (a
/// serve's admission, a fetch's plan) behind reads that last as long as a
/// transfer.
const COLLECTION_EXCLUSIVE_WAIT: Duration = Duration::from_secs(1);
const COLLECTION_EXCLUSIVE_POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Debug)]
pub struct FilesystemBlobStore {
    inner: FsStore,
    /// E1: where iroh-blobs keeps each blob's data and outboard, so an import can be synced
    /// before its owner row names it.
    paths: iroh_blobs::store::fs::options::PathOptions,
    gc: BlobGcController,
    /// Shared by every store operation and held by every lease for its whole
    /// life (a serve, an open reader, a fetch's transfer); exclusive only to a
    /// collection, which never queues for it.
    operations: Arc<tokio::sync::RwLock<()>>,
    /// Serializes the changes to named pins (each reads one tag, then writes
    /// it) among themselves, without excluding the reads `operations` admits:
    /// installing a fetched file's pin never waits for a serve to finish.
    pin_writes: Arc<tokio::sync::Mutex<()>>,
    pin_journal: Arc<journal::PinJournal>,
    #[cfg(any(test, feature = "test-support"))]
    reconciliation_metrics: Arc<journal::ReconciliationMetrics>,
    /// E1: imports whose data and outboard this session synced before naming them.
    #[cfg(any(test, feature = "test-support"))]
    import_syncs: Arc<std::sync::atomic::AtomicUsize>,
    pin_observer: Arc<std::sync::OnceLock<Arc<dyn ContentPinMutationObserver>>>,
    stream_capacity: Arc<tokio::sync::Semaphore>,
    connection_capacity: Arc<tokio::sync::Semaphore>,
}

/// The write end of a streaming ciphertext import (P7 5.6): a blocking writer
/// that feeds `blobs().add_stream` through a bounded channel. Use it on a
/// blocking thread only; [`std::io::Write::write`] blocks while the import
/// catches up.
pub struct CiphertextSink {
    sender: Option<tokio::sync::mpsc::Sender<std::io::Result<Bytes>>>,
}

impl std::io::Write for CiphertextSink {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let Some(sender) = self.sender.as_ref() else {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        };
        sender
            .blocking_send(Ok(Bytes::copy_from_slice(buffer)))
            .map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for CiphertextSink {
    fn drop(&mut self) {
        self.sender.take();
    }
}

/// One imported ciphertext, still held by its temp tag and not yet durable or
/// journalled. [`FilesystemBlobStore::record_streamed_scoped_attachment`]
/// completes it under the caller's physical-blob barrier.
pub struct ImportedCiphertext {
    pub hash: CiphertextBlobHash,
    pub ciphertext_size: u64,
    temp_tag: TempTag,
}

impl std::fmt::Debug for ImportedCiphertext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ImportedCiphertext")
            .field("hash", &self.hash)
            .field("ciphertext_size", &self.ciphertext_size)
            .finish_non_exhaustive()
    }
}

/// The async side of a streaming ciphertext import.
pub struct CiphertextImport {
    task: Option<tokio::task::JoinHandle<Result<ImportedCiphertext, BlobStoreError>>>,
}

impl CiphertextImport {
    /// Drives the import to its temp-tagged blob. `None` never happens: a
    /// handle completes once.
    pub async fn complete(mut self) -> Result<ImportedCiphertext, BlobStoreError> {
        let Some(task) = self.task.take() else {
            return Err(BlobStoreError::upstream(
                "streamed import",
                "the import handle was already completed",
            ));
        };
        task.await
            .map_err(|error| BlobStoreError::upstream("streamed import task", error))?
    }
}

impl Drop for CiphertextImport {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// The bounded byte stream `add_stream` consumes.
struct ImportChannel {
    receiver: Mutex<tokio::sync::mpsc::Receiver<std::io::Result<Bytes>>>,
}

impl Stream for ImportChannel {
    type Item = std::io::Result<Bytes>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.receiver
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .poll_recv(context)
    }
}

/// The worker threads each blob store's own runtime runs (the vendored iroh-blobs' small fixed
/// count): what one more opened store, a seeded account's included, costs in threads.
pub const BLOB_STORE_RUNTIME_WORKERS: usize = iroh_blobs::store::fs::STORE_RUNTIME_WORKERS;

/// The key every test store of this process shares, so a test reopens its own store.
#[cfg(any(test, feature = "test-support"))]
fn test_data_key() -> &'static hub_crypto::DataAtRestKey {
    static KEY: std::sync::OnceLock<hub_crypto::DataAtRestKey> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        hub_crypto::DataAtRestKey::generate(&mut hub_crypto::OsEntropy).expect("test entropy")
    })
}

/// Opens one of the content store's redb files encrypted under `key` (ADR 0067): `file` names
/// it and separates its sector keys.
pub(crate) fn open_encrypted_database(
    path: &Path,
    key: &hub_crypto::DataAtRestKey,
    file: &str,
    cache_bytes: Option<usize>,
) -> Result<redb::Database, redb::DatabaseError> {
    let handle = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let mut builder = redb::Builder::new();
    if let Some(bytes) = cache_bytes {
        builder.set_cache_size(bytes);
    }
    builder.create_with_backend(hub_crypto::data_at_rest::EncryptedFileBackend::new(
        handle,
        key.sector_cipher(hub_crypto::DataPurpose::Blobs, file),
    )?)
}

impl FilesystemBlobStore {
    /// Test-only: [`Self::load_with_key`] under the key all test stores of this process share.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn load(root: impl AsRef<Path>) -> Result<Self, BlobStoreError> {
        Self::load_with_key(root, test_data_key()).await
    }

    /// Opens the content store under `root`, its databases encrypted under `key` (the data
    /// folder's data-at-rest key). The blob files hold ciphertext already.
    pub async fn load_with_key(
        root: impl AsRef<Path>,
        key: &hub_crypto::DataAtRestKey,
    ) -> Result<Self, BlobStoreError> {
        let root = root.as_ref();
        // Iroh Blobs builds and drops its own runtime when the store actor fails to open,
        // which does not return promptly for an unusable root; reject that root first.
        std::fs::create_dir_all(root).map_err(|error| BlobStoreError::upstream("root", error))?;
        let pin_journal = journal::PinJournal::load(root.to_path_buf(), key.clone()).await?;
        // HUNT-sync-1: Iroh Blobs' store actor dies on a damaged database without its load
        // returning, so the file is checked first and the load itself runs under a deadline.
        damage::preflight_blob_database(root.join("blobs.db"), key.clone()).await?;
        let gc = BlobGcController::new();
        let mut options = Options::new(root);
        options.gc = Some(gc.config());
        let meta_key = key.clone();
        options.meta_db = Some(iroh_blobs::store::fs::options::MetaDbOpener(Arc::new(
            move |path| open_encrypted_database(path, &meta_key, "blobs.db", None),
        )));
        let inner =
            damage::within_deadline(FsStore::load_with_opts(root.join("blobs.db"), options))
                .await
                .ok_or_else(|| BlobStoreError::DamagedStore {
                    file: "blobs.db",
                    detail: "the load did not finish before its deadline".to_owned(),
                })?
                .map_err(|error| BlobStoreError::upstream("load", error))?;
        let store = Self {
            paths: iroh_blobs::store::fs::options::PathOptions::new(root),
            inner,
            gc,
            operations: Arc::new(tokio::sync::RwLock::new(())),
            pin_writes: Arc::new(tokio::sync::Mutex::new(())),
            pin_journal,
            #[cfg(any(test, feature = "test-support"))]
            reconciliation_metrics: Arc::new(Default::default()),
            #[cfg(any(test, feature = "test-support"))]
            import_syncs: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            pin_observer: Arc::new(std::sync::OnceLock::new()),
            stream_capacity: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BLOB_STREAMS)),
            connection_capacity: Arc::new(tokio::sync::Semaphore::new(
                MAX_CONCURRENT_BLOB_CONNECTIONS,
            )),
        };
        // E1: a session that did not close cleanly may have recorded an import whose bytes
        // never reached the disk. Verify what it left unacknowledged before anything names it.
        if !store.pin_journal.was_clean
            && let Err(error) = store.verify_unclean_imports().await
        {
            tracing::warn!(
                ?error,
                "content store: the unclean-start hash check did not finish"
            );
        }
        // F7: condemned bytes are collected by the content reconciliation worker on every
        // start, clean or unclean. A collection that cannot finish now keeps its row and is
        // retried at the next start; nothing may name the hash meanwhile.
        Ok(store)
    }

    #[must_use]
    pub fn protocol(&self) -> BlobProtocol {
        BlobProtocol::new(
            self.inner.deref().clone(),
            EventSender::DEFAULT,
            Some(Arc::clone(&self.operations)),
            Arc::clone(&self.stream_capacity),
            Arc::clone(&self.connection_capacity),
        )
    }

    #[must_use]
    pub fn protocol_with_events(&self, events: EventSender) -> BlobProtocol {
        BlobProtocol::new(
            self.inner.deref().clone(),
            events,
            Some(Arc::clone(&self.operations)),
            Arc::clone(&self.stream_capacity),
            Arc::clone(&self.connection_capacity),
        )
    }

    /// Builds the Blob handler for an interceptor that acquires an exact
    /// [`CiphertextBlobLease`] before accepting every GET.
    ///
    /// The interceptor owns request-scoped filesystem protection, so the
    /// protocol must not acquire the connection-wide store barrier first.
    #[must_use]
    pub fn protocol_with_managed_admission(&self, events: EventSender) -> BlobProtocol {
        BlobProtocol::new(
            self.inner.deref().clone(),
            events,
            None,
            Arc::clone(&self.stream_capacity),
            Arc::clone(&self.connection_capacity),
        )
    }

    pub async fn ciphertext_status(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<CiphertextBlobStatus, BlobStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        let _status_probe = self.reconciliation_metrics.check();
        #[cfg(any(test, feature = "test-support"))]
        self.reconciliation_metrics.delay().await;
        let _operation = self.operations.read().await;
        let status = self
            .inner
            .blobs()
            .status(Hash::from_bytes(hash.into_bytes()))
            .await
            .map_err(|error| BlobStoreError::upstream("read ciphertext status", error))?;
        Ok(match status {
            BlobStatus::NotFound => CiphertextBlobStatus::Missing,
            BlobStatus::Partial { size } => CiphertextBlobStatus::Partial { size },
            BlobStatus::Complete { size } => CiphertextBlobStatus::Complete { size },
        })
    }

    pub async fn acquire_ciphertext_lease(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<CiphertextBlobLease, BlobStoreError> {
        let operation = Arc::clone(&self.operations).read_owned().await;
        let hash = Hash::from_bytes(hash.into_bytes());
        let inner = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("acquire ciphertext temp tag", error))?;
        Ok(CiphertextBlobLease {
            inner,
            _operation: operation,
        })
    }

    /// ADR 0055 plan slice S23c1, decision 21: leases one scoped
    /// attachment's ciphertext, keyed by [`ContentId`] through
    /// [`ScopedAttachmentPin`]: reject a zero pin or empty size, require the
    /// durable named pin
    /// ([`Self::import_pinned_scoped_attachment_ciphertext`] already wrote
    /// it) to still bind the exact expected hash, require the underlying
    /// blob to be complete at exactly `exact_bytes`, and only then take a
    /// process-local temp-tag lease protecting it from GC for the
    /// duration this lease is held.
    pub async fn acquire_verified_scoped_attachment_lease(
        &self,
        pin: ScopedAttachmentPin,
        exact_bytes: u64,
    ) -> Result<CiphertextBlobLease, BlobStoreError> {
        if pin.content_id.as_bytes() == &[0; 32] || exact_bytes == 0 {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        let operation = Arc::clone(&self.operations).read_owned().await;
        let expected = Hash::from_bytes(pin.hash.into_bytes());
        let named = self
            .inner
            .tags()
            .get(&scoped_attachment_pin_name(pin.content_id))
            .await
            .map_err(|error| BlobStoreError::upstream("read scoped attachment pin", error))?
            .ok_or(BlobStoreError::IncompleteScopedAttachment)?;
        if named.format != BlobFormat::Raw || named.hash != expected {
            return Err(BlobStoreError::ScopedAttachmentPinChanged(pin.content_id));
        }
        match self
            .inner
            .blobs()
            .status(expected)
            .await
            .map_err(|error| BlobStoreError::upstream("verify scoped attachment lease", error))?
        {
            BlobStatus::Complete { size } if size == exact_bytes => {}
            BlobStatus::Complete { .. } => {
                return Err(BlobStoreError::ScopedAttachmentSizeMismatch(pin.content_id));
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteScopedAttachment);
            }
        }
        let inner = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(expected))
            .await
            .map_err(|error| {
                BlobStoreError::upstream("lease scoped attachment ciphertext", error)
            })?;
        Ok(CiphertextBlobLease {
            inner,
            _operation: operation,
        })
    }

    /// Completes one streamed content import (P7 5.6): verifies the stored
    /// bytes, syncs them, then names `content_id`'s persistent pin, the
    /// streaming counterpart of [`Self::import_pinned_ciphertext`]. The
    /// caller holds the physical-blob barrier across this call and its own
    /// durable pin record.
    pub async fn record_streamed_ciphertext(
        &self,
        imported: ImportedCiphertext,
        content_id: ContentId,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.refuse_condemned(imported.hash).await?;
        let hash = Hash::from_bytes(imported.hash.into_bytes());
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("verify streamed content", error))?
        {
            BlobStatus::Complete { .. } => {}
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteDownload);
            }
        }
        self.sync_imported_blob(hash).await?;
        self.pin_hash(content_id, hash).await?;
        Ok(StoredCiphertextBlob {
            hash: imported.hash,
            ciphertext_size: imported.ciphertext_size,
        })
    }

    pub async fn import_pinned_ciphertext(
        &self,
        path: impl AsRef<Path>,
        content_id: ContentId,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
        let _operation = self.operations.read().await;
        let path = path.as_ref();
        let ciphertext_size = std::fs::metadata(path)
            .map_err(|error| BlobStoreError::upstream("read import metadata", error))?
            .len();
        let imported = self
            .inner
            .blobs()
            .add_path(path)
            .temp_tag()
            .await
            .map_err(|error| BlobStoreError::upstream("import ciphertext", error))?;
        if imported.format() != BlobFormat::Raw {
            return Err(BlobStoreError::UnexpectedBlobFormat);
        }
        let hash = imported.hash();
        // E1: the data and outboard are durable before the owner row names the blob.
        self.sync_imported_blob(hash).await?;
        self.pin_hash(content_id, hash).await?;
        Ok(StoredCiphertextBlob {
            hash: CiphertextBlobHash::from_bytes(*hash.as_bytes()),
            ciphertext_size,
        })
    }

    pub async fn download_ciphertext(
        &self,
        endpoint: &Endpoint,
        provider: EndpointAddr,
        content_id: ContentId,
        hash: CiphertextBlobHash,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.begin_download(hash, CONTENT_MAX_CIPHERTEXT_BYTES)
            .await?;
        let connection = crate::peer_protocol::connect_alpn(endpoint, provider, iroh_blobs::ALPN)
            .await
            .map_err(|error| BlobStoreError::upstream("connect provider", error))?;
        let hash = Hash::from_bytes(hash.into_bytes());
        self.inner
            .remote()
            .fetch(connection, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("download ciphertext", error))?;
        let ciphertext_size =
            match self.inner.blobs().status(hash).await.map_err(|error| {
                BlobStoreError::upstream("read downloaded ciphertext status", error)
            })? {
                BlobStatus::Complete { size } => size,
                BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                    return Err(BlobStoreError::IncompleteDownload);
                }
            };
        // E1: a downloaded file is durable before its owner row names it.
        self.sync_imported_blob(hash).await?;
        self.pin_hash(content_id, hash).await?;
        self.finish_download(CiphertextBlobHash::from_bytes(*hash.as_bytes()))
            .await?;
        Ok(StoredCiphertextBlob {
            hash: CiphertextBlobHash::from_bytes(*hash.as_bytes()),
            ciphertext_size,
        })
    }

    /// Plans one exact, bounded raw-blob fetch without creating a durable pin.
    ///
    /// A complete local ciphertext receives a process-only [`TempTag`]. Missing
    /// ciphertext is reduced to the first 64 missing intervals for one
    /// authenticated preflight and Blob GET.
    pub async fn prepare_space_blob_fetch(
        &self,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> Result<SpaceBlobFetchPreparation, BlobStoreError> {
        validate_space_blob_fetch(expected_hash, expected_bytes)?;
        let _operation = self.operations.read().await;
        let hash = Hash::from_bytes(expected_hash.into_bytes());
        let local = self
            .inner
            .remote()
            .local(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("plan Space attachment download", error))?;
        if local.is_complete() {
            return self
                .verified_space_blob_download_owned(expected_hash, expected_bytes)
                .await
                .map(SpaceBlobFetchPreparation::Local);
        }
        let missing = local.missing();
        let (_, ranges) = missing
            .ranges
            .as_single()
            .ok_or(BlobStoreError::UnexpectedBlobFormat)?;
        let bounded = ranges
            & &iroh_blobs::protocol::ChunkRanges::chunks(
                0..expected_bytes.div_ceil(BLAKE3_CHUNK_BYTES),
            );
        let get =
            prepare_space_blob_get(iroh_blobs::protocol::GetRequest::blob_ranges(hash, bounded))
                .map_err(|error| {
                    BlobStoreError::upstream("bound Space attachment download", error)
                })?;
        Ok(SpaceBlobFetchPreparation::Remote(PreparedSpaceBlobFetch {
            get,
            expected_hash,
            expected_bytes,
        }))
    }

    /// Executes exactly the private GET prepared by [`Self::prepare_space_blob_fetch`].
    ///
    /// Completion is checked against the exact raw hash and byte count before a
    /// process-only [`TempTag`] is returned. No durable generic or Space pin is
    /// created here.
    pub async fn execute_space_blob_fetch(
        &self,
        connection: Connection,
        prepared: PreparedSpaceBlobFetch,
    ) -> Result<VerifiedSpaceBlobDownload, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.begin_download(prepared.expected_hash, prepared.expected_bytes)
            .await?;
        let unopened = Arc::new(AtomicBool::new(false));
        let progress = self
            .inner
            .remote()
            .execute_get(
                BoundedGet {
                    connection,
                    expected_bytes: prepared.expected_bytes,
                    unopened: Arc::clone(&unopened),
                },
                prepared.get.into_request(),
            )
            .stream();
        // A failed GET stops its own stream only; the shared connection is
        // not closed because another GET may be using it.
        await_space_blob_get(progress, SPACE_BLOB_GET_IDLE_TIMEOUT)
            .await
            .map_err(|error| broken_if_unopened(error, &unopened))?;
        self.verified_space_blob_download_owned(prepared.expected_hash, prepared.expected_bytes)
            .await
    }

    /// Plans one Space blob fetch as parts of `window_bytes` each
    /// (P-ATTACHMENT-SWARM), so several holders can serve it at once, each
    /// part under its own preflight intent and permit. A complete local
    /// ciphertext is reported as [`SpaceBlobRangesPreparation::Local`], as
    /// [`Self::prepare_space_blob_fetch`] does.
    pub async fn prepare_space_blob_ranges(
        &self,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
        window_bytes: u64,
    ) -> Result<SpaceBlobRangesPreparation, BlobStoreError> {
        validate_space_blob_fetch(expected_hash, expected_bytes)?;
        let _operation = self.operations.read().await;
        let hash = Hash::from_bytes(expected_hash.into_bytes());
        let local = self
            .inner
            .remote()
            .local(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("plan Space attachment ranges", error))?;
        if local.is_complete() {
            return self
                .verified_space_blob_download_owned(expected_hash, expected_bytes)
                .await
                .map(SpaceBlobRangesPreparation::Local);
        }
        let chunk = BLAKE3_CHUNK_BYTES;
        let parts = split_space_blob_get(
            local.missing(),
            expected_bytes.div_ceil(chunk),
            window_bytes.div_ceil(chunk),
        )
        .map_err(|error| BlobStoreError::upstream("split Space attachment download", error))?;
        Ok(SpaceBlobRangesPreparation::Remote(
            parts
                .into_iter()
                .map(|get| PreparedSpaceBlobRange {
                    get,
                    expected_bytes,
                })
                .collect(),
        ))
    }

    /// Plans the next span of a Space file (P7 5.1): at most `span_bytes` and
    /// 64 intervals in file order, skipping the byte ranges `in_flight` so
    /// no two GETs fetch the same bytes. A complete local ciphertext is
    /// [`SpaceBlobSpanPreparation::Local`]; a partial blob whose every
    /// missing byte is in flight is [`SpaceBlobSpanPreparation::Waiting`].
    pub async fn prepare_space_blob_span(
        &self,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
        span_bytes: u64,
        in_flight: &[std::ops::Range<u64>],
    ) -> Result<SpaceBlobSpanPreparation, BlobStoreError> {
        validate_space_blob_fetch(expected_hash, expected_bytes)?;
        let _operation = self.operations.read().await;
        let hash = Hash::from_bytes(expected_hash.into_bytes());
        let local = self
            .inner
            .remote()
            .local(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("plan Space attachment span", error))?;
        if local.is_complete() {
            return self
                .verified_space_blob_download_owned(expected_hash, expected_bytes)
                .await
                .map(SpaceBlobSpanPreparation::Local);
        }
        let missing = local.missing();
        let (_, ranges) = missing
            .ranges
            .as_single()
            .ok_or(BlobStoreError::UnexpectedBlobFormat)?;
        let bounded = ranges
            & &iroh_blobs::protocol::ChunkRanges::chunks(
                0..expected_bytes.div_ceil(BLAKE3_CHUNK_BYTES),
            );
        let mut excluded = iroh_blobs::protocol::ChunkRanges::empty();
        for range in in_flight {
            if range.end <= range.start {
                continue;
            }
            excluded |= iroh_blobs::protocol::ChunkRanges::chunks(
                range.start / BLAKE3_CHUNK_BYTES
                    ..range
                        .end
                        .div_ceil(BLAKE3_CHUNK_BYTES)
                        .min(expected_bytes.div_ceil(BLAKE3_CHUNK_BYTES)),
            );
        }
        let available = bounded - &excluded;
        let Some((selected, ranges)) = crate::space_blob_request::select_space_blob_span(
            &available,
            expected_bytes,
            span_bytes,
        ) else {
            return Ok(SpaceBlobSpanPreparation::Waiting);
        };
        let get = prepare_space_blob_get(iroh_blobs::protocol::GetRequest::blob_ranges(
            hash, selected,
        ))
        .map_err(|error| BlobStoreError::upstream("bound Space attachment span", error))?;
        Ok(SpaceBlobSpanPreparation::Remote(PlannedSpaceBlobSpan {
            range: PreparedSpaceBlobRange {
                get,
                expected_bytes,
            },
            ranges,
        }))
    }

    /// Executes exactly one part planned by [`Self::prepare_space_blob_ranges`].
    /// Iroh verifies every chunk group against the blob's root hash as it
    /// arrives; whether the whole blob is complete is checked once every part
    /// is in, by planning again.
    pub async fn execute_space_blob_range(
        &self,
        connection: Connection,
        range: PreparedSpaceBlobRange,
    ) -> Result<(), BlobStoreError> {
        self.execute_space_blob_range_with_progress(connection, range, |_| {})
            .await
    }

    /// [`Self::execute_space_blob_range`], reporting the GET's verified bytes
    /// to `on_progress` as they arrive, for the swarm's measured-rate steal.
    pub async fn execute_space_blob_range_with_progress(
        &self,
        connection: Connection,
        range: PreparedSpaceBlobRange,
        on_progress: impl FnMut(u64),
    ) -> Result<(), BlobStoreError> {
        self.execute_space_blob_range_inner(
            connection,
            range,
            SPACE_BLOB_GET_IDLE_TIMEOUT,
            on_progress,
        )
        .await
    }

    /// The same GET under a shorter idle timeout, for the pool test that
    /// proves an idle GET closes its own stream and not the connection.
    #[cfg(test)]
    async fn execute_space_blob_range_with_idle_timeout(
        &self,
        connection: Connection,
        range: PreparedSpaceBlobRange,
        idle_timeout: Duration,
    ) -> Result<(), BlobStoreError> {
        self.execute_space_blob_range_inner(connection, range, idle_timeout, |_| {})
            .await
    }

    async fn execute_space_blob_range_inner(
        &self,
        connection: Connection,
        range: PreparedSpaceBlobRange,
        idle_timeout: Duration,
        on_progress: impl FnMut(u64),
    ) -> Result<(), BlobStoreError> {
        let _operation = self.operations.read().await;
        self.begin_download(
            range.get.intent().ciphertext_blob_hash,
            range.expected_bytes,
        )
        .await?;
        let unopened = Arc::new(AtomicBool::new(false));
        let progress = self
            .inner
            .remote()
            .execute_get(
                BoundedGet {
                    connection,
                    expected_bytes: range.expected_bytes,
                    unopened: Arc::clone(&unopened),
                },
                range.get.into_request(),
            )
            .stream();
        // A failed GET stops its own stream only; the shared connection is
        // not closed because another GET may be using it.
        await_space_blob_get_with_progress(progress, idle_timeout, on_progress)
            .await
            .map_err(|error| broken_if_unopened(error, &unopened))
    }

    /// How many verified bytes of `hash` this store holds now: a running
    /// download's progress (test 0.0.1 #10). Only reads the blob's bitfield.
    pub async fn space_blob_local_bytes(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<u64, BlobStoreError> {
        let local = self
            .inner
            .remote()
            .local(HashAndFormat::raw(Hash::from_bytes(hash.into_bytes())))
            .await
            .map_err(|error| {
                BlobStoreError::upstream("read attachment download progress", error)
            })?;
        Ok(local.local_bytes())
    }

    /// How many verified bytes of a partial `hash` a download of `expected_bytes` may count on
    /// finding here while it runs: its resume lease is renewed first, so no collection takes
    /// them meanwhile. 0 when none can be relied on: nothing is stored, the stored bytes are
    /// condemned or unchecked, or the store could not say.
    pub async fn resume_space_blob(&self, hash: CiphertextBlobHash, expected_bytes: u64) -> u64 {
        let _operation = self.operations.read().await;
        let held: Result<u64, BlobStoreError> = async {
            self.refuse_condemned(hash).await?;
            if self.space_blob_local_bytes(hash).await? == 0 {
                return Ok(0);
            }
            self.begin_download(hash, expected_bytes).await?;
            self.space_blob_local_bytes(hash).await
        }
        .await;
        held.unwrap_or_else(|error| {
            tracing::debug!(
                ?error,
                "a partial download's progress could not be relied on"
            );
            0
        })
    }

    /// What a Space file fetch the person cancelled leaves of `hash`: a
    /// partial ciphertext's resume lease ends now, and the partial itself is
    /// collected at once unless a pin names its hash or a transfer still uses
    /// the store. A complete blob is never touched. `true` when a partial was
    /// removed; one left behind waits for the ordinary content collection.
    pub async fn discard_partial_space_blob(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<bool, BlobStoreError> {
        let raw = Hash::from_bytes(hash.into_bytes());
        let partial = |status: BlobStatus| matches!(status, BlobStatus::Partial { .. });
        {
            let _operation = self.operations.read().await;
            let status = self.inner.blobs().status(raw).await.map_err(|error| {
                BlobStoreError::upstream("read cancelled download status", error)
            })?;
            if !partial(status) {
                return Ok(false);
            }
            self.finish_download(hash).await?;
        }
        let exclusive = match self.exclusive_for_collection().await {
            Ok(exclusive) => exclusive,
            Err(BlobStoreError::GcContentInUse) => return Ok(false),
            Err(error) => return Err(error),
        };
        let status =
            self.inner.blobs().status(raw).await.map_err(|error| {
                BlobStoreError::upstream("read cancelled download status", error)
            })?;
        if !partial(status)
            || self
                .list_content_pins_owned()
                .await?
                .iter()
                .any(|pin| pin.hash == hash)
            || self
                .list_scoped_attachment_pins_owned()
                .await?
                .iter()
                .any(|pin| pin.hash == hash)
        {
            return Ok(false);
        }
        let store = self.clone();
        let collected =
            tokio::spawn(async move { store.collect_exact_owned(hash, None, exclusive).await })
                .await
                .map_err(BlobStoreError::GcTaskJoin)?;
        match collected {
            Ok(_) => Ok(true),
            // A fetch of the same blob began again meanwhile.
            Err(BlobStoreError::GcContentInUse) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Imports and pins one scoped ATTACHMENT channel object's ciphertext
    /// (ADR 0055 plan slice S23b2, decision 21) in an
    /// import-then-verify-then-pin shape: import through `add_path`/`temp_tag`
    /// (so the blob is protected from the moment it is known, even before
    /// this pin is durably named), then reject a size or hash that does not
    /// match what the caller -- which has already streamed and hashed this
    /// exact ciphertext -- expects, before naming a persistent pin at all.
    /// Keyed by `content_id` rather than an attachment id: see
    /// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`'s own doc
    /// comment (hub-store is not a dependency of this crate, so this is
    /// prose, not a doc link) for why this object's [`ContentId`] is the
    /// right identity to pin custody by.
    pub async fn import_pinned_scoped_attachment_ciphertext(
        &self,
        path: impl AsRef<Path>,
        content_id: ContentId,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
        let staged = self
            .import_staged_scoped_attachment_ciphertext(
                path,
                content_id,
                expected_hash,
                expected_bytes,
            )
            .await?;
        self.install_verified_scoped_attachment_pin(
            &staged,
            ScopedAttachmentPin {
                content_id,
                hash: expected_hash,
            },
        )
        .await?;
        Ok(staged.stored())
    }

    /// Starts a streaming scoped-attachment import (P7 5.6): the caller
    /// encrypts straight into the returned [`CiphertextSink`] on a blocking
    /// thread while [`CiphertextImport::complete`] consumes it. No staging
    /// file and no second ciphertext pass exist.
    pub fn stream_scoped_attachment_import(
        &self,
        content_id: ContentId,
    ) -> Result<(CiphertextSink, CiphertextImport), BlobStoreError> {
        if content_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        self.stream_ciphertext_import()
    }

    /// Starts a streaming raw ciphertext import (P7 5.6): the caller encrypts
    /// straight into the returned [`CiphertextSink`] on a blocking thread
    /// while [`CiphertextImport::complete`] consumes it. No staging file and
    /// no second ciphertext pass exist; the ciphertext hash comes from the
    /// import itself.
    pub fn stream_ciphertext_import(
        &self,
    ) -> Result<(CiphertextSink, CiphertextImport), BlobStoreError> {
        let (sender, receiver) = tokio::sync::mpsc::channel(8);
        let store = self.clone();
        let task = tokio::spawn(async move {
            let _operation = store.operations.read().await;
            let blobs = store.inner.blobs().clone();
            let progress = blobs
                .add_stream(ImportChannel {
                    receiver: Mutex::new(receiver),
                })
                .await;
            let temp_tag = progress.temp_tag().await.map_err(|error| {
                BlobStoreError::upstream("stream scoped attachment import", error)
            })?;
            if temp_tag.format() != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedBlobFormat);
            }
            let hash = temp_tag.hash();
            let ciphertext_size = match blobs.status(hash).await.map_err(|error| {
                BlobStoreError::upstream("verify streamed attachment import", error)
            })? {
                BlobStatus::Complete { size } => size,
                BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                    return Err(BlobStoreError::IncompleteScopedAttachment);
                }
            };
            Ok(ImportedCiphertext {
                hash: CiphertextBlobHash::from_bytes(*hash.as_bytes()),
                ciphertext_size,
                temp_tag,
            })
        });
        Ok((
            CiphertextSink {
                sender: Some(sender),
            },
            CiphertextImport { task: Some(task) },
        ))
    }

    /// Verifies, syncs and journals one streamed import before the caller
    /// records its owner (P7 5.6), returning the same verified handle every
    /// other import path does.
    pub async fn record_streamed_scoped_attachment(
        &self,
        imported: ImportedCiphertext,
        content_id: ContentId,
        expected_bytes: u64,
    ) -> Result<VerifiedSpaceBlobDownload, BlobStoreError> {
        if content_id.as_bytes() == &[0; 32] || expected_bytes == 0 {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        self.refuse_condemned(imported.hash).await?;
        if imported.ciphertext_size != expected_bytes {
            return Err(BlobStoreError::ScopedAttachmentSizeMismatch(content_id));
        }
        match self
            .inner
            .blobs()
            .status(Hash::from_bytes(imported.hash.into_bytes()))
            .await
            .map_err(|error| BlobStoreError::upstream("verify streamed attachment", error))?
        {
            BlobStatus::Complete { size } if size == expected_bytes => {}
            BlobStatus::Complete { .. } => {
                return Err(BlobStoreError::ScopedAttachmentSizeMismatch(content_id));
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteScopedAttachment);
            }
        }
        let _operation = self.operations.read().await;
        self.sync_imported_blob(Hash::from_bytes(imported.hash.into_bytes()))
            .await?;
        self.pin_journal.record_blob(imported.hash).await?;
        self.finish_download(imported.hash).await?;
        Ok(VerifiedSpaceBlobDownload {
            stored: StoredCiphertextBlob {
                hash: imported.hash,
                ciphertext_size: imported.ciphertext_size,
            },
            _temp_tag: imported.temp_tag,
        })
    }

    /// Unsigned staging holds only an exact verified TempTag. Abandonment
    /// releases it without an async destructor or a permanent named pin.
    pub async fn import_staged_scoped_attachment_ciphertext(
        &self,
        path: impl AsRef<Path>,
        content_id: ContentId,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> Result<VerifiedSpaceBlobDownload, BlobStoreError> {
        if content_id.as_bytes() == &[0; 32] || expected_bytes == 0 {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        self.refuse_condemned(expected_hash).await?;
        // Shared: an import names no pin, and a collection cannot run while
        // this holds its share.
        let _operation = self.operations.read().await;
        let path = path.as_ref();
        let ciphertext_size = std::fs::metadata(path)
            .map_err(|error| {
                BlobStoreError::upstream("read scoped attachment import metadata", error)
            })?
            .len();
        if ciphertext_size != expected_bytes {
            return Err(BlobStoreError::ScopedAttachmentSizeMismatch(content_id));
        }
        let imported = self
            .inner
            .blobs()
            .add_path(path)
            .temp_tag()
            .await
            .map_err(|error| {
                BlobStoreError::upstream("import scoped attachment ciphertext", error)
            })?;
        if imported.format() != BlobFormat::Raw {
            return Err(BlobStoreError::UnexpectedBlobFormat);
        }
        let hash = imported.hash();
        if hash.as_bytes() != expected_hash.as_bytes() {
            return Err(BlobStoreError::ScopedAttachmentHashMismatch(content_id));
        }
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("verify scoped attachment import", error))?
        {
            BlobStatus::Complete { size } if size == expected_bytes => {}
            BlobStatus::Complete { .. } => {
                return Err(BlobStoreError::ScopedAttachmentSizeMismatch(content_id));
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteScopedAttachment);
            }
        }
        // E1: the staged bytes are durable before the caller's owner row or message commits.
        self.sync_imported_blob(hash).await?;
        self.pin_journal.record_blob(expected_hash).await?;
        self.finish_download(expected_hash).await?;
        Ok(VerifiedSpaceBlobDownload {
            stored: StoredCiphertextBlob {
                hash: expected_hash,
                ciphertext_size,
            },
            _temp_tag: imported,
        })
    }

    /// ADR 0055 plan slice S23c2b, decision 21: installs the persistent
    /// scoped-attachment pin for one attachment downloaded from a peer, keyed
    /// by [`ContentId`] through [`ScopedAttachmentPin`]: re-verifies the
    /// downloaded blob is still complete at exactly its own recorded size
    /// before naming the pin, and returns
    /// [`SpaceAttachmentPinInstall::Existing`] rather than erroring if a
    /// matching pin already exists (a fetch use case that races itself, or
    /// resumes after a partial failure, must be able to call this again for
    /// the same content without it becoming a hard error).
    ///
    /// Callers hold their own app-level physical-blob barrier until the
    /// matching durable `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`
    /// owner is committed -- a crash before that commit leaves only an
    /// orphan pin, which [`Self::collect_exact_physical_blob`]'s generic sweep
    /// reclaims.
    pub async fn install_verified_scoped_attachment_pin(
        &self,
        verified: &VerifiedSpaceBlobDownload,
        pin: ScopedAttachmentPin,
    ) -> Result<SpaceAttachmentPinInstall, BlobStoreError> {
        let stored = verified.stored;
        if pin.content_id.as_bytes() == &[0; 32] || pin.hash != stored.hash {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        self.refuse_condemned(pin.hash).await?;
        // A share of `operations` (no collection runs meanwhile) and the pin
        // lock: an install never waits for a serve or a transfer to end.
        let _operation = self.operations.read().await;
        let _pins = self.pin_writes.lock().await;
        let hash = Hash::from_bytes(stored.hash.into_bytes());
        match self.inner.blobs().status(hash).await.map_err(|error| {
            BlobStoreError::upstream("reverify scoped attachment download", error)
        })? {
            BlobStatus::Complete { size } if size == stored.ciphertext_size => {}
            BlobStatus::Complete { size } => {
                return Err(BlobStoreError::SpaceBlobFetchSizeMismatch {
                    expected: stored.ciphertext_size,
                    actual: size,
                });
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteDownload);
            }
        }
        let name = scoped_attachment_pin_name(pin.content_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read scoped attachment pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::ScopedAttachmentPinConflict(pin.content_id));
            }
            self.after_scoped_change(pin, Some(stored.ciphertext_size))?;
            return Ok(SpaceAttachmentPinInstall::Existing);
        }
        self.before_scoped_change(pin)?;
        self.inner
            .tags()
            .set(name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write scoped attachment pin", error))?;
        self.persist_pins().await?;
        self.after_scoped_change(pin, Some(stored.ciphertext_size))?;
        Ok(SpaceAttachmentPinInstall::Inserted)
    }

    /// Test round 1, T29h: installs the persistent content pin for one DM
    /// file downloaded from its sender, keyed by `content_id` -- the
    /// generic-content counterpart of
    /// [`Self::install_verified_scoped_attachment_pin`], with the same shape:
    /// re-verify the download is still complete at exactly its recorded size,
    /// then name the pin, returning `false` rather than erroring when the
    /// identical pin already exists. Callers hold their own app-level
    /// physical-blob barrier until the matching durable content pin record is
    /// committed, so reconciliation never sees the pin alone.
    pub async fn install_verified_content_pin(
        &self,
        verified: &VerifiedSpaceBlobDownload,
        content_id: ContentId,
    ) -> Result<bool, BlobStoreError> {
        let stored = verified.stored;
        if content_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidContentPin);
        }
        // As `install_verified_scoped_attachment_pin`: never waits for a serve.
        let _operation = self.operations.read().await;
        let _pins = self.pin_writes.lock().await;
        let hash = Hash::from_bytes(stored.hash.into_bytes());
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("reverify downloaded content", error))?
        {
            BlobStatus::Complete { size } if size == stored.ciphertext_size => {}
            BlobStatus::Complete { size } => {
                return Err(BlobStoreError::SpaceBlobFetchSizeMismatch {
                    expected: stored.ciphertext_size,
                    actual: size,
                });
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteDownload);
            }
        }
        let name = content_pin_name(content_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read content pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::ContentPinConflict(content_id));
            }
            return Ok(false);
        }
        self.before_pin_change(ContentPin {
            content_id,
            hash: stored.hash,
        })
        .await?;
        self.inner
            .tags()
            .set(name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write content pin", error))?;
        self.persist_pins().await?;
        self.pin_journal
            .installed(content_id, Some(stored.hash))
            .await?;
        Ok(true)
    }

    pub async fn export_ciphertext(
        &self,
        hash: CiphertextBlobHash,
        target: impl AsRef<Path>,
    ) -> Result<u64, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.inner
            .blobs()
            .export(Hash::from_bytes(hash.into_bytes()), target)
            .await
            .map_err(|error| BlobStoreError::upstream("export ciphertext", error))
    }

    pub async fn open_verified_ciphertext(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<(StoredCiphertextBlob, CiphertextBlobReader), BlobStoreError> {
        let lease = self.acquire_ciphertext_lease(hash).await?;
        let hash = Hash::from_bytes(hash.into_bytes());
        let ciphertext_size = match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("read ciphertext status", error))?
        {
            BlobStatus::Complete { size } => size,
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteDownload);
            }
        };
        Ok((
            StoredCiphertextBlob {
                hash: CiphertextBlobHash::from_bytes(*hash.as_bytes()),
                ciphertext_size,
            },
            CiphertextBlobReader {
                inner: self.inner.blobs().reader(hash),
                _lease: lease,
            },
        ))
    }

    pub async fn unpin(&self, content_id: ContentId) -> Result<bool, BlobStoreError> {
        let _operation = self.operations.read().await;
        let _pins = self.pin_writes.lock().await;
        let Some(pin) = self.content_pin(content_id).await? else {
            return Ok(false);
        };
        self.before_pin_change(pin).await?;
        let removed = self
            .inner
            .tags()
            .delete(content_pin_name(content_id))
            .await
            .map_err(|e| BlobStoreError::upstream("remove content pin", e))?;
        self.persist_pins().await?;
        self.pin_journal.installed(content_id, None).await?;
        Ok(removed != 0)
    }

    pub async fn list_content_pins(&self) -> Result<Vec<ContentPin>, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.list_content_pins_owned().await
    }

    /// ADR 0055 plan slice S23c2b, decision 21: a scoped attachment
    /// fetch use case that installs
    /// [`Self::install_verified_scoped_attachment_pin`]'s pin and then fails a
    /// later step (recording durable ownership in
    /// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`) calls this to
    /// roll the pin back alone.
    pub async fn remove_scoped_attachment_pin_if_hash(
        &self,
        pin: ScopedAttachmentPin,
    ) -> Result<bool, BlobStoreError> {
        if pin.content_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        let _operation = self.operations.read().await;
        let _pins = self.pin_writes.lock().await;
        self.remove_scoped_attachment_pin_if_hash_owned(pin).await
    }

    pub async fn list_ciphertext_hashes(&self) -> Result<Vec<CiphertextBlobHash>, BlobStoreError> {
        let _operation = self.operations.read().await;
        let stream = self
            .inner
            .blobs()
            .list()
            .stream()
            .await
            .map_err(|error| BlobStoreError::upstream("list ciphertext blobs", error))?;
        tokio::pin!(stream);
        let mut hashes = Vec::new();
        while let Some(item) = stream.next().await {
            let hash =
                item.map_err(|error| BlobStoreError::upstream("read ciphertext blob", error))?;
            hashes.push(CiphertextBlobHash::from_bytes(*hash.as_bytes()));
        }
        Ok(hashes)
    }

    pub async fn remove_content_pin_if_hash(
        &self,
        pin: ContentPin,
    ) -> Result<bool, BlobStoreError> {
        let _operation = self.operations.read().await;
        let _pins = self.pin_writes.lock().await;
        self.remove_content_pin_if_hash_owned(pin).await
    }

    async fn remove_content_pin_if_hash_owned(
        &self,
        pin: ContentPin,
    ) -> Result<bool, BlobStoreError> {
        let name = content_pin_name(pin.content_id);
        let Some(current) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read content pin", error))?
        else {
            return Ok(false);
        };
        if current.format != BlobFormat::Raw
            || CiphertextBlobHash::from_bytes(*current.hash.as_bytes()) != pin.hash
        {
            return Err(BlobStoreError::ContentPinChanged(pin.content_id));
        }
        self.before_pin_change(pin).await?;
        let removed = self
            .inner
            .tags()
            .delete(name)
            .await
            .map_err(|error| BlobStoreError::upstream("remove content pin", error))?;
        self.persist_pins().await?;
        self.pin_journal.installed(pin.content_id, None).await?;
        Ok(removed != 0)
    }

    pub async fn physical_pins_for_hash(
        &self,
        target: PhysicalBlobHash,
    ) -> Result<Vec<PhysicalBlobPin>, BlobStoreError> {
        let _operation = self.operations.read().await;
        let mut pins = Vec::new();
        for pin in self.list_content_pins_owned().await? {
            if pin.hash.as_bytes() == target.as_bytes() {
                pins.push(PhysicalBlobPin::Content(pin.content_id));
            }
        }
        for pin in self.list_scoped_attachment_pins_owned().await? {
            if pin.hash.as_bytes() == target.as_bytes() {
                pins.push(PhysicalBlobPin::ScopedAttachment(pin.content_id));
            }
        }
        pins.sort_unstable();
        if pins.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(BlobStoreError::DuplicatePhysicalPin);
        }
        Ok(pins)
    }

    #[cfg(test)]
    pub(crate) async fn collect_exact_unpinned_ciphertext(
        &self,
        target: CiphertextBlobHash,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
        let exclusive = self.exclusive_for_collection().await?;
        let store = self.clone();
        tokio::spawn(async move { store.collect_exact_owned(target, None, exclusive).await })
            .await
            .map_err(BlobStoreError::GcTaskJoin)?
    }

    pub async fn collect_exact_physical_blob(
        &self,
        target: PhysicalBlobHash,
        expected_pins: Vec<PhysicalBlobPin>,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
        let mut unique = HashSet::with_capacity(expected_pins.len());
        if expected_pins.iter().any(|pin| !unique.insert(*pin)) {
            return Err(BlobStoreError::DuplicatePhysicalPin);
        }
        let exclusive = self.exclusive_for_collection().await?;
        let store = self.clone();
        tokio::spawn(async move {
            store
                .collect_exact_physical_owned(target, expected_pins, exclusive)
                .await
        })
        .await
        .map_err(BlobStoreError::GcTaskJoin)?
    }

    /// Exclusive access for one collection, polled for rather than queued for
    /// (see [`COLLECTION_EXCLUSIVE_WAIT`]); [`BlobStoreError::GcContentInUse`]
    /// when reads stay in flight past it.
    async fn exclusive_for_collection(
        &self,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>, BlobStoreError> {
        let deadline = tokio::time::Instant::now() + COLLECTION_EXCLUSIVE_WAIT;
        loop {
            if let Ok(exclusive) = Arc::clone(&self.operations).try_write_owned() {
                return Ok(exclusive);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(BlobStoreError::GcContentInUse);
            }
            tokio::time::sleep(COLLECTION_EXCLUSIVE_POLL).await;
        }
    }

    async fn collect_exact_physical_owned(
        &self,
        target: PhysicalBlobHash,
        expected_pins: Vec<PhysicalBlobPin>,
        exclusive: tokio::sync::OwnedRwLockWriteGuard<()>,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
        let hash = CiphertextBlobHash::from_bytes(*target.as_bytes());
        if self
            .download_lease(hash)
            .await?
            .is_some_and(|(_, until)| until > hub_core::time::unix_now_ms_saturating())
        {
            return Err(BlobStoreError::GcContentInUse);
        }
        let expected = expected_pins.iter().copied().collect::<HashSet<_>>();
        for pin in self.list_content_pins_owned().await? {
            let physical_pin = PhysicalBlobPin::Content(pin.content_id);
            if expected.contains(&physical_pin) {
                if pin.hash.as_bytes() != target.as_bytes() {
                    return Err(BlobStoreError::ContentPinChanged(pin.content_id));
                }
            } else if pin.hash.as_bytes() == target.as_bytes() {
                return Err(BlobStoreError::PhysicalPinSetIncomplete);
            }
        }
        for pin in self.list_scoped_attachment_pins_owned().await? {
            let physical_pin = PhysicalBlobPin::ScopedAttachment(pin.content_id);
            if expected.contains(&physical_pin) {
                if pin.hash.as_bytes() != target.as_bytes() {
                    return Err(BlobStoreError::ScopedAttachmentPinChanged(pin.content_id));
                }
            } else if pin.hash.as_bytes() == target.as_bytes() {
                return Err(BlobStoreError::PhysicalPinSetIncomplete);
            }
        }
        for pin in expected_pins {
            match pin {
                PhysicalBlobPin::Content(content_id) => {
                    self.remove_content_pin_if_hash_owned(ContentPin {
                        content_id,
                        hash: CiphertextBlobHash::from_bytes(target.into_bytes()),
                    })
                    .await?;
                }
                PhysicalBlobPin::ScopedAttachment(content_id) => {
                    self.remove_scoped_attachment_pin_if_hash_owned(ScopedAttachmentPin {
                        content_id,
                        hash: CiphertextBlobHash::from_bytes(target.into_bytes()),
                    })
                    .await?;
                }
            }
        }
        self.collect_exact_owned(
            CiphertextBlobHash::from_bytes(target.into_bytes()),
            None,
            exclusive,
        )
        .await
    }

    async fn collect_exact_owned(
        &self,
        target: CiphertextBlobHash,
        expected_pin: Option<ContentPin>,
        exclusive: tokio::sync::OwnedRwLockWriteGuard<()>,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
        if self
            .download_lease(target)
            .await?
            .is_some_and(|(_, until)| until > hub_core::time::unix_now_ms_saturating())
        {
            return Err(BlobStoreError::GcContentInUse);
        }
        if let Some(pin) = expected_pin {
            self.remove_content_pin_if_hash_owned(pin).await?;
        }
        let target = Hash::from_bytes(target.into_bytes());
        let stream = self
            .inner
            .blobs()
            .list()
            .stream()
            .await
            .map_err(|error| BlobStoreError::upstream("list blobs for collection", error))?;
        tokio::pin!(stream);
        let mut protected = HashSet::new();
        while let Some(item) = stream.next().await {
            let hash =
                item.map_err(|error| BlobStoreError::upstream("read blob for collection", error))?;
            if hash == target {
                continue;
            }
            protected.insert(hash);
        }
        let exclusive = match self.gc.collect(protected, exclusive).await {
            Ok(exclusive) => exclusive,
            Err(BlobGcControllerError::Busy) => return Err(BlobStoreError::GcBusy),
            Err(BlobGcControllerError::Poisoned) => return Err(BlobStoreError::GcPoisoned),
            Err(BlobGcControllerError::Indeterminate) => {
                return Err(BlobStoreError::GcIndeterminate);
            }
        };
        match self.inner.blobs().status(target).await {
            Ok(BlobStatus::NotFound) => Ok(CiphertextGcGuard {
                _exclusive: exclusive,
            }),
            Ok(BlobStatus::Partial { .. } | BlobStatus::Complete { .. }) => {
                Err(BlobStoreError::GcTargetStillPresent)
            }
            Err(error) => Err(BlobStoreError::upstream(
                "verify collected ciphertext",
                error,
            )),
        }
    }

    /// Shuts the store's database down and ends its GC loop, so the store's own runtime and
    /// its threads go once the last handle to the store is dropped.
    pub async fn shutdown(&self) -> Result<(), BlobStoreError> {
        self.inner
            .shutdown()
            .await
            .map_err(|error| BlobStoreError::upstream("shutdown", error))?;
        self.gc.close();
        self.pin_journal.close_clean().await
    }

    async fn verified_space_blob_download_owned(
        &self,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> Result<VerifiedSpaceBlobDownload, BlobStoreError> {
        self.refuse_condemned(expected_hash).await?;
        let hash = Hash::from_bytes(expected_hash.into_bytes());
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("verify Space attachment download", error))?
        {
            BlobStatus::Complete { size } if size == expected_bytes => {}
            BlobStatus::Complete { size } => {
                return Err(BlobStoreError::SpaceBlobFetchSizeMismatch {
                    expected: expected_bytes,
                    actual: size,
                });
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteDownload);
            }
        }
        let temp_tag = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("tag verified Space attachment", error))?;
        // E1: the durability sync and the journal record wait for the
        // persist step ([`Self::finish_verified_space_blob`]), outside the
        // plan deadline (G-08).
        Ok(VerifiedSpaceBlobDownload {
            stored: StoredCiphertextBlob {
                hash: expected_hash,
                ciphertext_size: expected_bytes,
            },
            _temp_tag: temp_tag,
        })
    }

    /// E1/G-08: makes one complete, verified Space or DM download durable and
    /// journals it before an owner row or message names it. A caller runs this
    /// at its persist step, outside the plan deadline; a command that outlives
    /// the persist deadline ends before any owner is committed.
    pub async fn finish_verified_space_blob(
        &self,
        verified: &VerifiedSpaceBlobDownload,
    ) -> Result<(), BlobStoreError> {
        let hash = Hash::from_bytes(verified.stored.hash.into_bytes());
        self.sync_imported_blob(hash).await?;
        self.pin_journal.record_blob(verified.stored.hash).await?;
        Ok(())
    }

    /// E1: flushes an imported blob's data file and outboard to disk. Iroh Blobs writes them
    /// through its own actor and does not sync them, so a crash can leave a durable owner row
    /// naming bytes the disk never received. Small blobs are inlined in the store's own
    /// database and have no file, which is already durable by the time import returns.
    async fn sync_imported_blob(&self, hash: Hash) -> Result<(), BlobStoreError> {
        let data = self.paths.data_path(&hash);
        let outboard = self.paths.outboard_path(&hash);
        let synced = tokio::task::spawn_blocking(move || sync_files(&[data, outboard]))
            .await
            .map_err(|error| BlobStoreError::upstream("sync imported blob task", error))?
            .map_err(|error| BlobStoreError::upstream("sync imported blob", error))?;
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = synced;
        #[cfg(any(test, feature = "test-support"))]
        self.import_syncs
            .fetch_add(synced, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }

    /// F7: refuses to name a blob the unclean-start check condemned or could not check.
    async fn refuse_condemned(&self, hash: CiphertextBlobHash) -> Result<(), BlobStoreError> {
        if self.pin_journal.is_bad(hash).await? || self.pin_journal.is_unverified(hash) {
            return Err(BlobStoreError::CorruptStoredBlob(hash));
        }
        Ok(())
    }

    /// E1/F7: after an unclean start, verifies every blob the last session left unacknowledged
    /// against its stored bytes, condemns the ones that fail and collects them. One hash's
    /// read or status failure never stops the rest; its rows stay for the next start.
    async fn verify_unclean_imports(&self) -> Result<(), BlobStoreError> {
        for hash in self.pin_journal.unacknowledged_hashes().await? {
            let verdict = match self.unclean_import_verdict(hash).await {
                Ok(verdict) => verdict,
                Err(error) => {
                    // No verdict means the bytes may be corrupt: refuse new pins this session
                    // instead of leaving the hash pinnable.
                    self.pin_journal.mark_unverified(hash);
                    tracing::warn!(
                        ?hash,
                        ?error,
                        "content store: an unacknowledged import could not be checked"
                    );
                    continue;
                }
            };
            match verdict {
                UncleanImportVerdict::Verified | UncleanImportVerdict::Partial => {
                    self.pin_journal.clear_unverified(hash);
                }
                UncleanImportVerdict::Failed => {
                    if let Err(error) = self.drop_unclean_import(hash, true).await {
                        self.pin_journal.mark_unverified(hash);
                        tracing::warn!(
                            ?hash,
                            ?error,
                            "content store: a failed unacknowledged import could not be dropped"
                        );
                        continue;
                    }
                    self.pin_journal.clear_unverified(hash);
                    tracing::warn!(
                        hash = ?hash,
                        "content store: an unacknowledged import failed its hash check and is condemned"
                    );
                }
                // F7: a download that never stored a byte has nothing to condemn. Drop its
                // pins and rows so the hash can be downloaded cleanly later.
                UncleanImportVerdict::Absent => {
                    if let Err(error) = self.drop_unclean_import(hash, false).await {
                        self.pin_journal.mark_unverified(hash);
                        tracing::warn!(
                            ?hash,
                            ?error,
                            "content store: an absent unacknowledged import could not be dropped"
                        );
                    } else {
                        self.pin_journal.clear_unverified(hash);
                    }
                }
            }
        }
        Ok(())
    }

    async fn unclean_import_verdict(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<UncleanImportVerdict, BlobStoreError> {
        let raw = Hash::from_bytes(hash.into_bytes());
        match self
            .inner
            .blobs()
            .status(raw)
            .await
            .map_err(|error| BlobStoreError::upstream("check unclean import", error))?
        {
            BlobStatus::Complete { .. } => {
                if self.stored_blob_matches(raw).await? {
                    Ok(UncleanImportVerdict::Verified)
                } else {
                    Ok(UncleanImportVerdict::Failed)
                }
            }
            // A partial download is a resume, not an import that failed.
            BlobStatus::Partial { .. } => Ok(UncleanImportVerdict::Partial),
            // A download that never stored a byte is absent, not corrupt.
            BlobStatus::NotFound => Ok(UncleanImportVerdict::Absent),
        }
    }

    async fn drop_unclean_import(
        &self,
        hash: CiphertextBlobHash,
        condemn: bool,
    ) -> Result<(), BlobStoreError> {
        // F7: read the pins from the blob store's tags as well as the journal index, so a
        // stray tag a crash left out of the journal is dropped too.
        let mut content_ids: HashSet<ContentId> = self
            .pin_journal
            .content_ids_for_hash(hash)
            .await?
            .into_iter()
            .collect();
        for pin in self.list_content_pins_for_hash_owned(hash).await? {
            content_ids.insert(pin.content_id);
        }
        for content_id in content_ids {
            match self
                .remove_content_pin_if_hash(ContentPin { content_id, hash })
                .await
            {
                Ok(_) | Err(BlobStoreError::ContentPinChanged(_)) => {}
                Err(error) => return Err(error),
            }
        }
        for pin in self.list_scoped_attachment_pins_owned().await? {
            if pin.hash == hash {
                match self.remove_scoped_attachment_pin_if_hash(pin).await {
                    Ok(_) | Err(BlobStoreError::ScopedAttachmentPinChanged(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        self.pin_journal
            .forget_unacknowledged_blob(hash, condemn)
            .await
    }

    /// F7: whether any condemned hash still waits for collection.
    pub async fn has_condemned_blobs(&self) -> Result<bool, BlobStoreError> {
        Ok(!self.pin_journal.bad_page(None).await?.0.is_empty())
    }

    /// F7: collects every condemned hash, a page at a time. A hash is cleared only when its
    /// bytes are really gone; any collection error keeps the row and is retried by the
    /// content reconciliation worker every ten minutes while a row remains.
    pub async fn collect_condemned_blobs(&self) -> Result<(), BlobStoreError> {
        let mut after = None;
        loop {
            let (page, next) = self.pin_journal.bad_page(after).await?;
            for hash in page {
                let exclusive = Arc::clone(&self.operations).write_owned().await;
                match self.collect_exact_owned(hash, None, exclusive).await {
                    Ok(_) => {
                        self.pin_journal.clear_bad(hash).await?;
                    }
                    Err(error) => {
                        tracing::warn!(
                            ?hash,
                            ?error,
                            "content store: a condemned blob is kept until a later start"
                        );
                    }
                }
            }
            match next {
                Some(next) => after = Some(next),
                None => return Ok(()),
            }
        }
    }

    /// Whether the bytes this store holds for `hash` still hash to it. File-backed blobs are
    /// read from their data file; an inlined one is read through the store.
    async fn stored_blob_matches(&self, hash: Hash) -> Result<bool, BlobStoreError> {
        let data = self.paths.data_path(&hash);
        if data.exists() {
            let expected = *hash.as_bytes();
            return tokio::task::spawn_blocking(move || {
                hash_file(&data).map(|found| found == expected)
            })
            .await
            .map_err(|error| BlobStoreError::upstream("hash unclean import task", error))?
            .map_err(|error| BlobStoreError::upstream("hash unclean import", error));
        }
        let mut reader = self.inner.blobs().reader(hash);
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let read = tokio::io::AsyncReadExt::read(&mut reader, &mut buffer)
                .await
                .map_err(|error| BlobStoreError::upstream("read unclean import", error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(hasher.finalize().as_bytes() == hash.as_bytes())
    }

    /// Callers hold a share of `operations`.
    async fn pin_hash(&self, content_id: ContentId, hash: Hash) -> Result<(), BlobStoreError> {
        self.refuse_condemned(CiphertextBlobHash::from_bytes(*hash.as_bytes()))
            .await?;
        let _pins = self.pin_writes.lock().await;
        let pin_name = content_pin_name(content_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&pin_name)
            .await
            .map_err(|error| BlobStoreError::upstream("read content pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                self.pin_journal
                    .record_blob(CiphertextBlobHash::from_bytes(*hash.as_bytes()))
                    .await?;
                return Err(BlobStoreError::ContentPinConflict(content_id));
            }
            return Ok(());
        }
        let physical_hash = CiphertextBlobHash::from_bytes(*hash.as_bytes());
        self.before_pin_change(ContentPin {
            content_id,
            hash: physical_hash,
        })
        .await?;
        self.inner
            .tags()
            .set(pin_name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write content pin", error))?;
        self.persist_pins().await?;
        self.pin_journal
            .installed(content_id, Some(physical_hash))
            .await
    }

    /// SW-22: Iroh Blobs answers a tag write before the write batch holding
    /// it commits (up to a second later, waiting for more writes), so a pin
    /// that only `set` returned can be lost to a crash after the caller
    /// recorded it durably. This ends the batch and waits for its commit, so
    /// a pin is on disk before anyone records it (data before metadata): a
    /// crash leaves at most a pin without its record, which reconciliation
    /// reclaims.
    async fn persist_pins(&self) -> Result<(), BlobStoreError> {
        self.inner
            .sync_db()
            .await
            .map_err(|error| BlobStoreError::upstream("persist pin", error))
    }

    /// Names `content_id`'s pin on `hash` again, for reconciliation's repair
    /// of a durable pin record whose blob-store pin a crash lost while the
    /// blob itself is complete. The caller checked the blob.
    pub async fn restore_content_pin(
        &self,
        content_id: ContentId,
        hash: CiphertextBlobHash,
    ) -> Result<(), BlobStoreError> {
        if content_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidContentPin);
        }
        self.refuse_condemned(hash).await?;
        let _operation = self.operations.read().await;
        self.pin_hash(content_id, Hash::from_bytes(hash.into_bytes()))
            .await
    }

    /// ADR 0055 plan slice S23b2. Expects the caller already holds
    /// `self.operations`'s write guard -- both
    /// [`Self::remove_scoped_attachment_pin_if_hash`] (ADR 0055 plan slice
    /// S23c2b, a fetch use case rolling back its own failed pin install) and
    /// [`Self::collect_exact_physical_owned`]'s own generic per-pin removal
    /// loop already do, so this stays private.
    async fn remove_scoped_attachment_pin_if_hash_owned(
        &self,
        pin: ScopedAttachmentPin,
    ) -> Result<bool, BlobStoreError> {
        let name = scoped_attachment_pin_name(pin.content_id);
        let Some(current) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read scoped attachment pin", error))?
        else {
            return Ok(false);
        };
        if current.format != BlobFormat::Raw
            || CiphertextBlobHash::from_bytes(*current.hash.as_bytes()) != pin.hash
        {
            return Err(BlobStoreError::ScopedAttachmentPinChanged(pin.content_id));
        }
        self.before_scoped_change(pin)?;
        let removed = self
            .inner
            .tags()
            .delete(name)
            .await
            .map_err(|error| BlobStoreError::upstream("remove scoped attachment pin", error))?;
        self.persist_pins().await?;
        self.after_scoped_change(pin, None)?;
        Ok(removed != 0)
    }

    /// ADR 0055 plan slice S23b2: lists every scoped attachment pin.
    async fn list_scoped_attachment_pins_owned(
        &self,
    ) -> Result<Vec<ScopedAttachmentPin>, BlobStoreError> {
        let stream = self
            .inner
            .tags()
            .list_prefix(SCOPED_ATTACHMENT_PIN_PREFIX)
            .await
            .map_err(|error| BlobStoreError::upstream("list scoped attachment pins", error))?;
        tokio::pin!(stream);
        let mut pins = Vec::new();
        while let Some(item) = stream.next().await {
            let item = item
                .map_err(|error| BlobStoreError::upstream("read scoped attachment pin", error))?;
            if item.format != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedBlobFormat);
            }
            let content_id: [u8; 32] = item
                .name
                .as_ref()
                .strip_prefix(SCOPED_ATTACHMENT_PIN_PREFIX)
                .and_then(|suffix| suffix.try_into().ok())
                .ok_or(BlobStoreError::InvalidScopedAttachmentPin)?;
            if content_id == [0; 32] {
                return Err(BlobStoreError::InvalidScopedAttachmentPin);
            }
            pins.push(ScopedAttachmentPin {
                content_id: ContentId::from_bytes(content_id),
                hash: CiphertextBlobHash::from_bytes(*item.hash.as_bytes()),
            });
        }
        pins.sort_unstable_by_key(|pin| pin.content_id);
        Ok(pins)
    }

    /// E1/F7: every content pin tag naming `hash`, read from the blob store itself rather
    /// than trusting only the journal's `hash_pins` index.
    async fn list_content_pins_for_hash_owned(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<Vec<ContentPin>, BlobStoreError> {
        let stream = self
            .inner
            .tags()
            .list_prefix(CONTENT_PIN_PREFIX)
            .await
            .map_err(|error| BlobStoreError::upstream("list content pins", error))?;
        tokio::pin!(stream);
        let mut pins = Vec::new();
        while let Some(item) = stream.next().await {
            let item = item.map_err(|error| BlobStoreError::upstream("read content pin", error))?;
            if item.format != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedBlobFormat);
            }
            if CiphertextBlobHash::from_bytes(*item.hash.as_bytes()) != hash {
                continue;
            }
            let content_id: [u8; 32] = item
                .name
                .as_ref()
                .strip_prefix(CONTENT_PIN_PREFIX)
                .and_then(|suffix| suffix.try_into().ok())
                .ok_or(BlobStoreError::InvalidContentPin)?;
            pins.push(ContentPin {
                content_id: ContentId::from_bytes(content_id),
                hash,
            });
        }
        pins.sort_unstable_by_key(|pin| pin.content_id);
        Ok(pins)
    }

    async fn list_content_pins_owned(&self) -> Result<Vec<ContentPin>, BlobStoreError> {
        let mut pins = Vec::new();
        let mut cursor = None;
        loop {
            let (page, next) = self.pin_journal.page(false, cursor, 64).await?;
            pins.extend(page);
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        Ok(pins)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl FilesystemBlobStore {
    /// E1: imports whose data and outboard were synced before their owner row.
    pub fn import_sync_count_for_test(&self) -> usize {
        self.import_syncs.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// E1: fsync each file that exists, returning how many were flushed. A small blob's data or
/// outboard is inlined in iroh-blobs' own database, so its file is absent and already covered
/// by that database's commit. On Unix the parent directory is flushed too, so a newly created
/// file's entry is durable as well.
fn sync_files(paths: &[std::path::PathBuf]) -> std::io::Result<usize> {
    let mut synced = 0_usize;
    for path in paths {
        // Windows refuses `sync_all` on a read-only handle: flush needs write access.
        match std::fs::OpenOptions::new().write(true).open(path) {
            Ok(file) => {
                file.sync_all()?;
                synced += 1;
                #[cfg(not(windows))]
                if let Some(parent) = path.parent() {
                    std::fs::File::open(parent)?.sync_all()?;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(synced)
}

/// F7: what the unclean-start check found for one unacknowledged blob.
enum UncleanImportVerdict {
    Verified,
    Partial,
    Failed,
    /// The journal names a hash whose download never stored a byte.
    Absent,
}

/// The blake3 hash of a file's bytes, streamed so a large attachment is not held in memory.
fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(*hasher.finalize().as_bytes())
}

async fn await_space_blob_get(
    progress: impl n0_future::Stream<Item = GetProgressItem>,
    idle_timeout: Duration,
) -> Result<(), BlobStoreError> {
    await_space_blob_get_with_progress(progress, idle_timeout, |_| {}).await
}

async fn await_space_blob_get_with_progress(
    progress: impl n0_future::Stream<Item = GetProgressItem>,
    idle_timeout: Duration,
    mut on_progress: impl FnMut(u64),
) -> Result<(), BlobStoreError> {
    tokio::pin!(progress);
    let mut downloaded = 0_u64;
    let mut idle_deadline = tokio::time::Instant::now() + idle_timeout;
    #[cfg(feature = "swarm-hooks")]
    let throttle = crate::swarm_hooks::attachment_throttle();
    #[cfg(feature = "swarm-hooks")]
    let mut next_throttle_at = throttle.map_or(0, |(step, _)| step);
    loop {
        if tokio::time::Instant::now() >= idle_deadline {
            return Err(BlobStoreError::SpaceBlobFetchIdleTimeout);
        }
        match tokio::time::timeout_at(idle_deadline, progress.next()).await {
            Ok(Some(GetProgressItem::Progress(current))) if current > downloaded => {
                downloaded = current;
                on_progress(current);
                idle_deadline = tokio::time::Instant::now() + idle_timeout;
                #[cfg(feature = "swarm-hooks")]
                if let Some((step, delay)) = throttle {
                    while current >= next_throttle_at {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        idle_deadline = tokio::time::Instant::now() + idle_timeout;
                        next_throttle_at = next_throttle_at.saturating_add(step);
                    }
                }
            }
            Ok(Some(GetProgressItem::Progress(_))) => {}
            Ok(Some(GetProgressItem::Done(_))) => return Ok(()),
            // Test 0.0.1 #212: the holder's side of the connection broke, which a later fetch
            // may resume past; anything else -- a local write, a bad request -- stays a fault.
            Ok(Some(GetProgressItem::Error(error)))
                if error.open().is_some()
                    || error.remote_read().is_some()
                    || error.remote_write().is_some() =>
            {
                return Err(BlobStoreError::SpaceBlobFetchInterrupted(
                    BlobFetchInterruption::of(&error),
                ));
            }
            Ok(Some(GetProgressItem::Error(error))) => {
                return Err(BlobStoreError::upstream("download Space attachment", error));
            }
            Ok(None) => return Err(BlobStoreError::SpaceBlobFetchClosed),
            Err(_) => return Err(BlobStoreError::SpaceBlobFetchIdleTimeout),
        }
    }
}

/// A GET whose connection would not open a stream met a holder that is gone, which a later fetch
/// may resume past, and no fault of this device's store.
fn broken_if_unopened(error: BlobStoreError, unopened: &AtomicBool) -> BlobStoreError {
    if unopened.load(Ordering::Acquire) {
        BlobStoreError::SpaceBlobFetchInterrupted(BlobFetchInterruption::Broken)
    } else {
        error
    }
}

/// How a holder ended a fetch, as far as the blob protocol tells: it resets the stream with a
/// code of its own for a request it refuses and for one over its limits. Everything else --
/// a lost connection, a holder that quit -- is a break.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobFetchInterruption {
    /// The holder does not serve this file to this device now.
    Refused,
    /// The holder is over a limit of its own and asks to try again.
    Busy,
    /// The connection or the stream broke.
    Broken,
}

impl BlobFetchInterruption {
    fn of(error: &iroh_blobs::get::GetError) -> Self {
        // A code that closed the whole connection is another protocol's reason, not an answer to
        // this request.
        if error.open().is_some() {
            return Self::Broken;
        }
        match error.iroh_error_code() {
            Some(iroh_blobs::protocol::ERR_PERMISSION) => Self::Refused,
            Some(iroh_blobs::protocol::ERR_LIMIT) => Self::Busy,
            _ => Self::Broken,
        }
    }
}

/// Prepared missing-data fetch. Its Iroh GET remains opaque and cannot be
/// changed after its Hub preflight intent is read.
pub struct PreparedSpaceBlobFetch {
    get: PreparedSpaceBlobGet,
    expected_hash: CiphertextBlobHash,
    expected_bytes: u64,
}

impl PreparedSpaceBlobFetch {
    #[must_use]
    pub const fn intent(&self) -> &hub_core::space_blob_get::SpaceBlobGetIntentV1 {
        self.get.intent()
    }
}

impl std::fmt::Debug for PreparedSpaceBlobFetch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PreparedSpaceBlobFetch([REDACTED])")
    }
}

/// One part of a Space blob fetch (P-ATTACHMENT-SWARM). Its Iroh GET stays
/// opaque, as [`PreparedSpaceBlobFetch`]'s does.
pub struct PreparedSpaceBlobRange {
    get: PreparedSpaceBlobGet,
    expected_bytes: u64,
}

impl PreparedSpaceBlobRange {
    #[must_use]
    pub const fn intent(&self) -> &hub_core::space_blob_get::SpaceBlobGetIntentV1 {
        self.get.intent()
    }
}

impl std::fmt::Debug for PreparedSpaceBlobRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PreparedSpaceBlobRange([REDACTED])")
    }
}

/// One planned span and the exact byte ranges it covers, so the fetch engine
/// can keep them out of any other GET.
#[derive(Debug)]
pub struct PlannedSpaceBlobSpan {
    pub range: PreparedSpaceBlobRange,
    pub ranges: Vec<std::ops::Range<u64>>,
}

/// What one span plan found.
pub enum SpaceBlobSpanPreparation {
    /// The ciphertext is complete here.
    Local(VerifiedSpaceBlobDownload),
    /// Missing bytes remain, but every one is in flight.
    Waiting,
    /// The next span in file order.
    Remote(PlannedSpaceBlobSpan),
}

/// A complete local ciphertext, or the parts still to fetch.
pub enum SpaceBlobRangesPreparation {
    Local(VerifiedSpaceBlobDownload),
    Remote(Vec<PreparedSpaceBlobRange>),
}

impl std::fmt::Debug for SpaceBlobRangesPreparation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(_) => formatter.write_str("SpaceBlobRangesPreparation::Local"),
            Self::Remote(parts) => {
                write!(
                    formatter,
                    "SpaceBlobRangesPreparation::Remote({})",
                    parts.len()
                )
            }
        }
    }
}

/// Result of a local completeness check or a verified remote fetch.
pub enum SpaceBlobFetchPreparation {
    Local(VerifiedSpaceBlobDownload),
    Remote(PreparedSpaceBlobFetch),
}

impl std::fmt::Debug for SpaceBlobFetchPreparation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self {
            Self::Local(_) => "Local",
            Self::Remote(_) => "Remote",
        };
        formatter
            .debug_tuple("SpaceBlobFetchPreparation")
            .field(&state)
            .finish()
    }
}

/// Complete raw ciphertext protected only for this process lifetime.
pub struct VerifiedSpaceBlobDownload {
    stored: StoredCiphertextBlob,
    _temp_tag: TempTag,
}

impl VerifiedSpaceBlobDownload {
    #[must_use]
    pub const fn stored(&self) -> StoredCiphertextBlob {
        self.stored
    }
}

impl std::fmt::Debug for VerifiedSpaceBlobDownload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("VerifiedSpaceBlobDownload([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredCiphertextBlob {
    pub hash: CiphertextBlobHash,
    pub ciphertext_size: u64,
}

pub struct CiphertextBlobLease {
    inner: TempTag,
    _operation: tokio::sync::OwnedRwLockReadGuard<()>,
}

pub struct CiphertextBlobReader {
    inner: BlobReader,
    _lease: CiphertextBlobLease,
}

pub struct CiphertextGcGuard {
    _exclusive: tokio::sync::OwnedRwLockWriteGuard<()>,
}

impl std::fmt::Debug for CiphertextGcGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CiphertextGcGuard")
    }
}

impl std::fmt::Debug for CiphertextBlobReader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CiphertextBlobReader([REDACTED])")
    }
}

impl AsyncRead for CiphertextBlobReader {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.get_mut().inner).poll_read(context, buffer)
    }
}

impl std::fmt::Debug for CiphertextBlobLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let _ = &self.inner;
        formatter.write_str("CiphertextBlobLease([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiphertextBlobStatus {
    Missing,
    Partial { size: Option<u64> },
    Complete { size: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentPin {
    pub content_id: ContentId,
    pub hash: CiphertextBlobHash,
}

/// ADR 0055 plan slice S23b2, decision 21: one scoped ATTACHMENT
/// channel object's custody pin, keyed by [`ContentId`] -- see
/// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`'s own doc comment
/// for why this is the right identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedAttachmentPin {
    pub content_id: ContentId,
    pub hash: CiphertextBlobHash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceAttachmentPinInstall {
    Existing,
    Inserted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PhysicalBlobHash([u8; 32]);

impl PhysicalBlobHash {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub const fn into_bytes(self) -> [u8; 32] {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PhysicalBlobPin {
    Content(ContentId),
    /// ADR 0055 plan slice S23b2: mirrors
    /// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`/`PhysicalBlobTag::ScopedAttachment`.
    ScopedAttachment(ContentId),
}

#[derive(Debug, thiserror::Error)]
pub enum BlobStoreError {
    #[error("content id already pins different ciphertext: {0:?}")]
    ContentPinConflict(ContentId),
    #[error("content pin changed during reconciliation: {0:?}")]
    ContentPinChanged(ContentId),
    /// F7: the stored bytes failed the unclean-start hash check and have not been collected
    /// yet; nothing may name this ciphertext again meanwhile.
    #[error("stored ciphertext failed its unclean-start hash check: {0:?}")]
    CorruptStoredBlob(CiphertextBlobHash),
    #[error("content pin name is malformed")]
    InvalidContentPin,
    #[error("physical blob expected pin set contains duplicates")]
    DuplicatePhysicalPin,
    #[error("physical blob still has a known persistent pin outside the expected set")]
    PhysicalPinSetIncomplete,
    #[error("scoped attachment content id or persistent pin is malformed")]
    InvalidScopedAttachmentPin,
    #[error("scoped attachment content id already pins different ciphertext: {0:?}")]
    ScopedAttachmentPinConflict(ContentId),
    #[error("scoped attachment pin changed during reconciliation: {0:?}")]
    ScopedAttachmentPinChanged(ContentId),
    #[error("scoped attachment ciphertext hash does not match its commitment: {0:?}")]
    ScopedAttachmentHashMismatch(ContentId),
    #[error("scoped attachment ciphertext size does not match its commitment: {0:?}")]
    ScopedAttachmentSizeMismatch(ContentId),
    #[error("scoped attachment ciphertext is missing or incomplete")]
    IncompleteScopedAttachment,
    #[error("Iroh Blobs returned a non-raw format for ciphertext")]
    UnexpectedBlobFormat,
    #[error("Iroh Blobs download did not reach complete verified state")]
    IncompleteDownload,
    #[error("Space attachment fetch hash or expected byte count is invalid")]
    InvalidSpaceBlobFetch,
    #[error("Space attachment fetch closed without a final result")]
    SpaceBlobFetchClosed,
    #[error("Space attachment fetch made no verified progress before its idle deadline")]
    SpaceBlobFetchIdleTimeout,
    /// The holder refused the fetch, or its connection or stream broke mid-transfer (it went
    /// offline, quit or reset the stream): the verified ranges stay, and a later fetch resumes
    /// after them. A local write failure or bytes that do not verify are never this.
    #[error("Space attachment fetch was interrupted by its holder: {0:?}")]
    SpaceBlobFetchInterrupted(BlobFetchInterruption),
    #[error("Space attachment fetch size differs: expected {expected}, actual {actual}")]
    SpaceBlobFetchSizeMismatch { expected: u64, actual: u64 },
    /// D4: one of the store's database files is damaged -- redb reported damage, panicked on
    /// it, or did not open it before its deadline. Moving the store aside is the way forward.
    #[error("content store file {file} is damaged: {detail}")]
    DamagedStore { file: &'static str, detail: String },
    #[error("blob store {operation} failed: {detail}")]
    Upstream {
        operation: &'static str,
        detail: String,
    },
    #[error("content GC is already running")]
    GcBusy,
    /// Stored content stayed in use (a serve, an open file, a transfer) for
    /// longer than a collection waits: it is deferred to a later pass, with
    /// nothing changed.
    #[error("content GC deferred: stored content is in use")]
    GcContentInUse,
    #[error("content GC controller is poisoned")]
    GcPoisoned,
    #[error("content GC did not end; collections stop until the next start")]
    GcIndeterminate,
    #[error("content GC target remains protected or present")]
    GcTargetStillPresent,
    #[error("content GC task failed: {0}")]
    GcTaskJoin(tokio::task::JoinError),
}

impl BlobStoreError {
    /// Wraps a lower crate's error as [`Self::Upstream`].
    #[must_use]
    pub fn upstream(operation: &'static str, error: impl std::fmt::Display) -> Self {
        Self::Upstream {
            operation,
            detail: error.to_string(),
        }
    }

    /// Whether this is a corruption-class load failure (D4): a database of the store is damaged
    /// ([`Self::DamagedStore`]), so moving the store aside is the way forward.
    #[must_use]
    pub const fn is_corruption(&self) -> bool {
        matches!(self, Self::DamagedStore { .. })
    }

    /// A collection that refused before touching anything: its claim is
    /// released, and the blob is chosen again on a later pass.
    #[must_use]
    pub const fn is_physical_gc_preflight_conflict(&self) -> bool {
        matches!(
            self,
            Self::ContentPinChanged(_)
                | Self::ScopedAttachmentPinChanged(_)
                | Self::PhysicalPinSetIncomplete
                | Self::GcContentInUse
        )
    }
}

fn validate_space_blob_fetch(
    expected_hash: CiphertextBlobHash,
    expected_bytes: u64,
) -> Result<(), BlobStoreError> {
    if expected_hash.as_bytes() == &[0; 32]
        || !(1..=CONTENT_MAX_CIPHERTEXT_BYTES).contains(&expected_bytes)
    {
        return Err(BlobStoreError::InvalidSpaceBlobFetch);
    }
    Ok(())
}

fn content_pin_name(content_id: ContentId) -> Vec<u8> {
    let mut name = Vec::with_capacity(CONTENT_PIN_PREFIX.len() + ContentId::BYTE_LEN);
    name.extend_from_slice(CONTENT_PIN_PREFIX);
    name.extend_from_slice(content_id.as_bytes());
    name
}

fn scoped_attachment_pin_name(content_id: ContentId) -> Vec<u8> {
    let mut name = Vec::with_capacity(SCOPED_ATTACHMENT_PIN_PREFIX.len() + ContentId::BYTE_LEN);
    name.extend_from_slice(SCOPED_ATTACHMENT_PIN_PREFIX);
    name.extend_from_slice(content_id.as_bytes());
    name
}

#[cfg(test)]
mod tests;
