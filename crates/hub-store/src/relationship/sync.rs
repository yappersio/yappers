use std::collections::BTreeMap;

use hub_core::{
    ids::{RelationshipEventId, RelationshipFreezeEvidenceId},
    peer_governance::PeerGovernanceFrontierV1,
    relationship_publication::{RelationshipDocumentRecordKindV1, RelationshipDocumentRecordV1},
};
use hub_viewbase::{RelationshipDocument, RelationshipLaneReduction};
use redb::ReadableTable;

use crate::{
    DocumentStoreError, PeerCommitAuthority, PeerSyncStateSnapshot, PeerSyncStateUpdate,
    RelationshipDocumentDescriptor, RelationshipDocumentSnapshot, StoreError,
    documents::{
        load_relationship_document_in_write, persist_prepared_peer_states_in_transaction,
        prepare_relationship_peer_merge_in_transaction,
        replace_relationship_document_in_transaction,
    },
    schema,
};

use super::{
    RelationshipRepository, RelationshipStoreError, keys, quarantine,
    repository::{
        append_verified_lane_in_write, durable_write, persist_usage, read_account_usage,
        read_directory_usage,
    },
    reservation,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncedRelationshipCommit {
    pub document: RelationshipDocumentSnapshot,
    pub peer_state: PeerSyncStateSnapshot,
}

impl RelationshipRepository<'_> {
    #[allow(clippy::too_many_arguments)]
    pub fn commit_synced_document(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        expected_peer_frontier: Option<&PeerGovernanceFrontierV1>,
        candidate: &mut RelationshipDocument,
        reductions: &[RelationshipLaneReduction],
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
        if candidate.descriptor() != &descriptor.id_body || reductions.is_empty() {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        let records = candidate.records()?;
        validate_reduction_coverage(&descriptor.id_body, &records, reductions)?;
        let candidate_metrics = candidate.metrics();
        let candidate_snapshot = candidate.save()?;

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let peer_states = prepare_relationship_peer_merge_in_transaction(
            &write,
            descriptor,
            expected_authority,
            peer_update,
        )?;
        let current_peer_frontier = crate::peer_governance::frontier_in_write(
            &write,
            descriptor.account_id(),
            descriptor.id_body.peer_account,
        )
        .map_err(|_| RelationshipStoreError::PeerGovernanceUnavailable)?;
        if current_peer_frontier.as_ref() != expected_peer_frontier {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        let baseline = load_relationship_document_in_write(&write, descriptor)?;
        if baseline.as_ref().map(|snapshot| snapshot.revision) != expected_revision {
            return Err(DocumentStoreError::DocumentConflict {
                expected: expected_revision,
                actual: baseline.as_ref().map(|snapshot| snapshot.revision),
            }
            .into());
        }
        let previous_change_count = if let Some(snapshot) = baseline.as_ref() {
            let mut previous =
                RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)?;
            if !records_are_subset(&previous.records()?, &records)? {
                return Err(RelationshipStoreError::InvalidDocumentPublication);
            }
            previous.metrics().change_count
        } else {
            0
        };
        quarantine::ensure_empty_frontier(&write, descriptor.account_id())?;
        let frontier = quarantine::validate_frontier_in_write(&write, descriptor.account_id())?;
        for reduction in reductions {
            append_verified_lane_in_write(&write, descriptor.account_id(), reduction)?;
        }
        let document = replace_relationship_document_in_transaction(
            &write,
            descriptor,
            expected_revision,
            &candidate_snapshot.heads,
            &candidate_snapshot.bytes,
        )?;
        let reservation_key =
            keys::reservation_key(descriptor.account_id(), descriptor.document_id);
        let mut reservation = write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?
            .get(reservation_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| reservation::decode(value.value()))
            .transpose()?
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        if reservation.publication_gate_count != 0 || reservation.hold.is_some() {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        let materialized = reservation.materialize()?;
        let mut account_usage = read_account_usage(&write, descriptor.account_id())?;
        let mut directory_usage = read_directory_usage(&write)?;
        apply_document_usage(
            &mut account_usage,
            &mut directory_usage,
            previous_change_count,
            candidate_metrics.change_count,
            baseline.as_ref().map_or(0, |snapshot| snapshot.bytes.len()),
            document.bytes.len(),
            materialized,
        )?;
        write
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
            .map_err(StoreError::from)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&reservation)?.as_slice(),
            )
            .map_err(StoreError::from)?;
        quarantine::advance_frontier(&write, frontier)?;
        persist_usage(&write, &account_usage, &directory_usage)?;
        persist_prepared_peer_states_in_transaction(
            &write,
            descriptor.account_id(),
            descriptor.document_id,
            &peer_states,
        )?;
        crate::account_view_v2::invalidate_in_write(&write, descriptor.account_id())?;
        write.commit().map_err(StoreError::from)?;
        let peer_state = peer_states
            .into_iter()
            .find(|state| state.key == peer_update.key)
            .ok_or(RelationshipStoreError::Corrupt(
                "synced relationship commit omitted peer state",
            ))?;
        Ok(SyncedRelationshipCommit {
            document,
            peer_state,
        })
    }
}

