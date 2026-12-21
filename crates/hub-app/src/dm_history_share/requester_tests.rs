//! #182 requester tests: asking, grant ingress, the pull with resume, where the entries land,
//! and the coordinator's grant-lifetime rule.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
    dm_history::{
        DecodedDmHistoryEntry, DmHistoryDelete, DmHistoryEntry, DmHistoryEntryPayload,
        DmHistoryMessage, DmHistoryRead,
    },
    dm_history_share::{
        DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE, DmHistoryShareCursor, DmHistoryShareFrame,
        DmHistoryShareGrantPacket, DmHistoryShareGrantUnsigned, DmHistorySharePage,
        SignedDmHistoryShareGrant,
    },
    ids::DeliveryId,
    limits::DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
    message::MessageType,
    wire::{ActivityDirection, ContentType, WireVersion},
};
use hub_crypto::LocalMessageDirection;
use hub_net::{
    HubConnection, HubProtocol, HubProtocolHandler, HubRouterBuilder, read_frame, write_frame,
};
use hub_store::{
    ArchivedMessageOrigin, CopiedArchiveMessage, MessageArchiveInsertOutcome, OutgoingShare,
    OutgoingShareState,
};
use tokio_util::sync::CancellationToken;

use super::{
    DmHistoryShareError, DmHistoryShareRuntime,
    pull::{pull_attempts_for_test, pull_share, reset_pull_attempts_for_test},
    serve_tests::{
        FRIEND_WORDS, FriendServer, PatternEntropy, REQUESTER_WORDS, TestDevice, account,
        archive_edit_and_reactions, archive_message_at, befriend, befriend_all_at, now_ms,
        signed_grant_range,
    },
};

fn day() -> u64 {
    86_400_000
}

fn getting_row(
    requester: &TestDevice,
    friend: &TestDevice,
    request_id: [u8; 16],
    days: u32,
    grant: SignedDmHistoryShareGrant,
    asked_at_ms: u64,
) -> OutgoingShare {
    OutgoingShare {
        account_id: requester.account,
        peer_account_id: friend.account,
        request_id,
        days,
        asked_at_ms,
        state: OutgoingShareState::Getting,
        grant: Some(grant),
        server_device_id: None,
        cursor: None,
        imported: 0,
        estimate: None,
    }
}

async fn pull(requester: &TestDevice, friend: &TestDevice) {
    pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
}

fn copied_message<'a>(
    requester: &TestDevice,
    friend: &TestDevice,
    delivery_id: DeliveryId,
    body: &'a [u8],
    created_at_ms: u64,
) -> CopiedArchiveMessage<'a> {
    CopiedArchiveMessage {
        sibling_device_id: requester.device.device_id(),
        sibling_device_generation: requester.device.generation(),
        peer_account_id: friend.account,
        direction: LocalMessageDirection::Incoming,
        delivery_id,
        packet_id: hub_core::ids::PacketId::from_bytes([0x52; 32]),
        created_at_ms,
        content_type: DIRECT_MESSAGE_CONTENT_TYPE,
        body,
    }
}

