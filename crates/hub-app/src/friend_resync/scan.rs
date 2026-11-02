//! Select current request nodes and retain signed lane history for re-sync.
use super::*;
/// The newest request `peer` sent this account, recent, that nothing answered yet, while the
/// contact is accepted (not blocked, not removed) and its accepted request is another one;
/// with the peer account's own older events this document holds, which a restored device of
/// it may lack (none past [`FRIEND_DECISION_HISTORY_EVENTS`]: its siblings or backup bring them).
#[allow(clippy::type_complexity)]
pub(super) fn unanswered_request(
    app: &HubApp,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
) -> Result<
    Option<(
        FriendRequestId,
        RequestPlain,
        Option<RelationshipLaneEvents>,
    )>,
    ResyncError,
> {
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    let Some(contact) = contacts
        .binary_search_by_key(&peer, |contact| contact.peer_account)
        .ok()
        .and_then(|index| contacts.get(index))
        .filter(|contact| contact.state == ContactState::ACCEPTED)
    else {
        return Ok(None);
    };
    let body = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    };
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone())?;
    let Some(snapshot) = app.store().documents().get_relationship(&descriptor)? else {
        return Ok(None);
    };
    let authorized =
        crate::account_view_publication::requested_parents(app.store(), local, peer, checkpoint)?
            .into_iter()
            .flatten()
            .collect::<BTreeSet<_>>();
    let mut document = hub_viewbase::RelationshipDocument::load(body, &snapshot.bytes)?;
    let mut requests = Vec::new();
    let mut answered = BTreeSet::new();
    let mut own_events = Vec::new();
    for record in document.records()? {
        if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            match decode_canonical_body::<RequestPlain>(record.value.as_slice()) {
                Ok(request)
                    if request.sender == peer
                        && request.recipient == local
                        && record.event_id.is_some_and(|id| authorized.contains(&id)) =>
                {
                    requests.push((FriendRequestId::from_bytes(request.request_id), request))
                }
                Ok(_) | Err(_) => {}
            }
            continue;
        }
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
        let event_body = &event.unsigned.id_body;
        if event_body.account_id == peer {
            own_events.push(event.clone());
        }
        if let Some(request) = request_id_of(event_body)? {
            answered.insert(request);
        }
    }
    let Some((request_id, requested)) = newest_unanswered(
        requests,
        &answered,
        contact.request_id,
        hub_core::time::unix_now_ms_saturating(),
    ) else {
        return Ok(None);
    };
    let history = (!own_events.is_empty() && own_events.len() <= FRIEND_DECISION_HISTORY_EVENTS)
        .then(|| RelationshipLaneEvents::new(own_events))
        .transpose()?;
    Ok(Some((request_id, requested, history)))
}

/// The newest of `requests` that is not the contact's accepted one, not answered, and not
/// older than [`RESYNC_WINDOW_MS`] at `now_ms`.
pub(super) fn newest_unanswered(
    requests: Vec<(FriendRequestId, RequestPlain)>,
    answered: &BTreeSet<FriendRequestId>,
    accepted: Option<FriendRequestId>,
    now_ms: u64,
) -> Option<(FriendRequestId, RequestPlain)> {
    let cutoff = now_ms.saturating_sub(RESYNC_WINDOW_MS);
    requests
        .into_iter()
        .filter(|(request_id, event)| {
            Some(*request_id) != accepted
                && !answered.contains(request_id)
                && event.created_at >= cutoff
        })
        .max_by_key(|(_, event)| event.created_at)
}

/// The request an acceptance, withdrawal or removal answers.
fn request_id_of(
    body: &hub_core::relationship::RelationshipEventIdBody,
) -> Result<Option<FriendRequestId>, ResyncError> {
    let bytes = body.event_body.as_slice();
    Ok(Some(match body.event_kind {
        RelationshipEventKind::CONTACT_ACCEPTED => {
            decode_canonical_body::<RelationshipContactAccepted>(bytes)?.request_id
        }
        RelationshipEventKind::REQUEST_WITHDRAWN => {
            decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)?.request_id
        }
        RelationshipEventKind::CONTACT_REMOVED => {
            decode_canonical_body::<RelationshipContactRemoved>(bytes)?.request_id
        }
        _ => return Ok(None),
    }))
}
