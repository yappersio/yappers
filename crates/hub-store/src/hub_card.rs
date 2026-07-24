//! Durable monotonic route evidence for imported HubCards.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId},
    limits::{
        ACTIVE_DEVICES, DEFAULT_MAILBOX_COPY_TTL_MS, DEVICE_MANIFEST_BODY_BYTES,
        HUB_CARD_NETWORK_BODY_BYTES,
    },
    manifest::{DeviceManifest, ManifestGovernanceProof, TransportBinding},
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
};
use hub_crypto::{CryptoError, CryptographicallyVerifiedHubCard, verify_hub_card};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

pub(crate) mod local_route;
mod state;

use state::{
    ProposedEvaluation, current_snapshot, evaluate_proposed, reachable_governance, stale_route_keys,
};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 4;
const DETACHED_AUTHORITY_TAG: u8 = 1;
const DETACHED_AUTHORITY_HEADER_BYTES: usize = 1 + AccountId::BYTE_LEN + 4 + 4;
const KEY_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4 + 32;
const CARD_KEY_DOMAIN: &str = "hub.hub-card-cache-key.v1";
const CURRENT_DESCRIPTOR_VERSION: u16 = 1;
const CURRENT_DESCRIPTOR_DOMAIN: &str = "hub.hub-card-current-descriptor.v1";
const CURRENT_DESCRIPTOR_HEADER_BYTES: usize = 2 + 8;
const CURRENT_DESCRIPTOR_REVISION_KEY: &[u8] = b"revision";
const CURRENT_DESCRIPTOR_REVISION_DOMAIN: &str = "hub.hub-card-current-revision.v1";
const CURRENT_DESCRIPTOR_REVISION_BYTES: usize = 2 + 8 + 32;
const PREPARED_MUTATION_DIGEST_DOMAIN: &str = "hub.prepared-hub-card-mutation.v1";
const PREPARED_BATCH_DIGEST_DOMAIN: &str = "hub.prepared-hub-card-batch.v1";
const MAX_PREPARED_WRITE_ATTEMPTS: usize = 4;

// A descriptor carries one selected route plus at most one binding per active
// device. It never carries whole historical rows or inline governance proofs.
const MAX_CURRENT_DESCRIPTOR_BYTES: usize = CURRENT_DESCRIPTOR_HEADER_BYTES
    + 32
    + 1
    + AccountId::BYTE_LEN
    + (ACTIVE_DEVICES + 1) * HUB_CARD_NETWORK_BODY_BYTES;
const MAX_STORED_HUB_CARD_BYTES: usize = VALUE_HEADER_BYTES
    + HUB_CARD_NETWORK_BODY_BYTES
    + DETACHED_AUTHORITY_HEADER_BYTES
    + DEVICE_MANIFEST_BODY_BYTES
    + MAX_PEER_GOVERNANCE_RECORDS * 32;

pub const MAX_HUB_CARDS_PER_ACCOUNT: usize = 128;
pub const MAX_HUB_CARDS_TOTAL: usize = 4_096;
pub const MAX_HUB_CARD_BYTES_PER_ACCOUNT: usize = 16 * 1024 * 1024;
pub const MAX_HUB_CARD_BYTES_TOTAL: usize = 64 * 1024 * 1024;
pub const MAILBOX_ROUTE_GRACE_MS: u64 = DEFAULT_MAILBOX_COPY_TTL_MS;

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
    pub transport: crate::TransportBindingInstallOutcome,
    pub route: LocalRouteInstallOutcome,
}

#[derive(Clone, Debug)]
enum PreparedLocalRouteInstall {
    Install(local_route::PreparedLocalRouteMutation),
    RemoveConflict(local_route::PreparedConflictedLocalRouteRemoval),
}

