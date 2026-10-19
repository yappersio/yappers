//! Restart-reconstructible exact route authority for one current Accepted contact.

use hub_core::{
    codec::encode_canonical_body,
    hub_card::HubCard,
    ids::{AccountId, IrohEndpointId},
    manifest::{DeviceManifest, DeviceRouteEnvelope},
};
use hub_crypto::verify_hub_card;
use hub_viewbase::{GovernanceAuthoritySnapshot, validate_complete_governance};
use redb::ReadableDatabase;

use crate::{
    DeviceRouteSelector, HubCardStoreError, PeerGovernanceStoreError, Store, StoreError,
    account_view::{self, PreparedCurrentAcceptedContact, PreparedCurrentAcceptedContactError},
    device_route::prepared::{
        PreparedScopedRouteSelection, prepare_scoped_route_selection_in_read,
    },
    hub_card::{HubCardCurrentDescriptorGuard, current_with_descriptor_in_read},
    peer_governance::{
        PeerGovernanceFrontierGuard, frontier_matches_evidence, snapshot_with_guard_in_read,
    },
};

const PREPARED_ROUTE_AUTHORITY_DOMAIN: &str = "hub.prepared-accepted-contact-route-authority.v1";

/// Opaque proof that current Accepted-contact, peer-frontier, HubCard and exact
/// canonical route state name the same active stable device generation.
#[derive(Clone)]
pub struct PreparedAcceptedContactRouteAuthority {
    local_account: AccountId,
    peer_account: AccountId,
    authority: GovernanceAuthoritySnapshot,
    card: HubCard,
    selector: DeviceRouteSelector,
    stable_endpoint: IrohEndpointId,
    current_contact: PreparedCurrentAcceptedContact,
    frontier_guard: PeerGovernanceFrontierGuard,
    card_guard: HubCardCurrentDescriptorGuard,
    route: PreparedScopedRouteSelection,
    seal: [u8; 32],
}

impl PreparedAcceptedContactRouteAuthority {
    #[must_use]
    pub const fn local_account(&self) -> AccountId {
        self.local_account
    }

    #[must_use]
    pub const fn peer_account(&self) -> AccountId {
        self.peer_account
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

    #[must_use]
    pub const fn route(&self) -> &DeviceRouteEnvelope {
        self.route.route()
    }

    fn validate_seal(&self) -> Result<(), AcceptedContactRouteAuthorityError> {
        account_view::verify_prepared_current_accepted_contact(
            &self.current_contact,
            self.local_account,
            self.peer_account,
        )
        .map_err(map_contact_error)?;
        if self.local_account == self.peer_account
            || self.authority.account_id() != self.peer_account
            || self.card.unsigned.account_id != self.peer_account
            || self.selector.account_id != self.peer_account
            || self.route.route().unsigned.account_id != self.peer_account
            || self.route.route().unsigned.device_id != self.selector.device_id
            || self.route.route().unsigned.device_generation != self.selector.device_generation
            || self.frontier_guard.local_account() != self.local_account
            || self.frontier_guard.peer_account() != self.peer_account
            || self.frontier_guard.current_manifest() != Some(self.authority.manifest())
            || self.card_guard.account_id() != self.peer_account
            || self.card_guard.raw().is_none()
            || prepared_seal(self)? != self.seal
        {
            return Err(AcceptedContactRouteAuthorityError::InvalidPrepared);
        }
        verify_hub_card(&self.card, self.authority.manifest())?;
        Ok(())
    }
}

impl std::fmt::Debug for PreparedAcceptedContactRouteAuthority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedAcceptedContactRouteAuthority")
            .field("local_account", &self.local_account)
            .field("peer_account", &self.peer_account)
            .field("manifest_id", &self.authority.manifest().manifest_id)
            .field("selector", &self.selector)
            .field("stable_endpoint", &self.stable_endpoint)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Reconstruct one exact current Accepted-contact route proof from one
    /// durable read snapshot. This is valid after restart and owns no memory token.
    pub fn prepare_accepted_contact_route_authority(
        &self,
        local_account: AccountId,
        peer_account: AccountId,
        required_card: &HubCard,
        selector: DeviceRouteSelector,
        observed_now_ms: u64,
    ) -> Result<PreparedAcceptedContactRouteAuthority, AcceptedContactRouteAuthorityError> {
        let read = self.database().begin_read()?;
        prepare_current_in_read(
            &read,
            local_account,
            peer_account,
            required_card,
            selector,
            observed_now_ms,
        )
    }

