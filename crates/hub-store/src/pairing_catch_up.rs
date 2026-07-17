//! Durable authenticated catalog and terminal document-head evidence for pairing catch-up.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    account_view::AccountViewCheckpoint,
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    device_catalog::{
        CatalogHubCardRef, CatalogIdBody, CatalogManifestRef, CatalogPage, CatalogRequest,
        MAX_CATALOG_ENTRIES, MAX_CATALOG_HUB_CARD_BYTES, MAX_CATALOG_HUB_CARDS,
        MAX_CATALOG_MANIFEST_BYTES, MAX_CATALOG_MANIFESTS, PeerGovernanceSummary,
        derive_catalog_hub_card_ref, derive_catalog_id,
    },
    document::RelationshipDocumentIdBody,
    hub_card::HubCard,
    ids::{AccountId, DeviceId, DocumentId},
    manifest::{ActiveDeviceEntry, DeviceManifest, TransportBinding},
    wire::WireVersion,
};
use hub_crypto::{
    CryptoError, verify_catalog_page_signature, verify_catalog_request_signature, verify_hub_card,
};
use hub_viewbase::{
    CompleteGovernanceError, ManifestCatalog, ManifestError, validate_complete_governance,
};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

use crate::{
    GovernanceStoreError, ManifestStoreError, PairingBootstrapStage, PairingBootstrapStoreError,
    PairingReadyState, PairingWriterAuthority, Store, StoreError, TransportBindingCommitToken,
    TransportBindingStoreError,
    governance::{
        snapshot_in_read as governance_in_read, snapshot_in_write as governance_in_write,
    },
    manifest::{trusted_snapshot_in_read, trusted_snapshot_in_write},
    pairing_bootstrap::{
        bootstrap_snapshot_in_read, bootstrap_snapshot_in_write, mark_ready_in_write, target_device,
    },
    peer_governance::{build_frontier, pair_snapshot_in_read, pair_snapshot_in_write},
    relationship::reserve_pairing_catalog_in_write,
    schema,
    transport_binding::{enforce_commit_token_for_binding, enforce_current_binding_in_write},
};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 6;
const MAX_PAIRING_CATCH_UP_ROWS: usize = 64;
pub const MAX_PAIRING_CATCH_UP_BYTES: usize = 80 * 1024 * 1024;
const MAX_PAIRING_CATCH_UP_BYTES_TOTAL: usize = 256 * 1024 * 1024;

/// Signed complete catalog with exact remote Automerge heads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCatchUpEvidence {
    pub version: WireVersion,
    pub request: CatalogRequest,
    pub pages: Vec<CatalogPage>,
}

pub struct PairingCatchUpRepository<'store> {
    store: &'store Store,
}

