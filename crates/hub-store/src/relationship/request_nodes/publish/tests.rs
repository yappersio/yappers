//! Request node counting shares the relationship document fixture.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::ids::DeviceId;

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
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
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

/// L11 test 12 (R5): a stranger minting fresh root requests makes each its own incarnation,
/// but they all count in the one request-node share of the stranger's pair, so incarnations
/// never multiply what a stranger can make this account hold.
#[test]
fn a_strangers_fresh_roots_stay_inside_one_share() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let manifest = hub_core::ids::ManifestId::from_bytes([3; 32]);
    let roots: Vec<_> = (0..=super::super::MAX_INBOUND_REQUEST_NODES_PER_PEER as u16)
        .map(|index| {
            let mut request = canonical::request(peer, local, manifest);
            request.request_id[..2].copy_from_slice(&(index + 1).to_be_bytes());
            RelationshipDocumentRecord::mailbox_request(&request).unwrap()
        })
        .collect();
    let incarnations: std::collections::BTreeSet<_> = roots
        .iter()
        .filter_map(crate::relationship::retired_set::record_incarnation)
        .collect();
    assert_eq!(
        incarnations.len(),
        roots.len(),
        "each root is its own incarnation"
    );
    assert!(
        super::super::open_inbound_count(&roots, peer).unwrap()
            > super::super::MAX_INBOUND_REQUEST_NODES_PER_PEER,
        "every incarnation's open node counts in the pair's one share"
    );
}

/// L11 test 2 (hole 1): a renewal claims its chain root's incarnation as signed, so a holder
/// that pruned the root reads the same incarnation as one that holds it, and the next renewal
/// continues it on both: what retires the root's incarnation retires the whole chain anywhere.
#[test]
fn a_renewal_of_a_pruned_root_keeps_the_roots_incarnation() {
    let local = AccountId::from_bytes([1; 32]);
    let peer = AccountId::from_bytes([2; 32]);
    let manifest = hub_core::ids::ManifestId::from_bytes([3; 32]);
    let mut root = canonical::request(local, peer, manifest);
    root.request_id = [1; 16];
    root.created_at = 1_000;
    let root = RelationshipDocumentRecord::mailbox_request(&root).unwrap();
    let root_id = root.event_id.unwrap();
    let mut renewal = canonical::request(local, peer, manifest);
    renewal.request_id = [2; 16];
    renewal.created_at = 2_000;
    renewal.ext.supersedes = Some(root_id.into_bytes());
    renewal.ext.incarnation = Some(root_id.into_bytes());
    let renewal = RelationshipDocumentRecord::mailbox_request(&renewal).unwrap();
    let renewal_id = renewal.event_id.unwrap();

    let unpruned = vec![root.clone(), renewal.clone()];
    let pruned = vec![renewal];
    for records in [&unpruned, &pruned] {
        let incarnations: std::collections::BTreeSet<_> = records
            .iter()
            .filter_map(crate::relationship::retired_set::record_incarnation)
            .collect();
        assert_eq!(
            incarnations,
            [root_id].into(),
            "one incarnation, the root's"
        );
        assert_eq!(
            super::super::supersession_target(records, local).unwrap(),
            super::super::RequestChainLink {
                supersedes: Some(renewal_id.into_bytes()),
                incarnation: Some(root_id.into_bytes()),
            },
            "the next renewal continues the root's incarnation"
        );
    }
}
