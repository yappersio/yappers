#[path = "support/forward_region.rs"]
#[allow(unused_imports, unused_macros)] // The event region always holds its incarnation.
mod forward_region;
#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

#[test]
fn relationship_region_is_forwarded_and_committed_to_the_event_id() {
    // The region always holds the event's incarnation (L11), so an unknown field is added
    // beside it: an ignorable one is kept byte for byte and committed to the event id.
    let mut value = removed_event(account(1), account(2), device(3), manifest(4)).unsigned;
    let original_id = value.event_id;
    // The region is its length (34), then field 3: the 32-byte incarnation.
    let mut bytes = encode_canonical_body(&value.id_body).unwrap();
    let at = bytes.len() - 35;
    assert_eq!(bytes[at..at + 3], [34, 3, 32]);
    bytes[at] = 34 + 3;
    bytes.extend([4, 1, 7]);
    value.id_body = decode_canonical_body(&bytes).unwrap();
    let changed = derive_relationship_event_id(&value.id_body).unwrap();
    assert_ne!(changed, original_id);
    value.event_id = changed;
    let encoded = encode_canonical_body(&value).unwrap();
    let decoded = forward_region::decode_like(&value, &encoded).unwrap();
    assert_eq!(decoded.event_id, changed);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
}

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::decode_canonical_body,
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, FriendRequestId, ManifestId, RelationshipEventId},
    relationship::{
        RelationshipContactAccepted, RelationshipContactRemoved, RelationshipEventBody,
        RelationshipEventIdBody, RelationshipEventUnsigned, RelationshipLaneEvents,
        RelationshipLaneProof, RelationshipRequestWithdrawn, RelationshipShapeError,
        SignedRelationshipEvent, derive_relationship_event_id,
    },
    wire::{Ed25519Signature, RelationshipEventKind, WireVersion},
};

fn account(marker: u8) -> AccountId {
    AccountId::from_bytes([marker; 32])
}

fn device(marker: u8) -> DeviceId {
    DeviceId::from_bytes([marker; 32])
}

fn manifest(marker: u8) -> ManifestId {
    ManifestId::from_bytes([marker; 32])
}

fn request(marker: u8) -> FriendRequestId {
    FriendRequestId::from_bytes([marker; 16])
}

fn event_id(marker: u8) -> RelationshipEventId {
    RelationshipEventId::from_bytes([marker; 32])
}

#[test]
fn thirty_two_causal_parents_fit_signed_event_cap() {
    let parents = (1..=32).map(event_id).collect::<Vec<_>>();
    let event = signed_event(
        account(1),
        account(2),
        device(3),
        1,
        manifest(4),
        1,
        None,
        parents,
        RelationshipEventKind::CONTACT_REMOVED,
        selected_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request(1),
            peer_account: account(2),
            accepted_event_id: event_id(1),
        }),
    );
    let encoded = encode_canonical_body(&event).unwrap();
    assert!(encoded.len() > 1_024);
    assert!(encoded.len() <= 2_048);
}

fn selected_body<T: hub_core::codec::CanonicalBody>(body: &T) -> RelationshipEventBody {
    BoundedBytes::new(encode_canonical_body(body).unwrap()).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn signed_event(
    owner: AccountId,
    peer: AccountId,
    author: DeviceId,
    generation: u32,
    author_manifest: ManifestId,
    lane_seq: u32,
    previous_event_id: Option<RelationshipEventId>,
    causal_parents: Vec<RelationshipEventId>,
    event_kind: RelationshipEventKind,
    event_body: RelationshipEventBody,
) -> SignedRelationshipEvent {
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: owner,
        peer_account: peer,
        author_device_id: author,
        author_device_generation: generation,
        author_manifest_id: author_manifest,
        lane_seq,
        previous_event_id,
        causal_parents: BoundedVec::new(causal_parents).unwrap(),
        created_at_ms: 1_700_000_000_000 + u64::from(lane_seq),
        event_kind,
        event_body,
    };
    let id = derive_relationship_event_id(&id_body).unwrap();
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([0x5a; 64]),
    }
}

fn removed_event(
    owner: AccountId,
    peer: AccountId,
    author: DeviceId,
    author_manifest: ManifestId,
) -> SignedRelationshipEvent {
    signed_event(
        owner,
        peer,
        author,
        1,
        author_manifest,
        1,
        None,
        vec![event_id(1)],
        RelationshipEventKind::CONTACT_REMOVED,
        selected_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request(1),
            peer_account: peer,
            accepted_event_id: event_id(1),
        }),
    )
}

