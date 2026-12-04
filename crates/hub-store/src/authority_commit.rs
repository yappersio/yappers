use std::collections::{BTreeMap, BTreeSet};

mod append;

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceRevokedWithLanesPayload, GovernanceEnvelope},
    ids::{AccountId, GovernanceOpId},
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::{RelationshipLaneFreezeOpening, RelationshipLaneMap},
    wire::GovernanceActionKind,
};
use hub_viewbase::{RelationshipDocument, RelationshipRecordApply, ValidatedManifest};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    AccountViewCheckpointStoreError, GovernanceStoreError, ManifestPutOutcome, ManifestStoreError,
    PairingBootstrapStoreError, PreparedRevokeAccountEvidence, RelationshipDocumentDescriptor,
    RelationshipStoreError, Store, StoreError,
    account_view::check_prepared_revoke_account_evidence_in_write,
    documents::{
        load_relationship_document_in_write, replace_relationship_document_in_transaction,
    },
    governance::{append_in_write, assert_frontier_in_write, merge_closure_in_write},
    manifest::{apply_prepared_trusted_in_write, prepare_trusted_in_read},
    pairing_bootstrap::{
        apply_checked_writer_manifest_transition_in_write,
        check_prepared_writer_manifest_transition_in_write,
        prepare_governance_writer_manifest_transition_in_read,
    },
    relationship::{
        apply_document_usage, keys, persist_account_usage, read_account_usage,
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

pub struct AppendRevokeWithManifestAndFreezesInput<'a> {
    pub operation: &'a GovernanceEnvelope,
    pub expected_frontier: &'a [GovernanceOpId],
    pub manifest: &'a ValidatedManifest,
    pub account_evidence: &'a PreparedRevokeAccountEvidence,
    pub relationship_publications: &'a [RelationshipFreezePublication],
}

impl Store {
    pub fn append_governance_with_manifest(
        &self,
        operation: &GovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        self.begin_governance_manifest(operation, expected_frontier, manifest, true)?
            .commit()
    }

    /// Appends a root-signed checkpoint's parts, in order, over exactly `expected_frontier`,
    /// then the writing device's `CHECKPOINT_SEEN` over the last part, with the trusted manifest
    /// of the frontier they leave, in one write. The store prunes what the checkpoint covers once
    /// every live device has seen it.
    pub fn append_governance_checkpoint_with_manifest(
        &self,
        parts: &[GovernanceEnvelope],
        seen: &GovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let account_id = manifest.manifest().id_body.account_id;
        if parts.is_empty()
            || parts.iter().any(|part| {
                part.unsigned.id_body.action_kind != GovernanceActionKind::CHECKPOINT
                    || part.unsigned.id_body.account_id != account_id
            })
            || seen.unsigned.id_body.action_kind != GovernanceActionKind::CHECKPOINT_SEEN
            || seen.unsigned.id_body.account_id != account_id
        {
            return Err(GovernanceManifestCommitError::AuthorityMismatch);
        }
        let read = self.database().begin_read()?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        let prepared_writer =
            prepare_governance_writer_manifest_transition_in_read(&read, manifest.manifest())?;
        drop(read);
        let write = crate::durable_write(&self.database())?;
        let checked_writer =
            check_prepared_writer_manifest_transition_in_write(&write, &prepared_writer)?;
        let mut frontier = expected_frontier.to_vec();
        for operation in parts.iter().chain(std::iter::once(seen)) {
            frontier = append_in_write(&write, operation, &frontier)?;
        }
        validate_manifest_frontier(seen, &frontier, manifest)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        apply_checked_writer_manifest_transition_in_write(checked_writer)?;
        write.commit()?;
        Ok(GovernanceManifestCommit {
            frontier,
            manifest: manifest_outcome,
        })
    }

    pub fn merge_governance_with_manifest(
        &self,
        operations: &[GovernanceEnvelope],
        manifest: &ValidatedManifest,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        self.begin_merge_governance_manifest(operations, manifest)?
            .commit()
    }

