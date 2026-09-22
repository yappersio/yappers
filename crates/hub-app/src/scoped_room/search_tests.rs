//! In-process tests for ADR 0055 plan slice S22 (local per-channel message
//! search over the scoped projection): case/accent-insensitive matching,
//! edit/delete interaction, paging and cursor scoping, the per-call work
//! bounds, an attachment file-name match, and the key-material/access gates
//! -- exercised purely through [`super::ScopedRoomUseCases`]. No network
//! session anywhere in this file, matching `super::projection_tests`'s own
//! scope.
//!
//! `TestAccount`/`setup_owned_channel`/`setup_shared_channel`/
//! `move_writer_lane`/`deliver_channel_epoch_grant`/`channel_grant_id` are a
//! trimmed, independent copy of `projection_tests`'s own same-named
//! helpers -- that file's own doc comment already explains why sibling test
//! modules in this crate each keep their own copy rather than sharing one
//! across a module boundary neither needs to cross for any other reason.

use std::sync::Arc;

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    content::ContentFileName,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    wire::ContentType,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::FilesystemBlobStore;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedOutgoingAttachment, ScopedProjectionError, ScopedRoomError,
    authoring,
    projection::message_cursor_key,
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
    identity: LocalIdentity,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        let outcome = app
            .create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let identity = outcome.account().identity();
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            _dir: dir,
            app,
            identity,
            unlocked,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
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