/// The origin of `friend`'s message `marker` (its id bound to the friend, A1) on `requester`.
fn message_origin(
    requester: &TestDevice,
    friend: &TestDevice,
    marker: u8,
) -> Option<ArchivedMessageOrigin> {
    requester
        .app
        .store()
        .message_archive()
        .message(
            requester.account,
            hub_store::dm_id_fixtures::bound_id(friend.account, marker),
        )
        .unwrap()
        .map(|message| message.origin())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ask_writes_the_packet_and_the_row_together_and_refuses_a_second_inside_seven_days() {
    let requester = account(REQUESTER_WORDS, &[61]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[71]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let row = super::ask(
        &requester.app,
        &requester.device,
        requester.account,
        friend.account,
        30,
        now,
        &mut PatternEntropy(61),
    )
    .unwrap();
    assert_eq!(row.state, OutgoingShareState::Asked);
    let (pending, _) = requester
        .app
        .store()
        .outbox()
        .pending_account_page(requester.account, None, 100)
        .unwrap();
    assert_eq!(
        pending
            .iter()
            .filter(|delivery| {
                delivery.envelope.content_type.as_str() == DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE
            })
            .count(),
        1,
        "the ask is one outbox write"
    );
    assert!(matches!(
        super::ask(
            &requester.app,
            &requester.device,
            requester.account,
            friend.account,
            7,
            now + 1,
            &mut PatternEntropy(62),
        ),
        Err(DmHistoryShareError::Pending)
    ));

    // Seven days after the ask the block is over and a new ask replaces the row.
    let mut stale = row.clone();
    stale.asked_at_ms = now.saturating_sub(7 * day() + 1);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&stale)
        .unwrap();
    let fresh = super::ask(
        &requester.app,
        &requester.device,
        requester.account,
        friend.account,
        7,
        now,
        &mut PatternEntropy(63),
    )
    .unwrap();
    assert_ne!(fresh.request_id, row.request_id);
    assert_eq!(fresh.days, 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ask_to_a_non_friend_is_refused_with_history_share_not_friend() {
    let requester = account(REQUESTER_WORDS, &[64]).await.pop().unwrap();
    let stranger = account(FRIEND_WORDS, &[74]).await.pop().unwrap();
    assert!(matches!(
        super::ask(
            &requester.app,
            &requester.device,
            requester.account,
            stranger.account,
            7,
            now_ms(),
            &mut PatternEntropy(64),
        ),
        Err(DmHistoryShareError::NotFriend)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_for_this_device_lands_and_one_for_another_device_is_dropped_silently() {
    let requester = account(REQUESTER_WORDS, &[65]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[75]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let row = super::ask(
        &requester.app,
        &requester.device,
        requester.account,
        friend.account,
        30,
        now,
        &mut PatternEntropy(65),
    )
    .unwrap();
    let manifest = crate::delivery_retry::recipient_devices::current_manifest(
        &requester.app,
        requester.account,
        friend.account,
    )
    .unwrap();
    let packet = DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant: signed_grant_range(
            &friend,
            &requester,
            row.request_id,
            now.saturating_sub(30 * day()),
            now,
        ),
        estimated_entries: 12,
        ext: Default::default(),
    };
    let plaintext = encode_canonical_body(&packet).unwrap();
    let outcome = super::plan_grant(
        &requester.app,
        requester.account,
        requester.device.device_id(),
        requester.device.generation(),
        friend.account,
        &manifest,
        &plaintext,
        now + 1,
    )
    .unwrap();
    let super::GrantOutcome::Ready(stored) = outcome else {
        panic!("this device's grant is stored");
    };
    assert_eq!(stored.state, OutgoingShareState::Getting);
    assert_eq!(stored.estimate, Some(12));
    assert!(stored.grant.is_some());

    let mut elsewhere = packet.grant.unsigned.clone();
    elsewhere.requester_device_generation = requester.device.generation() + 1;
    let elsewhere = friend
        .device
        .sign_dm_history_share_grant(elsewhere)
        .unwrap();
    let plaintext = encode_canonical_body(&DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant: elsewhere,
        estimated_entries: 0,
        ext: Default::default(),
    })
    .unwrap();
    assert_eq!(
        super::plan_grant(
            &requester.app,
            requester.account,
            requester.device.device_id(),
            requester.device.generation(),
            friend.account,
            &manifest,
            &plaintext,
            now + 2,
        )
        .unwrap(),
        super::GrantOutcome::Dropped
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_range_arrives_newest_first_and_ends_done() {
    let requester = account(REQUESTER_WORDS, &[66]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[76]).await.pop().unwrap();
    befriend(&requester, &friend);
    let server = FriendServer::start(&friend);
    let base = now_ms();
    archive_message_at(&friend, requester.account, 1, base - 100 * day());
    archive_message_at(&friend, requester.account, 2, base - 60 * day());
    archive_message_at(&friend, requester.account, 3, base - 20 * day());
    archive_message_at(&friend, requester.account, 4, base - 3 * day());

    let mut total = 0_u32;
    for (index, (days, newly)) in [(7_u32, 1), (30, 1), (90, 1), (0, 1)]
        .into_iter()
        .enumerate()
    {
        let until = now_ms();
        let request_id = [0x30 + u8::try_from(index).unwrap(); 16];
        let grant = signed_grant_range(
            &friend,
            &requester,
            request_id,
            super::grant_since_ms(days, until),
            until,
        );
        requester
            .app
            .store()
            .put_dm_history_share_outgoing(&getting_row(
                &requester, &friend, request_id, days, grant, until,
            ))
            .unwrap();
        pull(&requester, &friend).await;
        let row = requester
            .app
            .store()
            .dm_history_share_outgoing(requester.account, friend.account)
            .unwrap()
            .unwrap();
        assert_eq!(row.state, OutgoingShareState::Done, "{days} days");
        assert_eq!(row.imported, newly, "{days} days imported");
        total += newly;
        for marker in 1..=4_u8 {
            let in_range = match days {
                0 => true,
                7 => marker == 4,
                30 => marker >= 3,
                _ => marker >= 2,
            };
            assert_eq!(
                message_origin(&requester, &friend, marker).is_some(),
                in_range,
                "{days} days, marker {marker}"
            );
        }
    }
    assert_eq!(total, 4);
    let message = requester
        .app
        .store()
        .message_archive()
        .message(
            requester.account,
            hub_store::dm_id_fixtures::bound_id(friend.account, 4),
        )
        .unwrap()
        .unwrap();
    assert_eq!(message.direction(), LocalMessageDirection::Incoming);
    assert_eq!(message.origin(), ArchivedMessageOrigin::FriendCopy);
    server.shutdown().await;
}

/// The friend's page carries its edit of its own message right after the message: the
/// requester imports both and the pull goes on to the older message past them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_with_the_friends_edit_imports_the_edit_and_ends_done() {
    let requester = account(REQUESTER_WORDS, &[67]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[77]).await.pop().unwrap();
    befriend(&requester, &friend);
    let server = FriendServer::start(&friend);
    let created = now_ms() - 2 * day();
    archive_message_at(&friend, requester.account, 5, created);
    archive_edit_and_reactions(&friend, requester.account, 5, created);
    archive_message_at(&friend, requester.account, 6, created - 10);

    let until = now_ms();
    let request_id = [0x61; 16];
    let grant = signed_grant_range(
        &friend,
        &requester,
        request_id,
        super::grant_since_ms(7, until),
        until,
    );
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 7, grant, until,
        ))
        .unwrap();
    pull(&requester, &friend).await;
    let row = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutgoingShareState::Done);
    assert!(message_origin(&requester, &friend, 5).is_some());
    assert!(
        message_origin(&requester, &friend, 6).is_some(),
        "the pull goes on past the edit"
    );
    let page = requester
        .app
        .store()
        .message_archive()
        .timeline_history_entries(requester.account, friend.account, 0, u64::MAX, None, 8)
        .unwrap();
    assert!(
        page.entries.iter().any(|entry| matches!(
            entry,
            hub_store::MessageArchiveHistoryEntry::Edit { edit, .. }
                if edit.target() == hub_store::dm_id_fixtures::bound_id(friend.account, 5)
        )),
        "the friend's edit is applied"
    );
    server.shutdown().await;
}

/// The approving device is offline; the pull dials the friend's other current device and gets
/// the whole range there instead of backing off at the first failed dial.
/// 0.0.3 review H5: a share that fits in one page published only its share status, so an open
/// chat stayed as it was though the row said Done. The last page refreshes the conversation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_one_page_share_refreshes_the_open_conversation() {
    let requester = account(REQUESTER_WORDS, &[68]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[78]).await.pop().unwrap();
    befriend(&requester, &friend);
    let _server = FriendServer::start(&friend);
    archive_message_at(&friend, requester.account, 7, now_ms() - day());
    let until = now_ms();
    let request_id = [0x62; 16];
    let grant = signed_grant_range(
        &friend,
        &requester,
        request_id,
        super::grant_since_ms(7, until),
        until,
    );
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 7, grant, until,
        ))
        .unwrap();
    let mut invalidations = requester.app.subscribe_state_invalidations();
    pull(&requester, &friend).await;
    let mut refreshed = false;
    while let Ok(notice) = invalidations.try_recv() {
        refreshed |= format!("{:?}", notice.scopes).contains("Conversation");
    }
    assert!(refreshed, "the conversation refreshed after the one page");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_next_device_is_dialed_when_the_signing_device_is_offline() {
    let requester = account(REQUESTER_WORDS, &[77]).await.pop().unwrap();
    let friends = account(FRIEND_WORDS, &[87, 88]).await;
    let signer = &friends[0];
    let second = &friends[1];
    befriend_all_at(
        &requester,
        &[signer, second],
        now_ms().saturating_sub(8 * day()),
    );
    crate::friend_test_support::install_peer_card(
        &requester.app,
        &second.card(),
        second.authority().operations(),
    );
    archive_message_at(
        second,
        requester.account,
        1,
        now_ms().saturating_sub(60_000),
    );
    // Only the second device listens; the signing device is offline.
    let server = FriendServer::start(second);
    let until = now_ms();
    let request_id = [0x45; 16];
    let grant = signed_grant_range(signer, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, signer, request_id, 0, grant, until,
        ))
        .unwrap();

    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        signer.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.state, OutgoingShareState::Done);
    assert_eq!(report.imported, 1);
    assert!(!report.retry);
    assert!(message_origin(&requester, signer, 1).is_some());
    server.shutdown().await;
}

