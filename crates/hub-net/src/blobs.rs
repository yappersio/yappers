//! Maintained Iroh Blobs adapter for immutable ciphertext.

use std::path::Path;

use hub_core::ids::{CiphertextBlobHash, ContentId};
use iroh::{Endpoint, EndpointAddr};
use iroh_blobs::{
    BlobFormat, BlobsProtocol, Hash, HashAndFormat,
    api::{
        TempTag,
        blobs::{BlobReader, BlobStatus},
    },
    provider::events::EventSender,
    store::fs::FsStore,
};
use n0_future::StreamExt;

const CONTENT_PIN_PREFIX: &[u8] = b"hub/content/";
pub const MAX_CONTENT_PINS: usize = 10_000;

pub type BlobProtocol = BlobsProtocol;

#[derive(Clone, Debug)]
pub struct FilesystemBlobStore {
    inner: FsStore,
}

impl FilesystemBlobStore {
    pub async fn load(root: impl AsRef<Path>) -> Result<Self, BlobStoreError> {
        let inner = FsStore::load(root)
            .await
            .map_err(|error| BlobStoreError::upstream("load", error))?;
        Ok(Self { inner })
    }

    #[must_use]
    pub fn protocol(&self) -> BlobProtocol {
        BlobsProtocol::new(&self.inner, None)
    }

    #[must_use]
    pub fn protocol_with_events(&self, events: EventSender) -> BlobProtocol {
        BlobsProtocol::new(&self.inner, Some(events))
    }

    pub async fn ciphertext_status(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<CiphertextBlobStatus, BlobStoreError> {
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
        let hash = Hash::from_bytes(hash.into_bytes());
        let inner = self
            .inner
            .tags()
            .temp_tag(HashAndFormat::raw(hash))
            .await
            .map_err(|error| BlobStoreError::upstream("acquire ciphertext temp tag", error))?;
        Ok(CiphertextBlobLease { inner })
    }

    pub async fn import_pinned_ciphertext(
        &self,
        path: impl AsRef<Path>,
        content_id: ContentId,
    ) -> Result<StoredCiphertextBlob, BlobStoreError> {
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
        self.inner
            .blobs()
            .export(Hash::from_bytes(hash.into_bytes()), target)
            .await
            .map_err(|error| BlobStoreError::upstream("export ciphertext", error))
    }

    pub async fn open_verified_ciphertext(
        &self,
        hash: CiphertextBlobHash,
    ) -> Result<(StoredCiphertextBlob, BlobReader), BlobStoreError> {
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
            self.inner.blobs().reader(hash),
        ))
    }

    pub async fn unpin(&self, content_id: ContentId) -> Result<bool, BlobStoreError> {
        let removed = self
            .inner
            .tags()
            .delete(content_pin_name(content_id))
            .await
            .map_err(|error| BlobStoreError::upstream("remove content pin", error))?;
        Ok(removed != 0)
    }

    pub async fn list_content_pins(&self) -> Result<Vec<ContentPin>, BlobStoreError> {
        let stream = self
            .inner
            .tags()
            .list_prefix(CONTENT_PIN_PREFIX)
            .await
            .map_err(|error| BlobStoreError::upstream("list content pins", error))?;
        tokio::pin!(stream);
        let mut pins = Vec::new();
        while let Some(item) = stream.next().await {
            if pins.len() >= MAX_CONTENT_PINS {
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

    pub async fn remove_content_pin_if_hash(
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
mod tests {
    use super::*;

    #[test]
    fn pin_names_are_fixed_and_do_not_contain_user_metadata() {
        let name = content_pin_name(ContentId::from_bytes([7; 32]));
        assert_eq!(&name[..CONTENT_PIN_PREFIX.len()], CONTENT_PIN_PREFIX);
        assert_eq!(&name[CONTENT_PIN_PREFIX.len()..], &[7; 32]);
    }

    #[tokio::test]
    async fn ciphertext_lease_holds_exact_temporary_tag() {
        let directory = tempfile::tempdir().unwrap();
        let store = FilesystemBlobStore::load(directory.path()).await.unwrap();
        let hash = CiphertextBlobHash::from_bytes([8; 32]);

        let lease = store.acquire_ciphertext_lease(hash).await.unwrap();
        {
            let tags = store.inner.tags().list_temp_tags().await.unwrap();
            tokio::pin!(tags);
            assert_eq!(tags.next().await.unwrap().hash, Hash::from_bytes([8; 32]));
            assert!(tags.next().await.is_none());
        }

        drop(lease);
        let tags = store.inner.tags().list_temp_tags().await.unwrap();
        tokio::pin!(tags);
        assert!(tags.next().await.is_none());
        store.shutdown().await.unwrap();
    }
}