/// Creates a Space and one channel as `owner`, invites and admits `member`
/// as a channel-access-granted member, and opens both devices' writer
/// lanes -- needed by the key-material test below, where `owner` and
/// `member` must be two independent stores. Consumes `base_ms .. base_ms +
/// 65`.
fn setup_shared_channel(
    owner: &TestAccount,
    member: &TestAccount,
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let member_account = member.account_id();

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

    member.app.scoped_rooms().register_account_authority(
        owner
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );
    owner.app.scoped_rooms().register_account_authority(
        member
            .app
            .scoped_rooms()
            .local_account_authority(room_id)
            .unwrap(),
    );

    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member_account, base_ms + 20)
        .unwrap();
    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
                .unwrap(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "space import rejected: {report:?}"
    );

    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, base_ms + 30)
        .unwrap();
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, base_ms + 40)
        .unwrap();

    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new(), Vec::new())
        .unwrap();
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            member_account,
            accept_op.unsigned.operation_id,
            true,
            base_ms + 50,
        )
        .unwrap();

    let report = member
        .app
        .scoped_rooms()
        .import_operations(
            room_id,
            authoring::fetch_scope_operations(
                owner.app.store(),
                authoring::channel_scope(room_id, channel_id),
            )
            .unwrap(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
    assert!(
        report.rejected.is_empty(),
        "channel import rejected: {report:?}"
    );

    owner
        .app
        .scoped_rooms()
        .ensure_writer_lane(owner.device(), room_id, channel_id, base_ms + 60)
        .unwrap();
    member
        .app
        .scoped_rooms()
        .ensure_writer_lane(member.device(), room_id, channel_id, base_ms + 65)
        .unwrap();

    (room_id, channel_id)
}

/// This account's current `CHANNEL_ACCESS_GRANTED` operation ID for
/// `subject_account_id`, read back out of `account`'s own folded state.
fn channel_grant_id(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject_account_id: AccountId,
) -> RoomOperationId {
    let state = authoring::fetch_state(
        account.app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold space and channel state");
    state
        .channel_access_grant(channel_id, subject_account_id)
        .expect("account holds a channel access grant")
}

/// Moves one author's complete writer lane (its `OPENED` control operation
/// plus every message so far) from `from_app` to `to_app`, along with every
/// message's channel object. No key material moves with the lane: `to_app`
/// reads [`ScopedMessageContent::KeyPending`] for everything moved here
/// until [`deliver_channel_epoch_grant`] separately delivers the channel's
/// own epoch key grant.
fn move_writer_lane(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    author_account_id: AccountId,
    grant_id: RoomOperationId,
) {
    let writer = authoring::writer_scope(room_id, channel_id, author_account_id, grant_id);
    let lane_ops =
        authoring::fetch_scope_operations(from_app.store(), writer).expect("read writer lane");
    let mut objects = Vec::new();
    for operation in &lane_ops {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive object id");
        if let Some(object) = from_app
            .store()
            .room_scoped_object(object_id)
            .expect("read object")
        {
            objects.push(object);
        }
    }
    let report = to_app
        .scoped_rooms()
        .import_operations(room_id, lane_ops, objects, Vec::new())
        .expect("import writer lane");
    assert!(report.rejected.is_empty(), "lane rejected: {report:?}");
}

/// Copies `room_id`/`channel_id`'s current channel epoch key grant
/// addressed to `target_device_id`, from `from_app`'s own store (where the
/// channel's issuer already sealed it) into `to_app`'s store. `to_app` must
/// already locally know the channel's own `CHANNEL_KEY_EPOCH` announcement
/// (part of its channel scope, imported by `setup_shared_channel`) before
/// this call succeeds.
fn deliver_channel_epoch_grant(
    from_app: &Arc<HubApp>,
    to_app: &Arc<HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target_device_id: DeviceId,
) {
    let state = authoring::fetch_state(
        from_app.store(),
        room_id,
        &[
            authoring::space_scope(room_id),
            authoring::channel_scope(room_id, channel_id),
        ],
    )
    .expect("fold space and channel state");
    let epoch = state
        .channel_key_epoch(channel_id)
        .expect("channel has an admitted epoch");
    let epoch_id =
        derive_channel_key_epoch_id(&epoch.epoch_id_body).expect("derive channel key epoch id");
    let grant = from_app
        .store()
        .room_scoped_channel_epoch_grant(epoch_id, target_device_id)
        .expect("read channel epoch key grant")
        .expect("target device has a channel epoch key grant");
    let report = to_app
        .scoped_rooms()
        .import_operations(room_id, Vec::new(), Vec::new(), vec![grant])
        .expect("import channel epoch key grant");
    assert!(
        report.rejected.is_empty(),
        "epoch key grant import rejected: {report:?}"
    );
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
    for (index, now_ms) in [2_000_u64, 2_010, 2_020, 2_030].into_iter().enumerate() {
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

    let space_scope = authoring::space_scope(room_id);
    let channel_scope = authoring::channel_scope(room_id, channel_id);
    let mut scopes = vec![space_scope, channel_scope];
    scopes
        .extend(authoring::channel_writer_scopes(owner.app.store(), room_id, channel_id).unwrap());
    let state = authoring::fetch_state(owner.app.store(), room_id, &scopes).unwrap();

    let mut ascending = use_cases
        .channel_message_operations(room_id, channel_id)
        .unwrap();
    ascending.sort_by_key(message_cursor_key);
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
        |operation| use_cases.open_scoped_message_view(owner.device(), room_id, &state, operation),
    )
    .unwrap();
    assert_eq!(first_batch.len(), 2, "{first_batch:?}");
    let next = next.expect("older candidates remain");

    let cutoff = ascending.partition_point(|operation| message_cursor_key(operation) < next);
    let (second_batch, next_after) = scan_search_candidates(
        &ascending,
        cutoff,
        2,
        1_000_000,
        50,
        "needle",
        |operation| use_cases.open_scoped_message_view(owner.device(), room_id, &state, operation),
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
fn message_without_epoch_key_yields_no_results_until_grant_delivered() {
    let owner = TestAccount::create("s22-owner-6");
    let member = TestAccount::create("s22-member-6");
    let (room_id, channel_id) = setup_shared_channel(&owner, &member, 1_000);
    let owner_account = owner.account_id();

    let sent = owner
        .app
        .scoped_rooms()
        .send_text(
            owner.device(),
            room_id,
            channel_id,
            "hidden treasure",
            5_000,
        )
        .unwrap();

    let owner_grant_id = channel_grant_id(&owner, room_id, channel_id, owner_account);
    move_writer_lane(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        owner_account,
        owner_grant_id,
    );

    let pending = member
        .app
        .scoped_rooms()
        .search_messages(member.device(), room_id, channel_id, "treasure", None, 10)
        .unwrap();
    assert!(pending.results.is_empty(), "{pending:?}");
    assert!(pending.next_cursor.is_none());

    deliver_channel_epoch_grant(
        &owner.app,
        &member.app,
        room_id,
        channel_id,
        member.device().device_id(),
    );

    let found = member
        .app
        .scoped_rooms()
        .search_messages(member.device(), room_id, channel_id, "treasure", None, 10)
        .unwrap();
    assert_eq!(found.results.len(), 1, "{found:?}");
    assert_eq!(found.results[0].create_operation_id, sent.operation_id);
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
