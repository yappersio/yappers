//! Local growth admission is checked against a trusted current projection,
//! then consumed under that same evidence revision in the publication write.
use super::{RelationshipRepository, RelationshipStoreError};
use crate::{
    CurrentAccountView, UntrustedAccountViewEvidence, account_view::PreparedAccountEvidenceCas,
};
use hub_core::{ids::AccountId, limits};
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
        if let Some(body) = &entry.descriptor.relationship
            && (body.owner_account != local
                || hub_core::document::derive_relationship_document_id(body).ok()
                    != Some(entry.document_id)
                || !documents.insert(entry.document_id))
        {
            return Err(RelationshipStoreError::PairingCatalogMismatch);
        }
    }
    Ok(documents)
}

/// How many of `documents` a catalog lists: all but the retired relationship documents.
fn live_documents(
    documents: impl Iterator<Item = hub_core::ids::DocumentId>,
    retired: &std::collections::BTreeSet<hub_core::ids::DocumentId>,
) -> usize {
    documents
        .filter(|document_id| !retired.contains(document_id))
        .count()
}

/// The view's live friend rows: a retained retired row takes no live slot.
fn live_peer_count<'row>(
    rows: impl Iterator<Item = &'row hub_core::account_view::AccountViewPeerRow>,
) -> usize {
    rows.filter(|row| row.retired.is_none()).count()
}

