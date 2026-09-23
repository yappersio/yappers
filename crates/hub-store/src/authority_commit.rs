use std::collections::BTreeSet;

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceRevokedWithLanesPayload, RootGovernanceEnvelope},
    ids::{AccountId, GovernanceOpId, RoomId},
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::{RelationshipLaneFreezeOpening, RelationshipLaneMap},
    room_cutoff::{RoomGenesisFreezeOpening, RoomLaneFreezeOpening, RoomLaneMap},
    wire::GovernanceActionKind,
};
use hub_viewbase::{RelationshipDocument, RelationshipRecordApply, ValidatedManifest};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    AccountViewCheckpointStoreError, GovernanceStoreError, ManifestPutOutcome, ManifestStoreError,
    PreparedRevokeAccountEvidence, RelationshipDocumentDescriptor, RelationshipStoreError, Store,
    StoreError,
    account_view::check_prepared_revoke_account_evidence_in_write,
    documents::{
        load_relationship_document_in_write, replace_relationship_document_in_transaction,
    },
    governance::{
        append_in_write, append_room_freeze_in_write, assert_frontier_in_write,
        merge_closure_in_write,
    },
    manifest::{apply_prepared_trusted_in_write, prepare_trusted_in_read},
    relationship::{
        apply_document_usage, keys, persist_usage, quarantine, read_account_usage,
        read_directory_usage, reservation,
    },
    schema,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceManifestCommit {
    pub frontier: Vec<GovernanceOpId>,
    pub manifest: ManifestPutOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelationshipFreezePublication {
    pub descriptor: RelationshipDocumentDescriptor,
    pub expected_revision: u64,
    pub opening: RelationshipLaneFreezeOpening,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomFreezePublication {
    pub account_id: AccountId,
    pub room_id: RoomId,
    pub expected_room_core_revision: u64,
    pub opening: RoomLaneFreezeOpening,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomGenesisFreezePublication {
    pub account_id: AccountId,
    pub room_id: RoomId,
    pub expected_room_core_revision: u64,
    pub opening: RoomGenesisFreezeOpening,
}

pub struct AppendRevokeWithManifestAndFreezesInput<'a> {
    pub operation: &'a RootGovernanceEnvelope,
    pub expected_frontier: &'a [GovernanceOpId],
    pub manifest: &'a ValidatedManifest,
    pub account_evidence: &'a PreparedRevokeAccountEvidence,
    pub relationship_publications: &'a [RelationshipFreezePublication],
    pub room_publications: &'a [RoomFreezePublication],
    pub room_genesis_publications: &'a [RoomGenesisFreezePublication],
}

impl Store {
    pub fn append_governance_with_manifest(
        &self,
        operation: &RootGovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        drop(read);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        let frontier = append_in_write(&write, operation, expected_frontier)?;
        validate_manifest_frontier(operation, &frontier, manifest)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        write.commit().map_err(StoreError::from)?;
        Ok(GovernanceManifestCommit {
            frontier,
            manifest: manifest_outcome,
        })
    }

    pub fn merge_governance_with_manifest(
        &self,
        operations: &[RootGovernanceEnvelope],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let value = manifest.manifest();
        let account_id = operations
            .first()
            .map(|operation| operation.unsigned.id_body.account_id);
        if account_id != Some(value.id_body.account_id) {
            return Err(GovernanceManifestCommitError::AuthorityMismatch);
        }
        let frontier = value.id_body.governance_heads.as_slice();
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        drop(read);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        merge_closure_in_write(&write, operations, frontier)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        write.commit().map_err(StoreError::from)?;
        Ok(GovernanceManifestCommit {
            frontier: frontier.to_vec(),
            manifest: manifest_outcome,
        })
    }

    pub fn append_revoke_with_manifest_and_freezes(
        &self,
        input: AppendRevokeWithManifestAndFreezesInput<'_>,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let payload = validate_freeze_publications(
            input.operation,
            input.relationship_publications,
            input.room_publications,
            input.room_genesis_publications,
        )?;
        let account_id = input.operation.unsigned.id_body.account_id;
        validate_revoke_account_evidence(account_id, &payload, input.account_evidence)?;
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let prepared_manifest = prepare_trusted_in_read(&read, input.manifest)?;
        drop(read);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        check_prepared_revoke_account_evidence_in_write(&write, input.account_evidence).map_err(
            |error| match error {
                AccountViewCheckpointStoreError::CandidateChanged => {
                    GovernanceManifestCommitError::StaleRevokeAccountEvidence
                }
                AccountViewCheckpointStoreError::CandidateMismatch => {
                    GovernanceManifestCommitError::InvalidRevokeAccountEvidence
                }
                error => GovernanceManifestCommitError::RevokeAccountEvidence(Box::new(error)),
            },
        )?;
        let frontier = if payload.room_lane_map_root.is_some() {
            append_room_freeze_in_write(&write, input.operation, input.expected_frontier)?
        } else {
            append_in_write(&write, input.operation, input.expected_frontier)?
        };
        validate_manifest_frontier(input.operation, &frontier, input.manifest)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;

        if !input.relationship_publications.is_empty() {
            quarantine::ensure_empty_frontier(&write, account_id)?;
            let quarantine_frontier = quarantine::validate_frontier_in_write(&write, account_id)?;
            let mut account_usage = read_account_usage(&write, account_id)?;
            let mut directory_usage = read_directory_usage(&write)?;
            for publication in input.relationship_publications {
                commit_freeze_publication(
                    &write,
                    &mut account_usage,
                    &mut directory_usage,
                    publication,
                )?;
            }
            persist_usage(&write, &account_usage, &directory_usage)?;
            quarantine::advance_frontier(&write, quarantine_frontier)?;
        }
        if payload.room_lane_map_root.is_some() {
            crate::room_freeze::validate_and_persist_in_write(
                &write,
                account_id,
                payload.device_id,
                payload.device_generation,
                input.room_publications,
            )?;
            crate::room_genesis_freeze::validate_and_persist_in_write(
                &write,
                account_id,
                payload.device_id,
                payload.device_generation,
                input.room_genesis_publications,
            )?;
        }
        crate::account_view::invalidate_in_write(&write, account_id)?;
        write.commit().map_err(StoreError::from)?;
        Ok(GovernanceManifestCommit {
            frontier,
            manifest: manifest_outcome,
        })
    }

    pub fn put_manifest_at_governance_frontier(
        &self,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let account_id = manifest.manifest().id_body.account_id;
        if manifest.manifest().id_body.governance_heads.as_slice() != expected_frontier {
            return Err(GovernanceManifestCommitError::AuthorityMismatch);
        }
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        drop(read);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_write(&mut write)?;
        assert_frontier_in_write(&write, account_id, expected_frontier)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        write.commit().map_err(StoreError::from)?;
        Ok(GovernanceManifestCommit {
            frontier: expected_frontier.to_vec(),
            manifest: manifest_outcome,
        })
    }
}

fn validate_revoke_account_evidence(
    account_id: AccountId,
    payload: &DeviceRevokedWithLanesPayload,
    evidence: &PreparedRevokeAccountEvidence,
) -> Result<(), GovernanceManifestCommitError> {
    let payload_head = payload.frozen_head.map(|operation_id| crate::SourceHead {
        source_seq: payload.frozen_seq,
        operation_id,
    });
    if evidence.account_id() != account_id
        || evidence.device_id() != payload.device_id
        || evidence.device_generation() != payload.device_generation
        || evidence.expected_head() != payload_head
    {
        return Err(GovernanceManifestCommitError::InvalidRevokeAccountEvidence);
    }
    Ok(())
}

fn validate_freeze_publications(
    operation: &RootGovernanceEnvelope,
    relationship_publications: &[RelationshipFreezePublication],
    room_publications: &[RoomFreezePublication],
    room_genesis_publications: &[RoomGenesisFreezePublication],
) -> Result<DeviceRevokedWithLanesPayload, GovernanceManifestCommitError> {
    if operation.unsigned.id_body.action_kind != GovernanceActionKind::REVOKE_WITH_LANES {
        return Err(GovernanceManifestCommitError::InvalidFreezePublication);
    }
    let payload = decode_canonical_body::<DeviceRevokedWithLanesPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| GovernanceManifestCommitError::InvalidFreezePublication)?;
    let account_id = operation.unsigned.id_body.account_id;
    let operation_id = operation.unsigned.governance_op_id;
    let mut documents = BTreeSet::new();
    let mut heads = Vec::with_capacity(relationship_publications.len());
    for publication in relationship_publications {
        let opening = &publication.opening;
        if publication.expected_revision == 0
            || publication.descriptor.account_id() != account_id
            || publication.descriptor.id_body.peer_account != opening.lane_head.peer_account
            || opening.revoke_governance_op_id != operation_id
            || opening.lane_head.account_id != account_id
            || opening.lane_head.device_id != payload.device_id
            || opening.lane_head.device_generation != payload.device_generation
            || !opening
                .verify_membership_for_root(payload.relationship_lane_map_root)
                .map_err(|_| GovernanceManifestCommitError::InvalidFreezePublication)?
            || !documents.insert(publication.descriptor.document_id)
        {
            return Err(GovernanceManifestCommitError::InvalidFreezePublication);
        }
        heads.push(opening.lane_head.clone());
    }
    if RelationshipLaneMap::from_heads(&heads)
        .map_err(|_| GovernanceManifestCommitError::InvalidFreezePublication)?
        .root()
        != payload.relationship_lane_map_root
    {
        return Err(GovernanceManifestCommitError::InvalidFreezePublication);
    }
    validate_room_freeze_publications(
        account_id,
        operation_id,
        &payload,
        room_publications,
        room_genesis_publications,
    )?;
    Ok(payload)
}