    /// Freshly re-read every durable guard and return the exact selected route
    /// only when the sealed proof remains current.
    pub fn revalidate_accepted_contact_route_authority(
        &self,
        prepared: &PreparedAcceptedContactRouteAuthority,
        observed_now_ms: u64,
    ) -> Result<DeviceRouteEnvelope, AcceptedContactRouteAuthorityError> {
        prepared.validate_seal()?;
        let read = self.database().begin_read()?;
        let current = prepare_current_in_read(
            &read,
            prepared.local_account,
            prepared.peer_account,
            &prepared.card,
            prepared.selector,
            observed_now_ms,
        )?;
        if current.seal != prepared.seal {
            return Err(AcceptedContactRouteAuthorityError::PreparedStateChanged);
        }
        Ok(current.route.route().clone())
    }
}

fn prepare_current_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    peer_account: AccountId,
    required_card: &HubCard,
    selector: DeviceRouteSelector,
    observed_now_ms: u64,
) -> Result<PreparedAcceptedContactRouteAuthority, AcceptedContactRouteAuthorityError> {
    if local_account == peer_account || selector.account_id != peer_account || observed_now_ms == 0
    {
        return Err(AcceptedContactRouteAuthorityError::InvalidScope);
    }
    let current_contact =
        account_view::prepare_current_accepted_contact_in_read(read, local_account, peer_account)
            .map_err(map_contact_error)?;
    let (card_snapshot, card_guard) = current_with_descriptor_in_read(read, peer_account)?;
    let card_snapshot =
        card_snapshot.ok_or(AcceptedContactRouteAuthorityError::CurrentCardUnavailable)?;
    let (peer_snapshot, frontier_guard) =
        snapshot_with_guard_in_read(read, local_account, peer_account)?;
    let peer_snapshot =
        peer_snapshot.ok_or(AcceptedContactRouteAuthorityError::CurrentAuthorityUnavailable)?;
    if peer_snapshot.frontier.refresh_required
        || !frontier_matches_evidence(
            &peer_snapshot.frontier,
            local_account,
            peer_account,
            &peer_snapshot.operations,
        )?
    {
        return Err(AcceptedContactRouteAuthorityError::CurrentAuthorityUnavailable);
    }
    let authority = validate_complete_governance(peer_account, &peer_snapshot.operations)
        .map_err(|_| AcceptedContactRouteAuthorityError::AuthorityMismatch)?
        .authority_snapshot()
        .map_err(|_| AcceptedContactRouteAuthorityError::AuthorityMismatch)?;
    if card_snapshot.account_id() != peer_account
        || card_snapshot.manifest() != authority.manifest()
        || frontier_guard.current_manifest() != Some(authority.manifest())
        || card_guard.account_id() != peer_account
        || card_guard.raw().is_none()
        || !card_snapshot
            .cards()
            .iter()
            .any(|card| card == required_card)
    {
        return Err(AcceptedContactRouteAuthorityError::AuthorityMismatch);
    }
    verify_hub_card(required_card, authority.manifest())?;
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
        .ok_or(AcceptedContactRouteAuthorityError::SelectorNotActive)?;
    let stable_endpoint = stable.iroh_endpoint_id;
    let route = prepare_scoped_route_selection_in_read(
        read,
        &authority,
        selector,
        stable_endpoint,
        observed_now_ms,
    )?;
    let mut prepared = PreparedAcceptedContactRouteAuthority {
        local_account,
        peer_account,
        authority,
        card: required_card.clone(),
        selector,
        stable_endpoint,
        current_contact,
        frontier_guard,
        card_guard,
        route,
        seal: [0; 32],
    };
    prepared.seal = prepared_seal(&prepared)?;
    Ok(prepared)
}

