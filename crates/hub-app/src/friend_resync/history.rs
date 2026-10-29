//! Admit bounded own-account history through the existing signed document gate.
use super::*;
/// Test round #32: a re-sync acceptance's copy of this account's own older events for the
/// friendship with `peer`. They must all be this account's, toward `peer`; they are verified
/// against this account's governance as a sibling's are, and committed through the same
/// relationship document path. Any foreign or invalid event ignores the whole copy (the
/// acceptance itself already applied).
pub(crate) fn adopt_history(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    history: &RelationshipLaneEvents,
) -> Result<(), ResyncError> {
    let mut records = Vec::with_capacity(history.len());
    for event in history.as_slice() {
        let body = &event.unsigned.id_body;
        if body.account_id != local || body.peer_account != peer {
            return Err("a re-sync history event is not this account's own".into());
        }
        records.push(RelationshipDocumentRecord::relationship_event(event)?);
    }
    let body = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    };
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone())?;
    let store = app.store();
    let snapshot = store
        .documents()
        .get_relationship(&descriptor)?
        .ok_or("the friendship's document is not here yet")?;
    let mut candidate = hub_viewbase::RelationshipDocument::load(body.clone(), &snapshot.bytes)?;
    let before = candidate.records()?.len();
    candidate.apply_records(&records)?;
    let records = candidate.records()?;
    if records.len() == before {
        return Ok(());
    }
    let authority =
        hub_store::PeerCommitAuthority::new(store.governance().persisted_frontier_token(local)?)?;
    let usage = store.relationships().prepare_sync_usage_guard(local)?;
    let evidence = store
        .account_views()
        .load_relationship_sync_candidate(local, peer)?;
    let reductions = crate::account_view_publication::validate_synced_relationship_records(
        local, &body, &records, &evidence,
    )?;
    let peer_frontier = evidence
        .peer_governance()
        .iter()
        .find(|state| state.peer_account == peer)
        .and_then(|state| state.frontier.as_ref());
    let reservation = evidence
        .reservations()
        .iter()
        .find(|reservation| reservation.document_id == descriptor.document_id);
    let growth_view =
        crate::account_view_publication::prepare_growth_account_view(store, local, Some(peer))?;
    let growth = store.relationships().prepare_growth_admission(
        &growth_view.evidence,
        &growth_view.checkpoint,
        peer,
    )?;
    store.relationships().commit_adopted_history(
        &descriptor,
        Some(snapshot.revision),
        &authority,
        peer_frontier,
        evidence.quarantine_frontier(),
        reservation,
        &usage,
        &mut candidate,
        &reductions,
        &growth,
    )?;
    app.account_view_after_write(local)?;
    app.notify_peer_account_state_changed(local, peer);
    tracing::info!("friend re-sync: adopted this account's older events from the friend");
    Ok(())
}