fn accepted_event(
    first: &SignedRelationshipEvent,
    author_manifest: ManifestId,
) -> SignedRelationshipEvent {
    let first_id = first.unsigned.event_id;
    let selector = &first.unsigned.id_body;
    signed_event(
        selector.account_id,
        selector.peer_account,
        selector.author_device_id,
        selector.author_device_generation,
        author_manifest,
        2,
        Some(first_id),
        vec![first_id],
        RelationshipEventKind::CONTACT_ACCEPTED,
        selected_body(&RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request(1),
            peer_account: selector.peer_account,
            requested_event_id: first_id,
        }),
    )
}

fn proof(
    target_event_id: RelationshipEventId,
    events: Vec<SignedRelationshipEvent>,
) -> RelationshipLaneProof {
    RelationshipLaneProof {
        version: WireVersion::new(),
        target_event_id,
        events: RelationshipLaneEvents::new(events).unwrap(),
    }
}

#[test]
fn all_three_selected_bodies_are_canonical_and_wire_ordered() {
    let peer = account(2);
    let reference = event_id(3);
    let accepted = RelationshipContactAccepted {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request(4),
        peer_account: peer,
        requested_event_id: reference,
    };
    let withdrawn = RelationshipRequestWithdrawn {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request(4),
        peer_account: peer,
        requested_event_id: reference,
    };
    let removed = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request(4),
        peer_account: peer,
        accepted_event_id: reference,
    };

    assert_eq!(
        decode_canonical_body::<RelationshipContactAccepted>(
            &encode_canonical_body(&accepted).unwrap()
        )
        .unwrap(),
        accepted
    );
    assert_eq!(
        decode_canonical_body::<RelationshipRequestWithdrawn>(
            &encode_canonical_body(&withdrawn).unwrap()
        )
        .unwrap(),
        withdrawn
    );
    assert_eq!(
        decode_canonical_body::<RelationshipContactRemoved>(
            &encode_canonical_body(&removed).unwrap()
        )
        .unwrap(),
        removed
    );
}

#[test]
fn event_id_uses_exact_canonical_body_and_domain() {
    let event = removed_event(account(1), account(2), device(3), manifest(4));
    let canonical = encode_canonical_body(&event.unsigned.id_body).unwrap();
    let expected = blake3::derive_key(IdentifierDomain::RelationshipEvent.as_str(), &canonical);
    assert_eq!(event.unsigned.event_id.into_bytes(), expected);
    assert_eq!(event.validate_integrity(), Ok(()));
    assert_eq!(
        decode_canonical_body::<SignedRelationshipEvent>(&encode_canonical_body(&event).unwrap())
            .unwrap(),
        event
    );
}

#[test]
fn event_shape_rejects_invalid_selector_sequence_and_parent_order() {
    let mut event = removed_event(account(1), account(2), device(3), manifest(4));
    event.unsigned.id_body.peer_account = account(1);
    assert_eq!(
        event.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::OwnerEqualsPeer)
    );

    event = removed_event(account(1), account(2), device(3), manifest(4));
    event.unsigned.id_body.author_device_generation = 0;
    assert_eq!(
        event.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::InvalidDeviceGeneration)
    );

    event.unsigned.id_body.author_device_generation = 1;
    event.unsigned.id_body.lane_seq = 0;
    assert_eq!(
        event.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::InvalidLaneSequence)
    );
    event.unsigned.id_body.lane_seq = 1;
    event.unsigned.id_body.previous_event_id = Some(event_id(9));
    assert_eq!(
        event.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::InvalidPreviousEvent)
    );
    event.unsigned.id_body.lane_seq = 65;
    assert_eq!(
        event.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::InvalidLaneSequence)
    );

    event.unsigned.id_body.lane_seq = 2;
    event.unsigned.id_body.causal_parents =
        BoundedVec::new(vec![event_id(2), event_id(1)]).unwrap();
    assert_eq!(
        event.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::CausalParentsNotSortedUnique)
    );
}

#[test]
fn selected_body_must_match_kind_peer_and_typed_parent() {
    let owner = account(1);
    let peer = account(2);
    let author = device(3);
    let author_manifest = manifest(4);
    let first = removed_event(owner, peer, author, author_manifest);
    let first_id = first.unsigned.event_id;

    let mut wrong_kind = accepted_event(&first, author_manifest);
    wrong_kind.unsigned.id_body.event_body = BoundedBytes::new(vec![1, 0]).unwrap();
    assert_eq!(
        wrong_kind.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::InvalidEventBody)
    );

    let wrong_peer_body = RelationshipContactAccepted {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: request(1),
        peer_account: account(9),
        requested_event_id: first_id,
    };
    let mut wrong_peer = accepted_event(&first, author_manifest);
    wrong_peer.unsigned.id_body.event_body = selected_body(&wrong_peer_body);
    assert_eq!(
        wrong_peer.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::SelectedBodyPeerMismatch)
    );

    let mut missing_parent = accepted_event(&first, author_manifest);
    missing_parent.unsigned.id_body.causal_parents = BoundedVec::new(Vec::new()).unwrap();
    assert_eq!(
        missing_parent.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::ReferencedEventNotCausalParent)
    );
}

