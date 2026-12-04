//! Request records consume the same document event count/byte budget as lane events.
use super::*;
use crate::mailbox_request_test_support as fixture;
use hub_core::ids::{AccountId, ManifestId};

#[test]
fn request_nodes_hit_event_count_and_byte_caps_without_charging_duplicates() {
    let owner = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let mut request = fixture::request(owner, peer, ManifestId::from_bytes([3; 32]));
    let record = RelationshipDocumentRecord::mailbox_request(&request).unwrap();
    request.request_id = [21; 16];
    let next = RelationshipDocumentRecord::mailbox_request(&request).unwrap();
    for count_limit in [false, true] {
        let descriptor = RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: owner,
            peer_account: peer,
            generation: 1,
        };
        let mut limits = RelationshipDocumentLimits::production();
        if count_limit {
            limits.max_events = 1;
        } else {
            limits.max_event_bytes = record.value.as_slice().len();
        }
        let mut doc = RelationshipDocument::new_with_limits(descriptor, limits).unwrap();
        doc.apply_record(&record).unwrap();
        doc.apply_record(&record).unwrap();
        let before = doc.save().unwrap();
        let error = doc.apply_record(&next).unwrap_err();
        if count_limit {
            assert!(matches!(
                error,
                RelationshipDocumentError::EventCountLimit {
                    actual: 2,
                    limit: 1
                }
            ));
        } else {
            assert!(matches!(
                error,
                RelationshipDocumentError::EventBytesLimit { .. }
            ));
        }
        assert_eq!(doc.save().unwrap(), before);
        assert_eq!(doc.metrics().event_count, 1);
        assert_eq!(doc.metrics().event_bytes, record.value.as_slice().len());
        assert_eq!(doc.metrics().freeze_count, 0);
    }
}

/// Two siblings that admitted different renewals of one stranger's request converge, through
/// ordinary Automerge sync, on byte-identical history holding only the latest request; an older
/// request merged in later is dropped again and never comes back.
#[test]
fn pending_inbound_restart_converges_siblings_on_the_latest_request() {
    let owner = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let descriptor = RelationshipDocumentIdBody {
        version: hub_core::wire::WireVersion::new(),
        owner_account: owner,
        peer_account: peer,
        generation: 1,
    };
    let renewal = |marker: u8, created_at: u64| {
        let mut request = fixture::request(peer, owner, ManifestId::from_bytes([3; 32]));
        request.request_id = [marker; 16];
        request.created_at = created_at;
        RelationshipDocumentRecord::mailbox_request(&request).unwrap()
    };
    let (first, second, third) = (renewal(31, 10), renewal(32, 20), renewal(33, 30));
    let mut left = RelationshipDocument::new(descriptor.clone()).unwrap();
    left.apply_records(&[first.clone(), second.clone()])
        .unwrap();
    assert!(left.restart_pending_inbound().unwrap());
    assert_eq!(left.records().unwrap(), vec![second.clone()]);
    let mut right = RelationshipDocument::new(descriptor.clone()).unwrap();
    right
        .apply_records(&[first.clone(), third.clone()])
        .unwrap();
    assert!(right.restart_pending_inbound().unwrap());

    let (mut left_state, mut right_state) = (State::new(), State::new());
    settle(&mut left, &mut left_state, &mut right, &mut right_state);
    assert_eq!(left.records().unwrap(), vec![third.clone()]);
    assert_eq!(left.save().unwrap(), right.save().unwrap());
    assert_eq!(left.metrics().change_count, 1);

    // The next renewal restarts one side, which drops the point both last shared; the kept
    // sync states still settle on it rather than resetting each other forever.
    let fourth = renewal(35, 40);
    right.apply_record(&fourth).unwrap();
    assert!(right.restart_pending_inbound().unwrap());
    settle(&mut left, &mut left_state, &mut right, &mut right_state);
    assert_eq!(left.records().unwrap(), vec![fourth.clone()]);
    assert_eq!(left.save().unwrap(), right.save().unwrap());

    // A late sibling still holding the first request merges it in; the restart drops it again.
    let mut stale = RelationshipDocument::new(descriptor.clone()).unwrap();
    stale.apply_record(&first).unwrap();
    let before = left.save().unwrap();
    let mut late = left.fork_candidate();
    std::sync::Arc::make_mut(&mut late.document)
        .merge(std::sync::Arc::make_mut(&mut stale.document))
        .unwrap();
    assert!(late.restart_pending_inbound().unwrap());
    assert_eq!(late.save().unwrap(), before);

    // Any other history -- here an own request -- is ordinary append-only history.
    let mut own = fixture::request(owner, peer, ManifestId::from_bytes([4; 32]));
    own.request_id = [34; 16];
    let mut mixed = RelationshipDocument::new(descriptor).unwrap();
    mixed
        .apply_records(&[
            first,
            third,
            RelationshipDocumentRecord::mailbox_request(&own).unwrap(),
        ])
        .unwrap();
    assert!(!mixed.restart_pending_inbound().unwrap());
    assert_eq!(mixed.records().unwrap().len(), 3);
}

