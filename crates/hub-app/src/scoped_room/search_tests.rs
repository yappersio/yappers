//! In-process tests for ADR 0055 plan slice S22 (local per-channel message
//! search over the scoped projection): case/accent-insensitive matching,
//! edit/delete interaction, paging and cursor scoping, the per-call work
//! bounds, an attachment file-name match, and the key-material/access gates
//! -- exercised purely through [`super::ScopedRoomUseCases`]. No network
//! session anywhere in this file, matching `super::projection_tests`'s own
//! scope.
//!
//! `TestAccount`/`setup_owned_channel` are a trimmed, independent copy of
//! `projection_tests`'s own same-named helpers -- that file's own doc
//! comment already explains why sibling test modules in this crate each
//! keep their own copy rather than sharing one across a module boundary
//! neither needs to cross for any other reason.

use std::sync::Arc;

use hub_core::{
    content::ContentFileName,
    ids::{RoomChannelId, RoomId, RoomOperationId},
    wire::ContentType,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::FilesystemBlobStore;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedOutgoingAttachment, ScopedProjectionError, ScopedRoomError,
    search::{
        ScopedMessageSearchCursor, ScopedMessageSearchError, normalize_search_text,
        scan_search_candidates,
    },
};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`. Trimmed to exactly what this file's tests use: unlike
/// `super::tests::TestAccount`, no `restart`.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        app.create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            _dir: dir,
            app,
            unlocked,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }
}

/// Creates a Space and one channel as `owner` alone, with its writer lane
/// already open -- the minimal setup most of this file's tests need. No
/// second account is involved -- `owner` already holds its own self-sealed
/// epoch key grant from `create_channel`, so it can send to itself with no
/// cross-account epoch delivery required. Consumes `base_ms .. base_ms +
/// 20`.
fn setup_owned_channel(owner: &TestAccount, base_ms: u64) -> (RoomId, RoomChannelId) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .unwrap();
    let room_id = space.room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 20)
        .unwrap();
    (room_id, channel_id)
}

#[test]
fn search_matches_case_and_accent_insensitively_and_orders_newest_first() {
    let owner = TestAccount::create("s22-owner-1");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    let istanbul_first = use_cases
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "Merhaba İstanbul",
            2_000,
        )
        .unwrap();
    use_cases
        .send_text(owner.device(), room_id, channel_id, "Café guide", 2_010)
        .unwrap();
    use_cases
        .send_text(owner.device(), room_id, channel_id, "no match here", 2_020)
        .unwrap();
    let istanbul_second = use_cases
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "Second ISTANBUL mention",
            2_030,
        )
        .unwrap();

    let page = use_cases
        .search_messages(owner.device(), room_id, channel_id, "istanbul", None, 10)
        .unwrap();
    assert_eq!(
        page.results
            .iter()
            .map(|view| view.create_operation_id)
            .collect::<Vec<_>>(),
        vec![istanbul_second.operation_id, istanbul_first.operation_id],
        "expected newest-first istanbul matches only: {page:?}"
    );
    assert!(page.next_cursor.is_none());

    let cafe_page = use_cases
        .search_messages(owner.device(), room_id, channel_id, "CAFE", None, 10)
        .unwrap();
    assert_eq!(cafe_page.results.len(), 1, "{cafe_page:?}");
    let ScopedMessageContent::Available { text, .. } = &cafe_page.results[0].content else {
        panic!(
            "expected available content, got {:?}",
            cafe_page.results[0].content
        );
    };
    assert_eq!(text.as_deref(), Some("Café guide"));
}

