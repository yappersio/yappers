//! Item 1 lane host-perf round 3: the per-peer account view at 1,000 / 3,000 / 10,000 real
//! friends (decision 2026-11-22: a large circle never hits a wall, and one friend's action costs
//! the same at 10,000 friends as at 1,000).
//!
//! A release `#[ignore]` measurement. It builds real accepted friendships -- a signed mailbox
//! request and a signed CONTACT_ACCEPTED event per peer over that peer's verified root
//! governance, committed through the relationship repository -- never an injected checkpoint.
//! It then times one received friend request (one peer reduction and one row write), a profile
//! edit and a Space join (one account fold), a one-contact read and a whole-view read. The
//! monolithic rebuild asserts equality at every phase.

use std::time::Instant;

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::encode_canonical_body,
    domain::{
        AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileBannerKey,
        ProfileDisplayName, SpaceDirectoryJoined,
    },
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::{FriendRequestId, RoomId, RoomOperationId},
    relationship_publication::RelationshipDocumentRecord,
    wire::{AccountOperationKind, DeviceOperationKind, WireVersion},
};
use hub_store::{
    PeerCommitAuthority, PeerSyncStateUpdate, RelationshipDocumentDescriptor, SourceSelector,
    take_account_view_bytes_for_test, take_durable_writes_for_test,
    take_full_evidence_loads_for_test,
};

use crate::account_view_publication::{
    assert_rows_match_oracle, take_account_folds_for_test, take_full_peer_folds_for_test,
    take_peer_reductions_for_test, with_row_oracle_disabled,
};
use crate::profile_authoring::{ProfileAvatarUpdate, ProfileBannerUpdate, ProfileUpdate};

use super::*;

const SIZES: [usize; 3] = [1_000, 3_000, 10_000];

/// Friends blocked and unblocked per size; the median of their timings is reported.
const DECISION_SAMPLES: usize = 5;