    pub fn append_revoke_with_manifest_and_freezes(
        &self,
        input: AppendRevokeWithManifestAndFreezesInput<'_>,
    ) -> Result<GovernanceManifestCommit, GovernanceManifestCommitError> {
        let payload =
            validate_freeze_publications(input.operation, input.relationship_publications)?;
        let account_id = input.operation.unsigned.id_body.account_id;
        validate_revoke_account_evidence(account_id, &payload, input.account_evidence)?;
        let read = self.database().begin_read()?;
        let prepared_manifest = prepare_trusted_in_read(&read, input.manifest)?;
        let prepared_writer = prepare_governance_writer_manifest_transition_in_read(
            &read,
            input.manifest.manifest(),
        )?;
        drop(read);
        let write = crate::durable_write(&self.database())?;
        let checked_writer =
            check_prepared_writer_manifest_transition_in_write(&write, &prepared_writer)?;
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
        let frontier = append_in_write(&write, input.operation, input.expected_frontier)?;
        validate_manifest_frontier(input.operation, &frontier, input.manifest)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        apply_checked_writer_manifest_transition_in_write(checked_writer)?;

        if !input.relationship_publications.is_empty() {
            let mut account_usage = read_account_usage(&write, account_id)?;
            let mut directory_usage = read_directory_usage(&write)?;
            let mut revisions = BTreeMap::new();
            for publication in input.relationship_publications {
                let offset = revisions
                    .entry(publication.descriptor.document_id)
                    .or_insert(0_u64);
                commit_freeze_publication(
                    &write,
                    &mut account_usage,
                    &mut directory_usage,
                    publication,
                    *offset,
                )?;
                *offset += 1;
            }
            persist_account_usage(&write, &account_usage, &directory_usage)?;
        }
        crate::account_evidence::touch_account_in_write(&write, account_id)?;
        write.commit()?;
        // ADR 0065: the frozen lanes go right after the write that holds their freeze, as on
        // every holder that commits the opening (sibling sync, the peer's proof). Review minor
        // (548b534fc): pruning never fails the revoke that stands; a pair whose prune fails is
        // logged and pruned by its next relationship write.
        let pairs: BTreeSet<_> = input
            .relationship_publications
            .iter()
            .map(|publication| {
                (
                    publication.descriptor.account_id(),
                    publication.descriptor.id_body.peer_account,
                )
            })
            .collect();
        for (local, peer) in pairs {
            let pruned = crate::durable_write(&self.database())
                .map_err(crate::relationship::RelationshipStoreError::from)
                .and_then(|write| {
                    crate::relationship::prune_pair_in_write(&write, local, peer)?;
                    write.commit()?;
                    Ok(())
                });
            if let Err(error) = pruned {
                tracing::warn!(%error, "pruning a pair after its freeze failed; the next write retries");
            }
        }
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
        let read = self.database().begin_read()?;
        let prepared_manifest = prepare_trusted_in_read(&read, manifest)?;
        drop(read);
        let write = crate::durable_write(&self.database())?;
        assert_frontier_in_write(&write, account_id, expected_frontier)?;
        let manifest_outcome = apply_prepared_trusted_in_write(&write, &prepared_manifest)?;
        write.commit()?;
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
    operation: &GovernanceEnvelope,
    relationship_publications: &[RelationshipFreezePublication],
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
    let mut documents = BTreeMap::new();
    let mut keys = BTreeSet::new();
    let mut heads = Vec::with_capacity(relationship_publications.len());
    for publication in relationship_publications {
        let opening = &publication.opening;
        let head = &opening.lane_head;
        let own = head.account_id == account_id;
        let peer = if own {
            head.peer_account
        } else {
            head.account_id
        };
        let document = (
            publication.descriptor.clone(),
            publication.expected_revision,
        );
        if publication.expected_revision == 0
            || publication.descriptor.account_id() != account_id
            || publication.descriptor.id_body.peer_account != peer
            || opening.revoke_governance_op_id != operation_id
            || (!own && head.peer_account != account_id)
            || (own
                && (head.device_id != payload.device_id
                    || head.device_generation != payload.device_generation))
            || !opening
                .verify_membership_for_root(payload.relationship_lane_map_root)
                .map_err(|_| GovernanceManifestCommitError::InvalidFreezePublication)?
            || !keys.insert(opening.map_key)
            || documents
                .insert(publication.descriptor.document_id, document.clone())
                .is_some_and(|previous| previous != document)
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
    Ok(payload)
}

fn commit_freeze_publication(
    write: &redb::WriteTransaction,
    account_usage: &mut crate::repository_usage::RelationshipUsage,
    directory_usage: &mut crate::repository_usage::RelationshipDirectoryUsage,
    publication: &RelationshipFreezePublication,
    revision_offset: u64,
) -> Result<(), GovernanceManifestCommitError> {
    let descriptor = &publication.descriptor;
    let reservation_key = keys::reservation_key(descriptor.account_id(), descriptor.document_id);
    let stored_reservation = write
        .open_table(schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(reservation_key.as_slice())?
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
    let expected_revision = publication
        .expected_revision
        .checked_add(revision_offset)
        .ok_or(RelationshipStoreError::InvalidDocumentPublication)?;
    if baseline.revision != expected_revision {
        return Err(
            RelationshipStoreError::from(crate::DocumentStoreError::DocumentConflict {
                expected: Some(expected_revision),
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
        Some(expected_revision),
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

fn validate_manifest_frontier(
    operation: &GovernanceEnvelope,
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
    PairingWriter(Box<PairingBootstrapStoreError>),
    #[error(transparent)]
    Store(#[from] StoreError),
}

store_error_from_redb!(GovernanceManifestCommitError);

impl From<RelationshipStoreError> for GovernanceManifestCommitError {
    fn from(error: RelationshipStoreError) -> Self {
        Self::Relationship(Box::new(error))
    }
}

impl From<PairingBootstrapStoreError> for GovernanceManifestCommitError {
    fn from(error: PairingBootstrapStoreError) -> Self {
        Self::PairingWriter(Box::new(error))
    }
}
