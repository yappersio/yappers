//! Exact current peer authority for outbound Iroh destinations.

use hub_core::{
    codec::{CanonicalWireError, encode_canonical_body},
    hub_card::HubCard,
    ids::{AccountId, IrohEndpointId},
    manifest::{DeviceManifest, DeviceRouteEnvelope},
};
use hub_crypto::{CryptoError, verify_hub_card};
use hub_viewbase::{GovernanceAuthoritySnapshot, validate_complete_governance};
use redb::{ReadableDatabase, WriteTransaction};

use crate::{
    DeviceRouteSelector, HubCardStoreError, PeerGovernanceStoreError, Store, StoreError,
    hub_card::{
        HubCardCurrentDescriptorGuard, assert_current_descriptor_in_write,
        current_with_descriptor_in_read,
    },
    peer_governance::{
        PeerGovernanceFrontierGuard, assert_frontier_guard_in_write, frontier_matches_evidence,
        snapshot_with_guard_in_read,
    },
};

const PREPARED_DESTINATION_DOMAIN: &str = "hub.prepared-peer-destination-authority.v1";

/// Opaque proof that one exact current peer HubCard and complete governance
/// snapshot name the same active stable device generation.
#[derive(Clone)]
pub struct PreparedPeerDestinationAuthority {
    local_account: AccountId,
    peer_account: AccountId,
    authority: GovernanceAuthoritySnapshot,
    card: HubCard,
    selector: DeviceRouteSelector,
    stable_endpoint: IrohEndpointId,
    frontier_guard: PeerGovernanceFrontierGuard,
    card_guard: HubCardCurrentDescriptorGuard,
    seal: [u8; 32],
}

impl PreparedPeerDestinationAuthority {
    #[must_use]
    pub const fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        self.authority.manifest()
    }

    #[must_use]
    pub const fn card(&self) -> &HubCard {
        &self.card
    }

    #[must_use]
    pub const fn selector(&self) -> DeviceRouteSelector {
        self.selector
    }

    #[must_use]
    pub const fn stable_endpoint(&self) -> IrohEndpointId {
        self.stable_endpoint
    }

    pub(crate) const fn authority(&self) -> &GovernanceAuthoritySnapshot {
        &self.authority
    }

    pub(crate) fn advertised_route(&self) -> Option<&DeviceRouteEnvelope> {
        self.card.unsigned.route.as_ref().filter(|route| {
            route.unsigned.account_id == self.selector.account_id
                && route.unsigned.device_id == self.selector.device_id
                && route.unsigned.device_generation == self.selector.device_generation
        })
    }

    pub(crate) fn assert_in_write(
        &self,
        write: &WriteTransaction,
    ) -> Result<(), PeerDestinationStoreError> {
        self.validate_seal()?;
        assert_frontier_guard_in_write(write, &self.frontier_guard)?;
        assert_current_descriptor_in_write(write, &self.card_guard)?;
        Ok(())
    }

    fn validate_seal(&self) -> Result<(), PeerDestinationStoreError> {
        let selected = self
            .authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == self.selector.device_id
                    && entry.device_generation == self.selector.device_generation
            });
        if self.local_account == self.peer_account
            || self.authority.account_id() != self.peer_account
            || self.frontier_guard.local_account() != self.local_account
            || self.frontier_guard.peer_account() != self.peer_account
            || self.frontier_guard.current_manifest() != Some(self.authority.manifest())
            || self.card_guard.account_id() != self.peer_account
            || self.card_guard.raw().is_none()
            || self.card.unsigned.account_id != self.peer_account
            || self.selector.account_id != self.peer_account
            || selected.is_none_or(|entry| entry.iroh_endpoint_id != self.stable_endpoint)
            || prepared_seal(
                self.local_account,
                self.peer_account,
                &self.authority,
                &self.card,
                self.selector,
                self.stable_endpoint,
                &self.frontier_guard,
                &self.card_guard,
            )? != self.seal
        {
            return Err(PeerDestinationStoreError::InvalidPreparedAuthority);
        }
        verify_hub_card(&self.card, self.authority.manifest())?;
        Ok(())
    }
}