/// One size's measurements, in the order the table prints them.
struct Row {
    size: usize,
    full_rebuild_ms: f64,
    one_contact_ms: f64,
    whole_view_ms: f64,
    profile_fold_ms: f64,
    profile_peers: usize,
    space_fold_ms: f64,
    space_peers: usize,
    request_commit_ms: f64,
    request_refresh_ms: f64,
    request_peers: usize,
    request_folds: usize,
    request_bytes: usize,
    request_writes: u64,
    request_file_growth: u64,
    block_ms: f64,
    block_peers: usize,
    unblock_ms: f64,
    unblock_peers: usize,
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1_000.0
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

fn reset_counters() {
    let _ = crate::account_view_publication::take_oracle_runs_for_test();
    let _ = take_peer_reductions_for_test();
    let _ = take_account_folds_for_test();
    let _ = take_full_peer_folds_for_test();
    let _ = take_account_view_bytes_for_test();
    let _ = take_durable_writes_for_test();
}

fn db_file_bytes(fixture: &Fixture) -> u64 {
    std::fs::metadata(fixture._directory.path().join("hub.redb"))
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

/// Commits one real pending friend request from a new peer: the peer's signed request record
/// through the same synced-document gate a received request uses. It leaves that peer dirty, as
/// every peer evidence write does.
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
            version: WireVersion::new(),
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

/// Writes one signed profile update as the profile authoring path does.
fn edit_profile(fixture: &Fixture, now_ms: u64) {
    fixture
        .app
        .profile_authoring()
        .set(
            fixture.device.as_ref(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new("Per-peer profile".to_owned()).unwrap(),
                about: Some(BoundedString::new("account fold".to_owned()).unwrap()),
                status: None,
                avatar: ProfileAvatarUpdate::Keep,
                banner: ProfileBannerUpdate::Keep,
                automated: None,
            },
            now_ms,
        )
        .unwrap();
}

/// Writes one signed Space-directory join as the directory upkeep does.
fn join_space(fixture: &Fixture, now_ms: u64) {
    let local = fixture.identity.account_id();
    let authority = fixture.app.current_manifest_authority(local).unwrap();
    let descriptor = crate::sync::AccountDocumentDescriptor::account_core(local).unwrap();
    let selector = SourceSelector {
        account_id: local,
        device_id: fixture.device.device_id(),
        device_generation: fixture.device.generation(),
    };
    let head = fixture.app.store().local_sources().head(selector).unwrap();
    let joined = SpaceDirectoryJoined {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([91; 32]),
        membership_operation_id: RoomOperationId::from_bytes([92; 32]),
        bootstrap: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::SPACE_DIRECTORY_JOINED,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(&joined).unwrap()).unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: local,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: fixture.device.device_id(),
        author_device_generation: fixture.device.generation(),
        author_manifest_id: authority.manifest().manifest_id,
        source_seq: head.map_or(1, |head| head.source_seq + 1),
        previous_operation_id: head.map(|head| head.operation_id),
        created_at_ms: now_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let operation = fixture
        .device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    fixture
        .app
        .local_documents()
        .publish_at_governance_frontier(
            &operation,
            head,
            authority.manifest().id_body.governance_heads.as_slice(),
            descriptor,
            crate::sync::DocumentActor::new(
                fixture.device.device_id(),
                fixture.device.generation(),
            )
            .unwrap(),
            crate::sync::DocumentLimits::production(),
        )
        .unwrap();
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
    reset_counters();

    let start = Instant::now();
    with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    let full_rebuild_ms = ms(start);
    assert_rows_match_oracle(fixture.app.store(), local);
    assert_eq!(
        fixture
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(local)
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .len(),
        size
    );

    let first_peer = fixture.peers[0].root.account_id();
    let mut one_contact = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let contact = fixture
            .app
            .store()
            .account_views()
            .current_contact(local, first_peer)
            .unwrap();
        one_contact.push(ms(start));
        assert!(contact.is_some());
    }
    let one_contact_ms = median(one_contact);

    let mut whole_view = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let view = fixture
            .app
            .store()
            .account_views()
            .current_view(local)
            .unwrap()
            .unwrap();
        whole_view.push(ms(start));
        assert_eq!(view.contacts().count(), size);
    }
    let whole_view_ms = median(whole_view);

    // The fixture grew through per-peer refreshes; write one whole row set first, so the profile
    // edit below measures the same rows a pairing or accept publication leaves.
    fixture.app.rebuild_account_reduction(local).unwrap();
    assert_rows_match_oracle(fixture.app.store(), local);
    reset_counters();
    // Time the edit and the read that publishes its header together: the edit itself publishes
    // no view (`profile_authoring::set`).
    let start = Instant::now();
    edit_profile(&fixture, 10_000);
    with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    let profile_fold_ms = ms(start);
    let profile_peers = take_peer_reductions_for_test();
    let _ = take_account_folds_for_test();
    assert_eq!(
        take_full_peer_folds_for_test(),
        0,
        "a profile edit must not rebuild every peer"
    );
    let _ = take_account_view_bytes_for_test();
    let _ = take_durable_writes_for_test();
    assert_rows_match_oracle(fixture.app.store(), local);

    reset_counters();
    join_space(&fixture, 20_000);
    let start = Instant::now();
    with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    let space_fold_ms = ms(start);
    let space_peers = take_peer_reductions_for_test();
    let _ = take_account_folds_for_test();
    assert_eq!(
        take_full_peer_folds_for_test(),
        0,
        "a Space join must not rebuild every peer"
    );
    let _ = take_account_view_bytes_for_test();
    let _ = take_durable_writes_for_test();
    assert_rows_match_oracle(fixture.app.store(), local);

