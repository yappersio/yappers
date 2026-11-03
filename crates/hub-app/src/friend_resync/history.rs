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
    app.adopt_relationship_records(local, peer, &records)?;
    Ok(())
}
