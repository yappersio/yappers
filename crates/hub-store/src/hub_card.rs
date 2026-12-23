//! Durable monotonic route evidence for imported HubCards.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::GovernanceEnvelope,
    hub_card::HubCard,
    hub_card_governance_bootstrap::derive_hub_card_hash,
    ids::{AccountId, DeviceId, GovernanceOpId, HubCardHash, ManifestId},
    limits::{ACTIVE_DEVICES, DEVICE_MANIFEST_BODY_BYTES, HUB_CARD_NETWORK_BODY_BYTES},
    manifest::{DeviceManifest, DeviceRouteEnvelope, ManifestGovernanceProof},
    manifest_authority::ManifestAuthorityCommitment,
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
};
use hub_crypto::{CryptoError, CryptographicallyVerifiedHubCard, check_hub_card};
use hub_viewbase::{
    GovernanceAuthoritySnapshot, GovernanceCasSnapshot, ManifestCatalog,
    ValidatedGovernanceClosure, ValidatedManifest, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{
    Store, StoreError,
    device_route::prepared::{
        PreparedRouteAdmission, apply_checked_route_admission_in_write,
        check_route_admission_in_write, prepare_route_admission_in_read,
    },
    schema,
};

pub(crate) mod local_route;
mod state;
pub(crate) mod stored;
use stored::{decode_stored_value, decode_value};

use state::{
    ProposedEvaluation, current_snapshot, evaluate_proposed, reachable_governance, stale_route_keys,
};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 4;
const DETACHED_AUTHORITY_TAG: u8 = 1;
const DETACHED_AUTHORITY_HEADER_BYTES: usize = 1 + AccountId::BYTE_LEN + 4 + 4 + 4;
const KEY_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4 + 32;
const CARD_KEY_DOMAIN: &str = "hub.hub-card-cache-key.v1";
const CURRENT_DESCRIPTOR_VERSION: u16 = 1;
const CURRENT_DESCRIPTOR_DOMAIN: &str = "hub.hub-card-current-descriptor.v1";
const CURRENT_DESCRIPTOR_HEADER_BYTES: usize = 2 + 8;
const CURRENT_DESCRIPTOR_REVISION_KEY: &[u8] = b"revision";
const CURRENT_DESCRIPTOR_REVISION_DOMAIN: &str = "hub.hub-card-current-revision.v1";
const CURRENT_DESCRIPTOR_REVISION_BYTES: usize = 2 + 8 + 32;
/// The card table's row and byte totals, kept beside the descriptors and updated in the write
/// that changes a card row, so a card write reads one row instead of summing the whole table
/// (decision 2026-11-22: one friend's card costs the same at 10,000 friends as at 1,000).
const CARD_TOTALS_KEY: &[u8] = b"totals";
const CARD_TOTALS_VERSION: u16 = 1;
/// bound: object -- the size of one item; nothing accumulates.
const CARD_TOTALS_BYTES: usize = 2 + 8 + 8;
/// The revision row and the totals row sit beside the per-account descriptors.
const CURRENT_DESCRIPTOR_SPECIAL_ROWS: usize = 2;
const PREPARED_MUTATION_DIGEST_DOMAIN: &str = "hub.prepared-hub-card-mutation.v1";
const PREPARED_BATCH_DIGEST_DOMAIN: &str = "hub.prepared-hub-card-batch.v1";
const PREPARED_CONTACT_DIGEST_DOMAIN: &str = "hub.prepared-hub-card-contact.v1";
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_PREPARED_WRITE_ATTEMPTS: usize = 4;

// A descriptor carries one selected route plus at most one binding per active
// device. It never carries whole historical rows or inline governance proofs.
/// bound: object -- the size of one item; nothing accumulates.
const MAX_CURRENT_DESCRIPTOR_BYTES: usize = CURRENT_DESCRIPTOR_HEADER_BYTES
    + 32
    + 1
    + AccountId::BYTE_LEN
    + (ACTIVE_DEVICES + 1) * HUB_CARD_NETWORK_BODY_BYTES;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_STORED_HUB_CARD_BYTES: usize = VALUE_HEADER_BYTES
    + HUB_CARD_NETWORK_BODY_BYTES
    + DETACHED_AUTHORITY_HEADER_BYTES
    + DEVICE_MANIFEST_BODY_BYTES
    + MAX_PEER_GOVERNANCE_RECORDS * 32
    + CARD_BASE_MAX_BYTES;
/// The pruned base a detached authority row carries: its covered heads and one digest per device
/// generation of its table, each with a length prefix.
/// bound: object -- the size of one item; nothing accumulates.
const CARD_BASE_MAX_BYTES: usize =
    4 + hub_core::limits::GOVERNANCE_HEADS_PARENTS * 32 + 4 + MAX_PEER_GOVERNANCE_RECORDS * 32;
const CARD_BASE_DEVICE_DOMAIN: &str = "hub.hub-card-base-device.v1";

/// bound: live -- one per live contact device or met member; freed when the contact goes.
pub const MAX_HUB_CARDS_PER_ACCOUNT: usize = 128;
/// Every relationship peer's cards (a few devices each) beside Space members met without one:
/// decision 2026-11-22, a full friend list never fills the card store.
///
/// bound: live -- one per live contact device or met member; freed when the contact goes.
pub const MAX_HUB_CARDS_TOTAL: usize = 4 * hub_core::limits::MAX_RELATIONSHIP_PEERS;
/// The card rows kept for relationship peers alone: a card of an account that is no relationship
/// peer here (a code resolved, a stranger's request) never grows the table past
/// `MAX_HUB_CARDS_TOTAL - FRIEND_CARD_RESERVE`, so friends' cards are never crowded out. Two
/// devices' cards for every friend of a full list.
pub const FRIEND_CARD_RESERVE: usize = 2 * hub_core::limits::MAX_RELATIONSHIP_PEERS;
const _: () = assert!(FRIEND_CARD_RESERVE < MAX_HUB_CARDS_TOTAL);
/// bound: live -- one per live contact device or met member; freed when the contact goes.
pub const MAX_HUB_CARD_BYTES_PER_ACCOUNT: usize = 16 * 1024 * 1024;
/// bound: live -- one per live contact device or met member; freed when the contact goes.
pub const MAX_HUB_CARD_BYTES_TOTAL: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubCardPutOutcome {
    Inserted,
    Updated,
    AlreadyPresent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalRouteInstallOutcome {
    Installed(HubCardPutOutcome),
    RemovedConflict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTransportRouteInstallReport {
    pub device_route: Option<crate::DeviceRouteInstallOutcome>,
    pub route: LocalRouteInstallOutcome,
}

#[derive(Clone, Debug)]
enum PreparedLocalRouteInstall {
    Install(Box<local_route::PreparedLocalRouteMutation>),
    RemoveConflict(Box<local_route::PreparedConflictedLocalRouteRemoval>),
}

#[derive(Clone, Debug)]
struct PreparedLocalTransportRouteInstall {
    account_id: AccountId,
    authority: GovernanceAuthoritySnapshot,
    device_route: Option<PreparedRouteAdmission>,
    route: PreparedLocalRouteInstall,
    digest: [u8; 32],
}

#[derive(Clone)]
pub struct HubCardSnapshot {
    account_id: AccountId,
    manifest_id: ManifestId,
    manifest_generation: u32,
    manifest: DeviceManifest,
    rotation_epoch: u32,
    cards: Vec<HubCard>,
    device_routes: Vec<DeviceRouteEnvelope>,
}

/// M-07: the store keeps a card, and its manifest, only after the governance validation its
/// put requires (a validated manifest or closure), so a held snapshot's manifest is one.
impl hub_crypto::GovernanceValidatedManifest for HubCardSnapshot {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

impl HubCardSnapshot {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub const fn manifest_id(&self) -> ManifestId {
        self.manifest_id
    }

    #[must_use]
    pub const fn manifest_generation(&self) -> u32 {
        self.manifest_generation
    }

    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        &self.manifest
    }

    #[must_use]
    pub const fn rotation_epoch(&self) -> u32 {
        self.rotation_epoch
    }

    #[must_use]
    pub fn cards(&self) -> &[HubCard] {
        &self.cards
    }

    #[must_use]
    pub fn device_routes(&self) -> &[DeviceRouteEnvelope] {
        &self.device_routes
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HubCardCurrentDescriptorGuard {
    account_id: AccountId,
    raw: Option<Vec<u8>>,
}

impl HubCardCurrentDescriptorGuard {
    pub(crate) const fn account_id(&self) -> AccountId {
        self.account_id
    }

    pub(crate) fn raw(&self) -> Option<&[u8]> {
        self.raw.as_deref()
    }
}

impl std::fmt::Debug for HubCardSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HubCardSnapshot")
            .field("account_id", &self.account_id)
            .field("manifest_id", &self.manifest_id)
            .field("manifest_generation", &self.manifest_generation)
            .field("rotation_epoch", &self.rotation_epoch)
            .field("card_count", &self.cards.len())
            .field("device_route_count", &self.device_routes.len())
            .finish()
    }
}

pub struct HubCardRepository<'store> {
    store: &'store Store,
}

/// Read-validated cross-account HubCard mutation for one bootstrap contact.
///
/// This token is intentionally opaque. It can only be checked and applied by
/// a store-owned composite write transaction.
#[derive(Clone)]
pub struct PreparedHubCardContact {
    local_account: AccountId,
    peer_account: AccountId,
    card_hash: HubCardHash,
    manifest_id: ManifestId,
    manifest_generation: u32,
    signer_device_id: DeviceId,
    signer_device_generation: u32,
    historical_authority_commitment: ManifestAuthorityCommitment,
    historical_governance_cas_snapshot: GovernanceCasSnapshot,
    mutation: PreparedHubCardMutation,
    digest: [u8; 32],
}

impl std::fmt::Debug for PreparedHubCardContact {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedHubCardContact")
            .field("local_account", &self.local_account)
            .field("peer_account", &self.peer_account)
            .field("card_hash", &self.card_hash)
            .field("manifest_id", &self.manifest_id)
            .field("manifest_generation", &self.manifest_generation)
            .field("signer_device_id", &self.signer_device_id)
            .field("signer_device_generation", &self.signer_device_generation)
            .field(
                "historical_authority_commitment",
                &self.historical_authority_commitment,
            )
            .field(
                "historical_governance_cas_snapshot",
                &self.historical_governance_cas_snapshot,
            )
            .field("mutation", &"<redacted>")
            .field("digest", &self.digest)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PreparedHubCardContactBindingError {
    #[error("prepared HubCard contact binding mismatch")]
    BindingMismatch,
    #[error("prepared HubCard contact authority mismatch")]
    AuthorityMismatch,
    #[error(transparent)]
    Store(#[from] HubCardStoreError),
}

impl<'store> HubCardRepository<'store> {
    #[must_use]
    pub const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn put(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        self.put_inner(validated_manifest, verified_card)
    }

    pub fn put_current_local_route(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        if validated_manifest.manifest() != verified_card.resolved_manifest()
            || verified_card.card().unsigned.account_id
                != validated_manifest.manifest().id_body.account_id
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        let read = self.store.database().begin_read()?;
        let prepared_route = local_route::prepare_refresh_route_in_read(
            &read,
            validated_manifest,
            verified_card.card(),
            &[],
        )?;
        drop(read);
        let write = crate::durable_write(&self.store.database())?;
        let checked = local_route::check_prepared_refresh_route_in_write(&write, &prepared_route)?;
        let outcome = local_route::apply_checked_refresh_route_in_write(checked)?;
        write.commit()?;
        Ok(outcome)
    }

    /// Test seam: another writer's HubCard commit (a peer's card taken in from the mailbox)
    /// moves the current-descriptor revision, which every own route install checks, so an
    /// install prepared before it fails as a concurrent change and is prepared again.
    #[cfg(any(test, feature = "test-support"))]
    pub fn commit_foreign_card_change_for_test(&self) -> Result<(), HubCardStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::HUB_CARD_CURRENT)?;
            let current = table
                .get(CURRENT_DESCRIPTOR_REVISION_KEY)?
                .map(|value| decode_current_revision(value.value()))
                .transpose()?
                .unwrap_or(0);
            let next = encode_current_revision(current + 1)?;
            table.insert(CURRENT_DESCRIPTOR_REVISION_KEY, next.as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Installs this device's own HubCard with its device route in one write.
    ///
    /// The install is prepared from a read and applied in a later write that
    /// checks nothing it read changed. Every route row shares one table
    /// state, so another writer's commit in between -- a peer's or a
    /// sibling's route taken in from the mailbox, a dial's expiry tombstone
    /// -- fails that check although this install is still valid. Such a
    /// concurrent change is prepared again from the current rows, up to
    /// [`LOCAL_ROUTE_INSTALL_ATTEMPTS`] times (swarm spam run 3: a device
    /// restarting into a full mailbox failed its network start on it).
    pub fn put_current_local_route_with_route(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        now_ms: u64,
    ) -> Result<LocalTransportRouteInstallReport, HubCardStoreError> {
        let mut attempts = 0;
        loop {
            attempts += 1;
            let prepared = prepare_local_transport_route_install(
                self.store,
                validated_manifest,
                verified_card,
                now_ms,
            )?;
            #[cfg(any(test, feature = "test-support"))]
            local_route_install_hooks::run_before_apply(
                self.store,
                verified_card.card().unsigned.account_id,
            );
            match apply_local_transport_route_install(self.store, &prepared, false) {
                Err(error)
                    if error.is_concurrent_change() && attempts < LOCAL_ROUTE_INSTALL_ATTEMPTS => {}
                applied => return applied,
            }
        }
    }

    /// Persist a peer HubCard whose authority was derived from a bounded
    /// governance bootstrap closure (ADR 0032) rather than an inline manifest
    /// proof. The verified closure is stored as detached authority so the peer
    /// route can be dialed without re-fetching governance, and no arrival-order
    /// subset can gain authority. Authority must already be verified by
    /// `hub-viewbase` before calling this.
    pub fn put_bootstrap_contact(
        &self,
        local_account: AccountId,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        governance: &[GovernanceEnvelope],
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        let peer_account = verified_card.card().unsigned.account_id;
        let governance = ValidatedGovernanceClosure::validate(peer_account, governance.to_vec())
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        if governance.manifest() != validated_manifest.manifest() {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        self.put_bootstrap_contact_validated(local_account, &governance, verified_card)
    }

    /// Persists a proofless peer HubCard with a sealed closure and card token
    /// supplied by the validated artifact-authority ingress.
    pub fn put_bootstrap_contact_validated(
        &self,
        local_account: AccountId,
        governance: &ValidatedGovernanceClosure,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        let peer_account = verified_card.card().unsigned.account_id;
        let inline_authority =
            validate_bootstrap_contact_validated(local_account, governance, verified_card)?;
        let read = self.store.database().begin_read()?;
        let refresh_cleanup =
            crate::peer_governance_refresh::prepare_contact_refresh_cleanup_in_read(
                &read,
                local_account,
                peer_account,
            )
            .map_err(map_contact_refresh_cleanup_error)?;
        let prepared_governance = self
            .store
            .peer_governance()
            .prepare_contact_refresh_merge_validated_in_read(
                &read,
                local_account,
                peer_account,
                governance,
            )
            .map_err(map_contact_governance_prepare_error)?;
        refresh_cleanup
            .require_covered_governance(prepared_governance.proposed_governance())
            .map_err(map_contact_refresh_cleanup_error)?;
        let prepared_card = prepare_bootstrap_contact_validated_in_read(
            &read,
            local_account,
            governance,
            verified_card,
            inline_authority,
        )?;
        drop(read);
        let write = crate::durable_write(&self.store.database())?;
        let checked_card = check_prepared_hub_card_in_write(&write, &prepared_card)?;
        crate::peer_governance_refresh::check_contact_refresh_cleanup_in_write(
            &write,
            &refresh_cleanup,
        )
        .map_err(map_contact_refresh_cleanup_error)?;
        crate::peer_governance::prepared_delta::apply_prepared_in_write(
            &write,
            &prepared_governance,
        )
        .map_err(map_contact_governance_apply_error)?;
        crate::peer_governance_refresh::apply_contact_refresh_cleanup_in_write(
            &write,
            &refresh_cleanup,
        )
        .map_err(map_contact_refresh_cleanup_error)?;
        let outcome = apply_checked_hub_card_in_write(checked_card)?;
        write.commit()?;
        Ok(outcome)
    }

    /// Prepares a bootstrap-contact HubCard mutation without merging peer
    /// governance or writing durable state. Composite transactions must apply
    /// the returned token with the packet authority that validated it.
    pub fn prepare_bootstrap_contact_card(
        &self,
        local_account: AccountId,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        governance: &[GovernanceEnvelope],
    ) -> Result<PreparedHubCardContact, HubCardStoreError> {
        let peer_account = verified_card.card().unsigned.account_id;
        let governance = ValidatedGovernanceClosure::validate(peer_account, governance.to_vec())
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        if governance.manifest() != validated_manifest.manifest()
            || verified_card.resolved_manifest() != governance.manifest()
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        self.prepare_bootstrap_contact_card_validated(local_account, &governance, verified_card)
    }

    /// Prepares only HubCard rows. The enclosing transaction applies the same
    /// sealed closure through prepared artifact authority.
    pub fn prepare_bootstrap_contact_card_validated(
        &self,
        local_account: AccountId,
        governance: &ValidatedGovernanceClosure,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<PreparedHubCardContact, HubCardStoreError> {
        let peer_account = verified_card.card().unsigned.account_id;
        let inline_authority =
            validate_bootstrap_contact_validated(local_account, governance, verified_card)?;
        let read = self.store.database().begin_read()?;
        let mutation = prepare_bootstrap_contact_validated_in_read(
            &read,
            local_account,
            governance,
            verified_card,
            inline_authority,
        )?;
        prepare_hub_card_contact(
            local_account,
            peer_account,
            verified_card.card(),
            governance.manifest_authority_commitment().clone(),
            governance.governance_cas_snapshot().clone(),
            mutation,
        )
    }

    fn put_inner(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        for attempt in 0..MAX_PREPARED_WRITE_ATTEMPTS {
            match self.put_inner_once(validated_manifest, verified_card) {
                Err(HubCardStoreError::PreparedStateChanged)
                    if attempt + 1 < MAX_PREPARED_WRITE_ATTEMPTS => {}
                outcome => return outcome,
            }
        }
        unreachable!("bounded HubCard retry loop returns on its final attempt")
    }

    fn put_inner_once(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        let card = verified_card.card();
        let proposed_authority =
            card_authority(card).ok_or(HubCardStoreError::AuthorityMismatch)?;
        if validated_manifest.manifest() != verified_card.resolved_manifest()
            || &proposed_authority.manifest != validated_manifest.manifest()
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        let canonical = encode_canonical_body(card)?;
        let encoded = encode_value(&canonical)?;
        let key = card_key(card, &canonical);
        let account_id = card.unsigned.account_id;
        let read = self.store.database().begin_read()?;
        let prepared_manifest =
            crate::manifest::prepare_trusted_in_read(&read, validated_manifest)?;
        let audit = audit_accounts(&read, &[account_id])?;
        let existing = audit.accounts.get(&account_id).cloned().unwrap_or_default();
        let mut committed_error = None;
        match evaluate_proposed(&existing, card, &proposed_authority) {
            ProposedEvaluation::Reject(error) => return Err(error),
            ProposedEvaluation::RecordConflict(error) => committed_error = Some(error),
            ProposedEvaluation::Accept => {}
        }
        let already_present =
            existing.iter().any(|stored| stored.key == key) && committed_error.is_none();
        let (proposed, outcome) = if already_present {
            (existing.clone(), HubCardPutOutcome::AlreadyPresent)
        } else {
            let stale = if committed_error.is_none() {
                stale_route_keys(&existing, card, &proposed_authority)
                    .into_iter()
                    .collect::<BTreeSet<_>>()
            } else {
                BTreeSet::new()
            };
            let mut proposed = existing
                .iter()
                .filter(|stored| !stale.contains(&stored.key))
                .cloned()
                .collect::<Vec<_>>();
            proposed.push(StoredCard {
                key: key.clone(),
                encoded: encoded.clone(),
                card: card.clone(),
                authority: proposed_authority.clone(),
            });
            let outcome = if existing.is_empty() {
                HubCardPutOutcome::Inserted
            } else {
                HubCardPutOutcome::Updated
            };
            (proposed, outcome)
        };
        let grown = audit
            .cards
            .saturating_sub(existing.len())
            .saturating_add(proposed.len());
        if proposed.len() > existing.len() && !below_friend_reserve(grown) {
            let local = self.store.local_identity()?;
            let friend = match local {
                Some(identity) => crate::relationship::reservation::peer_reserved_in_read(
                    &read,
                    identity.account_id(),
                    account_id,
                )?,
                None => false,
            };
            if !friend {
                return Err(HubCardStoreError::GlobalCardQuotaExceeded);
            }
        }
        let prepared_card = prepare_hub_card_rows(&read, &audit, account_id, proposed, outcome)?;
        drop(read);

        let write = crate::durable_write(&self.store.database())?;
        let checked_card = check_prepared_hub_card_in_write(&write, &prepared_card)?;
        crate::manifest::apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        let outcome = apply_checked_hub_card_in_write(checked_card)?;
        write.commit()?;
        if let Some(error) = committed_error {
            return Err(error);
        }
        Ok(outcome)
    }

    pub fn current(
        &self,
        account_id: AccountId,
    ) -> Result<Option<HubCardSnapshot>, HubCardStoreError> {
        let (mut snapshot, _) = self.current_with_descriptor(account_id)?;
        if let Some(snapshot) = snapshot.as_mut() {
            let mut canonical = Vec::with_capacity(snapshot.device_routes.len());
            for route in std::mem::take(&mut snapshot.device_routes) {
                let selector = crate::DeviceRouteSelector {
                    account_id: route.unsigned.account_id,
                    device_id: route.unsigned.device_id,
                    device_generation: route.unsigned.device_generation,
                };
                match self.store.device_routes().state(selector)? {
                    None => {}
                    Some(state)
                        if !state.expired()
                            && state.conflict_digests().is_empty()
                            && state.selected_envelope() == Some(&route) =>
                    {
                        canonical.push(route);
                    }
                    Some(_) => {}
                }
            }
            snapshot.device_routes = canonical;
        }
        Ok(snapshot)
    }

    /// Reconstitutes the exact root proof retained for a cached proofless card.
    /// Detached metadata points at immutable peer-governance rows in its source
    /// tuple; it is never authority by itself. A historical or refreshing source
    /// does not supply current requester authority.
    pub fn cached_detached_governance_closure(
        &self,
        card: &HubCard,
    ) -> Result<Option<ValidatedGovernanceClosure>, HubCardStoreError> {
        let canonical = encode_canonical_body(card)?;
        let key = card_key(card, &canonical);
        let read = self.store.database().begin_read()?;
        let cards = read.open_table(schema::HUB_CARDS)?;
        let Some(encoded) = cards.get(key.as_slice())? else {
            return Ok(None);
        };
        let (stored, authority) = decode_entry(&key, encoded.value())?;
        if stored != *card {
            return Err(HubCardStoreError::Corrupt("cached card binding mismatches"));
        }
        let Some(local_account) = authority.local_account else {
            return Ok(None);
        };
        let peer_account = stored.unsigned.account_id;
        let mut operations = Vec::with_capacity(authority.reachable.len());
        for operation_id in &authority.reachable {
            operations.push(
                crate::peer_governance::get_in_read(
                    &read,
                    local_account,
                    peer_account,
                    *operation_id,
                )?
                .ok_or(HubCardStoreError::Corrupt(
                    "detached card root evidence is missing",
                ))?,
            );
        }
        let closure = ValidatedGovernanceClosure::validate(peer_account, operations)
            .map_err(|_| HubCardStoreError::Corrupt("detached card root closure is invalid"))?;
        if detached_authority_from_validated_closure(local_account, &closure)
            .map_err(|_| HubCardStoreError::Corrupt("detached card metadata is invalid"))?
            != authority
        {
            return Err(HubCardStoreError::Corrupt(
                "detached card root binding mismatches",
            ));
        }
        check_hub_card(&stored, closure.manifest())
            .map_err(|_| HubCardStoreError::Corrupt("detached card signature is invalid"))?;
        let source =
            crate::peer_governance::pair_snapshot_in_read(&read, local_account, peer_account)?
                .ok_or(HubCardStoreError::Corrupt(
                    "detached card source authority is missing",
                ))?;
        let complete = ValidatedGovernanceClosure::validate(peer_account, source.operations)
            .map_err(|_| HubCardStoreError::Corrupt("detached card source authority is invalid"))?;
        if source.frontier.refresh_required || complete.manifest() != closure.manifest() {
            return Ok(None);
        }
        Ok(Some(closure))
    }

    pub(crate) fn current_with_descriptor(
        &self,
        account_id: AccountId,
    ) -> Result<(Option<HubCardSnapshot>, HubCardCurrentDescriptorGuard), HubCardStoreError> {
        let read = self.store.database().begin_read()?;
        current_with_descriptor_in_read(&read, account_id)
    }

    pub fn local_route_card(
        &self,
        account_id: AccountId,
    ) -> Result<Option<HubCard>, HubCardStoreError> {
        let read = self.store.database().begin_read()?;
        local_route::current_in_read(&read, account_id)
    }

    /// Loads the installed local route as a verified historical authority.
    ///
    /// This is intentionally narrower than [`Self::local_route_card`]: it is
    /// only for preparing the successor route after a governance mutation has
    /// advanced the current manifest. Normal consumers must continue to require
    /// the exact current authority.
    pub fn local_route_for_authority_refresh(
        &self,
        account_id: AccountId,
    ) -> Result<Option<HubCard>, HubCardStoreError> {
        let read = self.store.database().begin_read()?;
        local_route::historical_current_in_read(&read, account_id)
    }

    pub fn remove_account(&self, account_id: AccountId) -> Result<usize, HubCardStoreError> {
        let read = self.store.database().begin_read()?;
        let audit = audit_accounts(&read, &[account_id])?;
        let removed = audit.accounts.get(&account_id).map_or(0, Vec::len);
        let prepared = prepare_hub_card_rows(
            &read,
            &audit,
            account_id,
            Vec::new(),
            HubCardPutOutcome::Updated,
        )?;
        let prepared_route = local_route::prepare_removal_in_read(&read, account_id)?;
        drop(read);
        let write = crate::durable_write(&self.store.database())?;
        let checked = check_prepared_hub_card_in_write(&write, &prepared)?;
        let checked_route = local_route::check_prepared_removal_in_write(&write, &prepared_route)?;
        apply_checked_hub_card_in_write(checked)?;
        local_route::apply_checked_removal_in_write(checked_route)?;
        write.commit()?;
        Ok(removed)
    }
}

/// How often [`HubCardRepository::put_current_local_route_with_route`]
/// prepares an install again after another writer's concurrent commit.
pub const LOCAL_ROUTE_INSTALL_ATTEMPTS: usize = 4;

/// Test seam: runs a hook between preparing and applying a local route
/// install, standing for another writer's commit in that window.
#[cfg(any(test, feature = "test-support"))]
pub mod local_route_install_hooks {
    use std::{
        collections::BTreeMap,
        sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    };

    use hub_core::ids::AccountId;

    use crate::Store;

    type Hook = Box<dyn FnMut(&Store) + Send>;
    type Hooks = BTreeMap<AccountId, (usize, Hook)>;

    static HOOKS: OnceLock<Mutex<Hooks>> = OnceLock::new();

    fn hooks() -> MutexGuard<'static, Hooks> {
        HOOKS
            .get_or_init(|| Mutex::new(BTreeMap::new()))
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `hook` before each of the next `times` applies of `account_id`'s
    /// own route install.
    pub fn set_before_apply(account_id: AccountId, times: usize, hook: Hook) {
        hooks().insert(account_id, (times, hook));
    }

    /// How many runs of `account_id`'s hook are left.
    #[must_use]
    pub fn remaining(account_id: AccountId) -> usize {
        hooks().get(&account_id).map_or(0, |(times, _)| *times)
    }

    pub(crate) fn run_before_apply(store: &Store, account_id: AccountId) {
        let Some((times, mut hook)) = hooks().remove(&account_id) else {
            return;
        };
        hook(store);
        if times > 1 {
            hooks().insert(account_id, (times - 1, hook));
        }
    }
}

fn prepare_local_transport_route_install(
    store: &Store,
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    now_ms: u64,
) -> Result<PreparedLocalTransportRouteInstall, HubCardStoreError> {
    let card = verified_card.card();
    let manifest = validated_manifest.manifest();
    if manifest != verified_card.resolved_manifest()
        || card.unsigned.account_id != manifest.id_body.account_id
        || card.unsigned.manifest_id != manifest.manifest_id
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let read = store.database().begin_read()?;
    let governance = crate::governance::snapshot_in_read(&read, card.unsigned.account_id)?;
    let complete = validate_complete_governance(card.unsigned.account_id, &governance.operations)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    let authority = complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if authority.manifest() != manifest {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let device_route = card
        .unsigned
        .route
        .as_ref()
        .map(|route| prepare_route_admission_in_read(&read, &authority, route, now_ms))
        .transpose()
        .map_err(HubCardStoreError::DeviceRoute)?;
    let route = match local_route::prepare_selected_refresh_route_in_read(
        &read,
        validated_manifest,
        card,
        &[],
    ) {
        Ok(route) => PreparedLocalRouteInstall::Install(Box::new(route)),
        Err(error) if is_nonfatal_local_route_conflict(&error) => {
            PreparedLocalRouteInstall::RemoveConflict(Box::new(
                local_route::prepare_conflicted_removal_in_read(
                    &read,
                    validated_manifest,
                    card,
                    &[],
                )?,
            ))
        }
        Err(error) => return Err(error),
    };
    let mut prepared = PreparedLocalTransportRouteInstall {
        account_id: card.unsigned.account_id,
        authority,
        device_route,
        route,
        digest: [0; 32],
    };
    prepared.digest = local_transport_route_install_digest(&prepared);
    Ok(prepared)
}

fn apply_local_transport_route_install(
    store: &Store,
    prepared: &PreparedLocalTransportRouteInstall,
    inject_fault: bool,
) -> Result<LocalTransportRouteInstallReport, HubCardStoreError> {
    if prepared.digest != local_transport_route_install_digest(prepared) {
        return Err(HubCardStoreError::Corrupt(
            "prepared local transport-route digest is invalid",
        ));
    }
    let write = crate::durable_write(&store.database())?;
    let checked_device_route = prepared
        .device_route
        .as_ref()
        .map(|route| check_route_admission_in_write(&write, &prepared.authority, route))
        .transpose()
        .map_err(HubCardStoreError::DeviceRoute)?;
    let checked_route = match &prepared.route {
        PreparedLocalRouteInstall::Install(route) => CheckedLocalRouteInstall::Install(
            local_route::check_prepared_selected_route_in_write(&write, route)?,
        ),
        PreparedLocalRouteInstall::RemoveConflict(route) => {
            CheckedLocalRouteInstall::RemoveConflict(
                local_route::check_prepared_conflicted_removal_in_write(&write, route)?,
            )
        }
    };
    let device_route = checked_device_route
        .map(apply_checked_route_admission_in_write)
        .transpose()
        .map_err(HubCardStoreError::DeviceRoute)?
        .map(|report| report.outcome());
    let route = match checked_route {
        CheckedLocalRouteInstall::Install(route) => LocalRouteInstallOutcome::Installed(
            local_route::apply_checked_refresh_route_in_write(route)?,
        ),
        CheckedLocalRouteInstall::RemoveConflict(route) => {
            local_route::apply_checked_conflicted_removal_in_write(route)?;
            LocalRouteInstallOutcome::RemovedConflict
        }
    };
    if inject_fault {
        return Err(HubCardStoreError::InjectedWriteFault);
    }
    write.commit()?;
    Ok(LocalTransportRouteInstallReport {
        device_route,
        route,
    })
}

enum CheckedLocalRouteInstall<'prepared, 'write> {
    Install(local_route::CheckedLocalRouteMutation<'prepared, 'write>),
    RemoveConflict(local_route::CheckedConflictedLocalRouteRemoval<'prepared, 'write>),
}

fn is_nonfatal_local_route_conflict(error: &HubCardStoreError) -> bool {
    matches!(error, HubCardStoreError::ManifestLineageConflicted)
}

fn local_transport_route_install_digest(prepared: &PreparedLocalTransportRouteInstall) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.local-transport-route-install.v1");
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(prepared.authority.manifest().manifest_id.as_bytes());
    match &prepared.device_route {
        Some(route) => hasher.update(route.digest()),
        None => hasher.update(&[0; 32]),
    };
    match &prepared.route {
        PreparedLocalRouteInstall::Install(route) => {
            hasher.update(&[1]);
            hasher.update(&route.digest());
        }
        PreparedLocalRouteInstall::RemoveConflict(route) => {
            hasher.update(&[2]);
            hasher.update(&route.digest());
        }
    }
    *hasher.finalize().as_bytes()
}

#[derive(Clone)]
struct StoredCard {
    pub(super) key: Vec<u8>,
    encoded: Vec<u8>,
    pub(super) card: HubCard,
    pub(super) authority: CardAuthority,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HubCardRawGuard {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedHubCardMutation {
    account_id: AccountId,
    rows: Vec<HubCardRawGuard>,
    descriptor: HubCardRawGuard,
    revision: HubCardRawGuard,
    outcome: HubCardPutOutcome,
    digest: [u8; 32],
}

pub(crate) struct CheckedHubCardMutation<'prepared, 'write> {
    prepared: &'prepared PreparedHubCardMutation,
    write: &'write redb::WriteTransaction,
}

#[derive(Clone, Debug)]
pub(crate) struct PreparedHubCardBatch {
    rows: Vec<HubCardRawGuard>,
    descriptors: Vec<HubCardRawGuard>,
    revision: HubCardRawGuard,
    outcomes: Vec<(AccountId, HubCardPutOutcome)>,
    digest: [u8; 32],
}

impl PreparedHubCardBatch {
    pub(crate) const fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn singleton_outcome(&self) -> Option<(AccountId, HubCardPutOutcome)> {
        match self.outcomes.as_slice() {
            [outcome] => Some(*outcome),
            _ => None,
        }
    }
}

pub(crate) struct CheckedHubCardBatch<'prepared, 'write> {
    prepared: &'prepared PreparedHubCardBatch,
    write: &'write redb::WriteTransaction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CardAuthority {
    local_account: Option<AccountId>,
    pub(super) manifest: DeviceManifest,
    pub(super) reachable: BTreeSet<GovernanceOpId>,
    /// When the authority's closure is pruned below a base checkpoint (a checkpoint none of
    /// whose parents it holds): what a manifest below that base is checked against before it
    /// orders as this one's ancestor (option C; `state::manifest_relation`).
    pub(super) base: Option<CardBase>,
}

/// The base checkpoint a pruned closure is rooted at, as much of it as an older manifest's card
/// is checked against (m1): a manifest below the base must be one the covered history derived,
/// never a fork's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CardBase {
    /// The accepted operations the checkpoint covers: the generation of the manifest over its
    /// covered heads.
    pub(super) count: u32,
    /// The checkpoint's first part's parents, sorted: the covered history's heads.
    pub(super) covered_heads: Vec<GovernanceOpId>,
    /// Every device generation the checkpoint's table states an authorization for, as the
    /// [`base_device_digest`] of the manifest entry that authorization derives.
    pub(super) devices: BTreeSet<[u8; 32]>,
}

/// Commits to a manifest's active device entry: device, generation and keys.
pub(super) fn base_device_digest(entry: &hub_core::manifest::ActiveDeviceEntry) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(CARD_BASE_DEVICE_DOMAIN);
    hasher.update(entry.device_id.as_bytes());
    hasher.update(&entry.device_generation.to_be_bytes());
    hasher.update(entry.signing_public_key.as_bytes());
    hasher.update(entry.encryption_public_key.as_bytes());
    hasher.update(entry.iroh_endpoint_id.as_bytes());
    *hasher.finalize().as_bytes()
}

/// The base checkpoint of a pruned closure (its root checkpoint, a checkpoint none of whose
/// parents it holds, with every part after it), or `None` when the closure holds its whole
/// history. Also `None` when its parts or table do not read: a card below it then never orders
/// as this closure's ancestor (fails closed to a conflict).
fn pruned_base(operations: &[GovernanceEnvelope]) -> Option<CardBase> {
    use hub_core::governance::{DeviceAuthorizedPayload, GovernanceCheckpointPayload};
    let held = operations
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    let parts = operations
        .iter()
        .filter(|operation| {
            operation.unsigned.id_body.action_kind
                == hub_core::wire::GovernanceActionKind::CHECKPOINT
        })
        .filter_map(|operation| {
            decode_canonical_body::<GovernanceCheckpointPayload>(
                operation.unsigned.id_body.action_payload.as_slice(),
            )
            .ok()
            .map(|payload| (operation, payload))
        })
        .collect::<Vec<_>>();
    let (first, first_payload) = parts
        .iter()
        .filter(|(operation, _)| {
            !operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .any(|parent| held.contains(parent))
        })
        .max_by_key(|(_, payload)| payload.base_accepted_count)?;
    let mut covered_heads = first.unsigned.id_body.parents.as_slice().to_vec();
    covered_heads.sort_unstable();
    let mut devices = BTreeSet::new();
    let (mut current, mut payload) = (first.unsigned.governance_op_id, first_payload);
    loop {
        for device in payload.devices.as_slice() {
            for (index, generation) in device.generations.as_slice().iter().enumerate() {
                let Some(bytes) = &generation.authorization else {
                    continue;
                };
                let authorization =
                    decode_canonical_body::<DeviceAuthorizedPayload>(bytes.as_slice()).ok()?;
                let device_generation = u32::try_from(index + 1).ok()?;
                if authorization.device_id != device.device_id
                    || authorization.device_generation != device_generation
                {
                    return None;
                }
                devices.insert(base_device_digest(&hub_core::manifest::ActiveDeviceEntry {
                    device_id: device.device_id,
                    device_generation,
                    signing_public_key: authorization.signing_public_key,
                    encryption_public_key: authorization.encryption_public_key,
                    iroh_endpoint_id: authorization.iroh_endpoint_id,
                }));
            }
        }
        if !payload.more_parts {
            break;
        }
        // The next part names this one alone and states the same count and digest.
        let (next, next_payload) = parts.iter().find(|(operation, next)| {
            operation.unsigned.id_body.parents.as_slice() == [current]
                && next.base_accepted_count == first_payload.base_accepted_count
                && next.covered_digest == first_payload.covered_digest
        })?;
        (current, payload) = (next.unsigned.governance_op_id, next_payload);
    }
    if devices.len() > MAX_PEER_GOVERNANCE_RECORDS {
        return None;
    }
    Some(CardBase {
        count: first_payload.base_accepted_count,
        covered_heads,
        devices,
    })
}

#[derive(Default)]
struct TableAudit {
    cards: usize,
    bytes: usize,
    accounts: BTreeMap<AccountId, Vec<StoredCard>>,
    /// Rows of a loaded account that do not decode, by raw key and value: the account's next
    /// write drops them, and they never fail a read or another account.
    unreadable: BTreeMap<AccountId, Vec<crate::OwnedRow>>,
    /// Keys of rows whose key is not a HubCard key: they belong to no account.
    malformed: Vec<Vec<u8>>,
}

impl TableAudit {
    fn unreadable(&self, account_id: AccountId) -> &[crate::OwnedRow] {
        self.unreadable
            .get(&account_id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
}

/// Whether a table of `cards` rows leaves the friends' reserve free ([`FRIEND_CARD_RESERVE`]):
/// any account's card may grow it so far; past it only a relationship peer's may.
fn below_friend_reserve(cards: usize) -> bool {
    cards <= MAX_HUB_CARDS_TOTAL - FRIEND_CARD_RESERVE
}

/// The decoded rows of `accounts` and the table's row and byte totals: the stored totals row
/// when there is one, else every row counted by length. Rows of other accounts are never
/// decoded.
fn audit_accounts(
    read: &redb::ReadTransaction,
    accounts: &[AccountId],
) -> Result<TableAudit, HubCardStoreError> {
    let table = read.open_table(schema::HUB_CARDS)?;
    let totals = read_card_totals(&read.open_table(schema::HUB_CARD_CURRENT)?)?;
    let Some((cards, bytes)) = totals else {
        return audit_table(&table, accounts);
    };
    let mut audit = TableAudit {
        cards,
        bytes,
        ..TableAudit::default()
    };
    audit_account_rows(&table, accounts, &mut audit)?;
    Ok(audit)
}

/// The table's row and byte totals, counted by length alone, and the decoded rows of
/// `accounts`. Rows of other accounts are never decoded. Only the startup audit and its repair
/// walk the whole table; writers read the totals row ([`audit_accounts`]).
fn audit_table<T>(table: &T, accounts: &[AccountId]) -> Result<TableAudit, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut audit = TableAudit::default();
    for entry in table.iter()? {
        let (key, value) = entry?;
        if key.value().len() != KEY_BYTES {
            audit.malformed.push(key.value().to_vec());
        }
        audit.cards = audit
            .cards
            .checked_add(1)
            .ok_or(HubCardStoreError::GlobalCardQuotaExceeded)?;
        audit.bytes = audit
            .bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)?;
    }
    audit_account_rows(table, accounts, &mut audit)?;
    Ok(audit)
}

/// Adds the decoded rows of `accounts` to `audit`.
fn audit_account_rows<T>(
    table: &T,
    accounts: &[AccountId],
    audit: &mut TableAudit,
) -> Result<(), HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    for account_id in accounts {
        if audit.accounts.contains_key(account_id) {
            continue;
        }
        let (cards, unreadable) = account_cards(table, *account_id)?;
        audit.accounts.insert(*account_id, cards);
        if !unreadable.is_empty() {
            audit.unreadable.insert(*account_id, unreadable);
        }
    }
    Ok(())
}

/// The stored card totals: rows and bytes. `None` before the first write keeps them.
fn read_card_totals<T>(descriptors: &T) -> Result<Option<(usize, usize)>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let Some(value) = descriptors.get(CARD_TOTALS_KEY)? else {
        return Ok(None);
    };
    decode_card_totals(value.value()).map(Some)
}

fn decode_card_totals(value: &[u8]) -> Result<(usize, usize), HubCardStoreError> {
    let invalid = || HubCardStoreError::Corrupt("HubCard totals row is invalid");
    if value.len() != CARD_TOTALS_BYTES
        || u16::from_be_bytes(value[..2].try_into().map_err(|_| invalid())?) != CARD_TOTALS_VERSION
    {
        return Err(invalid());
    }
    let cards = u64::from_be_bytes(value[2..10].try_into().map_err(|_| invalid())?);
    let bytes = u64::from_be_bytes(value[10..].try_into().map_err(|_| invalid())?);
    Ok((
        usize::try_from(cards).map_err(|_| invalid())?,
        usize::try_from(bytes).map_err(|_| invalid())?,
    ))
}

fn encode_card_totals(cards: usize, bytes: usize) -> [u8; CARD_TOTALS_BYTES] {
    let mut encoded = [0_u8; CARD_TOTALS_BYTES];
    encoded[..2].copy_from_slice(&CARD_TOTALS_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&(cards as u64).to_be_bytes());
    encoded[10..].copy_from_slice(&(bytes as u64).to_be_bytes());
    encoded
}

/// Every card row counted by length, the way [`audit_table`] counts them.
fn scan_card_totals<T>(table: &T) -> Result<(usize, usize), HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let (mut cards, mut bytes) = (0_usize, 0_usize);
    for entry in table.iter()? {
        let (_, value) = entry?;
        cards += 1;
        bytes = bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)?;
    }
    Ok((cards, bytes))
}

/// Moves the stored totals by the card rows `guards` just applied, in the same write; a store
/// without a totals row counts its rows once.
fn apply_card_totals(
    write: &redb::WriteTransaction,
    guards: &[HubCardRawGuard],
) -> Result<(), HubCardStoreError> {
    let mut descriptors = write.open_table(schema::HUB_CARD_CURRENT)?;
    let totals = match read_card_totals(&descriptors)? {
        Some((mut cards, mut bytes)) => {
            let corrupt = || HubCardStoreError::Corrupt("HubCard totals underflow");
            for guard in guards {
                if let Some(old) = &guard.expected {
                    cards = cards.checked_sub(1).ok_or_else(corrupt)?;
                    bytes = bytes.checked_sub(old.len()).ok_or_else(corrupt)?;
                }
                if let Some(new) = &guard.proposed {
                    cards += 1;
                    bytes = bytes
                        .checked_add(new.len())
                        .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)?;
                }
            }
            (cards, bytes)
        }
        None => scan_card_totals(&write.open_table(schema::HUB_CARDS)?)?,
    };
    descriptors.insert(
        CARD_TOTALS_KEY,
        encode_card_totals(totals.0, totals.1).as_slice(),
    )?;
    Ok(())
}

/// The decoded rows of one account, by a range over its key prefix, and the raw rows of that
/// account that do not decode (one bad record never fails the account's other rows).
fn account_cards<T>(table: &T, account_id: AccountId) -> Result<AccountCards, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_hub_card_scan();
    let start = account_id.as_bytes().as_slice();
    let mut cards = Vec::new();
    let mut unreadable = Vec::new();
    for entry in table.range::<&[u8]>(start..)? {
        let (key, value) = entry?;
        if !key.value().starts_with(start) {
            break;
        }
        match decode_entry(key.value(), value.value()) {
            Ok((card, authority)) if card.unsigned.account_id == account_id => {
                cards.push(StoredCard {
                    key: key.value().to_vec(),
                    encoded: value.value().to_vec(),
                    card,
                    authority,
                });
            }
            Err(HubCardStoreError::Store(error)) => return Err(error.into()),
            Err(error @ HubCardStoreError::Canonical(CanonicalWireError::Unknown(_))) => {
                return Err(error);
            }
            Ok(_) | Err(_) => {
                tracing::warn!(account = ?account_id, "skipping a HubCard row that does not decode");
                unreadable.push((key.value().to_vec(), value.value().to_vec()));
            }
        }
    }
    Ok((cards, unreadable))
}

