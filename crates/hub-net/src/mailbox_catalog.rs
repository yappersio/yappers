//! Installed/user-configured mailbox trust, never populated from contact-provided hints.
//! This pure configuration projection retains every exact signed entry, isolates
//! unsupported destinations and performs no I/O or global relay-trust mutation (I16).

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::{CustomRelays, CustomRelaysError, IrohEndpointId, mailbox_probe::StorePin};
use hub_core::{
    codec::{CanonicalBytes, CanonicalWireError},
    mailbox::{ids::StoreId, service::CatalogEntry},
};
use hub_crypto::mailbox::verify_catalog_entry;
use std::collections::{BTreeMap, BTreeSet};

/// Local configuration memory bound; independent of an account's active P/S selection.
pub const MAX_CONFIGURED_STORES: usize = 64;
/// Exact existing signed catalog body, including its house extension region.
pub type CatalogBytes = CanonicalBytes<CatalogEntry, 2362>;

/// One usable configured service; construction verifies its entry against its explicit pin.
#[derive(Clone)]
pub struct ConfiguredMailbox {
    pin: StorePin,
    exact: CatalogBytes,
    endpoints: Vec<IrohEndpointId>,
    relays: Vec<iroh::RelayUrl>,
}
impl ConfiguredMailbox {
    /// Installed/configured authority, retained through endpoint replacement.
    pub const fn pin(&self) -> StorePin {
        self.pin
    }
    /// Exact signed configuration bytes, retaining ignorable future fields.
    pub fn exact(&self) -> &CatalogBytes {
        &self.exact
    }
    /// Distinct configured initial candidates in their original preference order.
    pub fn endpoints(&self) -> &[IrohEndpointId] {
        &self.endpoints
    }
    /// Explicit configuration relay authorities; a carried descriptor cannot extend this set.
    pub fn trusted_relays(&self) -> &[iroh::RelayUrl] {
        &self.relays
    }

    fn validate(pin: StorePin, exact: CatalogBytes) -> Result<Self, CatalogProblem> {
        let entry = exact.decode()?;
        verify_catalog_entry(pin.store_id(), pin.service_key(), &entry)?;
        let mut endpoints = Vec::new();
        for bytes in entry.endpoints.as_slice() {
            let endpoint =
                IrohEndpointId::from_bytes(bytes).map_err(|_| CatalogProblem::Endpoint)?;
            if !endpoints.contains(&endpoint) {
                endpoints.push(endpoint);
            }
        }
        let mut relays = Vec::new();
        for bytes in entry.trusted_relays.as_slice() {
            let text =
                std::str::from_utf8(bytes.as_slice()).map_err(|_| CatalogProblem::RelayEncoding)?;
            // Reuse the house URL rules for every entry. The signed catalog's
            // four-relay bound is independent of the settings selector's count.
            let checked = CustomRelays::parse(&[text])?;
            let relay = checked
                .urls()
                .first()
                .cloned()
                .ok_or(CatalogProblem::RelayEncoding)?;
            if !relays.contains(&relay) {
                relays.push(relay);
            }
        }
        Ok(Self {
            pin,
            exact,
            endpoints,
            relays,
        })
    }
}

