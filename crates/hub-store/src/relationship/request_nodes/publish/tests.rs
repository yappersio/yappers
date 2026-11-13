//! Request denial scope follows its author selector and direction, never another lane.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::ids::DeviceId;
use hub_viewbase::RelationshipLaneSelector;

#[test]
fn retained_denials_cannot_suppress_another_account_device_generation_or_direction() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let tx = crate::durable_write(&store.database()).unwrap();
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let author = RelationshipLaneSelector {
        event_account: peer,
        peer_account: local,
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
    };
    // Presence is fail-closed even for future opaque denial semantics. No
    // malformed/future bytes below can grant authority or enter a document.
    tx.open_table(schema::RELATIONSHIP_LANE_QUARANTINE)
        .unwrap()
        .insert(
            keys::lane_selector_key(local, author).as_slice(),
            b"opaque denial".as_slice(),
        )
        .unwrap();
    assert!(author_denied_in_write(&tx, local, author).unwrap());
    assert!(!author_denied_in_write(&tx, AccountId::from_bytes([4; 32]), author).unwrap());
    assert!(
        !author_denied_in_write(
            &tx,
            local,
            RelationshipLaneSelector {
                device_generation: 2,
                ..author
            }
        )
        .unwrap()
    );
    assert!(
        !author_denied_in_write(
            &tx,
            local,
            RelationshipLaneSelector {
                device_id: DeviceId::from_bytes([5; 32]),
                ..author
            }
        )
        .unwrap()
    );
    let reverse = RelationshipLaneSelector {
        event_account: local,
        peer_account: peer,
        ..author
    };
    assert!(!author_denied_in_write(&tx, local, reverse).unwrap());
    tx.open_table(schema::RELATIONSHIP_SELECTOR_QUARANTINE)
        .unwrap()
        .insert(
            keys::selector_quarantine_key(local, peer, local).as_slice(),
            b"opaque direction denial".as_slice(),
        )
        .unwrap();
    assert!(
        author_denied_in_write(
            &tx,
            local,
            RelationshipLaneSelector {
                device_id: DeviceId::from_bytes([6; 32]),
                ..author
            }
        )
        .unwrap()
    );
    assert!(!author_denied_in_write(&tx, local, reverse).unwrap());
}

// The retirement tests load the same shared fixture; each test module keeps its own copy.
#[path = "../../../../../hub-core/tests/support/mailbox_request.rs"]
#[allow(dead_code, clippy::duplicate_mod)]
mod canonical;

/// The record of an (unsigned) lane event of `kind` by `author`; counting never verifies it.
fn lane_record(
    author: AccountId,
    peer: AccountId,
    marker: u8,
    kind: hub_core::wire::RelationshipEventKind,
    body: Vec<u8>,
    parent: hub_core::ids::RelationshipEventId,
) -> RelationshipDocumentRecord {
    use hub_core::{
        bounded::BoundedBytes,
        relationship::{
            RelationshipCausalParents, RelationshipEventIdBody, RelationshipEventUnsigned,
            SignedRelationshipEvent, derive_relationship_event_id,
        },
        wire::{Ed25519Signature, WireVersion},
    };
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: author,
        peer_account: peer,
        author_device_id: DeviceId::from_bytes([marker; 32]),
        author_device_generation: 1,
        author_manifest_id: hub_core::ids::ManifestId::from_bytes([marker; 32]),
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![parent]).unwrap(),
        created_at_ms: u64::from(marker),
        event_kind: kind,
        event_body: BoundedBytes::new(body).unwrap(),
    };
    let event_id = derive_relationship_event_id(&id_body).unwrap();
    RelationshipDocumentRecord::relationship_event(&SignedRelationshipEvent {
        version: WireVersion::new(),
        unsigned: RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id,
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([marker; 64]),
    })
    .unwrap()
}

/// VB-6: only the peer's own open requests count against its request-node share: a withdrawn
/// request and one whose acceptance a removal ended no longer count, so a long-lived pair whose
/// nodes are never pruned never reaches the share.
#[test]
fn only_the_peers_open_requests_count_against_its_share() {
    use hub_core::{
        codec::encode_canonical_body,
        ids::FriendRequestId,
        relationship::{
            RelationshipContactAccepted, RelationshipContactRemoved, RelationshipRequestWithdrawn,
        },
        wire::{RelationshipEventKind, WireVersion},
    };
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let manifest = hub_core::ids::ManifestId::from_bytes([3; 32]);
    let request = |sender, recipient, marker| {
        let mut request = canonical::request(sender, recipient, manifest);
        request.request_id = [marker; 16];
        RelationshipDocumentRecord::mailbox_request(&request).unwrap()
    };
    let withdrawn_node = request(peer, local, 1);
    let ended_node = request(peer, local, 2);
    let open_node = request(peer, local, 4);
    let withdrawal = lane_record(
        peer,
        local,
        5,
        RelationshipEventKind::REQUEST_WITHDRAWN,
        encode_canonical_body(&RelationshipRequestWithdrawn {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([1; 16]),
            peer_account: local,
            requested_event_id: withdrawn_node.event_id.unwrap(),
        })
        .unwrap(),
        withdrawn_node.event_id.unwrap(),
    );
    let acceptance = lane_record(
        local,
        peer,
        6,
        RelationshipEventKind::CONTACT_ACCEPTED,
        encode_canonical_body(&RelationshipContactAccepted {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([2; 16]),
            peer_account: peer,
            requested_event_id: ended_node.event_id.unwrap(),
        })
        .unwrap(),
        ended_node.event_id.unwrap(),
    );
    let removal = lane_record(
        local,
        peer,
        7,
        RelationshipEventKind::CONTACT_REMOVED,
        encode_canonical_body(&RelationshipContactRemoved {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: FriendRequestId::from_bytes([2; 16]),
            peer_account: peer,
            accepted_event_id: acceptance.event_id.unwrap(),
        })
        .unwrap(),
        acceptance.event_id.unwrap(),
    );
    let mut records = vec![
        withdrawn_node,
        ended_node,
        request(local, peer, 3),
        open_node,
        withdrawal,
        acceptance.clone(),
    ];
    // An accepted friendship that still stands keeps its request open.
    assert_eq!(super::super::open_inbound_count(&records, peer).unwrap(), 2);
    records.push(removal);
    assert_eq!(super::super::open_inbound_count(&records, peer).unwrap(), 1);
    assert_eq!(
        super::super::open_inbound_count(&records, local).unwrap(),
        1
    );
}
