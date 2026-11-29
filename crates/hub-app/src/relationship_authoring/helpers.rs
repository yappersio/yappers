//! Current lane, contact and local-device checks for explicit friend actions.
use super::*;
use hub_core::{
    codec::decode_canonical_body,
    document::RelationshipDocumentIdBody,
    mailbox::request::RequestPlain,
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipRequestWithdrawn,
    },
    relationship_publication::RelationshipDocumentRecordKind,
    view::TrustedRelationshipLaneHead,
};

/// The relationship heads of `local_account`'s account view, bucketed by the peer they face: one
/// read of the account view serves every blocked or ignored peer of a pass. Both sides' heads are
/// kept, because the per-peer memory of an evidence load keys on all of them.
pub(crate) fn relationship_heads_by_peer(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    local_account: AccountId,
) -> BTreeMap<AccountId, Vec<TrustedRelationshipLaneHead>> {
    let mut heads: BTreeMap<AccountId, Vec<TrustedRelationshipLaneHead>> = BTreeMap::new();
    for head in checkpoint.snapshot.id_body.relationship_heads.as_slice() {
        let peer_account = if head.event_account == local_account {
            head.peer_account
        } else {
            head.event_account
        };
        heads.entry(peer_account).or_default().push(head.clone());
    }
    heads
}