impl std::fmt::Debug for PreparedPeerDestinationAuthority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedPeerDestinationAuthority")
            .field("local_account", &self.local_account)
            .field("peer_account", &self.peer_account)
            .field("manifest_id", &self.authority.manifest().manifest_id)
            .field("selector", &self.selector)
            .field("stable_endpoint", &self.stable_endpoint)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PeerDialSelection {
    Selected {
        endpoint: IrohEndpointId,
        route: Box<DeviceRouteEnvelope>,
    },
    EndpointOnly {
        endpoint: IrohEndpointId,
    },
}

impl PeerDialSelection {
    #[must_use]
    pub const fn endpoint(&self) -> IrohEndpointId {
        match self {
            Self::Selected { endpoint, .. } | Self::EndpointOnly { endpoint } => *endpoint,
        }
    }

    #[must_use]
    pub const fn route(&self) -> Option<&DeviceRouteEnvelope> {
        match self {
            Self::Selected { route, .. } => Some(route),
            Self::EndpointOnly { .. } => None,
        }
    }
}

/// Refresh-purpose identity proof. It permits only fetching public/current
/// root evidence from an active endpoint; it is never a data/mailbox permit.
#[derive(Clone)]
pub struct PreparedPeerRefreshAuthority {
    local_account: AccountId,
    peer_account: AccountId,
    authority: GovernanceAuthoritySnapshot,
    selector: DeviceRouteSelector,
    stable_endpoint: IrohEndpointId,
    frontier_guard: PeerGovernanceFrontierGuard,
    advertised: Option<DeviceRouteEnvelope>,
}
impl PreparedPeerRefreshAuthority {
    pub fn manifest(&self) -> &DeviceManifest {
        self.authority.manifest()
    }
    pub const fn selector(&self) -> DeviceRouteSelector {
        self.selector
    }
    pub const fn stable_endpoint(&self) -> IrohEndpointId {
        self.stable_endpoint
    }
    pub(crate) fn authority(&self) -> &GovernanceAuthoritySnapshot {
        &self.authority
    }
    pub(crate) fn advertised_route(&self) -> Option<&DeviceRouteEnvelope> {
        self.advertised.as_ref()
    }
    pub(crate) fn assert_in_write(
        &self,
        write: &WriteTransaction,
    ) -> Result<(), PeerDestinationStoreError> {
        if self.local_account == self.peer_account
            || self.selector.account_id != self.peer_account
            || self.frontier_guard.local_account() != self.local_account
            || self.frontier_guard.peer_account() != self.peer_account
            || self.frontier_guard.current_manifest() != Some(self.authority.manifest())
            || !self
                .authority
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| {
                    entry.device_id == self.selector.device_id
                        && entry.device_generation == self.selector.device_generation
                        && entry.iroh_endpoint_id == self.stable_endpoint
                })
        {
            return Err(PeerDestinationStoreError::InvalidPreparedAuthority);
        }
        assert_frontier_guard_in_write(write, &self.frontier_guard)?;
        Ok(())
    }
}
impl std::fmt::Debug for PreparedPeerRefreshAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedPeerRefreshAuthority")
            .field("peer_account", &self.peer_account)
            .field("selector", &self.selector)
            .field("stable_endpoint", &self.stable_endpoint)
            .finish_non_exhaustive()
    }
}

pub struct PeerDestinationRepository<'store> {
    store: &'store Store,
}