impl<'store> PairingCatchUpRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(
        &self,
        account_id: AccountId,
    ) -> Result<Option<PairingCatchUpEvidence>, PairingCatchUpStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::PAIRING_CATCH_UP)
            .map_err(StoreError::from)?;
        table
            .get(account_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_value(value.value()))
            .transpose()
    }

    pub fn record(
        &self,
        evidence: &PairingCatchUpEvidence,
        requester_binding: &TransportBindingCommitToken,
        responder_binding: &TransportBindingCommitToken,
    ) -> Result<(), PairingCatchUpStoreError> {
        let account_id = evidence.request.unsigned.account_id;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        configure_write(&mut write)?;

        let bootstrap = bootstrap_snapshot_in_write(&write, account_id)?
            .ok_or(PairingCatchUpStoreError::BootstrapMissing)?;
        if !bootstrap.stage.is_catching_up() {
            return Err(PairingCatchUpStoreError::WriterAlreadyReady);
        }
        let current_manifest = current_manifest_in_write(&write, account_id)?;
        if !trusted_snapshot_in_write(&write, account_id)?
            .iter()
            .any(|manifest| manifest == &current_manifest)
        {
            return Err(PairingCatchUpStoreError::AuthorityMismatch);
        }
        let prepared = validate_evidence(evidence, &bootstrap, &current_manifest)?;
        enforce_commit_token_for_binding(&write, requester_binding, &prepared.requester_binding)?;
        enforce_commit_token_for_binding(&write, responder_binding, &prepared.responder_binding)?;
        let encoded = encode_value(evidence)?;

        let (usage, previous_len) = {
            let table = write
                .open_table(schema::PAIRING_CATCH_UP)
                .map_err(StoreError::from)?;
            let usage = audit_table(&table)?;
            let previous_len = table
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().len());
            (usage, previous_len)
        };
        let next_rows = usage.rows + usize::from(previous_len.is_none());
        let next_bytes = usage
            .bytes
            .checked_sub(previous_len.unwrap_or(0))
            .and_then(|bytes| bytes.checked_add(encoded.len()))
            .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
        if next_rows > MAX_PAIRING_CATCH_UP_ROWS || next_bytes > MAX_PAIRING_CATCH_UP_BYTES_TOTAL {
            return Err(PairingCatchUpStoreError::QuotaExceeded);
        }
        reserve_pairing_catalog_in_write(&write, account_id, prepared.catalog.entries.as_slice())?;
        write
            .open_table(schema::PAIRING_CATCH_UP)
            .map_err(StoreError::from)?
            .insert(account_id.as_bytes().as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

struct PreparedEvidence {
    requester_binding: TransportBinding,
    responder_binding: TransportBinding,
    catalog: CatalogIdBody,
    hub_cards: Vec<HubCard>,
}

fn validate_evidence(
    evidence: &PairingCatchUpEvidence,
    bootstrap: &crate::PairingBootstrapSnapshot,
    current_manifest: &DeviceManifest,
) -> Result<PreparedEvidence, PairingCatchUpStoreError> {
    if evidence.version != WireVersion::new()
        || evidence.pages.is_empty()
        || evidence.pages.len()
            > 1 + MAX_CATALOG_ENTRIES + MAX_CATALOG_MANIFESTS + MAX_CATALOG_HUB_CARDS
        || !evidence
            .pages
            .last()
            .is_some_and(|page| page.unsigned.complete)
    {
        return Err(PairingCatchUpStoreError::InvalidEvidence);
    }
    let request = &evidence.request;
    let unsigned = &request.unsigned;
    let target = target_device(bootstrap)?;
    let account_id = bootstrap.bundle.manifest.id_body.account_id;
    if unsigned.account_id != account_id
        || unsigned.requester_device_id != target.device_id
        || unsigned.requester_device_generation != target.device_generation
        || unsigned.limit != bootstrap.bundle.catch_up.document_catalog_page_records
    {
        return Err(PairingCatchUpStoreError::AuthorityMismatch);
    }
    if current_manifest.manifest_id != unsigned.requester_manifest_id {
        return Err(PairingCatchUpStoreError::AuthorityMismatch);
    }
    let manifest = current_manifest;
    let requester = active_device(
        manifest,
        unsigned.requester_device_id,
        unsigned.requester_device_generation,
    )?;
    if requester.transport_binding.unsigned.iroh_endpoint_id != unsigned.initiator_endpoint_id {
        return Err(PairingCatchUpStoreError::AuthorityMismatch);
    }
    verify_catalog_request_signature(requester.signing_public_key, request)?;

    let first = &evidence.pages[0].unsigned;
    if first.responder_device_id == target.device_id
        && first.responder_device_generation == target.device_generation
    {
        return Err(PairingCatchUpStoreError::AuthorityMismatch);
    }
    let responder = active_device(
        manifest,
        first.responder_device_id,
        first.responder_device_generation,
    )?;
    if responder.transport_binding.unsigned.iroh_endpoint_id != unsigned.responder_endpoint_id {
        return Err(PairingCatchUpStoreError::AuthorityMismatch);
    }

    let mut entries = Vec::new();
    let mut manifests = Vec::new();
    let mut hub_cards = Vec::new();
    let mut prior_cursor: Option<DocumentId> = None;
    let mut prior_manifest_cursor: Option<CatalogManifestRef> = None;
    let mut prior_hub_card_cursor: Option<CatalogHubCardRef> = None;
    let mut entries_started = false;
    let mut hub_cards_started = false;
    let mut manifest_bytes = 0_usize;
    let mut hub_card_bytes = 0_usize;
    let catalog_id = first.catalog_id;
    for (index, page) in evidence.pages.iter().enumerate() {
        let page_unsigned = &page.unsigned;
        if page_unsigned.request_id != request.request_id
            || page_unsigned.request_nonce != unsigned.request_nonce
            || page_unsigned.account_id != account_id
            || page_unsigned.responder_device_id != first.responder_device_id
            || page_unsigned.responder_device_generation != first.responder_device_generation
            || page_unsigned.responder_manifest_id != manifest.manifest_id
            || page_unsigned.initiator_endpoint_id != unsigned.initiator_endpoint_id
            || page_unsigned.responder_endpoint_id != unsigned.responder_endpoint_id
            || page_unsigned.catalog_id != catalog_id
            || page_unsigned.page_index != index as u32
            || page_unsigned.entries.len() > usize::from(unsigned.limit)
            || page_unsigned.manifests.len() > usize::from(unsigned.limit)
            || page_unsigned.hub_cards.len() > usize::from(unsigned.limit)
            || ((hub_cards_started || entries_started) && !page_unsigned.manifests.is_empty())
            || (entries_started && !page_unsigned.hub_cards.is_empty())
            || (index + 1 < evidence.pages.len() && page_unsigned.complete)
        {
            return Err(PairingCatchUpStoreError::InvalidPagination);
        }
        hub_cards_started |= !page_unsigned.hub_cards.is_empty();
        entries_started |= !page_unsigned.entries.is_empty();
        if let (Some(cursor), Some(first_id)) = (
            prior_cursor,
            page_unsigned
                .entries
                .as_slice()
                .first()
                .map(|entry| entry.document_id),
        ) && first_id <= cursor
        {
            return Err(PairingCatchUpStoreError::InvalidPagination);
        }
        if let (Some(cursor), Some(first_id)) = (
            prior_hub_card_cursor,
            page_unsigned
                .hub_cards
                .as_slice()
                .first()
                .map(derive_catalog_hub_card_ref)
                .transpose()
                .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?,
        ) && first_id <= cursor
        {
            return Err(PairingCatchUpStoreError::InvalidPagination);
        }
        if let (Some(cursor), Some(first_id)) = (
            prior_manifest_cursor,
            page_unsigned
                .manifests
                .as_slice()
                .first()
                .map(|manifest| CatalogManifestRef {
                    account_id: manifest.id_body.account_id,
                    manifest_id: manifest.manifest_id,
                }),
        ) && first_id <= cursor
        {
            return Err(PairingCatchUpStoreError::InvalidPagination);
        }
        let next_count = entries
            .len()
            .checked_add(page_unsigned.entries.len())
            .filter(|count| *count <= MAX_CATALOG_ENTRIES)
            .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
        verify_catalog_page_signature(responder.signing_public_key, page)?;
        entries.reserve(next_count - entries.len());
        entries.extend(page_unsigned.entries.as_slice().iter().cloned());
        let next_manifest_count = manifests
            .len()
            .checked_add(page_unsigned.manifests.len())
            .filter(|count| *count <= MAX_CATALOG_MANIFESTS)
            .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
        manifests.reserve(next_manifest_count - manifests.len());
        for manifest in page_unsigned.manifests.as_slice() {
            manifest_bytes = manifest_bytes
                .checked_add(
                    encode_canonical_body(manifest)
                        .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?
                        .len(),
                )
                .filter(|bytes| *bytes <= MAX_CATALOG_MANIFEST_BYTES)
                .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
        }
        manifests.extend(page_unsigned.manifests.as_slice().iter().cloned());
        let next_hub_card_count = hub_cards
            .len()
            .checked_add(page_unsigned.hub_cards.len())
            .filter(|count| *count <= MAX_CATALOG_HUB_CARDS)
            .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
        hub_cards.reserve(next_hub_card_count - hub_cards.len());
        for card in page_unsigned.hub_cards.as_slice() {
            hub_card_bytes = hub_card_bytes
                .checked_add(
                    encode_canonical_body(card)
                        .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?
                        .len(),
                )
                .filter(|bytes| *bytes <= MAX_CATALOG_HUB_CARD_BYTES)
                .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
        }
        hub_cards.extend(page_unsigned.hub_cards.as_slice().iter().cloned());
        prior_cursor = page_unsigned.next_cursor;
        prior_manifest_cursor = page_unsigned.next_manifest_cursor;
        prior_hub_card_cursor = page_unsigned.next_hub_card_cursor;
    }
    let entry_set =
        BoundedVec::new(entries).map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?;
    let catalog = CatalogIdBody {
        version: WireVersion::new(),
        account_id,
        entries: entry_set,
        manifest_refs: BoundedVec::new(
            manifests
                .iter()
                .map(|manifest| CatalogManifestRef {
                    account_id: manifest.id_body.account_id,
                    manifest_id: manifest.manifest_id,
                })
                .collect(),
        )
        .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?,
        hub_card_refs: BoundedVec::new(
            hub_cards
                .iter()
                .map(derive_catalog_hub_card_ref)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?,
        )
        .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?,
        peer_governance_summaries: first.peer_governance_summaries.clone(),
    };
    if derive_catalog_id(&catalog).map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?
        != catalog_id
    {
        return Err(PairingCatchUpStoreError::InvalidEvidence);
    }
    for hint in bootstrap.bundle.document_hints.as_slice() {
        if !catalog
            .entries
            .as_slice()
            .iter()
            .any(|entry| entry.document_id == hint.document_id && entry.descriptor == hint.document)
        {
            return Err(PairingCatchUpStoreError::IncompleteDocumentCatalog);
        }
    }
    Ok(PreparedEvidence {
        requester_binding: requester.transport_binding.clone(),
        responder_binding: responder.transport_binding.clone(),
        catalog,
        hub_cards,
    })
}

pub(crate) fn transition_ready_in_write(
    write: &redb::WriteTransaction,
    checkpoint: &AccountViewCheckpoint,
) -> Result<PairingReadyState, PairingCatchUpStoreError> {
    checkpoint
        .validate_integrity()
        .map_err(|_| PairingCatchUpStoreError::CheckpointMismatch)?;
    let account_id = checkpoint.account_id;
    let bootstrap = bootstrap_snapshot_in_write(write, account_id)?
        .ok_or(PairingCatchUpStoreError::BootstrapMissing)?;
    let evidence =
        evidence_in_write(write, account_id)?.ok_or(PairingCatchUpStoreError::EvidenceMissing)?;
    let current_manifest = current_manifest_in_write(write, account_id)?;
    if !trusted_snapshot_in_write(write, account_id)?
        .iter()
        .any(|manifest| manifest == &current_manifest)
    {
        return Err(PairingCatchUpStoreError::AuthorityMismatch);
    }
    let prepared = validate_evidence(&evidence, &bootstrap, &current_manifest)?;
    enforce_current_binding_in_write(write, &prepared.requester_binding)?;
    enforce_current_binding_in_write(write, &prepared.responder_binding)?;
    validate_peer_governance_targets_in_write(
        write,
        account_id,
        prepared.catalog.peer_governance_summaries.as_slice(),
    )?;
    validate_catalog_manifests_in_write(write, prepared.catalog.manifest_refs.as_slice())?;
    install_catalog_hub_cards_in_write(
        write,
        checkpoint,
        prepared.catalog.peer_governance_summaries.as_slice(),
        &prepared.hub_cards,
    )?;
    let ready = validate_ready_checkpoint(checkpoint, &current_manifest, &prepared)?;
    mark_ready_in_write(write, account_id, ready)?;
    Ok(ready)
}

fn install_catalog_hub_cards_in_write(
    write: &redb::WriteTransaction,
    checkpoint: &AccountViewCheckpoint,
    summaries: &[PeerGovernanceSummary],
    cards: &[HubCard],
) -> Result<(), PairingCatchUpStoreError> {
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect::<BTreeSet<_>>();
    for card in cards {
        let peer_account = card.unsigned.account_id;
        if !accepted.contains(&peer_account) {
            return Err(PairingCatchUpStoreError::CheckpointMismatch);
        }
        let summary = summaries
            .binary_search_by_key(&peer_account, |summary| summary.peer_account)
            .ok()
            .map(|index| &summaries[index])
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        let target_manifest_id = summary
            .target_manifest_id
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        let snapshot = pair_snapshot_in_write(write, checkpoint.account_id, peer_account)?
            .filter(|snapshot| !snapshot.frontier.refresh_required)
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        validate_peer_governance_target(summary, &snapshot.operations)?;
        let governance = validate_complete_governance(peer_account, &snapshot.operations)?;
        let manifest = governance.authority_snapshot()?.manifest().clone();
        if manifest.manifest_id != target_manifest_id
            || card.unsigned.manifest_id != target_manifest_id
        {
            return Err(PairingCatchUpStoreError::AuthorityMismatch);
        }
        let verified = verify_hub_card(card, &manifest)?;
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, &snapshot.operations)
            .map_err(|_| PairingCatchUpStoreError::AuthorityMismatch)?;
        let validated = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(PairingCatchUpStoreError::AuthorityMismatch)?;
        crate::hub_card::put_pairing_contact_in_write(
            write,
            checkpoint.account_id,
            &validated,
            &verified,
            &snapshot.operations,
        )?;
    }
    Ok(())
}