#[derive(Clone, Debug)]
struct PreparedLocalTransportRouteInstall {
    account_id: AccountId,
    transport: crate::transport_binding::PreparedSelectedBindingMutation,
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
    transport_bindings: Vec<TransportBinding>,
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
    pub fn transport_bindings(&self) -> &[TransportBinding] {
        &self.transport_bindings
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
            .field("transport_binding_count", &self.transport_bindings.len())
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct MailboxGraceRouteSnapshot {
    card: HubCard,
    expires_at_ms: u64,
}

impl MailboxGraceRouteSnapshot {
    #[must_use]
    pub fn card(&self) -> &HubCard {
        &self.card
    }

    #[must_use]
    pub const fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

#[derive(Clone, Debug)]
pub struct MailboxPollRoutesSnapshot {
    current: HubCard,
    grace: Option<MailboxGraceRouteSnapshot>,
}

impl MailboxPollRoutesSnapshot {
    #[must_use]
    pub fn current(&self) -> &HubCard {
        &self.current
    }

    #[must_use]
    pub const fn grace(&self) -> Option<&MailboxGraceRouteSnapshot> {
        self.grace.as_ref()
    }
}

pub struct HubCardRepository<'store> {
    store: &'store Store,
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
        now_ms: u64,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        if validated_manifest.manifest() != verified_card.resolved_manifest()
            || verified_card.card().unsigned.account_id
                != validated_manifest.manifest().id_body.account_id
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared_route = local_route::prepare_refresh_route_in_read(
            &read,
            validated_manifest,
            verified_card.card(),
            &[],
            now_ms,
        )?;
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let checked = local_route::check_prepared_refresh_route_in_write(&write, &prepared_route)?;
        let outcome = local_route::apply_checked_refresh_route_in_write(checked)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn put_current_local_route_with_transport(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        now_ms: u64,
    ) -> Result<LocalTransportRouteInstallReport, HubCardStoreError> {
        let prepared = prepare_local_transport_route_install(
            self.store,
            validated_manifest,
            verified_card,
            now_ms,
        )?;
        apply_local_transport_route_install(self.store, &prepared, false)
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
        governance: &[RootGovernanceEnvelope],
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        let peer_account = verified_card.card().unsigned.account_id;
        crate::peer_governance::validate_closure(local_account, peer_account, governance)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        let prepared_governance = self
            .store
            .peer_governance()
            .prepare_merge(local_account, peer_account, governance)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared_card = prepare_pairing_contact_in_read(
            &read,
            local_account,
            validated_manifest,
            verified_card,
            governance,
        )?;
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let checked_card = check_prepared_hub_card_in_write(&write, &prepared_card)?;
        crate::peer_governance::prepared_delta::apply_prepared_in_write(
            &write,
            &prepared_governance,
        )
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        let outcome = apply_checked_hub_card_in_write(checked_card)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared_manifest =
            crate::manifest::prepare_trusted_in_read(&read, validated_manifest)?;
        let audit = {
            let table = read
                .open_table(schema::HUB_CARDS)
                .map_err(StoreError::from)?;
            audit_table(&table)?
        };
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
        let prepared_card = prepare_hub_card_rows(&read, &audit, account_id, proposed, outcome)?;
        drop(read);

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let checked_card = check_prepared_hub_card_in_write(&write, &prepared_card)?;
        crate::manifest::apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        let outcome = apply_checked_hub_card_in_write(checked_card)?;
        write.commit().map_err(StoreError::from)?;
        if let Some(error) = committed_error {
            return Err(error);
        }
        Ok(outcome)
    }

    pub fn mailbox_poll_routes(
        &self,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<Option<MailboxPollRoutesSnapshot>, HubCardStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        if let Some(current_card) = local_route::current_in_read(&read, account_id)? {
            let grace = local_route::grace_in_read(&read, &current_card, now_ms)?;
            return Ok(Some(MailboxPollRoutesSnapshot {
                current: current_card,
                grace,
            }));
        }
        Ok(None)
    }

    pub fn current(
        &self,
        account_id: AccountId,
    ) -> Result<Option<HubCardSnapshot>, HubCardStoreError> {
        self.current_with_descriptor(account_id)
            .map(|(snapshot, _)| snapshot)
    }

    pub(crate) fn current_with_descriptor(
        &self,
        account_id: AccountId,
    ) -> Result<(Option<HubCardSnapshot>, HubCardCurrentDescriptorGuard), HubCardStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        current_with_descriptor_in_read(&read, account_id)
    }

    pub fn local_route_card(
        &self,
        account_id: AccountId,
    ) -> Result<Option<HubCard>, HubCardStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        local_route::historical_current_in_read(&read, account_id)
    }

