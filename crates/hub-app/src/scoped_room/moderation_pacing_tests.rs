//! In-process tests of moderation pacing and purges on
//! [`super::ScopedRoomUseCases`]: a member's purge, a channel's prune, the
//! per-author rate limit, slow mode and the new-member wait, what every
//! reader shows of the content they cover, and the background deletion of
//! what a device held.
//!
//! Data moves between accounts with
//! [`super::ScopedRoomUseCases::import_operations`], as in `denial_tests.rs`,
//! whose fixture this trims, per the convention of copying rather than
//! sharing helpers across sibling test modules. Every test authors against
//! small constants; nothing reads the system clock.

use std::sync::Arc;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
    room_scoped_operation::{
        RoomScopedOperationUnsigned, SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    room_scoped_writer::{decode_room_scoped_writer_anchored, decode_room_scoped_writer_opened},
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::{NEWCOMER_PROBATION_MS, ScopedRejectReason};
use hub_store::{LocalIdentity, RoomScopedIndexTable};

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport, ScopedMessageContent, ScopedMessagePageRequest,
    ScopedNewcomerRestriction, ScopedPurgeWindow, ScopedRoleLook, ScopedRoomError, ScopedSendPace,
    ScopedSendWait, authoring, governance, index,
    member_profiles::{newcomer_until, on_newcomer_probation},
    pacing, purge,
};

/// One locally created account plus its data directory, closed over its own
/// `HubApp`.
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

    fn send(&self, room_id: RoomId, channel_id: RoomChannelId, text: &str, at_ms: u64) {
        self.app
            .scoped_rooms()
            .send_text(self.device(), room_id, channel_id, text, at_ms)
            .expect("send a message");
    }

    /// Every text this account shows in `channel_id`, oldest first.
    fn texts(&self, room_id: RoomId, channel_id: RoomChannelId) -> Vec<String> {
        super::test_support::finish_deferred_index(&self.app, room_id);
        let mut page = self
            .app
            .scoped_rooms()
            .messages(
                self.device(),
                room_id,
                channel_id,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 50,
                },
            )
            .expect("read the channel's messages")
            .messages;
        page.reverse();
        page.into_iter()
            .filter_map(|view| match view.content {
                ScopedMessageContent::Available { text, .. } => text,
                _ => None,
            })
            .collect()
    }
}

/// The channel object of every message of `operations` that `from` holds.
fn objects_of(
    from: &TestAccount,
    operations: &[SignedRoomScopedOperation],
) -> Vec<hub_store::RoomScopedAdmissionObject> {
    operations
        .iter()
        .filter_map(|operation| {
            let digest = message_digest(operation)?;
            from.app
                .store()
                .room_scoped_object(digest)
                .expect("read channel object")
        })
        .collect()
}

fn message_digest(
    operation: &SignedRoomScopedOperation,
) -> Option<hub_core::ids::ChannelObjectCommitmentDigest> {
    if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
        return None;
    }
    let publication = decode_scoped_channel_publication(operation).ok()?;
    derive_channel_object_commitment_digest(&publication.commitment).ok()
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it `from` holds, and requires nothing to be rejected.
fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let objects = objects_of(from, &operations);
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    report
}

/// `subject`'s writer lane in `channel_id`, as `account` sees it.
fn lane_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    subject: AccountId,
) -> RoomScopeIdBody {
    let membership = governance::state(&account.app, room_id)
        .expect("read the Space's governance")
        .channel_lane_basis(channel_id, subject)
        .expect("the subject reads the channel");
    authoring::writer_scope(room_id, channel_id, subject, membership)
}

/// The message operations of `scope` `account` holds, oldest first.
fn messages_of(account: &TestAccount, scope: RoomScopeIdBody) -> Vec<SignedRoomScopedOperation> {
    let mut operations: Vec<SignedRoomScopedOperation> =
        authoring::fetch_scope_operations(account.app.store(), scope)
            .expect("read the scope")
            .into_iter()
            .filter(|operation| {
                operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE
            })
            .collect();
    operations.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    operations
}

/// How many of the objects of `operations` `account` still holds.
fn held_objects(account: &TestAccount, operations: &[SignedRoomScopedOperation]) -> usize {
    objects_of(account, operations).len()
}

/// Creates a Space and one channel as `owner`, then admits every account in
/// `members` as a member holding read-write access to it, and imports the
/// owner's Space and channel scopes and lane into each. Consumes
/// `base_ms ..= base_ms + 20 + 40 * members.len()`.
fn room_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", base_ms)
        .expect("create space")
        .room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app
                        .scoped_rooms()
                        .local_account_authority(room_id)
                        .expect("peer local authority"),
                );
            }
        }
    }
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");
    let mut step_ms = base_ms + 20;
    for member in members {
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(owner.device(), room_id, member.account_id(), step_ms)
            .expect("invite member");
        import_scope(owner, member, room_id, authoring::space_scope(room_id));
        let request = member
            .app
            .scoped_rooms()
            .request_join(member.device(), &ticket, step_ms + 10)
            .expect("build join request");
        let acceptance = member
            .app
            .scoped_rooms()
            .accept_join(member.device(), &ticket, request, step_ms + 20)
            .expect("member accepts the invite");
        owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        owner
            .app
            .scoped_rooms()
            .grant_channel_access(
                owner.device(),
                room_id,
                channel_id,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id: acceptance.unsigned.operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                step_ms + 30,
            )
            .expect("grant channel access");
        step_ms += 40;
    }
    let owner_lane = lane_of(owner, room_id, channel_id, owner.account_id());
    for member in members {
        sync_governance(owner, member, room_id, channel_id);
        import_scope(owner, member, room_id, owner_lane);
    }
    (room_id, channel_id)
}

/// Imports `from`'s Space and channel scopes into `to`.
fn sync_governance(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    super::test_support::finish_deferred_index(&to.app, room_id);
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
}

fn texts(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

/// P-MODERATION-SCALE section 2: a purge hides every message of its subject
/// written before it, on the purging device and on the subject's own once
/// it holds the purge; the objects this device held go, and importing the
/// messages again brings neither them nor their objects back. What the
/// subject writes once its lane is anchored past the purge stays.
#[test]
fn purged_content_never_returns_and_content_anchored_past_the_purge_stays() {
    let owner = TestAccount::create("ms3-purge-owner");
    let member = TestAccount::create("ms3-purge-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    for (text, at_ms) in [("a", 10_000), ("b", 20_000), ("c", 30_000)] {
        member.send(room_id, channel_id, text, at_ms);
    }
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["a", "b", "c"]));
    let sent = messages_of(&member, member_lane);
    assert_eq!(held_objects(&owner, &sent), 3);

    let preview = owner
        .app
        .scoped_rooms()
        .purge_preview(room_id, member.account_id(), ScopedPurgeWindow::All, 40_000)
        .expect("count the purge");
    assert_eq!(preview.messages, 3);
    owner
        .app
        .scoped_rooms()
        .purge_member_messages(
            owner.device(),
            room_id,
            member.account_id(),
            ScopedPurgeWindow::All,
            40_000,
        )
        .expect("owner purges the member");
    assert!(owner.texts(room_id, channel_id).is_empty());
    assert_eq!(
        held_objects(&owner, &sent),
        0,
        "the purge deletes held objects"
    );

    // Pushed again, with its objects, the content stays hidden and objectless.
    let objects = objects_of(&member, &sent);
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, sent.clone(), objects)
        .expect("import the purged messages again");
    assert!(owner.texts(room_id, channel_id).is_empty());
    assert_eq!(held_objects(&owner, &sent), 0);

    sync_governance(&owner, &member, room_id, channel_id);
    assert!(member.texts(room_id, channel_id).is_empty());
    member.send(room_id, channel_id, "d", 50_000);
    assert_eq!(member.texts(room_id, channel_id), texts(&["d"]));
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["d"]));
}

