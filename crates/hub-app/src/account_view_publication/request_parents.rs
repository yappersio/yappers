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
    let Some(reduced) = reduce_directions(store, local, peer, checkpoint)? else {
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
    let Some(reduced) = reduce_directions(store, local, peer, checkpoint)? else {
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
    store: &Store,
    local: AccountId,
    peer: AccountId,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<Option<ReducedDirections>, AccountViewPublicationError> {
    let evidence = store.account_views().load_checkpoint_candidate(local)?;
    let frontier =
        build_evidence_frontier(&evidence, checkpoint.frontier.source_heads.clone(), false)?;
    if checkpoint.account_id != local || frontier != checkpoint.frontier {
        return Err(AccountViewPublicationError::EvidenceMismatch);
    }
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
            hub_core::relationship_publication::derive_relationship_mailbox_request_id(request)?,
            request.created_at,
        );
    }
    let governance = validate_complete_governance(local, evidence.governance())?;
    let manifests = build_manifest_catalog(
        local,
        &governance,
        evidence.governance(),
        evidence.manifests(),
    )?;
    let peers = build_peer_contexts(evidence.peer_governance())?;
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
        &evidence,
        &governance,
        &manifests,
        &peers,
        descriptor,
    )?;
    let lanes = reduce_relationship_lanes(
        local,
        peer,
        &evidence,
        &governance,
        &manifests,
        &peers,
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
        quarantine: direction_quarantine(&evidence, local, peer)?,
    })?;
    let peer_direction = reduce_relationship_direction(RelationshipDirectionInput {
        event_account: peer,
        peer_account: local,
        lanes: &peer_lanes,
        requests: &requests.peer,
        quarantine: direction_quarantine(&evidence, peer, local)?,
    })?;
    Ok(Some(ReducedDirections {
        local: local_direction,
        peer: peer_direction,
        times,
    }))
}
