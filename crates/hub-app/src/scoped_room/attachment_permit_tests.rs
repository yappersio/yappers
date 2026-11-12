//! P6-S1: permit authorization by point reads, and the per-session permit
//! request rate. A child of `sync_tests`, whose accounts, Space setup and raw
//! session helpers it uses.
//!
//! - The targeted visibility check equals the visible-scope set it replaces
//!   ([`sync::visible_scopes_for_peer`], kept as the oracle) over a matrix of
//!   peers and lanes, before and after the Space is deleted.
//! - A grant and its revalidation list no channel's lanes, however many the
//!   Space holds.
//! - A full permit book and a session over its request rate answer `BUSY`
//!   without a resolve; the rate refills, and one session's flood never
//!   refuses another session.

use std::cell::Cell;

use super::*;
use crate::scoped_room::{
    attachment_permit::{PERMIT_REQUEST_BURST, PermitRequestBucket},
    index,
};

/// `hub_net`'s per-endpoint permit quota (`SCOPED_ATTACHMENT_PERMIT_ENDPOINT_LIMIT`).
const ENDPOINT_PERMITS: u64 = 32;

/// How many times this thread listed a channel's lanes ([`index::channel_lanes`]).
fn lane_reads() -> u64 {
    index::CHANNEL_LANES_READS.with(Cell::get)
}

/// Writes `rows` lane rows of made-up writers into `channel_id`'s lane index, as a Space with
/// that many writers there holds.
fn insert_lane_rows(app: &HubApp, room_id: RoomId, channel_id: RoomChannelId, rows: u32) {
    let topic = index::channel_topic(room_id, channel_id).expect("derive the channel's topic");
    let mut delta = hub_store::RoomScopedIndexDelta::default();
    for row in 0..rows {
        let mut id = [0x9a; 32];
        id[..4].copy_from_slice(&row.to_be_bytes());
        delta.put(
            hub_store::RoomScopedIndexTable::Lanes,
            &hub_store::lanes_key(
                topic,
                AccountId::from_bytes(id),
                RoomOperationId::from_bytes(id),
            ),
            &id,
        );
    }
    app.store()
        .commit_room_scoped_index(&delta)
        .expect("write the lane rows");
}

/// Writes the lane row of `account_id`'s lane of incarnation `membership` in `channel_id`.
fn insert_lane_row(
    app: &HubApp,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
    membership: RoomOperationId,
) {
    let topic = index::channel_topic(room_id, channel_id).expect("derive the channel's topic");
    let mut delta = hub_store::RoomScopedIndexDelta::default();
    delta.put(
        hub_store::RoomScopedIndexTable::Lanes,
        &hub_store::lanes_key(topic, account_id, membership),
        account_id.as_bytes(),
    );
    app.store()
        .commit_room_scoped_index(&delta)
        .expect("write the lane row");
}

/// One writer lane: its channel, writer and incarnation.
type Lane = (RoomChannelId, AccountId, RoomOperationId);