/// The relationship documents of the view's retired rows, which a catalog does not list.
fn retired_documents<'row>(
    rows: impl Iterator<Item = &'row hub_core::account_view::AccountViewPeerRow>,
) -> std::collections::BTreeSet<hub_core::ids::DocumentId> {
    rows.filter_map(|row| {
        row.retired
            .and(row.document.as_ref().map(|document| document.document_id))
    })
    .collect()
}
impl RelationshipRepository<'_> {
    /// Catalog reservations add only empty peer/frontier metadata. Actual lane
    /// and contact growth is guarded again when each document commits.
    pub fn prepare_catalog_growth_admission(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        entries: &[hub_core::device_catalog::CatalogEntry],
    ) -> Result<PreparedRelationshipCatalogGrowthAdmission, RelationshipStoreError> {
        let local = candidate.account_id();
        if candidate.publication().is_some() {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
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
        let retired_documents = candidate
            .reservations()
            .iter()
            .filter(|row| row.retired)
            .map(|row| row.document_id)
            .collect();
        if live_documents(
            candidate
                .documents()
                .iter()
                .map(|document| document.document_id),
            &retired_documents,
        )
        .saturating_add(new)
            > hub_core::device_catalog::MAX_CATALOG_ENTRIES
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
        let view = self
            .store
            .account_views()
            .current_view(validated.checkpoint().account_id)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?
            .ok_or(RelationshipStoreError::RetirementCasConflict)?;
        let evidence = self
            .store
            .account_views()
            .prepare_current_checkpoint_cas(receipt, validated)
            .map_err(|_| RelationshipStoreError::RetirementCasConflict)?;
        let account = view.account_id();
        let already_live = view.peer(peer).is_some_and(|row| row.retired.is_none());
        if peer == account
            || (!already_live
                && view.state().live_friend_slots as usize >= limits::MAX_RELATIONSHIP_PEERS)
            || (!already_live
                && live_peer_count(view.peers().values().map(|row| row.as_ref()))
                    >= hub_core::device_catalog::MAX_CATALOG_PEERS)
            || live_documents(
                view.header()
                    .documents
                    .as_slice()
                    .iter()
                    .map(|document| document.document_id)
                    .chain(
                        view.peers()
                            .values()
                            .filter_map(|row| row.document.as_ref())
                            .map(|document| document.document_id),
                    ),
                &retired_documents(view.peers().values().map(|row| row.as_ref())),
            ) >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
        {
            return Err(RelationshipStoreError::SnapshotSizeQuota);
        }
        Ok(PreparedRelationshipGrowthAdmission {
            local_account: account,
            peer_account: peer,
            evidence,
            ended_pair: view.contact(peer).is_none_or(|contact| {
                contact.state != hub_core::wire::ContactState::ACCEPTED
                    && contact.state != hub_core::wire::ContactState::PENDING
            }),
        })
    }
    pub fn prepare_growth_admission(
        &self,
        candidate: &UntrustedAccountViewEvidence,
        view: Option<&CurrentAccountView>,
        peer: AccountId,
    ) -> Result<PreparedRelationshipGrowthAdmission, RelationshipStoreError> {
        let account = candidate.account_id();
        if candidate.publication().is_some() || peer == account {
            return Err(RelationshipStoreError::RetirementCasConflict);
        }
        // A current row view answers every count and the ended pair, so a caller that holds
        // one reads no relationship peer's evidence: the candidate only supplies its CAS.
        if let Some(view) = view {
            let already_live = view.peer(peer).is_some_and(|row| row.retired.is_none());
            if !already_live
                && view.state().live_friend_slots as usize >= limits::MAX_RELATIONSHIP_PEERS
            {
                return Err(RelationshipStoreError::PeerQuotaExceeded);
            }
            if (!already_live
                && live_peer_count(view.peers().values().map(|row| row.as_ref()))
                    >= hub_core::device_catalog::MAX_CATALOG_PEERS)
                || live_documents(
                    view.header()
                        .documents
                        .as_slice()
                        .iter()
                        .map(|document| document.document_id)
                        .chain(
                            view.peers()
                                .values()
                                .filter_map(|row| row.document.as_ref())
                                .map(|document| document.document_id),
                        ),
                    &retired_documents(view.peers().values().map(|row| row.as_ref())),
                ) >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
            {
                return Err(RelationshipStoreError::SnapshotSizeQuota);
            }
            return Ok(PreparedRelationshipGrowthAdmission {
                local_account: account,
                peer_account: peer,
                evidence: candidate
                    .prepared_account_cas()
                    .ok_or(RelationshipStoreError::RetirementCasConflict)?
                    .clone(),
                ended_pair: view.contact(peer).is_none_or(|contact| {
                    contact.state != hub_core::wire::ContactState::ACCEPTED
                        && contact.state != hub_core::wire::ContactState::PENDING
                }),
            });
        }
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
        let live_reservations = candidate
            .reservations()
            .iter()
            .filter(|row| !row.retired)
            .count();
        let retired_documents = candidate
            .reservations()
            .iter()
            .filter(|row| row.retired)
            .map(|row| row.document_id)
            .collect();
        if (live_reservations >= hub_core::device_catalog::MAX_CATALOG_PEERS
            && !candidate
                .reservations()
                .iter()
                .any(|reservation| reservation.descriptor.peer_account == peer))
            || live_documents(
                candidate
                    .documents()
                    .iter()
                    .map(|document| document.document_id),
                &retired_documents,
            ) >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
        {
            return Err(RelationshipStoreError::SnapshotSizeQuota);
        }
        Ok(PreparedRelationshipGrowthAdmission {
            local_account: account,
            peer_account: peer,
            evidence: candidate
                .prepared_account_cas()
                .ok_or(RelationshipStoreError::RetirementCasConflict)?
                .clone(),
            ended_pair: candidate
                .reservations()
                .iter()
                .find(|row| row.descriptor.peer_account == peer)
                .is_none_or(|row| row.retired),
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

/// Up to 1024 retained pairs fit the fixed snapshot envelope without a wider growth proof.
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
        .open_table(crate::schema::RELATIONSHIP_PEER_RESERVATIONS)?
        .get(super::keys::reservation_key(local, document).as_slice())?
        .map(|row| super::reservation::decode(row.value()))
        .transpose()?;
    let pair_exists = pair.is_some();
    let retired = pair.as_ref().is_some_and(|row| row.is_retired());
    let selector_exists = if let Some(selector) = selector {
        let (start, end) = super::keys::epoch_lane_range(local, selector, 0);
        write
            .open_table(crate::schema::RELATIONSHIP_LANE_REDUCTION)?
            .range(start.as_slice()..=end.as_slice())?
            .next()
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use hub_core::ids::DocumentId;

    use super::live_documents;

    #[test]
    fn live_documents_counts_only_unretired_documents() {
        let live_a = DocumentId::from_bytes([1; 32]);
        let live_b = DocumentId::from_bytes([2; 32]);
        let retired = DocumentId::from_bytes([3; 32]);
        let retired_set = BTreeSet::from([retired]);
        assert_eq!(
            live_documents([live_a, retired, live_b].into_iter(), &retired_set),
            2
        );
        assert_eq!(live_documents(std::iter::empty(), &retired_set), 0);
        assert_eq!(
            live_documents([retired].into_iter(), &retired_set),
            0,
            "a retired document frees its catalog slot"
        );
    }

    #[test]
    fn a_retired_document_frees_one_catalog_slot() {
        // The catalog refusal compares live_documents(...) with MAX_CATALOG_ENTRIES. Counted
        // the old way (every document row) this candidate is at the bound; with its retired
        // row excluded it has one free slot.
        let max = 4;
        let documents: Vec<_> = (1_u8..=max as u8)
            .map(|marker| DocumentId::from_bytes([marker; 32]))
            .collect();
        let retired = BTreeSet::from([documents[3]]);
        assert_eq!(documents.len(), max);
        assert_eq!(live_documents(documents.iter().copied(), &retired), max - 1);
    }
}