/// Plan slice S1: an app room carries messages like a text channel, so a
/// purge counts and deletes its content too (the preview and the background
/// deletion page both enumerate message channels, not text channels only).
#[test]
fn a_purge_counts_and_deletes_app_room_messages() {
    let owner = TestAccount::create("app-purge-owner");
    let member = TestAccount::create("app-purge-member");
    let (room_id, _text) = room_with_members(&owner, &[&member], 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel_of_type(
            owner.device(),
            room_id,
            "app",
            RoomChannelType::APP,
            None,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            3_000,
        )
        .expect("create the app room");
    // The channel was created after the member joined, so its creation's
    // epoch reached only the creator: a member grant then seals it to the
    // member, as it does for the text channel `room_with_members` makes.
    owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            owner.device(),
            room_id,
            channel_id,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: governance::state(&owner.app, room_id)
                    .expect("the owner's governance")
                    .membership(member.account_id())
                    .expect("the member's incarnation"),
            },
            RoomChannelAccessMode::READ_WRITE,
            3_100,
        )
        .expect("grant the member access and seal the epoch");
    sync_governance(&owner, &member, room_id, channel_id);
    // The grant's seal travels on the granter's writer lane.
    let owner_lane = lane_of(&owner, room_id, channel_id, owner.account_id());
    import_scope(&owner, &member, room_id, owner_lane);
    member.send(room_id, channel_id, "in the app room", 10_000);
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, member_lane);
    let sent = messages_of(&member, member_lane);
    assert_eq!(held_objects(&owner, &sent), 1);

    let preview = owner
        .app
        .scoped_rooms()
        .purge_preview(room_id, member.account_id(), ScopedPurgeWindow::All, 20_000)
        .expect("count the purge");
    assert_eq!(preview.messages, 1, "the preview counts app-room messages");
    owner
        .app
        .scoped_rooms()
        .purge_member_messages(
            owner.device(),
            room_id,
            member.account_id(),
            ScopedPurgeWindow::All,
            20_000,
        )
        .expect("owner purges the member");
    assert!(owner.texts(room_id, channel_id).is_empty());
    assert_eq!(
        held_objects(&owner, &sent),
        0,
        "the purge deletes app-room objects"
    );
}

/// #47: a purge another device signed wakes every channel where it lands,
/// so a channel open there drops the purged messages without navigation.
#[test]
fn a_received_purge_invalidates_every_channel() {
    let owner = TestAccount::create("g47-purge-owner");
    let member = TestAccount::create("g47-purge-member");
    let reader = TestAccount::create("g47-purge-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    member.send(room_id, channel_id, "a", 10_000);
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &reader, room_id, member_lane);
    assert_eq!(reader.texts(room_id, channel_id), texts(&["a"]));
    owner
        .app
        .scoped_rooms()
        .purge_member_messages(
            owner.device(),
            room_id,
            member.account_id(),
            ScopedPurgeWindow::All,
            20_000,
        )
        .expect("owner purges the member");

    let mut invalidations = reader.app.subscribe_state_invalidations();
    import_scope(&owner, &reader, room_id, authoring::space_scope(room_id));
    let mut woken = Vec::new();
    while let Ok(published) = invalidations.try_recv() {
        woken.extend(published.scopes.as_ref().iter().copied());
    }
    assert!(
        woken.contains(&StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id
        }),
        "the purge wakes the channel: {woken:?}"
    );
    assert!(reader.texts(room_id, channel_id).is_empty());
}

/// P-MODERATION-SCALE section 2: a purge needs `delete_others_messages`,
/// never reaches the owner, and rides a ban's batch; both land in the
/// moderation log.
#[test]
fn purge_follows_the_ban_role_order_and_rides_a_ban() {
    let owner = TestAccount::create("ms3-ban-owner");
    let member = TestAccount::create("ms3-ban-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "spam", 10_000);
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    assert!(matches!(
        member.app.scoped_rooms().purge_member_messages(
            member.device(),
            room_id,
            owner.account_id(),
            ScopedPurgeWindow::LastHour,
            11_000,
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::PurgePermissionDenied
        ))
    ));
    assert!(matches!(
        owner.app.scoped_rooms().purge_member_messages(
            owner.device(),
            room_id,
            owner.account_id(),
            ScopedPurgeWindow::LastHour,
            11_000,
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OwnerCannotBePurged
        ))
    ));

    owner
        .app
        .scoped_rooms()
        .ban_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(ScopedPurgeWindow::LastHour),
            12_000,
        )
        .expect("owner bans and purges the member");
    assert!(owner.texts(room_id, channel_id).is_empty());
    let log = owner
        .app
        .scoped_rooms()
        .moderation_log(room_id, None)
        .expect("read the moderation log");
    for action in ["member_banned", "member_purged"] {
        assert!(
            log.rows.iter().any(|row| row.action == action
                && row.target_account_id == Some(member.account_id())
                && row.status == "effective"),
            "{action} is logged: {:?}",
            log.rows
        );
    }
}

/// P-MODERATION-SCALE section 3: a prune's dry run counts what it would
/// delete here, and the prune hides every message signed before its cutoff
/// but the pinned ones it keeps; it lands in the moderation log.
#[test]
fn prune_hides_content_before_the_cutoff_and_keeps_pins() {
    let owner = TestAccount::create("ms3-prune-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    for (text, at_ms) in [("one", 10_000), ("two", 20_000), ("three", 30_000)] {
        owner.send(room_id, channel_id, text, at_ms);
    }
    let rooms = owner.app.scoped_rooms();
    let first = rooms
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel")
        .messages
        .into_iter()
        .find(|view| {
            matches!(&view.content, ScopedMessageContent::Available { text, .. }
                if text.as_deref() == Some("one"))
        })
        .expect("the first message shows");
    rooms
        .pin_message(
            owner.device(),
            room_id,
            channel_id,
            first.message_id,
            31_000,
        )
        .expect("pin the first message");

    let kept = rooms
        .prune_preview(room_id, None, 25_000, true)
        .expect("count the prune keeping pins");
    assert_eq!((kept.messages, kept.oldest_at_ms), (1, Some(20_000)));
    let all = rooms
        .prune_preview(room_id, None, 25_000, false)
        .expect("count the prune");
    assert_eq!((all.messages, all.oldest_at_ms), (2, Some(10_000)));

    let prunes = rooms
        .prune_content(owner.device(), room_id, None, 25_000, true, 40_000)
        .expect("prune the Space");
    assert_eq!(prunes.len(), 1, "one record per channel");
    assert_eq!(owner.texts(room_id, channel_id), texts(&["one", "three"]));
    let log = rooms
        .moderation_log(room_id, None)
        .expect("read the moderation log");
    assert!(
        log.rows
            .iter()
            .any(|row| row.action == "content_pruned" && row.channel_id == Some(channel_id))
    );
}

