use std::collections::BTreeMap;

use hub_core::{
    ids::{RelationshipEventId, RelationshipFreezeEvidenceId},
    peer_governance::PeerGovernanceFrontier,
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
};
use hub_viewbase::{RelationshipDocument, RelationshipLaneReduction};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    AccountViewRelationshipReservation, DocumentStoreError, PeerCommitAuthority,
    PeerSyncStateSnapshot, PeerSyncStateUpdate, RelationshipDocumentDescriptor,
    RelationshipDocumentSnapshot,
    documents::{
        load_relationship_document_in_write, persist_prepared_peer_states_in_transaction,
        prepare_relationship_peer_merge_in_transaction,
        replace_relationship_document_in_transaction,
    },
    schema,
};

use super::{
    RelationshipRepository, RelationshipStoreError, keys,
    repository::{
        append_verified_lane_in_write, persist_peer_usage, read_account_usage, read_directory_usage,
    },
    reservation,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncedRelationshipCommit {
    pub document: RelationshipDocumentSnapshot,
    pub peer_state: PeerSyncStateSnapshot,
    pub document_changed: bool,
}

impl RelationshipRepository<'_> {
    /// Reserves every relationship of `account_id` a sibling's catalog names that this device
    /// holds none of yet, in one durable write (R-SYNC-6,
    /// `reservation::reserve_sibling_catalog_in_write`).
    pub fn reserve_sibling_catalog(
        &self,
        account_id: hub_core::ids::AccountId,
        entries: &[hub_core::device_catalog::CatalogEntry],
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        reservation::reserve_sibling_catalog_in_write(&write, account_id, entries, None)?;
        write.commit()?;
        Ok(())
    }

    pub fn prepare_sync_usage_guard(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<(Vec<u8>, Vec<u8>), RelationshipStoreError> {
        let read = self.store.database().begin_read()?;
        let account = read
            .open_table(schema::RELATIONSHIP_USAGE)?
            .get(account_id.as_bytes().as_slice())?
            .map(|value| value.value().to_vec())
            .unwrap_or(crate::repository_usage::encode_relationship_usage(
                &crate::repository_usage::RelationshipUsage::zero(account_id),
            )?);
        crate::repository_usage::decode_relationship_usage(&account)?;
        let directory = read
            .open_table(schema::RELATIONSHIP_DIRECTORY_USAGE)?
            .get(crate::repository_usage::DIRECTORY_USAGE_KEY.as_slice())?
            .map(|value| value.value().to_vec())
            .ok_or(RelationshipStoreError::Corrupt(
                "relationship directory usage is missing",
            ))?;
        crate::repository_usage::decode_relationship_directory_usage(&directory)?;
        Ok((account, directory))
    }

    pub fn reserve_sibling_catalog_with_growth_admission(
        &self,
        account: hub_core::ids::AccountId,
        entries: &[hub_core::device_catalog::CatalogEntry],
        admission: &super::PreparedRelationshipCatalogGrowthAdmission,
    ) -> Result<(), RelationshipStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        reservation::reserve_sibling_catalog_in_write(&write, account, entries, Some(admission))?;
        write.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn commit_synced_document(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        expected_peer_frontier: Option<&PeerGovernanceFrontier>,
        expected_reservation: Option<&AccountViewRelationshipReservation>,
        expected_usage: &(Vec<u8>, Vec<u8>),
        candidate: &mut RelationshipDocument,
        reductions: &[RelationshipLaneReduction],
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
        self.commit_synced_document_with_growth_admission(
            descriptor,
            expected_revision,
            expected_authority,
            expected_peer_frontier,
            expected_reservation,
            expected_usage,
            candidate,
            reductions,
            peer_update,
            None,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "One CAS commit checks captured authority, quarantine, reservation, usage and peer sync frontiers."
    )]
    pub fn commit_synced_document_with_growth_admission(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        expected_peer_frontier: Option<&PeerGovernanceFrontier>,
        expected_reservation: Option<&AccountViewRelationshipReservation>,
        expected_usage: &(Vec<u8>, Vec<u8>),
        candidate: &mut RelationshipDocument,
        reductions: &[RelationshipLaneReduction],
        peer_update: &PeerSyncStateUpdate,
        admission: Option<&super::PreparedRelationshipGrowthAdmission>,
    ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
        let (document, peer_state, document_changed) = self.commit_document(
            descriptor,
            expected_revision,
            expected_authority,
            expected_peer_frontier,
            expected_reservation,
            expected_usage,
            candidate,
            reductions,
            Some(peer_update),
            admission,
            true,
        )?;
        Ok(SyncedRelationshipCommit {
            document,
            peer_state: peer_state.ok_or(RelationshipStoreError::Corrupt(
                "synced relationship commit omitted peer state",
            ))?,
            document_changed,
        })
    }

    /// Test-support fixture building: [`Self::commit_synced_document`] without the growth-rate
    /// gate, so a fixture can hold thousands of real signed relationship records. Every record,
    /// reduction, authority and CAS check still runs.
    #[cfg(any(test, feature = "test-support"))]
    #[allow(clippy::too_many_arguments)]
    pub fn commit_synced_document_for_fixture(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        expected_peer_frontier: Option<&PeerGovernanceFrontier>,
        expected_reservation: Option<&AccountViewRelationshipReservation>,
        expected_usage: &(Vec<u8>, Vec<u8>),
        candidate: &mut RelationshipDocument,
        reductions: &[RelationshipLaneReduction],
        peer_update: &PeerSyncStateUpdate,
    ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
        let (document, peer_state, document_changed) = self.commit_document(
            descriptor,
            expected_revision,
            expected_authority,
            expected_peer_frontier,
            expected_reservation,
            expected_usage,
            candidate,
            reductions,
            Some(peer_update),
            None,
            false,
        )?;
        Ok(SyncedRelationshipCommit {
            document,
            peer_state: peer_state.ok_or(RelationshipStoreError::Corrupt(
                "synced relationship commit omitted peer state",
            ))?,
            document_changed,
        })
    }

    /// Test round #32: commits a friend's copy of this account's own older relationship
    /// events, verified exactly as a sibling's, with no device-sync peer state.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_adopted_history(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        expected_peer_frontier: Option<&PeerGovernanceFrontier>,
        expected_reservation: Option<&AccountViewRelationshipReservation>,
        expected_usage: &(Vec<u8>, Vec<u8>),
        candidate: &mut RelationshipDocument,
        reductions: &[RelationshipLaneReduction],
        admission: &super::PreparedRelationshipGrowthAdmission,
    ) -> Result<RelationshipDocumentSnapshot, RelationshipStoreError> {
        self.commit_document(
            descriptor,
            expected_revision,
            expected_authority,
            expected_peer_frontier,
            expected_reservation,
            expected_usage,
            candidate,
            reductions,
            None,
            Some(admission),
            true,
        )
        .map(|(document, _, _)| document)
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn commit_document(
        &self,
        descriptor: &RelationshipDocumentDescriptor,
        expected_revision: Option<u64>,
        expected_authority: &PeerCommitAuthority,
        expected_peer_frontier: Option<&PeerGovernanceFrontier>,
        expected_reservation: Option<&AccountViewRelationshipReservation>,
        expected_usage: &(Vec<u8>, Vec<u8>),
        candidate: &mut RelationshipDocument,
        reductions: &[RelationshipLaneReduction],
        peer_update: Option<&PeerSyncStateUpdate>,
        admission: Option<&super::PreparedRelationshipGrowthAdmission>,
        enforce_growth: bool,
    ) -> Result<
        (
            RelationshipDocumentSnapshot,
            Option<PeerSyncStateSnapshot>,
            bool,
        ),
        RelationshipStoreError,
    > {
        if candidate.descriptor() != &descriptor.id_body {
            return Err(RelationshipStoreError::SyncedDocumentRejected(
                "descriptor or reductions missing",
            ));
        }
        // A stranger's pending pair restarts at its latest request on every device, so an older
        // request a sibling still holds, or one arriving late, never comes back.
        candidate.restart_pending_inbound()?;
        // L11: a retired incarnation's records -- a lagging sibling's copy, a replay, an old
        // backup -- are dropped before anything of them is stored.
        let retired = {
            let read = self.store.database().begin_read()?;
            super::retired_set::peer_set_in(
                &read.open_table(schema::RELATIONSHIP_RETIRED_INCARNATIONS)?,
                descriptor.account_id(),
                descriptor.id_body.peer_account,
            )?
        };
        let is_retired = |record: &RelationshipDocumentRecord| {
            super::retired_set::record_incarnation(record)
                .is_some_and(|incarnation| retired.contains(&incarnation))
        };
        if candidate.records()?.iter().any(is_retired) {
            *candidate = candidate.retain_records(|record| !is_retired(record))?;
        }
        let kept_reductions: Vec<RelationshipLaneReduction>;
        let reductions = if reductions
            .iter()
            .any(|reduction| retired.contains(&reduction.selector().incarnation))
        {
            kept_reductions = reductions
                .iter()
                .filter(|reduction| !retired.contains(&reduction.selector().incarnation))
                .cloned()
                .collect();
            kept_reductions.as_slice()
        } else {
            reductions
        };
        let records = candidate.records()?;
        if records.is_empty() {
            return Err(RelationshipStoreError::SyncedDocumentRejected(
                if retired.is_empty() {
                    "empty relationship document"
                } else {
                    "relationship document of retired incarnations only"
                },
            ));
        }
        let candidate_metrics = candidate.metrics();
        let candidate_snapshot = candidate.save()?;

        let write = crate::durable_write(&self.store.database())?;
        // L11: the retired set the records were filtered by is still this write's, so a RETIRE
        // folded since (which may delete nothing here) never lets its incarnation back in.
        if super::retired_set::peer_set_in_write(
            &write,
            descriptor.account_id(),
            descriptor.id_body.peer_account,
        )? != retired
        {
            return Err(RelationshipStoreError::PublicationCasConflict);
        }
        let checked_admission = admission
            .map(|proof| {
                super::admission::check_in_write(
                    &write,
                    proof,
                    descriptor.account_id(),
                    descriptor.id_body.peer_account,
                )
            })
            .transpose()?;
        let peer_states = match peer_update {
            Some(update) => prepare_relationship_peer_merge_in_transaction(
                &write,
                descriptor,
                expected_authority,
                update,
            )?,
            None => {
                if !expected_authority.matches_in_write(&write, descriptor.account_id())? {
                    return Err(RelationshipStoreError::PublicationCasConflict);
                }
                Vec::new()
            }
        };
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
        let mut previous_nodes = super::request_nodes::Usage::default();
        let mut previous_records = Vec::new();
        let previous_change_count = if let Some(snapshot) = baseline.as_ref() {
            let mut previous = RelationshipDocument::load_at(
                descriptor.id_body.clone(),
                &snapshot.heads,
                &snapshot.bytes,
            )?;
            previous_records = previous.records()?;
            previous_nodes = super::request_nodes::usage(&previous_records)?;
            let restarted = pending_inbound_only(&descriptor.id_body, &previous_records)
                && pending_inbound_only(&descriptor.id_body, &records);
            if !restarted && !records_are_subset(&previous_records, &records)? {
                return Err(RelationshipStoreError::SyncedDocumentRejected(
                    "records drop baseline records",
                ));
            }
            previous.metrics().change_count
        } else {
            0
        };
        validate_reduction_coverage(&descriptor.id_body, &previous_records, &records, reductions)?;
        let document_changed = baseline.as_ref().is_none_or(|snapshot| {
            snapshot.heads != candidate_snapshot.heads || snapshot.bytes != candidate_snapshot.bytes
        });
        if !document_changed {
            let document = baseline.ok_or(RelationshipStoreError::SyncedDocumentRejected(
                "unchanged document has no baseline",
            ))?;
            let expected_reservation =
                expected_reservation.ok_or(RelationshipStoreError::MissingPeerReservation)?;
            let reservation_key =
                keys::reservation_key(descriptor.account_id(), descriptor.document_id);
            let mut reservation = write
                .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
                .get(reservation_key.as_slice())?
                .map(|value| reservation::decode(value.value()))
                .transpose()?
                .ok_or(RelationshipStoreError::MissingPeerReservation)?;
            if reservation.hold.is_some() && reservation.publication_gate_count != 0 {
                return Err(RelationshipStoreError::PeerHeld);
            }
            if reservation.publication_gate_count != 0
                || !reservation.is_materialized()
                || expected_reservation.document_id != descriptor.document_id
                || expected_reservation.descriptor != descriptor.id_body
                || reservation.document_id != expected_reservation.document_id
                || reservation.descriptor != expected_reservation.descriptor
                || !expected_reservation.materialized
                || expected_reservation.publication_gate_count != 0
            {
                return Err(RelationshipStoreError::PublicationCasConflict);
            }
            let account_usage = read_account_usage(&write, descriptor.account_id())?;
            let directory_usage = read_directory_usage(&write)?;
            if crate::repository_usage::encode_relationship_usage(&account_usage)?
                != expected_usage.0
                || crate::repository_usage::encode_relationship_directory_usage(&directory_usage)?
                    != expected_usage.1
            {
                return Err(RelationshipStoreError::PublicationCasConflict);
            }
            let mut validated_account_usage = account_usage.clone();
            let mut validated_directory_usage = directory_usage.clone();
            apply_document_usage(
                &mut validated_account_usage,
                &mut validated_directory_usage,
                previous_change_count,
                candidate_metrics.change_count,
                document.bytes.len(),
                candidate_snapshot.bytes.len(),
                false,
            )?;
            if validated_account_usage != account_usage
                || validated_directory_usage != directory_usage
            {
                return Err(RelationshipStoreError::SyncedDocumentRejected(
                    "unchanged document usage changed",
                ));
            }
            // Never-brick R3: a hold marks a pair whose in-flight publication was ended or
            // dropped. With nothing in flight, a verified sync that finds the document already
            // current has healed it: the hold is released, never kept forever.
            if reservation.release_settled_hold() {
                write
                    .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
                    .insert(
                        reservation_key.as_slice(),
                        reservation::encode(&reservation)?.as_slice(),
                    )?;
                crate::account_evidence::touch_peer_in_write(
                    &write,
                    descriptor.account_id(),
                    descriptor.id_body.peer_account,
                )?;
            }
            persist_prepared_peer_states_in_transaction(
                &write,
                descriptor.account_id(),
                descriptor.document_id,
                &peer_states,
            )?;
            write.commit()?;
            let peer_state = peer_update
                .map(|update| committed_peer_state(peer_states, update))
                .transpose()?;
            return Ok((document, peer_state, false));
        }
        for reduction in reductions {
            if enforce_growth {
                append_verified_lane_in_write(
                    &write,
                    descriptor.account_id(),
                    reduction,
                    checked_admission.as_ref(),
                )?;
            } else {
                #[cfg(any(test, feature = "test-support"))]
                super::repository::append_verified_lane_in_write_for_fixture(
                    &write,
                    descriptor.account_id(),
                    reduction,
                )?;
            }
        }
        super::request_nodes::apply_delta(
            &write,
            descriptor.account_id(),
            descriptor.id_body.peer_account,
            previous_nodes,
            super::request_nodes::usage(&records)?,
        )?;
        super::request_nodes::rows::replace(
            &write,
            descriptor.account_id(),
            descriptor.id_body.peer_account,
            &records,
        )?;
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
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .get(reservation_key.as_slice())?
            .map(|value| reservation::decode(value.value()))
            .transpose()?
            .ok_or(RelationshipStoreError::MissingPeerReservation)?;
        if reservation.publication_gate_count != 0 {
            return Err(if reservation.hold.is_some() {
                RelationshipStoreError::PeerHeld
            } else {
                RelationshipStoreError::PublicationCasConflict
            });
        }
        // Never-brick R3: the verified sync of the pair's document heals what the hold guarded.
        reservation.release_settled_hold();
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
            .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
            .insert(
                reservation_key.as_slice(),
                reservation::encode(&reservation)?.as_slice(),
            )?;
        persist_peer_usage(
            &write,
            &account_usage,
            &directory_usage,
            descriptor.id_body.peer_account,
        )?;
        let mut learned_stranger = false;
        // A stranger's pending pair learned from a sibling takes its own arrival here, so this
        // device's window eviction and 30-day expiry reach it like one it admitted itself: a
        // sibling's forgetting never syncs, and the pair must never outlive it here.
        if let Some(latest) = hub_viewbase::relationship_document::latest_pending_inbound(
            &records,
            &descriptor.id_body,
        ) {
            let (request, _) = hub_core::codec::decode_canonical_body_preserving_unknown::<
                hub_core::mailbox::request::RequestPlain,
            >(latest.value.as_slice())
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
            super::retirement::record_inbound_in_write(
                &write,
                descriptor.account_id(),
                descriptor.id_body.peer_account,
                hub_core::ids::FriendRequestId::from_bytes(request.request_id),
                latest
                    .event_id
                    .ok_or(RelationshipStoreError::InvalidDocumentPublication)?,
                false,
                super::request_nodes::request_source(&request),
            )?;
            learned_stranger = true;
        }
        persist_prepared_peer_states_in_transaction(
            &write,
            descriptor.account_id(),
            descriptor.document_id,
            &peer_states,
        )?;
        // A learned stranger's pair counts in this device's own window: past it, the hot
        // source's newest request goes, by the signed order every device shares, so siblings
        // never hold the union of their windows.
        if learned_stranger
            && super::retirement::inbound_count_in_write(&write, descriptor.account_id())?
                > hub_core::limits::MAX_PENDING_INBOUND_REQUESTS
        {
            super::retirement::evict_newest_pending_in_write(
                &write,
                descriptor.account_id(),
                None,
            )?;
        }
        // ADR 0065 pruning, in the same write: history a sibling brings back is pruned again.
        let document = super::prune::prune_pair_in_write(
            &write,
            descriptor.account_id(),
            descriptor.id_body.peer_account,
        )?
        .unwrap_or(document);
        write.commit()?;
        let peer_state = peer_update
            .map(|update| committed_peer_state(peer_states, update))
            .transpose()?;
        Ok((document, peer_state, true))
    }
}

fn committed_peer_state(
    peer_states: Vec<PeerSyncStateSnapshot>,
    peer_update: &PeerSyncStateUpdate,
) -> Result<PeerSyncStateSnapshot, RelationshipStoreError> {
    peer_states
        .into_iter()
        .find(|state| state.key == peer_update.key)
        .ok_or(RelationshipStoreError::Corrupt(
            "synced relationship commit omitted peer state",
        ))
}

/// Every lane record `records` adds to the stored `baseline` is one a verified reduction names,
/// and every record a reduction names is one `records` carries. A record the baseline already
/// holds passed this gate when it arrived and keeps its verified row, so evidence that moved
/// since -- a frozen or quarantined author lane, a contact's changed authority -- never refuses
/// a commit that adds nothing to that lane (0.0.1 test #80).
fn validate_reduction_coverage(
    descriptor: &hub_core::document::RelationshipDocumentIdBody,
    baseline: &[RelationshipDocumentRecord],
    records: &[RelationshipDocumentRecord],
    reductions: &[RelationshipLaneReduction],
) -> Result<(), RelationshipStoreError> {
    let lane_records = |records: &[RelationshipDocumentRecord]| {
        records
            .iter()
            .filter(|record| record.record_kind != RelationshipDocumentRecordKind::MAILBOX_REQUEST)
            .cloned()
            .collect::<Vec<_>>()
    };
    let actual = index_records(&lane_records(records))?;
    let stored = index_records(&lane_records(baseline))?;
    let mut expected_records = Vec::new();
    let mut previous_selector = None;
    // VB-4: an overflowed lane is denied in reduction, never refused here: its events commit
    // with the union, so siblings converge, and none of them counts.
    let mut overflowed = std::collections::BTreeSet::new();
    for reduction in reductions {
        let selector = reduction.selector();
        if reduction.overflowed() {
            overflowed.insert(selector);
        }
        if previous_selector.is_some_and(|previous| previous >= selector)
            || !pair_matches(
                descriptor.owner_account,
                descriptor.peer_account,
                selector.event_account,
                selector.peer_account,
            )
        {
            return Err(RelationshipStoreError::SyncedDocumentRejected(
                "reduction selector order, overflow or pair",
            ));
        }
        previous_selector = Some(selector);
        for event in reduction.verified_events() {
            expected_records.push(
                RelationshipDocumentRecord::relationship_event(event).map_err(|_| {
                    RelationshipStoreError::SyncedDocumentRejected("reduction event record")
                })?,
            );
        }
        for opening in reduction
            .verified_freeze_openings()
            .iter()
            .chain(reduction.retained_freeze_openings())
        {
            expected_records.push(
                RelationshipDocumentRecord::freeze_opening(descriptor, opening).map_err(|_| {
                    RelationshipStoreError::SyncedDocumentRejected("reduction freeze record")
                })?,
            );
        }
    }
    let expected = index_records(&expected_records)?;
    if !records_within(&expected.0, &actual.0) || !records_within(&expected.1, &actual.1) {
        return Err(RelationshipStoreError::SyncedDocumentRejected(
            "verified reductions name records the document lacks",
        ));
    }
    let mut covered_events = expected.0;
    for (id, record) in &actual.0 {
        if record_selector(record).is_some_and(|selector| overflowed.contains(&selector)) {
            covered_events.insert(*id, record.clone());
        }
    }
    if !added_records_within(&actual.0, &stored.0, &covered_events)
        || !added_records_within(&actual.1, &stored.1, &expected.1)
    {
        return Err(RelationshipStoreError::SyncedDocumentRejected(
            "records not covered by verified reductions",
        ));
    }
    Ok(())
}

/// The lane of a relationship event record.
fn record_selector(
    record: &RelationshipDocumentRecord,
) -> Option<hub_viewbase::RelationshipLaneSelector> {
    if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
        return None;
    }
    let event = hub_core::codec::decode_canonical_body::<
        hub_core::relationship::SignedRelationshipEvent,
    >(record.value.as_slice())
    .ok()?;
    let body = &event.unsigned.id_body;
    Some(hub_viewbase::RelationshipLaneSelector::of_body(body))
}