fn validate_catalog_manifests_in_write(
    write: &redb::WriteTransaction,
    references: &[CatalogManifestRef],
) -> Result<(), PairingCatchUpStoreError> {
    for (account_id, expected) in group_manifest_references(references) {
        let available = trusted_snapshot_in_write(write, account_id)?
            .into_iter()
            .map(|manifest| manifest.manifest_id)
            .collect::<BTreeSet<_>>();
        if !expected.is_subset(&available) {
            return Err(PairingCatchUpStoreError::CheckpointMismatch);
        }
    }
    Ok(())
}

fn validate_catalog_manifests_in_read(
    read: &redb::ReadTransaction,
    references: &[CatalogManifestRef],
) -> Result<(), PairingCatchUpStoreError> {
    for (account_id, expected) in group_manifest_references(references) {
        let available = trusted_snapshot_in_read(read, account_id)?
            .into_iter()
            .map(|manifest| manifest.manifest_id)
            .collect::<BTreeSet<_>>();
        if !expected.is_subset(&available) {
            return Err(PairingCatchUpStoreError::CheckpointMismatch);
        }
    }
    Ok(())
}

fn validate_catalog_hub_cards_in_read(
    read: &redb::ReadTransaction,
    summaries: &[PeerGovernanceSummary],
    cards: &[HubCard],
) -> Result<(), PairingCatchUpStoreError> {
    for card in cards {
        let summary = summaries
            .binary_search_by_key(&card.unsigned.account_id, |summary| summary.peer_account)
            .ok()
            .map(|index| &summaries[index])
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        let target_manifest_id = summary
            .target_manifest_id
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        if card.unsigned.manifest_id != target_manifest_id {
            return Err(PairingCatchUpStoreError::AuthorityMismatch);
        }
        let manifest = trusted_snapshot_in_read(read, card.unsigned.account_id)?
            .into_iter()
            .find(|manifest| manifest.manifest_id == target_manifest_id)
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        verify_hub_card(card, &manifest)?;
    }
    Ok(())
}