/// Hostile review of GV-1: an Admin's prune preview counts only what its prune deletes -- its
/// own and plain members' messages, never the owner's, which the prune spares; the owner's
/// own preview counts them all.
#[test]
fn an_admins_prune_preview_leaves_out_the_owners_messages() {
    let owner = TestAccount::create("gv1-preview-owner");
    let admin = TestAccount::create("gv1-preview-admin");
    let (room_id, channel_id) = room_with_members(&owner, &[&admin], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, admin.account_id(), 2_000)
        .expect("appoint the Admin");
    owner.send(room_id, channel_id, "owner one", 10_000);
    owner.send(room_id, channel_id, "owner two", 11_000);
    sync_governance(&owner, &admin, room_id, channel_id);
    import_scope(
        &owner,
        &admin,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    admin.send(room_id, channel_id, "admin one", 12_000);
    assert_eq!(
        admin.texts(room_id, channel_id),
        texts(&["owner one", "owner two", "admin one"])
    );
    let preview = admin
        .app
        .scoped_rooms()
        .prune_preview(room_id, None, 20_000, false)
        .expect("count the Admin's prune");
    assert_eq!(
        (preview.messages, preview.oldest_at_ms),
        (1, Some(12_000)),
        "the owner's messages are spared"
    );
    let admin_lane = lane_of(&admin, room_id, channel_id, admin.account_id());
    import_scope(&admin, &owner, room_id, admin_lane);
    let preview = owner
        .app
        .scoped_rooms()
        .prune_preview(room_id, None, 20_000, false)
        .expect("count the owner's prune");
    assert_eq!(preview.messages, 3, "the owner's prune spares nobody");
}

/// Bloat swarm s7: a paced send with files is refused before any file is encrypted or
/// imported. Each retry used to stage a new copy of every file that only collection reclaimed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paced_send_with_files_stages_nothing() {
    let owner = TestAccount::create("s7-paced-owner");
    let member = TestAccount::create("s7-paced-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    for index in 0..5 {
        member.send(room_id, channel_id, &format!("m{index}"), 10_000 + index);
    }
    let files = tempfile::tempdir().unwrap();
    let source = files.path().join("photo.bin");
    std::fs::write(&source, [7_u8; 4096]).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(files.path().join("blobs"))
        .await
        .unwrap();
    let refused = member
        .app
        .scoped_rooms()
        .send_with_attachments(
            member.device(),
            &blobs,
            room_id,
            channel_id,
            "m5",
            vec![super::ScopedOutgoingAttachment {
                source_path: source,
                file_name: hub_core::content::ContentFileName::new("photo.bin".to_owned()).unwrap(),
                media_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
                    .unwrap(),
            }],
            10_005,
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::SendPaced {
                pace: ScopedSendPace::TooFast,
                ..
            })
        ),
        "{refused:?}"
    );
    assert!(blobs.list_ciphertext_hashes().await.unwrap().is_empty());
    assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
    blobs.shutdown().await.unwrap();
}

/// P-MODERATION-SCALE section 4: an honest client refuses a member's sixth
/// message within five seconds and says when it may send again; a modified
/// client's flood reaches its own store and the next device's as headers
/// alone -- shown nowhere, no object kept, never pushed on gossip.
#[test]
fn rate_limit_refuses_the_sixth_message_and_a_flood_stops_at_the_first_honest_hop() {
    let owner = TestAccount::create("ms3-rate-owner");
    let member = TestAccount::create("ms3-rate-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    for index in 0..5 {
        member.send(room_id, channel_id, &format!("m{index}"), 10_000 + index);
    }
    let refused =
        member
            .app
            .scoped_rooms()
            .send_text(member.device(), room_id, channel_id, "m5", 10_005);
    assert!(matches!(
        refused,
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::TooFast,
            retry_at_ms: 15_000,
            ..
        })
    ));
    member
        .app
        .scoped_room_runtime
        .word_filters()
        .set_clock(10_006);
    let pacing = member
        .app
        .scoped_rooms()
        .send_pacing(room_id, channel_id)
        .expect("read the composer's pacing");
    assert_eq!(
        pacing.wait,
        Some(ScopedSendWait {
            pace: ScopedSendPace::TooFast,
            until_ms: 15_000,
        })
    );

    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, "flood 1", 10_006);
    member.send(room_id, channel_id, "flood 2", 10_007);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let shown = texts(&["m0", "m1", "m2", "m3", "m4"]);
    assert_eq!(member.texts(room_id, channel_id), shown);

    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), shown);
    let sent = messages_of(&member, member_lane);
    let flood: Vec<SignedRoomScopedOperation> = sent[sent.len() - 2..].to_vec();
    assert_eq!(held_objects(&owner, &flood), 0, "no object of a flood");
    assert_eq!(held_objects(&owner, &sent), 5);
    for operation in &flood {
        assert!(
            !index::gossip_forwards(&owner.app, room_id, operation.unsigned.operation_id)
                .expect("read the index")
        );
    }
    // Once the window passed, the member sends again.
    member.send(room_id, channel_id, "later", 15_010);
}

/// AS-7 row 17, OR-4 (`docs/design/protocol-guarantees.md`): a non-exempt
/// member's create signed earlier than its predecessor in its lane chain
/// (`LaneTimeBackwards`) has no effect, on its author's device and on every
/// reader it reaches; a later create on the same lane keeps its effect.
#[test]
fn a_create_signed_before_its_lane_predecessor_has_no_effect() {
    let owner = TestAccount::create("as7-or4-owner");
    let member = TestAccount::create("as7-or4-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "first", 20_000);
    // A modified client signs its next create before the previous one.
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, "backdated", 19_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    member.send(room_id, channel_id, "after", 21_000);

    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    let sent = messages_of(&member, member_lane);
    let backdated: Vec<SignedRoomScopedOperation> = sent
        .iter()
        .filter(|operation| operation.unsigned.id_body.created_at_ms == 19_000)
        .cloned()
        .collect();
    assert_eq!(backdated.len(), 1, "the backdated create was signed");
    let shown = texts(&["first", "after"]);
    assert_eq!(member.texts(room_id, channel_id), shown);
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), shown);
    assert_eq!(
        held_objects(&owner, &backdated),
        0,
        "no object of it is held"
    );
    assert_eq!(held_objects(&owner, &sent), 2);
    assert!(
        !index::gossip_forwards(&owner.app, room_id, backdated[0].unsigned.operation_id)
            .expect("read the index"),
        "it is not forwarded"
    );
}

/// Final audit 2026-12-10 (OR-4): one create signed by a clock far ahead no longer holds its
/// author's later creates in the channel until its date. The corrected device signs its own
/// time, not the far-ahead floor, and that step back past the allowed skew has effect on its
/// author's device and on every reader. A step back within the skew still has none.
#[test]
fn a_create_signed_far_ahead_does_not_hold_the_lane_until_its_date() {
    const YEAR_MS: u64 = 365 * 24 * 3_600_000;
    let owner = TestAccount::create("lane-ahead-owner");
    let member = TestAccount::create("lane-ahead-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "first", 20_000);
    // The member's clock is a year ahead for one message, then corrected.
    member.send(room_id, channel_id, "ahead", 20_000 + YEAR_MS);
    member.send(room_id, channel_id, "after", 21_000);
    // A modified client stepping back by less than the skew still has no effect.
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, "backdated", 20_500);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));

    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    let sent = messages_of(&member, member_lane);
    let times: Vec<u64> = sent
        .iter()
        .map(|operation| operation.unsigned.id_body.created_at_ms)
        .collect();
    // The conversation's own floor (`author_stamp`) may lift it by at most `FLOOR_AHEAD_MS`;
    // the lane no longer drags it to the year-ahead date.
    let after = 21_000 + hub_core::message_clock::FLOOR_AHEAD_MS;
    assert_eq!(
        times,
        [20_000, 20_000 + YEAR_MS, after, 20_500],
        "the corrected clock signs its own time, not the year-ahead floor"
    );
    let shown = texts(&["first", "after", "ahead"]);
    assert_eq!(member.texts(room_id, channel_id), shown);
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), shown);
}