/// For every peer and lane, asserts the targeted check equals membership of the lane's writer
/// scope in [`sync::visible_scopes_for_peer`], and the avatar's member check equals
/// membership of the Space scope. Returns the targeted answers, by peer then lane.
fn assert_equals_the_scope_set(
    app: &HubApp,
    room_id: RoomId,
    peers: &[AccountId],
    lanes: &[Lane],
) -> Vec<Vec<bool>> {
    let state = governance::state(app, room_id).expect("read the Space's governance");
    peers
        .iter()
        .map(|&peer| {
            let visible = sync::visible_scopes_for_peer(app, room_id, peer)
                .expect("list the scopes visible to the peer");
            assert_eq!(
                state.is_member(peer),
                visible.contains(&authoring::space_scope(room_id)),
                "the avatar check of {peer:?} equals the Space scope's visibility"
            );
            lanes
                .iter()
                .map(|&(channel_id, account_id, membership)| {
                    let targeted = sync::writer_lane_visible(
                        app.store(),
                        &state,
                        room_id,
                        channel_id,
                        account_id,
                        membership,
                        peer,
                    )
                    .expect("check the writer lane");
                    let scope =
                        authoring::writer_scope(room_id, channel_id, account_id, membership);
                    assert_eq!(
                        targeted,
                        visible.contains(&scope),
                        "peer {peer:?}, lane {channel_id:?}/{account_id:?}/{membership:?}"
                    );
                    targeted
                })
                .collect()
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn the_targeted_lane_check_equals_the_visible_scope_set() {
    let owner = TestAccount::create("p6s1-eq-owner").await;
    let member = TestAccount::create("p6s1-eq-member").await;
    let leaver = TestAccount::create("p6s1-eq-leaver").await;
    let rooms = owner.app.scoped_rooms();
    let (room_id, open) = join_space_with_members(&owner, &[&member, &leaver], 1_000);
    let owner_membership = channel_lane(&owner, room_id, open, owner.account_id());
    let member_membership = channel_lane(&owner, room_id, open, member.account_id());
    let leaver_membership = channel_lane(&owner, room_id, open, leaver.account_id());

    // A channel the members cannot read, and one deleted.
    let private = rooms
        .create_channel_with_access(owner.device(), room_id, "private", &[], 2_000)
        .expect("create a channel without member access");
    rooms
        .ensure_writer_lane(owner.device(), room_id, private, 2_010)
        .expect("open the owner's lane in the private channel");
    let deleted = rooms
        .create_channel(owner.device(), room_id, "old", 2_020)
        .expect("create a channel to delete");
    rooms
        .ensure_writer_lane(owner.device(), room_id, deleted, 2_030)
        .expect("open the owner's lane in the channel to delete");
    rooms
        .archive_channel(owner.device(), room_id, deleted, 2_040)
        .expect("delete the channel");
    // A member who wrote in the open channel, then was removed.
    insert_lane_row(
        &owner.app,
        room_id,
        open,
        leaver.account_id(),
        leaver_membership,
    );
    rooms
        .kick_member(owner.device(), room_id, leaver.account_id(), 2_100)
        .expect("kick the member");
    // A channel of another Space of the same owner.
    let other_room = rooms
        .create_space(owner.device(), "Other", 2_200)
        .expect("create another Space")
        .room_id;
    let foreign = rooms
        .create_channel(owner.device(), other_room, "general", 2_210)
        .expect("create a channel in the other Space");
    rooms
        .ensure_writer_lane(owner.device(), other_room, foreign, 2_220)
        .expect("open the owner's lane in the other Space");
    let foreign_membership = channel_lane(&owner, other_room, foreign, owner.account_id());

    let lanes: Vec<Lane> = vec![
        (open, owner.account_id(), owner_membership),
        // The member never opened a lane here: no lane row.
        (open, member.account_id(), member_membership),
        (open, leaver.account_id(), leaver_membership),
        (private, owner.account_id(), owner_membership),
        (deleted, owner.account_id(), owner_membership),
        (foreign, owner.account_id(), foreign_membership),
    ];
    let stranger = AccountId::from_bytes([0xee; 32]);
    let peers = [
        owner.account_id(),
        member.account_id(),
        leaver.account_id(),
        stranger,
    ];

    let live = assert_equals_the_scope_set(&owner.app, room_id, &peers, &lanes);
    // The matrix is not trivially false: the owner reads every live channel's lanes, the
    // member the open channel's only, the departed member and a stranger none.
    assert_eq!(live[0], [true, false, true, true, false, false]);
    assert_eq!(live[1], [true, false, true, false, false, false]);
    assert_eq!(live[2], [false; 6]);
    assert_eq!(live[3], [false; 6]);

    rooms
        .archive_space(owner.device(), room_id, 2_300)
        .expect("delete the Space");
    let gone = assert_equals_the_scope_set(&owner.app, room_id, &peers, &lanes);
    assert!(
        gone.iter().flatten().all(|visible| !visible),
        "a deleted Space serves no lane"
    );
    let state = governance::state(&owner.app, room_id).expect("read the deleted Space");
    assert!(
        state.is_member(member.account_id()),
        "a deleted Space's avatar is still served to its members"
    );
}

#[tokio::test(start_paused = true)]
async fn a_grant_and_its_revalidation_list_no_lanes_in_a_large_space() {
    const CHANNELS: u64 = 20;
    const LANES: u32 = 5_000;
    let owner = TestAccount::create("p6s1-scale-owner").await;
    let member = TestAccount::create("p6s1-scale-member").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let mut channels = vec![channel_id];
    for index in 1..CHANNELS {
        channels.push(
            owner
                .app
                .scoped_rooms()
                .create_channel(owner.device(), room_id, &format!("c{index}"), 1_100 + index)
                .expect("create a channel"),
        );
    }
    for channel in &channels {
        insert_lane_rows(&owner.app, room_id, *channel, LANES);
    }
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"a file in a large Space",
        1_500,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);
    let rooms = owner.app.scoped_rooms();

    // Before P6-S1 a grant built this set: every channel's lanes.
    let reads = lane_reads();
    let started = std::time::Instant::now();
    let scopes = sync::visible_scopes_for_peer(&owner.app, room_id, member.account_id())
        .expect("list the visible scopes");
    let scope_set = started.elapsed();
    assert_eq!(lane_reads() - reads, CHANNELS);
    assert!(scopes.len() > (CHANNELS as usize) * (LANES as usize));

    let reads = lane_reads();
    let started = std::time::Instant::now();
    let granted = rooms
        .grant_scoped_attachment_permit(
            room_id,
            member.account_id(),
            member.endpoint_id(),
            reference.origin_operation_id,
            whole_blob_ranges(),
            owner.device(),
            2_000,
        )
        .expect("grant the permit");
    let grant = started.elapsed();
    assert!(
        matches!(granted, RoomScopedAttachmentPermitResult::Granted(_)),
        "{granted:?}"
    );
    assert_eq!(lane_reads(), reads, "a grant lists no channel's lanes");

    let authority = hub_net::ScopedAttachmentPermitAuthority {
        requester_account_id: member.account_id(),
        requester_endpoint_id: member.endpoint_id(),
        room_id,
        channel_id: Some(channel_id),
        origin_operation_id: reference.origin_operation_id,
        content_id: reference.content_id,
        ciphertext_blob_hash: reference.ciphertext_blob_hash,
        ciphertext_bytes: reference.ciphertext_bytes,
    };
    let started = std::time::Instant::now();
    assert!(
        rooms
            .revalidate_scoped_attachment_permit(&authority)
            .expect("revalidate the permit")
    );
    let revalidation = started.elapsed();
    assert_eq!(
        lane_reads(),
        reads,
        "a revalidation lists no channel's lanes"
    );
    eprintln!(
        "P6-S1 cost, {CHANNELS} channels x {LANES} lanes: visible scope set {scope_set:?} \
         ({} scopes), grant {grant:?}, revalidation {revalidation:?}",
        scopes.len()
    );
}

#[tokio::test(start_paused = true)]
async fn a_full_permit_book_answers_busy_without_a_resolve() {
    let owner = TestAccount::create("p6s1-book-owner").await;
    let member = TestAccount::create("p6s1-book-member").await;
    let (room_id, channel_id) = setup_pending_channel(&owner, &member, 1_000);
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"asked for too often",
        1_500,
    )
    .await;
    let reference = attachment_reference(&owner, room_id, channel_id, sent.operation_id);
    let rooms = owner.app.scoped_rooms();
    // Each start chunk is a distinct intent, so a distinct permit.
    let grant = |start_chunk: u64| {
        let ranges =
            SpaceBlobChunkRanges::new(vec![SpaceBlobChunkRange::new(start_chunk, None).unwrap()])
                .unwrap();
        rooms
            .grant_scoped_attachment_permit(
                room_id,
                member.account_id(),
                member.endpoint_id(),
                reference.origin_operation_id,
                ranges,
                owner.device(),
                2_000,
            )
            .expect("answer the permit request")
    };
    for start_chunk in 0..ENDPOINT_PERMITS {
        assert!(matches!(
            grant(start_chunk),
            RoomScopedAttachmentPermitResult::Granted(_)
        ));
    }
    let resolves = rooms.attachment_permit_resolves();
    assert_eq!(
        grant(ENDPOINT_PERMITS),
        RoomScopedAttachmentPermitResult::Refused(RoomScopedAttachmentPermitRefusal::BUSY),
        "the requester's quota is full"
    );
    assert_eq!(
        rooms.attachment_permit_resolves(),
        resolves,
        "a full book costs no resolve"
    );
    assert_eq!(rooms.attachment_serve_stats().endpoint_full, 1);
    assert!(
        matches!(grant(0), RoomScopedAttachmentPermitResult::Granted(_)),
        "an outstanding permit is still answered while the book is full"
    );
    assert_eq!(rooms.attachment_permit_resolves(), resolves + 1);
}

/// A session's raw stream to `owner`, whose real sync loop serves `member`'s permit requests.
async fn permit_session(
    network: &MemoryNetwork,
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
) -> (
    hub_net::ScopedSendStream,
    hub_net::ScopedRecvStream,
    sync::ScopedSyncHandle,
) {
    let (dialer_link, acceptor_link) = dial_account_pair(network, member, owner).await;
    let (init, acc) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            dialer_link.clone(),
            room_id,
            member.device(),
            4_000
        ),
        scoped_session_accept(&owner.app, acceptor_link.clone(), owner.device(), 4_000),
    );
    let handle = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        acceptor_link,
        acc.expect("owner accepts"),
        owner.device_arc(),
    );
    let (send, recv) = sync::establish_sync_stream(&dialer_link, &init.expect("member initiates"))
        .await
        .expect("member establishes its own stream");
    (send, recv, handle)
}

