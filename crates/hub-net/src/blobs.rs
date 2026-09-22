//! Maintained Iroh Blobs adapter for immutable ciphertext.

pub mod providers;

use std::{
    collections::HashSet,
    io::{Read, Seek},
    ops::Deref,
    path::Path,
    sync::Arc,
    time::Duration,
};

use hub_core::{
    content::CONTENT_MAX_CIPHERTEXT_BYTES,
    ids::{CiphertextBlobHash, ContentId, RoomAttachmentId, RoomBrandingBlobHash, RoomBrandingId},
    room_metadata::{
        RoomAvatarContentRef, derive_room_branding_blob_hash, derive_room_branding_id,
    },
};
use iroh::{Endpoint, EndpointAddr, endpoint::Connection};
use iroh_blobs::{
    BlobFormat, Hash, HashAndFormat,
    api::{
        TempTag,
        blobs::{BlobReader, BlobStatus},
        remote::GetProgressItem,
    },
    provider::events::EventSender,
    store::fs::{FsStore, options::Options},
};
use n0_future::StreamExt;
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use crate::{
    ValidatedRoomAvatar,
    blob_gc::{BlobGcController, BlobGcControllerError},
    blob_protocol::{BlobProtocol, MAX_CONCURRENT_BLOB_CONNECTIONS, MAX_CONCURRENT_BLOB_STREAMS},
    space_blob_request::{PreparedSpaceBlobGet, prepare_space_blob_get},
};

const CONTENT_PIN_PREFIX: &[u8] = b"hub/content/";
const ROOM_BRANDING_PIN_PREFIX: &[u8] = b"hub/room-branding/";
const SPACE_ATTACHMENT_PIN_PREFIX: &[u8] = b"hub/space-attachment/";
/// ADR 0055 plan slice S23b2, owner decision 21: the scoped-protocol
/// successor to [`SPACE_ATTACHMENT_PIN_PREFIX`], kept as its own prefix
/// (rather than reusing `hub/content/`, whose [`PhysicalBlobPin::Content`]
/// pins a functionally unrelated, single-recipient content-DM blob) so a
/// scoped attachment's custody stays distinguishable and independently
/// accountable in both this store's tag namespace and hub-store's own
/// `PhysicalBlobTag`/`PhysicalBlobOwnerKind::ScopedAttachment` ledger.
const SCOPED_ATTACHMENT_PIN_PREFIX: &[u8] = b"hub/scoped-attachment/";
pub const MAX_CONTENT_PINS: usize = 10_000;
pub const MAX_ROOM_BRANDING_PINS: usize = 10_000;
pub const MAX_SPACE_ATTACHMENT_PINS: usize = 10_000;
pub const MAX_SCOPED_ATTACHMENT_PINS: usize = 10_000;
pub const SPACE_BLOB_GET_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const CONTENT_PIN_SCAN_RESERVE: usize = 256;
const MAX_CONTENT_PIN_SCAN: usize = MAX_CONTENT_PINS + CONTENT_PIN_SCAN_RESERVE;
const MAX_PHYSICAL_PIN_SCAN: usize = MAX_CONTENT_PIN_SCAN
    + MAX_ROOM_BRANDING_PINS
    + MAX_SPACE_ATTACHMENT_PINS
    + MAX_SCOPED_ATTACHMENT_PINS;