/// A member's clock is an hour ahead for one message and is then put right. A reader
/// whose own clock is right must still take what the member wrote after it: only the message
/// dated ahead waits for its time. [`a_create_signed_far_ahead_does_not_hold_the_lane_until_its_date`]
/// sets no clock on its reader, so there nothing is ever dated ahead.
#[test]
fn a_reader_with_a_right_clock_takes_what_follows_a_far_ahead_message() {
    const HOUR_MS: u64 = 3_600_000;
    let owner = TestAccount::create("p2p3-1-owner");
    let member = TestAccount::create("p2p3-1-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    member.send(room_id, channel_id, "first", 20_000);
    member.send(room_id, channel_id, "ahead", 20_000 + HOUR_MS);
    member.send(room_id, channel_id, "after", 21_000);

    governance::set_admission_clock(&owner.app, 21_000);
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    let operations = authoring::fetch_scope_operations(member.app.store(), member_lane)
        .expect("read the member's lane");
    let objects = objects_of(&member, &operations);
    // Offered twice, as every later heads round offers it.
    for _ in 0..2 {
        owner
            .app
            .scoped_rooms()
            .import_operations(room_id, operations.clone(), objects.clone())
            .expect("import the member's lane");
    }
    assert_eq!(
        owner.texts(room_id, channel_id),
        texts(&["first", "after"]),
        "the message dated ahead must not hold back the ones after it"
    );
}

/// `account`'s chain of `scope`, oldest first, re-signed by its device as a
/// client skipping anchoring writes it: its `OPENED` naming no anchor, its
/// `ANCHORED` operations left out, and every other operation linked after
/// the one before it, naming no other parent.
fn without_anchors(
    account: &TestAccount,
    scope: RoomScopeIdBody,
) -> Vec<SignedRoomScopedOperation> {
    let mut chain = authoring::fetch_scope_operations(account.app.store(), scope)
        .expect("read the source scope's operations");
    chain.sort_by_key(|operation| operation.unsigned.id_body.author_seq);
    let mut skipped: Vec<SignedRoomScopedOperation> = Vec::new();
    for operation in chain {
        if decode_room_scoped_writer_anchored(&operation).is_ok() {
            continue;
        }
        let mut body = operation.unsigned.id_body.clone();
        if let Ok(mut opened) = decode_room_scoped_writer_opened(&operation) {
            opened.ext.anchor = None;
            body.operation_body =
                BoundedBytes::new(encode_canonical_body(&opened).expect("encode the OPENED"))
                    .expect("bound the OPENED");
        }
        body.author_seq = skipped.len() as u64 + 1;
        body.previous_operation_id = skipped
            .last()
            .map(|previous: &SignedRoomScopedOperation| previous.unsigned.operation_id);
        body.causal_parents = BoundedVec::new(Vec::new()).expect("no causal parent");
        let unsigned = RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id: derive_room_scoped_operation_id(&body).expect("derive the id"),
            id_body: body,
        };
        skipped.push(
            account
                .device()
                .sign_room_scoped_operation(unsigned)
                .expect("re-sign the operation"),
        );
    }
    skipped
}

/// P-SPACE-AUTHZ section 1 (amended 2026-10-25): a modified client that
/// skips anchoring gains nothing by it. A member's burst of six creates
/// within five seconds, then one signed before its predecessor: on the
/// owner, which holds the chain as the member wrote it, under the lane's
/// anchor, the sixth is over the rate limit and the backdated one goes back
/// in lane time, as anyone's would. On a reader holding the same chain
/// re-signed with no anchor, nothing of it has effect (`Unanchored`): no
/// create shows, no object is kept and nothing is pushed on gossip.
#[test]
fn an_author_skipping_anchors_gains_nothing() {
    let owner = TestAccount::create("unanchored-owner");
    let member = TestAccount::create("unanchored-member");
    let reader = TestAccount::create("unanchored-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    for index in 0..6 {
        member.send(room_id, channel_id, &format!("m{index}"), 10_000 + index);
    }
    // Before the burst's window, so only its lane time binds it.
    member.send(room_id, channel_id, "backdated", 4_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());

    import_scope(&member, &owner, room_id, member_lane);
    let paced = texts(&["m0", "m1", "m2", "m3", "m4"]);
    assert_eq!(owner.texts(room_id, channel_id), paced);
    let sent = messages_of(&member, member_lane);
    assert_eq!(held_objects(&owner, &sent), 5);

    let skipped = without_anchors(&member, member_lane);
    assert!(
        skipped
            .iter()
            .all(|operation| decode_room_scoped_writer_opened(operation)
                .map_or(true, |opened| opened.ext.anchor.is_none())),
        "the copy names no anchor"
    );
    let objects = objects_of(&member, &skipped);
    assert_eq!(objects.len(), 7, "every create's object travels with it");
    let report = reader
        .app
        .scoped_rooms()
        .import_operations(room_id, skipped.clone(), objects)
        .expect("import the chain");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    assert!(reader.texts(room_id, channel_id).is_empty());
    assert_eq!(
        held_objects(&reader, &skipped),
        0,
        "no object of it is held"
    );
    for operation in &skipped {
        assert_eq!(
            index::stored_standing(reader.app.store(), operation.unsigned.operation_id)
                .expect("read the index"),
            Some(index::ContentStanding::NoEffect(
                ScopedRejectReason::Unanchored
            )),
            "every operation of the chain is without effect"
        );
        assert!(
            !index::gossip_forwards(&reader.app, room_id, operation.unsigned.operation_id)
                .expect("read the index"),
            "it is not forwarded"
        );
    }
}

/// P-MODERATION-SCALE section 5: slow mode refuses a member's message within
/// the interval after its previous one and hides a modified client's on
/// every reader -- whose own create counts as the previous one; moderators
/// are exempt.
#[test]
fn slow_mode_paces_members_but_not_moderators() {
    let owner = TestAccount::create("ms3-slow-owner");
    let member = TestAccount::create("ms3-slow-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_channel_slow_mode(owner.device(), room_id, channel_id, 30, 2_000)
        .expect("set slow mode");
    sync_governance(&owner, &member, room_id, channel_id);
    let pacing = member
        .app
        .scoped_rooms()
        .send_pacing(room_id, channel_id)
        .expect("read the composer's pacing");
    assert_eq!((pacing.slow_mode_seconds, pacing.exempt), (30, false));
    let owner_pacing = owner
        .app
        .scoped_rooms()
        .send_pacing(room_id, channel_id)
        .expect("read the owner's pacing");
    assert!(owner_pacing.exempt);

    member.send(room_id, channel_id, "first", 10_000);
    assert!(matches!(
        member.app.scoped_rooms().send_text(
            member.device(),
            room_id,
            channel_id,
            "too soon",
            20_000
        ),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::SlowMode,
            retry_at_ms: 40_000,
            ..
        })
    ));
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, "too soon", 20_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    member.send(room_id, channel_id, "second", 50_000);
    owner.send(room_id, channel_id, "owner 1", 41_000);
    owner.send(room_id, channel_id, "owner 2", 42_000);

    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    assert_eq!(
        owner.texts(room_id, channel_id),
        texts(&["first", "owner 1", "owner 2", "second"])
    );
}