impl<'store> PeerDestinationRepository<'store> {
    #[must_use]
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// Freeze one exact current peer destination from one read transaction.
    pub fn prepare_current(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        required_card: Option<&HubCard>,
    ) -> Result<PreparedPeerDestinationAuthority, PeerDestinationStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        prepare_current_in_read(&read, local_account, peer_account, required_card, None)
    }

    /// One current-root-authorized recipient device, including a sibling that
    /// has no independently cached HubCard. Exact current card/frontier equality
    /// remains mandatory; this is never a stale-card refresh or mailbox permit.
    pub fn prepare_current_device(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        selector: DeviceRouteSelector,
    ) -> Result<PreparedPeerDestinationAuthority, PeerDestinationStoreError> {
        if selector.account_id != peer_account {
            return Err(PeerDestinationStoreError::InvalidScope);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        prepare_current_in_read(&read, local_account, peer_account, None, Some(selector))
    }

    /// Derive refresh-only identity from complete current peer governance even
    /// while the newest verified card names an ancestor manifest. No data grant.
    pub fn prepare_current_refresh_device(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        selector: DeviceRouteSelector,
    ) -> Result<PreparedPeerRefreshAuthority, PeerDestinationStoreError> {
        if local_account == peer_account || selector.account_id != peer_account {
            return Err(PeerDestinationStoreError::InvalidScope);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let (snapshot, frontier_guard) =
            snapshot_with_guard_in_read(&read, local_account, peer_account)?;
        let snapshot = snapshot.ok_or(PeerDestinationStoreError::CurrentAuthorityUnavailable)?;
        if snapshot.frontier.refresh_required {
            return Err(PeerDestinationStoreError::RefreshRequired);
        }
        if !frontier_matches_evidence(
            &snapshot.frontier,
            local_account,
            peer_account,
            &snapshot.operations,
        )? {
            return Err(PeerDestinationStoreError::AuthorityMismatch);
        }
        let authority = validate_complete_governance(peer_account, &snapshot.operations)
            .map_err(|_| PeerDestinationStoreError::AuthorityMismatch)?
            .authority_snapshot()
            .map_err(|_| PeerDestinationStoreError::AuthorityMismatch)?;
        if frontier_guard.current_manifest() != Some(authority.manifest()) {
            return Err(PeerDestinationStoreError::AuthorityMismatch);
        }
        let entry = authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == selector.device_id
                    && entry.device_generation == selector.device_generation
            })
            .ok_or(PeerDestinationStoreError::SignerNotActive)?;
        let endpoint = entry.iroh_endpoint_id;
        let (card_snapshot, _) = current_with_descriptor_in_read(&read, peer_account)?;
        // Candidate hints are independently revalidated against current root
        // device authority by the route selector, not trusted because cached.
        let advertised = card_snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .cards()
                .iter()
                .filter_map(|card| card.unsigned.route.as_ref())
                .filter(|route| {
                    route.unsigned.account_id == peer_account
                        && route.unsigned.device_id == selector.device_id
                        && route.unsigned.device_generation == selector.device_generation
                })
                .max_by_key(|route| route.unsigned.route_generation)
                .cloned()
        });
        Ok(PreparedPeerRefreshAuthority {
            local_account,
            peer_account,
            authority,
            selector,
            stable_endpoint: endpoint,
            frontier_guard,
            advertised,
        })
    }

    /// Re-read both guards and full authority without mutating route state.
    pub fn revalidate(
        &self,
        prepared: &PreparedPeerDestinationAuthority,
    ) -> Result<(), PeerDestinationStoreError> {
        prepared.validate_seal()?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let current = prepare_current_in_read(
            &read,
            prepared.local_account,
            prepared.peer_account,
            Some(&prepared.card),
            Some(prepared.selector),
        )?;
        if current.seal != prepared.seal {
            return Err(PeerDestinationStoreError::PreparedStateChanged);
        }
        Ok(())
    }
}