fn validate_room_freeze_publications(
    account_id: AccountId,
    operation_id: GovernanceOpId,
    payload: &DeviceRevokedWithLanesPayload,
    publications: &[RoomFreezePublication],
    genesis_publications: &[RoomGenesisFreezePublication],
) -> Result<(), GovernanceManifestCommitError> {
    let Some(root) = payload.room_lane_map_root else {
        return if publications.is_empty() && genesis_publications.is_empty() {
            Ok(())
        } else {
            Err(GovernanceManifestCommitError::InvalidRoomFreezePublication)
        };
    };
    let mut rooms = BTreeSet::new();
    let mut genesis_rooms = BTreeSet::new();
    let mut heads = Vec::with_capacity(publications.len());
    let mut genesis_heads = Vec::with_capacity(genesis_publications.len());
    for publication in publications {
        let opening = &publication.opening;
        if publication.expected_room_core_revision == 0
            || publication.account_id != account_id
            || publication.room_id != opening.lane_head.room_id
            || opening.revoke_governance_op_id != operation_id
            || opening.lane_head.device_id != payload.device_id
            || opening.lane_head.device_generation != payload.device_generation
            || !opening
                .verify_membership_for_root(operation_id, root)
                .map_err(|_| GovernanceManifestCommitError::InvalidRoomFreezePublication)?
            || !rooms.insert(publication.room_id)
        {
            return Err(GovernanceManifestCommitError::InvalidRoomFreezePublication);
        }
        heads.push(opening.lane_head.clone());
    }
    for publication in genesis_publications {
        let opening = &publication.opening;
        if publication.expected_room_core_revision == 0
            || publication.account_id != account_id
            || publication.room_id != opening.genesis_head.room_id
            || opening.revoke_governance_op_id != operation_id
            || opening.genesis_head.creator_account_id != account_id
            || opening.genesis_head.creator_device_id != payload.device_id
            || opening.genesis_head.creator_device_generation != payload.device_generation
            || !opening
                .verify_membership_for_root(operation_id, root)
                .map_err(|_| GovernanceManifestCommitError::InvalidRoomFreezePublication)?
            || !genesis_rooms.insert(publication.room_id)
        {
            return Err(GovernanceManifestCommitError::InvalidRoomFreezePublication);
        }
        genesis_heads.push(opening.genesis_head.clone());
    }
    if RoomLaneMap::from_untrusted_entries(&heads, &genesis_heads)
        .map_err(|_| GovernanceManifestCommitError::InvalidRoomFreezePublication)?
        .root()
        != root
    {
        return Err(GovernanceManifestCommitError::InvalidRoomFreezePublication);
    }
    Ok(())
}