    reset_counters();
    let file_before = db_file_bytes(&fixture);
    let start = Instant::now();
    receive_request(&mut fixture, size as u64 + 1);
    let request_commit_ms = ms(start);
    let _ = crate::account_view_publication::take_oracle_runs_for_test();
    let start = Instant::now();
    with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    let request_refresh_ms = ms(start);
    assert_eq!(
        crate::account_view_publication::take_oracle_runs_for_test(),
        0,
        "a timed refresh must not run the oracle"
    );
    let request_peers = take_peer_reductions_for_test();
    let request_folds = take_account_folds_for_test();
    assert_eq!(
        take_full_peer_folds_for_test(),
        0,
        "a friend request must not rebuild every peer"
    );
    let request_bytes = take_account_view_bytes_for_test();
    let request_writes = take_durable_writes_for_test();
    let request_file_growth = db_file_bytes(&fixture).saturating_sub(file_before);
    assert_rows_match_oracle(fixture.app.store(), local);
    assert_eq!(
        fixture
            .app
            .store()
            .account_views()
            .current_view(local)
            .unwrap()
            .unwrap()
            .contacts()
            .count(),
        size + 1
    );

    // Block and unblock read only the decided peer's evidence: no whole-account evidence load,
    // no whole-peer fold. Each is timed over several friends and the median kept.
    let mut block_samples = Vec::new();
    let mut unblock_samples = Vec::new();
    let mut block_peers = 0;
    let mut unblock_peers = 0;
    for (sample, peer) in fixture.peers[..DECISION_SAMPLES].iter().enumerate() {
        let peer = peer.root.account_id();
        let at = 30_000 + sample as u64 * 1_000;
        reset_counters();
        let _ = take_full_evidence_loads_for_test();
        block_samples.push(with_row_oracle_disabled(|| {
            let start = Instant::now();
            fixture
                .app
                .friend_private_decisions()
                .block(fixture.device.as_ref(), peer, at)
                .unwrap();
            fixture.app.current_view(local).unwrap();
            ms(start)
        }));
        block_peers = block_peers.max(take_peer_reductions_for_test());
        assert_eq!(
            take_full_peer_folds_for_test(),
            0,
            "a block must not rebuild every peer"
        );
        assert_eq!(
            take_full_evidence_loads_for_test(),
            0,
            "a block must read only the blocked peer's evidence"
        );
        assert_rows_match_oracle(fixture.app.store(), local);

        reset_counters();
        let _ = take_full_evidence_loads_for_test();
        unblock_samples.push(with_row_oracle_disabled(|| {
            let start = Instant::now();
            fixture
                .app
                .friend_private_decisions()
                .unblock(fixture.device.as_ref(), peer, at + 500)
                .unwrap();
            fixture.app.current_view(local).unwrap();
            ms(start)
        }));
        unblock_peers = unblock_peers.max(take_peer_reductions_for_test());
        assert_eq!(
            take_full_peer_folds_for_test(),
            0,
            "an unblock must not rebuild every peer"
        );
        assert_eq!(
            take_full_evidence_loads_for_test(),
            0,
            "an unblock must read only the unblocked peer's evidence"
        );
        assert_rows_match_oracle(fixture.app.store(), local);
    }
    let block_ms = median(block_samples);
    let unblock_ms = median(unblock_samples);
    Row {
        size,
        full_rebuild_ms,
        one_contact_ms,
        whole_view_ms,
        profile_fold_ms,
        profile_peers,
        space_fold_ms,
        space_peers,
        request_commit_ms,
        request_refresh_ms,
        request_peers,
        request_folds,
        request_bytes,
        request_writes,
        request_file_growth,
        block_ms,
        block_peers,
        unblock_ms,
        unblock_peers,
    }
}

/// MEDIUM: the per-peer refresh remembers the banner of the profile it builds the header for, so
/// the next banner read does not run the monolithic rebuild.
#[test]
fn a_profile_banner_read_after_a_refresh_uses_the_remembered_banner() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    let key = ProfileBannerKey::new("region-anatolia".to_owned()).unwrap();
    fixture
        .app
        .profile_authoring()
        .set(
            fixture.local.device(0).as_ref(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new("Banner profile".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: ProfileAvatarUpdate::Keep,
                banner: ProfileBannerUpdate::Set(key.clone()),
                automated: None,
            },
            2_600,
        )
        .unwrap();
    let operation = fixture
        .app
        .current_view(account)
        .unwrap()
        .header()
        .profile
        .as_ref()
        .unwrap()
        .operation_id;
    let _ = take_account_view_bytes_for_test();
    assert_eq!(
        fixture.app.profile_banner(account, operation).unwrap(),
        Some(Some(key))
    );
    assert_eq!(
        take_account_view_bytes_for_test(),
        0,
        "the refresh must remember the banner it published"
    );
}