/// A scoped unusable source; raw signed configuration remains available for later readers.
#[derive(Debug, thiserror::Error)]
pub enum CatalogProblem {
    /// Current canonical shape or future critical semantics could not be understood.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// The configured pin did not authenticate the exact catalog entry.
    #[error(transparent)]
    Signature(#[from] hub_crypto::CryptoError),
    /// A configured candidate is not a transport endpoint public key.
    #[error("mailbox catalog endpoint is invalid")]
    Endpoint,
    /// A relay URL cannot be decoded as complete UTF-8 text.
    #[error("mailbox catalog relay encoding is invalid")]
    RelayEncoding,
    /// The existing house relay URL policy refused this configured URL.
    #[error(transparent)]
    Relay(#[from] CustomRelaysError),
    /// Two configured entries name one service; neither one wins by position.
    #[error("mailbox catalog contains duplicate service entries")]
    Duplicate,
}

/// One source-specific configuration issue, independent of every other service.
pub struct CatalogIssue {
    /// Original input position, for exact diagnostics without reparsing its body.
    pub index: usize,
    /// Explicit configured service identity; no response-supplied claim selects its scope.
    pub store: StoreId,
    /// Typed reason this destination grants no configured mailbox route.
    pub problem: CatalogProblem,
}

/// A bounded configured catalog; active account placement remains a separate owner.
#[derive(Clone)]
pub struct MailboxCatalog {
    sources: Vec<(StorePin, CatalogBytes)>,
    stores: BTreeMap<StoreId, ConfiguredMailbox>,
    fingerprint: [u8; 32],
}
impl Default for MailboxCatalog {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            stores: BTreeMap::new(),
            fingerprint: fingerprint(&[]),
        }
    }
}
fn fingerprint(sources: &[(StorePin, CatalogBytes)]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    for (pin, exact) in sources {
        hash.update(pin.store_id().as_bytes());
        hash.update(pin.service_key().as_bytes());
        hash.update(&(exact.as_bytes().len() as u64).to_be_bytes());
        hash.update(exact.as_bytes());
    }
    *hash.finalize().as_bytes()
}

/// Complete load result with usable services and retained per-source issues.
pub struct CatalogLoad {
    /// Only entries authenticated against their explicit installed/configured pin.
    pub catalog: MailboxCatalog,
    /// Unsupported or invalid entries; usable unrelated stores are retained.
    pub issues: Vec<CatalogIssue>,
}

/// A global input bound failure leaves the previous configuration untouched.
#[derive(Debug, thiserror::Error)]
#[error("mailbox catalog exceeds {MAX_CONFIGURED_STORES} configured stores")]
pub struct CatalogCapacity;

impl MailboxCatalog {
    /// Loads only installed/user-approved configuration and validates every signed entry.
    ///
    /// Pins must come from that configuration boundary, independently of these
    /// entries or a contact's introductions. No self-signature installs trust.
    /// Duplicate service sources freeze that service; unknown critical entries
    /// remain byte-exact without becoming corruption or blocking other stores.
    pub fn from_configuration(
        sources: Vec<(StorePin, CatalogBytes)>,
    ) -> Result<CatalogLoad, CatalogCapacity> {
        if sources.len() > MAX_CONFIGURED_STORES {
            return Err(CatalogCapacity);
        }
        let mut stores = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut issues = Vec::new();
        for (index, (pin, exact)) in sources.iter().enumerate() {
            let store = pin.store_id();
            if !seen.insert(store) {
                stores.remove(&store);
                issues.push(CatalogIssue {
                    index,
                    store,
                    problem: CatalogProblem::Duplicate,
                });
                continue;
            }
            match ConfiguredMailbox::validate(*pin, exact.clone()) {
                Ok(configured) => {
                    stores.insert(store, configured);
                }
                Err(problem) => issues.push(CatalogIssue {
                    index,
                    store,
                    problem,
                }),
            }
        }
        Ok(CatalogLoad {
            catalog: Self {
                fingerprint: fingerprint(&sources),
                sources,
                stores,
            },
            issues,
        })
    }

    /// Looks up one usable explicit service authority without interpreting a carried hint.
    pub fn get(&self, store: StoreId) -> Option<&ConfiguredMailbox> {
        self.stores.get(&store)
    }
    /// Local change token over exact configuration, never service or device authority.
    pub const fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    /// Returns a pin only for a complete understood, verified configuration entry.
    pub fn pin(&self, store: StoreId) -> Option<StorePin> {
        self.get(store).map(ConfiguredMailbox::pin)
    }
    /// Configured services in StoreId order; the placement owner chooses P/S.
    pub fn stores(&self) -> impl Iterator<Item = &ConfiguredMailbox> {
        self.stores.values()
    }
    /// Exact source entries, including unsupported/duplicate bytes, for feature-local handling.
    pub fn source_entries(&self) -> &[(StorePin, CatalogBytes)] {
        &self.sources
    }
}

#[cfg(test)]
mod tests;