fn commit_freeze_publication(
    write: &redb::WriteTransaction,
    account_usage: &mut crate::repository_usage::RelationshipUsage,
    directory_usage: &mut crate::repository_usage::RelationshipDirectoryUsage,
    publication: &RelationshipFreezePublication,
) -> Result<(), GovernanceManifestCommitError> {
    let descriptor = &publication.descriptor;
    let reservation_key = keys::reservation_key(descriptor.account_id(), descriptor.document_id);
    let stored_reservation = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?
        .get(reservation_key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| reservation::decode(value.value()))
        .transpose()?
        .ok_or(RelationshipStoreError::MissingPeerReservation)?;
    if stored_reservation.descriptor != descriptor.id_body
        || !stored_reservation.is_materialized()
        || stored_reservation.publication_gate_count != 0
        || stored_reservation.hold.is_some()
    {
        return Err(RelationshipStoreError::PublicationCasConflict.into());
    }

    let baseline = load_relationship_document_in_write(write, descriptor)
        .map_err(RelationshipStoreError::from)?
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    if baseline.revision != publication.expected_revision {
        return Err(
            RelationshipStoreError::from(crate::DocumentStoreError::DocumentConflict {
                expected: Some(publication.expected_revision),
                actual: Some(baseline.revision),
            })
            .into(),
        );
    }
    let mut candidate = RelationshipDocument::load(descriptor.id_body.clone(), &baseline.bytes)
        .map_err(RelationshipStoreError::from)?;
    let records = candidate.records().map_err(RelationshipStoreError::from)?;
    let head_exists = records.iter().any(|record| {
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT
            || record.event_id != Some(publication.opening.lane_head.event_id)
        {
            return false;
        }
        decode_canonical_body(record.value.as_slice())
            .is_ok_and(|event| publication.opening.lane_head.validate_event(&event).is_ok())
    });
    if !head_exists {
        return Err(RelationshipStoreError::InvalidDocumentPublication.into());
    }
    let previous_metrics = candidate.metrics();
    let record =
        RelationshipDocumentRecord::freeze_opening(&descriptor.id_body, &publication.opening)
            .map_err(|_| RelationshipStoreError::InvalidDocumentPublication)?;
    if !matches!(
        candidate
            .apply_record(&record)
            .map_err(RelationshipStoreError::from)?,
        RelationshipRecordApply::Inserted(_)
    ) {
        return Err(RelationshipStoreError::InvalidDocumentPublication.into());
    }
    let candidate_metrics = candidate.metrics();
    let snapshot = candidate.save().map_err(RelationshipStoreError::from)?;
    let document = replace_relationship_document_in_transaction(
        write,
        descriptor,
        Some(publication.expected_revision),
        &snapshot.heads,
        &snapshot.bytes,
    )
    .map_err(RelationshipStoreError::from)?;
    apply_document_usage(
        account_usage,
        directory_usage,
        previous_metrics.change_count,
        candidate_metrics.change_count,
        baseline.bytes.len(),
        document.bytes.len(),
        false,
    )?;
    Ok(())
}