type AccountCards = (Vec<StoredCard>, Vec<crate::OwnedRow>);

/// Every account that holds a HubCard row, read from the keys alone.
fn card_accounts<T>(table: &T) -> Result<Vec<AccountId>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut accounts = BTreeSet::new();
    for entry in table.iter()? {
        let (key, _) = entry?;
        if let Some(account) = key.value().get(..AccountId::BYTE_LEN) {
            accounts.insert(AccountId::from_bytes(
                account.try_into().expect("account id length"),
            ));
        }
    }
    Ok(accounts.into_iter().collect())
}

/// An account's stored descriptor revision, checked against the cards it selects. An account
/// holding unreadable rows is not checked: its next write drops them and rewrites the descriptor.
fn stored_account_revision(
    expected_descriptor: Option<&[u8]>,
    account_id: AccountId,
    existing: &[StoredCard],
    unreadable: &[crate::OwnedRow],
) -> Result<u64, HubCardStoreError> {
    match expected_descriptor {
        Some(encoded) if !existing.is_empty() || !unreadable.is_empty() => {
            let (revision, payload) = decode_current_descriptor(encoded)?;
            if unreadable.is_empty() && payload != current_descriptor_payload(account_id, existing)?
            {
                return Err(HubCardStoreError::Corrupt(
                    "current HubCard descriptor mismatches selected authority",
                ));
            }
            Ok(revision)
        }
        None if existing.is_empty() => Ok(0),
        _ => Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor presence is invalid",
        )),
    }
}