#[test]
fn edited_message_matches_current_text_only_and_deleted_never_matches() {
    let owner = TestAccount::create("s22-owner-2");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    let edited = use_cases
        .send_text(owner.device(), room_id, channel_id, "alpha version", 2_000)
        .unwrap();
    let to_delete = use_cases
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "beta will vanish",
            2_010,
        )
        .unwrap();

    let before = use_cases
        .search_messages(owner.device(), room_id, channel_id, "alpha", None, 10)
        .unwrap();
    assert_eq!(before.results.len(), 1, "{before:?}");
    assert_eq!(before.results[0].create_operation_id, edited.operation_id);

    use_cases
        .edit_text(
            owner.device(),
            room_id,
            channel_id,
            edited.operation_id,
            "gamma version",
            &[],
            2_100,
        )
        .unwrap();

    let stale = use_cases
        .search_messages(owner.device(), room_id, channel_id, "alpha", None, 10)
        .unwrap();
    assert!(stale.results.is_empty(), "{stale:?}");

    let fresh = use_cases
        .search_messages(owner.device(), room_id, channel_id, "gamma", None, 10)
        .unwrap();
    assert_eq!(fresh.results.len(), 1, "{fresh:?}");
    assert_eq!(fresh.results[0].create_operation_id, edited.operation_id);

    use_cases
        .delete_message(
            owner.device(),
            room_id,
            channel_id,
            to_delete.operation_id,
            2_200,
        )
        .unwrap();
    let deleted_search = use_cases
        .search_messages(owner.device(), room_id, channel_id, "beta", None, 10)
        .unwrap();
    assert!(deleted_search.results.is_empty(), "{deleted_search:?}");
}

#[test]
fn paging_has_no_duplicates_or_gaps_and_cursor_is_scoped_to_room_channel_and_query() {
    let owner = TestAccount::create("s22-owner-3");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    let mut operation_ids = Vec::new();
    for (index, now_ms) in [2_000_u64, 2_010, 2_020, 2_030, 2_040]
        .into_iter()
        .enumerate()
    {
        let sent = use_cases
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("needle {index}"),
                now_ms,
            )
            .unwrap();
        operation_ids.push(sent.operation_id);
    }
    // Newest of all, and never matches -- must never appear in `seen`.
    use_cases
        .send_text(owner.device(), room_id, channel_id, "unrelated", 2_050)
        .unwrap();

    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = use_cases
            .search_messages(owner.device(), room_id, channel_id, "needle", cursor, 2)
            .unwrap();
        assert!(page.results.len() <= 2, "{page:?}");
        seen.extend(page.results.iter().map(|view| view.create_operation_id));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let mut expected_newest_first = operation_ids.clone();
    expected_newest_first.reverse();
    assert_eq!(seen, expected_newest_first);

    let page = use_cases
        .search_messages(owner.device(), room_id, channel_id, "needle", None, 2)
        .unwrap();
    let reusable_cursor = page.next_cursor.expect("more than one page of results");

    let wrong_query = use_cases.search_messages(
        owner.device(),
        room_id,
        channel_id,
        "unrelated",
        Some(reusable_cursor),
        2,
    );
    assert!(matches!(
        wrong_query,
        Err(ScopedMessageSearchError::CursorQueryMismatch)
    ));

    let other_channel_id = use_cases
        .create_channel(owner.device(), room_id, "other", 3_000)
        .unwrap();
    let wrong_channel = use_cases.search_messages(
        owner.device(),
        room_id,
        other_channel_id,
        "needle",
        Some(reusable_cursor),
        2,
    );
    assert!(matches!(
        wrong_channel,
        Err(ScopedMessageSearchError::CursorScopeMismatch)
    ));
}