/// The functional part of the gate: a profile edit and a Space join keep the header dependency,
/// so neither rebuilds a peer.
#[test]
fn account_edits_do_not_rebuild_every_peer() {
    let mut fixture = Fixture::new();
    fixture.unrouted = true;
    fixture.fixture_growth = true;
    fixture
        .app
        .profile_card_asks
        .paused
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let local = fixture.identity.account_id();
    fixture.grow(8);
    reset_counters();
    edit_profile(&fixture, 10_000);
    with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    assert_eq!(take_full_peer_folds_for_test(), 0, "profile edit");
    reset_counters();
    join_space(&fixture, 20_000);
    with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    assert_eq!(take_full_peer_folds_for_test(), 0, "Space join");
}

/// MEDIUM: a whole-view publication writes the canonical empty-policy digest, so the profile
/// edit that follows equals it and rebuilds no peer.
#[test]
fn a_profile_edit_after_a_whole_view_publication_rebuilds_no_peer() {
    use crate::friend_private_decision::lifecycle_tests::AcceptedFixture;

    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    // The whole-view writer: every row is published at once, as accept, pairing and the
    // monolithic rebuild publish them.
    fixture.app.rebuild_account_reduction(account).unwrap();
    assert_rows_match_oracle(fixture.app.store(), account);
    let _ = take_peer_reductions_for_test();
    let _ = take_account_folds_for_test();
    let _ = take_full_peer_folds_for_test();

    fixture
        .app
        .profile_authoring()
        .set(
            fixture.local.device(0).as_ref(),
            ProfileUpdate {
                display_name: ProfileDisplayName::new("Whole-view profile".to_owned()).unwrap(),
                about: None,
                status: None,
                avatar: ProfileAvatarUpdate::Keep,
                banner: ProfileBannerUpdate::Keep,
                automated: None,
            },
            2_600,
        )
        .unwrap();
    fixture.app.current_view(account).unwrap();
    assert_eq!(
        take_peer_reductions_for_test(),
        0,
        "a profile edit must not rebuild a peer written by a whole-view publication"
    );
    assert_eq!(
        take_full_peer_folds_for_test(),
        0,
        "a profile edit must not rebuild every peer"
    );
    assert_rows_match_oracle(fixture.app.store(), account);
}

/// The functional part of the gate: a received friend request reduces one peer and no account
/// fold, and the next read is current.
#[test]
fn one_friend_request_reduces_one_peer_and_no_account_fold() {
    let mut fixture = Fixture::new();
    fixture.unrouted = true;
    fixture.fixture_growth = true;
    fixture
        .app
        .profile_card_asks
        .paused
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let local = fixture.identity.account_id();
    fixture.grow(8);
    with_row_oracle_disabled(|| fixture.app.current_checkpoint(local).unwrap());
    assert_rows_match_oracle(fixture.app.store(), local);

    reset_counters();
    receive_request(&mut fixture, 9);
    let view = with_row_oracle_disabled(|| fixture.app.current_view(local).unwrap());
    assert_eq!(view.contacts().count(), 9);
    assert_eq!(take_peer_reductions_for_test(), 1);
    assert_eq!(take_account_folds_for_test(), 0);
    assert_eq!(
        crate::account_view_publication::take_oracle_runs_for_test(),
        0,
        "a timed refresh must not run the oracle"
    );
    assert_rows_match_oracle(fixture.app.store(), local);

    // MEDIUM: the action read mints its validated view from the rows the request refresh
    // published, instead of running the monolithic rebuild and publishing every row again.
    let _ = take_account_view_bytes_for_test();
    let (_, receipt) = fixture.app.action_projection(local).unwrap();
    assert!(
        fixture
            .app
            .store()
            .account_views()
            .receipt_is_current(&receipt)
            .unwrap(),
        "the action read's receipt is current"
    );
    assert_eq!(
        take_account_view_bytes_for_test(),
        0,
        "an action read must not publish every row"
    );
}