fn validate_reduction_coverage(
    descriptor: &hub_core::document_v2::RelationshipDocumentIdBodyV1,
    records: &[RelationshipDocumentRecordV1],
    reductions: &[RelationshipLaneReduction],
) -> Result<(), RelationshipStoreError> {
    let actual = index_records(records)?;
    let mut expected_records = Vec::new();
    let mut previous_selector = None;
    for reduction in reductions {
        let selector = reduction.selector();
        if previous_selector.is_some_and(|previous| previous >= selector)
            || reduction.overflow_witness().is_some()
            || !pair_matches(
                descriptor.owner_account,
                descriptor.peer_account,
                selector.event_account,
                selector.peer_account,
            )
        {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
        previous_selector = Some(selector);
        for event in reduction.verified_events() {
            expected_records.push(
                RelationshipDocumentRecordV1::relationship_event(event)
                    .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
            );
        }
        for opening in reduction.verified_freeze_openings() {
            expected_records.push(
                RelationshipDocumentRecordV1::freeze_opening(descriptor, opening)
                    .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?,
            );
        }
    }
    if actual != index_records(&expected_records)? {
        return Err(RelationshipStoreError::InvalidDocumentPublication);
    }
    Ok(())
}

type IndexedRecords = (
    BTreeMap<RelationshipEventId, RelationshipDocumentRecordV1>,
    BTreeMap<RelationshipFreezeEvidenceId, RelationshipDocumentRecordV1>,
);

fn index_records(
    records: &[RelationshipDocumentRecordV1],
) -> Result<IndexedRecords, RelationshipStoreError> {
    let mut events = BTreeMap::new();
    let mut freezes = BTreeMap::new();
    for record in records {
        if record.record_kind == RelationshipDocumentRecordKindV1::RELATIONSHIP_EVENT {
            let id = record
                .event_id
                .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
            if events.insert(id, record.clone()).is_some() {
                return Err(RelationshipStoreError::InvalidDocumentPublication);
            }
        } else if record.record_kind == RelationshipDocumentRecordKindV1::FREEZE_OPENING {
            let id = record
                .freeze_evidence_id
                .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
            if freezes.insert(id, record.clone()).is_some() {
                return Err(RelationshipStoreError::InvalidDocumentPublication);
            }
        } else {
            return Err(RelationshipStoreError::InvalidDocumentPublication);
        }
    }
    Ok((events, freezes))
}

fn records_are_subset(
    previous: &[RelationshipDocumentRecordV1],
    next: &[RelationshipDocumentRecordV1],
) -> Result<bool, RelationshipStoreError> {
    let (previous_events, previous_freezes) = index_records(previous)?;
    let (next_events, next_freezes) = index_records(next)?;
    Ok(previous_events
        .iter()
        .all(|(id, record)| next_events.get(id) == Some(record))
        && previous_freezes
            .iter()
            .all(|(id, record)| next_freezes.get(id) == Some(record)))
}

fn pair_matches(
    owner: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    event_account: hub_core::ids::AccountId,
    event_peer: hub_core::ids::AccountId,
) -> bool {
    (event_account == owner && event_peer == peer) || (event_account == peer && event_peer == owner)
}

#[allow(clippy::too_many_arguments)]
fn apply_document_usage(
    account: &mut crate::v12_usage::RelationshipUsageV1,
    directory: &mut crate::v12_usage::RelationshipDirectoryUsageV1,
    previous_records: usize,
    next_records: usize,
    previous_bytes: usize,
    next_bytes: usize,
    materialized: bool,
) -> Result<(), RelationshipStoreError> {
    let record_delta = next_records
        .checked_sub(previous_records)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    let record_delta =
        u64::try_from(record_delta).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    let previous_bytes =
        u64::try_from(previous_bytes).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    let next_bytes =
        u64::try_from(next_bytes).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    account.record_count = account
        .record_count
        .checked_add(record_delta)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.record_count = directory
        .record_count
        .checked_add(record_delta)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    if materialized {
        account.materialized_document_count = account
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
        directory.materialized_document_count = directory
            .materialized_document_count
            .checked_add(1)
            .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    }
    account.saved_document_bytes = account
        .saved_document_bytes
        .checked_sub(previous_bytes)
        .and_then(|bytes| bytes.checked_add(next_bytes))
        .filter(|bytes| *bytes <= super::MAX_RELATIONSHIP_SAVED_BYTES_PER_ACCOUNT)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.saved_document_bytes = directory
        .saved_document_bytes
        .checked_sub(previous_bytes)
        .and_then(|bytes| bytes.checked_add(next_bytes))
        .filter(|bytes| *bytes <= super::MAX_RELATIONSHIP_SAVED_BYTES_PER_DIRECTORY)
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    Ok(())
}