    pub fn remove_account(&self, account_id: AccountId) -> Result<usize, HubCardStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let audit = {
            let table = read
                .open_table(schema::HUB_CARDS)
                .map_err(StoreError::from)?;
            audit_table(&table)?
        };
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
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let checked = check_prepared_hub_card_in_write(&write, &prepared)?;
        let checked_route = local_route::check_prepared_removal_in_write(&write, &prepared_route)?;
        apply_checked_hub_card_in_write(checked)?;
        local_route::apply_checked_removal_in_write(checked_route)?;
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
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
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let governance = crate::governance::snapshot_in_read(&read, card.unsigned.account_id)?;
    let complete = validate_complete_governance(card.unsigned.account_id, &governance.operations)
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    let authority = complete
        .authority_snapshot()
        .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
    if authority.manifest() != manifest {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    let transport = crate::transport_binding::prepare_selected_binding_mutation_in_read(
        &read,
        &authority,
        &card.unsigned.transport_binding,
    )
    .map_err(HubCardStoreError::TransportBinding)?;
    let route = match local_route::prepare_selected_refresh_route_in_read(
        &read,
        validated_manifest,
        card,
        &[],
        now_ms,
    ) {
        Ok(route) => PreparedLocalRouteInstall::Install(route),
        Err(error) if is_nonfatal_local_route_conflict(&error) => {
            PreparedLocalRouteInstall::RemoveConflict(
                local_route::prepare_conflicted_removal_in_read(
                    &read,
                    validated_manifest,
                    card,
                    &[],
                )?,
            )
        }
        Err(error) => return Err(error),
    };
    let mut prepared = PreparedLocalTransportRouteInstall {
        account_id: card.unsigned.account_id,
        transport,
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
    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    let checked_transport = crate::transport_binding::check_selected_binding_mutation_in_write(
        &write,
        &prepared.transport,
    )
    .map_err(HubCardStoreError::TransportBinding)?;
    let checked_route = match &prepared.route {
        PreparedLocalRouteInstall::Install(route) => {
            CheckedLocalRouteInstall::Install(local_route::check_prepared_selected_route_in_write(
                &write,
                route,
                prepared.transport.binding(),
            )?)
        }
        PreparedLocalRouteInstall::RemoveConflict(route) => {
            CheckedLocalRouteInstall::RemoveConflict(
                local_route::check_prepared_conflicted_removal_in_write(
                    &write,
                    route,
                    prepared.transport.binding(),
                )?,
            )
        }
    };
    let transport = crate::transport_binding::apply_checked_selected_binding_mutation_in_write(
        checked_transport,
    )
    .map_err(HubCardStoreError::TransportBinding)?;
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
    write.commit().map_err(StoreError::from)?;
    Ok(LocalTransportRouteInstallReport { transport, route })
}

enum CheckedLocalRouteInstall<'prepared, 'write> {
    Install(local_route::CheckedLocalRouteMutation<'prepared, 'write>),
    RemoveConflict(local_route::CheckedConflictedLocalRouteRemoval<'prepared, 'write>),
}

fn is_nonfatal_local_route_conflict(error: &HubCardStoreError) -> bool {
    matches!(
        error,
        HubCardStoreError::ManifestLineageConflicted
            | HubCardStoreError::RotationEpochConflicted { .. }
    )
}

fn local_transport_route_install_digest(prepared: &PreparedLocalTransportRouteInstall) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("hub.local-transport-route-install.v1");
    hasher.update(prepared.account_id.as_bytes());
    hasher.update(&prepared.transport.digest());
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

    #[cfg(test)]
    pub(crate) fn corrupt_digest_for_test(&mut self) {
        self.digest[0] ^= 1;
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
}

#[derive(Default)]
struct TableAudit {
    cards: usize,
    bytes: usize,
    accounts: BTreeMap<AccountId, Vec<StoredCard>>,
}

fn audit_table<T>(table: &T) -> Result<TableAudit, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_hub_card_scan();
    let mut audit = TableAudit::default();
    let mut account_bytes = BTreeMap::<AccountId, usize>::new();
    let mut account_rows = BTreeMap::<AccountId, usize>::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        if key.value().len() != KEY_BYTES {
            return Err(HubCardStoreError::Corrupt("HubCard key length is invalid"));
        }
        if value.value().len() > MAX_HUB_CARD_BYTES_PER_ACCOUNT {
            return Err(HubCardStoreError::GlobalByteQuotaExceeded);
        }
        let account_id = AccountId::from_bytes(
            key.value()[..AccountId::BYTE_LEN]
                .try_into()
                .map_err(|_| HubCardStoreError::Corrupt("HubCard account key is invalid"))?,
        );
        audit.cards = audit
            .cards
            .checked_add(1)
            .ok_or(HubCardStoreError::GlobalCardQuotaExceeded)?;
        if audit.cards > MAX_HUB_CARDS_TOTAL {
            return Err(HubCardStoreError::GlobalCardQuotaExceeded);
        }
        audit.bytes = audit
            .bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)?;
        if audit.bytes > MAX_HUB_CARD_BYTES_TOTAL {
            return Err(HubCardStoreError::GlobalByteQuotaExceeded);
        }
        let rows = account_rows.entry(account_id).or_default();
        *rows = rows
            .checked_add(1)
            .ok_or(HubCardStoreError::AccountCardQuotaExceeded)?;
        if *rows > MAX_HUB_CARDS_PER_ACCOUNT {
            return Err(HubCardStoreError::AccountCardQuotaExceeded);
        }
        let bytes = account_bytes.entry(account_id).or_default();
        *bytes = bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::AccountByteQuotaExceeded)?;
        if *bytes > MAX_HUB_CARD_BYTES_PER_ACCOUNT {
            return Err(HubCardStoreError::AccountByteQuotaExceeded);
        }
        let (card, authority) = decode_entry(key.value(), value.value())?;
        if card.unsigned.account_id != account_id {
            return Err(HubCardStoreError::Corrupt(
                "HubCard account key mismatches value",
            ));
        }
        let cards = audit.accounts.entry(account_id).or_default();
        cards.push(StoredCard {
            key: key.value().to_vec(),
            encoded: value.value().to_vec(),
            card,
            authority,
        });
    }
    Ok(audit)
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
    let existing_bytes = existing.iter().try_fold(0_usize, |total, card| {
        total
            .checked_add(card.encoded.len())
            .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)
    })?;
    let resulting_cards = audit
        .cards
        .checked_sub(existing.len())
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

    let descriptors = read
        .open_table(schema::HUB_CARD_CURRENT)
        .map_err(StoreError::from)?;
    if descriptors.len().map_err(StoreError::from)?
        > u64::try_from(MAX_HUB_CARDS_TOTAL + 1).unwrap_or(u64::MAX)
    {
        return Err(HubCardStoreError::GlobalCardQuotaExceeded);
    }
    let expected_descriptor =
        bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?;
    let expected_payload = current_descriptor_payload(account_id, &existing)?;
    let account_revision = match expected_descriptor.as_deref() {
        Some(encoded) if !existing.is_empty() => {
            let (revision, payload) = decode_current_descriptor(encoded)?;
            if payload != expected_payload {
                return Err(HubCardStoreError::Corrupt(
                    "current HubCard descriptor mismatches selected authority",
                ));
            }
            revision
        }
        None if existing.is_empty() => 0,
        _ => {
            return Err(HubCardStoreError::Corrupt(
                "current HubCard descriptor presence is invalid",
            ));
        }
    };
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
    let changed = existing_rows != proposed_rows;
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

    let descriptors = read
        .open_table(schema::HUB_CARD_CURRENT)
        .map_err(StoreError::from)?;
    if descriptors.len().map_err(StoreError::from)?
        > u64::try_from(MAX_HUB_CARDS_TOTAL + 1).unwrap_or(u64::MAX)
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
        let existing_bytes = existing.iter().try_fold(0_usize, |total, card| {
            total
                .checked_add(card.encoded.len())
                .ok_or(HubCardStoreError::GlobalByteQuotaExceeded)
        })?;
        resulting_cards = resulting_cards
            .checked_sub(existing.len())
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
        let expected_payload = current_descriptor_payload(account_id, &existing)?;
        let account_revision = match expected_descriptor.as_deref() {
            Some(encoded) if !existing.is_empty() => {
                let (revision, payload) = decode_current_descriptor(encoded)?;
                if payload != expected_payload {
                    return Err(HubCardStoreError::Corrupt(
                        "current HubCard descriptor mismatches selected authority",
                    ));
                }
                revision
            }
            None if existing.is_empty() => 0,
            _ => {
                return Err(HubCardStoreError::Corrupt(
                    "current HubCard descriptor presence is invalid",
                ));
            }
        };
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
        let changed = existing_rows != proposed_rows;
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
                }),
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
    apply_hub_card_guard(write, schema::HUB_CARD_CURRENT, &prepared.descriptor)?;
    apply_hub_card_guard(write, schema::HUB_CARD_CURRENT, &prepared.revision)?;
    Ok(prepared.outcome)
}