/// Whether every record of `inner` is in `outer`, byte for byte.
fn records_within<K: Ord>(
    inner: &BTreeMap<K, RelationshipDocumentRecord>,
    outer: &BTreeMap<K, RelationshipDocumentRecord>,
) -> bool {
    inner
        .iter()
        .all(|(id, record)| outer.get(id) == Some(record))
}

/// Whether every record of `actual` that `stored` does not hold byte for byte is in `covered`.
fn added_records_within<K: Ord>(
    actual: &BTreeMap<K, RelationshipDocumentRecord>,
    stored: &BTreeMap<K, RelationshipDocumentRecord>,
    covered: &BTreeMap<K, RelationshipDocumentRecord>,
) -> bool {
    actual
        .iter()
        .filter(|(id, record)| stored.get(*id) != Some(*record))
        .all(|(id, record)| covered.get(id) == Some(record))
}

type IndexedRecords = (
    BTreeMap<RelationshipEventId, RelationshipDocumentRecord>,
    BTreeMap<RelationshipFreezeEvidenceId, RelationshipDocumentRecord>,
);

fn index_records(
    records: &[RelationshipDocumentRecord],
) -> Result<IndexedRecords, RelationshipStoreError> {
    let mut events = BTreeMap::new();
    let mut freezes = BTreeMap::new();
    for record in records {
        if record.record_kind == RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
            || record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST
        {
            let id = record
                .event_id
                .ok_or(RelationshipStoreError::SyncedDocumentRejected(
                    "event record without id",
                ))?;
            if events.insert(id, record.clone()).is_some() {
                return Err(RelationshipStoreError::SyncedDocumentRejected(
                    "duplicate event record",
                ));
            }
        } else if record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING {
            let id =
                record
                    .freeze_evidence_id
                    .ok_or(RelationshipStoreError::SyncedDocumentRejected(
                        "freeze record without id",
                    ))?;
            if freezes.insert(id, record.clone()).is_some() {
                return Err(RelationshipStoreError::SyncedDocumentRejected(
                    "duplicate freeze record",
                ));
            }
        } else {
            return Err(RelationshipStoreError::SyncedDocumentRejected(
                "unknown record kind",
            ));
        }
    }
    Ok((events, freezes))
}