#[test]
fn unsigned_and_signed_wrappers_reject_identifier_mismatch() {
    let mut event = removed_event(account(1), account(2), device(3), manifest(4));
    event.unsigned.event_id = event_id(99);
    assert_eq!(
        event.unsigned.validate_integrity(),
        Err(RelationshipShapeError::IdentifierMismatch)
    );
    assert_eq!(
        event.validate_integrity(),
        Err(RelationshipShapeError::IdentifierMismatch)
    );
    assert!(encode_canonical_body(&event).is_err());
}

#[test]
fn active_proof_accepts_sorted_predecessor_complete_lane() {
    let author_manifest = manifest(4);
    let first = removed_event(account(1), account(2), device(3), author_manifest);
    let second = accepted_event(&first, author_manifest);
    let target = second.unsigned.event_id;
    let value = proof(target, vec![first, second]);

    assert_eq!(value.validate_shape(), Ok(()));
    assert_eq!(
        decode_canonical_body::<RelationshipLaneProof>(&encode_canonical_body(&value).unwrap())
            .unwrap(),
        value
    );
}

#[test]
fn active_proof_rejects_sort_target_selector_and_anchor_violations() {
    let author_manifest = manifest(4);
    let first = removed_event(account(1), account(2), device(3), author_manifest);
    let second = accepted_event(&first, author_manifest);

    let unsorted = proof(
        second.unsigned.event_id,
        vec![second.clone(), first.clone()],
    );
    assert_eq!(
        unsorted.validate_shape(),
        Err(RelationshipShapeError::ProofEventsNotSortedUnique)
    );

    let missing_target = proof(event_id(99), vec![first.clone(), second.clone()]);
    assert_eq!(
        missing_target.validate_shape(),
        Err(RelationshipShapeError::TargetEventMissing)
    );

    let other_lane = removed_event(account(1), account(9), device(3), author_manifest);
    let mut mixed = vec![first.clone(), other_lane];
    mixed.sort_by_key(|event| (event.unsigned.id_body.lane_seq, event.unsigned.event_id));
    let mixed = proof(first.unsigned.event_id, mixed);
    assert_eq!(
        mixed.validate_shape(),
        Err(RelationshipShapeError::MixedLaneSelector)
    );

    let changed_anchor = accepted_event(&first, manifest(8));
    let changed = proof(
        changed_anchor.unsigned.event_id,
        vec![first.clone(), changed_anchor],
    );
    assert_eq!(
        changed.validate_shape(),
        Err(RelationshipShapeError::ChangedAuthorizationAnchor)
    );
}

#[test]
fn active_proof_requires_every_named_predecessor_at_adjacent_sequence() {
    let author_manifest = manifest(4);
    let first = removed_event(account(1), account(2), device(3), author_manifest);
    let second = accepted_event(&first, author_manifest);
    let only_second = proof(second.unsigned.event_id, vec![second]);
    assert_eq!(
        only_second.validate_shape(),
        Err(RelationshipShapeError::MissingPredecessor)
    );

    let first_id = first.unsigned.event_id;
    let bad_third = signed_event(
        account(1),
        account(2),
        device(3),
        1,
        author_manifest,
        3,
        Some(first_id),
        vec![first_id],
        RelationshipEventKind::REQUEST_WITHDRAWN,
        selected_body(&RelationshipRequestWithdrawn {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request(1),
            peer_account: account(2),
            requested_event_id: first_id,
        }),
    );
    let bad_sequence = proof(bad_third.unsigned.event_id, vec![first, bad_third]);
    assert_eq!(
        bad_sequence.validate_shape(),
        Err(RelationshipShapeError::InvalidPredecessorSequence)
    );
}

#[test]
fn an_unknown_odd_relationship_kind_needs_a_newer_app() {
    // Only an even unknown kind is an ignorable lane link. An odd kind is one an older build
    // must refuse, never skip, so a newer state-changing kind can be allocated.
    let first = removed_event(account(1), account(2), device(3), manifest(4));
    let selector = &first.unsigned.id_body;
    let id_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id: selector.account_id,
        peer_account: selector.peer_account,
        author_device_id: selector.author_device_id,
        author_device_generation: selector.author_device_generation,
        author_manifest_id: manifest(4),
        lane_seq: 2,
        previous_event_id: Some(first.unsigned.event_id),
        causal_parents: BoundedVec::new(vec![first.unsigned.event_id]).unwrap(),
        created_at_ms: 1_700_000_000_002,
        event_kind: RelationshipEventKind::from_code(9).unwrap(),
        event_body: BoundedBytes::new(vec![0xa5; 5]).unwrap(),
    };
    // An older build cannot derive a meaningful id for the refused kind; it reports the kind
    // before any identifier check, which is the point of the test.
    let newer = SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: event_id(99),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([0x5a; 64]),
    };
    assert_eq!(
        newer.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::Unknown(9))
    );
    // Simulate the newer build's bytes: the carrier may pass an unknown body through.
    let bytes = hub_core::codec::encode_canonical_body_preserving_unknown(&newer).unwrap();
    assert!(matches!(
        decode_canonical_body::<SignedRelationshipEvent>(&bytes),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::Kind(9)
        ))
    ));
}