/// Sends one whole-blob permit request for `origin_operation_id` per nonce in `nonces`, all at
/// once, and reads every answer: how many were granted and how many answered `BUSY`.
async fn ask_permits(
    send: &mut hub_net::ScopedSendStream,
    recv: &mut hub_net::ScopedRecvStream,
    origin_operation_id: RoomOperationId,
    nonces: std::ops::Range<u16>,
) -> (usize, usize) {
    let nonce = |index: u16| {
        let mut bytes = [0x5a; 32];
        bytes[..2].copy_from_slice(&index.to_be_bytes());
        RoomScopedAttachmentPermitNonce::from_bytes(bytes)
    };
    let asked = nonces.len();
    let write = async {
        for index in nonces.clone() {
            let request = RoomScopedFrame {
                version: WireVersion::new(),
                kind: RoomScopedFrameKind::AttachmentPermitRequest {
                    origin_operation_id,
                    nonce: nonce(index),
                    chunk_ranges: whole_blob_ranges(),
                },
            };
            write_frame_generic(
                &mut *send,
                MessageType::RoomScoped,
                &encode_canonical_body(&request).expect("encode a permit request"),
                TEST_TIMEOUT,
            )
            .await
            .expect("write a permit request");
        }
    };
    let read = async {
        let mut answered = std::collections::BTreeSet::new();
        let (mut granted, mut busy) = (0, 0);
        while answered.len() < asked {
            let frame = read_frame_generic(&mut *recv, &[MessageType::RoomScoped], TEST_TIMEOUT)
                .await
                .expect("read a frame while awaiting permit answers");
            let decoded: RoomScopedFrame =
                decode_canonical_body(frame.body()).expect("decode a room scoped frame");
            let RoomScopedFrameKind::AttachmentPermitResponse { nonce, result, .. } = decoded.kind
            else {
                continue;
            };
            assert!(answered.insert(nonce), "one answer per request");
            match result {
                RoomScopedAttachmentPermitResult::Granted(_) => granted += 1,
                RoomScopedAttachmentPermitResult::Refused(reason)
                    if reason == RoomScopedAttachmentPermitRefusal::BUSY =>
                {
                    busy += 1;
                }
                other => panic!("unexpected permit answer {other:?}"),
            }
        }
        (granted, busy)
    };
    let ((), answers) = tokio::join!(write, read);
    answers
}