fn bounded_descriptor_value<T>(table: &T, key: &[u8]) -> Result<Option<Vec<u8>>, HubCardStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let value = table.get(key).map_err(StoreError::from)?;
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
        .open_table(table)
        .map_err(StoreError::from)?
        .get(guard.key.as_slice())
        .map_err(StoreError::from)?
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
    let mut table = write.open_table(table).map_err(StoreError::from)?;
    match &guard.proposed {
        Some(value) => {
            table
                .insert(guard.key.as_slice(), value.as_slice())
                .map_err(StoreError::from)?;
        }
        None => {
            table
                .remove(guard.key.as_slice())
                .map_err(StoreError::from)?;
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
            verify_hub_card(&card, &authority.manifest)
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
    let mut catalog = ManifestCatalog::new();
    if catalog
        .validate_and_insert(&proof.manifest, proof.governance_operations.as_slice())
        .is_err()
        || catalog
            .validated_manifest(proof.manifest.manifest_id)
            .is_none()
    {
        return None;
    }
    let reachable = reachable_governance(&proof)?;
    Some(CardAuthority {
        local_account: None,
        manifest: proof.manifest,
        reachable,
    })
}

fn detached_authority(
    local_account: AccountId,
    manifest: &DeviceManifest,
    governance: &[RootGovernanceEnvelope],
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
        pending.extend(operation.unsigned.id_body.parents.as_slice());
    }
    Ok(CardAuthority {
        local_account: Some(local_account),
        manifest: manifest.clone(),
        reachable,
    })
}

pub(crate) fn prepare_accepted_contact_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    governance: &[RootGovernanceEnvelope],
) -> Result<PreparedHubCardMutation, HubCardStoreError> {
    let card = verified_card.card();
    if card.unsigned.inline_manifest_proof.is_some()
        || validated_manifest.manifest() != verified_card.resolved_manifest()
        || card.unsigned.account_id != validated_manifest.manifest().id_body.account_id
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    verify_hub_card(card, validated_manifest.manifest())?;
    let authority = detached_authority(local_account, validated_manifest.manifest(), governance)?;
    let canonical = encode_canonical_body(card)?;
    let encoded = encode_detached_value(&canonical, &authority)?;
    prepare_cross_account(read, card, &authority, &canonical, &encoded)
}

pub(crate) fn prepare_pairing_contact_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    governance: &[RootGovernanceEnvelope],
) -> Result<PreparedHubCardMutation, HubCardStoreError> {
    let card = verified_card.card();
    if validated_manifest.manifest() != verified_card.resolved_manifest()
        || card.unsigned.account_id != validated_manifest.manifest().id_body.account_id
    {
        return Err(HubCardStoreError::AuthorityMismatch);
    }
    verify_hub_card(card, validated_manifest.manifest())?;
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

pub(crate) struct PairingContactBatchInput<'a> {
    pub(crate) validated_manifest: &'a ValidatedManifest,
    pub(crate) verified_card: &'a CryptographicallyVerifiedHubCard,
    pub(crate) governance: &'a [RootGovernanceEnvelope],
}

/// Read-side accepted-contact preparation. The caller owns the accepted-contact
/// and peer-governance guards; this batch owns only HubCard rows/descriptors.
pub(crate) struct AcceptedContactBatchInput<'a> {
    pub(crate) validated_manifest: &'a ValidatedManifest,
    pub(crate) verified_card: &'a CryptographicallyVerifiedHubCard,
    pub(crate) governance: &'a [RootGovernanceEnvelope],
}