/// Raw guards that drop an account's unreadable rows, and their byte total.
fn unreadable_removals(unreadable: &[crate::OwnedRow]) -> (Vec<HubCardRawGuard>, usize) {
    let bytes = unreadable.iter().map(|(_, value)| value.len()).sum();
    let guards = unreadable
        .iter()
        .map(|(key, value)| HubCardRawGuard {
            key: key.clone(),
            expected: Some(value.clone()),
            proposed: None,
        })
        .collect();
    (guards, bytes)
}

fn prepare_hub_card_rows(
    read: &redb::ReadTransaction,
    audit: &TableAudit,
    account_id: AccountId,
    mut proposed: Vec<StoredCard>,
    outcome: HubCardPutOutcome,
) -> Result<PreparedHubCardMutation, HubCardStoreError> {
    proposed.sort_by(|left, right| left.key.cmp(&right.key));
    if proposed.len() > MAX_HUB_CARDS_PER_ACCOUNT {
        return Err(HubCardStoreError::AccountCardQuotaExceeded);
    }
    let proposed_bytes = proposed.iter().try_fold(0_usize, |total, card| {
        total
            .checked_add(card.encoded.len())
            .ok_or(HubCardStoreError::AccountByteQuotaExceeded)
    })?;
    if proposed_bytes > MAX_HUB_CARD_BYTES_PER_ACCOUNT {
        return Err(HubCardStoreError::AccountByteQuotaExceeded);
    }
    let existing = audit.accounts.get(&account_id).cloned().unwrap_or_default();
    let unreadable = audit.unreadable(account_id);
    let (removals, unreadable_bytes) = unreadable_removals(unreadable);
    let existing_bytes = existing.iter().try_fold(unreadable_bytes, |total, card| {
        total
            .checked_add(card.encoded.len())
            .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)
    })?;
    let resulting_cards = audit
        .cards
        .checked_sub(existing.len() + unreadable.len())
        .and_then(|count| count.checked_add(proposed.len()))
        .ok_or(HubCardStoreError::GlobalCardQuotaExceeded)?;
    let resulting_bytes = audit
        .bytes
        .checked_sub(existing_bytes)
        .and_then(|bytes| bytes.checked_add(proposed_bytes))
        .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)?;
    if resulting_cards > MAX_HUB_CARDS_TOTAL {
        return Err(HubCardStoreError::GlobalCardQuotaExceeded);
    }
    if resulting_bytes > MAX_HUB_CARD_BYTES_TOTAL {
        return Err(HubCardStoreError::GlobalByteQuotaExceeded);
    }

    let descriptors = read.open_table(schema::HUB_CARD_CURRENT)?;
    if descriptors.len()?
        > u64::try_from(MAX_HUB_CARDS_TOTAL + CURRENT_DESCRIPTOR_SPECIAL_ROWS).unwrap_or(u64::MAX)
    {
        return Err(HubCardStoreError::GlobalCardQuotaExceeded);
    }
    let expected_descriptor =
        bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?;
    let account_revision = stored_account_revision(
        expected_descriptor.as_deref(),
        account_id,
        &existing,
        unreadable,
    )?;
    let expected_revision =
        bounded_descriptor_value(&descriptors, CURRENT_DESCRIPTOR_REVISION_KEY)?;
    let revision = expected_revision
        .as_deref()
        .map(decode_current_revision)
        .transpose()?
        .unwrap_or(0);
    if account_revision > revision {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision is inconsistent",
        ));
    }

    let existing_rows = existing
        .iter()
        .map(|card| (card.key.clone(), card.encoded.clone()))
        .collect::<BTreeMap<_, _>>();
    let proposed_rows = proposed
        .iter()
        .map(|card| (card.key.clone(), card.encoded.clone()))
        .collect::<BTreeMap<_, _>>();
    let changed = existing_rows != proposed_rows || !unreadable.is_empty();
    let next_revision = if changed {
        revision.checked_add(1).ok_or(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision exhausted",
        ))?
    } else {
        revision
    };
    if changed && next_revision == 0 {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision is zero",
        ));
    }
    let rows = existing_rows
        .keys()
        .chain(proposed_rows.keys())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|key| HubCardRawGuard {
            expected: existing_rows.get(&key).cloned(),
            proposed: proposed_rows.get(&key).cloned(),
            key,
        })
        .chain(removals)
        .collect();
    let descriptor = HubCardRawGuard {
        key: account_id.as_bytes().to_vec(),
        expected: expected_descriptor,
        proposed: if proposed.is_empty() {
            None
        } else {
            Some(encode_current_descriptor(
                next_revision,
                &current_descriptor_payload(account_id, &proposed)?,
            )?)
        },
    };
    let revision = HubCardRawGuard {
        key: CURRENT_DESCRIPTOR_REVISION_KEY.to_vec(),
        expected: expected_revision.clone(),
        proposed: if changed {
            Some(encode_current_revision(next_revision)?.to_vec())
        } else {
            expected_revision
        },
    };
    let mut prepared = PreparedHubCardMutation {
        account_id,
        rows,
        descriptor,
        revision,
        outcome,
        digest: [0; 32],
    };
    prepared.digest = prepared_hub_card_digest(&prepared)?;
    Ok(prepared)
}

