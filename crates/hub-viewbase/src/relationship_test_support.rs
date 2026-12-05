//! Isolated model fixtures keep admitted request nodes distinct from signed lane decisions.
#![allow(clippy::unwrap_used)]
use crate::{
    relationship_direction::{AcceptedRelationshipEvent, RelationshipDirectionReduction},
    relationship_pair::{AcceptedPairRelationshipEvent, PublicRelationshipEventKind},
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, FriendRequestId, ManifestId, RelationshipEventId},
    relationship::{
        RelationshipCausalParents, RelationshipContactAccepted, RelationshipContactRemoved,
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipRequestWithdrawn,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    view::RelationshipEventProvenance,
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};
#[derive(Clone)]
pub(crate) enum TestEvent {
    Request(AcceptedPairRelationshipEvent),
    Lane(SignedRelationshipEvent),
}
pub(crate) fn direction(
    event_account: AccountId,
    peer_account: AccountId,
    events: Vec<TestEvent>,
) -> RelationshipDirectionReduction {
    let mut accepted = Vec::new();
    let mut requests = Vec::new();
    for event in events {
        match event {
            TestEvent::Request(request) => requests.push(request),
            TestEvent::Lane(event) => {
                let provenance = provenance(
                    event.unsigned.event_id,
                    event_account,
                    event.unsigned.id_body.author_manifest_id,
                );
                accepted.push(AcceptedRelationshipEvent::from_test(event, provenance));
            }
        }
    }
    RelationshipDirectionReduction::from_test(event_account, peer_account, accepted, requests)
}
fn provenance(
    id: RelationshipEventId,
    account: AccountId,
    manifest: ManifestId,
) -> RelationshipEventProvenance {
    RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: id,
        event_account: account,
        author_manifest_id: manifest,
        governance_heads: BoundedVec::new(Vec::new()).unwrap(),
        freeze_governance_ids: BoundedVec::new(Vec::new()).unwrap(),
    }
}
/// A request node numbered by `number`, for fixtures with more requests than markers.
pub(crate) fn numbered_request(author: AccountId, peer: AccountId, number: u16) -> TestEvent {
    let TestEvent::Request(mut request) = requested(author, peer, 1) else {
        unreachable!("requested builds a request node")
    };
    let mut id = [7_u8; 32];
    id[..2].copy_from_slice(&number.to_be_bytes());
    let mut request_id = [7_u8; 16];
    request_id[..2].copy_from_slice(&number.to_be_bytes());
    request.event_id = RelationshipEventId::from_bytes(id);
    request.request_id = FriendRequestId::from_bytes(request_id);
    request.provenance.event_id = request.event_id;
    TestEvent::Request(request)
}

pub(crate) fn requested(author: AccountId, peer: AccountId, marker: u8) -> TestEvent {
    requested_at(author, peer, marker, u64::from(marker))
}

/// [`requested`], signed as made at `created_at_ms`.
pub(crate) fn requested_at(
    author: AccountId,
    peer: AccountId,
    marker: u8,
    created_at_ms: u64,
) -> TestEvent {
    let id = RelationshipEventId::from_bytes([marker; 32]);
    TestEvent::Request(AcceptedPairRelationshipEvent {
        event_id: id,
        event_account: author,
        peer_account: peer,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        kind: PublicRelationshipEventKind::Requested,
        request_id: FriendRequestId::from_bytes([marker; 16]),
        referenced_event_id: None,
        causal_parents: Vec::new(),
        provenance: provenance(
            id,
            author,
            ManifestId::from_bytes([marker.wrapping_add(10); 32]),
        ),
        created_at_ms,
        supersedes: None,
        incarnation: id,
    })
}

/// A request node of `author` that supersedes `earlier` (its newest node the author held).
pub(crate) fn requested_superseding(
    author: AccountId,
    peer: AccountId,
    marker: u8,
    created_at_ms: u64,
    earlier: &TestEvent,
) -> TestEvent {
    let TestEvent::Request(mut node) = requested_at(author, peer, marker, created_at_ms) else {
        unreachable!("requested builds a request node")
    };
    node.supersedes = Some(event_id(earlier));
    TestEvent::Request(node)
}

pub(crate) fn accepted(
    author: AccountId,
    peer: AccountId,
    request: &TestEvent,
    marker: u8,
) -> TestEvent {
    accepted_after(author, peer, request, &[], marker)
}

/// An acceptance of `request` that also names `seen` as causal parents.
pub(crate) fn accepted_after(
    author: AccountId,
    peer: AccountId,
    request: &TestEvent,
    seen: &[&TestEvent],
    marker: u8,
) -> TestEvent {
    let mut parents: Vec<_> = seen.iter().map(|event| event_id(event)).collect();
    parents.push(event_id(request));
    parents.sort_unstable();
    parents.dedup();
    let selected = RelationshipContactAccepted {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request_id(request),
        peer_account: peer,
        requested_event_id: event_id(request),
    };
    event(
        author,
        peer,
        marker,
        RelationshipEventKind::CONTACT_ACCEPTED,
        encode_canonical_body(&selected).unwrap(),
        parents,
        incarnation_of(request),
    )
}

pub(crate) fn withdrawn(
    author: AccountId,
    peer: AccountId,
    request: &TestEvent,
    marker: u8,
) -> TestEvent {
    let selected = RelationshipRequestWithdrawn {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request_id(request),
        peer_account: peer,
        requested_event_id: event_id(request),
    };
    event(
        author,
        peer,
        marker,
        RelationshipEventKind::REQUEST_WITHDRAWN,
        encode_canonical_body(&selected).unwrap(),
        vec![event_id(request)],
        incarnation_of(request),
    )
}

