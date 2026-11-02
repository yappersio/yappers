//! Current lane, contact and local-device checks for explicit friend actions.
use super::*;
/// Plan slice S40c: every friendship `local_account` and `peer_account` still
/// hold in public, as (its acceptance, its request): an acceptance on a lane
/// of the pair, in either direction, that no removal on any lane of the pair
/// names -- read from every lane this device holds that the account view
/// trusts. A block hides the contact from the local account alone; each of
/// these the peer still shows as a friendship until a removal ends it. A
/// relationship publication in flight leaves the current view unpublished
/// until it completes, so the view is read once it settles.
pub(crate) fn standing_friendships(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<Vec<(RelationshipEventId, FriendRequestId)>, AcceptFriendRequestError> {
    let (view, _) = app.friend_view(local_account, crate::SettleWait::Wait)?;
    let checkpoint = view.checkpoint();
    let mut accepted = BTreeMap::new();
    let mut removed = BTreeSet::new();
    for head in checkpoint.snapshot.id_body.relationship_heads.as_slice() {
        let direction = (head.event_account, head.peer_account);
        if direction != (local_account, peer_account) && direction != (peer_account, local_account)
        {
            continue;
        }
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
            let body = &event.unsigned.id_body;
            let bytes = body.event_body.as_slice();
            if body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED {
                let selected = decode_canonical_body::<RelationshipContactAccepted>(bytes)?;
                accepted.insert(event.unsigned.event_id, selected.request_id);
            } else if body.event_kind == RelationshipEventKind::CONTACT_REMOVED {
                let selected = decode_canonical_body::<RelationshipContactRemoved>(bytes)?;
                removed.insert(selected.accepted_event_id);
            }
        }
    }
    Ok(accepted
        .into_iter()
        .filter(|(event_id, _)| !removed.contains(event_id))
        .collect())
}

pub(super) fn next_lane_seq(
    previous: Option<&SignedRelationshipEvent>,
) -> Result<u16, AcceptFriendRequestError> {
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