fn prepare_current_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
    required_card: Option<&HubCard>,
    selected_device: Option<DeviceRouteSelector>,
) -> Result<PreparedPeerDestinationAuthority, PeerDestinationStoreError> {
    if local_account == peer_account {
        return Err(PeerDestinationStoreError::InvalidScope);
    }

    let (card_snapshot, card_guard) = current_with_descriptor_in_read(read, peer_account)?;
    let card_snapshot = card_snapshot.ok_or(PeerDestinationStoreError::CurrentCardUnavailable)?;
    let (peer_snapshot, frontier_guard) =
        snapshot_with_guard_in_read(read, local_account, peer_account)?;
    let peer_snapshot =
        peer_snapshot.ok_or(PeerDestinationStoreError::CurrentAuthorityUnavailable)?;
    if peer_snapshot.frontier.refresh_required {
        return Err(PeerDestinationStoreError::RefreshRequired);
    }
    if !frontier_matches_evidence(
        &peer_snapshot.frontier,
        local_account,
        peer_account,
        &peer_snapshot.operations,
    )? {
        return Err(PeerDestinationStoreError::AuthorityMismatch);
    }
    let authority = validate_complete_governance(peer_account, &peer_snapshot.operations)
        .map_err(|_| PeerDestinationStoreError::AuthorityMismatch)?
        .authority_snapshot()
        .map_err(|_| PeerDestinationStoreError::AuthorityMismatch)?;
    if card_snapshot.account_id() != peer_account
        || card_snapshot.manifest() != authority.manifest()
        || frontier_guard.current_manifest() != Some(authority.manifest())
        || card_guard.account_id() != peer_account
        || card_guard.raw().is_none()
    {
        return Err(PeerDestinationStoreError::AuthorityMismatch);
    }

    let card = match required_card {
        Some(required) => card_snapshot
            .cards()
            .iter()
            .find(|card| *card == required)
            .cloned()
            .ok_or(PeerDestinationStoreError::RequiredCardNotCurrent)?,
        None => card_snapshot
            .cards()
            .iter()
            .find(|card| {
                selected_device.is_some_and(|selector| {
                    card.unsigned.signer_device_id == selector.device_id
                        && card.unsigned.signer_device_generation == selector.device_generation
                })
            })
            .or_else(|| card_snapshot.cards().first())
            .cloned()
            .ok_or(PeerDestinationStoreError::CurrentCardUnavailable)?,
    };
    verify_hub_card(&card, authority.manifest())?;
    let selector = selected_device.unwrap_or(DeviceRouteSelector {
        account_id: peer_account,
        device_id: card.unsigned.signer_device_id,
        device_generation: card.unsigned.signer_device_generation,
    });
    if selector.account_id != peer_account {
        return Err(PeerDestinationStoreError::InvalidScope);
    }
    let stable = authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == selector.device_id
                && entry.device_generation == selector.device_generation
        })
        .ok_or(PeerDestinationStoreError::SignerNotActive)?;
    if selected_device.is_none()
        && (stable.signing_public_key != card.unsigned.signer_public_key
            || stable.iroh_endpoint_id != card.unsigned.iroh_endpoint_id)
    {
        return Err(PeerDestinationStoreError::AuthorityMismatch);
    }
    let stable_endpoint = stable.iroh_endpoint_id;
    let seal = prepared_seal(
        local_account,
        peer_account,
        &authority,
        &card,
        selector,
        stable_endpoint,
        &frontier_guard,
        &card_guard,
    )?;
    Ok(PreparedPeerDestinationAuthority {
        local_account,
        peer_account,
        authority,
        card,
        selector,
        stable_endpoint,
        frontier_guard,
        card_guard,
        seal,
    })
}

#[allow(clippy::too_many_arguments)]
fn prepared_seal(
    local_account: AccountId,
    peer_account: AccountId,
    authority: &GovernanceAuthoritySnapshot,
    card: &HubCard,
    selector: DeviceRouteSelector,
    stable_endpoint: IrohEndpointId,
    frontier_guard: &PeerGovernanceFrontierGuard,
    card_guard: &HubCardCurrentDescriptorGuard,
) -> Result<[u8; 32], PeerDestinationStoreError> {
    let manifest = encode_canonical_body(authority.manifest())?;
    let card = encode_canonical_body(card)?;
    let frontier = frontier_guard
        .expected_frontier()
        .ok_or(PeerDestinationStoreError::CurrentAuthorityUnavailable)?;
    let frontier = encode_canonical_body(frontier)?;
    let descriptor = card_guard
        .raw()
        .ok_or(PeerDestinationStoreError::CurrentCardUnavailable)?;
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_DESTINATION_DOMAIN);
    hash_part(&mut hasher, local_account.as_bytes());
    hash_part(&mut hasher, peer_account.as_bytes());
    hash_part(&mut hasher, &manifest);
    hash_part(&mut hasher, &card);
    hash_part(&mut hasher, selector.device_id.as_bytes());
    hash_part(&mut hasher, &selector.device_generation.to_be_bytes());
    hash_part(&mut hasher, stable_endpoint.as_bytes());
    hash_part(&mut hasher, &frontier);
    hash_part(&mut hasher, descriptor);
    Ok(*hasher.finalize().as_bytes())
}