/// The friendship history is read at most once for the whole session, not once per page: the
/// serving device reads it without an approval row, the requester never (rank 38).
#[tokio::test(flavor = "current_thread")]
async fn a_three_page_transfer_loads_the_friendship_evidence_at_most_once() {
    use crate::account_view_publication::{evidence_loads_for_test, reset_evidence_loads_for_test};

    let requester = account(REQUESTER_WORDS, &[78]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[89]).await.pop().unwrap();
    befriend(&requester, &friend);
    let base = now_ms().saturating_sub(3_600_000);
    for marker in 1..=130_u8 {
        archive_message_at(
            &friend,
            requester.account,
            marker,
            base + u64::from(marker) * 10,
        );
    }
    let server = FriendServer::start(&friend);
    let until = now_ms();
    let request_id = [0x46; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();

    reset_evidence_loads_for_test();
    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.state, OutgoingShareState::Done);
    assert_eq!(report.imported, 130, "three pages: 64, 64 and 2");
    assert_eq!(
        evidence_loads_for_test(),
        1,
        "one friendship-history load on the serving device, which holds no approval row here; the requester's row was checked when its grant arrived"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_link_resumes_from_its_stored_cursor_without_a_gap_or_a_duplicate() {
    let requester = account(REQUESTER_WORDS, &[67]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[77]).await.pop().unwrap();
    befriend(&requester, &friend);
    let base = now_ms().saturating_sub(3_600_000);
    for marker in 1..=70_u8 {
        archive_message_at(
            &friend,
            requester.account,
            marker,
            base + u64::from(marker) * 10,
        );
    }
    let until = now_ms();
    let request_id = [0x41; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();

    let limited = FriendServer::start_limited(&friend, 1);
    let first = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(first.retry, "the dropped link keeps the pull going");
    assert_eq!(first.imported, 64);
    let row = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutgoingShareState::Getting);
    assert!(
        row.cursor.is_some(),
        "the applied page persisted its cursor"
    );
    assert!(row.server_device_id.is_some());
    let held = (1..=70_u8)
        .filter(|marker| message_origin(&requester, &friend, *marker).is_some())
        .count();
    assert_eq!(held, 64, "the first page landed before the drop");

    // The same server now answers the resumed pull from the stored cursor.
    let second = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!second.retry);
    assert_eq!(second.state, OutgoingShareState::Done);
    assert_eq!(second.imported, 70, "64 held plus the last six");
    for marker in 1..=70_u8 {
        assert!(
            message_origin(&requester, &friend, marker).is_some(),
            "marker {marker} arrived exactly once"
        );
    }
    limited.shutdown().await;
}

/// A Cancel between two pages leaves no row: the resumed pull writes nothing and ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_between_two_pages_leaves_no_row() {
    let requester = account(REQUESTER_WORDS, &[79]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[90]).await.pop().unwrap();
    befriend(&requester, &friend);
    let base = now_ms().saturating_sub(3_600_000);
    for marker in 1..=70_u8 {
        archive_message_at(
            &friend,
            requester.account,
            marker,
            base + u64::from(marker) * 10,
        );
    }
    let until = now_ms();
    let request_id = [0x47; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let server = FriendServer::start_limited(&friend, 1);
    let first = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(first.retry);
    assert_eq!(first.imported, 64);

    super::cancel(&requester.app, requester.account, friend.account).unwrap();
    assert!(
        requester
            .app
            .store()
            .dm_history_share_outgoing(requester.account, friend.account)
            .unwrap()
            .is_none()
    );

    let second = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(second.is_none(), "the cancelled pull is not brought back");
    assert!(
        requester
            .app
            .store()
            .dm_history_share_outgoing(requester.account, friend.account)
            .unwrap()
            .is_none(),
        "a cancelled row stays cancelled"
    );
    assert_eq!(
        (1..=70_u8)
            .filter(|marker| message_origin(&requester, &friend, *marker).is_some())
            .count(),
        64,
        "what arrived before the cancel stays"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_that_expires_between_pages_ends_cleanly_and_keeps_what_arrived() {
    let requester = account(REQUESTER_WORDS, &[68]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[78]).await.pop().unwrap();
    befriend(&requester, &friend);
    let base = now_ms()
        .saturating_sub(DM_HISTORY_SHARE_GRANT_LIFETIME_MS)
        .saturating_sub(3_600_000);
    let archiving = Instant::now();
    for marker in 1..=70_u8 {
        archive_message_at(
            &friend,
            requester.account,
            marker,
            base + u64::from(marker) * 10,
        );
    }
    // The friendship is eight days old, so a grant issued almost seven days ago is still one the
    // coordinator's lifetime rule accepts. It outlives the first page, whose 64 imports cost
    // about what archiving 70 messages did, on a slow machine too.
    let lifetime = (archiving.elapsed() * 3).max(Duration::from_secs(5));
    let expires = Instant::now() + lifetime;
    let until = now_ms()
        .saturating_sub(DM_HISTORY_SHARE_GRANT_LIFETIME_MS)
        .saturating_add(u64::try_from(lifetime.as_millis()).unwrap());
    let request_id = [0x42; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();

    let limited = FriendServer::start_limited(&friend, 1);
    let first = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(first.retry);
    assert_eq!(first.imported, 64);
    tokio::time::sleep_until((expires + Duration::from_secs(1)).into()).await;

    let second = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!second.retry);
    assert_eq!(second.state, OutgoingShareState::Ended);
    assert_eq!(second.imported, 64);
    // The first page is newest first, so it holds the newest 64 of the 70 messages.
    for marker in 7..=70_u8 {
        assert!(message_origin(&requester, &friend, marker).is_some());
    }
    limited.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sibling_copy_replaces_a_friend_copy_and_never_the_other_way() {
    let requester = account(REQUESTER_WORDS, &[69]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[79]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let delivery_id = hub_store::dm_id_fixtures::bound_id(friend.account, 0x51);
    let created_at_ms = now.saturating_sub(1_000);
    let friend_body = DirectMessage::encode_text("friend copy", None, [0x51; 16]).unwrap();
    let true_body = DirectMessage::encode_text("the true text", None, [0x51; 16]).unwrap();
    assert!(matches!(
        requester
            .app
            .store()
            .message_archive()
            .admit_friend_copy(
                &requester.device,
                requester.account,
                copied_message(
                    &requester,
                    &friend,
                    delivery_id,
                    &friend_body,
                    created_at_ms,
                ),
                now,
                &mut PatternEntropy(69),
            )
            .unwrap(),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert_eq!(
        message_origin(&requester, &friend, 0x51),
        Some(ArchivedMessageOrigin::FriendCopy)
    );
    assert!(
        matches!(
            requester
                .app
                .store()
                .message_archive()
                .admit_copied(
                    &requester.device,
                    requester.account,
                    copied_message(&requester, &friend, delivery_id, &true_body, created_at_ms,),
                    now + 1,
                    &mut PatternEntropy(70),
                )
                .unwrap(),
            MessageArchiveInsertOutcome::Inserted { .. }
        ),
        "a differing sibling copy replaces a friend copy instead of a DeliveryConflict"
    );
    assert_eq!(
        message_origin(&requester, &friend, 0x51),
        Some(ArchivedMessageOrigin::Delivered)
    );

    // The reverse never happens: a friend copy never changes the held delivered copy.
    let other = hub_store::dm_id_fixtures::bound_id(friend.account, 0x53);
    let other_body = DirectMessage::encode_text("the true text", None, [0x53; 16]).unwrap();
    let delivered = copied_message(&requester, &friend, other, &other_body, created_at_ms);
    requester
        .app
        .store()
        .message_archive()
        .admit_copied(
            &requester.device,
            requester.account,
            delivered,
            now + 2,
            &mut PatternEntropy(71),
        )
        .unwrap();
    let evil_body = DirectMessage::encode_text("friend copy", None, [0x53; 16]).unwrap();
    let evil = copied_message(&requester, &friend, other, &evil_body, created_at_ms);
    requester
        .app
        .store()
        .message_archive()
        .admit_friend_copy(
            &requester.device,
            requester.account,
            evil,
            now + 3,
            &mut PatternEntropy(72),
        )
        .unwrap();
    assert_eq!(
        requester
            .app
            .store()
            .message_archive()
            .message(requester.account, other)
            .unwrap()
            .unwrap()
            .origin(),
        ArchivedMessageOrigin::Delivered
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_grant_is_gone_after_unfriend_then_refriend() {
    let requester = account(REQUESTER_WORDS, &[72]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[82]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message_at(
        &friend,
        requester.account,
        1,
        now_ms().saturating_sub(60_000),
    );
    let now = now_ms();
    let old = signed_grant_range(
        &friend,
        &requester,
        [0x61; 16],
        now.saturating_sub(60_000),
        now.saturating_sub(30_000),
    );
    friend
        .app
        .friend_private_decisions()
        .remove_friend(&friend.device, requester.account, now)
        .unwrap();
    friend.app.rebuild_account_view(friend.account).unwrap();
    // Rule 2.1: a request to a friend is refused, so the requester ends its side too before
    // it asks again (it never received the friend's removal here).
    requester
        .app
        .friend_private_decisions()
        .remove_friend(&requester.device, friend.account, now)
        .unwrap();
    requester
        .app
        .rebuild_account_view(requester.account)
        .unwrap();
    befriend_all_at(&requester, &[&friend], now + 1);
    let server = FriendServer::start(&friend);
    let mut client = super::serve_tests::ShareClient::connect(&requester, &friend).await;
    client.send(&super::serve_tests::hello(&old)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_old_grant_is_gone_after_block_then_unblock() {
    let requester = account(REQUESTER_WORDS, &[73]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[83]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message_at(
        &friend,
        requester.account,
        1,
        now_ms().saturating_sub(60_000),
    );
    let now = now_ms();
    let old = signed_grant_range(
        &friend,
        &requester,
        [0x62; 16],
        now.saturating_sub(60_000),
        now.saturating_sub(30_000),
    );
    friend
        .app
        .friend_private_decisions()
        .block(&friend.device, requester.account, now)
        .unwrap();
    friend
        .app
        .friend_private_decisions()
        .unblock(&friend.device, requester.account, now + 1)
        .unwrap();
    friend.app.rebuild_account_view(friend.account).unwrap();
    let server = FriendServer::start(&friend);
    let mut client = super::serve_tests::ShareClient::connect(&requester, &friend).await;
    client.send(&super::serve_tests::hello(&old)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    drop(client);
    server.shutdown().await;
}

/// The two imported-message rules the desktop reads: no unread count and no activity row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn imported_messages_raise_no_activity_and_are_never_unread() {
    let requester = account(REQUESTER_WORDS, &[74]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[84]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message_at(
        &friend,
        requester.account,
        1,
        now_ms().saturating_sub(60_000),
    );
    let server = FriendServer::start(&friend);
    let until = now_ms();
    let request_id = [0x43; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let activity_before = requester
        .app
        .store()
        .packet_activity()
        .page(requester.account, None, 10)
        .unwrap()
        .records
        .len();
    pull(&requester, &friend).await;
    let page = requester
        .app
        .message_history()
        .page(
            &requester.device,
            requester.account,
            friend.account,
            None,
            10,
        )
        .unwrap();
    let message = page.messages.first().expect("the imported message");
    assert!(message.friend_copy);
    let activity_after = requester
        .app
        .store()
        .packet_activity()
        .page(requester.account, None, 10)
        .unwrap()
        .records
        .len();
    assert_eq!(
        activity_after, activity_before,
        "a friend copy writes no packet-activity row"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_whose_signature_no_longer_verifies_ends_the_pull() {
    // A stored grant whose signer is no longer current never pulls; the row ends and asks again.
    let requester = account(REQUESTER_WORDS, &[75]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[85]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let mut grant = signed_grant_range(&friend, &requester, [0x44; 16], 0, now);
    grant.unsigned.since_ms = grant.unsigned.since_ms.saturating_add(1);
    let row = getting_row(&requester, &friend, [0x44; 16], 0, grant, now);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&row)
        .unwrap();
    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.state, OutgoingShareState::Ended);
    assert_eq!(
        requester
            .app
            .store()
            .dm_history_share_outgoing(requester.account, friend.account)
            .unwrap()
            .unwrap()
            .state,
        OutgoingShareState::Ended
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_grant_with_a_stale_signature_never_stores() {
    let requester = account(REQUESTER_WORDS, &[76]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[86]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let row = super::ask(
        &requester.app,
        &requester.device,
        requester.account,
        friend.account,
        7,
        now,
        &mut PatternEntropy(76),
    )
    .unwrap();
    let manifest = crate::delivery_retry::recipient_devices::current_manifest(
        &requester.app,
        requester.account,
        friend.account,
    )
    .unwrap();
    let mut unsigned = DmHistoryShareGrantUnsigned {
        version: WireVersion::new(),
        grant_id: row.request_id,
        owner_account_id: friend.account,
        signer_device_id: friend.device.device_id(),
        signer_device_generation: friend.device.generation(),
        requester_account_id: requester.account,
        requester_device_id: requester.device.device_id(),
        requester_device_generation: requester.device.generation(),
        since_ms: now.saturating_sub(7 * day()),
        until_ms: now,
        issued_at_ms: now,
        expires_at_ms: now + DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
        ext: Default::default(),
    };
    unsigned.since_ms = unsigned.since_ms.saturating_sub(1);
    let mut grant = friend.device.sign_dm_history_share_grant(unsigned).unwrap();
    grant.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    let plaintext = encode_canonical_body(&DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant,
        estimated_entries: 0,
        ext: Default::default(),
    })
    .unwrap();
    assert_eq!(
        super::plan_grant(
            &requester.app,
            requester.account,
            requester.device.device_id(),
            requester.device.generation(),
            friend.account,
            &manifest,
            &plaintext,
            now + 1,
        )
        .unwrap(),
        super::GrantOutcome::Dropped
    );
    assert!(matches!(
        requester
            .app
            .store()
            .dm_history_share_outgoing(requester.account, friend.account)
            .unwrap()
            .unwrap()
            .state,
        OutgoingShareState::Asked
    ));
    assert!(
        requester
            .app
            .store()
            .dm_history_share_outgoing(requester.account, friend.account)
            .unwrap()
            .unwrap()
            .grant
            .is_none()
    );
}

/// A share endpoint that answers every connection by closing it: the friend is there but can
/// never serve, the protocol-level form of unreachable for this schedule test.
#[derive(Debug)]
struct DroppingShareHandler {
    dials: Arc<AtomicU64>,
}

impl HubProtocolHandler for DroppingShareHandler {
    async fn accept(&self, _connection: HubConnection) -> Result<(), hub_net::ProtocolAcceptError> {
        self.dials.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A friend that serves one page and then never answers the next WANT: a pull that cannot be
/// cancelled while it waits for a frame keeps shutdown waiting.
#[derive(Debug)]
struct OnePageThenSilent {
    friend: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    until: u64,
}

impl HubProtocolHandler for OnePageThenSilent {
    async fn accept(&self, connection: HubConnection) -> Result<(), hub_net::ProtocolAcceptError> {
        const TIMEOUT: Duration = Duration::from_secs(5);
        let Ok(stream) = connection.accept_bi().await else {
            return Ok(());
        };
        let (mut send, mut recv) = stream.into_parts();
        let Ok(raw) = read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], TIMEOUT).await
        else {
            return Ok(());
        };
        let Ok(hello) = raw.decode::<DmHistoryShareFrame>() else {
            return Ok(());
        };
        if read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], TIMEOUT)
            .await
            .is_err()
        {
            return Ok(());
        }
        let page = DmHistorySharePage {
            entries: BoundedVec::new(vec![shared_message(
                self.friend,
                self.peer,
                1,
                self.until.saturating_sub(1_000),
            )])
            .unwrap(),
            next: Some(DmHistoryShareCursor {
                created_at_ms: self.until.saturating_sub(1_000),
                seq: 1,
                app: None,
            }),
            done: false,
            ext: Default::default(),
        };
        let Ok(frame) = DmHistoryShareFrame::page(hello.grant_id, &page) else {
            return Ok(());
        };
        let Ok(body) = encode_canonical_body(&frame) else {
            return Ok(());
        };
        if write_frame(send.send_mut(), MessageType::DmHistoryShare, &body, TIMEOUT)
            .await
            .is_err()
        {
            return Ok(());
        }
        // The connection stays open with no next page, as a stalled friend device does.
        std::future::pending::<()>().await;
        Ok(())
    }
}

/// Serves one prepared page per `WANT`, in order, then closes: a scripted friend for the
/// requester's admission and cursor rules.
#[derive(Debug)]
struct ScriptedShareHandler {
    pages: Arc<Mutex<VecDeque<DmHistorySharePage>>>,
}

impl HubProtocolHandler for ScriptedShareHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), hub_net::ProtocolAcceptError> {
        const TIMEOUT: Duration = Duration::from_secs(5);
        let Ok(stream) = connection.accept_bi().await else {
            return Ok(());
        };
        let (mut send, mut recv) = stream.into_parts();
        let Ok(raw) = read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], TIMEOUT).await
        else {
            return Ok(());
        };
        let Ok(hello) = raw.decode::<DmHistoryShareFrame>() else {
            return Ok(());
        };
        loop {
            let page = self
                .pages
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .pop_front();
            let Some(page) = page else {
                break;
            };
            if read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], TIMEOUT)
                .await
                .is_err()
            {
                break;
            }
            let Ok(frame) = DmHistoryShareFrame::page(hello.grant_id, &page) else {
                break;
            };
            let Ok(body) = encode_canonical_body(&frame) else {
                break;
            };
            if write_frame(send.send_mut(), MessageType::DmHistoryShare, &body, TIMEOUT)
                .await
                .is_err()
            {
                break;
            }
        }
        let _ = send.send_mut().finish();
        // The frame must reach the requester before the scripted connection goes away.
        let _ = tokio::time::timeout(TIMEOUT, send.send_mut().stopped()).await;
        Ok(())
    }
}

/// A newer friend that sends an even (skippable) frame kind this build does not know before
/// each page, and counts the WANTs it reads until the requester leaves.
#[derive(Debug)]
struct NoisyShareHandler {
    pages: Arc<Mutex<VecDeque<DmHistorySharePage>>>,
    wants: Arc<AtomicU64>,
    done: Arc<tokio::sync::Notify>,
}

/// A frame of the unknown even kind 100, as a later release could send.
fn unknown_even_frame(grant_id: [u8; 16]) -> Vec<u8> {
    let close = DmHistoryShareFrame::close(
        grant_id,
        &hub_core::dm_history_share::DmHistoryShareClose {
            code: hub_core::dm_history_share::DmHistoryShareCloseCode::GONE,
            ext: Default::default(),
        },
    )
    .unwrap();
    // The canonical form leaves an empty extension region off the end.
    postcard::to_allocvec(&(close.version, 100_u16, close.grant_id, &close.payload)).unwrap()
}

impl HubProtocolHandler for NoisyShareHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), hub_net::ProtocolAcceptError> {
        const TIMEOUT: Duration = Duration::from_secs(5);
        let Ok(stream) = connection.accept_bi().await else {
            return Ok(());
        };
        let (mut send, mut recv) = stream.into_parts();
        let Ok(raw) = read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], TIMEOUT).await
        else {
            return Ok(());
        };
        let Ok(hello) = raw.decode::<DmHistoryShareFrame>() else {
            return Ok(());
        };
        while read_frame(recv.recv_mut(), &[MessageType::DmHistoryShare], TIMEOUT)
            .await
            .is_ok()
        {
            self.wants.fetch_add(1, Ordering::SeqCst);
            let page = self
                .pages
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .pop_front();
            let Some(page) = page else {
                continue;
            };
            let noise = unknown_even_frame(hello.grant_id);
            let page =
                encode_canonical_body(&DmHistoryShareFrame::page(hello.grant_id, &page).unwrap())
                    .unwrap();
            for body in [noise, page] {
                if write_frame(send.send_mut(), MessageType::DmHistoryShare, &body, TIMEOUT)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
        self.done.notify_one();
        Ok(())
    }
}

fn start_scripted(friend: &TestDevice, pages: Vec<DmHistorySharePage>) -> iroh::protocol::Router {
    HubRouterBuilder::new(friend.endpoint.clone())
        .accept_handler(
            HubProtocol::DmHistoryShare,
            ScriptedShareHandler {
                pages: Arc::new(Mutex::new(VecDeque::from(pages))),
            },
        )
        .unwrap()
        .spawn()
        .unwrap()
}

/// `friend`'s own message `marker` as its share page names it to `peer` (its id bound to the
/// friend, A1).
fn shared_message(
    friend: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    marker: u8,
    created_at_ms: u64,
) -> DmHistoryEntry {
    DmHistoryEntry::encode(
        u64::from(marker),
        peer,
        &DecodedDmHistoryEntry::Message(DmHistoryMessage {
            direction: ActivityDirection::SENT,
            delivery_id: hub_store::dm_id_fixtures::bound_id(friend, marker),
            packet_id: hub_core::ids::PacketId::from_bytes([marker; 32]),
            created_at_ms,
            content_type: ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
            body: BoundedBytes::new(
                DirectMessage::encode_text(
                    "shared",
                    None,
                    hub_store::dm_id_fixtures::fixture_salt(marker),
                )
                .unwrap(),
            )
            .unwrap(),
            ext: Default::default(),
        }),
    )
    .unwrap()
}

fn unknown_kind_entry(seq: u64, peer: hub_core::ids::AccountId) -> DmHistoryEntry {
    let bytes = postcard::to_allocvec(&(
        seq,
        peer,
        999_u16,
        DmHistoryEntryPayload::new(Vec::new()).unwrap(),
    ))
    .unwrap();
    postcard::from_bytes(&bytes).unwrap()
}

async fn wait_for_pull_attempts(request_id: [u8; 16], expected: u64) {
    for _ in 0..2_000 {
        if pull_attempts_for_test(request_id) >= expected {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!(
        "expected {expected} pull attempts, saw {}",
        pull_attempts_for_test(request_id)
    );
}

/// Spec test 9: another account's entry, a `READ`, a `DELETE`, an unknown kind and a time
/// outside the grant are skipped; the valid entries land and the pull reaches `Done`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_skips_bad_entries_and_still_reaches_done() {
    let requester = account(REQUESTER_WORDS, &[81]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[92]).await.pop().unwrap();
    befriend(&requester, &friend);
    let until = now_ms();
    let request_id = [0x4a; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let read = DmHistoryEntry::encode(
        4,
        requester.account,
        &DecodedDmHistoryEntry::Read(DmHistoryRead {
            through_created_at_ms: until.saturating_sub(1),
            ext: Default::default(),
        }),
    )
    .unwrap();
    let delete = DmHistoryEntry::encode(
        5,
        requester.account,
        &DecodedDmHistoryEntry::Delete(DmHistoryDelete {
            target: DeliveryId::from_bytes([0x7d; 16]),
            direction: hub_core::wire::ActivityDirection::SENT,
            deleted_at_ms: until.saturating_sub(1),
            ext: Default::default(),
        }),
    )
    .unwrap();
    let page = DmHistorySharePage {
        entries: BoundedVec::new(vec![
            shared_message(
                friend.account,
                requester.account,
                1,
                until.saturating_sub(1_000),
            ),
            shared_message(
                friend.account,
                hub_core::ids::AccountId::from_bytes([0x66; 32]),
                3,
                until.saturating_sub(1_500),
            ),
            read,
            delete,
            unknown_kind_entry(6, requester.account),
            shared_message(
                friend.account,
                requester.account,
                2,
                until.saturating_sub(2_000),
            ),
            shared_message(
                friend.account,
                requester.account,
                7,
                until.saturating_add(1),
            ),
        ])
        .unwrap(),
        next: None,
        done: true,
        ext: Default::default(),
    };
    let router = start_scripted(&friend, vec![page]);
    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.state, OutgoingShareState::Done);
    assert_eq!(report.imported, 2, "only the two in-range messages");
    assert!(message_origin(&requester, &friend, 1).is_some());
    assert!(message_origin(&requester, &friend, 2).is_some());
    for skipped in [3, 7] {
        assert!(
            message_origin(&requester, &friend, skipped).is_none(),
            "marker {skipped} is skipped"
        );
    }
    let row = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.imported, 2);
    let _ = router.shutdown().await;
}

/// R-M2: a skippable frame before a page answers nothing; the requester reads on without
/// sending another WANT, so every page answers its own WANT and the pull reaches `Done`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_skipped_frame_kind_sends_no_second_want() {
    let requester = account(REQUESTER_WORDS, &[84]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[95]).await.pop().unwrap();
    befriend(&requester, &friend);
    let until = now_ms();
    let request_id = [0x4b; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let cursor = DmHistoryShareCursor {
        created_at_ms: until.saturating_sub(1_000),
        seq: 1,
        app: None,
    };
    let pages = vec![
        DmHistorySharePage {
            entries: BoundedVec::new(vec![shared_message(
                friend.account,
                requester.account,
                1,
                until.saturating_sub(1_000),
            )])
            .unwrap(),
            next: Some(cursor),
            done: false,
            ext: Default::default(),
        },
        DmHistorySharePage {
            entries: BoundedVec::new(vec![shared_message(
                friend.account,
                requester.account,
                2,
                until.saturating_sub(2_000),
            )])
            .unwrap(),
            next: None,
            done: true,
            ext: Default::default(),
        },
    ];
    let wants = Arc::new(AtomicU64::new(0));
    let done = Arc::new(tokio::sync::Notify::new());
    let router = HubRouterBuilder::new(friend.endpoint.clone())
        .accept_handler(
            HubProtocol::DmHistoryShare,
            NoisyShareHandler {
                pages: Arc::new(Mutex::new(VecDeque::from(pages))),
                wants: Arc::clone(&wants),
                done: Arc::clone(&done),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.state, OutgoingShareState::Done);
    assert_eq!(report.imported, 2);
    tokio::time::timeout(Duration::from_secs(10), done.notified())
        .await
        .expect("the friend sees the requester leave");
    assert_eq!(wants.load(Ordering::SeqCst), 2, "one WANT per page");
    let _ = router.shutdown().await;
}

/// H3: a friend that answers every WANT with another page cannot keep one pull running past
/// its page budget; the stored cursor keeps the rest for the next trigger.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_pull_stops_at_its_page_budget() {
    let requester = account(REQUESTER_WORDS, &[83]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[94]).await.pop().unwrap();
    befriend(&requester, &friend);
    let until = now_ms();
    let request_id = [0x4c; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let pages = (0..70)
        .map(|index| {
            let created_at_ms = until.saturating_sub((index + 1) * 100);
            DmHistorySharePage {
                entries: BoundedVec::new(vec![shared_message(
                    friend.account,
                    requester.account,
                    u8::try_from(index + 1).unwrap(),
                    created_at_ms,
                )])
                .unwrap(),
                next: Some(DmHistoryShareCursor {
                    created_at_ms,
                    seq: index + 1,
                    app: None,
                }),
                done: false,
                ext: Default::default(),
            }
        })
        .collect();
    let router = start_scripted(&friend, pages);
    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(report.retry, "the rest waits for the next trigger");
    assert_eq!(report.imported, 64, "one pull applies only its page budget");
    let row = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.imported, 64);
    assert_eq!(
        row.cursor.map(|cursor| cursor.seq),
        Some(64),
        "the cursor kept the pages that did arrive"
    );
    let _ = router.shutdown().await;
}

/// H3: a silent friend never keeps shutdown waiting: the pull watches the runtime's cancellation
/// while it waits for a frame.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_does_not_wait_for_a_silent_share_pull() {
    let requester = account(REQUESTER_WORDS, &[84]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[95]).await.pop().unwrap();
    befriend(&requester, &friend);
    let until = now_ms();
    let request_id = [0x4d; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let router = HubRouterBuilder::new(friend.endpoint.clone())
        .accept_handler(
            HubProtocol::DmHistoryShare,
            OnePageThenSilent {
                friend: friend.account,
                peer: requester.account,
                until,
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    let runtime = DmHistoryShareRuntime::spawn(
        Arc::clone(&requester.app),
        requester.endpoint.clone(),
        requester.identity(),
        Arc::clone(&requester.device),
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while message_origin(&requester, &friend, 1).is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the friend served one page");
    let shutdown = tokio::time::timeout(Duration::from_secs(5), runtime.shutdown()).await;
    let _ = router.shutdown().await;
    assert!(
        shutdown.is_ok(),
        "shutdown waited for the silent friend's next frame"
    );
}

/// A page whose cursor does not move strictly below the one just sent would repeat forever; it
/// ends that device instead of applying the page again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repeating_page_cursor_ends_that_device() {
    let requester = account(REQUESTER_WORDS, &[82]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[93]).await.pop().unwrap();
    befriend(&requester, &friend);
    let until = now_ms();
    let request_id = [0x4b; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let stuck = DmHistoryShareCursor {
        created_at_ms: until.saturating_sub(500),
        seq: 3,
        app: None,
    };
    let first = DmHistorySharePage {
        entries: BoundedVec::new(vec![shared_message(
            friend.account,
            requester.account,
            1,
            until.saturating_sub(1_000),
        )])
        .unwrap(),
        next: Some(stuck),
        done: false,
        ext: Default::default(),
    };
    let repeated = DmHistorySharePage {
        entries: BoundedVec::new(vec![shared_message(
            friend.account,
            requester.account,
            2,
            until.saturating_sub(2_000),
        )])
        .unwrap(),
        next: Some(stuck),
        done: false,
        ext: Default::default(),
    };
    let router = start_scripted(&friend, vec![first, repeated]);
    let report = pull_share(
        &requester.app,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!report.retry, "the device is not retried at once");
    assert_eq!(report.state, OutgoingShareState::Ended);
    assert_eq!(report.imported, 1, "the repeated page is not applied");
    assert!(message_origin(&requester, &friend, 1).is_some());
    assert!(message_origin(&requester, &friend, 2).is_none());
    let _ = router.shutdown().await;
}

/// An unreachable friend is dialed on its own backoff schedule: neither its own page events nor
/// account projections redial it, while a peer-ready, a route change or a new grant does.
#[tokio::test(flavor = "current_thread")]
async fn an_offline_friend_is_dialed_on_the_backoff_schedule_not_once_per_event() {
    let requester = account(REQUESTER_WORDS, &[80]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[91]).await.pop().unwrap();
    befriend(&requester, &friend);
    let until = now_ms();
    let request_id = [0x48; 16];
    let grant = signed_grant_range(&friend, &requester, request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester, &friend, request_id, 0, grant, until,
        ))
        .unwrap();
    let dials = Arc::new(AtomicU64::new(0));
    let router = HubRouterBuilder::new(friend.endpoint.clone())
        .accept_handler(
            HubProtocol::DmHistoryShare,
            DroppingShareHandler {
                dials: Arc::clone(&dials),
            },
        )
        .unwrap()
        .spawn()
        .unwrap();
    reset_pull_attempts_for_test(request_id);
    tokio::time::pause();

    let runtime = DmHistoryShareRuntime::spawn(
        Arc::clone(&requester.app),
        requester.endpoint.clone(),
        requester.identity(),
        Arc::clone(&requester.device),
    );
    wait_for_pull_attempts(request_id, 1).await;
    // Let the first dial fail and the runtime settle into its backoff.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(pull_attempts_for_test(request_id), 1);

    // A page's own invalidations and account projections are not a reason to dial again.
    for _ in 0..20 {
        requester
            .app
            .publish_state_invalidation(
                requester.account,
                [crate::StateInvalidationScope::AccountProjection],
            )
            .unwrap();
        requester
            .app
            .publish_state_invalidation(
                requester.account,
                [crate::StateInvalidationScope::DmHistoryShare {
                    peer_account_id: friend.account,
                }],
            )
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        pull_attempts_for_test(request_id),
        1,
        "own invalidations do not redial"
    );

    tokio::time::advance(Duration::from_secs(14)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        pull_attempts_for_test(request_id),
        1,
        "the first retry waits its fifteen seconds"
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    wait_for_pull_attempts(request_id, 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(pull_attempts_for_test(request_id), 2);

    // The friend's device comes online: this peer wakes before its next backoff.
    requester
        .app
        .publish_state_invalidation(
            requester.account,
            [crate::StateInvalidationScope::DmHistoryPeerReady {
                device_id: friend.device.device_id(),
                device_generation: friend.device.generation(),
            }],
        )
        .unwrap();
    wait_for_pull_attempts(request_id, 3).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A route change wakes every waiting peer.
    requester
        .app
        .publish_state_invalidation(
            requester.account,
            [crate::StateInvalidationScope::NetworkRoutes],
        )
        .unwrap();
    wait_for_pull_attempts(request_id, 4).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A new grant row for the same peer wakes at once too.
    let new_request_id = [0x49; 16];
    let new_grant = signed_grant_range(&friend, &requester, new_request_id, 0, until);
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&getting_row(
            &requester,
            &friend,
            new_request_id,
            0,
            new_grant,
            until,
        ))
        .unwrap();
    reset_pull_attempts_for_test(new_request_id);
    requester
        .app
        .publish_state_invalidation(
            requester.account,
            [crate::StateInvalidationScope::DmHistoryShare {
                peer_account_id: friend.account,
            }],
        )
        .unwrap();
    wait_for_pull_attempts(new_request_id, 1).await;
    // Shutdown now cancels a pull promptly, so let the accepted dial land before it.
    tokio::time::timeout(Duration::from_secs(5), async {
        while dials.load(Ordering::SeqCst) < 5 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the new grant's dial reached the friend");

    runtime.shutdown().await.unwrap();
    let _ = router.shutdown().await;
    assert_eq!(
        dials.load(Ordering::SeqCst),
        5,
        "one dial on the first try, three wakes and the new grant"
    );
}

/// Spec test 21: after a real restore, a 30-day ask still passes `plan_grant` (the restored
/// store reads its standing `CONTACT_ACCEPTED` with `load_event`) and the history returns.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_device_asks_thirty_days_and_receives_history() {
    use hub_crypto::VaultPassword;
    use hub_net::EndpointMode;

    let fixture = crate::account_restore_tests::joined_friend_restore_fixture().await;
    fixture.runtime.shutdown().await.unwrap();
    let restored = Arc::clone(&fixture.restored);
    let node = restored
        .unlock_local_device_password(&VaultPassword::new("joined-local-handoff"), now_ms())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let (_, device, endpoint) = node.into_runtime_parts();
    let requester = TestDevice::from_app(Arc::clone(&restored), device, endpoint);
    let friend = account(FRIEND_WORDS, &[95]).await.pop().unwrap();
    // A restored device publishes its local mailbox authority before it can author a request;
    // the fixture's restore stops at "mailbox unavailable", so that half is installed here.
    let mnemonic = hub_crypto::AccountMnemonic::import(REQUESTER_WORDS).unwrap();
    restored
        .store()
        .hub_cards()
        .remove_account(requester.account)
        .unwrap();
    crate::friend_test_support::install_local(
        &restored,
        &mnemonic,
        &requester.device,
        requester.authority().operations(),
    );
    // The friend's card and request discovery install on the restored device; the restored
    // device's own discovery is not available, so its card and authority install on the friend
    // directly.
    crate::friend_test_support::know_peer(&restored, &friend.app);
    crate::friend_test_support::install_peer_authority(
        &friend.app,
        requester.account,
        requester.authority().operations(),
    );
    crate::friend_test_support::install_peer_card(
        &friend.app,
        &requester.card(),
        requester.authority().operations(),
    );
    super::serve_tests::befriend_installed(
        &requester,
        &[&friend],
        now_ms().saturating_sub(8 * day()),
    );
    let base = now_ms();
    archive_message_at(
        &friend,
        requester.account,
        1,
        base.saturating_sub(20 * day()),
    );
    archive_message_at(
        &friend,
        requester.account,
        2,
        base.saturating_sub(40 * day()),
    );
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let row = super::ask(
        &restored,
        &requester.device,
        requester.account,
        friend.account,
        30,
        now,
        &mut PatternEntropy(95),
    )
    .unwrap();
    assert_eq!(row.days, 30);
    let manifest = crate::delivery_retry::recipient_devices::current_manifest(
        &restored,
        requester.account,
        friend.account,
    )
    .unwrap();
    let grant = signed_grant_range(
        &friend,
        &requester,
        row.request_id,
        super::grant_since_ms(30, now),
        now,
    );
    let plaintext = encode_canonical_body(&DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant,
        estimated_entries: 1,
        ext: Default::default(),
    })
    .unwrap();
    let outcome = super::plan_grant(
        &restored,
        requester.account,
        requester.device.device_id(),
        requester.device.generation(),
        friend.account,
        &manifest,
        &plaintext,
        now + 1,
    )
    .unwrap();
    let super::GrantOutcome::Ready(planned) = outcome else {
        panic!("the restored store's standing contact must accept its grant");
    };
    restored
        .store()
        .put_dm_history_share_outgoing(&planned)
        .unwrap();
    let report = pull_share(
        &restored,
        &requester.endpoint,
        requester.identity(),
        Arc::clone(&requester.device),
        friend.account,
        &CancellationToken::new(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(report.state, OutgoingShareState::Done);
    assert_eq!(report.imported, 1, "only the message inside thirty days");
    assert!(message_origin(&requester, &friend, 1).is_some());
    assert!(message_origin(&requester, &friend, 2).is_none());

    // A standing acceptance whose stored event is missing is not a reason to serve a grant.
    let friendships = crate::relationship_authoring::standing_friendships(
        &restored,
        requester.account,
        friend.account,
    )
    .unwrap();
    assert!(!friendships.is_empty());
    for (event_id, _) in friendships {
        restored
            .store()
            .relationships()
            .remove_event_for_test(requester.account, event_id)
            .unwrap();
    }
    assert!(
        !super::grant_after_friendship(&restored, requester.account, friend.account, now).unwrap()
    );
    server.shutdown().await;
    fixture.holder_router.shutdown().await.unwrap();
    fixture.holder_node.shutdown().await;
}