pub(crate) fn prepare_pairing_contacts_batch_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    contacts: &[PairingContactBatchInput<'_>],
) -> Result<PreparedHubCardBatch, HubCardStoreError> {
    let audit = {
        let table = read
            .open_table(schema::HUB_CARDS)
            .map_err(StoreError::from)?;
        audit_table(&table)?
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
        verify_hub_card(card, contact.validated_manifest.manifest())?;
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
        let table = read
            .open_table(schema::HUB_CARDS)
            .map_err(StoreError::from)?;
        audit_table(&table)?
    };
    let mut proposals = Vec::with_capacity(contacts.len());
    let mut accounts = BTreeSet::new();
    for contact in contacts {
        let card = contact.verified_card.card();
        if card.unsigned.inline_manifest_proof.is_some()
            || contact.validated_manifest.manifest() != contact.verified_card.resolved_manifest()
            || card.unsigned.account_id != contact.validated_manifest.manifest().id_body.account_id
            || !accounts.insert(card.unsigned.account_id)
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
        verify_hub_card(card, contact.validated_manifest.manifest())?;
        let authority = detached_authority(
            local_account,
            contact.validated_manifest.manifest(),
            contact.governance,
        )?;
        let canonical = encode_canonical_body(card)?;
        let encoded = encode_detached_value(&canonical, &authority)?;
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
    let audit = {
        let table = read
            .open_table(schema::HUB_CARDS)
            .map_err(StoreError::from)?;
        let audit = audit_table(&table)?;
        audit
    };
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
            | HubCardStoreError::RotationEpochConflicted { .. }
            | HubCardStoreError::AddressingGenerationConflicted { .. }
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
    let route = snapshot.cards().first().ok_or(HubCardStoreError::Corrupt(
        "current HubCard descriptor has no selected card",
    ))?;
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
    payload.extend_from_slice(route.unsigned.mailbox_service_endpoint_id.as_bytes());
    append_strings(
        &mut payload,
        route.unsigned.mailbox_service_direct_addresses.as_slice(),
    )?;
    append_strings(
        &mut payload,
        route.unsigned.mailbox_service_relay_urls.as_slice(),
    )?;
    payload.extend_from_slice(route.unsigned.mailbox_inbox_id.as_bytes());
    payload.extend_from_slice(route.unsigned.friend_submission_secret.as_bytes());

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

    let mut bindings = snapshot.transport_bindings().to_vec();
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

fn append_strings<T>(output: &mut Vec<u8>, values: &[T]) -> Result<(), HubCardStoreError>
where
    T: AsRef<str>,
{
    append_count(output, values.len())?;
    for value in values {
        let bytes = value.as_ref().as_bytes();
        let length = u16::try_from(bytes.len()).map_err(|_| HubCardStoreError::InvalidCard)?;
        output.extend_from_slice(&length.to_be_bytes());
        output.extend_from_slice(bytes);
    }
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
    let cards = read
        .open_table(schema::HUB_CARDS)
        .map_err(StoreError::from)?;
    let audit = audit_table(&cards)?;
    let stored = audit
        .accounts
        .get(&account_id)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let payload = current_descriptor_payload(account_id, stored)?;
    let raw = {
        let descriptors = read
            .open_table(schema::HUB_CARD_CURRENT)
            .map_err(StoreError::from)?;
        bounded_descriptor_value(&descriptors, account_id.as_bytes().as_slice())?
    };
    match raw.as_deref() {
        Some(encoded) => {
            let (_, stored_payload) = decode_current_descriptor(encoded)?;
            if stored_payload != payload {
                return Err(HubCardStoreError::Corrupt(
                    "current HubCard descriptor mismatches selected authority",
                ));
            }
        }
        None if stored.is_empty() => {}
        None => {
            return Err(HubCardStoreError::Corrupt(
                "current HubCard descriptor is missing",
            ));
        }
    }
    let snapshot = if stored.is_empty() {
        None
    } else {
        Some(current_snapshot(account_id, stored)?)
    };
    Ok((snapshot, HubCardCurrentDescriptorGuard { account_id, raw }))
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
    let suffix_len = DETACHED_AUTHORITY_HEADER_BYTES
        .checked_add(manifest.len())
        .and_then(|length| length.checked_add(authority.reachable.len().checked_mul(32)?))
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
    encoded.extend_from_slice(&manifest);
    for operation_id in &authority.reachable {
        encoded.extend_from_slice(operation_id.as_bytes());
    }
    Ok(encoded)
}

fn decode_stored_value(
    encoded: &[u8],
) -> Result<(HubCard, Option<CardAuthority>), HubCardStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(HubCardStoreError::Corrupt("HubCard value is truncated"));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed version")) != VALUE_VERSION {
        return Err(HubCardStoreError::Corrupt(
            "HubCard value version is unsupported",
        ));
    }
    let declared = u32::from_be_bytes(encoded[2..6].try_into().expect("fixed length")) as usize;
    let card_end = VALUE_HEADER_BYTES
        .checked_add(declared)
        .filter(|end| declared <= HUB_CARD_NETWORK_BODY_BYTES && *end <= encoded.len())
        .ok_or(HubCardStoreError::Corrupt(
            "HubCard value length is invalid",
        ))?;
    let card = decode_canonical_body(&encoded[VALUE_HEADER_BYTES..card_end])
        .map_err(|_| HubCardStoreError::Corrupt("HubCard canonical value is invalid"))?;
    if card_end == encoded.len() {
        return Ok((card, None));
    }
    let suffix = &encoded[card_end..];
    if suffix.len() < DETACHED_AUTHORITY_HEADER_BYTES || suffix[0] != DETACHED_AUTHORITY_TAG {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority header is invalid",
        ));
    }
    let local_account = AccountId::from_bytes(
        suffix[1..33]
            .try_into()
            .expect("fixed detached local account"),
    );
    let manifest_len =
        u32::from_be_bytes(suffix[33..37].try_into().expect("fixed manifest length")) as usize;
    let reachable_len =
        u32::from_be_bytes(suffix[37..41].try_into().expect("fixed reachable length")) as usize;
    if manifest_len > DEVICE_MANIFEST_BODY_BYTES || reachable_len > MAX_PEER_GOVERNANCE_RECORDS {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority bounds are invalid",
        ));
    }
    let manifest_end = DETACHED_AUTHORITY_HEADER_BYTES
        .checked_add(manifest_len)
        .ok_or(HubCardStoreError::Corrupt(
            "HubCard detached authority length is invalid",
        ))?;
    let expected = manifest_end
        .checked_add(
            reachable_len
                .checked_mul(32)
                .ok_or(HubCardStoreError::Corrupt(
                    "HubCard detached authority length is invalid",
                ))?,
        )
        .ok_or(HubCardStoreError::Corrupt(
            "HubCard detached authority length is invalid",
        ))?;
    if expected != suffix.len() {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority length is invalid",
        ));
    }
    let manifest = decode_canonical_body::<DeviceManifest>(
        &suffix[DETACHED_AUTHORITY_HEADER_BYTES..manifest_end],
    )
    .map_err(|_| HubCardStoreError::Corrupt("HubCard detached manifest is invalid"))?;
    if local_account == manifest.id_body.account_id {
        return Err(HubCardStoreError::Corrupt(
            "HubCard detached authority scope is invalid",
        ));
    }
    let mut reachable = BTreeSet::new();
    let mut previous = None;
    for bytes in suffix[manifest_end..].chunks_exact(32) {
        let operation_id = GovernanceOpId::from_bytes(bytes.try_into().expect("governance id"));
        if previous.is_some_and(|previous| previous >= operation_id)
            || !reachable.insert(operation_id)
        {
            return Err(HubCardStoreError::Corrupt(
                "HubCard detached governance ids are not sorted and unique",
            ));
        }
        previous = Some(operation_id);
    }
    Ok((
        card,
        Some(CardAuthority {
            local_account: Some(local_account),
            manifest,
            reachable,
        }),
    ))
}

