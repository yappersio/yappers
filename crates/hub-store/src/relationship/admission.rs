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

/// Never brick (decision 2026-11-29): the user's own growth toward a peer fits while the rows
/// that are the user's -- every live row but others' unanswered requests, which live in their
/// own window -- stay within the friend slots once it lands. `own_rows` counts them now,
/// `target_counted` says whether the target's row is already one of them.
pub(crate) fn own_growth_fits(own_rows: usize, target_counted: bool, friend_slots: usize) -> bool {
    friend_slots < limits::MAX_RELATIONSHIP_PEERS
        && own_rows.saturating_sub(usize::from(target_counted)) < limits::MAX_RELATIONSHIP_PEERS
}

/// [`own_growth_fits`] for `peer` in `view`: a target that already holds a friend slot always
/// fits; accepting someone's request or asking anyone new takes one.
fn own_growth_fits_view(view: &CurrentAccountView, peer: AccountId) -> bool {
    let row = view.peer(peer);
    if row.is_some_and(|row| row.is_live_friend_slot()) {
        return true;
    }
    let own = view
        .peers()
        .len()
        .saturating_sub(view.state().pending_inbound_count as usize);
    own_growth_fits(
        own,
        row.is_some_and(|row| !row.pending_inbound),
        view.state().live_friend_slots as usize,
    )
}

/// Whether `view` is at a catalog bound for growth toward `peer`: a new row past
/// [`hub_core::device_catalog::MAX_CATALOG_PEERS`], or the documents at
/// [`hub_core::device_catalog::MAX_CATALOG_ENTRIES`]. A retired pair holds no row or document
/// (L11), so every row and document counts.
fn view_at_catalog_bound(view: &CurrentAccountView, peer: AccountId) -> bool {
    (view.peer(peer).is_none() && view.peers().len() >= hub_core::device_catalog::MAX_CATALOG_PEERS)
        || view.header().documents.as_slice().len().saturating_add(
            view.peers()
                .values()
                .filter(|row| row.document.is_some())
                .count(),
        ) >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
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
        // A sibling's catalog is never refused for its count: the reservation writer reserves
        // what fits, and the rest waits for the next catalog (never brick).
        let documents = catalog_documents(local, entries)?;
        Ok(PreparedRelationshipCatalogGrowthAdmission {
            local,
            evidence: candidate
                .prepared_account_cas()
                .ok_or(RelationshipStoreError::RetirementCasConflict)?
                .clone(),
            documents,
        })
    }
    /// The user's own growth toward `peer` (a request, an accept): refused politely when it
    /// would take a friend slot past [`limits::MAX_RELATIONSHIP_PEERS`] (never brick).
    pub fn prepare_growth_admission_for_current(
        &self,
        receipt: &crate::PublishedAccountViewReceipt,
        validated: &ValidatedAccountViewCheckpoint,
        peer: AccountId,
    ) -> Result<PreparedRelationshipGrowthAdmission, RelationshipStoreError> {
        self.prepare_growth_for_current(receipt, validated, peer, true)
    }

    /// Someone else's request toward the user: it lives in its own window (checked by the
    /// caller) and never takes a friend slot, so only the structural row bounds apply.
    pub fn prepare_inbound_growth_admission_for_current(
        &self,
        receipt: &crate::PublishedAccountViewReceipt,
        validated: &ValidatedAccountViewCheckpoint,
        peer: AccountId,
    ) -> Result<PreparedRelationshipGrowthAdmission, RelationshipStoreError> {
        self.prepare_growth_for_current(receipt, validated, peer, false)
    }

    fn prepare_growth_for_current(
        &self,
        receipt: &crate::PublishedAccountViewReceipt,
        validated: &ValidatedAccountViewCheckpoint,
        peer: AccountId,
        own: bool,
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
        if own && peer != account && !own_growth_fits_view(&view, peer) {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        if peer == account || view_at_catalog_bound(&view, peer) {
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
            // A sibling's records were its own decision: only the structural row bounds apply
            // here, never the friend slots, which bind when the user acts.
            if view_at_catalog_bound(view, peer) {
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
        let reserved = candidate
            .reservations()
            .iter()
            .any(|row| row.descriptor.peer_account == peer);
        let reservations = candidate.reservations().len();
        if !reserved && reservations >= limits::MAX_RELATIONSHIP_ROWS {
            return Err(RelationshipStoreError::PeerQuotaExceeded);
        }
        if (!reserved && reservations >= hub_core::device_catalog::MAX_CATALOG_PEERS)
            || candidate.documents().len() >= hub_core::device_catalog::MAX_CATALOG_ENTRIES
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
            ended_pair: !reserved,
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
    if pair_exists && selector_exists {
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
    #[test]
    fn own_growth_counts_only_the_users_own_rows() {
        use hub_core::limits::{MAX_PENDING_INBOUND_REQUESTS, MAX_RELATIONSHIP_PEERS};
        // Blocker: accepting someone's request at a full friend list is refused politely.
        assert!(!super::own_growth_fits(
            MAX_RELATIONSHIP_PEERS,
            false,
            MAX_RELATIONSHIP_PEERS
        ));
        // One slot left: the accept fits, whatever strangers wait beside it.
        assert!(super::own_growth_fits(
            MAX_RELATIONSHIP_PEERS - 1,
            false,
            MAX_RELATIONSHIP_PEERS - 1
        ));
        // 14,000 friends + 2,000 ignored or ended rows + a full stranger window: the user's
        // own new request fits, as only the user's rows count.
        let own = 14_000 + 2_000;
        let live = own + MAX_PENDING_INBOUND_REQUESTS;
        assert!(super::own_growth_fits(
            live - MAX_PENDING_INBOUND_REQUESTS,
            false,
            14_000
        ));
        // The user's own rows full (friends + ignored): refused, strangers or none.
        assert!(!super::own_growth_fits(
            MAX_RELATIONSHIP_PEERS,
            false,
            15_000
        ));
        // Re-asking a peer whose ended row is already one of the user's own rows takes none.
        assert!(super::own_growth_fits(MAX_RELATIONSHIP_PEERS, true, 15_000));
    }
}