fn prepare_hub_card_batch_rows(
    read: &redb::ReadTransaction,
    audit: &TableAudit,
    mut proposals: Vec<(AccountId, Vec<StoredCard>, HubCardPutOutcome)>,
) -> Result<PreparedHubCardBatch, HubCardStoreError> {
    proposals.sort_by_key(|(account_id, _, _)| *account_id);
    if proposals.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return Err(HubCardStoreError::AuthorityMismatch);
    }

    let descriptors = read.open_table(schema::HUB_CARD_CURRENT)?;
    if descriptors.len()?
        > u64::try_from(MAX_HUB_CARDS_TOTAL + CURRENT_DESCRIPTOR_SPECIAL_ROWS).unwrap_or(u64::MAX)
    {
        return Err(HubCardStoreError::GlobalCardQuotaExceeded);
    }
    let expected_revision =
        bounded_descriptor_value(&descriptors, CURRENT_DESCRIPTOR_REVISION_KEY)?;
    let current_revision = expected_revision
        .as_deref()
        .map(decode_current_revision)
        .transpose()?
        .unwrap_or(0);

    let mut resulting_cards = audit.cards;
    let mut resulting_bytes = audit.bytes;
    let mut changed_any = false;
    let mut row_guards = Vec::new();
    let mut descriptor_guards = Vec::with_capacity(proposals.len());
    let mut prepared_accounts = Vec::with_capacity(proposals.len());
    for (account_id, mut proposed, outcome) in proposals {
        proposed.sort_by(|left, right| left.key.cmp(&right.key));
        if proposed.len() > MAX_HUB_CARDS_PER_ACCOUNT {
            return Err(HubCardStoreError::AccountCardQuotaExceeded);
        }
        let proposed_bytes = proposed.iter().try_fold(0_usize, |total, card| {
            total
                .checked_add(card.encoded.len())
                .ok_or(HubCardStoreError::AccountByteQuotaExceeded)
        })?;
        if proposed_bytes > MAX_HUB_CARD_BYTES_PER_ACCOUNT {
            return Err(HubCardStoreError::AccountByteQuotaExceeded);
        }
        let existing = audit.accounts.get(&account_id).cloned().unwrap_or_default();
        let unreadable = audit.unreadable(account_id);
        let (removals, unreadable_bytes) = unreadable_removals(unreadable);
        let existing_bytes = existing.iter().try_fold(unreadable_bytes, |total, card| {
            total
                .checked_add(card.encoded.len())
                .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)
        })?;
        resulting_cards = resulting_cards
            .checked_sub(existing.len() + unreadable.len())
            .and_then(|count| count.checked_add(proposed.len()))
            .ok_or(HubCardStoreError::GlobalCardQuotaExceeded)?;
        resulting_bytes = resulting_bytes
            .checked_sub(existing_bytes)
            .and_then(|bytes| bytes.checked_add(proposed_bytes))
            .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)?;
        if resulting_cards > MAX_HUB_CARDS_TOTAL {
            return Err(HubCardStoreError::GlobalCardQuotaExceeded);
        }
        if resulting_bytes > MAX_HUB_CARD_BYTES_TOTAL {
            return Err(HubCardStoreError::GlobalByteQuotaExceeded);
        }

        let expected_descriptor =
            bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?;
        let account_revision = stored_account_revision(
            expected_descriptor.as_deref(),
            account_id,
            &existing,
            unreadable,
        )?;
        if account_revision > current_revision {
            return Err(HubCardStoreError::Corrupt(
                "current HubCard descriptor revision is inconsistent",
            ));
        }
        let existing_rows = existing
            .iter()
            .map(|card| (card.key.clone(), card.encoded.clone()))
            .collect::<BTreeMap<_, _>>();
        let proposed_rows = proposed
            .iter()
            .map(|card| (card.key.clone(), card.encoded.clone()))
            .collect::<BTreeMap<_, _>>();
        let changed = existing_rows != proposed_rows || !unreadable.is_empty();
        changed_any |= changed;
        row_guards.extend(
            existing_rows
                .keys()
                .chain(proposed_rows.keys())
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|key| HubCardRawGuard {
                    expected: existing_rows.get(&key).cloned(),
                    proposed: proposed_rows.get(&key).cloned(),
                    key,
                })
                .chain(removals),
        );
        prepared_accounts.push((account_id, proposed, outcome, expected_descriptor, changed));
    }
    let next_revision = if changed_any {
        current_revision
            .checked_add(1)
            .filter(|revision| *revision != 0)
            .ok_or(HubCardStoreError::Corrupt(
                "current HubCard descriptor revision exhausted",
            ))?
    } else {
        current_revision
    };
    let mut outcomes = Vec::with_capacity(prepared_accounts.len());
    for (account_id, proposed, outcome, expected_descriptor, changed) in prepared_accounts {
        descriptor_guards.push(HubCardRawGuard {
            key: account_id.as_bytes().to_vec(),
            expected: expected_descriptor.clone(),
            proposed: if !changed {
                expected_descriptor
            } else if proposed.is_empty() {
                None
            } else {
                Some(encode_current_descriptor(
                    next_revision,
                    &current_descriptor_payload(account_id, &proposed)?,
                )?)
            },
        });
        outcomes.push((account_id, outcome));
    }
    row_guards.sort_by(|left, right| left.key.cmp(&right.key));
    descriptor_guards.sort_by(|left, right| left.key.cmp(&right.key));
    ensure_strict_guard_order(&row_guards)?;
    ensure_strict_guard_order(&descriptor_guards)?;
    let revision = HubCardRawGuard {
        key: CURRENT_DESCRIPTOR_REVISION_KEY.to_vec(),
        expected: expected_revision.clone(),
        proposed: if changed_any {
            Some(encode_current_revision(next_revision)?.to_vec())
        } else {
            expected_revision
        },
    };
    let mut prepared = PreparedHubCardBatch {
        rows: row_guards,
        descriptors: descriptor_guards,
        revision,
        outcomes,
        digest: [0; 32],
    };
    prepared.digest = prepared_hub_card_batch_digest(&prepared)?;
    Ok(prepared)
}

pub(crate) fn check_prepared_hub_card_batch_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedHubCardBatch,
) -> Result<CheckedHubCardBatch<'prepared, 'write>, HubCardStoreError> {
    ensure_prepared_batch_shape(prepared)?;
    if prepared_hub_card_batch_digest(prepared)? != prepared.digest {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard batch digest is invalid",
        ));
    }
    check_hub_card_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    for guard in &prepared.descriptors {
        check_hub_card_guard(
            write,
            schema::HUB_CARD_CURRENT,
            guard,
            MAX_CURRENT_DESCRIPTOR_BYTES,
        )?;
    }
    for guard in &prepared.rows {
        check_hub_card_guard(write, schema::HUB_CARDS, guard, MAX_STORED_HUB_CARD_BYTES)?;
    }
    Ok(CheckedHubCardBatch { prepared, write })
}

pub(crate) fn apply_checked_hub_card_batch_in_write(
    checked: CheckedHubCardBatch<'_, '_>,
) -> Result<Vec<(AccountId, HubCardPutOutcome)>, HubCardStoreError> {
    let prepared = checked.prepared;
    for guard in &prepared.rows {
        apply_hub_card_guard(checked.write, schema::HUB_CARDS, guard)?;
    }
    apply_card_totals(checked.write, &prepared.rows)?;
    for guard in &prepared.descriptors {
        apply_hub_card_guard(checked.write, schema::HUB_CARD_CURRENT, guard)?;
    }
    apply_hub_card_guard(checked.write, schema::HUB_CARD_CURRENT, &prepared.revision)?;
    Ok(prepared.outcomes.clone())
}

fn prepared_hub_card_batch_digest(
    prepared: &PreparedHubCardBatch,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_BATCH_DIGEST_DOMAIN);
    digest_hub_card_guards(&mut hasher, &prepared.rows)?;
    digest_hub_card_guards(&mut hasher, &prepared.descriptors)?;
    digest_hub_card_guard(&mut hasher, &prepared.revision)?;
    digest_part(
        &mut hasher,
        &u64::try_from(prepared.outcomes.len())
            .map_err(|_| HubCardStoreError::InvalidCard)?
            .to_be_bytes(),
    )?;
    for (account_id, outcome) in &prepared.outcomes {
        digest_part(&mut hasher, account_id.as_bytes())?;
        hasher.update(&[match outcome {
            HubCardPutOutcome::Inserted => 1,
            HubCardPutOutcome::Updated => 2,
            HubCardPutOutcome::AlreadyPresent => 3,
        }]);
    }
    Ok(*hasher.finalize().as_bytes())
}

pub(crate) fn check_prepared_hub_card_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedHubCardMutation,
) -> Result<CheckedHubCardMutation<'prepared, 'write>, HubCardStoreError> {
    ensure_prepared_mutation_shape(prepared)?;
    if prepared_hub_card_digest(prepared)? != prepared.digest {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard mutation digest is invalid",
        ));
    }
    check_hub_card_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.revision,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    check_hub_card_guard(
        write,
        schema::HUB_CARD_CURRENT,
        &prepared.descriptor,
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    for guard in &prepared.rows {
        check_hub_card_guard(write, schema::HUB_CARDS, guard, MAX_STORED_HUB_CARD_BYTES)?;
    }
    Ok(CheckedHubCardMutation { prepared, write })
}

pub(crate) fn apply_checked_hub_card_in_write(
    checked: CheckedHubCardMutation<'_, '_>,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    let prepared = checked.prepared;
    let write = checked.write;
    for guard in &prepared.rows {
        apply_hub_card_guard(write, schema::HUB_CARDS, guard)?;
    }
    apply_card_totals(write, &prepared.rows)?;
    apply_hub_card_guard(write, schema::HUB_CARD_CURRENT, &prepared.descriptor)?;
    apply_hub_card_guard(write, schema::HUB_CARD_CURRENT, &prepared.revision)?;
    Ok(prepared.outcome)
}

pub(crate) fn check_prepared_bootstrap_contact_card_in_write<'prepared, 'write>(
    write: &'write redb::WriteTransaction,
    prepared: &'prepared PreparedHubCardContact,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<CheckedHubCardMutation<'prepared, 'write>, HubCardStoreError> {
    check_prepared_hub_card_contact_digest(prepared)?;
    if local_account == peer_account
        || prepared.local_account != local_account
        || prepared.peer_account != peer_account
        || prepared.mutation.account_id != peer_account
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    check_prepared_hub_card_in_write(write, &prepared.mutation)
}

pub(crate) fn validate_prepared_bootstrap_contact_card_binding(
    prepared: &PreparedHubCardContact,
    return_hub_card: &HubCard,
    historical_governance: &ValidatedGovernanceClosure,
) -> Result<(), PreparedHubCardContactBindingError> {
    check_prepared_hub_card_contact_digest(prepared)?;
    if prepared.local_account == prepared.peer_account
        || prepared.peer_account != return_hub_card.unsigned.account_id
        || prepared.card_hash
            != derive_hub_card_hash(return_hub_card).map_err(HubCardStoreError::from)?
        || prepared.manifest_id != return_hub_card.unsigned.manifest_id
        || prepared.manifest_generation != return_hub_card.unsigned.manifest_generation
        || prepared.signer_device_id != return_hub_card.unsigned.signer_device_id
        || prepared.signer_device_generation != return_hub_card.unsigned.signer_device_generation
    {
        return Err(PreparedHubCardContactBindingError::BindingMismatch);
    }
    let historical_manifest = historical_governance.manifest();
    if prepared.historical_authority_commitment
        != *historical_governance.manifest_authority_commitment()
        || prepared.historical_governance_cas_snapshot
            != *historical_governance.governance_cas_snapshot()
        || historical_manifest.id_body.account_id != prepared.peer_account
        || historical_manifest.manifest_id != prepared.manifest_id
        || historical_manifest.id_body.generation != prepared.manifest_generation
    {
        return Err(PreparedHubCardContactBindingError::AuthorityMismatch);
    }
    Ok(())
}

pub(crate) fn apply_checked_bootstrap_contact_card_in_write(
    checked: CheckedHubCardMutation<'_, '_>,
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    apply_checked_hub_card_in_write(checked)
}

fn bounded_descriptor_value<T>(table: &T, key: &[u8]) -> Result<Option<Vec<u8>>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let value = table.get(key)?;
    let Some(value) = value else {
        return Ok(None);
    };
    let maximum = if key == CURRENT_DESCRIPTOR_REVISION_KEY {
        CURRENT_DESCRIPTOR_REVISION_BYTES
    } else {
        MAX_CURRENT_DESCRIPTOR_BYTES
    };
    if value.value().len() > maximum {
        return Err(HubCardStoreError::CurrentDescriptorByteQuotaExceeded);
    }
    Ok(Some(value.value().to_vec()))
}

fn prepared_hub_card_digest(
    prepared: &PreparedHubCardMutation,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_MUTATION_DIGEST_DOMAIN);
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(&[match prepared.outcome {
        HubCardPutOutcome::Inserted => 1,
        HubCardPutOutcome::Updated => 2,
        HubCardPutOutcome::AlreadyPresent => 3,
    }]);
    digest_hub_card_guards(&mut hasher, &prepared.rows)?;
    digest_hub_card_guard(&mut hasher, &prepared.descriptor)?;
    digest_hub_card_guard(&mut hasher, &prepared.revision)?;
    Ok(*hasher.finalize().as_bytes())
}

fn prepare_hub_card_contact(
    local_account: AccountId,
    peer_account: AccountId,
    card: &HubCard,
    historical_authority_commitment: ManifestAuthorityCommitment,
    historical_governance_cas_snapshot: GovernanceCasSnapshot,
    mutation: PreparedHubCardMutation,
) -> Result<PreparedHubCardContact, HubCardStoreError> {
    let mut prepared = PreparedHubCardContact {
        local_account,
        peer_account,
        card_hash: derive_hub_card_hash(card)?,
        manifest_id: card.unsigned.manifest_id,
        manifest_generation: card.unsigned.manifest_generation,
        signer_device_id: card.unsigned.signer_device_id,
        signer_device_generation: card.unsigned.signer_device_generation,
        historical_authority_commitment,
        historical_governance_cas_snapshot,
        mutation,
        digest: [0; 32],
    };
    prepared.digest = prepared_hub_card_contact_digest(&prepared)?;
    Ok(prepared)
}

fn check_prepared_hub_card_contact_digest(
    prepared: &PreparedHubCardContact,
) -> Result<(), HubCardStoreError> {
    if prepared_hub_card_contact_digest(prepared)? != prepared.digest {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard contact digest is invalid",
        ));
    }
    Ok(())
}

fn prepared_hub_card_contact_digest(
    prepared: &PreparedHubCardContact,
) -> Result<[u8; 32], HubCardStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_CONTACT_DIGEST_DOMAIN);
    digest_part(&mut hasher, prepared.local_account.as_bytes())?;
    digest_part(&mut hasher, prepared.peer_account.as_bytes())?;
    digest_part(&mut hasher, prepared.card_hash.as_bytes())?;
    digest_part(&mut hasher, prepared.manifest_id.as_bytes())?;
    digest_part(&mut hasher, &prepared.manifest_generation.to_be_bytes())?;
    digest_part(&mut hasher, prepared.signer_device_id.as_bytes())?;
    digest_part(
        &mut hasher,
        &prepared.signer_device_generation.to_be_bytes(),
    )?;
    digest_part(
        &mut hasher,
        &encode_canonical_body(&prepared.historical_authority_commitment)?,
    )?;
    digest_governance_cas_snapshot(&mut hasher, &prepared.historical_governance_cas_snapshot)?;
    digest_part(&mut hasher, &prepared_hub_card_digest(&prepared.mutation)?)?;
    Ok(*hasher.finalize().as_bytes())
}

fn digest_governance_cas_snapshot(
    hasher: &mut blake3::Hasher,
    snapshot: &GovernanceCasSnapshot,
) -> Result<(), HubCardStoreError> {
    match snapshot {
        GovernanceCasSnapshot::Absent => digest_part(hasher, &[0]),
        GovernanceCasSnapshot::Current {
            manifest_id,
            manifest_generation,
            governance_heads,
            commitment_fingerprint,
        } => {
            digest_part(hasher, &[1])?;
            digest_part(hasher, manifest_id.as_bytes())?;
            digest_part(hasher, &manifest_generation.to_be_bytes())?;
            digest_part(
                hasher,
                &u64::try_from(governance_heads.len())
                    .map_err(|_| HubCardStoreError::InvalidCard)?
                    .to_be_bytes(),
            )?;
            for head in governance_heads.as_slice() {
                digest_part(hasher, head.as_bytes())?;
            }
            digest_part(hasher, commitment_fingerprint)
        }
    }
}

fn digest_hub_card_guards(
    hasher: &mut blake3::Hasher,
    guards: &[HubCardRawGuard],
) -> Result<(), HubCardStoreError> {
    digest_part(
        hasher,
        &u64::try_from(guards.len())
            .map_err(|_| HubCardStoreError::InvalidCard)?
            .to_be_bytes(),
    )?;
    for guard in guards {
        digest_hub_card_guard(hasher, guard)?;
    }
    Ok(())
}

fn digest_hub_card_guard(
    hasher: &mut blake3::Hasher,
    guard: &HubCardRawGuard,
) -> Result<(), HubCardStoreError> {
    digest_part(hasher, &guard.key)?;
    digest_hub_card_optional(hasher, guard.expected.as_deref())?;
    digest_hub_card_optional(hasher, guard.proposed.as_deref())
}

fn digest_hub_card_optional(
    hasher: &mut blake3::Hasher,
    value: Option<&[u8]>,
) -> Result<(), HubCardStoreError> {
    match value {
        Some(value) => {
            hasher.update(&[1]);
            digest_part(hasher, value)
        }
        None => {
            hasher.update(&[0]);
            Ok(())
        }
    }
}

fn ensure_strict_guard_order(guards: &[HubCardRawGuard]) -> Result<(), HubCardStoreError> {
    if guards.windows(2).any(|pair| pair[0].key >= pair[1].key) {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard guards are not strictly sorted",
        ));
    }
    Ok(())
}

fn ensure_strict_outcome_order(
    outcomes: &[(AccountId, HubCardPutOutcome)],
) -> Result<(), HubCardStoreError> {
    if outcomes.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard outcomes are not strictly sorted",
        ));
    }
    Ok(())
}

fn ensure_prepared_mutation_shape(
    prepared: &PreparedHubCardMutation,
) -> Result<(), HubCardStoreError> {
    ensure_strict_guard_order(&prepared.rows)?;
    ensure_guard_values_within(&prepared.rows, MAX_STORED_HUB_CARD_BYTES)?;
    ensure_guard_values_within(
        std::slice::from_ref(&prepared.descriptor),
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    ensure_guard_values_within(
        std::slice::from_ref(&prepared.revision),
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    if prepared.descriptor.key.as_slice() != prepared.account_id.as_bytes().as_slice()
        || prepared.revision.key.as_slice() != CURRENT_DESCRIPTOR_REVISION_KEY
    {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard mutation guard scope is invalid",
        ));
    }
    Ok(())
}

fn ensure_prepared_batch_shape(prepared: &PreparedHubCardBatch) -> Result<(), HubCardStoreError> {
    ensure_strict_guard_order(&prepared.rows)?;
    ensure_strict_guard_order(&prepared.descriptors)?;
    ensure_strict_outcome_order(&prepared.outcomes)?;
    ensure_guard_values_within(&prepared.rows, MAX_STORED_HUB_CARD_BYTES)?;
    ensure_guard_values_within(&prepared.descriptors, MAX_CURRENT_DESCRIPTOR_BYTES)?;
    ensure_guard_values_within(
        std::slice::from_ref(&prepared.revision),
        MAX_CURRENT_DESCRIPTOR_BYTES,
    )?;
    if prepared.descriptors.len() != prepared.outcomes.len()
        || prepared.revision.key.as_slice() != CURRENT_DESCRIPTOR_REVISION_KEY
    {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard batch guard scope is invalid",
        ));
    }
    for (descriptor, (account_id, _)) in prepared.descriptors.iter().zip(&prepared.outcomes) {
        if descriptor.key.as_slice() != account_id.as_bytes().as_slice() {
            return Err(HubCardStoreError::Corrupt(
                "prepared HubCard batch descriptor scope is invalid",
            ));
        }
    }
    Ok(())
}

fn ensure_guard_values_within(
    guards: &[HubCardRawGuard],
    maximum_value_bytes: usize,
) -> Result<(), HubCardStoreError> {
    if guards.iter().any(|guard| {
        guard
            .expected
            .as_ref()
            .is_some_and(|value| value.len() > maximum_value_bytes)
            || guard
                .proposed
                .as_ref()
                .is_some_and(|value| value.len() > maximum_value_bytes)
    }) {
        return Err(HubCardStoreError::Corrupt(
            "prepared HubCard guard value exceeds byte quota",
        ));
    }
    Ok(())
}