#[test]
fn the_author_is_refused_a_slow_mode_above_the_limit() {
    let owner = TestAccount::create("ms3-slow-limit-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    let limit = hub_core::limits::CHANNEL_SLOW_MODE_MAX_SECONDS;
    let error = owner
        .app
        .scoped_rooms()
        .set_channel_slow_mode(owner.device(), room_id, channel_id, limit + 1, 2_000)
        .expect_err("one second over the product limit is refused");
    assert!(matches!(
        error,
        ScopedRoomError::Limit(hub_core::bounded::LimitError::Items { actual, limit: bound })
            if actual == limit as usize + 1 && bound == limit as usize
    ));
}

#[test]
fn the_author_is_refused_a_new_member_wait_above_the_limit() {
    let owner = TestAccount::create("ms3-wait-limit-owner");
    let (room_id, _channel_id) = room_with_members(&owner, &[], 1_000);
    let limit = hub_core::limits::NEW_MEMBER_WAIT_MAX_MINUTES;
    let error = owner
        .app
        .scoped_rooms()
        .set_new_member_wait(owner.device(), room_id, limit + 1, 2_000)
        .expect_err("one minute over the product limit is refused");
    assert!(matches!(
        error,
        ScopedRoomError::Limit(hub_core::bounded::LimitError::Items { actual, limit: bound })
            if actual == limit as usize + 1 && bound == limit as usize
    ));
}

/// P-MODERATION-SCALE section 6: a member's message within the new-member
/// wait after it joined is refused by its client and hidden on every reader;
/// once the wait passed it posts.
#[test]
fn new_member_wait_holds_a_new_members_first_messages() {
    let owner = TestAccount::create("ms3-wait-owner");
    let member = TestAccount::create("ms3-wait-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_new_member_wait(owner.device(), room_id, 10, 1_100)
        .expect("set the new-member wait");
    sync_governance(&owner, &member, room_id, channel_id);
    let state = governance::state(&member.app, room_id).expect("read the Space's governance");
    let membership = state
        .channel_lane_basis(channel_id, member.account_id())
        .expect("the member reads the channel");
    let joined_at_ms = state.joined_at(membership).expect("the member joined");
    let free_at_ms = joined_at_ms + 600_000;
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .send_text(member.device(), room_id, channel_id, "hi", 2_000),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::NewMemberWait,
            retry_at_ms,
            ..
        }) if retry_at_ms == free_at_ms
    ));
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, "early", 3_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    member.send(room_id, channel_id, "welcome", free_at_ms);
    assert_eq!(member.texts(room_id, channel_id), texts(&["welcome"]));
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    assert_eq!(owner.texts(room_id, channel_id), texts(&["welcome"]));
}

#[test]
fn backdated_creates_keep_their_causal_wait_and_slow_mode() {
    let owner = TestAccount::create("causal-pacing-owner");
    let member = TestAccount::create("causal-pacing-member");
    let (room, channel) = room_with_members(&owner, &[&member], 1_000);
    member.send(room, channel, "historical", 5_000);
    owner
        .app
        .scoped_rooms()
        .set_new_member_wait(owner.device(), room, 10, 1_000_000)
        .unwrap();
    owner
        .app
        .scoped_rooms()
        .set_channel_slow_mode(owner.device(), room, channel, 30, 1_000_001)
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room, channel, "before wait", 10_000);
    member.send(room, channel, "after wait", 650_000);
    member.send(room, channel, "too soon", 650_001);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    import_scope(
        &member,
        &owner,
        room,
        lane_of(&member, room, channel, member.account_id()),
    );
    assert_eq!(
        owner.texts(room, channel),
        texts(&["historical", "after wait"])
    );
    assert_eq!(
        member.texts(room, channel),
        texts(&["historical", "after wait"])
    );
}

/// P-MODERATION-SCALE section 1: what a device held of pruned content is
/// deleted a page at a time behind a cursor kept in its index, each commit
/// taking the next page, until a fingerprint marks every job done.
#[test]
fn background_deletion_runs_in_pages_behind_a_durable_cursor() {
    let owner = TestAccount::create("ms3-pages-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    for index in 0..5 {
        owner.send(
            room_id,
            channel_id,
            &format!("old {index}"),
            10_000 + index * 1_000,
        );
    }
    let owner_lane = lane_of(&owner, room_id, channel_id, owner.account_id());
    let sent = messages_of(&owner, owner_lane);
    assert_eq!(held_objects(&owner, &sent), 5);
    purge::DELETION_PAGE_LIMIT.with(|limit| limit.set(Some(2)));
    owner
        .app
        .scoped_rooms()
        .prune_content(owner.device(), room_id, None, 20_000, false, 30_000)
        .expect("prune the channel");
    assert!(owner.texts(room_id, channel_id).is_empty());
    assert_eq!(
        held_objects(&owner, &sent),
        3,
        "the prune's commit takes one page"
    );
    let mut cursor_key = room_id.as_bytes().to_vec();
    cursor_key.push(0x77);
    let open_cursors = owner
        .app
        .store()
        .room_scoped_index_range(
            RoomScopedIndexTable::IndexMeta,
            &cursor_key,
            &[cursor_key.clone(), vec![u8::MAX; 64]].concat(),
            usize::MAX,
        )
        .expect("read the deletion cursors");
    assert_eq!(open_cursors.len(), 1, "one job, its cursor durable");
    purge::continue_moderation_deletion(&owner.app, room_id);
    assert_eq!(held_objects(&owner, &sent), 1);
    purge::continue_moderation_deletion(&owner.app, room_id);
    assert_eq!(held_objects(&owner, &sent), 0);
    purge::continue_moderation_deletion(&owner.app, room_id);
    purge::DELETION_PAGE_LIMIT.with(|limit| limit.set(None));
    let rows = owner
        .app
        .store()
        .room_scoped_index_range(
            RoomScopedIndexTable::IndexMeta,
            &cursor_key,
            &[cursor_key.clone(), vec![u8::MAX; 64]].concat(),
            usize::MAX,
        )
        .expect("read the deletion cursors");
    assert_eq!(rows.len(), 2, "the job's cursor and the done fingerprint");
    assert!(
        rows.iter()
            .any(|(key, value)| key.len() > cursor_key.len() && value.is_empty())
    );
}

/// Hostile audit GV-1: a prune hides its content at once, but no honest device
/// deletes it before the grace from its first sight; the owner's void within
/// the grace shows it again from what the device still holds, and nothing of
/// it is deleted afterwards.
#[test]
fn a_voided_prune_within_the_grace_restores_its_content_without_a_refetch() {
    let owner = TestAccount::create("gv1-grace-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    for index in 0..3 {
        owner.send(
            room_id,
            channel_id,
            &format!("old {index}"),
            10_000 + index * 1_000,
        );
    }
    let sent = messages_of(
        &owner,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    purge::DELETION_GRACE_LIMIT.with(|grace| grace.set(purge::DELETION_GRACE_MS));
    let rooms = owner.app.scoped_rooms();
    let prunes = rooms
        .prune_content(owner.device(), room_id, None, 20_000, false, 30_000)
        .expect("prune the channel");
    assert!(
        owner.texts(room_id, channel_id).is_empty(),
        "hidden at once"
    );
    purge::continue_moderation_deletion(&owner.app, room_id);
    super::maintenance::pass(&owner.app, owner.device());
    assert_eq!(
        held_objects(&owner, &sent),
        3,
        "nothing deleted within the grace"
    );
    rooms
        .void_loss(owner.device(), room_id, prunes[0], 31_000)
        .expect("the owner voids the prune");
    assert_eq!(
        owner.texts(room_id, channel_id),
        texts(&["old 0", "old 1", "old 2"]),
        "the void shows the content again"
    );
    purge::DELETION_GRACE_LIMIT.with(|grace| grace.set(0));
    purge::continue_moderation_deletion(&owner.app, room_id);
    assert_eq!(
        held_objects(&owner, &sent),
        3,
        "a voided prune deletes nothing"
    );
}

/// Hostile review of GV-1: once every deletion job is done, a pass reads no job's cursor (the
/// done fingerprint answers first), and the grace rows went with the last job. The grace
/// cleanup used to read every job's cursor before that check, on every admission.
#[test]
fn a_finished_deletion_reads_no_job_and_keeps_no_grace_row() {
    let owner = TestAccount::create("gv1-finished-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    for index in 0..3 {
        owner.send(
            room_id,
            channel_id,
            &format!("old {index}"),
            10_000 + index * 1_000,
        );
    }
    let sent = messages_of(
        &owner,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    purge::DELETION_GRACE_LIMIT.with(|grace| grace.set(purge::DELETION_GRACE_MS));
    owner
        .app
        .scoped_rooms()
        .prune_content(owner.device(), room_id, None, 20_000, false, 30_000)
        .expect("prune the channel");
    let mut grace_prefix = room_id.as_bytes().to_vec();
    grace_prefix.push(0x7c);
    let graces = || {
        owner
            .app
            .store()
            .room_scoped_index_range(
                RoomScopedIndexTable::IndexMeta,
                &grace_prefix,
                &[grace_prefix.clone(), vec![u8::MAX; 64]].concat(),
                usize::MAX,
            )
            .expect("read the grace rows")
            .len()
    };
    assert_eq!(graces(), 1, "the job waits out its grace");
    assert_eq!(held_objects(&owner, &sent), 3);
    purge::DELETION_GRACE_LIMIT.with(|grace| grace.set(0));
    purge::continue_moderation_deletion(&owner.app, room_id);
    assert_eq!(held_objects(&owner, &sent), 0);
    assert_eq!(graces(), 0, "the last job's grace row went with it");
    purge::JOB_CURSOR_READS.with(|reads| reads.set(0));
    purge::continue_moderation_deletion(&owner.app, room_id);
    assert_eq!(
        purge::JOB_CURSOR_READS.with(std::cell::Cell::get),
        0,
        "a finished deletion reads no job cursor"
    );
}

/// Decision D5, judged where a create rests: a moderator's burst stays shown
/// on every device after its Admin class is removed, since the removal takes
/// nothing from what the lane wrote before it.
#[test]
fn a_moderators_burst_stays_visible_after_the_demotion() {
    let owner = TestAccount::create("ms3-demote-owner");
    let member = TestAccount::create("ms3-demote-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, member.account_id(), 2_000)
        .expect("appoint the member an Admin");
    sync_governance(&owner, &member, room_id, channel_id);
    let burst: Vec<String> = (0..7).map(|index| format!("burst {index}")).collect();
    for (index, text) in burst.iter().enumerate() {
        member.send(room_id, channel_id, text, 10_000 + index as u64);
    }
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), burst);

    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room_id, member.account_id(), 20_000)
        .expect("remove the member's Admin class");
    sync_governance(&owner, &member, room_id, channel_id);
    assert_eq!(owner.texts(room_id, channel_id), burst);
    assert_eq!(member.texts(room_id, channel_id), burst);
}