#[test]
fn inspection_bound_stops_early_and_resuming_finds_the_rest() {
    let owner = TestAccount::create("s22-owner-4");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    let mut operation_ids = Vec::new();
    let timestamps = [2_000_u64, 2_010, 2_020, 2_030];
    for (index, now_ms) in timestamps.into_iter().enumerate() {
        let sent = use_cases
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("needle {index}"),
                now_ms,
            )
            .unwrap();
        operation_ids.push(sent.operation_id);
    }

    // ADR 0055 plan slice S46e: candidates are now `(created_at_ms, operation_id)`
    // positions straight from the fixture, matching what
    // `ScopedRoomUseCases::timeline_scan` itself would return for this
    // channel (design section 7), rather than a content fold.
    let ascending: Vec<(u64, RoomOperationId)> = timestamps
        .into_iter()
        .zip(operation_ids.iter().copied())
        .collect();
    assert_eq!(ascending.len(), 4);

    // Only two candidates inspected per call: the newest two are opened and
    // matched, the older two are left for a resumed call.
    let (first_batch, next) = scan_search_candidates(
        &ascending,
        ascending.len(),
        2,
        1_000_000,
        50,
        "needle",
        |operation_id| {
            let message = use_cases
                .resolve_message(room_id, channel_id, operation_id)
                .unwrap()
                .expect("the content index shows a create this test just sent");
            use_cases
                .open_scoped_message_view(owner.device(), room_id, channel_id, &message, None)
                .map(Some)
        },
    )
    .unwrap();
    assert_eq!(first_batch.len(), 2, "{first_batch:?}");
    let next = next.expect("older candidates remain");

    let cutoff = ascending.partition_point(|position| *position < next);
    let (second_batch, next_after) = scan_search_candidates(
        &ascending,
        cutoff,
        2,
        1_000_000,
        50,
        "needle",
        |operation_id| {
            let message = use_cases
                .resolve_message(room_id, channel_id, operation_id)
                .unwrap()
                .expect("the content index shows a create this test just sent");
            use_cases
                .open_scoped_message_view(owner.device(), room_id, channel_id, &message, None)
                .map(Some)
        },
    )
    .unwrap();
    assert_eq!(second_batch.len(), 2, "{second_batch:?}");
    assert!(next_after.is_none());

    let all_ids: Vec<_> = first_batch
        .iter()
        .chain(second_batch.iter())
        .map(|view| view.create_operation_id)
        .collect();
    let mut expected = operation_ids.clone();
    expected.reverse();
    assert_eq!(all_ids, expected);
}

/// Review round 1: a candidate whose position no longer resolves between
/// `timeline_scan`'s read and `open`'s own -- a benign race with a
/// concurrent admission, exactly what [`super::search::search_messages`]'s
/// real `open` closure now returns `Ok(None)` for -- is skipped, still
/// counts toward `max_inspected`, and never fails the call.
#[test]
fn a_candidate_that_stops_resolving_between_scan_and_open_is_skipped_not_failed() {
    let owner = TestAccount::create("s22-owner-6");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    let mut operation_ids = Vec::new();
    let timestamps = [2_000_u64, 2_010, 2_020];
    for (index, now_ms) in timestamps.into_iter().enumerate() {
        let sent = use_cases
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("needle {index}"),
                now_ms,
            )
            .unwrap();
        operation_ids.push(sent.operation_id);
    }
    let ascending: Vec<(u64, RoomOperationId)> = timestamps
        .into_iter()
        .zip(operation_ids.iter().copied())
        .collect();
    // The middle candidate is the one that "vanishes" -- neither the oldest
    // nor the newest, so a bug that mishandled the boundary would not hide
    // it.
    let vanished = operation_ids[1];

    let (results, next) = scan_search_candidates(
        &ascending,
        ascending.len(),
        50,
        1_000_000,
        50,
        "needle",
        |operation_id| {
            if operation_id == vanished {
                return Ok(None);
            }
            let message = use_cases
                .resolve_message(room_id, channel_id, operation_id)
                .unwrap()
                .expect("the content index shows a create this test just sent");
            use_cases
                .open_scoped_message_view(owner.device(), room_id, channel_id, &message, None)
                .map(Some)
        },
    )
    .expect("a vanished candidate never fails the whole scan");
    assert!(next.is_none(), "every candidate was inspected");
    assert_eq!(
        results
            .iter()
            .map(|view| view.create_operation_id)
            .collect::<Vec<_>>(),
        vec![operation_ids[2], operation_ids[0]],
        "newest first, the vanished middle one simply missing: {results:?}"
    );
}