fn prepared_seal(
    prepared: &PreparedAcceptedContactRouteAuthority,
) -> Result<[u8; 32], AcceptedContactRouteAuthorityError> {
    let manifest = encode_canonical_body(prepared.authority.manifest())?;
    let card = encode_canonical_body(&prepared.card)?;
    let frontier = prepared
        .frontier_guard
        .expected_frontier()
        .ok_or(AcceptedContactRouteAuthorityError::CurrentAuthorityUnavailable)?;
    let frontier = encode_canonical_body(frontier)?;
    let descriptor = prepared
        .card_guard
        .raw()
        .ok_or(AcceptedContactRouteAuthorityError::CurrentCardUnavailable)?;
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_ROUTE_AUTHORITY_DOMAIN);
    hash_part(&mut hasher, prepared.local_account.as_bytes());
    hash_part(&mut hasher, prepared.peer_account.as_bytes());
    hash_part(&mut hasher, &manifest);
    hash_part(&mut hasher, &card);
    hash_part(&mut hasher, prepared.selector.device_id.as_bytes());
    hash_part(
        &mut hasher,
        &prepared.selector.device_generation.to_be_bytes(),
    );
    hash_part(&mut hasher, prepared.stable_endpoint.as_bytes());
    hash_part(&mut hasher, &frontier);
    hash_part(&mut hasher, descriptor);
    hash_part(&mut hasher, &prepared.current_contact.digest());
    hash_part(&mut hasher, prepared.route.digest());
    Ok(*hasher.finalize().as_bytes())
}

fn hash_part(hasher: &mut blake3::Hasher, value: &[u8]) {
    hasher.update(&(value.len() as u64).to_be_bytes());
    hasher.update(value);
}

fn map_contact_error(
    error: PreparedCurrentAcceptedContactError,
) -> AcceptedContactRouteAuthorityError {
    match error {
        PreparedCurrentAcceptedContactError::Store(error) => {
            AcceptedContactRouteAuthorityError::Store(error)
        }
        PreparedCurrentAcceptedContactError::ContactNotAccepted => {
            AcceptedContactRouteAuthorityError::ContactNotAccepted
        }
        PreparedCurrentAcceptedContactError::PreparedStateChanged => {
            AcceptedContactRouteAuthorityError::PreparedStateChanged
        }
        PreparedCurrentAcceptedContactError::AccountViewUnavailable
        | PreparedCurrentAcceptedContactError::InvalidAccountView
        | PreparedCurrentAcceptedContactError::InvalidPrepared => {
            AcceptedContactRouteAuthorityError::CurrentAuthorityUnavailable
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AcceptedContactRouteAuthorityError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    DeviceRoute(#[from] crate::DeviceRouteStoreError),
    #[error(transparent)]
    HubCard(#[from] HubCardStoreError),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error("accepted-contact route authority scope is invalid")]
    InvalidScope,
    #[error("peer is not a current Accepted contact")]
    ContactNotAccepted,
    #[error("current peer authority is unavailable")]
    CurrentAuthorityUnavailable,
    #[error("current peer HubCard is unavailable")]
    CurrentCardUnavailable,
    #[error("current peer authority and HubCard do not match")]
    AuthorityMismatch,
    #[error("exact route selector is not active")]
    SelectorNotActive,
    #[error("prepared accepted-contact route authority changed")]
    PreparedStateChanged,
    #[error("prepared accepted-contact route authority is invalid")]
    InvalidPrepared,
}

store_error_from_redb!(AcceptedContactRouteAuthorityError);