/// Decision D5, judged where a create rests: a member's create the rate limit
/// left without effect stays hidden on every device after the member is made
/// an Admin, since its lane did not rest on the appointment.
#[test]
fn a_members_paced_creates_stay_covered_after_the_promotion() {
    let owner = TestAccount::create("ms3-promote-owner");
    let member = TestAccount::create("ms3-promote-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    for index in 0..7 {
        member.send(room_id, channel_id, &format!("m{index}"), 10_000 + index);
    }
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let shown = texts(&["m0", "m1", "m2", "m3", "m4"]);
    let member_lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, member_lane);
    assert_eq!(owner.texts(room_id, channel_id), shown);

    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room_id, member.account_id(), 20_000)
        .expect("appoint the member an Admin");
    sync_governance(&owner, &member, room_id, channel_id);
    assert_eq!(owner.texts(room_id, channel_id), shown);
    assert_eq!(member.texts(room_id, channel_id), shown);
    // Written after the appointment, its next burst rests on it.
    let after: Vec<String> = (0..7).map(|index| format!("after {index}")).collect();
    for (index, text) in after.iter().enumerate() {
        member.send(room_id, channel_id, text, 30_000 + index as u64);
    }
    let mut expected = shown;
    expected.extend(after);
    assert_eq!(member.texts(room_id, channel_id), expected);
}

/// Every text `account` shows in `channel_id`, oldest first, with whether
/// its author was a newcomer on probation when it sent it (6e E3).
fn texts_and_newcomers(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(String, bool)> {
    super::test_support::finish_deferred_index(&account.app, room_id);
    let mut page = account
        .app
        .scoped_rooms()
        .messages(
            account.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel's messages")
        .messages;
    page.reverse();
    page.into_iter()
        .filter_map(|view| match view.content {
            ScopedMessageContent::Available { text, .. } => text.map(|text| (text, view.newcomer)),
            _ => None,
        })
        .collect()
}

/// 6e E3: under a new-member wait, a newcomer's client refuses links and
/// more than three mentions for a day after its join, every reader marks
/// the newcomer's messages of that day wherever they arrive, and the owner,
/// exempt from the wait, is never a newcomer.
#[test]
fn newcomer_probation_holds_for_a_day_after_the_join() {
    let owner = TestAccount::create("6e-probation-owner");
    let member = TestAccount::create("6e-probation-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    owner
        .app
        .scoped_rooms()
        .set_new_member_wait(owner.device(), room_id, 10, 1_100)
        .expect("set the new-member wait");
    sync_governance(&owner, &member, room_id, channel_id);
    let state = governance::state(&member.app, room_id).expect("read the Space's governance");
    let membership = state
        .channel_lane_basis(channel_id, member.account_id())
        .expect("the member reads the channel");
    let joined_at_ms = state.joined_at(membership).expect("the member joined");
    let after_wait = joined_at_ms + 600_000;
    let next_day = joined_at_ms + NEWCOMER_PROBATION_MS;
    assert!(on_newcomer_probation(
        &state,
        member.account_id(),
        after_wait
    ));
    assert!(!on_newcomer_probation(
        &state,
        member.account_id(),
        next_day
    ));
    assert!(!on_newcomer_probation(
        &state,
        owner.account_id(),
        after_wait
    ));

    let refused = |text: &str| {
        member
            .app
            .scoped_rooms()
            .send_text(member.device(), room_id, channel_id, text, after_wait)
    };
    assert!(matches!(
        refused("see https://example.org"),
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Links,
            until_ms,
            ..
        }) if until_ms == next_day
    ));
    assert!(matches!(
        refused("@ada @bob @cem @dan"),
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Mentions,
            ..
        })
    ));
    member.send(room_id, channel_id, "hello @ada", after_wait);
    member.send(room_id, channel_id, "now www.example.org", next_day);
    owner.send(
        room_id,
        channel_id,
        "from https://example.org",
        after_wait + 1,
    );

    let newcomer = ("hello @ada".to_owned(), true);
    let settled = ("now www.example.org".to_owned(), false);
    assert_eq!(
        texts_and_newcomers(&member, room_id, channel_id),
        vec![newcomer.clone(), settled.clone()]
    );
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    assert_eq!(
        texts_and_newcomers(&owner, room_id, channel_id),
        vec![
            newcomer,
            ("from https://example.org".to_owned(), false),
            settled
        ]
    );
}

/// File safety, newcomer rule: a reader holds back a newcomer's files while
/// its author is still on probation, and lets them go the day after its join;
/// the owner's messages, and the newcomer's once settled, hold nothing back.
#[test]
fn readers_hold_a_newcomers_files_only_while_it_is_on_probation() {
    let owner = TestAccount::create("fs-newcomer-owner");
    let member = TestAccount::create("fs-newcomer-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_new_member_wait(owner.device(), room_id, 10, 1_100)
        .expect("set the new-member wait");
    sync_governance(&owner, &member, room_id, channel_id);
    let state = governance::state(&owner.app, room_id).expect("read the Space's governance");
    let membership = state.membership(member.account_id()).expect("a member");
    let joined_at_ms = state.joined_at(membership).expect("the member joined");
    let at = joined_at_ms + 600_000;
    let next_day = joined_at_ms + NEWCOMER_PROBATION_MS;
    member.send(room_id, channel_id, "from a newcomer", at);
    owner.send(room_id, channel_id, "from the owner", at + 1);
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    let views = rooms
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 50,
            },
        )
        .expect("read the channel's messages")
        .messages;
    let view = |author: AccountId| {
        views
            .iter()
            .find(|view| view.author_account_id == author)
            .expect("the author's message")
    };
    let newcomer = view(member.account_id());
    assert!(newcomer.newcomer);
    assert!(
        rooms
            .newcomer_holds_files_at(room_id, newcomer, at + 2)
            .unwrap()
    );
    assert!(
        !rooms
            .newcomer_holds_files_at(room_id, newcomer, next_day)
            .unwrap()
    );
    assert!(
        !rooms
            .newcomer_holds_files_at(room_id, view(owner.account_id()), at + 2)
            .unwrap()
    );
    assert!(crate::newcomer_risky_file(
        "tool.zip",
        "application/zip",
        None
    ));
    assert!(!crate::newcomer_risky_file(
        "photo.jpg",
        "image/jpeg",
        Some("jpeg")
    ));
}

