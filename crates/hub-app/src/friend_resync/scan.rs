//! Select current request nodes and retain signed lane history for re-sync.
use super::*;
use hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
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
    let mut document =
        hub_viewbase::RelationshipDocument::load_at(body, &snapshot.heads, &snapshot.bytes)?;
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

/// DEV-03/REL-07: the peer's request that crossed with a live outgoing pending request of this
/// account. A request to someone who already requested you is an acceptance, so both sides
/// accept the other's request and the pair settles as one friendship. Our own request is
/// consent only while its lifetime runs and no later block (or restored ignore) superseded it;
/// a stale unanswered request leaves the peer's request for the person to answer.
#[allow(clippy::type_complexity)]
pub(super) fn crossed_request(
    app: &HubApp,
    checkpoint: &AccountViewCheckpoint,
    local: AccountId,
    peer: AccountId,
    now_ms: u64,
) -> Result<Option<(FriendRequestId, RequestPlain)>, ResyncError> {
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    if contacts
        .binary_search_by_key(&peer, |contact| contact.peer_account)
        .ok()
        .and_then(|index| contacts.get(index))
        .is_none_or(|contact| contact.state != ContactState::PENDING)
    {
        return Ok(None);
    }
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
    let mut document =
        hub_viewbase::RelationshipDocument::load_at(body, &snapshot.heads, &snapshot.bytes)?;
    let records = document.records()?;
    let generation_start = request_generation_start(app, local, peer, &records)?;
    // The common case is no crossed request: return before the account-wide evidence load.
    let has_outgoing = records.iter().any(|record| {
        record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST
            && decode_canonical_body::<RequestPlain>(record.value.as_slice()).is_ok_and(|request| {
                request.sender == local
                    && request.recipient == peer
                    && request_is_after_generation(request.created_at, generation_start)
            })
    });
    if !has_outgoing {
        return Ok(None);
    }
    let authorized =
        crate::account_view_publication::requested_parents(app.store(), local, peer, checkpoint)?
            .into_iter()
            .flatten()
            .collect::<BTreeSet<_>>();
    let mut incoming = Vec::new();
    let mut outgoing = Vec::new();
    let mut answered = BTreeSet::new();
    for record in &records {
        if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            let Ok(request) = decode_canonical_body::<RequestPlain>(record.value.as_slice()) else {
                continue;
            };
            if !record.event_id.is_some_and(|id| authorized.contains(&id)) {
                continue;
            }
            if request.sender == peer && request.recipient == local {
                incoming.push((FriendRequestId::from_bytes(request.request_id), request));
            } else if request.sender == local && request.recipient == peer {
                outgoing.push((
                    FriendRequestId::from_bytes(request.request_id),
                    request.created_at,
                ));
            }
            continue;
        }
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
        if let Some(request) = request_id_of(&event.unsigned.id_body)? {
            answered.insert(request);
        }
    }
    if outgoing.is_empty() {
        return Ok(None);
    }
    let restored_ignores = app.store().restored_ignores(local)?;
    let live_own_request = outgoing.iter().any(|(id, created_at)| {
        !answered.contains(id)
            && request_is_after_generation(*created_at, generation_start)
            && created_at
                .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                .is_some_and(|deadline| now_ms < deadline)
            && restored_ignores
                .get(&peer)
                .is_none_or(|ignored_at| *ignored_at <= *created_at)
    });
    if !live_own_request {
        return Ok(None);
    }
    let cutoff = now_ms.saturating_sub(RESYNC_WINDOW_MS);
    Ok(incoming
        .into_iter()
        .filter(|(id, _)| !answered.contains(id))
        .filter(|(_, request)| request_is_after_generation(request.created_at, generation_start))
        .filter(|(_, request)| request.created_at >= cutoff)
        .max_by_key(|(_, request)| request.created_at))
}

/// Whether a request signed at `created_at_ms` belongs to the generation that began at
/// `generation_start`. The peer's clock may be behind ours, so the request gets the shared
/// clock-skew allowance; a request signed well before the boundary stays in the old generation.
fn request_is_after_generation(created_at_ms: u64, generation_start: u64) -> bool {
    created_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS) > generation_start
}

/// The signed time at which the pair's current request generation began: after its latest
/// block, unblock, or removal. The contact projection applies the same rule, including the
/// shared clock-skew allowance, to requests the operations did not name (a device was offline
/// while they were signed). A crossed request pairs only inside one generation.
fn request_generation_start(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
    records: &[RelationshipDocumentRecord],
) -> Result<u64, ResyncError> {
    let mut start = 0;
    for interval in app.store().account_block_intervals(local, peer)? {
        start = start.max(interval.blocked_at_ms);
        if let Some(unblocked) = interval.unblocked_at_ms {
            start = start.max(unblocked);
        }
    }
    for record in records {
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
        if event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_REMOVED {
            start = start.max(event.unsigned.id_body.created_at_ms);
        }
    }
    Ok(start)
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