fn group_manifest_references(
    references: &[CatalogManifestRef],
) -> BTreeMap<AccountId, BTreeSet<hub_core::ids::ManifestId>> {
    let mut grouped = BTreeMap::<AccountId, BTreeSet<_>>::new();
    for reference in references {
        grouped
            .entry(reference.account_id)
            .or_default()
            .insert(reference.manifest_id);
    }
    grouped
}

fn validate_peer_governance_targets_in_write(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    summaries: &[PeerGovernanceSummary],
) -> Result<(), PairingCatchUpStoreError> {
    for summary in summaries {
        let snapshot = pair_snapshot_in_write(write, local_account, summary.peer_account)?
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        validate_peer_governance_target(summary, &snapshot.operations)?;
    }
    Ok(())
}

fn validate_retained_peer_governance_targets_in_read(
    read: &redb::ReadTransaction,
    local_account: AccountId,
    summaries: &[PeerGovernanceSummary],
) -> Result<(), PairingCatchUpStoreError> {
    for summary in summaries {
        let snapshot = pair_snapshot_in_read(read, local_account, summary.peer_account)?
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        validate_retained_peer_governance_target(local_account, summary, &snapshot.operations)?;
    }
    Ok(())
}

fn validate_retained_peer_governance_target(
    local_account: AccountId,
    summary: &PeerGovernanceSummary,
    operations: &[hub_core::governance::RootGovernanceEnvelope],
) -> Result<(), PairingCatchUpStoreError> {
    let by_id = operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut pending = summary.target_governance_op_ids.as_slice().to_vec();
    let mut selected = BTreeSet::new();
    while let Some(operation_id) = pending.pop() {
        if !selected.insert(operation_id) {
            continue;
        }
        let operation = by_id
            .get(&operation_id)
            .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
        pending.extend(
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .copied(),
        );
    }
    let closure = selected
        .iter()
        .map(|operation_id| {
            by_id
                .get(operation_id)
                .map(|operation| (*operation).clone())
                .ok_or(PairingCatchUpStoreError::CheckpointMismatch)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let authority =
        validate_complete_governance(summary.peer_account, &closure)?.authority_snapshot()?;
    if summary.target_manifest_id != Some(authority.manifest().manifest_id)
        || summary.target_governance_op_ids != authority.manifest().id_body.governance_heads
    {
        return Err(PairingCatchUpStoreError::CheckpointMismatch);
    }
    let closure_by_id = closure
        .into_iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let frontier = build_frontier(
        local_account,
        summary.peer_account,
        1,
        false,
        &closure_by_id,
    )?;
    if summary.evidence_set_hash != frontier.evidence_set_hash
        || summary.record_count != frontier.record_count
        || summary.canonical_bytes != frontier.canonical_bytes
    {
        return Err(PairingCatchUpStoreError::CheckpointMismatch);
    }
    Ok(())
}

fn validate_peer_governance_target(
    summary: &PeerGovernanceSummary,
    operations: &[hub_core::governance::RootGovernanceEnvelope],
) -> Result<(), PairingCatchUpStoreError> {
    let authority =
        validate_complete_governance(summary.peer_account, operations)?.authority_snapshot()?;
    if summary.target_manifest_id != Some(authority.manifest().manifest_id)
        || summary.target_governance_op_ids != authority.manifest().id_body.governance_heads
    {
        return Err(PairingCatchUpStoreError::CheckpointMismatch);
    }
    Ok(())
}

fn evidence_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Option<PairingCatchUpEvidence>, PairingCatchUpStoreError> {
    write
        .open_table(schema::PAIRING_CATCH_UP)
        .map_err(StoreError::from)?
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_value(value.value()))
        .transpose()
}

fn validate_ready_checkpoint(
    checkpoint: &AccountViewCheckpoint,
    manifest: &DeviceManifest,
    prepared: &PreparedEvidence,
) -> Result<PairingReadyState, PairingCatchUpStoreError> {
    let account_id = manifest.id_body.account_id;
    if checkpoint.account_id != account_id
        || checkpoint.frontier.account_id != account_id
        || checkpoint.snapshot.id_body.account_id != account_id
        || checkpoint.snapshot.id_body.manifest != *manifest
        || checkpoint.frontier.governance_heads != manifest.id_body.governance_heads
        || checkpoint.frontier.documents.len() != prepared.catalog.entries.len()
        || checkpoint
            .frontier
            .documents
            .as_slice()
            .iter()
            .zip(prepared.catalog.entries.as_slice())
            .any(|(frontier, entry)| {
                frontier.document_id != entry.document_id
                    || frontier.descriptor != entry.descriptor
                    || frontier.heads != entry.heads
            })
        || checkpoint.frontier.peer_governance.len()
            != prepared.catalog.peer_governance_summaries.len()
        || checkpoint
            .frontier
            .peer_governance
            .as_slice()
            .iter()
            .zip(prepared.catalog.peer_governance_summaries.as_slice())
            .any(|(frontier, summary)| {
                frontier.local_account != account_id
                    || frontier.peer_account != summary.peer_account
                    || frontier.evidence_set_hash != summary.evidence_set_hash
                    || frontier.record_count != summary.record_count
                    || frontier.canonical_bytes != summary.canonical_bytes
                    || frontier.refresh_required
            })
    {
        return Err(PairingCatchUpStoreError::CheckpointMismatch);
    }
    let requester = &prepared.requester_binding.unsigned;
    let responder = &prepared.responder_binding.unsigned;
    Ok(PairingReadyState {
        catalog_id: derive_catalog_id(&prepared.catalog)
            .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?,
        ready_manifest_id: manifest.manifest_id,
        writer_authority: PairingWriterAuthority::Enabled(manifest.manifest_id),
        checkpoint_id: checkpoint.snapshot.view_id,
        writer_device_id: requester.device_id,
        writer_device_generation: requester.device_generation,
        responder_device_id: responder.device_id,
        responder_device_generation: responder.device_generation,
    })
}

fn current_manifest_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<DeviceManifest, PairingCatchUpStoreError> {
    let governance = governance_in_read(read, account_id)?;
    let complete = validate_complete_governance(account_id, &governance.operations)?;
    Ok(complete.authority_snapshot()?.manifest().clone())
}

fn current_manifest_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<DeviceManifest, PairingCatchUpStoreError> {
    let governance = governance_in_write(write, account_id)?;
    let complete = validate_complete_governance(account_id, &governance.operations)?;
    Ok(complete.authority_snapshot()?.manifest().clone())
}

fn active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<&ActiveDeviceEntry, PairingCatchUpStoreError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
        .ok_or(PairingCatchUpStoreError::AuthorityMismatch)
}

