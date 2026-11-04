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
    peer_routes: BTreeMap<StoreId, MailboxRoute>,
    sources: Vec<(StorePin, CatalogBytes)>,
    stores: BTreeMap<StoreId, ConfiguredMailbox>,
    fingerprint: [u8; 32],
}
impl Default for MailboxCatalog {
    fn default() -> Self {
        Self {
            peer_routes: BTreeMap::new(),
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

/// Attempt-local route authenticated by configuration or a peer's account root.
#[derive(Clone)]
pub struct MailboxRoute {
    pin: StorePin,
    endpoints: Vec<IrohEndpointId>,
    relays: Vec<iroh::RelayUrl>,
}
impl MailboxRoute {
    /// Service key whose Describe must verify before any use.
    pub const fn pin(&self) -> StorePin {
        self.pin
    }
    /// Authenticated initial transport candidates.
    pub fn endpoints(&self) -> &[IrohEndpointId] {
        &self.endpoints
    }
    /// Relays scoped to this attempt, never the global relay settings.
    pub fn trusted_relays(&self) -> &[iroh::RelayUrl] {
        &self.relays
    }
}

impl MailboxCatalog {
    /// Adds only the account root's verified roster pin while paired devices prepare their slots.
    /// Its retained signed introduction also lets an offline device finish a closed allocation's read.
    pub fn with_account_roster(
        &self,
        account: hub_core::ids::AccountId,
        roster: &hub_core::mailbox::provisioning::RootSlotRoster,
    ) -> Result<Self, CatalogProblem> {
        if roster.ext.service_key.is_none() && roster.ext.account_signature.is_none() {
            return Ok(self.clone());
        }
        let service = hub_crypto::mailbox::verify_roster_account_binding(account, roster)?;
        let pin = StorePin::configured(roster.store_id, service);
        if self
            .pin(roster.store_id)
            .is_some_and(|existing| existing != pin)
        {
            return Err(CatalogProblem::Duplicate);
        }
        let mut scoped = self.clone();
        if scoped.route(roster.store_id).is_none() {
            let (endpoints, relays) = if let Some(exact) = &roster.ext.introduction {
                let intro = exact.decode()?;
                if intro.store_id != roster.store_id || intro.service_key != service.into_bytes() {
                    return Err(CatalogProblem::Endpoint);
                }
                hub_crypto::mailbox::verify_persistent(
                    service,
                    hub_crypto::mailbox::PersistentDomain::StoreIntroduction,
                    &[],
                    &intro.unsigned_bytes()?,
                    intro.signature,
                )?;
                let endpoint = IrohEndpointId::from_bytes(&intro.endpoint)
                    .map_err(|_| CatalogProblem::Endpoint)?;
                let relays = if intro.relay_hint.is_empty() {
                    Vec::new()
                } else {
                    let text = std::str::from_utf8(intro.relay_hint.as_slice())
                        .map_err(|_| CatalogProblem::RelayEncoding)?;
                    CustomRelays::parse(&[text])?.urls().to_vec()
                };
                (vec![endpoint], relays)
            } else {
                (Vec::new(), Vec::new())
            };
            scoped.peer_routes.insert(
                roster.store_id,
                MailboxRoute {
                    pin,
                    endpoints,
                    relays,
                },
            );
        }
        Ok(scoped)
    }
    /// Creates an ephemeral per-peer view from a verified root commitment.
    /// The configured catalog and its serialized source entries are unchanged.
    pub fn with_peer_access(
        &self,
        access: &hub_crypto::mailbox::VerifiedPeerMailboxAccess,
    ) -> Result<Self, CatalogProblem> {
        let mut scoped = self.clone();
        for route in access.locator().routes.as_slice() {
            let intro = route.decode()?.store.decode()?;
            let pin = StorePin::configured(
                intro.store_id,
                access.pin(intro.store_id).ok_or(CatalogProblem::Endpoint)?,
            );
            if self
                .pin(intro.store_id)
                .is_some_and(|existing| existing != pin)
            {
                return Err(CatalogProblem::Duplicate);
            }
            let endpoint = match IrohEndpointId::from_bytes(&intro.endpoint) {
                Ok(endpoint) => endpoint,
                // A carried hint cannot disable a usable explicitly pinned route to this service.
                Err(_) if self.get(intro.store_id).is_some() => continue,
                Err(_) => return Err(CatalogProblem::Endpoint),
            };
            let relays = if intro.relay_hint.is_empty() {
                Vec::new()
            } else {
                let text = std::str::from_utf8(intro.relay_hint.as_slice())
                    .map_err(|_| CatalogProblem::RelayEncoding)?;
                CustomRelays::parse(&[text])?.urls().to_vec()
            };
            scoped.peer_routes.insert(
                intro.store_id,
                MailboxRoute {
                    pin,
                    endpoints: vec![endpoint],
                    relays,
                },
            );
        }
        Ok(scoped)
    }

    /// Resolves a route within this configuration or explicit per-peer attempt view.
    pub fn route(&self, store: StoreId) -> Option<MailboxRoute> {
        self.peer_routes.get(&store).cloned().or_else(|| {
            self.get(store).map(|configured| MailboxRoute {
                pin: configured.pin,
                endpoints: configured.endpoints.clone(),
                relays: configured.relays.clone(),
            })
        })
    }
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
                peer_routes: BTreeMap::new(),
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
        self.peer_routes
            .get(&store)
            .map(|route| route.pin)
            .or_else(|| self.get(store).map(ConfiguredMailbox::pin))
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