/// Plan slice S40c: every friendship `local_account` and `peer_account` still
/// hold in public, as (its acceptance, its request), read once the view has settled.
pub(crate) fn standing_friendships(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Vec<(RelationshipEventId, FriendRequestId)>, AcceptFriendRequestError> {
    let (view, _) = app.friend_view(local_account, crate::SettleWait::Wait)?;
    standing_friendships_in_view(app, view.checkpoint(), local_account, peer_account)
}

/// [`standing_friendships`] over a view already read for a whole pass: every acceptance the
/// relationship reduction accepted against a real request and no accepted removal ended,
/// whichever side wrote it.
pub(crate) fn standing_friendships_in_view(
    app: &HubApp,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Vec<(RelationshipEventId, FriendRequestId)>, AcceptFriendRequestError> {
    // An explicit unfriend ends any friendship standing in public, whichever side accepted it.
    let accepted = crate::account_view_publication::accepted_pair_events(
        app.store(),
        local_account,
        peer_account,
        checkpoint,
    )
    .map_err(|error| {
        AcceptFriendRequestError::Rebuild(crate::RebuildAccountViewError::from(error))
    })?;
    Ok(standing_from_accepted(accepted))
}

/// Every request `local_account` sent `peer_account` that no acceptance, withdrawal or removal
/// on either side's lane answers, as (its id, its requested node). Ending a friendship
/// withdraws them (claim 5): after crossed requests the friendship stands on the peer's request,
/// and the local account's own request, still open beside it, would otherwise come back as
/// pending once the removal ends the friendship inside its clock-skew window -- and stand as
/// consent for the removed peer's next request.
pub(crate) fn open_own_requests(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Vec<(FriendRequestId, RelationshipEventId)>, AcceptFriendRequestError> {
    let body = RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local_account,
        peer_account,
        generation: 1,
    };
    let descriptor = hub_store::RelationshipDocumentDescriptor::new(body.clone())?;
    let Some(snapshot) = app.store().documents().get_relationship(&descriptor)? else {
        return Ok(Vec::new());
    };
    let mut document = hub_viewbase::RelationshipDocument::load(body, &snapshot.bytes)?;
    let mut requests = Vec::new();
    let mut answered = BTreeSet::new();
    for record in document.records()? {
        if record.record_kind == RelationshipDocumentRecordKind::MAILBOX_REQUEST {
            if let (Ok(request), Some(event_id)) = (
                decode_canonical_body::<RequestPlain>(record.value.as_slice()),
                record.event_id,
            ) && request.sender == local_account
                && request.recipient == peer_account
            {
                requests.push((FriendRequestId::from_bytes(request.request_id), event_id));
            }
            continue;
        }
        if record.record_kind != RelationshipDocumentRecordKind::RELATIONSHIP_EVENT {
            continue;
        }
        let event = decode_canonical_body::<SignedRelationshipEvent>(record.value.as_slice())?;
        let id_body = &event.unsigned.id_body;
        let bytes = id_body.event_body.as_slice();
        let request = match id_body.event_kind {
            RelationshipEventKind::CONTACT_ACCEPTED => {
                decode_canonical_body::<RelationshipContactAccepted>(bytes)
                    .ok()
                    .map(|body| body.request_id)
            }
            RelationshipEventKind::REQUEST_WITHDRAWN => {
                decode_canonical_body::<RelationshipRequestWithdrawn>(bytes)
                    .ok()
                    .map(|body| body.request_id)
            }
            RelationshipEventKind::CONTACT_REMOVED => {
                decode_canonical_body::<RelationshipContactRemoved>(bytes)
                    .ok()
                    .map(|body| body.request_id)
            }
            _ => None,
        };
        answered.extend(request);
    }
    requests.retain(|(request_id, _)| !answered.contains(request_id));
    requests.sort_unstable();
    requests.dedup();
    Ok(requests)
}

/// The standing friendships one pass owes a removal, by peer.
pub(crate) type OwedStandingFriendships = Vec<(AccountId, StandingFriendships)>;

/// One peer's standing friendships as (its acceptance, its request).
pub(crate) type StandingFriendships = Vec<(RelationshipEventId, FriendRequestId)>;

/// The sorted event ids of every relationship head of one pair, both authors included. A new
/// lane or a new head event changes the list, so the per-peer memory misses and the pass looks
/// at the evidence again.
fn head_event_ids(heads: &[TrustedRelationshipLaneHead]) -> Vec<RelationshipEventId> {
    let mut ids = heads.iter().map(|head| head.event_id).collect::<Vec<_>>();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Every blocked or ignored peer of one pass whose friendship still stands, with the standing
/// friendship to remove. The acceptance may sit on either side's lane: a block made while the
/// local account's own request was unanswered, answered by the peer afterwards, leaves the
/// peer's acceptance standing, and the peer would show a friend forever. Only acceptances the
/// relationship reduction accepted against a real request count (REL-2), so a peer cannot make
/// this device author a removal with events of its own: each needs a request of this account,
/// and each standing acceptance is removed once. One account-view evidence load serves every
/// peer (REL-3); a peer whose current heads the previous load found no friendship under never
/// reaches it.
pub(crate) fn standing_friendships_for_peers(
    app: &HubApp,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    local_account: AccountId,
    peers: &[AccountId],
    heads_by_peer: &BTreeMap<AccountId, Vec<TrustedRelationshipLaneHead>>,
    friendship_endings: &mut BTreeMap<AccountId, Vec<RelationshipEventId>>,
) -> Result<OwedStandingFriendships, AcceptFriendRequestError> {
    let mut owing = Vec::new();
    for peer in peers {
        let heads = heads_by_peer.get(peer).map_or(&[][..], Vec::as_slice);
        if !has_unremoved_acceptance(app, local_account, heads)? {
            continue;
        }
        let head_ids = head_event_ids(heads);
        if friendship_endings.get(peer) == Some(&head_ids) {
            continue;
        }
        owing.push((*peer, head_ids));
    }
    if owing.is_empty() {
        return Ok(Vec::new());
    }
    let evidence = crate::account_view_publication::PairRequestEvidence::load(
        app.store(),
        local_account,
        checkpoint,
    )
    .map_err(|error| {
        AcceptFriendRequestError::Rebuild(crate::RebuildAccountViewError::from(error))
    })?;
    let mut standing = Vec::with_capacity(owing.len());
    for (peer, head_ids) in owing {
        let accepted = evidence
            .accepted_pair_events(app.store(), local_account, peer)
            .map_err(|error| {
                AcceptFriendRequestError::Rebuild(crate::RebuildAccountViewError::from(error))
            })?;
        let friendships = standing_from_accepted(accepted);
        if friendships.is_empty() {
            friendship_endings.insert(peer, head_ids);
        } else {
            friendship_endings.remove(&peer);
            standing.push((peer, friendships));
        }
    }
    Ok(standing)
}

/// Whether the pair's lanes among `heads` hold an acceptance, on either side's lane, that no
/// removal on the local account's own lanes ended: the cheap screen before the evidence load.
/// A peer's removal never clears the screen: only the relationship reduction decides whether it
/// stands, and its answer is remembered per pass instead.
fn has_unremoved_acceptance(
    app: &HubApp,
    local_account: AccountId,
    heads: &[TrustedRelationshipLaneHead],
) -> Result<bool, AcceptFriendRequestError> {
    let mut accepted = BTreeSet::new();
    let mut removed = BTreeSet::new();
    for head in heads {
        let selector = RelationshipLaneSelector {
            event_account: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
        };
        let Some(lane) = app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
        else {
            continue;
        };
        for event in &lane.events {
            match event.unsigned.id_body.event_kind {
                RelationshipEventKind::CONTACT_ACCEPTED => {
                    accepted.insert(event.unsigned.event_id);
                }
                RelationshipEventKind::CONTACT_REMOVED if head.event_account == local_account => {
                    if let Ok(body) = decode_canonical_body::<RelationshipContactRemoved>(
                        event.unsigned.id_body.event_body.as_slice(),
                    ) {
                        removed.insert(body.accepted_event_id);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(accepted.iter().any(|event| !removed.contains(event)))
}

fn standing_from_accepted(
    accepted: Vec<hub_viewbase::AcceptedPairRelationshipEvent>,
) -> Vec<(RelationshipEventId, FriendRequestId)> {
    let removed = accepted
        .iter()
        .filter(|event| event.kind == hub_viewbase::PublicRelationshipEventKind::Removed)
        .filter_map(|event| event.referenced_event_id)
        .collect::<BTreeSet<_>>();
    accepted
        .into_iter()
        .filter(|event| {
            event.kind == hub_viewbase::PublicRelationshipEventKind::Accepted
                && !removed.contains(&event.event_id)
        })
        .map(|event| (event.event_id, event.request_id))
        .collect()
}

pub(super) fn next_lane_seq(
    previous: Option<&SignedRelationshipEvent>,
) -> Result<u32, AcceptFriendRequestError> {
    previous.map_or(Ok(1), |event| {
        event
            .unsigned
            .id_body
            .lane_seq
            .checked_add(1)
            .ok_or(AcceptFriendRequestError::LaneSequenceExhausted)
    })
}

/// `event`'s active lane proof: `reduction`'s verified events in the
/// (lane position, event id) order the proof's shape requires. The reduction
/// keeps them by event id alone, which differs from that order once the lane
/// holds two events -- a new request after an accepted one, as after an
/// unblock (plan slice S40b).
pub(super) fn active_lane_proof(
    reduction: &hub_viewbase::RelationshipLaneReduction,
    event: &SignedRelationshipEvent,
) -> Result<RelationshipLaneProofCarrier, AcceptFriendRequestError> {
    let mut events = reduction.verified_events().to_vec();
    events.sort_by_key(|event| (event.unsigned.id_body.lane_seq, event.unsigned.event_id));
    Ok(RelationshipLaneProofCarrier::active(
        RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(events)?,
        },
    ))
}

pub(super) fn require_accepted_event(
    reduction: &hub_viewbase::RelationshipLaneReduction,
    event: &SignedRelationshipEvent,
) -> Result<(), AcceptFriendRequestError> {
    if reduction
        .accepted()
        .iter()
        .any(|accepted| accepted == event)
    {
        Ok(())
    } else {
        Err(AcceptFriendRequestError::EventRejected)
    }
}

pub(super) fn require_contact_state(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
    request_id: FriendRequestId,
    state: ContactState,
    delivery_id: hub_core::ids::DeliveryId,
) -> Result<(), AcceptFriendRequestError> {
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .and_then(|index| checkpoint.snapshot.id_body.contacts.as_slice().get(index));
    if contact
        .is_some_and(|contact| contact.state == state && contact.request_id == Some(request_id))
    {
        Ok(())
    } else {
        Err(AcceptFriendRequestError::AuthoredViewMissing { delivery_id })
    }
}

pub(super) fn require_accepted_contact(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    peer_account: AccountId,
    delivery_id: hub_core::ids::DeliveryId,
) -> Result<(), AcceptFriendRequestError> {
    let contacts = checkpoint.snapshot.id_body.contacts.as_slice();
    contacts
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .and_then(|index| contacts.get(index))
        .filter(|contact| contact.state == ContactState::ACCEPTED)
        .map(|_| ())
        .ok_or(AcceptFriendRequestError::AuthoredViewMissing { delivery_id })
}

pub(super) fn validate_local_device(
    local: &ValidatedManifestAuthority,
    device: &DeviceKeyBundle,
) -> Result<(), AcceptFriendRequestError> {
    crate::friend_ingress::check_local_device(&local.manifest, device).map_err(
        |check| match check {
            crate::friend_ingress::LocalDeviceCheck::Inactive => {
                AcceptFriendRequestError::LocalDeviceInactive
            }
            crate::friend_ingress::LocalDeviceCheck::KeyMismatch => {
                AcceptFriendRequestError::LocalDeviceKeyMismatch
            }
        },
    )
}