/// Runs Automerge sync between two siblings, restarting each after every turn, until neither
/// has a message left.
fn settle(
    left: &mut RelationshipDocument,
    left_state: &mut State,
    right: &mut RelationshipDocument,
    right_state: &mut State,
) {
    for _ in 0..16 {
        let mut sent = false;
        if let Some(message) = left.generate_sync_message(left_state) {
            right.receive_sync_message(right_state, message).unwrap();
            right.restart_pending_inbound().unwrap();
            sent = true;
        }
        if let Some(message) = right.generate_sync_message(right_state) {
            left.receive_sync_message(left_state, message).unwrap();
            left.restart_pending_inbound().unwrap();
            sent = true;
        }
        if !sent {
            return;
        }
    }
    panic!("sync never settles");
}

/// Review (relationship caches, MAJOR 1): two instances of one document at the same heads can
/// save different bytes (dependency-free changes keep their insertion order). A held instance
/// whose bytes differ from the stored row never refuses a write: the stored bytes are loaded
/// and replace it. A stored row with other heads is still refused.
#[test]
fn a_held_instance_saving_other_bytes_never_refuses_a_write() {
    let owner = AccountId::from_bytes([31; 32]);
    let peer = AccountId::from_bytes([32; 32]);
    let descriptor = RelationshipDocumentIdBody {
        version: hub_core::wire::WireVersion::new(),
        owner_account: owner,
        peer_account: peer,
        generation: 1,
    };
    let mut request = fixture::request(peer, owner, ManifestId::from_bytes([3; 32]));
    let mut records = Vec::new();
    for id in [41_u8, 42, 43] {
        request.request_id = [id; 16];
        records.push(RelationshipDocumentRecord::mailbox_request(&request).unwrap());
    }
    let mut forward = RelationshipDocument::new(descriptor.clone()).unwrap();
    let mut backward = RelationshipDocument::new(descriptor.clone()).unwrap();
    for record in &records {
        forward.apply_record(record).unwrap();
    }
    for record in records.iter().rev() {
        backward.apply_record(record).unwrap();
    }
    let held = forward.save().unwrap();
    let stored = backward.save().unwrap();
    assert_eq!(held.heads, stored.heads);
    forget_loaded(&descriptor);
    // This process holds the forward instance, loaded from its bytes.
    RelationshipDocument::load(descriptor.clone(), &held.bytes).unwrap();
    assert_ne!(
        held.bytes, stored.bytes,
        "the two orders save different bytes at the same heads, the case under test"
    );
    // The store holds the backward bytes: a write on top of them goes through.
    prepare_relationship_document_publication(
        descriptor.clone(),
        Some(RelationshipDocumentBaseline {
            revision: 1,
            heads: &stored.heads,
            bytes: &stored.bytes,
        }),
        &[],
    )
    .expect("the stored bytes replace the held instance");
    // A stored row whose heads differ is still refused.
    let mut fewer = RelationshipDocument::new(descriptor.clone()).unwrap();
    fewer.apply_record(&records[0]).unwrap();
    let other = fewer.save().unwrap();
    assert!(matches!(
        prepare_relationship_document_publication(
            descriptor,
            Some(RelationshipDocumentBaseline {
                revision: 1,
                heads: &stored.heads,
                bytes: &other.bytes,
            }),
            &[],
        ),
        Err(RelationshipDocumentError::StoredDocumentMismatch)
    ));
}