#[derive(Clone, Copy, Debug, Default)]
struct TableUsage {
    rows: usize,
    bytes: usize,
}

fn audit_table<T>(table: &T) -> Result<TableUsage, PairingCatchUpStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let rows = usize::try_from(table.len().map_err(StoreError::from)?)
        .map_err(|_| PairingCatchUpStoreError::QuotaExceeded)?;
    if rows > MAX_PAIRING_CATCH_UP_ROWS {
        return Err(PairingCatchUpStoreError::QuotaExceeded);
    }
    let mut usage = TableUsage::default();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let _: [u8; AccountId::BYTE_LEN] = key
            .value()
            .try_into()
            .map_err(|_| PairingCatchUpStoreError::Corrupt("pairing catch-up key is invalid"))?;
        decode_value(value.value())?;
        usage.rows += 1;
        usage.bytes = usage
            .bytes
            .checked_add(value.value().len())
            .filter(|bytes| *bytes <= MAX_PAIRING_CATCH_UP_BYTES_TOTAL)
            .ok_or(PairingCatchUpStoreError::QuotaExceeded)?;
    }
    Ok(usage)
}

pub(crate) fn audit_pairing_catch_up(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::PAIRING_CATCH_UP)
        .map_err(StoreError::from)?;
    let result = (|| {
        audit_table(&table)?;
        for entry in table.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let account_bytes: [u8; AccountId::BYTE_LEN] =
                key.value().try_into().map_err(|_| {
                    PairingCatchUpStoreError::Corrupt("pairing catch-up key is invalid")
                })?;
            let account_id = AccountId::from_bytes(account_bytes);
            let evidence = decode_value(value.value())?;
            if evidence.request.unsigned.account_id != account_id {
                return Err(PairingCatchUpStoreError::Corrupt(
                    "pairing catch-up account key mismatches evidence",
                ));
            }
            let bootstrap = bootstrap_snapshot_in_read(&read, account_id)?
                .ok_or(PairingCatchUpStoreError::BootstrapMissing)?;
            let trusted = trusted_snapshot_in_read(&read, account_id)?;
            match bootstrap.stage {
                PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable => {
                    let current_manifest = current_manifest_in_read(&read, account_id)?;
                    if !trusted.iter().any(|manifest| manifest == &current_manifest) {
                        return Err(PairingCatchUpStoreError::AuthorityMismatch);
                    }
                    validate_evidence(&evidence, &bootstrap, &current_manifest)?;
                }
                PairingBootstrapStage::Ready => {
                    let ready = bootstrap
                        .ready
                        .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
                    let ready_manifest = trusted
                        .iter()
                        .find(|manifest| manifest.manifest_id == ready.ready_manifest_id)
                        .ok_or(PairingCatchUpStoreError::AuthorityMismatch)?;
                    let prepared = validate_evidence(&evidence, &bootstrap, ready_manifest)?;
                    validate_retained_peer_governance_targets_in_read(
                        &read,
                        account_id,
                        prepared.catalog.peer_governance_summaries.as_slice(),
                    )?;
                    validate_catalog_manifests_in_read(
                        &read,
                        prepared.catalog.manifest_refs.as_slice(),
                    )?;
                    validate_catalog_hub_cards_in_read(
                        &read,
                        prepared.catalog.peer_governance_summaries.as_slice(),
                        &prepared.hub_cards,
                    )?;
                    let current_manifest = current_manifest_in_read(&read, account_id)?;
                    match ready.writer_authority {
                        PairingWriterAuthority::Enabled(manifest_id) => {
                            if current_manifest.manifest_id != manifest_id {
                                return Err(PairingCatchUpStoreError::AuthorityMismatch);
                            }
                            let ready_writer = active_device(
                                ready_manifest,
                                ready.writer_device_id,
                                ready.writer_device_generation,
                            )?;
                            let current_writer = active_device(
                                &current_manifest,
                                ready.writer_device_id,
                                ready.writer_device_generation,
                            )?;
                            if ready_writer.signing_public_key != current_writer.signing_public_key
                                || ready_writer.encryption_public_key
                                    != current_writer.encryption_public_key
                            {
                                return Err(PairingCatchUpStoreError::AuthorityMismatch);
                            }
                        }
                        PairingWriterAuthority::Disabled => {
                            if current_manifest
                                .id_body
                                .active_devices
                                .as_slice()
                                .iter()
                                .any(|device| {
                                    device.device_id == ready.writer_device_id
                                        && device.device_generation
                                            == ready.writer_device_generation
                                })
                            {
                                return Err(PairingCatchUpStoreError::AuthorityMismatch);
                            }
                        }
                    }
                    let catalog_id = derive_catalog_id(&prepared.catalog)
                        .map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?;
                    let requester = &prepared.requester_binding.unsigned;
                    let responder = &prepared.responder_binding.unsigned;
                    if ready.catalog_id != catalog_id
                        || ready.writer_device_id != requester.device_id
                        || ready.writer_device_generation != requester.device_generation
                        || ready.responder_device_id != responder.device_id
                        || ready.responder_device_generation != responder.device_generation
                    {
                        return Err(PairingCatchUpStoreError::CheckpointMismatch);
                    }
                    if let Some(checkpoint) = checkpoint_in_read(&read, account_id)?
                        && checkpoint.snapshot.view_id == ready.checkpoint_id
                    {
                        let historical =
                            validate_ready_checkpoint(&checkpoint, ready_manifest, &prepared)?;
                        if !ready_evidence_matches(ready, historical) {
                            return Err(PairingCatchUpStoreError::CheckpointMismatch);
                        }
                    }
                }
            }
        }
        let bootstraps = read
            .open_table(schema::PAIRING_BOOTSTRAPS)
            .map_err(StoreError::from)?;
        for entry in bootstraps.iter().map_err(StoreError::from)? {
            let (key, _) = entry.map_err(StoreError::from)?;
            let account_bytes: [u8; AccountId::BYTE_LEN] =
                key.value().try_into().map_err(|_| {
                    PairingCatchUpStoreError::Corrupt("pairing bootstrap key is invalid")
                })?;
            let account_id = AccountId::from_bytes(account_bytes);
            let bootstrap = bootstrap_snapshot_in_read(&read, account_id)?
                .ok_or(PairingCatchUpStoreError::BootstrapMissing)?;
            if matches!(
                bootstrap.stage,
                PairingBootstrapStage::Ready | PairingBootstrapStage::HistoryUnavailable
            ) && table
                .get(account_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .is_none()
            {
                return Err(PairingCatchUpStoreError::EvidenceMissing);
            }
        }
        Ok(())
    })();
    result.map_err(|error| match error {
        PairingCatchUpStoreError::Store(error) => error,
        _ => StoreError::Corrupt("pairing catch-up startup audit failed"),
    })
}