#[tokio::test(start_paused = true)]
async fn a_permit_flood_is_answered_busy_past_its_burst_and_spares_other_sessions() {
    let owner = TestAccount::create("p6s1-flood-owner").await;
    let flooder = TestAccount::create("p6s1-flood-member").await;
    let other = TestAccount::create("p6s1-flood-other").await;
    let (room_id, channel_id) = join_space_with_members(&owner, &[&flooder, &other], 1_000);
    let blobs_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blobs_dir.path()).await.unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let sent = send_attachment_message(
        &owner,
        &blobs,
        staging_dir.path(),
        room_id,
        channel_id,
        "a file",
        b"wanted by a flood",
        3_000,
    )
    .await;
    let origin =
        attachment_reference(&owner, room_id, channel_id, sent.operation_id).origin_operation_id;
    let network = MemoryNetwork::new();
    let (mut flood_send, mut flood_recv, flood_handle) =
        permit_session(&network, &owner, &flooder, room_id).await;
    let (mut other_send, mut other_recv, other_handle) =
        permit_session(&network, &owner, &other, room_id).await;
    let rooms = owner.app.scoped_rooms();

    let resolves = rooms.attachment_permit_resolves();
    assert_eq!(
        ask_permits(&mut flood_send, &mut flood_recv, origin, 0..200).await,
        (32, 168),
        "the burst is resolved, the rest answered busy"
    );
    assert_eq!(rooms.attachment_permit_resolves() - resolves, 32);
    assert_eq!(rooms.attachment_serve_stats().rate_limited, 168);

    assert_eq!(
        ask_permits(&mut other_send, &mut other_recv, origin, 1_000..1_001).await,
        (1, 0),
        "another session's request is granted meanwhile"
    );
    assert_eq!(
        ask_permits(&mut flood_send, &mut flood_recv, origin, 200..201).await,
        (0, 1),
        "the flooding session is still over its rate"
    );

    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(
        ask_permits(&mut flood_send, &mut flood_recv, origin, 300..340).await,
        (32, 8),
        "two seconds refill the burst"
    );

    drop((flood_send, flood_recv, other_send, other_recv));
    let _ = flood_handle.stop().await;
    let _ = other_handle.stop().await;
}

#[test]
fn the_permit_request_bucket_refills_sixteen_a_second_up_to_its_burst() {
    let mut bucket = PermitRequestBucket::default();
    let start = tokio::time::Instant::now();
    for _ in 0..PERMIT_REQUEST_BURST {
        assert!(bucket.take(start));
    }
    assert!(!bucket.take(start), "the burst is spent");
    // 1/16 s regains one request; a part of one carries over.
    assert!(!bucket.take(start + Duration::from_millis(40)));
    assert!(bucket.take(start + Duration::from_millis(70)));
    assert!(!bucket.take(start + Duration::from_millis(100)));
    assert!(bucket.take(start + Duration::from_millis(130)));
    // A long pause regains the burst, never more.
    let later = start + Duration::from_secs(60);
    for _ in 0..PERMIT_REQUEST_BURST {
        assert!(bucket.take(later));
    }
    assert!(!bucket.take(later));
}
