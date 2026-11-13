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

/// VB-6: only the peer's own requests count against its request-node share.
#[test]
fn inbound_request_nodes_count_only_the_peers_requests() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let manifest = hub_core::ids::ManifestId::from_bytes([3; 32]);
    let record = |sender, recipient, marker| {
        let mut request = canonical::request(sender, recipient, manifest);
        request.request_id = [marker; 16];
        RelationshipDocumentRecord::mailbox_request(&request).unwrap()
    };
    let records = vec![
        record(peer, local, 1),
        record(peer, local, 2),
        record(local, peer, 3),
        record(peer, local, 4),
    ];
    assert_eq!(super::super::inbound_count(&records, peer).unwrap(), 3);
    assert_eq!(super::super::inbound_count(&records, local).unwrap(), 1);
}
