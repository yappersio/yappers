//! Item 1 lane host-perf round 2: the account view at 1,000 / 2,000 / 3,000 real friends.
//!
//! A release `#[ignore]` measurement. It builds real accepted friendships -- a signed mailbox
//! request and a signed CONTACT_ACCEPTED event per peer over that peer's verified root
//! governance, committed through the relationship repository -- never an injected checkpoint.
//! It then times a full `current_account_view` rebuild, a `load_current_checkpoint` decode, and
//! the cost of receiving one friend request (the request commit plus the rebuild it forces).

use std::time::Instant;

use hub_core::{ids::FriendRequestId, relationship_publication::RelationshipDocumentRecord};
use hub_store::{
    PeerCommitAuthority, PeerSyncStateUpdate, RelationshipDocumentDescriptor, checkpoint_row_bytes,
    take_durable_writes_for_test, touch_account_evidence_for_test,
};

use super::*;

const SIZES: [usize; 3] = [1_000, 2_000, 3_000];

/// One size's measurements, in the order the table prints them.
struct Row {
    size: usize,
    rebuild_ms: f64,
    decode_ms: f64,
    checkpoint_bytes: usize,
    request_commit_ms: f64,
    request_rebuild_ms: f64,
    request_writes: u64,
    request_checkpoint_bytes: usize,
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1_000.0
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

/// Commits one real pending friend request from a new peer: the peer's signed request record
/// through the same synced-document gate a received request uses. It leaves the account view
/// dropped, as every evidence write does.
fn receive_request(fixture: &mut Fixture, index: u64) -> AccountId {
    let local = fixture.identity.account_id();
    let peer = Peer::new(index);
    fixture
        .app
        .import_hub_card(&peer.card_with_route(1, None))
        .unwrap();
    let request = request::signed(&peer, local, FriendRequestId::from_bytes([index as u8; 16]));
    hub_store::reserve_relationship_peers_for_test(
        fixture.app.store(),
        local,
        &[peer.root.account_id()],
    );
    let descriptor =
        RelationshipDocumentDescriptor::new(hub_core::document::RelationshipDocumentIdBody {
            version: hub_core::wire::WireVersion::new(),
            owner_account: local,
            peer_account: peer.root.account_id(),
            generation: 1,
        })
        .unwrap();
    let mut document = hub_viewbase::RelationshipDocument::new(descriptor.id_body.clone()).unwrap();
    document
        .apply_records(&[RelationshipDocumentRecord::mailbox_request(&request).unwrap()])
        .unwrap();
    let expected_peer = fixture
        .app
        .store()
        .peer_governance()
        .snapshot(local, peer.root.account_id())
        .unwrap()
        .map(|snapshot| snapshot.frontier);
    let authority = fixture.app.current_manifest_authority(local).unwrap();
    let usage = fixture
        .app
        .store()
        .relationships()
        .prepare_sync_usage_guard(local)
        .unwrap();
    fixture
        .app
        .store()
        .relationships()
        .commit_synced_document_for_fixture(
            &descriptor,
            None,
            &PeerCommitAuthority::new(
                authority
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .to_vec(),
            )
            .unwrap(),
            expected_peer.as_ref(),
            None,
            &usage,
            &mut document,
            &[],
            &PeerSyncStateUpdate {
                key: hub_store::PeerSyncKey::new(
                    local,
                    descriptor.document_id,
                    peer.device.device_id(),
                    1,
                )
                .unwrap(),
                expected_revision: None,
                bytes: Vec::new(),
            },
        )
        .unwrap();
    let peer_account = peer.root.account_id();
    fixture.peers.push(peer);
    peer_account
}

fn measure(size: usize) -> Row {
    let mut fixture = Fixture::new();
    // Cards without device routes never expire, and no runtime asks every peer for a profile.
    fixture.unrouted = true;
    // Real signed records past the growth-rate gate, without one admission proof per peer.
    fixture.fixture_growth = true;
    fixture
        .app
        .profile_card_asks
        .paused
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let local = fixture.identity.account_id();
    fixture.grow(size);
    assert_eq!(
        fixture
            .app
            .store()
            .account_views()
            .load_current_checkpoint(local)
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .len(),
        size
    );

    let mut rebuilds = Vec::new();
    for _ in 0..3 {
        touch_account_evidence_for_test(fixture.app.store(), local);
        let start = Instant::now();
        let rebuilt = fixture.app.current_account_view(local).unwrap();
        rebuilds.push(ms(start));
        assert_eq!(rebuilt.snapshot.id_body.contacts.len(), size);
    }
    let mut decodes = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let loaded = fixture
            .app
            .store()
            .account_views()
            .load_current_checkpoint(local)
            .unwrap()
            .unwrap();
        decodes.push(ms(start));
        assert_eq!(loaded.snapshot.id_body.contacts.len(), size);
    }
    let checkpoint_bytes = checkpoint_row_bytes(fixture.app.store(), local).unwrap();

    take_durable_writes_for_test();
    let start = Instant::now();
    receive_request(&mut fixture, size as u64 + 1);
    let request_commit_ms = ms(start);
    let start = Instant::now();
    let rebuilt = fixture.app.current_account_view(local).unwrap();
    let request_rebuild_ms = ms(start);
    let request_writes = take_durable_writes_for_test();
    assert_eq!(rebuilt.snapshot.id_body.contacts.len(), size + 1);
    let request_checkpoint_bytes = checkpoint_row_bytes(fixture.app.store(), local).unwrap();

    Row {
        size,
        rebuild_ms: median(rebuilds),
        decode_ms: median(decodes),
        checkpoint_bytes,
        request_commit_ms,
        request_rebuild_ms,
        request_writes,
        request_checkpoint_bytes,
    }
}

#[test]
#[ignore = "release measurement: cargo test -p hub-app --release --lib account_view_measurement -- --ignored --nocapture"]
fn account_view_at_1000_2000_and_3000_friends_reports_rebuild_decode_and_one_request() {
    let rows = SIZES.map(measure);
    println!(
        "| friends | full rebuild ms | checkpoint decode ms | checkpoint bytes | one request: commit + rebuild ms | durable writes | checkpoint bytes after |"
    );
    println!("| ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for row in rows {
        println!(
            "| {} | {:.1} | {:.2} | {} | {:.1} + {:.1} = {:.1} | {} | {} |",
            row.size,
            row.rebuild_ms,
            row.decode_ms,
            row.checkpoint_bytes,
            row.request_commit_ms,
            row.request_rebuild_ms,
            row.request_commit_ms + row.request_rebuild_ms,
            row.request_writes,
            row.request_checkpoint_bytes,
        );
    }
}
