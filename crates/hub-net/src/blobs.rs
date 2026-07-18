//! Maintained Iroh Blobs adapter for immutable ciphertext.

pub mod providers;

use std::{collections::HashSet, ops::Deref, path::Path, sync::Arc};

use hub_core::ids::{CiphertextBlobHash, ContentId};
use iroh::{Endpoint, EndpointAddr};
use iroh_blobs::{
    BlobFormat, Hash, HashAndFormat,
    api::{
        TempTag,
        blobs::{BlobReader, BlobStatus},
    },
    provider::events::EventSender,
    store::fs::{FsStore, options::Options},
};
use n0_future::StreamExt;
use tokio::io::{AsyncRead, ReadBuf};

use crate::{
    blob_gc::{BlobGcController, BlobGcControllerError},
    blob_protocol::{BlobProtocol, MAX_CONCURRENT_BLOB_CONNECTIONS, MAX_CONCURRENT_BLOB_STREAMS},
};

const CONTENT_PIN_PREFIX: &[u8] = b"hub/content/";
pub const MAX_CONTENT_PINS: usize = 10_000;
const CONTENT_PIN_SCAN_RESERVE: usize = 256;
const MAX_CONTENT_PIN_SCAN: usize = MAX_CONTENT_PINS + CONTENT_PIN_SCAN_RESERVE;
pub const MAX_GC_PROTECTED_BLOBS: usize = 20_000;

#[derive(Clone, Debug)]
pub struct FilesystemBlobStore {
    inner: FsStore,
    gc: BlobGcController,
    operations: Arc<tokio::sync::RwLock<()>>,
    stream_capacity: Arc<tokio::sync::Semaphore>,
    connection_capacity: Arc<tokio::sync::Semaphore>,
}