/// #56: an explicitly assigned role that gives `attach_files` vouches for a
/// newcomer from its assignment on: messages anchored before it stay a
/// newcomer's, those after it do not, and a later removal neither strips
/// them nor lifts probation from what comes next. The Everyone mask gives
/// `attach_files` here too and vouches for nobody.
#[test]
fn an_attach_files_role_vouches_for_a_newcomer_from_its_assignment_on() {
    let owner = TestAccount::create("g56-role-owner");
    let member = TestAccount::create("g56-role-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_new_member_wait(owner.device(), room_id, 10, 1_100)
        .expect("set the new-member wait");
    sync_governance(&owner, &member, room_id, channel_id);
    let state = governance::state(&member.app, room_id).expect("read the Space's governance");
    assert!(
        hub_room::GovernanceView::default_mask(&*state)
            .contains(hub_core::room_permissions::RoomPermissions::ATTACH_FILES)
    );
    let membership = state.membership(member.account_id()).expect("a member");
    let joined_at_ms = state.joined_at(membership).expect("the member joined");
    let at = joined_at_ms + 600_000;
    let next_day = joined_at_ms + NEWCOMER_PROBATION_MS;
    assert_eq!(
        newcomer_until(&state, member.account_id(), at),
        Some(next_day)
    );
    member.send(room_id, channel_id, "before", at);
    let before_id = messages_of(
        &member,
        lane_of(&member, room_id, channel_id, member.account_id()),
    )[0]
    .unsigned
    .operation_id;

    let role = rooms
        .define_role(
            owner.device(),
            room_id,
            "Trusted",
            hub_core::room_permissions::RoomPermissions::ATTACH_FILES,
            ScopedRoleLook::default(),
            at + 10,
        )
        .expect("define the role");
    rooms
        .assign_role(owner.device(), room_id, role, member.account_id(), at + 20)
        .expect("assign the role");
    sync_governance(&owner, &member, room_id, channel_id);
    let state = governance::state(&member.app, room_id).expect("read the Space's governance");
    assert_eq!(newcomer_until(&state, member.account_id(), at + 30), None);
    // Promotion cannot change the first message's anchored newcomer status.
    assert!(matches!(
        member.app.scoped_rooms().edit_text(
            member.device(),
            room_id,
            channel_id,
            before_id,
            "https://example.org",
            &[],
            at + 29
        ),
        Err(ScopedRoomError::NewcomerProbation { .. })
    ));
    member.send(room_id, channel_id, "vouched https://example.org", at + 30);
    let vouched_id = messages_of(
        &member,
        lane_of(&member, room_id, channel_id, member.account_id()),
    )
    .last()
    .unwrap()
    .unsigned
    .operation_id;

    // The owner holds what the member wrote, so the removal's statement
    // keeps it.
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );

    rooms
        .unassign_role(owner.device(), room_id, role, member.account_id(), at + 40)
        .expect("unassign the role");
    sync_governance(&owner, &member, room_id, channel_id);
    let state = governance::state(&member.app, room_id).expect("read the Space's governance");
    assert_eq!(
        newcomer_until(&state, member.account_id(), at + 50),
        Some(next_day)
    );
    assert!(matches!(
        member.app.scoped_rooms().send_text(
            member.device(),
            room_id,
            channel_id,
            "again https://example.org",
            at + 50
        ),
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Links,
            ..
        })
    ));
    // Demotion cannot strip an already vouched create's reader status either.
    member
        .app
        .scoped_rooms()
        .edit_text(
            member.device(),
            room_id,
            channel_id,
            vouched_id,
            "vouched https://example.org",
            &[],
            at + 55,
        )
        .unwrap();
    member.send(room_id, channel_id, "after", at + 60);

    let expected = vec![
        ("before".to_owned(), true),
        ("vouched https://example.org".to_owned(), false),
        ("after".to_owned(), true),
    ];
    assert_eq!(texts_and_newcomers(&member, room_id, channel_id), expected);
    import_scope(
        &member,
        &owner,
        room_id,
        lane_of(&member, room_id, channel_id, member.account_id()),
    );
    assert_eq!(texts_and_newcomers(&owner, room_id, channel_id), expected);
}

#[tokio::test]
async fn p8_probation_attachments_and_rejoins_use_the_signed_incarnation() {
    use hub_core::{
        content::ContentFileName, room_permissions::RoomPermissions, wire::ContentType,
    };
    let owner = TestAccount::create("p8-probation-owner");
    let member = TestAccount::create("p8-probation-member");
    let (room, channel) = room_with_members(&owner, &[&member], 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_new_member_wait(owner.device(), room, 1, 1_100)
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    let files = tempfile::tempdir().unwrap();
    let blobs = hub_net::FilesystemBlobStore::load(files.path().join("blobs"))
        .await
        .unwrap();
    let path = files.path().join("file.txt");
    std::fs::write(&path, b"file").unwrap();
    let outgoing = super::ScopedOutgoingAttachment {
        source_path: path,
        file_name: ContentFileName::new("file.txt".into()).unwrap(),
        media_type: ContentType::new("text/plain".into()).unwrap(),
    };
    let sender = member.app.scoped_rooms();
    // Everyone's attach permission authorizes the file but never vouches for its author.
    let denied = sender
        .stage_attachments(
            member.device(),
            &blobs,
            room,
            channel,
            vec![outgoing.clone()],
            70_000,
            None,
        )
        .await;
    assert!(matches!(
        denied,
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Attachments,
            ..
        })
    ));
    assert!(
        member
            .app
            .store()
            .physical_blobs()
            .custody()
            .unwrap()
            .is_empty()
    );
    // A role with attach_files only in another channel is no global vouch.
    let other = rooms
        .create_channel(owner.device(), room, "files", 70_001)
        .unwrap();
    let local_role = rooms
        .define_role(
            owner.device(),
            room,
            "Files only",
            RoomPermissions::NONE,
            ScopedRoleLook::default(),
            70_002,
        )
        .unwrap();
    rooms
        .assign_role(
            owner.device(),
            room,
            local_role,
            member.account_id(),
            70_003,
        )
        .unwrap();
    rooms
        .set_channel_permission_override(
            owner.device(),
            room,
            other,
            hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
                role_id: local_role,
            },
            RoomPermissions::ATTACH_FILES,
            RoomPermissions::NONE,
            70_004,
        )
        .unwrap();
    sync_governance(&owner, &member, room, other);
    assert!(matches!(
        sender.send_text(
            member.device(),
            room,
            channel,
            "https://example.org",
            70_005
        ),
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Links,
            ..
        })
    ));
    // This fixture has no presence/runtime worker to finish permission fallout.
    let settle = || {
        for account in [&owner, &member] {
            let lock = account.app.scoped_rooms().room_owner(room).unwrap();
            let _guard = lock.lock().unwrap();
            let mut done = false;
            for _ in 0..64 {
                if !index::reconcile_permission_chunk(&account.app, room)
                    .unwrap()
                    .pending
                {
                    done = true;
                    break;
                }
            }
            assert!(done, "the small permission fixture must settle");
        }
    };
    settle();
    let role = rooms
        .define_role(
            owner.device(),
            room,
            "Trusted",
            RoomPermissions::ATTACH_FILES,
            ScopedRoleLook::default(),
            70_010,
        )
        .unwrap();
    rooms
        .assign_role(owner.device(), room, role, member.account_id(), 70_020)
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    settle();
    let mut staged = sender
        .stage_attachments(
            member.device(),
            &blobs,
            room,
            channel,
            vec![outgoing],
            70_030,
            None,
        )
        .await
        .unwrap();
    rooms
        .unassign_role(owner.device(), room, role, member.account_id(), 70_040)
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    assert!(matches!(
        sender.commit_staged_attachments(member.device(), &mut staged, "file", &[], None, 70_050),
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Attachments,
            ..
        })
    ));
    sender
        .finish_staged_attachments(&blobs, staged)
        .await
        .unwrap();
    // A past incarnation's role cannot vouch for a later rejoin.
    rooms
        .assign_role(owner.device(), room, role, member.account_id(), 70_060)
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    let old = governance::state(&member.app, room)
        .unwrap()
        .membership(member.account_id())
        .unwrap();
    rooms
        .kick_member(owner.device(), room, member.account_id(), 70_070)
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    let ticket = rooms
        .invite(owner.device(), room, member.account_id(), 70_080)
        .unwrap();
    import_scope(&owner, &member, room, authoring::space_scope(room));
    let request = sender
        .request_join(member.device(), &ticket, 70_090)
        .unwrap();
    let acceptance = sender
        .accept_join(member.device(), &ticket, request, 70_100)
        .unwrap();
    rooms
        .import_operations(room, vec![acceptance.clone()], Vec::new())
        .unwrap();
    assert_ne!(old, acceptance.unsigned.operation_id);
    rooms
        .grant_channel_access(
            owner.device(),
            room,
            channel,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: acceptance.unsigned.operation_id,
            },
            RoomChannelAccessMode::READ_WRITE,
            70_110,
        )
        .unwrap();
    sync_governance(&owner, &member, room, channel);
    import_scope(
        &owner,
        &member,
        room,
        lane_of(&owner, room, channel, owner.account_id()),
    );
    assert!(matches!(
        sender.send_text(
            member.device(),
            room,
            channel,
            "https://example.org",
            140_000
        ),
        Err(ScopedRoomError::NewcomerProbation {
            restriction: ScopedNewcomerRestriction::Links,
            ..
        })
    ));
    member.send(room, channel, "new incarnation", 140_010);
    assert_eq!(
        texts_and_newcomers(&member, room, channel),
        vec![("new incarnation".into(), true)]
    );
}