fn decode_value(encoded: &[u8]) -> Result<HubCard, HubCardStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(HubCardStoreError::Corrupt("HubCard value is truncated"));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed version")) != VALUE_VERSION {
        return Err(HubCardStoreError::Corrupt(
            "HubCard value version is unsupported",
        ));
    }
    let declared = u32::from_be_bytes(encoded[2..6].try_into().expect("fixed length")) as usize;
    if declared > HUB_CARD_NETWORK_BODY_BYTES || declared != encoded.len() - VALUE_HEADER_BYTES {
        return Err(HubCardStoreError::Corrupt(
            "HubCard value length is invalid",
        ));
    }
    decode_canonical_body(&encoded[VALUE_HEADER_BYTES..])
        .map_err(|_| HubCardStoreError::Corrupt("HubCard canonical value is invalid"))
}

pub(crate) fn audit_hub_cards(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::HUB_CARDS)
        .map_err(StoreError::from)?;
    let audit = audit_table(&table).map_err(|error| match error {
        HubCardStoreError::Store(error) => error,
        _ => StoreError::Corrupt("HubCard startup audit failed"),
    })?;
    let descriptors = read
        .open_table(schema::HUB_CARD_CURRENT)
        .map_err(StoreError::from)?;
    if descriptors.len().map_err(StoreError::from)?
        > u64::try_from(MAX_HUB_CARDS_TOTAL + 1).unwrap_or(u64::MAX)
    {
        return Err(StoreError::Corrupt(
            "current HubCard descriptor quota exceeded",
        ));
    }
    let mut descriptor_accounts = BTreeSet::new();
    let mut global_revision = None;
    let mut maximum_descriptor_revision = 0_u64;
    for entry in descriptors.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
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
        let cards = audit.accounts.get(&account_id).ok_or(StoreError::Corrupt(
            "current HubCard descriptor is dangling",
        ))?;
        let (revision, stored_payload) = decode_current_descriptor(value.value())
            .map_err(|_| StoreError::Corrupt("current HubCard descriptor is invalid"))?;
        maximum_descriptor_revision = maximum_descriptor_revision.max(revision);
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