impl FilesystemBlobStore {
    pub async fn load(root: impl AsRef<Path>) -> Result<Self, BlobStoreError> {
        let root = root.as_ref();
        let gc = BlobGcController::new();
        let mut options = Options::new(root);
        options.gc = Some(gc.config());
        let inner = FsStore::load_with_opts(root.join("blobs.db"), options)
            .await
            .map_err(|error| BlobStoreError::upstream("load", error))?;
        Ok(Self {
            inner,
            gc,
            operations: Arc::new(tokio::sync::RwLock::new(())),
            stream_capacity: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_BLOB_STREAMS)),
            connection_capacity: Arc::new(tokio::sync::Semaphore::new(
                MAX_CONCURRENT_BLOB_CONNECTIONS,
            )),
        })
    }

    #[must_use]
    pub fn protocol(&self) -> BlobProtocol {
        BlobProtocol::new(
            self.inner.deref().clone(),
            EventSender::DEFAULT,
            Arc::clone(&self.operations),
            Arc::clone(&self.stream_capacity),
            Arc::clone(&self.connection_capacity),
        )
    }

    #[must_use]
    pub fn protocol_with_events(&self, events: EventSender) -> BlobProtocol {
        BlobProtocol::new(
            self.inner.deref().clone(),
            events,
            Arc::clone(&self.operations),
            Arc::clone(&self.stream_capacity),
            Arc::clone(&self.connection_capacity),
        )
    }

    pub async fn ciphertext_status(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<CiphertextBlobStatus, BlobStoreError> {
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
        let connection = endpoint
            .connect(provider, iroh_blobs::ALPN)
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
        self.pin_hash(content_id, hash).await?;
        Ok(StoredCiphertextBlob {
            hash: CiphertextBlobHash::from_bytes(*hash.as_bytes()),
            ciphertext_size,
        })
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
        let removed = self
            .inner
            .tags()
            .delete(content_pin_name(content_id))
            .await
            .map_err(|error| BlobStoreError::upstream("remove content pin", error))?;
        Ok(removed != 0)
    }

    pub async fn list_content_pins(&self) -> Result<Vec<ContentPin>, BlobStoreError> {
        let _operation = self.operations.read().await;
        let stream = self
            .inner
            .tags()
            .list_prefix(CONTENT_PIN_PREFIX)
            .await
            .map_err(|error| BlobStoreError::upstream("list content pins", error))?;
        tokio::pin!(stream);
        let mut pins = Vec::new();
        while let Some(item) = stream.next().await {
            if pins.len() >= MAX_CONTENT_PIN_SCAN {
                return Err(BlobStoreError::ContentPinQuotaExceeded);
            }
            let item = item.map_err(|error| BlobStoreError::upstream("read content pin", error))?;
            if item.format != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedBlobFormat);
            }
            let name = item.name.as_ref();
            let content_id: [u8; 32] = name
                .strip_prefix(CONTENT_PIN_PREFIX)
                .and_then(|suffix| suffix.try_into().ok())
                .ok_or(BlobStoreError::InvalidContentPin)?;
            pins.push(ContentPin {
                content_id: ContentId::from_bytes(content_id),
                hash: CiphertextBlobHash::from_bytes(*item.hash.as_bytes()),
            });
        }
        Ok(pins)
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
            if hashes.len() >= MAX_GC_PROTECTED_BLOBS {
                return Err(BlobStoreError::GcProtectedSetQuotaExceeded);
            }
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
        let removed = self
            .inner
            .tags()
            .delete(name)
            .await
            .map_err(|error| BlobStoreError::upstream("remove content pin", error))?;
        Ok(removed != 0)
    }

    pub async fn collect_exact_content_pin(
        &self,
        pin: ContentPin,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
        let exclusive = Arc::clone(&self.operations).write_owned().await;
        let store = self.clone();
        tokio::spawn(async move {
            store
                .collect_exact_owned(pin.hash, Some(pin), exclusive)
                .await
        })
        .await
        .map_err(BlobStoreError::GcTaskJoin)?
    }

    #[cfg(test)]
    pub(crate) async fn collect_exact_unpinned_ciphertext(
        &self,
        target: CiphertextBlobHash,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
        let exclusive = Arc::clone(&self.operations).write_owned().await;
        let store = self.clone();
        tokio::spawn(async move { store.collect_exact_owned(target, None, exclusive).await })
            .await
            .map_err(BlobStoreError::GcTaskJoin)?
    }

    async fn collect_exact_owned(
        &self,
        target: CiphertextBlobHash,
        expected_pin: Option<ContentPin>,
        exclusive: tokio::sync::OwnedRwLockWriteGuard<()>,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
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
            if protected.len() >= MAX_GC_PROTECTED_BLOBS {
                return Err(BlobStoreError::GcProtectedSetQuotaExceeded);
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

    pub async fn shutdown(&self) -> Result<(), BlobStoreError> {
        self.inner
            .shutdown()
            .await
            .map_err(|error| BlobStoreError::upstream("shutdown", error))
    }

    async fn pin_hash(&self, content_id: ContentId, hash: Hash) -> Result<(), BlobStoreError> {
        let pin_name = content_pin_name(content_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&pin_name)
            .await
            .map_err(|error| BlobStoreError::upstream("read content pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::ContentPinConflict(content_id));
            }
            return Ok(());
        }
        self.inner
            .tags()
            .set(pin_name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write content pin", error))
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

#[derive(Debug, thiserror::Error)]
pub enum BlobStoreError {
    #[error("content id already pins different ciphertext: {0:?}")]
    ContentPinConflict(ContentId),
    #[error("content pin changed during reconciliation: {0:?}")]
    ContentPinChanged(ContentId),
    #[error("content pin name is malformed")]
    InvalidContentPin,
    #[error("content pin count exceeds local quota")]
    ContentPinQuotaExceeded,
    #[error("Iroh Blobs returned a non-raw format for ciphertext")]
    UnexpectedBlobFormat,
    #[error("Iroh Blobs download did not reach complete verified state")]
    IncompleteDownload,
    #[error("blob store {operation} failed: {detail}")]
    Upstream {
        operation: &'static str,
        detail: String,
    },
    #[error("content GC is already running")]
    GcBusy,
    #[error("content GC controller is poisoned")]
    GcPoisoned,
    #[error("content GC completion became indeterminate; content operations remain blocked")]
    GcIndeterminate,
    #[error("content GC protected-set quota exceeded")]
    GcProtectedSetQuotaExceeded,
    #[error("content GC target remains protected or present")]
    GcTargetStillPresent,
    #[error("content GC task failed: {0}")]
    GcTaskJoin(tokio::task::JoinError),
}

impl BlobStoreError {
    fn upstream(operation: &'static str, error: impl std::fmt::Display) -> Self {
        Self::Upstream {
            operation,
            detail: error.to_string(),
        }
    }
}

fn content_pin_name(content_id: ContentId) -> Vec<u8> {
    let mut name = Vec::with_capacity(CONTENT_PIN_PREFIX.len() + ContentId::BYTE_LEN);
    name.extend_from_slice(CONTENT_PIN_PREFIX);
    name.extend_from_slice(content_id.as_bytes());
    name
}

#[cfg(test)]
mod tests;