#[test]
#[ignore = "release measurement: cargo test -p hub-app --release --lib account_view_measurement -- --ignored --nocapture"]
fn account_view_at_1000_3000_and_10000_friends_reports_per_peer_cost() {
    let rows = SIZES.map(measure);
    println!(
        "| friends | cold full build ms | one contact ms | whole view ms | profile fold ms (peers) | Space join fold ms (peers) |"
    );
    println!("| ---: | ---: | ---: | ---: | ---: | ---: |");
    for row in &rows {
        println!(
            "| {} | {:.1} | {:.3} | {:.2} | {:.1} ({}) | {:.1} ({}) |",
            row.size,
            row.full_rebuild_ms,
            row.one_contact_ms,
            row.whole_view_ms,
            row.profile_fold_ms,
            row.profile_peers,
            row.space_fold_ms,
            row.space_peers,
        );
    }
    println!();
    println!(
        "| friends | request commit ms | request refresh ms | request end-to-end ms | peers reduced | account folds | rows written B | durable writes | file growth B |"
    );
    println!("| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
    for row in &rows {
        println!(
            "| {} | {:.2} | {:.2} | {:.2} | {} | {} | {} | {} | {} |",
            row.size,
            row.request_commit_ms,
            row.request_refresh_ms,
            row.request_commit_ms + row.request_refresh_ms,
            row.request_peers,
            row.request_folds,
            row.request_bytes,
            row.request_writes,
            row.request_file_growth,
        );
    }
    println!();
    println!(
        "| friends | block ms (median of {DECISION_SAMPLES}) | peers reduced | unblock ms (median of {DECISION_SAMPLES}) | peers reduced |"
    );
    println!("| ---: | ---: | ---: | ---: | ---: |");
    for row in &rows {
        println!(
            "| {} | {:.2} | {} | {:.2} | {} |",
            row.size, row.block_ms, row.block_peers, row.unblock_ms, row.unblock_peers,
        );
    }
    // The cost assertion, by count: at every size one friend request reduces one peer row and
    // folds no account, and a block or unblock reduces at most the decided peer.
    for row in &rows {
        assert_eq!(
            row.request_peers, 1,
            "{} friends: one request, one row",
            row.size
        );
        assert_eq!(
            row.request_folds, 0,
            "{} friends: no account fold",
            row.size
        );
        assert!(
            row.block_peers <= 1 && row.unblock_peers <= 1,
            "{} friends",
            row.size
        );
    }
    // Owner rule: 2x friends ~ 1x cost for one friend action. Each block, unblock and received
    // request above reads no whole-account evidence and, with the card totals row, no whole
    // card table; the timings must not grow with the friend count either. Ten times the friends
    // stays under twice the time (linear cost would be 10x). 2026-11-22: a received request took
    // 29 ms at 1,000 friends and 34 ms at 10,000.
    let [small, _, large] = &rows;
    for (action, small_ms, large_ms, bound) in [
        ("block", small.block_ms, large.block_ms, 2.0),
        ("unblock", small.unblock_ms, large.unblock_ms, 2.0),
        (
            "request",
            small.request_commit_ms + small.request_refresh_ms,
            large.request_commit_ms + large.request_refresh_ms,
            2.0,
        ),
    ] {
        println!(
            "{action}: {} -> {} friends costs x{:.2}",
            small.size,
            large.size,
            large_ms / small_ms
        );
        assert!(
            large_ms < small_ms * bound,
            "{action} cost grows with the friend count: {small_ms:.2} ms at {} friends,              {large_ms:.2} ms at {}",
            small.size,
            large.size
        );
    }
}
