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

/// The envelope version this build writes for the trusted catalog file.
pub const CATALOG_FILE_VERSION: u32 = 1;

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
    /// The file is not in this build's envelope version.
    #[error("mailbox catalog configuration uses an unsupported version")]
    Version,
    /// A newer app wrote the file in a version this build does not read. The data is good;
    /// updating the app reads it, and this build never overwrites it.
    #[error("mailbox catalog was written by a newer app; update the app")]
    NeedsNewerApp,
}

/// Parses bounded configuration without granting rights to any source.
/// Unknown critical/malformed entry bodies remain raw until per-service validation.
pub fn decode(bytes: &[u8]) -> Result<CatalogSources, CatalogFileError> {
    if bytes.len() > MAX_CATALOG_FILE_BYTES {
        return Err(CatalogFileError::Limit);
    }
    Ok(serde_json::from_slice(bytes)?)
}

/// Reads at most the fixed file bound; absence is distinct from invalid input. Only a version 1
/// envelope is read; a newer version is [`CatalogFileError::NeedsNewerApp`] and a missing or
/// different version is [`CatalogFileError::Version`].
pub fn read(path: &Path) -> Result<Option<CatalogSources>, CatalogFileError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let bytes = read_bounded(file)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    let Some(version) = value
        .as_object()
        .and_then(|object| object.get("version"))
        .and_then(serde_json::Value::as_u64)
    else {
        return Err(CatalogFileError::Version);
    };
    if version > u64::from(CATALOG_FILE_VERSION) {
        return Err(CatalogFileError::NeedsNewerApp);
    }
    if version != u64::from(CATALOG_FILE_VERSION) {
        return Err(CatalogFileError::Version);
    }
    let Some(inner) = value.as_object().and_then(|object| object.get("value")) else {
        return Err(CatalogFileError::Version);
    };
    serde_json::from_value(inner.clone())
        .map(Some)
        .map_err(Into::into)
}

/// Reads an operator-published catalog: the bundled `operator/mailbox-catalog.json`, its
/// installed resource, or a `HUB_MAILBOX_CATALOG` file. That is the bare JSON array of sources
/// an operator assembles (`yappers-relay mailbox-catalog` prints one store's), read as
/// [`decode`] reads the bundled copy; app-written catalog files carry [`read`]'s envelope.
/// Absence is distinct from invalid input.
pub fn read_published(path: &Path) -> Result<Option<CatalogSources>, CatalogFileError> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    decode(&read_bounded(file)?).map(Some)
}

fn read_bounded(reader: impl Read) -> Result<Vec<u8>, CatalogFileError> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_CATALOG_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CATALOG_FILE_BYTES {
        return Err(CatalogFileError::Limit);
    }
    Ok(bytes)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Yields exactly the catalog limit plus one byte, then fails: a bounded reader stops at its
    /// limit before that error, an unbounded one tries to read past it and returns the error.
    struct ExactlyPastLimit {
        remaining: usize,
    }

    impl Read for ExactlyPastLimit {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.remaining == 0 {
                return Err(std::io::Error::other("read past the catalog limit"));
            }
            let take = self.remaining.min(buffer.len());
            if let Some(target) = buffer.get_mut(..take) {
                target.fill(0);
            }
            self.remaining -= take;
            Ok(take)
        }
    }

    #[test]
    fn a_configuration_over_the_limit_is_refused_without_reading_further() {
        let reader = ExactlyPastLimit {
            remaining: MAX_CATALOG_FILE_BYTES + 1,
        };
        assert!(matches!(read_bounded(reader), Err(CatalogFileError::Limit)));
    }
}