fn check_hub_card_guard(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &HubCardRawGuard,
    maximum_value_bytes: usize,
) -> Result<(), HubCardStoreError> {
    let current = write
        .open_table(table)?
        .get(guard.key.as_slice())?
        .map(|value| {
            if value.value().len() > maximum_value_bytes {
                return Err(HubCardStoreError::Corrupt(
                    "prepared HubCard guard value exceeds byte quota",
                ));
            }
            Ok(value.value().to_vec())
        })
        .transpose()?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    if current != guard.expected {
        return Err(HubCardStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn apply_hub_card_guard(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &HubCardRawGuard,
) -> Result<(), HubCardStoreError> {
    let mut table = write.open_table(table)?;
    match &guard.proposed {
        Some(value) => {
            table.insert(guard.key.as_slice(), value.as_slice())?;
        }
        None => {
            table.remove(guard.key.as_slice())?;
        }
    }
    Ok(())
}

fn decode_entry(key: &[u8], encoded: &[u8]) -> Result<(HubCard, CardAuthority), HubCardStoreError> {
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_hub_card_decode();
    if key.len() != KEY_BYTES {
        return Err(HubCardStoreError::Corrupt("HubCard key length is invalid"));
    }
    let (card, detached) = decode_stored_value(encoded)?;
    let canonical = encode_canonical_body(&card)?;
    if card_key(&card, &canonical) != key {
        return Err(HubCardStoreError::Corrupt(
            "HubCard key does not match value",
        ));
    }
    let authority = match (card_authority(&card), detached) {
        (Some(authority), None) => authority,
        (None, Some(authority)) => {
            check_hub_card(&card, &authority.manifest)
                .map_err(|_| HubCardStoreError::Corrupt("stored HubCard crypto is invalid"))?;
            authority
        }
        (Some(_), Some(_)) => {
            return Err(HubCardStoreError::Corrupt(
                "stored HubCard has ambiguous authority",
            ));
        }
        (None, None) => {
            return Err(HubCardStoreError::Corrupt(
                "stored HubCard has no authority",
            ));
        }
    };
    Ok((card, authority))
}

fn card_authority(card: &HubCard) -> Option<CardAuthority> {
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_hub_card_trust();
    let Some(proof_bytes) = &card.unsigned.inline_manifest_proof else {
        return None;
    };
    let Ok(proof) = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice()) else {
        return None;
    };
    let manifest = proof.manifest.decode().ok()?;
    let mut catalog = ManifestCatalog::new();
    if catalog
        .validate_and_insert(&manifest, proof.governance_operations.as_slice())
        .is_err()
        || catalog.validated_manifest(manifest.manifest_id).is_none()
    {
        return None;
    }
    let reachable = reachable_governance(&proof)?;
    Some(CardAuthority {
        local_account: None,
        manifest,
        reachable,
        base: pruned_base(proof.governance_operations.as_slice()),
    })
}

fn detached_authority(
    local_account: AccountId,
    manifest: &DeviceManifest,
    governance: &[GovernanceEnvelope],
) -> Result<CardAuthority, HubCardStoreError> {
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_hub_card_trust();
    if local_account == manifest.id_body.account_id {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest, governance)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if catalog.validated_manifest(manifest.manifest_id).is_none() {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let operations = governance
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    if operations.len() != governance.len() || operations.len() > MAX_PEER_GOVERNANCE_RECORDS {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let mut pending = manifest.id_body.governance_heads.as_slice().to_vec();
    let mut reachable = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !reachable.insert(operation_id) {
            continue;
        }
        let operation = operations
            .get(&operation_id)
            .ok_or(HubCardStoreError::AuthorityMismatch)?;
        pending.extend(operation.closure_parents(|parent| operations.contains_key(parent)));
    }
    Ok(CardAuthority {
        local_account: Some(local_account),
        manifest: manifest.clone(),
        reachable,
        base: pruned_base(governance),
    })
}

fn detached_authority_from_validated_closure(
    local_account: AccountId,
    governance: &ValidatedGovernanceClosure,
) -> Result<CardAuthority, HubCardStoreError> {
    if local_account == governance.account_id()
        || governance.operation_ids().len() > MAX_PEER_GOVERNANCE_RECORDS
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    Ok(CardAuthority {
        local_account: Some(local_account),
        manifest: governance.manifest().clone(),
        reachable: governance.operation_ids().iter().copied().collect(),
        base: pruned_base(governance.operations()),
    })
}

#[cfg(test)]
pub(crate) fn prepare_pairing_contact_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    governance: &[GovernanceEnvelope],
) -> Result<PreparedHubCardMutation, HubCardStoreError> {
    let card = verified_card.card();
    if validated_manifest.manifest() != verified_card.resolved_manifest()
        || card.unsigned.account_id != validated_manifest.manifest().id_body.account_id
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    check_hub_card(card, validated_manifest.manifest())?;
    let synced = detached_authority(local_account, validated_manifest.manifest(), governance)?;
    let canonical = encode_canonical_body(card)?;
    let (authority, encoded) = if card.unsigned.inline_manifest_proof.is_some() {
        let authority = card_authority(card).ok_or(HubCardStoreError::AuthorityMismatch)?;
        if authority.manifest != synced.manifest || authority.reachable != synced.reachable {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        let encoded = encode_value(&canonical)?;
        (authority, encoded)
    } else {
        let encoded = encode_detached_value(&canonical, &synced)?;
        (synced, encoded)
    };
    prepare_cross_account(read, card, &authority, &canonical, &encoded)
}

fn validate_bootstrap_contact_validated(
    local_account: AccountId,
    governance: &ValidatedGovernanceClosure,
    verified_card: &CryptographicallyVerifiedHubCard,
) -> Result<Option<CardAuthority>, HubCardStoreError> {
    let card = verified_card.card();
    let manifest = governance.manifest();
    let signer = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == card.unsigned.signer_device_id
                && entry.device_generation == card.unsigned.signer_device_generation
        })
        .ok_or(HubCardStoreError::AuthorityMismatch)?;
    if local_account == card.unsigned.account_id
        || governance.account_id() != card.unsigned.account_id
        || verified_card.resolved_manifest() != manifest
        || card.unsigned.account_id != manifest.id_body.account_id
        || card.unsigned.manifest_id != manifest.manifest_id
        || card.unsigned.manifest_generation != manifest.id_body.generation
        || signer.signing_public_key != card.unsigned.signer_public_key
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let Some(proof_bytes) = &card.unsigned.inline_manifest_proof else {
        return Ok(None);
    };
    let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if encode_canonical_body(&proof)
        .map_err(HubCardStoreError::from)?
        .as_slice()
        != proof_bytes.as_slice()
        || proof
            .manifest
            .decode()
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?
            != *manifest
        || proof.governance_operations.as_slice() != governance.operations()
        || proof.checkpoint.is_some()
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    Ok(Some(CardAuthority {
        local_account: None,
        manifest: governance.manifest().clone(),
        reachable: governance.operation_ids().iter().copied().collect(),
        base: pruned_base(governance.operations()),
    }))
}

fn prepare_bootstrap_contact_validated_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    governance: &ValidatedGovernanceClosure,
    verified_card: &CryptographicallyVerifiedHubCard,
    inline_authority: Option<CardAuthority>,
) -> Result<PreparedHubCardMutation, HubCardStoreError> {
    let card = verified_card.card();
    let canonical = encode_canonical_body(card)?;
    let (authority, encoded) = match inline_authority {
        Some(authority) => (authority, encode_value(&canonical)?),
        None => {
            let authority = detached_authority_from_validated_closure(local_account, governance)?;
            let encoded = encode_detached_value(&canonical, &authority)?;
            (authority, encoded)
        }
    };
    prepare_cross_account(read, card, &authority, &canonical, &encoded)
}

pub(crate) struct PairingContactBatchInput<'a> {
    pub(crate) validated_manifest: &'a ValidatedManifest,
    pub(crate) verified_card: &'a CryptographicallyVerifiedHubCard,
    pub(crate) governance: &'a [GovernanceEnvelope],
}

/// Read-side accepted-contact preparation. The caller owns the accepted-contact
/// and peer-governance guards; this batch owns only HubCard rows/descriptors.
pub(crate) struct AcceptedContactBatchInput<'a> {
    pub(crate) validated_manifest: &'a ValidatedManifest,
    pub(crate) verified_card: &'a CryptographicallyVerifiedHubCard,
    pub(crate) governance: &'a [GovernanceEnvelope],
}

pub(crate) fn prepare_pairing_contacts_batch_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    contacts: &[PairingContactBatchInput<'_>],
) -> Result<PreparedHubCardBatch, HubCardStoreError> {
    let audit = {
        let accounts = contacts
            .iter()
            .map(|contact| contact.verified_card.card().unsigned.account_id)
            .collect::<Vec<_>>();
        audit_accounts(read, &accounts)?
    };
    let mut proposals = Vec::with_capacity(contacts.len());
    let mut accounts = BTreeSet::new();
    for contact in contacts {
        let card = contact.verified_card.card();
        if contact.validated_manifest.manifest() != contact.verified_card.resolved_manifest()
            || card.unsigned.account_id != contact.validated_manifest.manifest().id_body.account_id
            || !accounts.insert(card.unsigned.account_id)
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        check_hub_card(card, contact.validated_manifest.manifest())?;
        let synced = detached_authority(
            local_account,
            contact.validated_manifest.manifest(),
            contact.governance,
        )?;
        let canonical = encode_canonical_body(card)?;
        let (authority, encoded) = if card.unsigned.inline_manifest_proof.is_some() {
            let authority = card_authority(card).ok_or(HubCardStoreError::AuthorityMismatch)?;
            if authority.manifest != synced.manifest || authority.reachable != synced.reachable {
                return Err(HubCardStoreError::AuthorityMismatch);
            }
            (authority, encode_value(&canonical)?)
        } else {
            let encoded = encode_detached_value(&canonical, &synced)?;
            (synced, encoded)
        };
        proposals.push(propose_cross_account(
            &audit, card, &authority, &canonical, &encoded,
        )?);
    }
    prepare_hub_card_batch_rows(read, &audit, proposals)
}

/// Prepare all accepted-contact HubCard rows from one read snapshot so the
/// eventual composite transaction can check every raw guard before writing.
pub(crate) fn prepare_accepted_contacts_batch_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    contacts: &[AcceptedContactBatchInput<'_>],
) -> Result<PreparedHubCardBatch, HubCardStoreError> {
    let audit = {
        let accounts = contacts
            .iter()
            .map(|contact| contact.verified_card.card().unsigned.account_id)
            .collect::<Vec<_>>();
        audit_accounts(read, &accounts)?
    };
    let mut proposals = Vec::with_capacity(contacts.len());
    let mut accounts = BTreeSet::new();
    for contact in contacts {
        let card = contact.verified_card.card();
        if contact.validated_manifest.manifest() != contact.verified_card.resolved_manifest()
            || card.unsigned.account_id != contact.validated_manifest.manifest().id_body.account_id
            || !accounts.insert(card.unsigned.account_id)
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        check_hub_card(card, contact.validated_manifest.manifest())?;
        let detached = detached_authority(
            local_account,
            contact.validated_manifest.manifest(),
            contact.governance,
        )?;
        let canonical = encode_canonical_body(card)?;
        let (authority, encoded) = if card.unsigned.inline_manifest_proof.is_some() {
            let authority = card_authority(card).ok_or(HubCardStoreError::AuthorityMismatch)?;
            if authority.manifest != detached.manifest || authority.reachable != detached.reachable
            {
                return Err(HubCardStoreError::AuthorityMismatch);
            }
            (authority, encode_value(&canonical)?)
        } else {
            let encoded = encode_detached_value(&canonical, &detached)?;
            (detached, encoded)
        };
        proposals.push(propose_cross_account(
            &audit, card, &authority, &canonical, &encoded,
        )?);
    }
    prepare_hub_card_batch_rows(read, &audit, proposals)
}

fn prepare_cross_account(
    read: &redb::ReadTransaction,
    card: &HubCard,
    authority: &CardAuthority,
    canonical: &[u8],
    encoded: &[u8],
) -> Result<PreparedHubCardMutation, HubCardStoreError> {
    let audit = audit_accounts(read, &[card.unsigned.account_id])?;
    let proposal = propose_cross_account(&audit, card, authority, canonical, encoded)?;
    prepare_hub_card_batch_rows(read, &audit, vec![proposal])
        .map(|batch| {
            let descriptor = batch
                .descriptors
                .into_iter()
                .next()
                .expect("single HubCard proposal has one descriptor");
            let outcome = batch.outcomes[0].1;
            PreparedHubCardMutation {
                account_id: card.unsigned.account_id,
                rows: batch.rows,
                descriptor,
                revision: batch.revision,
                outcome,
                digest: [0; 32],
            }
        })
        .and_then(|mut prepared| {
            prepared.digest = prepared_hub_card_digest(&prepared)?;
            Ok(prepared)
        })
}

fn propose_cross_account(
    audit: &TableAudit,
    card: &HubCard,
    authority: &CardAuthority,
    canonical: &[u8],
    encoded: &[u8],
) -> Result<(AccountId, Vec<StoredCard>, HubCardPutOutcome), HubCardStoreError> {
    let key = card_key(card, canonical);
    let account_id = card.unsigned.account_id;
    let existing = audit.accounts.get(&account_id).cloned().unwrap_or_default();
    match evaluate_proposed(&existing, card, authority) {
        ProposedEvaluation::Reject(error) | ProposedEvaluation::RecordConflict(error) => {
            return Err(error);
        }
        ProposedEvaluation::Accept => {}
    }
    if let Some(stored) = existing.iter().find(|stored| stored.key == key) {
        if stored.authority.manifest != authority.manifest
            || stored.authority.reachable != authority.reachable
        {
            return Err(HubCardStoreError::DetachedAuthorityConflicted);
        }
        return Ok((account_id, existing, HubCardPutOutcome::AlreadyPresent));
    }
    let stale = stale_route_keys(&existing, card, authority)
        .into_iter()
        .collect::<BTreeSet<_>>();
    let mut proposed = existing
        .iter()
        .filter(|stored| !stale.contains(&stored.key))
        .cloned()
        .collect::<Vec<_>>();
    proposed.push(StoredCard {
        key,
        encoded: encoded.to_vec(),
        card: card.clone(),
        authority: authority.clone(),
    });
    let outcome = if existing.is_empty() {
        HubCardPutOutcome::Inserted
    } else {
        HubCardPutOutcome::Updated
    };
    Ok((account_id, proposed, outcome))
}

fn card_key(card: &HubCard, canonical: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(KEY_BYTES);
    key.extend_from_slice(card.unsigned.account_id.as_bytes());
    key.extend_from_slice(card.unsigned.signer_device_id.as_bytes());
    key.extend_from_slice(&card.unsigned.signer_device_generation.to_be_bytes());
    key.extend_from_slice(&blake3::derive_key(CARD_KEY_DOMAIN, canonical));
    key
}

fn current_descriptor_payload(
    account_id: AccountId,
    cards: &[StoredCard],
) -> Result<Vec<u8>, HubCardStoreError> {
    if cards.is_empty() {
        let mut payload = Vec::with_capacity(1 + AccountId::BYTE_LEN);
        payload.push(0);
        payload.extend_from_slice(account_id.as_bytes());
        return Ok(payload);
    }
    match current_snapshot(account_id, cards) {
        Ok(snapshot) => selected_descriptor_payload(&snapshot),
        Err(
            HubCardStoreError::ManifestLineageConflicted
            | HubCardStoreError::RouteGenerationConflicted { .. }
            | HubCardStoreError::EndpointIdConflicted
            | HubCardStoreError::DivergentHighWater,
        ) => {
            let mut hasher = blake3::Hasher::new_derive_key(CURRENT_DESCRIPTOR_DOMAIN);
            for stored in cards {
                digest_part(&mut hasher, &stored.key)?;
                digest_part(&mut hasher, &stored.encoded)?;
            }
            let mut payload = Vec::with_capacity(1 + AccountId::BYTE_LEN + 32);
            payload.push(2);
            payload.extend_from_slice(account_id.as_bytes());
            payload.extend_from_slice(hasher.finalize().as_bytes());
            Ok(payload)
        }
        Err(error) => Err(error),
    }
}

fn selected_descriptor_payload(snapshot: &HubCardSnapshot) -> Result<Vec<u8>, HubCardStoreError> {
    if snapshot.cards().is_empty() {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor has no selected card",
        ));
    }
    let mut payload = Vec::new();
    payload.push(1);
    payload.extend_from_slice(snapshot.account_id().as_bytes());
    payload.extend_from_slice(snapshot.manifest_id().as_bytes());
    payload.extend_from_slice(&snapshot.manifest_generation().to_be_bytes());
    payload.extend_from_slice(&snapshot.rotation_epoch().to_be_bytes());
    append_count(
        &mut payload,
        snapshot
            .manifest()
            .id_body
            .governance_heads
            .as_slice()
            .len(),
    )?;
    for head in snapshot.manifest().id_body.governance_heads.as_slice() {
        payload.extend_from_slice(head.as_bytes());
    }
    let mut card_keys = snapshot
        .cards()
        .iter()
        .map(|card| {
            let canonical = encode_canonical_body(card)?;
            Ok(card_key(card, &canonical))
        })
        .collect::<Result<Vec<_>, HubCardStoreError>>()?;
    card_keys.sort();
    if card_keys.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor card keys are not unique",
        ));
    }
    append_count(&mut payload, card_keys.len())?;
    for key in card_keys {
        payload.extend_from_slice(&key);
    }

    let mut bindings = snapshot.device_routes().to_vec();
    bindings.sort_by_key(|binding| {
        (
            binding.unsigned.device_id,
            binding.unsigned.device_generation,
        )
    });
    if bindings.windows(2).any(|pair| {
        (
            pair[0].unsigned.device_id,
            pair[0].unsigned.device_generation,
        ) >= (
            pair[1].unsigned.device_id,
            pair[1].unsigned.device_generation,
        )
    }) {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor binding selectors are not unique",
        ));
    }
    append_count(&mut payload, bindings.len())?;
    for binding in bindings {
        let canonical = encode_canonical_body(&binding)?;
        let length = u32::try_from(canonical.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
        payload.extend_from_slice(&length.to_be_bytes());
        payload.extend_from_slice(&canonical);
    }
    Ok(payload)
}