pub(crate) fn relationship_catalog_in_read(
    read: &redb::ReadTransaction,
) -> Result<BTreeMap<(AccountId, DocumentId), RelationshipDocumentIdBody>, PairingCatchUpStoreError>
{
    let table = read
        .open_table(schema::PAIRING_CATCH_UP)
        .map_err(StoreError::from)?;
    let mut relationships = BTreeMap::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let account_id =
            AccountId::from_bytes(key.value().try_into().map_err(|_| {
                PairingCatchUpStoreError::Corrupt("pairing catch-up key is invalid")
            })?);
        let evidence = decode_value(value.value())?;
        let bootstrap = bootstrap_snapshot_in_read(read, account_id)?
            .ok_or(PairingCatchUpStoreError::BootstrapMissing)?;
        let trusted = trusted_snapshot_in_read(read, account_id)?;
        let manifest = match bootstrap.stage {
            PairingBootstrapStage::CatchingUp | PairingBootstrapStage::HistoryUnavailable => {
                let manifest = current_manifest_in_read(read, account_id)?;
                if !trusted.iter().any(|candidate| candidate == &manifest) {
                    return Err(PairingCatchUpStoreError::AuthorityMismatch);
                }
                manifest
            }
            PairingBootstrapStage::Ready => {
                let ready = bootstrap
                    .ready
                    .ok_or(PairingCatchUpStoreError::CheckpointMismatch)?;
                trusted
                    .into_iter()
                    .find(|manifest| manifest.manifest_id == ready.ready_manifest_id)
                    .ok_or(PairingCatchUpStoreError::AuthorityMismatch)?
            }
        };
        let prepared = validate_evidence(&evidence, &bootstrap, &manifest)?;
        for catalog_entry in prepared.catalog.entries.as_slice() {
            let Some(descriptor) = catalog_entry.descriptor.relationship.as_ref() else {
                continue;
            };
            if descriptor.owner_account != account_id
                || relationships
                    .insert((account_id, catalog_entry.document_id), descriptor.clone())
                    .is_some()
            {
                return Err(PairingCatchUpStoreError::InvalidEvidence);
            }
        }
    }
    Ok(relationships)
}