/// Whether `records` hold only a stranger's pending requests. A restart may replace such a
/// stored document with its latest request; a pair with any other history never restarts.
fn pending_inbound_only(
    descriptor: &hub_core::document::RelationshipDocumentIdBody,
    records: &[RelationshipDocumentRecord],
) -> bool {
    hub_viewbase::relationship_document::latest_pending_inbound(records, descriptor).is_some()
}

fn records_are_subset(
    previous: &[RelationshipDocumentRecord],
    next: &[RelationshipDocumentRecord],
) -> Result<bool, RelationshipStoreError> {
    let (previous_events, previous_freezes) = index_records(previous)?;
    let (next_events, next_freezes) = index_records(next)?;
    Ok(records_within(&previous_events, &next_events)
        && records_within(&previous_freezes, &next_freezes))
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
pub(crate) fn apply_document_usage(
    account: &mut crate::repository_usage::RelationshipUsage,
    directory: &mut crate::repository_usage::RelationshipDirectoryUsage,
    previous_records: usize,
    next_records: usize,
    previous_bytes: usize,
    next_bytes: usize,
    materialized: bool,
) -> Result<(), RelationshipStoreError> {
    // Only a restarted stranger pair's document shrinks; callers check every other one keeps
    // its baseline records.
    let previous_records = u64::try_from(previous_records)
        .map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    let next_records =
        u64::try_from(next_records).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    let previous_bytes =
        u64::try_from(previous_bytes).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    let next_bytes =
        u64::try_from(next_bytes).map_err(|_| RelationshipStoreError::DocumentQuotaExceeded)?;
    account.record_count = account
        .record_count
        .checked_sub(previous_records)
        .and_then(|count| count.checked_add(next_records))
        .ok_or(RelationshipStoreError::DocumentQuotaExceeded)?;
    directory.record_count = directory
        .record_count
        .checked_sub(previous_records)
        .and_then(|count| count.checked_add(next_records))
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

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedBytes,
        codec::encode_canonical_body,
        document::RelationshipDocumentIdBody,
        governance::GovernanceRefs,
        ids::{AccountId, FriendRequestId, IrohEndpointId, PeerGovernanceEvidenceSetHash},
        relationship::{
            RelationshipCausalParents, RelationshipContactRemoved, RelationshipEventIdBody,
            RelationshipEventUnsigned, derive_relationship_event_id,
        },
        relationship_publication::RelationshipDocumentRecord,
        wire::{RelationshipEventKind, WireVersion},
    };
    use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
    use hub_viewbase::{
        ManifestCatalog, RelationshipLaneInput, RelationshipLaneReduction,
        RelationshipLaneSelector, reduce_relationship_lane, validate_complete_governance,
    };
    use redb::ReadableTable;

    use super::*;
    use crate::{PeerSyncKey, Store};

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct Fixture {
        _directory: tempfile::TempDir,
        store: Store,
        descriptor: RelationshipDocumentDescriptor,
        authority: PeerCommitAuthority,
        reduction: RelationshipLaneReduction,
        peer_key: PeerSyncKey,
        device: DeviceKeyBundle,
        complete: hub_viewbase::CompleteGovernance,
        manifests: ManifestCatalog,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(Some(directory.path())).unwrap();
            let root = AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(11)).unwrap();
            let account = root.account_id();
            let peer = AccountId::from_bytes([91; 32]);
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([21; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let frontier = store.governance().append(&authorization, &[]).unwrap();
            let complete =
                validate_complete_governance(account, std::slice::from_ref(&authorization))
                    .unwrap();
            let manifest = complete.reduction().manifest.clone().unwrap();
            let mut manifests = ManifestCatalog::new();
            manifests
                .validate_and_insert(&manifest, std::slice::from_ref(&authorization))
                .unwrap();
            let selected = RelationshipContactRemoved {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: FriendRequestId::from_bytes([31; 16]),
                peer_account: peer,
                accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
            };
            let id_body = RelationshipEventIdBody {
                ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                    hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
                    0,
                    None,
                ),
                version: WireVersion::new(),
                account_id: account,
                peer_account: peer,
                author_device_id: device.device_id(),
                author_device_generation: device.generation(),
                author_manifest_id: manifest.manifest_id,
                lane_seq: 1,
                previous_event_id: None,
                causal_parents: RelationshipCausalParents::new(vec![
                    hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
                ])
                .unwrap(),
                created_at_ms: 1,
                event_kind: RelationshipEventKind::CONTACT_REMOVED,
                event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
            };
            let event = device
                .sign_relationship_event(RelationshipEventUnsigned {
                    version: WireVersion::new(),
                    event_id: derive_relationship_event_id(&id_body).unwrap(),
                    id_body,
                })
                .unwrap();
            let selector = RelationshipLaneSelector {
                event_account: account,
                peer_account: peer,
                device_id: device.device_id(),
                device_generation: device.generation(),
                incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            };
            let reduction = reduce_relationship_lane(RelationshipLaneInput {
                selector,
                governance: &complete,
                events: std::slice::from_ref(&event),
                freeze_openings: &[],
                manifests: &manifests,
            })
            .unwrap();
            store
                .relationships()
                .publish_authored_relationship(
                    account,
                    event.unsigned.event_id,
                    &reduction,
                    &[RelationshipDocumentRecord::relationship_event(&event).unwrap()],
                )
                .unwrap();
            let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
                version: WireVersion::new(),
                owner_account: account,
                peer_account: peer,
                generation: 1,
            })
            .unwrap();
            let peer_key = PeerSyncKey::new(
                account,
                descriptor.document_id,
                device.device_id(),
                device.generation(),
            )
            .unwrap();
            Self {
                _directory: directory,
                store,
                descriptor,
                authority: PeerCommitAuthority::new(frontier).unwrap(),
                reduction,
                peer_key,
                device,
                complete,
                manifests,
            }
        }

        /// L11: publishes one more own removal, the first event of its own lane in
        /// `incarnation`.
        fn publish_in(
            &self,
            incarnation: [u8; 32],
        ) -> hub_core::relationship::SignedRelationshipEvent {
            let account = self.descriptor.account_id();
            let peer = self.descriptor.id_body.peer_account;
            let accepted = hub_core::ids::RelationshipEventId::from_bytes([incarnation[0]; 32]);
            let selected = RelationshipContactRemoved {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: FriendRequestId::from_bytes([incarnation[0]; 16]),
                peer_account: peer,
                accepted_event_id: accepted,
            };
            let id_body = RelationshipEventIdBody {
                ext: hub_core::relationship::RelationshipEventIdExtensions::at(
                    hub_core::ids::RelationshipEventId::from_bytes(incarnation),
                    0,
                    None,
                ),
                version: WireVersion::new(),
                account_id: account,
                peer_account: peer,
                author_device_id: self.device.device_id(),
                author_device_generation: self.device.generation(),
                author_manifest_id: self
                    .complete
                    .reduction()
                    .manifest
                    .as_ref()
                    .unwrap()
                    .manifest_id,
                lane_seq: 1,
                previous_event_id: None,
                causal_parents: RelationshipCausalParents::new(vec![accepted]).unwrap(),
                created_at_ms: 2,
                event_kind: RelationshipEventKind::CONTACT_REMOVED,
                event_body: BoundedBytes::new(encode_canonical_body(&selected).unwrap()).unwrap(),
            };
            let event = self
                .device
                .sign_relationship_event(RelationshipEventUnsigned {
                    version: WireVersion::new(),
                    event_id: derive_relationship_event_id(&id_body).unwrap(),
                    id_body,
                })
                .unwrap();
            let reduction = reduce_relationship_lane(RelationshipLaneInput {
                selector: RelationshipLaneSelector::of(&event),
                governance: &self.complete,
                events: std::slice::from_ref(&event),
                freeze_openings: &[],
                manifests: &self.manifests,
            })
            .unwrap();
            self.store
                .relationships()
                .publish_authored_relationship(
                    account,
                    event.unsigned.event_id,
                    &reduction,
                    &[RelationshipDocumentRecord::relationship_event(&event).unwrap()],
                )
                .unwrap();
            event
        }

        /// The incarnations of the records the pair's document holds.
        fn held(&self) -> std::collections::BTreeSet<hub_core::ids::RelationshipEventId> {
            let Some(snapshot) = self
                .store
                .documents()
                .get_relationship(&self.descriptor)
                .unwrap()
            else {
                return std::collections::BTreeSet::new();
            };
            RelationshipDocument::load(self.descriptor.id_body.clone(), &snapshot.bytes)
                .unwrap()
                .records()
                .unwrap()
                .iter()
                .filter_map(super::super::retired_set::record_incarnation)
                .collect()
        }

        fn commit(
            &self,
            expected_revision: Option<u64>,
            authority: &PeerCommitAuthority,
            expected_peer_revision: Option<u64>,
            expected_peer_frontier: Option<&PeerGovernanceFrontier>,
        ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
            self.commit_with(
                expected_revision,
                authority,
                expected_peer_revision,
                expected_peer_frontier,
                std::slice::from_ref(&self.reduction),
            )
        }

        fn commit_with(
            &self,
            expected_revision: Option<u64>,
            authority: &PeerCommitAuthority,
            expected_peer_revision: Option<u64>,
            expected_peer_frontier: Option<&PeerGovernanceFrontier>,
            reductions: &[RelationshipLaneReduction],
        ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
            let usage = self
                .store
                .relationships()
                .prepare_sync_usage_guard(self.descriptor.account_id())
                .unwrap();
            let evidence = self
                .store
                .account_views()
                .load_checkpoint_candidate(self.descriptor.account_id())
                .unwrap();
            let reservation = evidence
                .reservations()
                .iter()
                .find(|reservation| reservation.document_id == self.descriptor.document_id)
                .unwrap();
            let snapshot = self
                .store
                .documents()
                .get_relationship(&self.descriptor)
                .unwrap()
                .unwrap();
            let mut candidate =
                RelationshipDocument::load(self.descriptor.id_body.clone(), &snapshot.bytes)
                    .unwrap();
            self.store.relationships().commit_synced_document(
                &self.descriptor,
                expected_revision,
                authority,
                expected_peer_frontier,
                Some(reservation),
                &usage,
                &mut candidate,
                reductions,
                &PeerSyncStateUpdate {
                    key: self.peer_key,
                    expected_revision: expected_peer_revision,
                    bytes: vec![41],
                },
            )
        }

        /// Commits the unchanged document with the caller's captured guard, for CAS tests.
        fn commit_with_guards(
            &self,
            usage: &(Vec<u8>, Vec<u8>),
            reservation: &AccountViewRelationshipReservation,
        ) -> Result<SyncedRelationshipCommit, RelationshipStoreError> {
            let snapshot = self
                .store
                .documents()
                .get_relationship(&self.descriptor)
                .unwrap()
                .unwrap();
            let mut candidate =
                RelationshipDocument::load(self.descriptor.id_body.clone(), &snapshot.bytes)
                    .unwrap();
            self.store.relationships().commit_synced_document(
                &self.descriptor,
                Some(snapshot.revision),
                &self.authority,
                None,
                Some(reservation),
                usage,
                &mut candidate,
                &[],
                &PeerSyncStateUpdate {
                    key: self.peer_key,
                    expected_revision: None,
                    bytes: vec![41],
                },
            )
        }

        fn state(&self) -> (RelationshipDocumentSnapshot, Option<PeerSyncStateSnapshot>) {
            (
                self.store
                    .documents()
                    .get_relationship(&self.descriptor)
                    .unwrap()
                    .unwrap(),
                self.store
                    .documents()
                    .peer_sync_state(self.peer_key)
                    .unwrap(),
            )
        }
    }

    #[test]
    fn startup_repair_rebuilds_lane_caches_and_an_unreadable_document_from_signed_events() {
        fn signed_rows(store: &Store) -> Vec<crate::OwnedRow> {
            let database = store.database();
            let read = database.begin_read().unwrap();
            read.open_table(schema::RELATIONSHIP_EVENTS)
                .unwrap()
                .iter()
                .unwrap()
                .map(|entry| {
                    let (key, value) = entry.unwrap();
                    (key.value().to_vec(), value.value().to_vec())
                })
                .collect()
        }
        fn records(store: &Store, descriptor: &RelationshipDocumentDescriptor) -> usize {
            let snapshot = store
                .documents()
                .get_relationship(descriptor)
                .unwrap()
                .unwrap();
            RelationshipDocument::load(descriptor.id_body.clone(), &snapshot.bytes)
                .unwrap()
                .records()
                .unwrap()
                .len()
        }

        let fixture = Fixture::new();
        crate::relationship::audit(&fixture.store.database()).unwrap();
        let before = signed_rows(&fixture.store);
        let before_records = records(&fixture.store, &fixture.descriptor);
        let document = fixture.state().0;
        {
            let database = fixture.store.database();
            let write = database.begin_write().unwrap();
            for table in [
                schema::RELATIONSHIP_LANE_INDEX,
                schema::RELATIONSHIP_LANE_REDUCTION,
            ] {
                write
                    .open_table(table)
                    .unwrap()
                    .retain(|_, _| false)
                    .unwrap();
            }
            crate::documents::replace_relationship_document_in_transaction(
                &write,
                &fixture.descriptor,
                Some(document.revision),
                &document.heads,
                b"not an automerge document",
            )
            .unwrap();
            write.commit().unwrap();
        }
        drop(fixture.store);
        let reopened = Store::open(Some(fixture._directory.path())).unwrap();
        let findings = reopened.run_deferred_audits();
        assert!(
            findings
                .iter()
                .any(|finding| finding.table == "relationships"
                    && finding.state == crate::StoreTableState::Repaired)
        );
        crate::relationship::audit(&reopened.database()).unwrap();
        assert_eq!(signed_rows(&reopened), before);
        assert_eq!(records(&reopened, &fixture.descriptor), before_records);
        assert_eq!(reopened.relationship_repair_epoch(), 1);
    }

    /// L11 tests 3, 6 and 10 (store): retiring one of two live incarnations deletes its records
    /// and keeps the other; a later copy of the retired one (a lagging sibling, a replay) is
    /// dropped before anything of it is stored; retiring the last one forgets the pair whole,
    /// and the retired set only grows.
    #[test]
    fn retiring_incarnations_deletes_their_records_and_drops_their_late_copies() {
        let fixture = Fixture::new();
        let account = fixture.descriptor.account_id();
        let peer = fixture.descriptor.id_body.peer_account;
        let first = hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]);
        let second = hub_core::ids::RelationshipEventId::from_bytes([0x2d; 32]);
        fixture.publish_in(second.into_bytes());
        assert_eq!(fixture.held(), [first, second].into());
        // A sibling's copy taken while both were live.
        let lagging = fixture.state().0;
        let before = fixture.store.relationships().usage(account).unwrap();

        assert_eq!(
            fixture
                .store
                .relationships()
                .retire_incarnations(account, peer, &[first])
                .unwrap(),
            super::super::RetiredIncarnationsOutcome::Retired
        );
        assert_eq!(
            fixture.held(),
            [second].into(),
            "the live incarnation stays"
        );
        let after = fixture.store.relationships().usage(account).unwrap();
        assert_eq!(after.event_count + 1, before.event_count);
        assert!(
            !fixture
                .store
                .relationships()
                .pair_is_retired(account, peer)
                .unwrap()
        );
        crate::relationship::audit(&fixture.store.database()).unwrap();

        // The lagging sibling's copy brings the retired incarnation back: it is dropped.
        let current = fixture.state().0;
        let mut candidate =
            RelationshipDocument::load(fixture.descriptor.id_body.clone(), &lagging.bytes).unwrap();
        let evidence = fixture
            .store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();
        let reservation = evidence
            .reservations()
            .iter()
            .find(|reservation| reservation.document_id == fixture.descriptor.document_id)
            .unwrap()
            .clone();
        let usage = fixture
            .store
            .relationships()
            .prepare_sync_usage_guard(account)
            .unwrap();
        fixture
            .store
            .relationships()
            .commit_synced_document(
                &fixture.descriptor,
                Some(current.revision),
                &fixture.authority,
                None,
                Some(&reservation),
                &usage,
                &mut candidate,
                &[],
                &PeerSyncStateUpdate {
                    key: fixture.peer_key,
                    expected_revision: None,
                    bytes: vec![41],
                },
            )
            .unwrap();
        assert_eq!(fixture.held(), [second].into(), "the late copy is dropped");
        crate::relationship::audit(&fixture.store.database()).unwrap();

        // Retiring the last live incarnation forgets the pair whole.
        assert_eq!(
            fixture
                .store
                .relationships()
                .retire_incarnations(account, peer, &[second])
                .unwrap(),
            super::super::RetiredIncarnationsOutcome::Forgotten
        );
        assert!(
            fixture
                .store
                .relationships()
                .pair_is_retired(account, peer)
                .unwrap()
        );
        assert!(
            fixture
                .store
                .documents()
                .get_relationship(&fixture.descriptor)
                .unwrap()
                .is_none()
        );
        let usage = fixture.store.relationships().usage(account).unwrap();
        assert_eq!((usage.peer_reservation_count, usage.event_count), (0, 0));
        assert_eq!(
            fixture
                .store
                .relationships()
                .retired_incarnations(account, peer)
                .unwrap(),
            [first, second].into()
        );
        assert_eq!(
            fixture
                .store
                .relationships()
                .retire_incarnations(account, peer, &[first])
                .unwrap(),
            super::super::RetiredIncarnationsOutcome::AlreadyRetired
        );
        crate::relationship::audit(&fixture.store.database()).unwrap();

        // A copy holding only retired incarnations stores nothing.
        let mut stale =
            RelationshipDocument::load(fixture.descriptor.id_body.clone(), &lagging.bytes).unwrap();
        let usage = fixture
            .store
            .relationships()
            .prepare_sync_usage_guard(account)
            .unwrap();
        assert!(matches!(
            fixture.store.relationships().commit_synced_document(
                &fixture.descriptor,
                None,
                &fixture.authority,
                None,
                None,
                &usage,
                &mut stale,
                &[],
                &PeerSyncStateUpdate {
                    key: fixture.peer_key,
                    expected_revision: None,
                    bytes: vec![42],
                },
            ),
            Err(RelationshipStoreError::SyncedDocumentRejected(_))
        ));
        assert!(fixture.held().is_empty());
    }

    #[test]
    fn identical_relationship_commit_updates_only_peer_state() {
        let fixture = Fixture::new();
        let before = fixture.state();
        let committed = fixture
            .commit(Some(before.0.revision), &fixture.authority, None, None)
            .unwrap();
        let after = fixture.state();
        assert!(!committed.document_changed);
        assert_eq!(after.0, before.0);
        assert_eq!(after.1, Some(committed.peer_state));
        assert_eq!(after.1.unwrap().revision, 1);
    }

    /// 0.0.1 test #80: a sibling's turn that brings nothing new commits only its peer state,
    /// with no reduction asked to verify again what this device already stores.
    #[test]
    fn unchanged_relationship_commit_needs_no_reductions() {
        let fixture = Fixture::new();
        let before = fixture.state();
        let committed = fixture
            .commit_with(Some(before.0.revision), &fixture.authority, None, None, &[])
            .unwrap();
        assert!(!committed.document_changed);
        assert_eq!(fixture.state().0, before.0);
        assert_eq!(fixture.state().1, Some(committed.peer_state));
    }

    /// The unchanged path is a CAS on both usage counters and the publication gate: a bump to
    /// either the account or directory usage, or a non-zero gate, refuses the commit unchanged.
    #[test]
    fn unchanged_commit_refuses_changed_usage_or_a_publication_gate() {
        for changed_directory in [false, true] {
            let fixture = Fixture::new();
            let account = fixture.descriptor.account_id();
            let usage = fixture
                .store
                .relationships()
                .prepare_sync_usage_guard(account)
                .unwrap();
            let evidence = fixture
                .store
                .account_views()
                .load_checkpoint_candidate(account)
                .unwrap();
            let held_reservation = evidence
                .reservations()
                .iter()
                .find(|reservation| reservation.document_id == fixture.descriptor.document_id)
                .unwrap()
                .clone();
            let write = crate::durable_write(&fixture.store.database()).unwrap();
            let mut account_usage =
                crate::relationship::read_account_usage(&write, account).unwrap();
            let mut directory_usage = crate::relationship::read_directory_usage(&write).unwrap();
            if changed_directory {
                directory_usage.event_bytes += 1;
            } else {
                account_usage.event_bytes += 1;
            }
            crate::relationship::persist_usage(&write, &account_usage, &directory_usage).unwrap();
            write.commit().unwrap();

            let before = fixture.state();
            assert!(matches!(
                fixture.commit_with_guards(&usage, &held_reservation),
                Err(RelationshipStoreError::PublicationCasConflict)
            ));
            assert_eq!(fixture.state(), before);
        }

        let fixture = Fixture::new();
        let account = fixture.descriptor.account_id();
        let usage = fixture
            .store
            .relationships()
            .prepare_sync_usage_guard(account)
            .unwrap();
        let evidence = fixture
            .store
            .account_views()
            .load_checkpoint_candidate(account)
            .unwrap();
        let held_reservation = evidence
            .reservations()
            .iter()
            .find(|reservation| reservation.document_id == fixture.descriptor.document_id)
            .unwrap()
            .clone();
        let key = keys::reservation_key(account, fixture.descriptor.document_id);
        let write = crate::durable_write(&fixture.store.database()).unwrap();
        {
            let mut table = write
                .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
                .unwrap();
            let mut stored =
                reservation::decode(table.get(key.as_slice()).unwrap().unwrap().value()).unwrap();
            stored.increment_publication_gate().unwrap();
            table
                .insert(
                    key.as_slice(),
                    reservation::encode(&stored).unwrap().as_slice(),
                )
                .unwrap();
        }
        write.commit().unwrap();

        let before = fixture.state();
        assert!(matches!(
            fixture.commit_with_guards(&usage, &held_reservation),
            Err(RelationshipStoreError::PublicationCasConflict)
        ));
        assert_eq!(fixture.state(), before);
    }

    /// 0.0.1 test #80: only records the stored document lacks need a verified reduction, and
    /// a reduction may name no record the document lacks.
    #[test]
    fn coverage_verifies_only_records_the_stored_document_lacks() {
        let fixture = Fixture::new();
        let stored = fixture.state().0;
        let records = RelationshipDocument::load(fixture.descriptor.id_body.clone(), &stored.bytes)
            .unwrap()
            .records()
            .unwrap();
        let reductions = std::slice::from_ref(&fixture.reduction);
        let body = &fixture.descriptor.id_body;

        validate_reduction_coverage(body, &records, &records, &[]).unwrap();
        validate_reduction_coverage(body, &[], &records, reductions).unwrap();
        validate_reduction_coverage(body, &records, &records, reductions).unwrap();
        assert!(matches!(
            validate_reduction_coverage(body, &[], &records, &[]),
            Err(RelationshipStoreError::SyncedDocumentRejected(
                "records not covered by verified reductions"
            ))
        ));
        assert!(matches!(
            validate_reduction_coverage(body, &[], &[], reductions),
            Err(RelationshipStoreError::SyncedDocumentRejected(
                "verified reductions name records the document lacks"
            ))
        ));
    }

    #[test]
    fn replay_guard_conflicts_leave_document_and_peer_state_unchanged() {
        for conflict in 0..4 {
            let fixture = Fixture::new();
            let before = fixture.state();
            let wrong_authority = PeerCommitAuthority::new(Vec::new()).unwrap();
            let wrong_peer_frontier = PeerGovernanceFrontier {
                version: WireVersion::new(),
                local_account: fixture.descriptor.account_id(),
                peer_account: fixture.descriptor.id_body.peer_account,
                revision: 0,
                evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([51; 32]),
                record_count: 0,
                canonical_bytes: 0,
                refresh_required: false,
            };
            let result = match conflict {
                0 => fixture.commit(Some(before.0.revision + 1), &fixture.authority, None, None),
                1 => fixture.commit(Some(before.0.revision), &wrong_authority, None, None),
                2 => fixture.commit(Some(before.0.revision), &fixture.authority, Some(1), None),
                _ => fixture.commit(
                    Some(before.0.revision),
                    &fixture.authority,
                    None,
                    Some(&wrong_peer_frontier),
                ),
            };
            assert!(result.is_err());
            assert_eq!(fixture.state(), before);
        }
    }
}
