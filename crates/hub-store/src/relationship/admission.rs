//! Local growth admission is checked against a trusted current projection,
//! then consumed under that same evidence revision in the publication write.
use super::{RelationshipRepository, RelationshipStoreError};
use crate::StoreError;
use crate::{UntrustedAccountViewEvidence, account_view::PreparedAccountEvidenceCas};
use hub_core::{codec::encode_canonical_body, ids::AccountId, limits};
use hub_viewbase::ValidatedAccountViewCheckpoint;
use redb::ReadableTable;

// One publication can revive every legal selector of one pair. Reserve the
// full pair and contact rather than trusting a caller's claimed head delta.
// A changed relationship document can have every legal sync head. Include
// its descriptor, peer frontier and collection/revision prefix growth.

#[derive(Clone, Debug)]
pub struct PreparedRelationshipGrowthAdmission {
    local_account: AccountId,
    peer_account: AccountId,
    evidence: PreparedAccountEvidenceCas,
    snapshot_bytes: usize,
    frontier_bytes: usize,
    ended_pair: bool,
}
#[derive(Clone, Debug)]
pub struct PreparedRelationshipCatalogGrowthAdmission {
    local: AccountId,
    evidence: PreparedAccountEvidenceCas,
    documents: std::collections::BTreeSet<hub_core::ids::DocumentId>,
}
impl PreparedRelationshipCatalogGrowthAdmission {
    pub(super) fn check_in_write(
        &self,
        write: &redb::WriteTransaction,
        local: AccountId,
        entries: &[hub_core::device_catalog::CatalogEntry],
    ) -> Result<(), RelationshipStoreError> {
        if local != self.local || catalog_documents(local, entries)? != self.documents {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        crate::account_view::prepared_cas::check_in_write(write, &self.evidence)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)
    }
}
fn catalog_documents(
    local: AccountId,
    entries: &[hub_core::device_catalog::CatalogEntry],
) -> Result<std::collections::BTreeSet<hub_core::ids::DocumentId>, RelationshipStoreError> {
    let mut documents = std::collections::BTreeSet::new();
    for entry in entries {
        if let Some(body) = &entry.descriptor.relationship {
            if body.owner_account != local
                || hub_core::document::derive_relationship_document_id(body).ok()
                    != Some(entry.document_id)
                || !documents.insert(entry.document_id)
            {
                return Err(RelationshipStoreError::PairingCatalogMismatch);
            }
        }
    }
    Ok(documents)
}
impl PreparedRelationshipGrowthAdmission {
    pub fn snapshot_bytes(&self) -> usize {
        self.snapshot_bytes
    }
    pub fn frontier_bytes(&self) -> usize {
        self.frontier_bytes
    }
}
impl RelationshipRepository<'_> {
    /// Catalog reservations add only empty peer/frontier metadata. Actual lane
    /// and contact growth is guarded again when each document commits.
    pub fn prepare_catalog_growth_admission(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
        entries: &[hub_core::device_catalog::CatalogEntry],
    ) -> Result<PreparedRelationshipCatalogGrowthAdmission, RelationshipStoreError> {
        let local = candidate.account_id();
        let checkpoint = validated.checkpoint();
        if local != checkpoint.account_id
            || candidate.evidence_token() != validated.evidence_token()
            || candidate.publication().is_some()
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        crate::account_view::validate_growth_candidate_shape(checkpoint, candidate)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let documents = catalog_documents(local, entries)?;
        let existing = candidate
            .reservations()
            .iter()
            .map(|r| r.document_id)
            .collect::<std::collections::BTreeSet<_>>();
        let new = documents.difference(&existing).count();
        let live = candidate
            .reservations()
            .iter()
            .filter(|row| !row.retired)
            .count();
        if live.saturating_add(new) > limits::MAX_RELATIONSHIP_PEERS {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        if existing.len().saturating_add(new) > hub_core::device_catalog::MAX_CATALOG_PEERS
            || candidate.documents().len().saturating_add(new)
                > hub_core::device_catalog::MAX_CATALOG_ENTRIES
            || encode_canonical_body(&checkpoint.snapshot)
                .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
                .len()
                >= limits::RELATIONSHIP_SNAPSHOT_ADMISSION_BYTES
            || encode_canonical_body(&checkpoint.frontier)
                .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
                .len()
                .saturating_add(new * 2048)
                > limits::ACCOUNT_EVIDENCE_FRONTIER_BYTES
        {
            return Err(RelationshipStoreError::SnapshotSizeQuota);
        }
        Ok(PreparedRelationshipCatalogGrowthAdmission {
            local,
            evidence: candidate
                .prepared_account_cas()
                .ok_or(RelationshipStoreError::RetirementCasConflict)?
                .clone(),
            documents,
        })
    }
    pub fn prepare_growth_admission_for_current(
        &self,
        receipt: &crate::PublishedAccountViewReceipt,
        validated: &ValidatedAccountViewCheckpoint,
        peer: AccountId,
    ) -> Result<PreparedRelationshipGrowthAdmission, RelationshipStoreError> {
        let evidence = self
            .store
            .account_views()
            .prepare_current_checkpoint_cas(receipt, validated)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let checkpoint = validated.checkpoint();
        let already_live = checkpoint
            .frontier
            .peer_governance
            .as_slice()
            .iter()
            .any(|item| item.peer_account == peer)
            && !self.peer_is_retired(checkpoint.account_id, peer)?;
        if !already_live
            && self.usage(checkpoint.account_id)?.peer_reservation_count as usize
                >= limits::MAX_RELATIONSHIP_PEERS
        {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        if peer == checkpoint.account_id
            || !hub_core::account_view::relationship_growth_fits_encoding(checkpoint)
            || (checkpoint.frontier.peer_governance.len()
                >= hub_core::device_catalog::MAX_CATALOG_PEERS
                && !checkpoint
                    .frontier
                    .peer_governance
                    .as_slice()
                    .iter()
                    .any(|item| item.peer_account == peer))
            || checkpoint.frontier.documents.len() >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
        {
            return Err(RelationshipStoreError::SnapshotSizeQuota);
        }
        Ok(PreparedRelationshipGrowthAdmission {
            local_account: checkpoint.account_id,
            peer_account: peer,
            evidence,
            snapshot_bytes: encode_canonical_body(&checkpoint.snapshot)
                .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
                .len(),
            frontier_bytes: encode_canonical_body(&checkpoint.frontier)
                .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
                .len(),
            ended_pair: ended_pair(checkpoint, peer),
        })
    }
    pub fn prepare_growth_admission(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        validated: &ValidatedAccountViewCheckpoint,
        peer: AccountId,
    ) -> Result<PreparedRelationshipGrowthAdmission, RelationshipStoreError> {
        let checkpoint = validated.checkpoint();
        if candidate.account_id() != checkpoint.account_id
            || candidate.publication().is_some()
            || candidate.evidence_token() != validated.evidence_token()
            || peer == checkpoint.account_id
        {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        crate::account_view::validate_growth_candidate_shape(checkpoint, candidate)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let snapshot_bytes = encode_canonical_body(&checkpoint.snapshot)
            .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
            .len();
        let frontier_bytes = encode_canonical_body(&checkpoint.frontier)
            .map_err(|_| RelationshipStoreError::SnapshotSizeQuota)?
            .len();
        let already_live = candidate
            .reservations()
            .iter()
            .any(|row| row.descriptor.peer_account == peer && !row.retired);
        if !already_live
            && candidate
                .reservations()
                .iter()
                .filter(|row| !row.retired)
                .count()
                >= limits::MAX_RELATIONSHIP_PEERS
        {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        // Counts are necessary as well as bytes: existing retained evidence
        // cannot be truncated to make a newly admitted pair encodable.
        if !hub_core::account_view::relationship_growth_fits_encoding(checkpoint)
            || (candidate.reservations().len() >= hub_core::device_catalog::MAX_CATALOG_PEERS
                && !candidate
                    .reservations()
                    .iter()
                    .any(|reservation| reservation.descriptor.peer_account == peer))
            || candidate.documents().len() >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
        {
            return Err(RelationshipStoreError::SnapshotSizeQuota);
        }
        Ok(PreparedRelationshipGrowthAdmission {
            local_account: checkpoint.account_id,
            peer_account: peer,
            evidence: candidate
                .prepared_account_cas()
                .ok_or(RelationshipStoreError::RetirementCasConflict)?
                .clone(),
            snapshot_bytes,
            frontier_bytes,
            ended_pair: ended_pair(checkpoint, peer),
        })
    }
}
pub(super) fn check_in_write(
    write: &redb::WriteTransaction,
    proof: &PreparedRelationshipGrowthAdmission,
    local: AccountId,
    peer: AccountId,
) -> Result<CheckedRelationshipGrowthAdmission, RelationshipStoreError> {
    if proof.local_account != local || proof.peer_account != peer {
        return Err(RelationshipStoreError::RetirementCasConflict);
    }
    crate::account_view::prepared_cas::check_in_write(write, &proof.evidence)
        .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
    Ok(CheckedRelationshipGrowthAdmission {
        local,
        peer,
        ended_pair: proof.ended_pair,
    })
}
pub(super) struct CheckedRelationshipGrowthAdmission {
    local: AccountId,
    peer: AccountId,
    pub(super) ended_pair: bool,
}

/// The unchanged legacy envelope is independently safe at1024 retained pairs.
/// Wider growth requires a current local proof; a remote size claim never
/// substitutes for it. Existing selectors remain syncable above the soft cap.
pub(super) fn require_growth_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
    selector: Option<hub_viewbase::RelationshipLaneSelector>,
    proof: Option<&CheckedRelationshipGrowthAdmission>,
) -> Result<(), RelationshipStoreError> {
    let document = hub_core::document::derive_relationship_document_id(
        &hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: local,
            peer_account: peer,
            generation: 1,
        },
    )
    .map_err(|_| RelationshipStoreError::InvalidVerifiedEvent)?;
    let pair = write
        .open_table(crate::schema::RELATIONSHIP_PEER_RESERVATIONS)
        .map_err(StoreError::from)?
        .get(super::keys::reservation_key(local, document).as_slice())
        .map_err(StoreError::from)?
        .map(|row| super::reservation::decode(row.value()))
        .transpose()?;
    let pair_exists = pair.is_some();
    let retired = pair.as_ref().is_some_and(|row| row.is_retired());
    let selector_exists = if let Some(selector) = selector {
        write
            .open_table(crate::schema::RELATIONSHIP_LANE_REDUCTION)
            .map_err(StoreError::from)?
            .get(super::keys::lane_selector_key(local, selector).as_slice())
            .map_err(StoreError::from)?
            .is_some()
    } else {
        true
    };
    if pair_exists && selector_exists && !retired {
        return Ok(());
    }
    let retained =
        super::repository::read_account_usage(write, local)?.peer_reservation_count as usize;
    if retained < 1024 || (retained == 1024 && pair_exists) {
        return Ok(());
    }
    let proof = proof.ok_or(RelationshipStoreError::SnapshotSizeQuota)?;
    if proof.local != local || proof.peer != peer {
        return Err(RelationshipStoreError::RetirementCasConflict);
    }
    Ok(())
}

fn ended_pair(checkpoint: &hub_core::account_view::AccountViewCheckpoint, peer: AccountId) -> bool {
    checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .is_none_or(|contact| {
            contact.state != hub_core::wire::ContactState::ACCEPTED
                && contact.state != hub_core::wire::ContactState::PENDING
        })
}
