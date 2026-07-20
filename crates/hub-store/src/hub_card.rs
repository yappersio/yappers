//! Durable monotonic route evidence for imported HubCards.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::RootGovernanceEnvelope,
    hub_card::HubCard,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId},
    limits::{
        DEFAULT_MAILBOX_COPY_TTL_MS, DEVICE_MANIFEST_BODY_BYTES, HUB_CARD_NETWORK_BODY_BYTES,
    },
    manifest::{DeviceManifest, ManifestGovernanceProof, TransportBinding},
    peer_governance::MAX_PEER_GOVERNANCE_RECORDS,
};
use hub_crypto::{CryptoError, CryptographicallyVerifiedHubCard, verify_hub_card};
use hub_viewbase::{ManifestCatalog, ValidatedManifest};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

mod grace;
pub(crate) mod local_route;
mod state;

use state::{
    ManifestRelation, ProposedEvaluation, current_snapshot, evaluate_proposed, manifest_relation,
    reachable_governance, stale_route_keys,
};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 4;
const DETACHED_AUTHORITY_TAG: u8 = 1;
const DETACHED_AUTHORITY_HEADER_BYTES: usize = 1 + AccountId::BYTE_LEN + 4 + 4;
const KEY_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4 + 32;
const CARD_KEY_DOMAIN: &str = "hub.hub-card-cache-key.v1";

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
        self.put_inner(validated_manifest, verified_card, None)
    }

    pub fn put_local_route(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        now_ms: u64,
    ) -> Result<HubCardPutOutcome, HubCardStoreError> {
        if verified_card
            .card()
            .unsigned
            .inline_manifest_proof
            .is_some()
        {
            return self.put_inner(validated_manifest, verified_card, Some(now_ms));
        }
        if validated_manifest.manifest() != verified_card.resolved_manifest()
            || verified_card.card().unsigned.account_id
                != validated_manifest.manifest().id_body.account_id
        {
            return Err(HubCardStoreError::AuthorityMismatch);
        }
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
        crate::manifest::put_trusted_in_write(&write, validated_manifest)?;
        let outcome = local_route::put_refresh_route_in_write(
            &write,
            validated_manifest.manifest(),
            verified_card.card(),
            now_ms,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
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
        let peer_account = verified_card.card().unsigned.account_id;
        crate::peer_governance::validate_closure(local_account, peer_account, governance)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        crate::peer_governance::merge_in_write(&write, local_account, peer_account, governance)
            .map_err(|_| HubCardStoreError::AuthorityMismatch)?;
        let outcome = put_pairing_contact_in_write(
            &write,
            local_account,
            validated_manifest,
            verified_card,
            governance,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    fn put_inner(
        &self,
        validated_manifest: &ValidatedManifest,
        verified_card: &CryptographicallyVerifiedHubCard,
        local_route_now_ms: Option<u64>,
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
        crate::manifest::put_trusted_in_write(&write, validated_manifest)?;

        let existing_grace = if local_route_now_ms.is_some() {
            let table = write
                .open_table(schema::MAILBOX_ROUTE_GRACE)
                .map_err(StoreError::from)?;
            grace::audit(&table)?.get(&account_id).cloned()
        } else {
            None
        };

        let mut committed_error = None;
        let mut grace_to_store = None;
        let outcome;
        {
            let mut table = write
                .open_table(schema::HUB_CARDS)
                .map_err(StoreError::from)?;
            let audit = audit_table(&table)?;
            let existing = audit.accounts.get(&account_id).cloned().unwrap_or_default();
            let evaluation = evaluate_proposed(&existing, card, &proposed_authority);
            match evaluation {
                ProposedEvaluation::Reject(error) => return Err(error),
                ProposedEvaluation::RecordConflict(error) => committed_error = Some(error),
                ProposedEvaluation::Accept => {}
            }

            let already_present = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .is_some()
                && committed_error.is_none();
            if already_present {
                outcome = HubCardPutOutcome::AlreadyPresent;
            } else {
                if committed_error.is_none() {
                    if let Some(now_ms) = local_route_now_ms
                        && !existing.is_empty()
                        && let Ok(previous) = current_snapshot(account_id, &existing)
                    {
                        let previous_card = previous
                            .cards()
                            .first()
                            .expect("current HubCard snapshot has a route");
                        if !same_mailbox_service(previous_card, card) {
                            if previous_card.unsigned.mailbox_inbox_id
                                != card.unsigned.mailbox_inbox_id
                                || previous_card.unsigned.friend_submission_secret
                                    != card.unsigned.friend_submission_secret
                            {
                                return Err(HubCardStoreError::GraceCapabilityMismatch);
                            }
                            if let Some(active_grace) = existing_grace
                                .as_ref()
                                .filter(|grace| grace.expires_at_ms > now_ms)
                                && !same_mailbox_service(&active_grace.card, card)
                            {
                                return Err(HubCardStoreError::GraceRotationInProgress);
                            }
                            grace_to_store = Some((previous_card.clone(), now_ms));
                        }
                    }
                    let stale_keys = stale_route_keys(&existing, card, &proposed_authority);
                    for stale_key in stale_keys {
                        table
                            .remove(stale_key.as_slice())
                            .map_err(StoreError::from)?;
                    }
                }
                table
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                audit_table(&table)?;
                outcome = if existing.is_empty() {
                    HubCardPutOutcome::Inserted
                } else {
                    HubCardPutOutcome::Updated
                };
            }
        }
        if let Some((grace_card, started_at_ms)) = grace_to_store {
            let encoded = grace::encode(&grace_card, started_at_ms)?;
            let mut table = write
                .open_table(schema::MAILBOX_ROUTE_GRACE)
                .map_err(StoreError::from)?;
            table
                .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            grace::audit(&table)?;
        }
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
        if let Some(current_card) = local_route::current_in_write(&write, account_id)? {
            let grace = local_route::grace_in_write(&write, &current_card, now_ms)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(Some(MailboxPollRoutesSnapshot {
                current: current_card,
                grace,
            }));
        }
        let current = {
            let table = write
                .open_table(schema::HUB_CARDS)
                .map_err(StoreError::from)?;
            let audit = audit_table(&table)?;
            audit
                .accounts
                .get(&account_id)
                .map(|cards| current_snapshot(account_id, cards))
                .transpose()?
        };
        let stored_grace = {
            let table = write
                .open_table(schema::MAILBOX_ROUTE_GRACE)
                .map_err(StoreError::from)?;
            grace::audit(&table)?.get(&account_id).cloned()
        };
        let Some(current) = current else {
            if stored_grace.is_some() {
                return Err(HubCardStoreError::Corrupt(
                    "mailbox grace route has no current HubCard",
                ));
            }
            return Ok(None);
        };
        let current_card = current
            .cards()
            .first()
            .expect("current HubCard snapshot has a route")
            .clone();
        let grace = match stored_grace {
            Some(stored) if stored.expires_at_ms > now_ms => {
                validate_grace_route(&current_card, &stored.card)?;
                Some(MailboxGraceRouteSnapshot {
                    card: stored.card,
                    expires_at_ms: stored.expires_at_ms,
                })
            }
            Some(_) => {
                let mut table = write
                    .open_table(schema::MAILBOX_ROUTE_GRACE)
                    .map_err(StoreError::from)?;
                table
                    .remove(account_id.as_bytes().as_slice())
                    .map_err(StoreError::from)?;
                None
            }
            None => None,
        };
        write.commit().map_err(StoreError::from)?;
        Ok(Some(MailboxPollRoutesSnapshot {
            current: current_card,
            grace,
        }))
    }

    pub fn current(
        &self,
        account_id: AccountId,
    ) -> Result<Option<HubCardSnapshot>, HubCardStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::HUB_CARDS)
            .map_err(StoreError::from)?;
        let audit = audit_table(&table)?;
        let Some(cards) = audit.accounts.get(&account_id) else {
            return Ok(None);
        };
        let snapshot = current_snapshot(account_id, cards)?;
        Ok(Some(snapshot))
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
        let table = read
            .open_table(schema::LOCAL_MAILBOX_ROUTES)
            .map_err(StoreError::from)?;
        local_route::stored_card(&table, account_id)
    }

    pub fn remove_account(&self, account_id: AccountId) -> Result<usize, HubCardStoreError> {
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
        let removed = {
            let mut table = write
                .open_table(schema::HUB_CARDS)
                .map_err(StoreError::from)?;
            let audit = audit_table(&table)?;
            let keys = audit
                .accounts
                .get(&account_id)
                .map(|cards| {
                    cards
                        .iter()
                        .map(|card| card.key.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            for key in &keys {
                table.remove(key.as_slice()).map_err(StoreError::from)?;
            }
            keys.len()
        };
        {
            let mut grace = write
                .open_table(schema::MAILBOX_ROUTE_GRACE)
                .map_err(StoreError::from)?;
            grace
                .remove(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?;
        }
        local_route::remove_in_write(&write, account_id)?;
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

fn same_mailbox_service(left: &HubCard, right: &HubCard) -> bool {
    left.unsigned.mailbox_service_endpoint_id == right.unsigned.mailbox_service_endpoint_id
}

fn validate_grace_route(current: &HubCard, grace: &HubCard) -> Result<(), HubCardStoreError> {
    if current.unsigned.account_id != grace.unsigned.account_id
        || current.unsigned.mailbox_inbox_id != grace.unsigned.mailbox_inbox_id
        || current.unsigned.friend_submission_secret != grace.unsigned.friend_submission_secret
        || current.unsigned.rotation_epoch <= grace.unsigned.rotation_epoch
        || same_mailbox_service(current, grace)
    {
        return Err(HubCardStoreError::Corrupt(
            "mailbox grace route does not precede the current route",
        ));
    }
    let current_authority = card_authority(current).ok_or(HubCardStoreError::Corrupt(
        "current mailbox route authority is invalid",
    ))?;
    let grace_authority = card_authority(grace).ok_or(HubCardStoreError::Corrupt(
        "grace mailbox route authority is invalid",
    ))?;
    let stored_grace = StoredCard {
        key: Vec::new(),
        card: grace.clone(),
        authority: grace_authority,
    };
    if !matches!(
        manifest_relation(&stored_grace, current, &current_authority),
        ManifestRelation::Same | ManifestRelation::ExistingAncestor
    ) {
        return Err(HubCardStoreError::Corrupt(
            "mailbox grace route authority does not precede current authority",
        ));
    }
    Ok(())
}

pub(super) fn validate_card_crypto(card: &HubCard) -> Result<(), HubCardStoreError> {
    let authority = card_authority(card).ok_or(HubCardStoreError::AuthorityMismatch)?;
    verify_hub_card(card, &authority.manifest)?;
    Ok(())
}

#[derive(Clone)]
struct StoredCard {
    pub(super) key: Vec<u8>,
    pub(super) card: HubCard,
    pub(super) authority: CardAuthority,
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
    let mut audit = TableAudit::default();
    let mut account_bytes = BTreeMap::<AccountId, usize>::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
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
        let (card, authority) = decode_entry(key.value(), value.value())?;
        let account_id = card.unsigned.account_id;
        let cards = audit.accounts.entry(account_id).or_default();
        if cards.len() >= MAX_HUB_CARDS_PER_ACCOUNT {
            return Err(HubCardStoreError::AccountCardQuotaExceeded);
        }
        let bytes = account_bytes.entry(account_id).or_default();
        *bytes = bytes
            .checked_add(value.value().len())
            .ok_or(HubCardStoreError::AccountByteQuotaExceeded)?;
        if *bytes > MAX_HUB_CARD_BYTES_PER_ACCOUNT {
            return Err(HubCardStoreError::AccountByteQuotaExceeded);
        }
        cards.push(StoredCard {
            key: key.value().to_vec(),
            card,
            authority,
        });
    }
    Ok(audit)
}

fn decode_entry(key: &[u8], encoded: &[u8]) -> Result<(HubCard, CardAuthority), HubCardStoreError> {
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

pub(crate) fn put_accepted_contact_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    governance: &[RootGovernanceEnvelope],
) -> Result<HubCardPutOutcome, HubCardStoreError> {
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
    put_cross_account_in_write(write, card, &authority, &canonical, &encoded)
}

pub(crate) fn put_pairing_contact_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    validated_manifest: &ValidatedManifest,
    verified_card: &CryptographicallyVerifiedHubCard,
    governance: &[RootGovernanceEnvelope],
) -> Result<HubCardPutOutcome, HubCardStoreError> {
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
    crate::manifest::put_trusted_in_write(write, validated_manifest)?;
    put_cross_account_in_write(write, card, &authority, &canonical, &encoded)
}

fn put_cross_account_in_write(
    write: &redb::WriteTransaction,
    card: &HubCard,
    authority: &CardAuthority,
    canonical: &[u8],
    encoded: &[u8],
) -> Result<HubCardPutOutcome, HubCardStoreError> {
    let key = card_key(card, canonical);
    let account_id = card.unsigned.account_id;
    let outcome;
    {
        let mut table = write
            .open_table(schema::HUB_CARDS)
            .map_err(StoreError::from)?;
        let audit = audit_table(&table)?;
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
            return Ok(HubCardPutOutcome::AlreadyPresent);
        }
        for stale_key in stale_route_keys(&existing, card, authority) {
            table
                .remove(stale_key.as_slice())
                .map_err(StoreError::from)?;
        }
        table
            .insert(key.as_slice(), encoded)
            .map_err(StoreError::from)?;
        audit_table(&table)?;
        outcome = if existing.is_empty() {
            HubCardPutOutcome::Inserted
        } else {
            HubCardPutOutcome::Updated
        };
    }
    Ok(outcome)
}

fn card_key(card: &HubCard, canonical: &[u8]) -> Vec<u8> {
    let mut key = Vec::with_capacity(KEY_BYTES);
    key.extend_from_slice(card.unsigned.account_id.as_bytes());
    key.extend_from_slice(card.unsigned.signer_device_id.as_bytes());
    key.extend_from_slice(&card.unsigned.signer_device_generation.to_be_bytes());
    key.extend_from_slice(&blake3::derive_key(CARD_KEY_DOMAIN, canonical));
    key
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

pub(crate) fn audit_mailbox_route_grace(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let cards = read
        .open_table(schema::HUB_CARDS)
        .map_err(StoreError::from)?;
    let card_audit = audit_table(&cards)
        .map_err(|_| StoreError::Corrupt("mailbox grace route current-card audit failed"))?;
    let grace_table = read
        .open_table(schema::MAILBOX_ROUTE_GRACE)
        .map_err(StoreError::from)?;
    let routes = grace::audit(&grace_table)
        .map_err(|_| StoreError::Corrupt("mailbox grace route startup audit failed"))?;
    for (account_id, route) in routes {
        let cards = card_audit
            .accounts
            .get(&account_id)
            .ok_or(StoreError::Corrupt(
                "mailbox grace route has no current HubCard",
            ))?;
        let Ok(current) = current_snapshot(account_id, cards) else {
            continue;
        };
        let current_card = current.cards().first().ok_or(StoreError::Corrupt(
            "mailbox grace route current snapshot is empty",
        ))?;
        validate_grace_route(current_card, &route.card)
            .map_err(|_| StoreError::Corrupt("mailbox grace route relation is invalid"))?;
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
    #[error("HubCard storage is corrupt: {0}")]
    Corrupt(&'static str),
}
