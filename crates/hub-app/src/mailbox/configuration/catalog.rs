//! Explicit local configuration supplies independent service pins and exact signed catalog bodies.
//! Loading is bounded local I/O; signature/relay checks stay in the current network catalog.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use hub_core::{bounded::BoundedVec, mailbox::ids::StoreId, wire::Ed25519PublicKey};
use hub_net::{
    mailbox_catalog::{
        CatalogBytes, CatalogCapacity, CatalogLoad, MAX_CONFIGURED_STORES, MailboxCatalog,
    },
    mailbox_probe::StorePin,
};
use serde::{Deserialize, Serialize};
use std::{fmt, io::Read, path::Path};

/// Maximum complete JSON configuration; individual sources also retain their protocol bounds.
pub const MAX_CATALOG_FILE_BYTES: usize = 1024 * 1024;
/// One configuration source is the explicit pin plus an existing canonical CatalogEntry.
/// These local/IPC fields confer trust only when installed by the settings/startup owner.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxCatalogSource {
    /// Independently configured stable service identity.
    pub store_id: StoreId,
    /// Independently configured signature authority; never taken from the entry itself.
    pub service_key: Ed25519PublicKey,
    /// Exact bounded signed body, retaining malformed/future bytes for scoped validation.
    pub catalog_entry: CatalogBytes,
}
impl fmt::Debug for MailboxCatalogSource {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output
            .debug_struct("MailboxCatalogSource")
            .field("store_id", &self.store_id)
            .field("catalog_bytes", &self.catalog_entry.as_bytes().len())
            .finish_non_exhaustive()
    }
}
/// A complete local configuration uses the same 64-source bound as the network owner.
pub type CatalogSources = BoundedVec<MailboxCatalogSource, MAX_CONFIGURED_STORES>;

/// Configuration failure leaves the previous installed catalog untouched.
#[derive(Debug, thiserror::Error)]
pub enum CatalogFileError {
    /// Local configuration could not be read.
    #[error("mailbox catalog could not be read")]
    Io(#[from] std::io::Error),
    /// Complete configuration is too large to inspect.
    #[error("mailbox catalog exceeds the file byte limit")]
    Limit,
    /// JSON shape, source count or bounded byte collection is invalid.
    #[error("mailbox catalog configuration is invalid")]
    Json(#[from] serde_json::Error),
}

/// Parses bounded configuration without granting rights to any source.
/// Unknown critical/malformed entry bodies remain raw until per-service validation.
pub fn decode(bytes: &[u8]) -> Result<CatalogSources, CatalogFileError> {
    if bytes.len() > MAX_CATALOG_FILE_BYTES {
        return Err(CatalogFileError::Limit);
    }
    Ok(serde_json::from_slice(bytes)?)
}

/// Reads at most the fixed file bound plus one byte; absence is distinct from invalid input.
pub fn read(path: &Path) -> Result<Option<CatalogSources>, CatalogFileError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take((MAX_CATALOG_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    decode(&bytes).map(Some)
}

/// Applies the existing signature, duplicate-source and relay policy against each explicit pin.
/// Returned issues freeze only their service and preserve its exact entry for later readers.
pub fn compile(sources: &[MailboxCatalogSource]) -> Result<CatalogLoad, CatalogCapacity> {
    MailboxCatalog::from_configuration(
        sources
            .iter()
            .map(|source| {
                (
                    StorePin::configured(source.store_id, source.service_key),
                    source.catalog_entry.clone(),
                )
            })
            .collect(),
    )
}