pub const MAX_GC_PROTECTED_BLOBS: usize = MAX_PHYSICAL_PIN_SCAN;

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
        // Iroh Blobs builds and drops its own runtime when the store actor fails to open,
        // which does not return promptly for an unusable root; reject that root first.
        std::fs::create_dir_all(root).map_err(|error| BlobStoreError::upstream("root", error))?;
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

    pub async fn acquire_verified_space_attachment_lease(
        &self,
        pin: SpaceAttachmentPin,
        exact_bytes: u64,
    ) -> Result<CiphertextBlobLease, BlobStoreError> {
        if pin.attachment_id.as_bytes() == &[0; 32] || exact_bytes == 0 {
            return Err(BlobStoreError::InvalidSpaceAttachmentPin);
        }
        let operation = Arc::clone(&self.operations).read_owned().await;
        let expected = Hash::from_bytes(pin.hash.into_bytes());
        let named = self
            .inner
            .tags()
            .get(&space_attachment_pin_name(pin.attachment_id))
            .await
            .map_err(|error| BlobStoreError::upstream("read Space attachment pin", error))?
            .ok_or(BlobStoreError::IncompleteSpaceAttachment)?;
        if named.format != BlobFormat::Raw || named.hash != expected {
            return Err(BlobStoreError::SpaceAttachmentPinChanged(pin.attachment_id));
        }
        match self
            .inner
            .blobs()
            .status(expected)
            .await
            .map_err(|error| BlobStoreError::upstream("verify Space attachment lease", error))?
        {
            BlobStatus::Complete { size } if size == exact_bytes => {}
            BlobStatus::Complete { .. } => {
                return Err(BlobStoreError::SpaceAttachmentSizeMismatch(
                    pin.attachment_id,
                ));
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteSpaceAttachment);
            }
        }
        let inner = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(expected))
            .await
            .map_err(|error| {
                BlobStoreError::upstream("lease Space attachment ciphertext", error)
            })?;
        Ok(CiphertextBlobLease {
            inner,
            _operation: operation,
        })
    }

    /// ADR 0055 plan slice S23c1, owner decision 21: the scoped-attachment
    /// counterpart of [`Self::acquire_verified_space_attachment_lease`],
    /// keyed by [`ContentId`] through [`ScopedAttachmentPin`] rather than a
    /// legacy [`RoomAttachmentId`] -- otherwise identical: reject a zero pin
    /// or empty size, require the durable named pin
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

    /// Reports whether the durable named pin for this attachment currently binds the exact
    /// raw ciphertext hash.
    ///
    /// Read-only: mirrors the tag validation of
    /// [`Self::acquire_verified_space_attachment_lease`] without taking any lease or tag.
    pub async fn has_space_attachment_pin(
        &self,
        attachment_id: RoomAttachmentId,
        hash: CiphertextBlobHash,
    ) -> Result<bool, BlobStoreError> {
        if attachment_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidSpaceAttachmentPin);
        }
        let _operation = self.operations.read().await;
        let expected = Hash::from_bytes(hash.into_bytes());
        let named = self
            .inner
            .tags()
            .get(&space_attachment_pin_name(attachment_id))
            .await
            .map_err(|error| BlobStoreError::upstream("read Space attachment pin", error))?;
        Ok(named.is_some_and(|named| named.format == BlobFormat::Raw && named.hash == expected))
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

    pub async fn hash_space_attachment_ciphertext_file(
        &self,
        mut file: std::fs::File,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
        tokio::task::spawn_blocking(move || {
            let metadata = file
                .metadata()
                .map_err(|error| BlobStoreError::upstream("read ciphertext metadata", error))?;
            if !metadata.file_type().is_file() {
                return Err(BlobStoreError::upstream(
                    "validate ciphertext source",
                    "ciphertext source is not a regular file",
                ));
            }
            let ciphertext_size = metadata.len();
            if ciphertext_size == 0 || ciphertext_size > CONTENT_MAX_CIPHERTEXT_BYTES {
                return Err(BlobStoreError::upstream(
                    "validate ciphertext size",
                    "ciphertext size is outside protocol bounds",
                ));
            }
            file.rewind()
                .map_err(|error| BlobStoreError::upstream("rewind ciphertext", error))?;
            let mut hasher = blake3::Hasher::new();
            let hashed_bytes = std::io::copy(
                &mut file.take(ciphertext_size.saturating_add(1)),
                &mut hasher,
            )
            .map_err(|error| BlobStoreError::upstream("hash ciphertext", error))?;
            if hashed_bytes != ciphertext_size {
                return Err(BlobStoreError::upstream(
                    "hash ciphertext",
                    "ciphertext size changed while hashing",
                ));
            }
            Ok(StoredCiphertextBlob {
                hash: CiphertextBlobHash::from_bytes(*hasher.finalize().as_bytes()),
                ciphertext_size,
            })
        })
        .await
        .map_err(|error| BlobStoreError::upstream("join ciphertext hash task", error))?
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
        let get = prepare_space_blob_get(local.missing())
            .map_err(|error| BlobStoreError::upstream("bound Space attachment download", error))?;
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
        let stalled_connection = connection.clone();
        let progress = self
            .inner
            .remote()
            .execute_get(connection, prepared.get.into_request())
            .stream();
        let result = await_space_blob_get(progress, SPACE_BLOB_GET_IDLE_TIMEOUT).await;
        if result.is_err() {
            stalled_connection.close(1_u8.into(), b"Space Blob GET failed");
        }
        result?;
        self.verified_space_blob_download_owned(prepared.expected_hash, prepared.expected_bytes)
            .await
    }

    /// Plans one exact, bounded room-branding raw-blob fetch without a durable pin.
    pub async fn prepare_room_branding_fetch(
        &self,
        expected: &RoomAvatarContentRef,
    ) -> Result<RoomBrandingFetchPreparation, BlobStoreError> {
        validate_room_branding_reference(expected)?;
        let _operation = self.operations.read().await;
        let hash = Hash::from_bytes(expected.blob_hash.into_bytes());
        let local = self
            .inner
            .remote()
            .local(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("plan room branding download", error))?;
        if local.is_complete() {
            return self
                .verified_room_branding_download_owned(expected)
                .await
                .map(RoomBrandingFetchPreparation::Local);
        }
        let get = prepare_space_blob_get(local.missing())
            .map_err(|error| BlobStoreError::upstream("bound room branding download", error))?;
        Ok(RoomBrandingFetchPreparation::Remote(
            PreparedRoomBrandingFetch {
                get,
                expected: expected.clone(),
            },
        ))
    }

    /// Executes exactly the room-branding GET produced by
    /// [`Self::prepare_room_branding_fetch`]. No persistent tag or pin is created.
    pub async fn execute_room_branding_fetch(
        &self,
        connection: Connection,
        prepared: PreparedRoomBrandingFetch,
    ) -> Result<VerifiedRoomBrandingDownload, BlobStoreError> {
        let _operation = self.operations.read().await;
        let stalled_connection = connection.clone();
        let progress = self
            .inner
            .remote()
            .execute_get(connection, prepared.get.into_request())
            .stream();
        let result = await_space_blob_get(progress, SPACE_BLOB_GET_IDLE_TIMEOUT).await;
        if result.is_err() {
            stalled_connection.close(1_u8.into(), b"Room branding GET failed");
        }
        result?;
        self.verified_room_branding_download_owned(&prepared.expected)
            .await
    }

    pub async fn import_pinned_space_attachment_ciphertext(
        &self,
        path: impl AsRef<Path>,
        attachment_id: RoomAttachmentId,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
        if attachment_id.as_bytes() == &[0; 32] || expected_bytes == 0 {
            return Err(BlobStoreError::InvalidSpaceAttachmentPin);
        }
        let _operation = self.operations.write().await;
        let path = path.as_ref();
        let ciphertext_size = std::fs::metadata(path)
            .map_err(|error| {
                BlobStoreError::upstream("read Space attachment import metadata", error)
            })?
            .len();
        if ciphertext_size != expected_bytes {
            return Err(BlobStoreError::SpaceAttachmentSizeMismatch(attachment_id));
        }
        let imported = self
            .inner
            .blobs()
            .add_path(path)
            .temp_tag()
            .await
            .map_err(|error| {
                BlobStoreError::upstream("import Space attachment ciphertext", error)
            })?;
        if imported.format() != BlobFormat::Raw {
            return Err(BlobStoreError::UnexpectedBlobFormat);
        }
        let hash = imported.hash();
        if hash.as_bytes() != expected_hash.as_bytes() {
            return Err(BlobStoreError::SpaceAttachmentHashMismatch(attachment_id));
        }
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("verify Space attachment import", error))?
        {
            BlobStatus::Complete { size } if size == expected_bytes => {}
            BlobStatus::Complete { .. } => {
                return Err(BlobStoreError::SpaceAttachmentSizeMismatch(attachment_id));
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteSpaceAttachment);
            }
        }
        self.pin_space_attachment_hash_owned(attachment_id, hash)
            .await?;
        Ok(StoredCiphertextBlob {
            hash: expected_hash,
            ciphertext_size,
        })
    }

    /// Imports and pins one scoped ATTACHMENT channel object's ciphertext
    /// (ADR 0055 plan slice S23b2, owner decision 21), exactly the same
    /// import-then-verify-then-pin shape
    /// [`Self::import_pinned_space_attachment_ciphertext`] already uses for
    /// the legacy attachment path: import through `add_path`/`temp_tag`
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
        if content_id.as_bytes() == &[0; 32] || expected_bytes == 0 {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        let _operation = self.operations.write().await;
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
        self.pin_scoped_attachment_hash_owned(content_id, hash)
            .await?;
        Ok(StoredCiphertextBlob {
            hash: expected_hash,
            ciphertext_size,
        })
    }

    pub async fn ensure_space_attachment_pin(
        &self,
        pin: SpaceAttachmentPin,
        exact_bytes: u64,
    ) -> Result<(), BlobStoreError> {
        if pin.attachment_id.as_bytes() == &[0; 32] || exact_bytes == 0 {
            return Err(BlobStoreError::InvalidSpaceAttachmentPin);
        }
        let _operation = self.operations.write().await;
        let hash = Hash::from_bytes(pin.hash.into_bytes());
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("read Space attachment status", error))?
        {
            BlobStatus::Complete { size } if size == exact_bytes => {}
            BlobStatus::Complete { .. } => {
                return Err(BlobStoreError::SpaceAttachmentSizeMismatch(
                    pin.attachment_id,
                ));
            }
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteSpaceAttachment);
            }
        }
        self.pin_space_attachment_hash_owned(pin.attachment_id, hash)
            .await
    }

    /// Installs the persistent Space pin for this exact verified fetch result.
    ///
    /// Callers hold their app-level physical-blob barrier until the matching
    /// durable owner is committed. A crash before that commit leaves only an
    /// orphan pin, which attachment reconciliation removes safely.
    pub async fn install_verified_space_attachment_pin(
        &self,
        verified: &VerifiedSpaceBlobDownload,
        pin: SpaceAttachmentPin,
    ) -> Result<SpaceAttachmentPinInstall, BlobStoreError> {
        let stored = verified.stored;
        if pin.attachment_id.as_bytes() == &[0; 32] || pin.hash != stored.hash {
            return Err(BlobStoreError::InvalidSpaceAttachmentPin);
        }
        let _operation = self.operations.write().await;
        let hash = Hash::from_bytes(stored.hash.into_bytes());
        match self.inner.blobs().status(hash).await.map_err(|error| {
            BlobStoreError::upstream("reverify Space attachment download", error)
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
        let name = space_attachment_pin_name(pin.attachment_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read Space attachment pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::SpaceAttachmentPinConflict(
                    pin.attachment_id,
                ));
            }
            return Ok(SpaceAttachmentPinInstall::Existing);
        }
        if self.list_space_attachment_pins_owned().await?.len() >= MAX_SPACE_ATTACHMENT_PINS {
            return Err(BlobStoreError::SpaceAttachmentPinQuotaExceeded);
        }
        self.inner
            .tags()
            .set(name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write Space attachment pin", error))?;
        Ok(SpaceAttachmentPinInstall::Inserted)
    }

    /// ADR 0055 plan slice S23c2b, owner decision 21: the scoped-attachment
    /// counterpart of [`Self::install_verified_space_attachment_pin`] --
    /// installs the persistent scoped-attachment pin for one attachment
    /// downloaded from a peer, keyed by [`ContentId`] through
    /// [`ScopedAttachmentPin`] rather than a legacy [`RoomAttachmentId`],
    /// otherwise identical: re-verifies the downloaded blob is still
    /// complete at exactly its own recorded size before naming the pin, and
    /// returns [`SpaceAttachmentPinInstall::Existing`] rather than erroring
    /// if a matching pin already exists (the same idempotent-retry shape
    /// every other pin-install call in this module already gives -- a
    /// fetch use case that races itself, or resumes after a partial
    /// failure, must be able to call this again for the same content
    /// without it becoming a hard error). Reuses [`SpaceAttachmentPinInstall`]
    /// rather than a second, functionally identical result enum, matching
    /// how [`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`]'s own doc
    /// already treats a scoped attachment as the legacy Space attachment's
    /// structural sibling.
    ///
    /// Callers hold their own app-level physical-blob barrier until the
    /// matching durable `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`
    /// owner is committed -- a crash before that commit leaves only an
    /// orphan pin, reclaimed the same way [`Self::collect_exact_physical_blob`]'s
    /// own generic sweep already reclaims one for the legacy path.
    pub async fn install_verified_scoped_attachment_pin(
        &self,
        verified: &VerifiedSpaceBlobDownload,
        pin: ScopedAttachmentPin,
    ) -> Result<SpaceAttachmentPinInstall, BlobStoreError> {
        let stored = verified.stored;
        if pin.content_id.as_bytes() == &[0; 32] || pin.hash != stored.hash {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        let _operation = self.operations.write().await;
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
            return Ok(SpaceAttachmentPinInstall::Existing);
        }
        if self.list_scoped_attachment_pins_owned().await?.len() >= MAX_SCOPED_ATTACHMENT_PINS {
            return Err(BlobStoreError::ScopedAttachmentPinQuotaExceeded);
        }
        self.inner
            .tags()
            .set(name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write scoped attachment pin", error))?;
        Ok(SpaceAttachmentPinInstall::Inserted)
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

    pub async fn import_pinned_room_branding(
        &self,
        avatar: &ValidatedRoomAvatar,
    ) -> Result<StoredRoomBrandingBlob, BlobStoreError> {
        let reference = avatar.reference();
        validate_room_branding_reference(reference)?;
        let encoded = avatar.encoded();
        let actual_size =
            u64::try_from(encoded.len()).map_err(|_| BlobStoreError::RoomBrandingSizeOverflow)?;
        ensure_room_branding_size(reference, actual_size)?;
        if derive_room_branding_id(encoded) != reference.branding_id {
            return Err(BlobStoreError::RoomBrandingIdMismatch(
                reference.branding_id,
            ));
        }
        if derive_room_branding_blob_hash(encoded) != reference.blob_hash {
            return Err(BlobStoreError::RoomBrandingHashMismatch(
                reference.blob_hash,
            ));
        }

        let _operation = self.operations.write().await;
        let imported = self
            .inner
            .blobs()
            .add_bytes(encoded.to_vec())
            .temp_tag()
            .await
            .map_err(|error| BlobStoreError::upstream("import room branding", error))?;
        if imported.format() != BlobFormat::Raw {
            return Err(BlobStoreError::UnexpectedRoomBrandingBlobFormat);
        }
        let expected_hash = Hash::from_bytes(reference.blob_hash.into_bytes());
        if imported.hash() != expected_hash {
            return Err(BlobStoreError::RoomBrandingHashMismatch(
                reference.blob_hash,
            ));
        }
        self.pin_room_branding_hash_owned(reference.branding_id, expected_hash)
            .await?;
        Ok(StoredRoomBrandingBlob::from_reference(reference))
    }

    pub async fn room_branding_status(
        &self,
        reference: &RoomAvatarContentRef,
    ) -> Result<RoomBrandingBlobStatus, BlobStoreError> {
        validate_room_branding_reference(reference)?;
        let _operation = self.operations.read().await;
        let status = self
            .inner
            .blobs()
            .status(Hash::from_bytes(reference.blob_hash.into_bytes()))
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding status", error))?;
        match status {
            BlobStatus::NotFound => Ok(RoomBrandingBlobStatus::Missing),
            BlobStatus::Partial { size } => Ok(RoomBrandingBlobStatus::Partial { size }),
            BlobStatus::Complete { size } => {
                ensure_room_branding_size(reference, size)?;
                Ok(RoomBrandingBlobStatus::Complete {
                    size: reference.encoded_bytes,
                })
            }
        }
    }

    pub async fn ensure_room_branding_pin(
        &self,
        reference: &RoomAvatarContentRef,
    ) -> Result<(), BlobStoreError> {
        validate_room_branding_reference(reference)?;
        let _operation = self.operations.write().await;
        let hash = Hash::from_bytes(reference.blob_hash.into_bytes());
        let status = self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding status", error))?;
        match status {
            BlobStatus::Complete { size } => ensure_room_branding_size(reference, size)?,
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteRoomBranding);
            }
        }
        self.pin_room_branding_hash_owned(reference.branding_id, hash)
            .await
    }

    pub async fn acquire_room_branding_lease(
        &self,
        reference: &RoomAvatarContentRef,
    ) -> Result<RoomBrandingBlobLease, BlobStoreError> {
        validate_room_branding_reference(reference)?;
        let operation = Arc::clone(&self.operations).read_owned().await;
        let hash = Hash::from_bytes(reference.blob_hash.into_bytes());
        let status = self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding status", error))?;
        match status {
            BlobStatus::Complete { size } => ensure_room_branding_size(reference, size)?,
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteRoomBranding);
            }
        }
        let pin = self
            .inner
            .tags()
            .get(room_branding_pin_name(reference.branding_id))
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding pin", error))?
            .ok_or(BlobStoreError::UnpinnedRoomBranding)?;
        if pin.format != BlobFormat::Raw || pin.hash != hash {
            return Err(BlobStoreError::RoomBrandingPinConflict(
                reference.branding_id,
            ));
        }
        let inner = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("acquire room branding temp tag", error))?;
        Ok(RoomBrandingBlobLease {
            inner,
            _operation: operation,
        })
    }

    pub async fn open_verified_room_branding(
        &self,
        reference: &RoomAvatarContentRef,
    ) -> Result<(StoredRoomBrandingBlob, RoomBrandingBlobReader), BlobStoreError> {
        let lease = self.acquire_room_branding_lease(reference).await?;
        let hash = Hash::from_bytes(reference.blob_hash.into_bytes());
        Ok((
            StoredRoomBrandingBlob::from_reference(reference),
            RoomBrandingBlobReader {
                inner: self.inner.blobs().reader(hash),
                _lease: lease,
            },
        ))
    }

    pub async fn list_room_branding_pins(&self) -> Result<Vec<RoomBrandingPin>, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.list_room_branding_pins_owned().await
    }

    pub async fn remove_room_branding_pin_if_hash(
        &self,
        pin: RoomBrandingPin,
    ) -> Result<bool, BlobStoreError> {
        let _operation = self.operations.write().await;
        self.remove_room_branding_pin_if_hash_owned(pin).await
    }

    async fn remove_room_branding_pin_if_hash_owned(
        &self,
        pin: RoomBrandingPin,
    ) -> Result<bool, BlobStoreError> {
        let name = room_branding_pin_name(pin.branding_id);
        let Some(current) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding pin", error))?
        else {
            return Ok(false);
        };
        if current.format != BlobFormat::Raw
            || RoomBrandingBlobHash::from_bytes(*current.hash.as_bytes()) != pin.hash
        {
            return Err(BlobStoreError::RoomBrandingPinChanged(pin.branding_id));
        }
        let removed = self
            .inner
            .tags()
            .delete(name)
            .await
            .map_err(|error| BlobStoreError::upstream("remove room branding pin", error))?;
        Ok(removed != 0)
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
        self.list_content_pins_owned().await
    }

    pub async fn list_space_attachment_pins(
        &self,
    ) -> Result<Vec<SpaceAttachmentPin>, BlobStoreError> {
        let _operation = self.operations.read().await;
        self.list_space_attachment_pins_owned().await
    }

    pub async fn remove_space_attachment_pin_if_hash(
        &self,
        pin: SpaceAttachmentPin,
    ) -> Result<bool, BlobStoreError> {
        if pin.attachment_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidSpaceAttachmentPin);
        }
        let _operation = self.operations.write().await;
        self.remove_space_attachment_pin_if_hash_owned(pin).await
    }

    /// ADR 0055 plan slice S23c2b, owner decision 21: the scoped-attachment
    /// counterpart of [`Self::remove_space_attachment_pin_if_hash`] --
    /// closes the gap [`Self::remove_scoped_attachment_pin_if_hash_owned`]'s
    /// own doc comment recorded for this slice. A scoped attachment fetch
    /// use case that installs [`Self::install_verified_scoped_attachment_pin`]'s
    /// pin and then fails a later step (recording durable ownership in
    /// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`) calls this to
    /// roll the pin back alone, the same "install, then unpin alone on a
    /// later failure" shape the legacy Space attachment fetch path already
    /// uses (`hub_app::space_attachment_fetch::promote_ciphertext`).
    pub async fn remove_scoped_attachment_pin_if_hash(
        &self,
        pin: ScopedAttachmentPin,
    ) -> Result<bool, BlobStoreError> {
        if pin.content_id.as_bytes() == &[0; 32] {
            return Err(BlobStoreError::InvalidScopedAttachmentPin);
        }
        let _operation = self.operations.write().await;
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
        self.collect_exact_physical_blob(
            PhysicalBlobHash::from_bytes(pin.hash.into_bytes()),
            vec![PhysicalBlobPin::Content(pin.content_id)],
        )
        .await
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
        for pin in self.list_room_branding_pins_owned().await? {
            if pin.hash.as_bytes() == target.as_bytes() {
                pins.push(PhysicalBlobPin::RoomBranding(pin.branding_id));
            }
        }
        for pin in self.list_space_attachment_pins_owned().await? {
            if pin.hash.as_bytes() == target.as_bytes() {
                pins.push(PhysicalBlobPin::SpaceAttachment(pin.attachment_id));
            }
        }
        for pin in self.list_scoped_attachment_pins_owned().await? {
            if pin.hash.as_bytes() == target.as_bytes() {
                pins.push(PhysicalBlobPin::ScopedAttachment(pin.content_id));
            }
        }
        if pins.len() > MAX_PHYSICAL_PIN_SCAN {
            return Err(BlobStoreError::PhysicalPinQuotaExceeded);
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
        let exclusive = Arc::clone(&self.operations).write_owned().await;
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
        if expected_pins.len() > MAX_PHYSICAL_PIN_SCAN {
            return Err(BlobStoreError::PhysicalPinQuotaExceeded);
        }
        let mut unique = HashSet::with_capacity(expected_pins.len());
        if expected_pins.iter().any(|pin| !unique.insert(*pin)) {
            return Err(BlobStoreError::DuplicatePhysicalPin);
        }
        let exclusive = Arc::clone(&self.operations).write_owned().await;
        let store = self.clone();
        tokio::spawn(async move {
            store
                .collect_exact_physical_owned(target, expected_pins, exclusive)
                .await
        })
        .await
        .map_err(BlobStoreError::GcTaskJoin)?
    }

    async fn collect_exact_physical_owned(
        &self,
        target: PhysicalBlobHash,
        expected_pins: Vec<PhysicalBlobPin>,
        exclusive: tokio::sync::OwnedRwLockWriteGuard<()>,
    ) -> Result<CiphertextGcGuard, BlobStoreError> {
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
        for pin in self.list_room_branding_pins_owned().await? {
            let physical_pin = PhysicalBlobPin::RoomBranding(pin.branding_id);
            if expected.contains(&physical_pin) {
                if pin.hash.as_bytes() != target.as_bytes() {
                    return Err(BlobStoreError::RoomBrandingPinChanged(pin.branding_id));
                }
            } else if pin.hash.as_bytes() == target.as_bytes() {
                return Err(BlobStoreError::PhysicalPinSetIncomplete);
            }
        }
        for pin in self.list_space_attachment_pins_owned().await? {
            let physical_pin = PhysicalBlobPin::SpaceAttachment(pin.attachment_id);
            if expected.contains(&physical_pin) {
                if pin.hash.as_bytes() != target.as_bytes() {
                    return Err(BlobStoreError::SpaceAttachmentPinChanged(pin.attachment_id));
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
                PhysicalBlobPin::RoomBranding(branding_id) => {
                    self.remove_room_branding_pin_if_hash_owned(RoomBrandingPin {
                        branding_id,
                        hash: RoomBrandingBlobHash::from_bytes(target.into_bytes()),
                    })
                    .await?;
                }
                PhysicalBlobPin::SpaceAttachment(attachment_id) => {
                    self.remove_space_attachment_pin_if_hash_owned(SpaceAttachmentPin {
                        attachment_id,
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
        if let Some(pin) = expected_pin {
            self.remove_content_pin_if_hash_owned(pin).await?;
        }
        if self
            .list_room_branding_pins_owned()
            .await?
            .iter()
            .any(|pin| pin.hash.as_bytes() == target.as_bytes())
        {
            return Ok(CiphertextGcGuard {
                _exclusive: exclusive,
            });
        }
        if self
            .list_space_attachment_pins_owned()
            .await?
            .iter()
            .any(|pin| pin.hash.as_bytes() == target.as_bytes())
        {
            return Ok(CiphertextGcGuard {
                _exclusive: exclusive,
            });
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

    async fn verified_space_blob_download_owned(
        &self,
        expected_hash: CiphertextBlobHash,
        expected_bytes: u64,
    ) -> Result<VerifiedSpaceBlobDownload, BlobStoreError> {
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
        Ok(VerifiedSpaceBlobDownload {
            stored: StoredCiphertextBlob {
                hash: expected_hash,
                ciphertext_size: expected_bytes,
            },
            _temp_tag: temp_tag,
        })
    }

    async fn verified_room_branding_download_owned(
        &self,
        expected: &RoomAvatarContentRef,
    ) -> Result<VerifiedRoomBrandingDownload, BlobStoreError> {
        validate_room_branding_reference(expected)?;
        let hash = Hash::from_bytes(expected.blob_hash.into_bytes());
        match self
            .inner
            .blobs()
            .status(hash)
            .await
            .map_err(|error| BlobStoreError::upstream("verify room branding download", error))?
        {
            BlobStatus::Complete { size } => ensure_room_branding_size(expected, size)?,
            BlobStatus::NotFound | BlobStatus::Partial { .. } => {
                return Err(BlobStoreError::IncompleteRoomBranding);
            }
        }

        let maximum = u64::from(expected.encoded_bytes) + 1;
        let mut encoded = Vec::with_capacity(usize::try_from(expected.encoded_bytes).unwrap_or(0));
        self.inner
            .blobs()
            .reader(hash)
            .take(maximum)
            .read_to_end(&mut encoded)
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding download", error))?;
        let actual =
            u64::try_from(encoded.len()).map_err(|_| BlobStoreError::RoomBrandingSizeOverflow)?;
        ensure_room_branding_size(expected, actual)?;
        let validated = crate::validate_room_avatar(encoded)
            .map_err(|_| BlobStoreError::InvalidRoomBrandingReference)?;
        if validated.reference() != expected {
            return Err(BlobStoreError::RoomBrandingReferenceMismatch);
        }

        let temp_tag = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("tag verified room branding", error))?;
        Ok(VerifiedRoomBrandingDownload {
            stored: StoredRoomBrandingBlob::from_reference(expected),
            _temp_tag: temp_tag,
        })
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

    async fn pin_room_branding_hash_owned(
        &self,
        branding_id: RoomBrandingId,
        hash: Hash,
    ) -> Result<(), BlobStoreError> {
        let pin_name = room_branding_pin_name(branding_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&pin_name)
            .await
            .map_err(|error| BlobStoreError::upstream("read room branding pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::RoomBrandingPinConflict(branding_id));
            }
            return Ok(());
        }
        if self.list_room_branding_pins_owned().await?.len() >= MAX_ROOM_BRANDING_PINS {
            return Err(BlobStoreError::RoomBrandingPinQuotaExceeded);
        }
        self.inner
            .tags()
            .set(pin_name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write room branding pin", error))
    }

    async fn pin_space_attachment_hash_owned(
        &self,
        attachment_id: RoomAttachmentId,
        hash: Hash,
    ) -> Result<(), BlobStoreError> {
        let pin_name = space_attachment_pin_name(attachment_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&pin_name)
            .await
            .map_err(|error| BlobStoreError::upstream("read Space attachment pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::SpaceAttachmentPinConflict(attachment_id));
            }
            return Ok(());
        }
        if self.list_space_attachment_pins_owned().await?.len() >= MAX_SPACE_ATTACHMENT_PINS {
            return Err(BlobStoreError::SpaceAttachmentPinQuotaExceeded);
        }
        self.inner
            .tags()
            .set(pin_name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write Space attachment pin", error))
    }

    async fn remove_space_attachment_pin_if_hash_owned(
        &self,
        pin: SpaceAttachmentPin,
    ) -> Result<bool, BlobStoreError> {
        let name = space_attachment_pin_name(pin.attachment_id);
        let Some(current) = self
            .inner
            .tags()
            .get(&name)
            .await
            .map_err(|error| BlobStoreError::upstream("read Space attachment pin", error))?
        else {
            return Ok(false);
        };
        if current.format != BlobFormat::Raw
            || CiphertextBlobHash::from_bytes(*current.hash.as_bytes()) != pin.hash
        {
            return Err(BlobStoreError::SpaceAttachmentPinChanged(pin.attachment_id));
        }
        let removed = self
            .inner
            .tags()
            .delete(name)
            .await
            .map_err(|error| BlobStoreError::upstream("remove Space attachment pin", error))?;
        Ok(removed != 0)
    }

    /// ADR 0055 plan slice S23b2: the scoped-attachment counterpart of
    /// [`Self::pin_space_attachment_hash_owned`], keyed by [`ContentId`]
    /// rather than [`hub_core::ids::RoomAttachmentId`].
    async fn pin_scoped_attachment_hash_owned(
        &self,
        content_id: ContentId,
        hash: Hash,
    ) -> Result<(), BlobStoreError> {
        let pin_name = scoped_attachment_pin_name(content_id);
        if let Some(existing) = self
            .inner
            .tags()
            .get(&pin_name)
            .await
            .map_err(|error| BlobStoreError::upstream("read scoped attachment pin", error))?
        {
            if existing.format != BlobFormat::Raw || existing.hash != hash {
                return Err(BlobStoreError::ScopedAttachmentPinConflict(content_id));
            }
            return Ok(());
        }
        if self.list_scoped_attachment_pins_owned().await?.len() >= MAX_SCOPED_ATTACHMENT_PINS {
            return Err(BlobStoreError::ScopedAttachmentPinQuotaExceeded);
        }
        self.inner
            .tags()
            .set(pin_name, hash)
            .await
            .map_err(|error| BlobStoreError::upstream("write scoped attachment pin", error))
    }

    /// ADR 0055 plan slice S23b2: the scoped-attachment counterpart of
    /// [`Self::remove_space_attachment_pin_if_hash_owned`]. Expects the
    /// caller already holds `self.operations`'s write guard -- both
    /// [`Self::remove_scoped_attachment_pin_if_hash`] (ADR 0055 plan slice
    /// S23c2b, a fetch use case rolling back its own failed pin install) and
    /// [`Self::collect_exact_physical_owned`]'s own generic per-pin removal
    /// loop already do, so this stays `async fn` rather than `pub` for the
    /// same reason its sibling `remove_space_attachment_pin_if_hash_owned`
    /// does.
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
        let removed = self
            .inner
            .tags()
            .delete(name)
            .await
            .map_err(|error| BlobStoreError::upstream("remove scoped attachment pin", error))?;
        Ok(removed != 0)
    }

    /// ADR 0055 plan slice S23b2: the scoped-attachment counterpart of
    /// [`Self::list_space_attachment_pins_owned`].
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
            if pins.len() >= MAX_SCOPED_ATTACHMENT_PINS {
                return Err(BlobStoreError::ScopedAttachmentPinQuotaExceeded);
            }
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

    async fn list_space_attachment_pins_owned(
        &self,
    ) -> Result<Vec<SpaceAttachmentPin>, BlobStoreError> {
        let stream = self
            .inner
            .tags()
            .list_prefix(SPACE_ATTACHMENT_PIN_PREFIX)
            .await
            .map_err(|error| BlobStoreError::upstream("list Space attachment pins", error))?;
        tokio::pin!(stream);
        let mut pins = Vec::new();
        while let Some(item) = stream.next().await {
            if pins.len() >= MAX_SPACE_ATTACHMENT_PINS {
                return Err(BlobStoreError::SpaceAttachmentPinQuotaExceeded);
            }
            let item =
                item.map_err(|error| BlobStoreError::upstream("read Space attachment pin", error))?;
            if item.format != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedBlobFormat);
            }
            let attachment_id: [u8; 32] = item
                .name
                .as_ref()
                .strip_prefix(SPACE_ATTACHMENT_PIN_PREFIX)
                .and_then(|suffix| suffix.try_into().ok())
                .ok_or(BlobStoreError::InvalidSpaceAttachmentPin)?;
            if attachment_id == [0; 32] {
                return Err(BlobStoreError::InvalidSpaceAttachmentPin);
            }
            pins.push(SpaceAttachmentPin {
                attachment_id: RoomAttachmentId::from_bytes(attachment_id),
                hash: CiphertextBlobHash::from_bytes(*item.hash.as_bytes()),
            });
        }
        pins.sort_unstable_by_key(|pin| pin.attachment_id);
        Ok(pins)
    }

    async fn list_room_branding_pins_owned(&self) -> Result<Vec<RoomBrandingPin>, BlobStoreError> {
        let stream = self
            .inner
            .tags()
            .list_prefix(ROOM_BRANDING_PIN_PREFIX)
            .await
            .map_err(|error| BlobStoreError::upstream("list room branding pins", error))?;
        tokio::pin!(stream);
        let mut pins = Vec::new();
        while let Some(item) = stream.next().await {
            if pins.len() >= MAX_ROOM_BRANDING_PINS {
                return Err(BlobStoreError::RoomBrandingPinQuotaExceeded);
            }
            let item =
                item.map_err(|error| BlobStoreError::upstream("read room branding pin", error))?;
            if item.format != BlobFormat::Raw {
                return Err(BlobStoreError::UnexpectedRoomBrandingBlobFormat);
            }
            let name = item.name.as_ref();
            let branding_id: [u8; 32] = name
                .strip_prefix(ROOM_BRANDING_PIN_PREFIX)
                .and_then(|suffix| suffix.try_into().ok())
                .ok_or(BlobStoreError::InvalidRoomBrandingPin)?;
            pins.push(RoomBrandingPin {
                branding_id: RoomBrandingId::from_bytes(branding_id),
                hash: RoomBrandingBlobHash::from_bytes(*item.hash.as_bytes()),
            });
        }
        pins.sort_unstable_by_key(|pin| pin.branding_id);
        Ok(pins)
    }

    async fn list_content_pins_owned(&self) -> Result<Vec<ContentPin>, BlobStoreError> {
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
            let content_id: [u8; 32] = item
                .name
                .as_ref()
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
}

async fn await_space_blob_get(
    progress: impl n0_future::Stream<Item = GetProgressItem>,
    idle_timeout: Duration,
) -> Result<(), BlobStoreError> {
    tokio::pin!(progress);
    let mut downloaded = 0_u64;
    let mut idle_deadline = tokio::time::Instant::now() + idle_timeout;
    loop {
        if tokio::time::Instant::now() >= idle_deadline {
            return Err(BlobStoreError::SpaceBlobFetchIdleTimeout);
        }
        match tokio::time::timeout_at(idle_deadline, progress.next()).await {
            Ok(Some(GetProgressItem::Progress(current))) if current > downloaded => {
                downloaded = current;
                idle_deadline = tokio::time::Instant::now() + idle_timeout;
            }
            Ok(Some(GetProgressItem::Progress(_))) => {}
            Ok(Some(GetProgressItem::Done(_))) => return Ok(()),
            Ok(Some(GetProgressItem::Error(error))) => {
                return Err(BlobStoreError::upstream("download Space attachment", error));
            }
            Ok(None) => return Err(BlobStoreError::SpaceBlobFetchClosed),
            Err(_) => return Err(BlobStoreError::SpaceBlobFetchIdleTimeout),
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

/// Prepared missing-data room-branding fetch. Its Iroh GET remains opaque.
pub struct PreparedRoomBrandingFetch {
    get: PreparedSpaceBlobGet,
    expected: RoomAvatarContentRef,
}

impl PreparedRoomBrandingFetch {
    #[must_use]
    pub const fn intent(&self) -> &hub_core::space_blob_get::SpaceBlobGetIntentV1 {
        self.get.intent()
    }
}

impl std::fmt::Debug for PreparedRoomBrandingFetch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PreparedRoomBrandingFetch([REDACTED])")
    }
}

/// Result of local room-branding verification or a prepared remote fetch.
pub enum RoomBrandingFetchPreparation {
    Local(VerifiedRoomBrandingDownload),
    Remote(PreparedRoomBrandingFetch),
}

impl std::fmt::Debug for RoomBrandingFetchPreparation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self {
            Self::Local(_) => "Local",
            Self::Remote(_) => "Remote",
        };
        formatter
            .debug_tuple("RoomBrandingFetchPreparation")
            .field(&state)
            .finish()
    }
}

/// Complete, image-validated room branding protected only for this process lifetime.
pub struct VerifiedRoomBrandingDownload {
    stored: StoredRoomBrandingBlob,
    _temp_tag: TempTag,
}

impl VerifiedRoomBrandingDownload {
    #[must_use]
    pub const fn stored(&self) -> StoredRoomBrandingBlob {
        self.stored
    }
}

impl std::fmt::Debug for VerifiedRoomBrandingDownload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("VerifiedRoomBrandingDownload([PUBLIC IMAGE BYTES])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredCiphertextBlob {
    pub hash: CiphertextBlobHash,
    pub ciphertext_size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredRoomBrandingBlob {
    pub branding_id: RoomBrandingId,
    pub hash: RoomBrandingBlobHash,
    pub encoded_bytes: u32,
}

impl StoredRoomBrandingBlob {
    fn from_reference(reference: &RoomAvatarContentRef) -> Self {
        Self {
            branding_id: reference.branding_id,
            hash: reference.blob_hash,
            encoded_bytes: reference.encoded_bytes,
        }
    }
}

pub struct CiphertextBlobLease {
    inner: TempTag,
    _operation: tokio::sync::OwnedRwLockReadGuard<()>,
}

pub struct CiphertextBlobReader {
    inner: BlobReader,
    _lease: CiphertextBlobLease,
}

pub struct RoomBrandingBlobLease {
    inner: TempTag,
    _operation: tokio::sync::OwnedRwLockReadGuard<()>,
}

pub struct RoomBrandingBlobReader {
    inner: BlobReader,
    _lease: RoomBrandingBlobLease,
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

impl std::fmt::Debug for RoomBrandingBlobReader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RoomBrandingBlobReader([PUBLIC IMAGE BYTES])")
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

impl AsyncRead for RoomBrandingBlobReader {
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

impl std::fmt::Debug for RoomBrandingBlobLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let _ = &self.inner;
        formatter.write_str("RoomBrandingBlobLease([PUBLIC IMAGE BYTES])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiphertextBlobStatus {
    Missing,
    Partial { size: Option<u64> },
    Complete { size: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomBrandingBlobStatus {
    Missing,
    Partial { size: Option<u64> },
    Complete { size: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentPin {
    pub content_id: ContentId,
    pub hash: CiphertextBlobHash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomBrandingPin {
    pub branding_id: RoomBrandingId,
    pub hash: RoomBrandingBlobHash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceAttachmentPin {
    pub attachment_id: RoomAttachmentId,
    pub hash: CiphertextBlobHash,
}

/// ADR 0055 plan slice S23b2, owner decision 21: one scoped ATTACHMENT
/// channel object's custody pin, keyed by [`ContentId`] -- see
/// `hub_store::PhysicalBlobOwnerKind::ScopedAttachment`'s own doc comment
/// for why this is the right identity, in place of
/// [`SpaceAttachmentPin`]'s legacy `RoomAttachmentId`.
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
    RoomBranding(RoomBrandingId),
    SpaceAttachment(RoomAttachmentId),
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
    #[error("content pin name is malformed")]
    InvalidContentPin,
    #[error("content pin count exceeds local quota")]
    ContentPinQuotaExceeded,
    #[error("physical blob expected pin set exceeds local quota")]
    PhysicalPinQuotaExceeded,
    #[error("physical blob expected pin set contains duplicates")]
    DuplicatePhysicalPin,
    #[error("physical blob still has a known persistent pin outside the expected set")]
    PhysicalPinSetIncomplete,
    #[error("room branding id already pins a different blob: {0:?}")]
    RoomBrandingPinConflict(RoomBrandingId),
    #[error("room branding pin changed during reconciliation: {0:?}")]
    RoomBrandingPinChanged(RoomBrandingId),
    #[error("room branding pin name is malformed")]
    InvalidRoomBrandingPin,
    #[error("room branding pin count exceeds local quota")]
    RoomBrandingPinQuotaExceeded,
    #[error("Space attachment id or persistent pin is malformed")]
    InvalidSpaceAttachmentPin,
    #[error("Space attachment id already pins different ciphertext: {0:?}")]
    SpaceAttachmentPinConflict(RoomAttachmentId),
    #[error("Space attachment pin changed during reconciliation: {0:?}")]
    SpaceAttachmentPinChanged(RoomAttachmentId),
    #[error("Space attachment pin count exceeds local quota")]
    SpaceAttachmentPinQuotaExceeded,
    #[error("Space attachment ciphertext hash does not match its descriptor: {0:?}")]
    SpaceAttachmentHashMismatch(RoomAttachmentId),
    #[error("Space attachment ciphertext size does not match its descriptor: {0:?}")]
    SpaceAttachmentSizeMismatch(RoomAttachmentId),
    #[error("Space attachment ciphertext is missing or incomplete")]
    IncompleteSpaceAttachment,
    #[error("scoped attachment content id or persistent pin is malformed")]
    InvalidScopedAttachmentPin,
    #[error("scoped attachment content id already pins different ciphertext: {0:?}")]
    ScopedAttachmentPinConflict(ContentId),
    #[error("scoped attachment pin changed during reconciliation: {0:?}")]
    ScopedAttachmentPinChanged(ContentId),
    #[error("scoped attachment pin count exceeds local quota")]
    ScopedAttachmentPinQuotaExceeded,
    #[error("scoped attachment ciphertext hash does not match its commitment: {0:?}")]
    ScopedAttachmentHashMismatch(ContentId),
    #[error("scoped attachment ciphertext size does not match its commitment: {0:?}")]
    ScopedAttachmentSizeMismatch(ContentId),
    #[error("scoped attachment ciphertext is missing or incomplete")]
    IncompleteScopedAttachment,
    #[error("room branding reference is invalid")]
    InvalidRoomBrandingReference,
    #[error("room branding encoded size overflowed the physical store")]
    RoomBrandingSizeOverflow,
    #[error("room branding encoded size differs: expected {expected}, actual {actual}")]
    RoomBrandingSizeMismatch { expected: u64, actual: u64 },
    #[error("room branding id does not match imported bytes: {0:?}")]
    RoomBrandingIdMismatch(RoomBrandingId),
    #[error("room branding hash does not match imported bytes: {0:?}")]
    RoomBrandingHashMismatch(RoomBrandingBlobHash),
    #[error("Iroh Blobs returned a non-raw format for room branding")]
    UnexpectedRoomBrandingBlobFormat,
    #[error("room branding blob is not locally complete")]
    IncompleteRoomBranding,
    #[error("room branding bytes do not reproduce their complete reference")]
    RoomBrandingReferenceMismatch,
    #[error("room branding blob has no exact local branding pin")]
    UnpinnedRoomBranding,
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
    #[error("Space attachment fetch size differs: expected {expected}, actual {actual}")]
    SpaceBlobFetchSizeMismatch { expected: u64, actual: u64 },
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

    #[must_use]
    pub const fn is_physical_gc_preflight_conflict(&self) -> bool {
        matches!(
            self,
            Self::ContentPinChanged(_)
                | Self::RoomBrandingPinChanged(_)
                | Self::SpaceAttachmentPinChanged(_)
                | Self::ScopedAttachmentPinChanged(_)
                | Self::PhysicalPinSetIncomplete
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

fn room_branding_pin_name(branding_id: RoomBrandingId) -> Vec<u8> {
    let mut name = Vec::with_capacity(ROOM_BRANDING_PIN_PREFIX.len() + RoomBrandingId::BYTE_LEN);
    name.extend_from_slice(ROOM_BRANDING_PIN_PREFIX);
    name.extend_from_slice(branding_id.as_bytes());
    name
}

fn space_attachment_pin_name(attachment_id: RoomAttachmentId) -> Vec<u8> {
    let mut name =
        Vec::with_capacity(SPACE_ATTACHMENT_PIN_PREFIX.len() + RoomAttachmentId::BYTE_LEN);
    name.extend_from_slice(SPACE_ATTACHMENT_PIN_PREFIX);
    name.extend_from_slice(attachment_id.as_bytes());
    name
}

fn scoped_attachment_pin_name(content_id: ContentId) -> Vec<u8> {
    let mut name = Vec::with_capacity(SCOPED_ATTACHMENT_PIN_PREFIX.len() + ContentId::BYTE_LEN);
    name.extend_from_slice(SCOPED_ATTACHMENT_PIN_PREFIX);
    name.extend_from_slice(content_id.as_bytes());
    name
}

fn validate_room_branding_reference(
    reference: &RoomAvatarContentRef,
) -> Result<(), BlobStoreError> {
    reference
        .validate_shape()
        .map_err(|_| BlobStoreError::InvalidRoomBrandingReference)
}

fn ensure_room_branding_size(
    reference: &RoomAvatarContentRef,
    actual: u64,
) -> Result<(), BlobStoreError> {
    let expected = u64::from(reference.encoded_bytes);
    if actual != expected {
        return Err(BlobStoreError::RoomBrandingSizeMismatch { expected, actual });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