fn ready_evidence_matches(current: PairingReadyState, historical: PairingReadyState) -> bool {
    current.catalog_id == historical.catalog_id
        && current.ready_manifest_id == historical.ready_manifest_id
        && current.checkpoint_id == historical.checkpoint_id
        && current.writer_device_id == historical.writer_device_id
        && current.writer_device_generation == historical.writer_device_generation
        && current.responder_device_id == historical.responder_device_id
        && current.responder_device_generation == historical.responder_device_generation
}

fn checkpoint_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Option<AccountViewCheckpoint>, PairingCatchUpStoreError> {
    read.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| {
            decode_canonical_body::<AccountViewCheckpoint>(value.value())
                .map_err(|_| PairingCatchUpStoreError::CheckpointMismatch)
        })
        .transpose()
}

fn encode_value(evidence: &PairingCatchUpEvidence) -> Result<Vec<u8>, PairingCatchUpStoreError> {
    let body =
        postcard::to_allocvec(evidence).map_err(|_| PairingCatchUpStoreError::InvalidEvidence)?;
    if body.len() > MAX_PAIRING_CATCH_UP_BYTES {
        return Err(PairingCatchUpStoreError::QuotaExceeded);
    }
    let length = u32::try_from(body.len()).map_err(|_| PairingCatchUpStoreError::QuotaExceeded)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + body.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

fn decode_value(encoded: &[u8]) -> Result<PairingCatchUpEvidence, PairingCatchUpStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES
        || encoded.len() > VALUE_HEADER_BYTES + MAX_PAIRING_CATCH_UP_BYTES
    {
        return Err(PairingCatchUpStoreError::Corrupt(
            "pairing catch-up value length is invalid",
        ));
    }
    let version = u16::from_be_bytes(encoded[0..2].try_into().expect("fixed version"));
    let length = u32::from_be_bytes(encoded[2..6].try_into().expect("fixed length")) as usize;
    if version != VALUE_VERSION || VALUE_HEADER_BYTES + length != encoded.len() {
        return Err(PairingCatchUpStoreError::Corrupt(
            "pairing catch-up value layout is invalid",
        ));
    }
    let evidence =
        postcard::from_bytes::<PairingCatchUpEvidence>(&encoded[VALUE_HEADER_BYTES..])
            .map_err(|_| PairingCatchUpStoreError::Corrupt("pairing catch-up body is invalid"))?;
    if encode_value(&evidence)
        .map_err(|_| PairingCatchUpStoreError::Corrupt("pairing catch-up body is invalid"))?
        != encoded
    {
        return Err(PairingCatchUpStoreError::Corrupt(
            "pairing catch-up body is not canonical",
        ));
    }
    Ok(evidence)
}