#[test]
fn an_event_of_a_newer_even_kind_is_a_lane_link_with_an_opaque_body() {
    // A newer build's even kind decodes as a signed lane link: counted, chained and verifiable,
    // its body opaque to this build.
    let first = removed_event(account(1), account(2), device(3), manifest(4));
    let selector = &first.unsigned.id_body;
    let newer = signed_event(
        selector.account_id,
        selector.peer_account,
        selector.author_device_id,
        selector.author_device_generation,
        manifest(4),
        2,
        Some(first.unsigned.event_id),
        vec![first.unsigned.event_id],
        RelationshipEventKind::from_code(6).unwrap(),
        BoundedBytes::new(vec![0xa5; 5]).unwrap(),
    );
    assert!(!newer.unsigned.id_body.event_kind.is_known());
    assert_eq!(newer.validate_integrity(), Ok(()));
    assert_eq!(
        decode_canonical_body::<SignedRelationshipEvent>(&encode_canonical_body(&newer).unwrap())
            .unwrap(),
        newer
    );
    let lane = proof(newer.unsigned.event_id, vec![first.clone(), newer.clone()]);
    assert_eq!(lane.validate_shape(), Ok(()));

    // Its lane position stays checked, and the retired kind never decodes.
    let mut unordered = newer;
    unordered.unsigned.id_body.lane_seq = 0;
    assert_eq!(
        unordered.unsigned.id_body.validate_shape(),
        Err(RelationshipShapeError::InvalidLaneSequence)
    );
    assert!(RelationshipEventKind::from_code(1).is_none());
    assert!(postcard::from_bytes::<RelationshipEventKind>(&[1]).is_err());
}

/// Re-signs `event`'s id body with `incarnation` as its claimed incarnation (or none).
fn with_incarnation(
    event: &SignedRelationshipEvent,
    incarnation: Option<RelationshipEventId>,
) -> SignedRelationshipEvent {
    let mut id_body = event.unsigned.id_body.clone();
    id_body.ext.incarnation = incarnation;
    SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body)
                .unwrap_or(RelationshipEventId::from_bytes([0; 32])),
            id_body,
        },
        device_signature: event.device_signature,
    }
}

/// L11: every relationship event names its incarnation (extension field 3); one without it,
/// or naming the all-zero id, is refused, and the field is part of the event id.
#[test]
fn every_relationship_event_names_its_incarnation() {
    let event = removed_event(account(1), account(2), device(3), manifest(4));
    assert_eq!(event.unsigned.id_body.validate_shape(), Ok(()));
    let mut missing = event.unsigned.id_body.clone();
    missing.ext.incarnation = None;
    assert_eq!(
        missing.validate_shape(),
        Err(RelationshipShapeError::MissingIncarnation)
    );
    let mut zero = event.unsigned.id_body.clone();
    zero.ext.incarnation = Some(RelationshipEventId::from_bytes([0; 32]));
    assert_eq!(
        zero.validate_shape(),
        Err(RelationshipShapeError::MissingIncarnation)
    );
    let other = with_incarnation(&event, Some(event_id(9)));
    assert_ne!(other.unsigned.event_id, event.unsigned.event_id);
    assert_eq!(other.unsigned.id_body.incarnation(), event_id(9));
    assert_eq!(other.validate_integrity(), Ok(()));
}

/// L11: an incarnation's lane is its own: a proof never mixes two incarnations of one device's
/// lane, so a new incarnation's lane starts afresh instead of forking the old one.
#[test]
fn a_lane_proof_never_mixes_incarnations() {
    let author_manifest = manifest(4);
    let first = removed_event(account(1), account(2), device(3), author_manifest);
    let second = accepted_event(&first, author_manifest);
    let crossed = with_incarnation(&second, Some(event_id(9)));
    let target = crossed.unsigned.event_id;
    let mut events = vec![first, crossed];
    events.sort_by_key(hub_core::relationship::event_sort_key);
    assert_eq!(
        proof(target, events).validate_shape(),
        Err(RelationshipShapeError::MixedLaneSelector)
    );
}
