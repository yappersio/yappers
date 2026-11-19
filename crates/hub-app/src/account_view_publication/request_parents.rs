//! Private block parents come only from current shared request/direction authorization.
//! Evidence must match the caller's published public frontier before any node is selected.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::ids::RelationshipEventId;
mod order;

struct ReducedDirections {
    local: hub_viewbase::RelationshipDirectionReduction,
    peer: hub_viewbase::RelationshipDirectionReduction,
    times: BTreeMap<RelationshipEventId, u64>,
}

/// Returns authorized requested nodes newest-first per author, in deterministic author order.
/// This reads one bounded account evidence snapshot and grants no transport capability.
pub(crate) fn requested_parents(
    store: &Store,
    local: AccountId,
    peer: AccountId,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<Vec<Vec<RelationshipEventId>>, AccountViewPublicationError> {
    let evidence = PairRequestEvidence::load(store, local, checkpoint)?;
    let Some(reduced) = evidence.reduce_directions(store, local, peer)? else {
        return Ok(Vec::new());
    };
    order::group(&reduced.local, &reduced.peer, &reduced.times)
        .map_err(|_| AccountViewPublicationError::EvidenceMismatch)
}

/// The public events `local` and `peer`'s relationship reduction accepted for the pair at
/// `checkpoint`, in event-id order. Empty when the pair has no relationship document or its
/// public history does not reduce: the view denies such a pair as a whole.
pub(crate) fn accepted_pair_events(
    store: &Store,
    local: AccountId,
    peer: AccountId,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<Vec<hub_viewbase::AcceptedPairRelationshipEvent>, AccountViewPublicationError> {
    PairRequestEvidence::load(store, local, checkpoint)?.accepted_pair_events(store, local, peer)
}

/// One evidence snapshot for every peer of a pass: the account view is loaded, validated and
/// reduced once, and each peer's pair reduction reads only that snapshot (REL-3).
pub(crate) struct PairRequestEvidence {
    evidence: UntrustedAccountViewEvidence,
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
    peers: BTreeMap<AccountId, std::sync::Arc<PeerContext>>,
}

#[cfg(test)]
thread_local! {
    /// Account-view evidence loads this thread ran for pair reductions, for the REL-3 cost test.
    static EVIDENCE_LOADS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many pair-reduction evidence loads this thread ran.
#[cfg(test)]
pub(crate) fn evidence_loads_for_test() -> u64 {
    EVIDENCE_LOADS.get()
}

/// Resets the pair-reduction evidence-load counter.
#[cfg(test)]
pub(crate) fn reset_evidence_loads_for_test() {
    EVIDENCE_LOADS.set(0);
}

fn note_evidence_load() {
    #[cfg(test)]
    EVIDENCE_LOADS.set(EVIDENCE_LOADS.get() + 1);
}

impl PairRequestEvidence {
    pub(crate) fn load(
        store: &Store,
        local: AccountId,
        checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    ) -> Result<Self, AccountViewPublicationError> {
        note_evidence_load();
        let evidence = store.account_views().load_checkpoint_candidate(local)?;
        let frontier =
            build_evidence_frontier(&evidence, checkpoint.frontier.source_heads.clone())?;
        if checkpoint.account_id != local || frontier != checkpoint.frontier {
            return Err(AccountViewPublicationError::EvidenceMismatch);
        }
        let governance = validate_complete_governance(local, evidence.governance())?;
        let manifests = build_manifest_catalog(
            local,
            &governance,
            evidence.governance(),
            evidence.manifests(),
        )?;
        let peers = build_peer_contexts(store, local, evidence.peer_governance())?;
        Ok(Self {
            evidence,
            governance,
            manifests,
            peers,
        })
    }

    pub(crate) fn accepted_pair_events(
        &self,
        store: &Store,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Vec<hub_viewbase::AcceptedPairRelationshipEvent>, AccountViewPublicationError> {
        let Some(reduced) = self.reduce_directions(store, local, peer)? else {
            return Ok(Vec::new());
        };
        match reduce_relationship_pair(RelationshipPairInput {
            local_account: local,
            peer_account: peer,
            local_direction: &reduced.local,
            peer_direction: &reduced.peer,
        }) {
            Ok(pair) => Ok(pair.accepted().to_vec()),
            // VB-2: a pair that does not reduce is denied, never a failure of the whole view.
            Err(_) => Ok(Vec::new()),
        }
    }

    fn reduce_directions(
        &self,
        store: &Store,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Option<ReducedDirections>, AccountViewPublicationError> {
        let evidence = &self.evidence;
        let document = evidence.documents().iter().find(|document| {
            document
                .descriptor
                .relationship
                .as_ref()
                .is_some_and(|pair| pair.owner_account == local && pair.peer_account == peer)
        });
        let Some(document) = document else {
            return Ok(None);
        };
        let descriptor = document
            .descriptor
            .relationship
            .as_ref()
            .ok_or(AccountViewPublicationError::EvidenceMismatch)?;
        let records = relationship_records(document)?;
        let mut grouped = group_relationship_records(descriptor, &records)?;
        let mut times = BTreeMap::new();
        for request in &grouped.requests {
            times.insert(
                hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                    request,
                )?,
                request.created_at,
            );
        }
        let requests = request_nodes::reduce(
            store,
            std::mem::take(&mut grouped.requests),
            grouped
                .openings
                .values()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            evidence.governance(),
            evidence
                .peer_governance()
                .iter()
                .find(|peer| peer.peer_account == descriptor.peer_account)
                .map_or(&[][..], |peer| peer.operations.as_slice()),
            &self.governance,
            &self.manifests,
            &self.peers,
            descriptor,
        )?;
        let lanes = reduce_relationship_lanes(
            local,
            peer,
            &self.governance,
            &self.manifests,
            &self.peers,
            grouped,
            MissingPeerAuthority::Buffer,
        )?;
        let (local_lanes, peer_lanes): (Vec<_>, Vec<_>) = lanes
            .into_iter()
            .partition(|lane| lane.selector().event_account == local);
        let local_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: local,
            peer_account: peer,
            lanes: &local_lanes,
            requests: &requests.local,
        })?;
        let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
            event_account: peer,
            peer_account: local,
            lanes: &peer_lanes,
            requests: &requests.peer,
        })?;
        Ok(Some(ReducedDirections {
            local: local_direction,
            peer: peer_direction,
            times,
        }))
    }
}