fn configure_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum PairingCatchUpStoreError {
    #[error("pairing catch-up evidence is invalid")]
    InvalidEvidence,
    #[error("pairing catch-up catalog pagination is invalid")]
    InvalidPagination,
    #[error("pairing catch-up catalog omits a bootstrap document hint")]
    IncompleteDocumentCatalog,
    #[error("pairing catch-up authority does not match the installed bootstrap")]
    AuthorityMismatch,
    #[error("pairing bootstrap is missing")]
    BootstrapMissing,
    #[error("pairing catch-up evidence is missing")]
    EvidenceMissing,
    #[error("pairing catch-up does not match the trusted rebuilt checkpoint")]
    CheckpointMismatch,
    #[error("pairing writer is already ready")]
    WriterAlreadyReady,
    #[error("pairing catch-up storage quota is exceeded")]
    QuotaExceeded,
    #[error("pairing catch-up storage is corrupt: {0}")]
    Corrupt(&'static str),
    #[error(transparent)]
    Bootstrap(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    CompleteGovernance(#[from] CompleteGovernanceError),
    #[error(transparent)]
    GovernanceManifest(#[from] ManifestError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    HubCard(#[from] crate::HubCardStoreError),
    #[error(transparent)]
    PeerGovernance(Box<crate::PeerGovernanceStoreError>),
    #[error(transparent)]
    Relationship(#[from] crate::RelationshipStoreError),
    #[error(transparent)]
    TransportBinding(#[from] TransportBindingStoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<crate::PeerGovernanceStoreError> for PairingCatchUpStoreError {
    fn from(error: crate::PeerGovernanceStoreError) -> Self {
        Self::PeerGovernance(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::GovernanceRefs,
        ids::{IrohEndpointId, MailboxInboxId, PeerGovernanceEvidenceSetHash},
        manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};

    use super::*;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            self.0 = self.0.wrapping_add(1);
            destination.fill(self.0);
            Ok(())
        }
    }

    #[test]
    fn ready_target_must_match_derived_peer_manifest_and_heads() {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(50)).unwrap();
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([51; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([52; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let manifest =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
        let mut summary = PeerGovernanceSummary {
            version: WireVersion::new(),
            peer_account: root.account_id(),
            target_manifest_id: Some(manifest.manifest_id),
            target_governance_op_ids: manifest.id_body.governance_heads,
            evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([53; 32]),
            record_count: 1,
            canonical_bytes: 1,
        };
        validate_peer_governance_target(&summary, std::slice::from_ref(&authorization)).unwrap();

        summary.target_manifest_id = Some(hub_core::ids::ManifestId::from_bytes([54; 32]));
        assert!(matches!(
            validate_peer_governance_target(&summary, &[authorization]),
            Err(PairingCatchUpStoreError::CheckpointMismatch)
        ));
    }

    #[test]
    fn retained_ready_target_survives_later_peer_governance() {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let first = DeviceKeyBundle::generate(1, &mut PatternEntropy(60)).unwrap();
        let first_binding = first
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: first.device_id(),
                device_generation: first.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([61; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let first_authorization = root
            .authorize_device(
                &first,
                first_binding,
                MailboxInboxId::from_bytes([62; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let first_manifest = validate_complete_governance(
            root.account_id(),
            std::slice::from_ref(&first_authorization),
        )
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
        let local_account = AccountId::from_bytes([63; 32]);
        let first_map = [(
            first_authorization.unsigned.governance_op_id,
            first_authorization.clone(),
        )]
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let frontier =
            build_frontier(local_account, root.account_id(), 1, false, &first_map).unwrap();
        let summary = PeerGovernanceSummary {
            version: WireVersion::new(),
            peer_account: root.account_id(),
            target_manifest_id: Some(first_manifest.manifest_id),
            target_governance_op_ids: first_manifest.id_body.governance_heads,
            evidence_set_hash: frontier.evidence_set_hash,
            record_count: frontier.record_count,
            canonical_bytes: frontier.canonical_bytes,
        };

        let second = DeviceKeyBundle::generate(1, &mut PatternEntropy(70)).unwrap();
        let second_binding = second
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: second.device_id(),
                device_generation: second.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([71; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let second_authorization = root
            .authorize_device(
                &second,
                second_binding,
                MailboxInboxId::from_bytes([62; 32]),
                GovernanceRefs::new(vec![first_authorization.unsigned.governance_op_id]).unwrap(),
                1,
            )
            .unwrap();
        let advanced = vec![first_authorization, second_authorization];

        validate_retained_peer_governance_target(local_account, &summary, &advanced).unwrap();
        assert!(matches!(
            validate_peer_governance_target(&summary, &advanced),
            Err(PairingCatchUpStoreError::CheckpointMismatch)
        ));
    }
}