/// Duplicate pins must not consume the keep bound; overflow refuses before deletion.
#[test]
fn prune_deduplicates_pins_and_refuses_to_drop_any_over_the_bound() {
    let owner = TestAccount::create("prune-pin-bound");
    let moderator = TestAccount::create("prune-pin-moderator");
    let (room_id, channel_id) = room_with_members(&owner, &[&moderator], 1_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .appoint_admin(owner.device(), room_id, moderator.account_id(), 2_000)
        .unwrap();
    sync_governance(&owner, &moderator, room_id, channel_id);
    for n in 0..=hub_core::limits::ROOM_CONTENT_PRUNE_KEPT {
        rooms
            .send_text(
                owner.device(),
                room_id,
                channel_id,
                "keep",
                10_000 + n as u64 * 1_000,
            )
            .unwrap();
    }
    let first = rooms
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 100,
            },
        )
        .unwrap()
        .messages;
    // The moderators pin independently, before either sees the other's pin.
    import_scope(
        &owner,
        &moderator,
        room_id,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    moderator
        .app
        .scoped_rooms()
        .pin_message(
            moderator.device(),
            room_id,
            channel_id,
            first[1].message_id,
            100_000,
        )
        .unwrap();
    for (n, message) in first.iter().enumerate() {
        rooms
            .pin_message(
                owner.device(),
                room_id,
                channel_id,
                message.message_id,
                100_000 + n as u64,
            )
            .unwrap();
    }
    assert_eq!(first.len(), hub_core::limits::ROOM_CONTENT_PRUNE_KEPT + 1);
    assert!(matches!(
        rooms.prune_content(owner.device(), room_id, None, 90_000, true, 200_000),
        Err(ScopedRoomError::PrunePinsExceeded { actual: 65, .. })
    ));
    assert_eq!(
        rooms
            .prune_preview(room_id, None, 90_000, false)
            .unwrap()
            .messages,
        65
    );
    // Drop one unique pin, then receive the concurrent duplicate beyond the record bound.
    rooms
        .unpin_message(
            owner.device(),
            room_id,
            channel_id,
            first[0].message_id,
            201_000,
        )
        .unwrap();
    import_scope(
        &moderator,
        &owner,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .live_pins(channel_id)
            .count(),
        65
    );
    assert_eq!(
        rooms
            .prune_preview(room_id, None, 90_000, true)
            .unwrap()
            .messages,
        1
    );
    rooms
        .prune_content(owner.device(), room_id, None, 90_000, true, 210_000)
        .unwrap();
    let remaining = rooms
        .messages(
            owner.device(),
            room_id,
            channel_id,
            ScopedMessagePageRequest {
                before: None,
                limit: 100,
            },
        )
        .unwrap()
        .messages;
    assert_eq!(remaining.len(), 64);
    assert!(first[1..].iter().all(|pin| {
        remaining
            .iter()
            .any(|message| message.message_id == pin.message_id)
    }));
}

/// L4: a purge's deletion pages run at start and on the maintenance timer, so the content of a
/// room that sees no later traffic is deleted too.
#[test]
fn a_quiet_room_finishes_its_deletion_on_the_maintenance_pass() {
    let owner = TestAccount::create("l4-quiet-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    for index in 0..5 {
        owner.send(
            room_id,
            channel_id,
            &format!("old {index}"),
            10_000 + index * 1_000,
        );
    }
    let sent = messages_of(
        &owner,
        lane_of(&owner, room_id, channel_id, owner.account_id()),
    );
    purge::DELETION_PAGE_LIMIT.with(|limit| limit.set(Some(2)));
    owner
        .app
        .scoped_rooms()
        .prune_content(owner.device(), room_id, None, 20_000, false, 30_000)
        .expect("prune the channel");
    assert_eq!(
        held_objects(&owner, &sent),
        3,
        "the prune's commit takes one page"
    );
    assert!(
        owner
            .app
            .store()
            .room_scoped_deletion_rooms()
            .unwrap()
            .contains(&room_id),
        "the durable deletion set names the unfinished room"
    );
    super::maintenance::pass(&owner.app, owner.device());
    assert_eq!(held_objects(&owner, &sent), 1);
    super::maintenance::pass(&owner.app, owner.device());
    assert_eq!(held_objects(&owner, &sent), 0);
    assert!(
        !owner
            .app
            .store()
            .room_scoped_deletion_rooms()
            .unwrap()
            .contains(&room_id),
        "the finished room leaves the durable deletion set"
    );
    purge::DELETION_PAGE_LIMIT.with(|limit| limit.set(None));
}

/// Space red team (data loss #2): a prune cutoff past the signing time and the allowed skew is
/// refused before anything is signed, so no moderator erases a channel's future.
#[test]
fn a_prune_cutoff_in_the_future_is_refused_before_signing() {
    let owner = TestAccount::create("rt-prune-future-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    owner.send(room_id, channel_id, "kept", 10_000);
    let refused = owner.app.scoped_rooms().prune_content(
        owner.device(),
        room_id,
        None,
        u64::MAX,
        false,
        20_000,
    );
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::PruneCutoffAfterSigning
            ))
        ),
        "{refused:?}"
    );
    assert_eq!(owner.texts(room_id, channel_id), texts(&["kept"]));
}