fn append_count(output: &mut Vec<u8>, count: usize) -> Result<(), HubCardStoreError> {
    let count = u16::try_from(count).map_err(|_| HubCardStoreError::InvalidCard)?;
    output.extend_from_slice(&count.to_be_bytes());
    Ok(())
}

fn encode_current_descriptor(revision: u64, payload: &[u8]) -> Result<Vec<u8>, HubCardStoreError> {
    if revision == 0 {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision is zero",
        ));
    }
    let encoded_length = CURRENT_DESCRIPTOR_HEADER_BYTES
        .checked_add(payload.len())
        .and_then(|length| length.checked_add(32))
        .ok_or(HubCardStoreError::CurrentDescriptorByteQuotaExceeded)?;
    if encoded_length > MAX_CURRENT_DESCRIPTOR_BYTES {
        return Err(HubCardStoreError::CurrentDescriptorByteQuotaExceeded);
    }
    let mut encoded = Vec::with_capacity(CURRENT_DESCRIPTOR_HEADER_BYTES + payload.len() + 32);
    encoded.extend_from_slice(&CURRENT_DESCRIPTOR_VERSION.to_be_bytes());
    encoded.extend_from_slice(&revision.to_be_bytes());
    encoded.extend_from_slice(payload);
    encoded.extend_from_slice(&blake3::derive_key(CURRENT_DESCRIPTOR_DOMAIN, &encoded));
    Ok(encoded)
}

fn decode_current_descriptor(encoded: &[u8]) -> Result<(u64, &[u8]), HubCardStoreError> {
    if encoded.len() > MAX_CURRENT_DESCRIPTOR_BYTES {
        return Err(HubCardStoreError::CurrentDescriptorByteQuotaExceeded);
    }
    if encoded.len() < CURRENT_DESCRIPTOR_HEADER_BYTES + 1 + AccountId::BYTE_LEN + 32
        || u16::from_be_bytes(
            encoded[..2]
                .try_into()
                .map_err(|_| HubCardStoreError::Corrupt("current descriptor is truncated"))?,
        ) != CURRENT_DESCRIPTOR_VERSION
    {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor header is invalid",
        ));
    }
    let revision = u64::from_be_bytes(
        encoded[2..10]
            .try_into()
            .map_err(|_| HubCardStoreError::Corrupt("current descriptor is truncated"))?,
    );
    let body_end = encoded.len() - 32;
    if revision == 0
        || blake3::derive_key(CURRENT_DESCRIPTOR_DOMAIN, &encoded[..body_end])
            != encoded[body_end..]
    {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor digest is invalid",
        ));
    }
    Ok((
        revision,
        &encoded[CURRENT_DESCRIPTOR_HEADER_BYTES..body_end],
    ))
}

fn encode_current_revision(
    revision: u64,
) -> Result<[u8; CURRENT_DESCRIPTOR_REVISION_BYTES], HubCardStoreError> {
    if revision == 0 {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision is zero",
        ));
    }
    let mut encoded = [0_u8; CURRENT_DESCRIPTOR_REVISION_BYTES];
    encoded[..2].copy_from_slice(&CURRENT_DESCRIPTOR_VERSION.to_be_bytes());
    encoded[2..10].copy_from_slice(&revision.to_be_bytes());
    let digest = blake3::derive_key(CURRENT_DESCRIPTOR_REVISION_DOMAIN, &encoded[..10]);
    encoded[10..].copy_from_slice(&digest);
    Ok(encoded)
}

fn decode_current_revision(encoded: &[u8]) -> Result<u64, HubCardStoreError> {
    if encoded.len() != CURRENT_DESCRIPTOR_REVISION_BYTES
        || u16::from_be_bytes(
            encoded[..2]
                .try_into()
                .map_err(|_| HubCardStoreError::Corrupt("current revision is truncated"))?,
        ) != CURRENT_DESCRIPTOR_VERSION
        || blake3::derive_key(CURRENT_DESCRIPTOR_REVISION_DOMAIN, &encoded[..10]) != encoded[10..]
    {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision is invalid",
        ));
    }
    let revision = u64::from_be_bytes(
        encoded[2..10]
            .try_into()
            .map_err(|_| HubCardStoreError::Corrupt("current revision is truncated"))?,
    );
    if revision == 0 {
        return Err(HubCardStoreError::Corrupt(
            "current HubCard descriptor revision is zero",
        ));
    }
    Ok(revision)
}

fn digest_part(hasher: &mut blake3::Hasher, bytes: &[u8]) -> Result<(), HubCardStoreError> {
    hasher.update(
        &u64::try_from(bytes.len())
            .map_err(|_| HubCardStoreError::InvalidCard)?
            .to_be_bytes(),
    );
    hasher.update(bytes);
    Ok(())
}

pub(crate) fn current_with_descriptor_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<(Option<HubCardSnapshot>, HubCardCurrentDescriptorGuard), HubCardStoreError> {
    let cards = read.open_table(schema::HUB_CARDS)?;
    let (stored, unreadable) = account_cards(&cards, account_id)?;
    let stored = stored.as_slice();
    let raw = {
        let descriptors = read.open_table(schema::HUB_CARD_CURRENT)?;
        bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?
    };
    stored_account_revision(raw.as_deref(), account_id, stored, &unreadable)?;
    let snapshot = if stored.is_empty() {
        None
    } else {
        Some(current_snapshot(account_id, stored)?)
    };
    Ok((snapshot, HubCardCurrentDescriptorGuard { account_id, raw }))
}

pub(crate) fn assert_current_descriptor_in_write(
    write: &redb::WriteTransaction,
    guard: &HubCardCurrentDescriptorGuard,
) -> Result<(), HubCardStoreError> {
    let descriptors = write.open_table(schema::HUB_CARD_CURRENT)?;
    let current = bounded_descriptor_value(&descriptors, guard.account_id.as_bytes().as_slice())?;
    if current.as_deref() != guard.raw() {
        return Err(HubCardStoreError::PreparedStateChanged);
    }
    Ok(())
}