pub(crate) fn removed(
    author: AccountId,
    peer: AccountId,
    acceptance: &TestEvent,
    marker: u8,
) -> TestEvent {
    removed_at(author, peer, acceptance, marker, u64::from(marker))
}

/// [`removed`], signed as made at `created_at_ms`.
pub(crate) fn removed_at(
    author: AccountId,
    peer: AccountId,
    acceptance: &TestEvent,
    marker: u8,
    created_at_ms: u64,
) -> TestEvent {
    removed_after_at(author, peer, acceptance, &[], marker, created_at_ms)
}

/// A removal of `acceptance` that also names `seen` as causal parents.
pub(crate) fn removed_after(
    author: AccountId,
    peer: AccountId,
    acceptance: &TestEvent,
    seen: &[&TestEvent],
    marker: u8,
) -> TestEvent {
    removed_after_at(author, peer, acceptance, seen, marker, u64::from(marker))
}

fn removed_after_at(
    author: AccountId,
    peer: AccountId,
    acceptance: &TestEvent,
    seen: &[&TestEvent],
    marker: u8,
    created_at_ms: u64,
) -> TestEvent {
    removal_with_at(
        author,
        peer,
        acceptance,
        request_id(acceptance),
        seen,
        marker,
        created_at_ms,
    )
}

/// A removal selecting `target` as the acceptance of `request`, whatever `target` is.
pub(crate) fn removal_of(
    author: AccountId,
    peer: AccountId,
    target: &TestEvent,
    request: FriendRequestId,
    marker: u8,
) -> TestEvent {
    removal_with(author, peer, target, request, &[], marker)
}

fn removal_with(
    author: AccountId,
    peer: AccountId,
    target: &TestEvent,
    request: FriendRequestId,
    seen: &[&TestEvent],
    marker: u8,
) -> TestEvent {
    removal_with_at(
        author,
        peer,
        target,
        request,
        seen,
        marker,
        u64::from(marker),
    )
}

#[allow(clippy::too_many_arguments)]
fn removal_with_at(
    author: AccountId,
    peer: AccountId,
    target: &TestEvent,
    request: FriendRequestId,
    seen: &[&TestEvent],
    marker: u8,
    created_at_ms: u64,
) -> TestEvent {
    let mut parents: Vec<_> = seen.iter().map(|event| event_id(event)).collect();
    parents.push(event_id(target));
    parents.sort_unstable();
    parents.dedup();
    let selected = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request,
        peer_account: peer,
        accepted_event_id: event_id(target),
    };
    event_at(
        author,
        peer,
        marker,
        created_at_ms,
        RelationshipEventKind::CONTACT_REMOVED,
        encode_canonical_body(&selected).unwrap(),
        parents,
        incarnation_of(target),
    )
}

/// An event of an even kind this build does not know, with an opaque body, citing `parent`.
pub(crate) fn unknown_kind(
    author: AccountId,
    peer: AccountId,
    parent: &TestEvent,
    marker: u8,
) -> TestEvent {
    event(
        author,
        peer,
        marker,
        RelationshipEventKind::from_code(6).unwrap(),
        vec![0xa5; 4],
        vec![event_id(parent)],
        incarnation_of(parent),
    )
}

fn event(
    author: AccountId,
    peer: AccountId,
    marker: u8,
    kind: RelationshipEventKind,
    body: Vec<u8>,
    parents: Vec<RelationshipEventId>,
    incarnation: RelationshipEventId,
) -> TestEvent {
    event_at(
        author,
        peer,
        marker,
        u64::from(marker),
        kind,
        body,
        parents,
        incarnation,
    )
}

#[allow(clippy::too_many_arguments)]
fn event_at(
    author: AccountId,
    peer: AccountId,
    marker: u8,
    created_at_ms: u64,
    kind: RelationshipEventKind,
    body: Vec<u8>,
    parents: Vec<RelationshipEventId>,
    incarnation: RelationshipEventId,
) -> TestEvent {
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(incarnation, 0, None),
        version: WireVersion::new(),
        account_id: author,
        peer_account: peer,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([marker.wrapping_add(10); 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(parents).unwrap(),
        created_at_ms,
        event_kind: kind,
        event_body: BoundedBytes::new(body).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    TestEvent::Lane(SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    })
}
pub(crate) fn request_id(event: &TestEvent) -> FriendRequestId {
    match event {
        TestEvent::Request(request) => request.request_id,
        TestEvent::Lane(event) => {
            decode_canonical_body::<RelationshipContactAccepted>(
                event.unsigned.id_body.event_body.as_slice(),
            )
            .unwrap()
            .request_id
        }
    }
}
/// The incarnation `event` belongs to, which an answer to it continues (L11).
pub(crate) fn incarnation_of(event: &TestEvent) -> RelationshipEventId {
    match event {
        TestEvent::Request(request) => request.incarnation,
        TestEvent::Lane(event) => event.unsigned.id_body.incarnation(),
    }
}
pub(crate) fn event_id(event: &TestEvent) -> RelationshipEventId {
    match event {
        TestEvent::Request(request) => request.event_id,
        TestEvent::Lane(event) => event.unsigned.event_id,
    }
}

pub(crate) fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}