#[tokio::test]
async fn attachment_file_name_match_without_text_hit() {
    let owner = TestAccount::create("s22-owner-5");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    let blob_dir = tempfile::tempdir().unwrap();
    let blobs = FilesystemBlobStore::load(blob_dir.path().join("blobs"))
        .await
        .unwrap();
    let staging_dir = tempfile::tempdir().unwrap();
    let source_dir = tempfile::tempdir().unwrap();

    let attachment_path = source_dir.path().join("quarterly-report.pdf");
    std::fs::write(&attachment_path, b"pdf bytes").unwrap();
    let attachment = ScopedOutgoingAttachment {
        source_path: attachment_path,
        file_name: ContentFileName::new("quarterly-report.pdf".to_owned()).unwrap(),
        media_type: ContentType::new("application/pdf".to_owned()).unwrap(),
    };

    let sent = use_cases
        .send_with_attachments(
            owner.device(),
            &blobs,
            room_id,
            channel_id,
            "see the numbers",
            vec![attachment],
            staging_dir.path(),
            2_000,
        )
        .await
        .unwrap();

    let page = use_cases
        .search_messages(owner.device(), room_id, channel_id, "quarterly", None, 10)
        .unwrap();
    assert_eq!(page.results.len(), 1, "{page:?}");
    assert_eq!(page.results[0].create_operation_id, sent.operation_id);

    // A term absent from both the text and the file name never matches.
    let miss = use_cases
        .search_messages(owner.device(), room_id, channel_id, "invoice", None, 10)
        .unwrap();
    assert!(miss.results.is_empty(), "{miss:?}");
}

#[test]
fn no_channel_access_is_typed_error() {
    let owner = TestAccount::create("s22-owner-7");
    let outsider = TestAccount::create("s22-outsider-7");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);

    let error = outsider
        .app
        .scoped_rooms()
        .search_messages(outsider.device(), room_id, channel_id, "anything", None, 10)
        .unwrap_err();
    assert!(
        matches!(
            error,
            ScopedMessageSearchError::Projection(ScopedProjectionError::Room(
                ScopedRoomError::NoChannelAccess { .. }
            ))
        ),
        "{error:?}"
    );
}

#[test]
fn invalid_queries_are_rejected() {
    let owner = TestAccount::create("s22-owner-8");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();
    let too_long = "x".repeat(257);

    for query in ["", "   ", too_long.as_str(), "line\nbreak", "bell\u{0007}"] {
        let error = use_cases
            .search_messages(owner.device(), room_id, channel_id, query, None, 10)
            .unwrap_err();
        assert!(
            matches!(error, ScopedMessageSearchError::InvalidQuery),
            "query {query:?} should be rejected, got {error:?}"
        );
    }
}

#[test]
fn normalize_search_text_folds_case_accents_and_whitespace() {
    assert_eq!(normalize_search_text("İstanbul"), "istanbul");
    assert_eq!(normalize_search_text("Café"), "cafe");
    assert_eq!(normalize_search_text("HELLO   world"), "hello world");
    assert_eq!(
        normalize_search_text("  leading and trailing  "),
        "leading and trailing"
    );
}

/// ADR 0055 plan slice S7b1b: [`ScopedMessageSearchCursor::encode`]/`decode`
/// round-trip a cursor [`ScopedRoomUseCases::search_messages`] actually
/// issued, and `decode` rejects any other length.
#[test]
fn search_cursor_round_trips_through_bytes_and_rejects_wrong_lengths() {
    let owner = TestAccount::create("s7b1b-cursor-1");
    let (room_id, channel_id) = setup_owned_channel(&owner, 1_000);
    let use_cases = owner.app.scoped_rooms();

    for (index, now_ms) in [2_000_u64, 2_010, 2_020].into_iter().enumerate() {
        use_cases
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                &format!("needle {index}"),
                now_ms,
            )
            .unwrap();
    }

    let page = use_cases
        .search_messages(owner.device(), room_id, channel_id, "needle", None, 2)
        .unwrap();
    let cursor = page.next_cursor.expect("more than one page of results");

    let encoded = cursor.encode();
    assert_eq!(encoded.len(), ScopedMessageSearchCursor::ENCODED_BYTES);
    assert_eq!(ScopedMessageSearchCursor::decode(&encoded), Some(cursor));

    assert_eq!(
        ScopedMessageSearchCursor::decode(&encoded[..encoded.len() - 1]),
        None
    );
    let mut too_long = encoded.to_vec();
    too_long.push(0);
    assert_eq!(ScopedMessageSearchCursor::decode(&too_long), None);
}