fn encode_value(canonical: &[u8]) -> Result<Vec<u8>, HubCardStoreError> {
    if canonical.len() > HUB_CARD_NETWORK_BODY_BYTES {
        return Err(HubCardStoreError::InvalidCard);
    }
    let length = u32::try_from(canonical.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(canonical);
    Ok(encoded)
}

fn encode_detached_value(
    canonical: &[u8],
    authority: &CardAuthority,
) -> Result<Vec<u8>, HubCardStoreError> {
    let local_account = authority
        .local_account
        .ok_or(HubCardStoreError::AuthorityMismatch)?;
    let manifest = encode_canonical_body(&authority.manifest)?;
    if manifest.len() > DEVICE_MANIFEST_BODY_BYTES
        || authority.reachable.len() > MAX_PEER_GOVERNANCE_RECORDS
    {
        return Err(HubCardStoreError::InvalidCard);
    }
    let manifest_len = u32::try_from(manifest.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
    let reachable_len =
        u32::try_from(authority.reachable.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
    let mut encoded = encode_value(canonical)?;
    let base_len = authority.base.as_ref().map_or(0, |base| {
        8 + 32 * (base.covered_heads.len() + base.devices.len())
    });
    if base_len > CARD_BASE_MAX_BYTES {
        return Err(HubCardStoreError::InvalidCard);
    }
    let suffix_len = DETACHED_AUTHORITY_HEADER_BYTES
        .checked_add(manifest.len())
        .and_then(|length| length.checked_add(authority.reachable.len().checked_mul(32)?))
        .and_then(|length| length.checked_add(base_len))
        .ok_or(HubCardStoreError::InvalidCard)?;
    if encoded
        .len()
        .checked_add(suffix_len)
        .is_none_or(|length| length > MAX_HUB_CARD_BYTES_PER_ACCOUNT)
    {
        return Err(HubCardStoreError::AccountByteQuotaExceeded);
    }
    encoded.reserve(suffix_len);
    encoded.push(DETACHED_AUTHORITY_TAG);
    encoded.extend_from_slice(local_account.as_bytes());
    encoded.extend_from_slice(&manifest_len.to_be_bytes());
    encoded.extend_from_slice(&reachable_len.to_be_bytes());
    // 0: the closure holds its whole history; else the pruned base's count plus one.
    let base = authority
        .base
        .as_ref()
        .map_or(Some(0), |base| base.count.checked_add(1))
        .ok_or(HubCardStoreError::InvalidCard)?;
    encoded.extend_from_slice(&base.to_be_bytes());
    encoded.extend_from_slice(&manifest);
    for operation_id in &authority.reachable {
        encoded.extend_from_slice(operation_id.as_bytes());
    }
    // A pruned base: its covered heads, then its device digests, each with its count.
    if let Some(base) = &authority.base {
        let length =
            |count: usize| u32::try_from(count).map_err(|_| HubCardStoreError::InvalidCard);
        encoded.extend_from_slice(&length(base.covered_heads.len())?.to_be_bytes());
        for head in &base.covered_heads {
            encoded.extend_from_slice(head.as_bytes());
        }
        encoded.extend_from_slice(&length(base.devices.len())?.to_be_bytes());
        for device in &base.devices {
            encoded.extend_from_slice(device);
        }
    }
    Ok(encoded)
}

/// Repair of the deferred check: drops the rows that do not decode and rewrites the descriptor
/// of each account they belonged to from its remaining rows. A dropped card is fetched again
/// from its peer, which publishes it.
pub(crate) fn repair_hub_cards(store: &Store) -> Result<(), StoreError> {
    let to_store = |error: HubCardStoreError| match error {
        HubCardStoreError::Store(error) => error,
        HubCardStoreError::Canonical(CanonicalWireError::Unknown(part)) => {
            StoreError::UnknownBody(part)
        }
        _ => StoreError::Corrupt("HubCard repair failed"),
    };
    let write = crate::durable_write(&store.database())?;
    {
        let mut cards = write.open_table(schema::HUB_CARDS)?;
        let audit = card_accounts(&cards)
            .and_then(|accounts| audit_table(&cards, &accounts))
            .map_err(to_store)?;
        for key in &audit.malformed {
            cards.remove(key.as_slice())?;
        }
        let mut descriptors = write.open_table(schema::HUB_CARD_CURRENT)?;
        let mut revision = match descriptors.get(CURRENT_DESCRIPTOR_REVISION_KEY)? {
            Some(value) => decode_current_revision(value.value()).unwrap_or(0),
            None => 0,
        };
        for (account_id, rows) in &audit.unreadable {
            for (key, _) in rows {
                cards.remove(key.as_slice())?;
            }
            let remaining = audit
                .accounts
                .get(account_id)
                .map(Vec::as_slice)
                .unwrap_or_default();
            if remaining.is_empty() {
                descriptors.remove(account_id.as_bytes().as_slice())?;
                continue;
            }
            revision = revision
                .checked_add(1)
                .ok_or(StoreError::Corrupt("HubCard descriptor revision exhausted"))?;
            let payload = current_descriptor_payload(*account_id, remaining).map_err(to_store)?;
            let encoded = encode_current_descriptor(revision, &payload).map_err(to_store)?;
            descriptors.insert(account_id.as_bytes().as_slice(), encoded.as_slice())?;
        }
        if revision > 0 {
            let encoded = encode_current_revision(revision).map_err(to_store)?;
            descriptors.insert(CURRENT_DESCRIPTOR_REVISION_KEY, encoded.as_slice())?;
        }
        let (count, bytes) = scan_card_totals(&cards).map_err(to_store)?;
        descriptors.insert(CARD_TOTALS_KEY, encode_card_totals(count, bytes).as_slice())?;
    }
    write.commit()?;
    Ok(())
}

pub(crate) fn audit_hub_cards(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::HUB_CARDS)?;
    let (supported, unknown) = stored::supported_accounts(&table).map_err(|error| match error {
        HubCardStoreError::Store(error) => error,
        _ => StoreError::Corrupt("HubCard scope inspection failed"),
    })?;
    let audit = audit_table(&table, &supported)
        .and_then(
            |audit| match audit.unreadable.is_empty() && audit.malformed.is_empty() {
                true => Ok(audit),
                false => Err(HubCardStoreError::Corrupt("a HubCard row does not decode")),
            },
        )
        .map_err(|error| match error {
            HubCardStoreError::Store(error) => error,
            _ => StoreError::Corrupt("HubCard startup audit failed"),
        })?;
    let descriptors = read.open_table(schema::HUB_CARD_CURRENT)?;
    if descriptors.len()?
        > u64::try_from(MAX_HUB_CARDS_TOTAL + CURRENT_DESCRIPTOR_SPECIAL_ROWS).unwrap_or(u64::MAX)
    {
        return Err(StoreError::Corrupt(
            "current HubCard descriptor quota exceeded",
        ));
    }
    let mut descriptor_accounts = BTreeSet::new();
    let mut global_revision = None;
    let mut maximum_descriptor_revision = 0_u64;
    for entry in descriptors.iter()? {
        let (key, value) = entry?;
        if key.value() == CARD_TOTALS_KEY {
            if decode_card_totals(value.value()).ok() != Some((audit.cards, audit.bytes)) {
                return Err(StoreError::Corrupt(
                    "HubCard totals row disagrees with its rows",
                ));
            }
            continue;
        }
        if key.value() == CURRENT_DESCRIPTOR_REVISION_KEY {
            global_revision = Some(
                decode_current_revision(value.value())
                    .map_err(|_| StoreError::Corrupt("current revision is invalid"))?,
            );
            continue;
        }
        if key.value().len() != AccountId::BYTE_LEN {
            return Err(StoreError::Corrupt(
                "current HubCard descriptor key is invalid",
            ));
        }
        let account_id = AccountId::from_bytes(
            key.value()
                .try_into()
                .map_err(|_| StoreError::Corrupt("current descriptor key is invalid"))?,
        );
        if !descriptor_accounts.insert(account_id) {
            return Err(StoreError::Corrupt("duplicate current HubCard descriptor"));
        }
        if value.value().len() > MAX_CURRENT_DESCRIPTOR_BYTES {
            return Err(StoreError::Corrupt(
                "current HubCard descriptor exceeds byte quota",
            ));
        }
        let (revision, stored_payload) = decode_current_descriptor(value.value())
            .map_err(|_| StoreError::Corrupt("current HubCard descriptor is invalid"))?;
        maximum_descriptor_revision = maximum_descriptor_revision.max(revision);
        if unknown.contains(&account_id) {
            continue;
        }
        let cards = audit.accounts.get(&account_id).ok_or(StoreError::Corrupt(
            "current HubCard descriptor is dangling",
        ))?;
        let expected_payload = current_descriptor_payload(account_id, cards)
            .map_err(|_| StoreError::Corrupt("current HubCard descriptor rebuild failed"))?;
        if stored_payload != expected_payload {
            return Err(StoreError::Corrupt(
                "current HubCard descriptor mismatches selected authority",
            ));
        }
    }
    if audit
        .accounts
        .keys()
        .any(|account| !descriptor_accounts.contains(account))
    {
        return Err(StoreError::Corrupt("current HubCard descriptor is missing"));
    }
    if (!descriptor_accounts.is_empty() || global_revision.is_some())
        && global_revision.is_none_or(|revision| revision < maximum_descriptor_revision)
    {
        return Err(StoreError::Corrupt(
            "current HubCard descriptor revision is inconsistent",
        ));
    }
    let mut detached_authorities =
        BTreeMap::<(AccountId, AccountId, ManifestId), CardAuthority>::new();
    for cards in audit.accounts.values() {
        for stored in cards {
            let Some(local_account) = stored.authority.local_account else {
                continue;
            };
            let peer_account = stored.card.unsigned.account_id;
            let key = (
                local_account,
                peer_account,
                stored.authority.manifest.manifest_id,
            );
            let expected = if let Some(expected) = detached_authorities.get(&key) {
                expected
            } else {
                let snapshot = crate::peer_governance::pair_snapshot_in_read(
                    &read,
                    local_account,
                    peer_account,
                )
                .map_err(|_| StoreError::Corrupt("HubCard detached authority audit failed"))?
                .ok_or(StoreError::Corrupt(
                    "HubCard detached authority has no peer governance",
                ))?;
                let expected = detached_authority(
                    local_account,
                    &stored.authority.manifest,
                    &snapshot.operations,
                )
                .map_err(|_| StoreError::Corrupt("HubCard detached authority audit failed"))?;
                detached_authorities.entry(key).or_insert(expected)
            };
            if expected != &stored.authority {
                return Err(StoreError::Corrupt(
                    "HubCard detached authority mismatches peer governance",
                ));
            }
        }
    }
    Ok(())
}

fn map_contact_governance_prepare_error(
    error: crate::PeerGovernanceDeltaPrepareError,
) -> HubCardStoreError {
    use crate::{PeerGovernanceDeltaPrepareError, PeerGovernanceStoreError};
    let error = match error {
        PeerGovernanceDeltaPrepareError::Store(error) => return error.into(),
        PeerGovernanceDeltaPrepareError::Corrupt => PeerGovernanceStoreError::Corrupt,
        PeerGovernanceDeltaPrepareError::QuotaExceeded => PeerGovernanceStoreError::QuotaExceeded,
        PeerGovernanceDeltaPrepareError::RevisionExhausted => {
            PeerGovernanceStoreError::RevisionExhausted
        }
        PeerGovernanceDeltaPrepareError::CurrentRefreshRequired => {
            PeerGovernanceStoreError::RefreshInProgress
        }
        _ => return HubCardStoreError::AuthorityMismatch,
    };
    error.into()
}

fn map_contact_governance_apply_error(
    error: crate::PeerGovernanceDeltaApplyError,
) -> HubCardStoreError {
    use crate::{PeerGovernanceDeltaApplyError, PeerGovernanceStoreError};
    let error = match error {
        PeerGovernanceDeltaApplyError::Store(error) => return error.into(),
        PeerGovernanceDeltaApplyError::Manifest(error) => return error.into(),
        PeerGovernanceDeltaApplyError::Corrupt => PeerGovernanceStoreError::Corrupt,
        PeerGovernanceDeltaApplyError::QuotaExceeded => PeerGovernanceStoreError::QuotaExceeded,
        PeerGovernanceDeltaApplyError::CasChanged
        | PeerGovernanceDeltaApplyError::EvidenceChanged => {
            return HubCardStoreError::PreparedStateChanged;
        }
        _ => return HubCardStoreError::AuthorityMismatch,
    };
    error.into()
}

fn map_contact_refresh_cleanup_error(
    error: crate::PeerGovernanceRefreshStoreError,
) -> HubCardStoreError {
    use crate::{PeerGovernanceRefreshStoreError, PeerGovernanceStoreError};
    match error {
        PeerGovernanceRefreshStoreError::Store(error) => error.into(),
        PeerGovernanceRefreshStoreError::PeerGovernance(error) => error.into(),
        PeerGovernanceRefreshStoreError::ManifestStore(error) => error.into(),
        PeerGovernanceRefreshStoreError::ConflictingEvidence => {
            HubCardStoreError::PreparedStateChanged
        }
        PeerGovernanceRefreshStoreError::InvalidEvidence => HubCardStoreError::AuthorityMismatch,
        PeerGovernanceRefreshStoreError::QuotaExceeded => {
            PeerGovernanceStoreError::QuotaExceeded.into()
        }
        _ => PeerGovernanceStoreError::Corrupt.into(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HubCardStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    PeerGovernance(#[from] crate::PeerGovernanceStoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error("HubCard canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error("HubCard authority tokens do not describe the same card manifest")]
    AuthorityMismatch,
    #[error("HubCard detached authority conflicts with the stored card authority")]
    DetachedAuthorityConflicted,
    #[error("HubCard state changed before prepared commit")]
    PreparedStateChanged,
    #[error("HubCard is structurally invalid")]
    InvalidCard,
    #[error("HubCard manifest is an ancestor of the installed governance lineage")]
    ManifestLineageRollback,
    #[error("HubCard governance lineages are incomparable")]
    ManifestLineageConflicted,
    #[error("HubCard rotation epoch rollback: installed {installed}, proposed {proposed}")]
    RotationEpochRollback { installed: u32, proposed: u32 },
    #[error("route generation rollback: installed {installed}, proposed {proposed}")]
    RouteGenerationRollback { installed: u64, proposed: u64 },
    #[error("route generation {generation} has conflicting signed envelopes")]
    RouteGenerationConflicted { generation: u64 },
    #[error("active HubCard routes reuse an Iroh EndpointId across device identities")]
    EndpointIdConflicted,
    #[error("manifest and rotation high-water marks have no joint HubCard")]
    DivergentHighWater,
    #[error("account exceeds the HubCard record quota")]
    AccountCardQuotaExceeded,
    #[error("HubCard table exceeds the global record quota")]
    GlobalCardQuotaExceeded,
    #[error("account exceeds the HubCard byte quota")]
    AccountByteQuotaExceeded,
    #[error("HubCard table exceeds the global byte quota")]
    GlobalByteQuotaExceeded,
    #[error("current HubCard descriptor exceeds byte quota")]
    CurrentDescriptorByteQuotaExceeded,
    #[error("local live-card table exceeds the record quota")]
    LocalRouteQuotaExceeded,
    #[error("local live-card table exceeds the byte quota")]
    LocalRouteByteQuotaExceeded,
    #[error(transparent)]
    Manifest(#[from] crate::ManifestStoreError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error(transparent)]
    DeviceRoute(#[from] crate::DeviceRouteStoreError),
    #[error("injected local transport-route write fault")]
    InjectedWriteFault,
    #[error("HubCard storage is corrupt: {0}")]
    Corrupt(&'static str),
}

store_error_from_redb!(HubCardStoreError);

impl HubCardStoreError {
    /// Whether another writer's commit invalidated a prepared install after
    /// it was prepared: preparing it again from the current rows may succeed.
    #[must_use]
    pub const fn is_concurrent_change(&self) -> bool {
        match self {
            Self::PreparedStateChanged => true,
            Self::DeviceRoute(error) => error.is_concurrent_change(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        governance::GovernanceRefs,
        hub_card::HubCardUnsigned,
        ids::IrohEndpointId,
        manifest::{
            DeviceManifestCheckpointUnsigned, DeviceRouteDirectAddresses, DeviceRouteHintMode,
            DeviceRouteUnsigned, GovernanceProofOperations, ManifestProofBytes, RelayUrls,
        },
        wire::WireVersion,
    };
    use hub_crypto::verify_hub_card;
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };
    use hub_viewbase::{ManifestCatalog, ValidatedGovernanceClosure, validate_complete_governance};

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    struct LocalInstallFixture {
        account_id: AccountId,
        root: RootSigningKey,
        device_a: DeviceKeyBundle,
        device_b: DeviceKeyBundle,
        governance: Vec<GovernanceEnvelope>,
        manifest: ValidatedManifest,
    }

    impl LocalInstallFixture {
        fn new() -> Self {
            Self::with_root(80)
        }

        /// A fixture whose account comes from `root_seed`: tests that hook an
        /// account's installs keep their own account.
        fn with_root(root_seed: u8) -> Self {
            let root = AccountMnemonic::generate(&mut PatternEntropy(root_seed))
                .expect("mnemonic")
                .derive_root_signing_key()
                .expect("root");
            let device_a = DeviceKeyBundle::generate(1, &mut PatternEntropy(81)).expect("device a");
            let device_b = DeviceKeyBundle::generate(1, &mut PatternEntropy(82)).expect("device b");
            let authorize_a = root
                .authorize_device(
                    &device_a,
                    IrohEndpointId::from_bytes([83; 32]),
                    GovernanceRefs::new(Vec::new()).expect("parents"),
                    0,
                )
                .expect("authorize a");
            let authorize_b = root
                .authorize_device(
                    &device_b,
                    IrohEndpointId::from_bytes([84; 32]),
                    GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id])
                        .expect("parents"),
                    1,
                )
                .expect("authorize b");
            let governance = vec![authorize_a, authorize_b];
            let complete =
                validate_complete_governance(root.account_id(), &governance).expect("governance");
            let manifest_value = complete
                .authority_snapshot()
                .expect("authority")
                .manifest()
                .clone();
            let mut catalog = ManifestCatalog::new();
            catalog
                .validate_and_insert(&manifest_value, &governance)
                .expect("manifest");
            let manifest = catalog
                .validated_manifest(manifest_value.manifest_id)
                .expect("validated manifest");
            Self {
                account_id: root.account_id(),
                root,
                device_a,
                device_b,
                governance,
                manifest,
            }
        }

        fn binding(
            account_id: &AccountId,
            device: &DeviceKeyBundle,
            route_generation: u64,
        ) -> DeviceRouteEnvelope {
            device
                .sign_device_route(DeviceRouteUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: *account_id,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    route_generation,
                    issued_at_ms: 1,
                    expires_at_ms: 600_001,
                    hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
                    direct_addresses: DeviceRouteDirectAddresses::new(Vec::new())
                        .expect("addresses"),
                    relay_urls: RelayUrls::new(Vec::new()).expect("relays"),
                })
                .expect("binding")
        }

        fn card(
            &self,
            binding: DeviceRouteEnvelope,
            rotation_epoch: u32,
        ) -> CryptographicallyVerifiedHubCard {
            let card = self
                .device_a
                .sign_hub_card(HubCardUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: self.account_id,
                    rotation_epoch,
                    signer_device_id: self.device_a.device_id(),
                    signer_device_generation: self.device_a.generation(),
                    signer_public_key: self.device_a.signing_key().public_key(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([83; 32]),
                    route: Some(binding),
                    manifest_id: self.manifest.manifest_id(),
                    manifest_generation: self.manifest.manifest().id_body.generation,
                    inline_manifest_proof: None,
                })
                .expect("card");
            verify_hub_card(
                &card,
                &hub_crypto::TestValidatedManifest(self.manifest.manifest()),
            )
            .expect("verified card")
        }

        fn revoke_device_a(&self) -> GovernanceEnvelope {
            self.root
                .revoke_device(
                    self.device_a.device_id(),
                    self.device_a.generation(),
                    0,
                    None,
                    GovernanceRefs::new(vec![
                        self.governance
                            .last()
                            .expect("governance head")
                            .unsigned
                            .governance_op_id,
                    ])
                    .expect("revoke parent"),
                    2,
                )
                .expect("revoke device a")
        }

        fn install(&self, store: &Store) -> CryptographicallyVerifiedHubCard {
            store
                .governance()
                .merge_closure(
                    &self.governance,
                    self.manifest.manifest().id_body.governance_heads.as_slice(),
                )
                .expect("governance install");
            store
                .manifests()
                .put_trusted(&self.manifest)
                .expect("manifest install");
            let old = self.card(Self::binding(&self.account_id, &self.device_a, 1), 1);
            store
                .hub_cards()
                .put_current_local_route_with_route(&self.manifest, &old, 1)
                .expect("old route");
            old
        }

        fn selected(&self, store: &Store) -> DeviceRouteEnvelope {
            store
                .device_routes()
                .state(crate::DeviceRouteSelector {
                    account_id: self.account_id,
                    device_id: self.device_a.device_id(),
                    device_generation: self.device_a.generation(),
                })
                .expect("binding read")
                .expect("selected binding")
                .selected_envelope()
                .cloned()
                .expect("selected envelope")
        }

        fn raw_route(&self, store: &Store) -> Vec<u8> {
            let read = store.database().begin_read().expect("route read");
            let routes = read.open_table(schema::LOCAL_HUB_CARDS).expect("routes");
            let route = routes
                .get(self.account_id.as_bytes().as_slice())
                .expect("route row")
                .expect("installed route");
            route.value().to_vec()
        }
    }

    fn prepared_batch_card(marker: u8) -> (AccountId, StoredCard) {
        let root = AccountMnemonic::generate(&mut PatternEntropy(marker))
            .expect("mnemonic")
            .derive_root_signing_key()
            .expect("root");
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker.wrapping_add(10)))
            .expect("device");
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker; 32]),
                GovernanceRefs::new(Vec::new()).expect("parents"),
                0,
            )
            .expect("authorization");
        let manifest =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .expect("governance")
                .authority_snapshot()
                .expect("authority")
                .manifest()
                .clone();
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(vec![authorization])
                .expect("governance proof"),
            checkpoint: None,
        };
        let card = device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).expect("proof bytes"))
                        .expect("bounded proof"),
                ),
            })
            .expect("card");
        let canonical = encode_canonical_body(&card).expect("card bytes");
        let authority = card_authority(&card).expect("card authority");
        let stored = StoredCard {
            key: card_key(&card, &canonical),
            encoded: encode_value(&canonical).expect("stored card"),
            card,
            authority,
        };
        (root.account_id(), stored)
    }

    #[test]
    fn cached_detached_root_closure_is_exact_after_reopen_and_not_current_after_revocation() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = LocalInstallFixture::new();
        let local = AccountId::from_bytes([205; 32]);
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account_id, fixture.governance.clone())
                .unwrap();
        let card = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 1),
            1,
        );
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .hub_cards()
            .put_bootstrap_contact_validated(local, &closure, &card)
            .unwrap();
        let swapped = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2),
            1,
        );
        assert_ne!(
            encode_canonical_body(card.card()).unwrap(),
            encode_canonical_body(swapped.card()).unwrap()
        );
        assert!(
            store
                .hub_cards()
                .cached_detached_governance_closure(swapped.card())
                .unwrap()
                .is_none()
        );
        drop(store);
        let reopened = Store::open(Some(temp.path())).unwrap();
        let cached = reopened
            .hub_cards()
            .cached_detached_governance_closure(card.card())
            .unwrap()
            .unwrap();
        assert_eq!(cached.operations(), closure.operations());
        assert_eq!(cached.manifest(), closure.manifest());
        let mut revoked = fixture.governance.clone();
        revoked.push(fixture.revoke_device_a());
        reopened
            .peer_governance()
            .merge_verified_closure(local, fixture.account_id, &revoked)
            .unwrap();
        assert!(
            reopened
                .hub_cards()
                .cached_detached_governance_closure(card.card())
                .unwrap()
                .is_none()
        );
        drop(reopened);
        let reopened = Store::open(Some(temp.path())).unwrap();
        assert!(
            reopened
                .hub_cards()
                .cached_detached_governance_closure(card.card())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn prepared_mutation_digest_rejects_tampering() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let read = store.database().begin_read().expect("read");
        let mut prepared = prepare_hub_card_rows(
            &read,
            &TableAudit::default(),
            AccountId::from_bytes([201; 32]),
            Vec::new(),
            HubCardPutOutcome::AlreadyPresent,
        )
        .expect("prepare");
        drop(read);
        prepared.outcome = HubCardPutOutcome::Updated;

        let write = store.database().begin_write().expect("write");
        assert!(matches!(
            check_prepared_hub_card_in_write(&write, &prepared),
            Err(HubCardStoreError::Corrupt(
                "prepared HubCard mutation digest is invalid"
            ))
        ));
    }

    #[test]
    fn prepared_bootstrap_contact_digest_rejects_binding_tampering() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let local_account = AccountId::from_bytes([206; 32]);
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account_id, fixture.governance.clone())
                .expect("sealed closure");
        let card = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 1),
            1,
        );
        let store = Store::open(Some(temp.path())).expect("store");
        let mut prepared = store
            .hub_cards()
            .prepare_bootstrap_contact_card_validated(local_account, &closure, &card)
            .expect("prepared contact");
        prepared.signer_device_generation = prepared.signer_device_generation.saturating_add(1);

        assert!(matches!(
            validate_prepared_bootstrap_contact_card_binding(&prepared, card.card(), &closure,),
            Err(PreparedHubCardContactBindingError::Store(
                HubCardStoreError::Corrupt("prepared HubCard contact digest is invalid")
            ))
        ));
    }

    #[test]
    fn same_account_swapped_contact_token_rejects_without_effect_after_reopen() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let local_account = AccountId::from_bytes([207; 32]);
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account_id, fixture.governance.clone())
                .expect("sealed closure");
        let original = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 1),
            1,
        );
        let swapped = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2),
            1,
        );
        assert_ne!(
            encode_canonical_body(original.card()).unwrap(),
            encode_canonical_body(swapped.card()).unwrap()
        );
        let store = Store::open(Some(temp.path())).expect("store");
        let prepared = store
            .hub_cards()
            .prepare_bootstrap_contact_card_validated(local_account, &closure, &original)
            .expect("prepared original contact");

        assert!(matches!(
            validate_prepared_bootstrap_contact_card_binding(&prepared, swapped.card(), &closure),
            Err(PreparedHubCardContactBindingError::BindingMismatch)
        ));
        assert!(
            store
                .hub_cards()
                .current(fixture.account_id)
                .expect("current before reopen")
                .is_none()
        );
        drop(store);

        let reopened = Store::open(Some(temp.path())).expect("reopen");
        assert!(
            reopened
                .hub_cards()
                .current(fixture.account_id)
                .expect("current after reopen")
                .is_none()
        );
    }

    #[test]
    fn validated_bootstrap_contact_put_is_idempotent_and_restart_safe() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let local_account = AccountId::from_bytes([205; 32]);
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account_id, fixture.governance.clone())
                .expect("sealed closure");
        let card = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 1),
            1,
        );
        let store = Store::open(Some(temp.path())).expect("store");

        store
            .hub_cards()
            .prepare_bootstrap_contact_card_validated(local_account, &closure, &card)
            .expect("prepared validated contact");
        assert!(
            store
                .hub_cards()
                .current(fixture.account_id)
                .expect("current before put")
                .is_none()
        );

        assert_eq!(
            store
                .hub_cards()
                .put_bootstrap_contact_validated(local_account, &closure, &card)
                .expect("validated bootstrap put"),
            HubCardPutOutcome::Inserted,
        );
        let installed = store
            .hub_cards()
            .current(fixture.account_id)
            .expect("current")
            .expect("installed card");
        assert_eq!(installed.cards().first(), Some(card.card()));
        assert_eq!(card.resolved_manifest(), closure.manifest());
        assert!(
            store
                .peer_governance()
                .snapshot(local_account, fixture.account_id)
                .expect("peer authority")
                .is_some()
        );

        assert_eq!(
            store
                .hub_cards()
                .put_bootstrap_contact_validated(local_account, &closure, &card)
                .expect("repeat validated bootstrap put"),
            HubCardPutOutcome::AlreadyPresent,
        );
        drop(store);

        let reopened = Store::open(Some(temp.path())).expect("reopened store");
        assert_eq!(
            reopened
                .hub_cards()
                .current(fixture.account_id)
                .expect("reopened current")
                .expect("reopened card")
                .cards()
                .first(),
            Some(card.card()),
        );
        assert!(
            reopened
                .peer_governance()
                .snapshot(local_account, fixture.account_id)
                .expect("reopened peer authority")
                .is_some()
        );
    }

    #[test]
    fn validated_bootstrap_contact_accepts_matching_inline_proof() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let local_account = AccountId::from_bytes([208; 32]);
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account_id, fixture.governance.clone())
                .expect("sealed closure");
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(closure.manifest().clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(closure.operations().to_vec())
                .expect("proof operations"),
            checkpoint: None,
        };
        let card = fixture
            .device_a
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: fixture.account_id,
                rotation_epoch: 1,
                signer_device_id: fixture.device_a.device_id(),
                signer_device_generation: fixture.device_a.generation(),
                signer_public_key: fixture.device_a.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([83; 32]),
                route: Some(LocalInstallFixture::binding(
                    &fixture.account_id,
                    &fixture.device_a,
                    1,
                )),
                manifest_id: closure.manifest().manifest_id,
                manifest_generation: closure.manifest().id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).expect("proof bytes"))
                        .expect("bounded proof"),
                ),
            })
            .expect("inline card");
        let card = verify_hub_card(
            &card,
            &hub_crypto::TestValidatedManifest(closure.manifest()),
        )
        .expect("verified inline card");
        let store = Store::open(Some(temp.path())).expect("store");

        assert_eq!(
            store
                .hub_cards()
                .put_bootstrap_contact_validated(local_account, &closure, &card)
                .expect("inline validated put"),
            HubCardPutOutcome::Inserted,
        );
        assert_eq!(
            store
                .hub_cards()
                .put_bootstrap_contact_validated(local_account, &closure, &card)
                .expect("inline validated idempotent put"),
            HubCardPutOutcome::AlreadyPresent,
        );
        assert_eq!(
            store
                .hub_cards()
                .current(fixture.account_id)
                .expect("current")
                .expect("inline card")
                .cards()
                .first(),
            Some(card.card()),
        );
        drop(store);

        let reopened = Store::open(Some(temp.path())).expect("reopen store");
        assert_eq!(
            reopened
                .hub_cards()
                .current(fixture.account_id)
                .expect("reopened current")
                .expect("reopened inline card")
                .cards()
                .first(),
            Some(card.card()),
        );
    }

    #[test]
    fn validated_bootstrap_contact_rejects_inline_checkpoint_not_in_closure() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let local_account = AccountId::from_bytes([209; 32]);
        let closure =
            ValidatedGovernanceClosure::validate(fixture.account_id, fixture.governance.clone())
                .expect("sealed closure");
        let checkpoint = fixture
            .root
            .sign_manifest_checkpoint(DeviceManifestCheckpointUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: fixture.account_id,
                manifest_id: closure.manifest().manifest_id,
                manifest_generation: closure.manifest().id_body.generation,
                governance_heads: closure.manifest().id_body.governance_heads.clone(),
            })
            .expect("checkpoint");
        let proof = ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(closure.manifest().clone()))
                .expect("canonical manifest fixture"),
            governance_operations: GovernanceProofOperations::new(closure.operations().to_vec())
                .expect("proof operations"),
            checkpoint: Some(checkpoint),
        };
        let card = fixture
            .device_a
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: fixture.account_id,
                rotation_epoch: 1,
                signer_device_id: fixture.device_a.device_id(),
                signer_device_generation: fixture.device_a.generation(),
                signer_public_key: fixture.device_a.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([83; 32]),
                route: Some(LocalInstallFixture::binding(
                    &fixture.account_id,
                    &fixture.device_a,
                    1,
                )),
                manifest_id: closure.manifest().manifest_id,
                manifest_generation: closure.manifest().id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).expect("proof bytes"))
                        .expect("bounded proof"),
                ),
            })
            .expect("inline checkpoint card");
        let card = verify_hub_card(
            &card,
            &hub_crypto::TestValidatedManifest(closure.manifest()),
        )
        .expect("verified card");
        let store = Store::open(Some(temp.path())).expect("store");

        assert!(matches!(
            store.hub_cards().prepare_bootstrap_contact_card_validated(
                local_account,
                &closure,
                &card
            ),
            Err(HubCardStoreError::AuthorityMismatch)
        ));
    }

    #[test]
    fn prepared_writer_uses_only_descriptor_and_row_point_guards() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let read = store.database().begin_read().expect("read");
        let prepared = prepare_hub_card_rows(
            &read,
            &TableAudit::default(),
            AccountId::from_bytes([204; 32]),
            Vec::new(),
            HubCardPutOutcome::AlreadyPresent,
        )
        .expect("prepare");
        drop(read);

        crate::peer_governance::reset_prepared_writer_activity();
        let activity_guard = crate::peer_governance::begin_prepared_writer_activity();
        let write = store.database().begin_write().expect("write");
        assert_eq!(
            apply_checked_hub_card_in_write(
                check_prepared_hub_card_in_write(&write, &prepared).expect("check"),
            )
            .expect("apply"),
            HubCardPutOutcome::AlreadyPresent,
        );
        drop(write);
        drop(activity_guard);
        let activity = crate::peer_governance::prepared_writer_activity();
        assert_eq!(activity.point_reads, 2);
        assert_eq!(activity.hub_card_scans, 0);
        assert_eq!(activity.hub_card_decodes, 0);
        assert_eq!(activity.hub_card_trust_reductions, 0);
    }

    #[test]
    fn prepared_batch_rejects_noncanonical_guards_before_writes() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let read = store.database().begin_read().expect("read");
        let mut prepared = prepare_hub_card_batch_rows(&read, &TableAudit::default(), Vec::new())
            .expect("prepare");
        drop(read);
        prepared.rows.push(HubCardRawGuard {
            key: vec![2],
            expected: None,
            proposed: None,
        });
        prepared.rows.push(HubCardRawGuard {
            key: vec![1],
            expected: None,
            proposed: None,
        });

        let write = store.database().begin_write().expect("write");
        assert!(matches!(
            check_prepared_hub_card_batch_in_write(&write, &prepared),
            Err(HubCardStoreError::Corrupt(
                "prepared HubCard guards are not strictly sorted"
            ))
        ));
    }

    #[test]
    fn prepared_batch_writer_uses_only_point_guards() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let read = store.database().begin_read().expect("read");
        let prepared = prepare_hub_card_batch_rows(&read, &TableAudit::default(), Vec::new())
            .expect("prepare");
        drop(read);

        crate::peer_governance::reset_prepared_writer_activity();
        let activity_guard = crate::peer_governance::begin_prepared_writer_activity();
        let write = store.database().begin_write().expect("write");
        assert!(
            apply_checked_hub_card_batch_in_write(
                check_prepared_hub_card_batch_in_write(&write, &prepared).expect("check"),
            )
            .expect("apply")
            .is_empty()
        );
        drop(write);
        drop(activity_guard);
        let activity = crate::peer_governance::prepared_writer_activity();
        assert_eq!(activity.point_reads, 1);
        assert_eq!(activity.hub_card_scans, 0);
        assert_eq!(activity.hub_card_decodes, 0);
        assert_eq!(activity.hub_card_trust_reductions, 0);
    }

    #[test]
    fn two_card_batch_enforces_aggregate_quota() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let (first_account, first) = prepared_batch_card(21);
        let (second_account, second) = prepared_batch_card(51);
        assert_ne!(first_account, second_account);
        let audit = TableAudit {
            cards: 0,
            bytes: MAX_HUB_CARD_BYTES_TOTAL - first.encoded.len(),
            ..TableAudit::default()
        };
        let read = store.database().begin_read().expect("read");
        assert!(matches!(
            prepare_hub_card_batch_rows(
                &read,
                &audit,
                vec![
                    (first_account, vec![first], HubCardPutOutcome::Inserted),
                    (second_account, vec![second], HubCardPutOutcome::Inserted),
                ],
            ),
            Err(HubCardStoreError::GlobalByteQuotaExceeded)
        ));
    }

    #[test]
    fn two_card_batch_cas_rejects_one_raced_row() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let (first_account, first) = prepared_batch_card(22);
        let (second_account, second) = prepared_batch_card(52);
        let raced_key = second.key.clone();
        let read = store.database().begin_read().expect("read");
        let prepared = prepare_hub_card_batch_rows(
            &read,
            &TableAudit::default(),
            vec![
                (first_account, vec![first], HubCardPutOutcome::Inserted),
                (second_account, vec![second], HubCardPutOutcome::Inserted),
            ],
        )
        .expect("prepare");
        drop(read);

        let write = store.database().begin_write().expect("race write");
        write
            .open_table(schema::HUB_CARDS)
            .expect("cards")
            .insert(raced_key.as_slice(), b"raced".as_slice())
            .expect("race row");
        write.commit().expect("commit race");

        let write = store.database().begin_write().expect("write");
        assert!(matches!(
            check_prepared_hub_card_batch_in_write(&write, &prepared),
            Err(HubCardStoreError::PreparedStateChanged)
        ));
    }

    /// Decision 2026-11-22: a card write reads the stored totals row, never the whole table, and
    /// keeps it equal to the rows in the same write.
    #[test]
    fn card_writes_keep_the_totals_row_and_read_it_instead_of_the_table() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let (first_account, first) = prepared_batch_card(23);
        let (second_account, second) = prepared_batch_card(53);
        let first_bytes = first.encoded.len();
        let second_bytes = second.encoded.len();
        for (account, card) in [(first_account, first), (second_account, second)] {
            let read = store.database().begin_read().expect("read");
            let audit = audit_accounts(&read, &[account]).expect("audit");
            let prepared = prepare_hub_card_batch_rows(
                &read,
                &audit,
                vec![(account, vec![card], HubCardPutOutcome::Inserted)],
            )
            .expect("prepare");
            drop(read);
            let write = store.database().begin_write().expect("write");
            let checked = check_prepared_hub_card_batch_in_write(&write, &prepared).expect("check");
            apply_checked_hub_card_batch_in_write(checked).expect("apply");
            write.commit().expect("commit");
        }
        let read = store.database().begin_read().expect("read");
        let stored = read_card_totals(&read.open_table(schema::HUB_CARD_CURRENT).expect("current"))
            .expect("totals");
        assert_eq!(stored, Some((2, first_bytes + second_bytes)));
        assert_eq!(
            Some(
                scan_card_totals(&read.open_table(schema::HUB_CARDS).expect("cards"))
                    .expect("scan")
            ),
            stored
        );
        audit_hub_cards(&store.database()).expect("the startup audit agrees");
        drop(read);

        // A totals row at the quota refuses the next card although the table holds two: the
        // writer read the row, not the table.
        let write = store.database().begin_write().expect("write");
        write
            .open_table(schema::HUB_CARD_CURRENT)
            .expect("current")
            .insert(
                CARD_TOTALS_KEY,
                encode_card_totals(MAX_HUB_CARDS_TOTAL, first_bytes).as_slice(),
            )
            .expect("totals");
        write.commit().expect("commit");
        let (third_account, third) = prepared_batch_card(83);
        let read = store.database().begin_read().expect("read");
        let audit = audit_accounts(&read, &[third_account]).expect("audit");
        assert!(matches!(
            prepare_hub_card_batch_rows(
                &read,
                &audit,
                vec![(third_account, vec![third], HubCardPutOutcome::Inserted)],
            ),
            Err(HubCardStoreError::GlobalCardQuotaExceeded)
        ));
        drop(read);
        // The startup audit sees the drift, and its repair counts the rows again.
        assert!(audit_hub_cards(&store.database()).is_err());
        repair_hub_cards(&store).expect("repair");
        audit_hub_cards(&store.database()).expect("repaired");
    }

    /// Decision 2026-11-22: strangers' and Space members' cards stop at the friends' reserve; a
    /// relationship peer's card may still grow the table to its total.
    #[test]
    fn a_non_friend_card_never_takes_the_friends_reserve() {
        assert!(below_friend_reserve(0));
        assert!(below_friend_reserve(
            MAX_HUB_CARDS_TOTAL - FRIEND_CARD_RESERVE
        ));
        assert!(!below_friend_reserve(
            MAX_HUB_CARDS_TOTAL - FRIEND_CARD_RESERVE + 1
        ));
    }

    #[test]
    fn descriptor_decoder_rejects_oversized_value_before_digest() {
        let oversized = vec![0_u8; MAX_CURRENT_DESCRIPTOR_BYTES + 1];
        assert!(matches!(
            decode_current_descriptor(&oversized),
            Err(HubCardStoreError::CurrentDescriptorByteQuotaExceeded)
        ));
    }

    #[test]
    fn reopen_rejects_dangling_current_descriptor() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let path = store.database_path();
        drop(store);

        let account_id = AccountId::from_bytes([203; 32]);
        let descriptor = encode_current_descriptor(
            1,
            &current_descriptor_payload(account_id, &[]).expect("payload"),
        )
        .expect("descriptor");
        let revision = encode_current_revision(1).expect("revision");
        let database = crate::open_database_file(path, false).expect("database");
        let write = database.begin_write().expect("write");
        {
            let mut descriptors = write
                .open_table(schema::HUB_CARD_CURRENT)
                .expect("descriptors");
            descriptors
                .insert(account_id.as_bytes().as_slice(), descriptor.as_slice())
                .expect("descriptor insert");
            descriptors
                .insert(CURRENT_DESCRIPTOR_REVISION_KEY, revision.as_slice())
                .expect("revision insert");
        }
        write.commit().expect("commit");
        drop(database);

        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded)
        );
    }

    #[test]
    fn reopen_rejects_oversized_current_descriptor_before_decode() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let path = store.database_path();
        drop(store);

        let account_id = AccountId::from_bytes([205; 32]);
        let oversized = vec![0_u8; MAX_CURRENT_DESCRIPTOR_BYTES + 1];
        let database = crate::open_database_file(path, false).expect("database");
        let write = database.begin_write().expect("write");
        {
            let mut descriptors = write
                .open_table(schema::HUB_CARD_CURRENT)
                .expect("descriptors");
            descriptors
                .insert(account_id.as_bytes().as_slice(), oversized.as_slice())
                .expect("descriptor insert");
        }
        write.commit().expect("commit");
        drop(database);

        assert!(
            Store::open(Some(temp.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded)
        );
    }

    #[test]
    fn atomic_local_transport_route_rotation_commits_matching_selection() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let rotated_binding =
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2);
        let rotated = fixture.card(rotated_binding.clone(), 2);

        let report = store
            .hub_cards()
            .put_current_local_route_with_route(&fixture.manifest, &rotated, 2)
            .expect("atomic rotation");
        assert_eq!(
            report.device_route,
            Some(crate::DeviceRouteInstallOutcome::Updated)
        );
        assert_eq!(
            report.route,
            LocalRouteInstallOutcome::Installed(HubCardPutOutcome::Updated)
        );
        assert_eq!(fixture.selected(&store), rotated_binding);
        assert_eq!(
            store
                .hub_cards()
                .local_route_card(fixture.account_id)
                .expect("route")
                .expect("current route"),
            rotated.card().clone()
        );
    }

    #[test]
    fn atomic_live_route_advance_at_same_discovery_epoch_keeps_current_card() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let proposed_binding =
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2);
        let updated = fixture.card(proposed_binding.clone(), 1);

        let report = store
            .hub_cards()
            .put_current_local_route_with_route(&fixture.manifest, &updated, 2)
            .expect("verified live-route advance");
        assert_eq!(
            report.device_route,
            Some(crate::DeviceRouteInstallOutcome::Updated)
        );
        assert_eq!(
            report.route,
            LocalRouteInstallOutcome::Installed(HubCardPutOutcome::Updated)
        );
        assert_eq!(fixture.selected(&store), proposed_binding);
        assert_eq!(
            store
                .hub_cards()
                .local_route_card(fixture.account_id)
                .expect("route")
                .expect("current card"),
            *updated.card()
        );
    }

    #[test]
    fn atomic_local_transport_route_governance_race_has_no_effects() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let old_binding = fixture.selected(&store);
        let old_route = fixture.raw_route(&store);
        let conflicted = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2),
            1,
        );
        let prepared =
            prepare_local_transport_route_install(&store, &fixture.manifest, &conflicted, 2)
                .expect("prepare conflict");
        let revoke = fixture.revoke_device_a();
        let mut revoked_governance = fixture.governance.clone();
        revoked_governance.push(revoke.clone());
        store
            .governance()
            .merge_closure(
                &revoked_governance,
                std::slice::from_ref(&revoke.unsigned.governance_op_id),
            )
            .expect("revoke race");

        // The device-route admission rechecks current authority first and names the race.
        assert!(matches!(
            apply_local_transport_route_install(&store, &prepared, false),
            Err(HubCardStoreError::DeviceRoute(
                crate::DeviceRouteStoreError::GovernanceChanged
            ))
        ));
        assert_eq!(fixture.selected(&store), old_binding);
        assert_eq!(fixture.raw_route(&store), old_route);
    }

    /// Swarm spam run 3: another writer's route commit between the install's
    /// prepare and apply -- here a sibling's route, as the mailbox brings
    /// peers' and siblings' routes in while the network starts -- makes the
    /// install prepare again from the current rows instead of failing with
    /// `RouteChanged`; a change on every attempt still fails after the bound.
    #[test]
    fn local_transport_route_install_ignores_concurrent_sibling_route_commits() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::with_root(140);
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let authority = validate_complete_governance(fixture.account_id, &fixture.governance)
            .expect("governance")
            .authority_snapshot()
            .expect("authority");
        let sibling_routes = (1..=u64::try_from(LOCAL_ROUTE_INSTALL_ATTEMPTS).unwrap() + 1)
            .map(|generation| {
                LocalInstallFixture::binding(&fixture.account_id, &fixture.device_b, generation)
            })
            .collect::<Vec<_>>();
        let sibling_selector = crate::DeviceRouteSelector {
            account_id: fixture.account_id,
            device_id: fixture.device_b.device_id(),
            device_generation: fixture.device_b.generation(),
        };

        let concurrent = {
            let authority = authority.clone();
            let mut routes = sibling_routes.clone().into_iter();
            move |store: &Store| {
                let route = routes.next().expect("one sibling route per apply");
                store
                    .device_routes()
                    .admit(&authority, &route, 2)
                    .expect("concurrent sibling route");
            }
        };
        local_route_install_hooks::set_before_apply(fixture.account_id, 1, Box::new(concurrent));
        let rotated_binding =
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2);
        let rotated = fixture.card(rotated_binding.clone(), 2);
        let report = store
            .hub_cards()
            .put_current_local_route_with_route(&fixture.manifest, &rotated, 2)
            .expect("a sibling's route commit leaves the install's own row alone");
        assert_eq!(local_route_install_hooks::remaining(fixture.account_id), 0);
        assert_eq!(
            report.route,
            LocalRouteInstallOutcome::Installed(HubCardPutOutcome::Updated)
        );
        assert_eq!(fixture.selected(&store), rotated_binding);
        assert_eq!(
            store
                .device_routes()
                .state(sibling_selector)
                .expect("sibling read")
                .expect("sibling route")
                .selected_envelope(),
            Some(&sibling_routes[0])
        );

        // Nor does a sibling route committed before every apply: the install's own row
        // never changed, so its first apply goes through.
        let mut later = sibling_routes.into_iter().skip(1);
        local_route_install_hooks::set_before_apply(
            fixture.account_id,
            LOCAL_ROUTE_INSTALL_ATTEMPTS,
            Box::new(move |store: &Store| {
                store
                    .device_routes()
                    .admit(&authority, &later.next().expect("route"), 3)
                    .expect("concurrent sibling route");
            }),
        );
        store
            .hub_cards()
            .put_current_local_route_with_route(&fixture.manifest, &rotated, 3)
            .expect("sibling commits never exhaust the attempts");
        assert_eq!(
            local_route_install_hooks::remaining(fixture.account_id),
            LOCAL_ROUTE_INSTALL_ATTEMPTS - 1
        );
        assert_eq!(fixture.selected(&store), rotated_binding);
    }

    #[test]
    fn atomic_local_transport_route_injected_abort_survives_reopen() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let old_card;
        let old_binding;
        {
            let store = Store::open(Some(temp.path())).expect("store");
            let old = fixture.install(&store);
            old_card = old.card().clone();
            old_binding = fixture.selected(&store);
            let proposed = fixture.card(
                LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 2),
                2,
            );
            let prepared =
                prepare_local_transport_route_install(&store, &fixture.manifest, &proposed, 2)
                    .expect("prepare");
            assert!(matches!(
                apply_local_transport_route_install(&store, &prepared, true),
                Err(HubCardStoreError::InjectedWriteFault)
            ));
        }

        let reopened = Store::open(Some(temp.path())).expect("reopen");
        assert_eq!(fixture.selected(&reopened), old_binding);
        assert_eq!(
            reopened
                .hub_cards()
                .local_route_card(fixture.account_id)
                .expect("route")
                .expect("old route"),
            old_card
        );
    }
}