#[derive(Debug, thiserror::Error)]
pub enum HubCardStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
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
    #[error("HubCard rotation epoch {epoch} has conflicting account routes")]
    RotationEpochConflicted { epoch: u32 },
    #[error("addressing generation rollback: installed {installed}, proposed {proposed}")]
    AddressingGenerationRollback { installed: u32, proposed: u32 },
    #[error("addressing generation {generation} has conflicting signed bindings")]
    AddressingGenerationConflicted { generation: u32 },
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
    #[error("mailbox grace route table exceeds the record quota")]
    GraceRouteQuotaExceeded,
    #[error("mailbox grace route table exceeds the byte quota")]
    GraceRouteByteQuotaExceeded,
    #[error("mailbox route rotation is already in its grace period")]
    GraceRotationInProgress,
    #[error("mailbox service transition must preserve inbox and submission capability")]
    GraceCapabilityMismatch,
    #[error("mailbox route grace expiry overflow")]
    GraceExpiryOverflow,
    #[error("local mailbox route table exceeds the record quota")]
    LocalRouteQuotaExceeded,
    #[error("local mailbox route table exceeds the byte quota")]
    LocalRouteByteQuotaExceeded,
    #[error(transparent)]
    Manifest(#[from] crate::ManifestStoreError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error(transparent)]
    TransportBinding(#[from] crate::TransportBindingStoreError),
    #[error("injected local transport-route write fault")]
    InjectedWriteFault,
    #[error("HubCard storage is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        governance::GovernanceRefs,
        hub_card::HubCardUnsigned,
        ids::{IrohEndpointId, MailboxInboxId},
        manifest::{
            DirectAddresses, GovernanceProofOperations, ManifestProofBytes, RelayUrls,
            TransportBindingUnsigned,
        },
        wire::{FriendSubmissionSecret, WireVersion},
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };
    use hub_viewbase::{ManifestCatalog, validate_complete_governance};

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
        governance: Vec<RootGovernanceEnvelope>,
        manifest: ValidatedManifest,
    }

    impl LocalInstallFixture {
        fn new() -> Self {
            let root = AccountMnemonic::generate(&mut PatternEntropy(80))
                .expect("mnemonic")
                .derive_root_signing_key()
                .expect("root");
            let device_a = DeviceKeyBundle::generate(1, &mut PatternEntropy(81)).expect("device a");
            let device_b = DeviceKeyBundle::generate(1, &mut PatternEntropy(82)).expect("device b");
            let binding_a = Self::binding(&root.account_id(), &device_a, 83, 1);
            let binding_b = Self::binding(&root.account_id(), &device_b, 84, 1);
            let authorize_a = root
                .authorize_device(
                    &device_a,
                    binding_a,
                    MailboxInboxId::from_bytes([85; 32]),
                    GovernanceRefs::new(Vec::new()).expect("parents"),
                    0,
                )
                .expect("authorize a");
            let authorize_b = root
                .authorize_device(
                    &device_b,
                    binding_b,
                    MailboxInboxId::from_bytes([85; 32]),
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
            endpoint: u8,
            addressing_generation: u32,
        ) -> TransportBinding {
            device
                .sign_transport_binding(TransportBindingUnsigned {
                    version: WireVersion::new(),
                    account_id: *account_id,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    iroh_endpoint_id: IrohEndpointId::from_bytes([endpoint; 32]),
                    addressing_generation,
                    direct_addresses: DirectAddresses::new(Vec::new()).expect("addresses"),
                    relay_urls: RelayUrls::new(Vec::new()).expect("relays"),
                })
                .expect("binding")
        }

        fn card(
            &self,
            binding: TransportBinding,
            rotation_epoch: u32,
            mailbox_endpoint: u8,
        ) -> CryptographicallyVerifiedHubCard {
            let card = self
                .device_a
                .sign_hub_card(HubCardUnsigned {
                    version: WireVersion::new(),
                    account_id: self.account_id,
                    rotation_epoch,
                    signer_device_id: self.device_a.device_id(),
                    signer_device_generation: self.device_a.generation(),
                    signer_public_key: self.device_a.signing_key().public_key(),
                    transport_binding: binding,
                    manifest_id: self.manifest.manifest_id(),
                    manifest_generation: self.manifest.manifest().id_body.generation,
                    inline_manifest_proof: None,
                    mailbox_service_endpoint_id: IrohEndpointId::from_bytes([mailbox_endpoint; 32]),
                    mailbox_service_direct_addresses: DirectAddresses::new(Vec::new())
                        .expect("mailbox addresses"),
                    mailbox_service_relay_urls: RelayUrls::new(Vec::new()).expect("mailbox relays"),
                    mailbox_inbox_id: self.manifest.manifest().id_body.mailbox_inbox_id,
                    friend_submission_secret: FriendSubmissionSecret::from_bytes([86; 16]),
                })
                .expect("card");
            verify_hub_card(&card, self.manifest.manifest()).expect("verified card")
        }

        fn authority(&self) -> hub_viewbase::GovernanceAuthoritySnapshot {
            validate_complete_governance(self.account_id, &self.governance)
                .expect("governance")
                .authority_snapshot()
                .expect("authority")
        }

        fn revoke_device_a(&self) -> RootGovernanceEnvelope {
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
            let authority = self.authority();
            for active in self.manifest.manifest().id_body.active_devices.as_slice() {
                store
                    .transport_bindings()
                    .reconcile_baseline(&authority, active.device_id, active.device_generation)
                    .expect("baseline");
            }
            let baseline = self
                .manifest
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|active| active.device_id == self.device_a.device_id())
                .expect("device a")
                .transport_binding
                .clone();
            let old = self.card(baseline, 1, 87);
            store
                .hub_cards()
                .put_current_local_route(&self.manifest, &old, 1)
                .expect("old route");
            old
        }

        fn selected(&self, store: &Store) -> TransportBinding {
            store
                .transport_bindings()
                .get(crate::TransportBindingSelector {
                    account_id: self.account_id,
                    device_id: self.device_a.device_id(),
                    device_generation: self.device_a.generation(),
                })
                .expect("binding read")
                .expect("selected binding")
        }

        fn raw_route(&self, store: &Store) -> Vec<u8> {
            let read = store.database().begin_read().expect("route read");
            let routes = read
                .open_table(schema::LOCAL_MAILBOX_ROUTES)
                .expect("routes");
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
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).expect("addresses"),
                relay_urls: RelayUrls::new(Vec::new()).expect("relays"),
            })
            .expect("binding");
        let authorization = root
            .authorize_device(
                &device,
                binding.clone(),
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).expect("parents"),
                1,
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
            version: WireVersion::new(),
            manifest: manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![authorization])
                .expect("governance proof"),
            checkpoint: None,
        };
        let card = device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                transport_binding: binding,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).expect("proof bytes"))
                        .expect("bounded proof"),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    [marker.wrapping_add(2); 32],
                ),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new())
                    .expect("mailbox addresses"),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).expect("mailbox relays"),
                mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes(
                    [marker.wrapping_add(3); 16],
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
            accounts: BTreeMap::new(),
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
        let database = redb::Database::open(path).expect("database");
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

        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt(
                "current HubCard descriptor is dangling"
            ))
        ));
    }

    #[test]
    fn reopen_rejects_oversized_current_descriptor_before_decode() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = Store::open(Some(temp.path())).expect("store");
        let path = store.database_path();
        drop(store);

        let account_id = AccountId::from_bytes([205; 32]);
        let oversized = vec![0_u8; MAX_CURRENT_DESCRIPTOR_BYTES + 1];
        let database = redb::Database::open(path).expect("database");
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

        assert!(matches!(
            Store::open(Some(temp.path())),
            Err(StoreError::Corrupt(
                "current HubCard descriptor exceeds byte quota"
            ))
        ));
    }

    #[test]
    fn atomic_local_transport_route_rotation_commits_matching_selection() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let rotated_binding =
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2);
        let rotated = fixture.card(rotated_binding.clone(), 2, 89);

        let report = store
            .hub_cards()
            .put_current_local_route_with_transport(&fixture.manifest, &rotated, 2)
            .expect("atomic rotation");
        assert_eq!(
            report.transport,
            crate::TransportBindingInstallOutcome::Updated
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
    fn atomic_local_transport_route_verified_conflict_removes_route() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let proposed_binding =
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2);
        let conflicted = fixture.card(proposed_binding.clone(), 1, 89);

        let report = store
            .hub_cards()
            .put_current_local_route_with_transport(&fixture.manifest, &conflicted, 2)
            .expect("verified conflict");
        assert_eq!(
            report.transport,
            crate::TransportBindingInstallOutcome::Updated
        );
        assert_eq!(report.route, LocalRouteInstallOutcome::RemovedConflict);
        assert_eq!(fixture.selected(&store), proposed_binding);
        assert!(
            store
                .hub_cards()
                .local_route_card(fixture.account_id)
                .expect("route")
                .is_none()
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
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2),
            1,
            89,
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

        assert!(matches!(
            apply_local_transport_route_install(&store, &prepared, false),
            Err(HubCardStoreError::PreparedStateChanged)
        ));
        assert_eq!(fixture.selected(&store), old_binding);
        assert_eq!(fixture.raw_route(&store), old_route);
    }

    #[test]
    fn atomic_local_transport_route_stale_token_race_has_no_effects() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        fixture.install(&store);
        let old_route = fixture.raw_route(&store);
        let proposed = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2),
            2,
            89,
        );
        let prepared =
            prepare_local_transport_route_install(&store, &fixture.manifest, &proposed, 2)
                .expect("prepare");
        let winner = LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 90, 3);
        store
            .transport_bindings()
            .install_update(&fixture.authority(), &winner)
            .expect("race winner");

        assert!(matches!(
            apply_local_transport_route_install(&store, &prepared, false),
            Err(HubCardStoreError::TransportBinding(
                crate::TransportBindingStoreError::AuthorizationBindingChanged
            ))
        ));
        assert_eq!(fixture.selected(&store), winner);
        assert!(matches!(
            store.hub_cards().local_route_card(fixture.account_id),
            Err(HubCardStoreError::AuthorityMismatch)
        ));
        assert_eq!(fixture.raw_route(&store), old_route);
    }

    #[test]
    fn atomic_local_transport_route_unrelated_binding_race_has_no_effects() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        let old = fixture.install(&store);
        let old_binding = fixture.selected(&store);
        let proposed = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2),
            2,
            89,
        );
        let prepared =
            prepare_local_transport_route_install(&store, &fixture.manifest, &proposed, 2)
                .expect("prepare");
        let unrelated = LocalInstallFixture::binding(&fixture.account_id, &fixture.device_b, 90, 2);
        store
            .transport_bindings()
            .install_update(&fixture.authority(), &unrelated)
            .expect("unrelated race");

        assert!(matches!(
            apply_local_transport_route_install(&store, &prepared, false),
            Err(HubCardStoreError::TransportBinding(
                crate::TransportBindingStoreError::AuthorizationBindingChanged
            ))
        ));
        assert_eq!(fixture.selected(&store), old_binding);
        assert_eq!(
            store
                .hub_cards()
                .local_route_card(fixture.account_id)
                .expect("route")
                .expect("old route"),
            old.card().clone()
        );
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
                LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2),
                2,
                89,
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

    #[test]
    fn atomic_local_transport_route_endpoint_conflict_has_no_effects() {
        let temp = tempfile::tempdir().expect("tempdir");
        let fixture = LocalInstallFixture::new();
        let store = Store::open(Some(temp.path())).expect("store");
        let old = fixture.install(&store);
        let old_binding = fixture.selected(&store);
        let endpoint_owner =
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_b, 88, 2);
        store
            .transport_bindings()
            .install_update(&fixture.authority(), &endpoint_owner)
            .expect("rotate endpoint owner");
        let conflicting = fixture.card(
            LocalInstallFixture::binding(&fixture.account_id, &fixture.device_a, 88, 2),
            2,
            89,
        );

        assert!(matches!(
            store.hub_cards().put_current_local_route_with_transport(
                &fixture.manifest,
                &conflicting,
                2
            ),
            Err(HubCardStoreError::TransportBinding(
                crate::TransportBindingStoreError::EndpointIdInUse
            ))
        ));
        assert_eq!(fixture.selected(&store), old_binding);
        assert_eq!(
            store
                .hub_cards()
                .local_route_card(fixture.account_id)
                .expect("route")
                .expect("old route"),
            old.card().clone()
        );
    }
}