fn configure_write(write: &mut redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

fn validate_manifest_frontier(
    operation: &RootGovernanceEnvelope,
    frontier: &[GovernanceOpId],
    manifest: &ValidatedManifest,
) -> Result<(), GovernanceManifestCommitError> {
    let value = manifest.manifest();
    if value.id_body.account_id != operation.unsigned.id_body.account_id
        || value.id_body.governance_heads.as_slice() != frontier
    {
        return Err(GovernanceManifestCommitError::AuthorityMismatch);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum GovernanceManifestCommitError {
    #[error("governance operation and trusted manifest authority do not match")]
    AuthorityMismatch,
    #[error("relationship freeze publications do not exactly match the revoke lane map")]
    InvalidFreezePublication,
    #[error(
        "room freeze publications do not exactly match current room authority and revoke lane map"
    )]
    InvalidRoomFreezePublication,
    #[error("prepared revoke account evidence no longer matches durable state")]
    StaleRevokeAccountEvidence,
    #[error("prepared revoke account evidence does not match the signed cutoff")]
    InvalidRevokeAccountEvidence,
    #[error("prepared revoke account evidence could not be checked")]
    RevokeAccountEvidence(#[source] Box<AccountViewCheckpointStoreError>),
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Manifest(#[from] ManifestStoreError),
    #[error(transparent)]
    Relationship(Box<RelationshipStoreError>),
    #[error(transparent)]
    RoomFreeze(#[from] crate::RoomFreezeStoreError),
    #[error(transparent)]
    RoomGenesisFreeze(#[from] crate::RoomGenesisFreezeStoreError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<RelationshipStoreError> for GovernanceManifestCommitError {
    fn from(error: RelationshipStoreError) -> Self {
        Self::Relationship(Box::new(error))
    }
}
