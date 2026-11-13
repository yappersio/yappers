//! Current lane, contact and local-device checks for explicit friend actions.
use super::*;
use hub_core::view::TrustedRelationshipLaneHead;

/// The relationship heads of `local_account`'s own lanes, bucketed by the peer they face: one
/// read of the account view serves every blocked or ignored peer of a pass.
pub(crate) fn relationship_heads_by_peer(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    local_account: AccountId,
) -> BTreeMap<AccountId, Vec<TrustedRelationshipLaneHead>> {
    let mut heads: BTreeMap<AccountId, Vec<TrustedRelationshipLaneHead>> = BTreeMap::new();
    for head in checkpoint.snapshot.id_body.relationship_heads.as_slice() {
        if head.event_account == local_account {
            heads
                .entry(head.peer_account)
                .or_default()
                .push(head.clone());
        }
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
    let heads = relationship_heads_by_peer(view.checkpoint(), local_account);
    standing_friendships_in_view(
        app,
        view.checkpoint(),
        local_account,
        peer_account,
        heads.get(&peer_account).map_or(&[], Vec::as_slice),
    )
}

/// [`standing_friendships`] over a view already read for a whole pass: `heads` are
/// `local_account`'s own relationship heads facing `peer_account`. A removal is owed only for
/// an acceptance on the local account's own lanes that the relationship reduction accepted
/// against a real request; a peer's own acceptance never makes this device author one.
pub(crate) fn standing_friendships_in_view(
    app: &HubApp,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    local_account: AccountId,
    peer_account: AccountId,
    heads: &[TrustedRelationshipLaneHead],
) -> Result<Vec<(RelationshipEventId, FriendRequestId)>, AcceptFriendRequestError> {
    let mut has_acceptance = false;
    for head in heads {
        let selector = RelationshipLaneSelector {
            event_account: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
        };
        if app
            .store()
            .relationships()
            .load_lane(local_account, selector)?
            .is_some_and(|lane| {
                lane.events.iter().any(|event| {
                    event.unsigned.id_body.event_kind == RelationshipEventKind::CONTACT_ACCEPTED
                })
            })
        {
            has_acceptance = true;
            break;
        }
    }
    if !has_acceptance {
        return Ok(Vec::new());
    }
    let accepted = crate::account_view_publication::accepted_pair_events(
        app.store(),
        local_account,
        peer_account,
        checkpoint,
    )
    .map_err(|error| {
        AcceptFriendRequestError::Rebuild(crate::RebuildAccountViewError::from(error))
    })?;
    let removed = accepted
        .iter()
        .filter(|event| event.kind == hub_viewbase::PublicRelationshipEventKind::Removed)
        .filter_map(|event| event.referenced_event_id)
        .collect::<BTreeSet<_>>();
    Ok(accepted
        .into_iter()
        .filter(|event| {
            event.kind == hub_viewbase::PublicRelationshipEventKind::Accepted
                && event.event_account == local_account
                && !removed.contains(&event.event_id)
        })
        .map(|event| (event.event_id, event.request_id))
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