fn hash_part(hasher: &mut blake3::Hasher, value: &[u8]) {
    hasher.update(&(value.len() as u64).to_be_bytes());
    hasher.update(value);
}

#[derive(Debug, thiserror::Error)]
pub enum PeerDestinationStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    HubCard(#[from] HubCardStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceStoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    DeviceRoute(#[from] crate::DeviceRouteStoreError),
    #[error("peer destination requires distinct local and peer accounts")]
    InvalidScope,
    #[error("current peer HubCard is unavailable")]
    CurrentCardUnavailable,
    #[error("required HubCard is not in the exact current descriptor")]
    RequiredCardNotCurrent,
    #[error("complete current peer authority is unavailable")]
    CurrentAuthorityUnavailable,
    #[error("peer authority refresh is required before dialing")]
    RefreshRequired,
    #[error("peer HubCard and complete governance authority do not match")]
    AuthorityMismatch,
    #[error("peer HubCard signer is not an active stable device generation")]
    SignerNotActive,
    #[error("prepared peer destination authority is invalid")]
    InvalidPreparedAuthority,
    #[error("prepared peer destination authority changed")]
    PreparedStateChanged,
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::{GovernanceRefs, RootGovernanceEnvelope},
        hub_card::HubCardUnsigned,
        ids::MailboxInboxId,
        manifest::{
            DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, DirectAddresses,
            RelayUrls,
        },
        wire::{FriendSubmissionSecret, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, CryptographicallyVerifiedHubCard, DeviceKeyBundle, EntropyError,
        EntropySource, RootSigningKey, verify_hub_card,
    };
    use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};

    use super::*;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    struct Fixture {
        root: RootSigningKey,
        device: DeviceKeyBundle,
        endpoint: IrohEndpointId,
        mailbox: MailboxInboxId,
        governance: Vec<RootGovernanceEnvelope>,
        manifest: ValidatedManifest,
    }

    impl Fixture {
        fn new() -> Self {
            let root = AccountMnemonic::generate(&mut PatternEntropy(10))
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
            let endpoint = IrohEndpointId::from_bytes([30; 32]);
            let mailbox = MailboxInboxId::from_bytes([31; 32]);
            let authorize = root
                .authorize_device(
                    &device,
                    endpoint,
                    mailbox,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let governance = vec![authorize];
            let manifest = validate_complete_governance(root.account_id(), &governance)
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
            let mut catalog = ManifestCatalog::new();
            catalog.validate_and_insert(&manifest, &governance).unwrap();
            let manifest = catalog.validated_manifest(manifest.manifest_id).unwrap();
            Self {
                root,
                device,
                endpoint,
                mailbox,
                governance,
                manifest,
            }
        }

        fn route(
            &self,
            generation: u64,
            issued_at_ms: u64,
            expires_at_ms: u64,
        ) -> DeviceRouteEnvelope {
            self.device
                .sign_device_route(DeviceRouteUnsigned {
                    version: WireVersion::new(),
                    account_id: self.root.account_id(),
                    device_id: self.device.device_id(),
                    device_generation: self.device.generation(),
                    route_generation: generation,
                    issued_at_ms,
                    expires_at_ms,
                    hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                    direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
                    relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                })
                .unwrap()
        }

        fn card(
            &self,
            route: Option<DeviceRouteEnvelope>,
            rotation_epoch: u32,
        ) -> CryptographicallyVerifiedHubCard {
            let card = self
                .device
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: self.root.account_id(),
                    rotation_epoch,
                    signer_device_id: self.device.device_id(),
                    signer_device_generation: self.device.generation(),
                    signer_public_key: self.device.signing_key().public_key(),
                    iroh_endpoint_id: self.endpoint,
                    route,
                    manifest_id: self.manifest.manifest_id(),
                    manifest_generation: self.manifest.manifest().id_body.generation,
                    inline_manifest_proof: None,
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([40; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                    mailbox_inbox_id: self.mailbox,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([41; 16]),
                })
                .unwrap();
            verify_hub_card(&card, self.manifest.manifest()).unwrap()
        }

        fn install(&self, store: &Store, card: &CryptographicallyVerifiedHubCard) {
            store
                .hub_cards()
                .put_bootstrap_contact(
                    AccountId::from_bytes([90; 32]),
                    &self.manifest,
                    card,
                    &self.governance,
                )
                .unwrap();
        }

        fn advanced_governance(&self) -> Vec<RootGovernanceEnvelope> {
            let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(50)).unwrap();
            let authorize = self
                .root
                .authorize_device(
                    &second,
                    IrohEndpointId::from_bytes([51; 32]),
                    self.mailbox,
                    GovernanceRefs::new(vec![self.governance[0].unsigned.governance_op_id])
                        .unwrap(),
                    1,
                )
                .unwrap();
            let mut governance = vec![self.governance[0].clone(), authorize];
            governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
            governance
        }
    }

    const LOCAL: AccountId = AccountId::from_bytes([90; 32]);

    #[test]
    fn prepared_destination_admits_route_then_expires_to_endpoint_only() {
        let fixture = Fixture::new();
        let card = fixture.card(Some(fixture.route(1, 10, 1_000)), 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &card);

        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(card.card()))
            .unwrap();
        store.peer_destinations().revalidate(&prepared).unwrap();
        let selected = store
            .device_routes()
            .resolve_peer_for_dial(&prepared, 100)
            .unwrap();
        assert_eq!(selected.endpoint(), fixture.endpoint);
        assert_eq!(selected.route(), card.card().unsigned.route.as_ref());

        let expired = store
            .device_routes()
            .resolve_peer_for_dial(&prepared, 1_000)
            .unwrap();
        assert!(matches!(expired, PeerDialSelection::EndpointOnly { .. }));
        assert!(matches!(
            store
                .device_routes()
                .resolve_peer_failover_for_dial(&prepared, 1_000),
            Err(PeerDestinationStoreError::DeviceRoute(
                crate::DeviceRouteStoreError::RouteExpired { generation: 1 }
            ))
        ));
        assert!(
            store
                .device_routes()
                .state(prepared.selector())
                .unwrap()
                .unwrap()
                .expired()
        );
    }

    #[test]
    fn peer_frontier_race_rejects_before_route_mutation() {
        let fixture = Fixture::new();
        let card = fixture.card(Some(fixture.route(1, 10, 1_000)), 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &card);
        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(card.card()))
            .unwrap();

        store
            .peer_governance()
            .merge_verified_closure(
                LOCAL,
                fixture.root.account_id(),
                &fixture.advanced_governance(),
            )
            .unwrap();
        assert!(matches!(
            store.device_routes().resolve_peer_for_dial(&prepared, 100),
            Err(PeerDestinationStoreError::PeerGovernance(
                PeerGovernanceStoreError::FrontierChanged
            ))
        ));
        assert!(
            store
                .device_routes()
                .state(prepared.selector())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn invalid_future_route_is_hard_failure_not_endpoint_fallback() {
        let fixture = Fixture::new();
        let card = fixture.card(Some(fixture.route(1, 300_002, 900_002)), 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &card);
        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(card.card()))
            .unwrap();

        assert!(matches!(
            store.device_routes().resolve_peer_for_dial(&prepared, 1),
            Err(PeerDestinationStoreError::DeviceRoute(
                crate::DeviceRouteStoreError::IssuedTooFarInFuture { .. }
            ))
        ));
        assert!(
            store
                .device_routes()
                .state(prepared.selector())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn lower_advertised_route_keeps_higher_cached_selection_unchanged() {
        let fixture = Fixture::new();
        let higher = fixture.route(2, 10, 1_000);
        let lower = fixture.card(Some(fixture.route(1, 10, 1_000)), 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &lower);
        store
            .governance()
            .append(&fixture.governance[0], &[])
            .unwrap();
        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(lower.card()))
            .unwrap();
        store
            .device_routes()
            .admit(prepared.authority(), &higher, 100)
            .unwrap();
        let expected = store.device_routes().state(prepared.selector()).unwrap();

        let selection = store
            .device_routes()
            .resolve_peer_for_dial(&prepared, 101)
            .unwrap();

        assert_eq!(selection.route(), Some(&higher));
        assert_eq!(
            store.device_routes().state(prepared.selector()).unwrap(),
            expected
        );
    }

    #[test]
    fn lower_hint_after_higher_expired_tombstone_falls_back_without_lowering_fence() {
        let fixture = Fixture::new();
        let higher = fixture.route(2, 10, 100);
        let lower = fixture.card(Some(fixture.route(1, 10, 1_000)), 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &lower);
        store
            .governance()
            .append(&fixture.governance[0], &[])
            .unwrap();
        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(lower.card()))
            .unwrap();
        store
            .device_routes()
            .admit(prepared.authority(), &higher, 10)
            .unwrap();
        let fresh = store
            .device_routes()
            .state(prepared.selector())
            .unwrap()
            .expect("route state should exist");

        assert_eq!(
            store
                .device_routes()
                .resolve_peer_for_dial(&prepared, 100)
                .unwrap(),
            PeerDialSelection::EndpointOnly {
                endpoint: fixture.endpoint,
            }
        );
        let tombstone = store
            .device_routes()
            .state(prepared.selector())
            .unwrap()
            .expect("route state should exist");
        assert_eq!(tombstone.maximum_generation(), fresh.maximum_generation());
        assert_eq!(tombstone.selected_digest(), fresh.selected_digest());
        assert!(tombstone.selected_envelope().is_none());
        assert!(tombstone.selection_expires_at_ms().is_none());
        assert!(tombstone.expired());

        assert_eq!(
            store
                .device_routes()
                .state(prepared.selector())
                .unwrap()
                .expect("route state should exist"),
            tombstone
        );
        assert_eq!(
            store
                .device_routes()
                .resolve_peer_for_dial(&prepared, 99)
                .unwrap(),
            PeerDialSelection::EndpointOnly {
                endpoint: fixture.endpoint,
            }
        );
        assert_eq!(
            store
                .device_routes()
                .state(prepared.selector())
                .unwrap()
                .expect("route state should exist"),
            tombstone
        );
    }

    #[test]
    fn equal_generation_third_digest_conflicts_without_state_mutation() {
        let fixture = Fixture::new();
        let first = fixture.route(1, 10, 1_000);
        let second = fixture.route(1, 11, 1_000);
        let third = fixture.card(Some(fixture.route(1, 12, 1_000)), 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &third);
        store
            .governance()
            .append(&fixture.governance[0], &[])
            .unwrap();
        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(third.card()))
            .unwrap();
        store
            .device_routes()
            .admit(prepared.authority(), &first, 100)
            .unwrap();
        store
            .device_routes()
            .admit(prepared.authority(), &second, 100)
            .unwrap();
        let conflicted = store.device_routes().state(prepared.selector()).unwrap();

        assert!(matches!(
            store.device_routes().resolve_peer_for_dial(&prepared, 100),
            Err(PeerDestinationStoreError::DeviceRoute(
                crate::DeviceRouteStoreError::RouteGenerationConflicted { generation: 1 }
            ))
        ));
        assert!(matches!(
            store
                .device_routes()
                .resolve_peer_failover_for_dial(&prepared, 100),
            Err(PeerDestinationStoreError::DeviceRoute(
                crate::DeviceRouteStoreError::RouteGenerationConflicted { generation: 1 }
            ))
        ));
        assert_eq!(
            store.device_routes().state(prepared.selector()).unwrap(),
            conflicted
        );
    }

    #[test]
    fn no_advertised_route_without_cache_is_endpoint_only_without_row() {
        let fixture = Fixture::new();
        let card = fixture.card(None, 1);
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        fixture.install(&store, &card);

        let prepared = store
            .peer_destinations()
            .prepare_current(LOCAL, fixture.root.account_id(), Some(card.card()))
            .unwrap();
        assert_eq!(
            store
                .device_routes()
                .resolve_peer_for_dial(&prepared, 100)
                .unwrap(),
            PeerDialSelection::EndpointOnly {
                endpoint: fixture.endpoint,
            }
        );
        assert_eq!(
            store
                .device_routes()
                .resolve_peer_failover_for_dial(&prepared, 100)
                .unwrap(),
            PeerDialSelection::EndpointOnly {
                endpoint: fixture.endpoint,
            }
        );
        assert!(
            store
                .device_routes()
                .state(prepared.selector())
                .unwrap()
                .is_none()
        );
    }
}
