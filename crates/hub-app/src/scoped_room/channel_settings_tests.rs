//! In-process tests for ADR 0055 plan slice S41c: renaming a channel and
//! setting its topic, deleting a channel, renaming and deleting the Space,
//! and what a deletion hides, stops serving, stops sealing and refuses.
//! Accounts exchange operations with
//! [`super::ScopedRoomUseCases::import_operations`], so every admission step
//! is explicit; no session or runtime runs, so every test authors against
//! small constants. `TestAccount` and the fixtures are trimmed copies of
//! `history_tests.rs`' own, per its doc comment about copying rather than
//! sharing helpers across sibling test modules.

use std::sync::Arc;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType,
        RoomScopedControlShapeError,
    },
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::{GovernanceState, ScopedRejectReason};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, StateInvalidationScope, UnlockedLocalDevice};

use super::{
    ScopedChannelSummary, ScopedJoinRequestError, ScopedMessagePageRequest,
    ScopedMessageSearchError, ScopedProjectionError, ScopedRoomError, authoring, governance, index,
    sweep::{SweepTarget, SweptChannels},
    sync::visible_scopes_for_peer,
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
}

/// Imports `from`'s whole `scope` into `to`, with the channel object of
/// every message in it, and requires nothing to be rejected.
fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let mut objects = Vec::new();
    for operation in &operations {
        if operation.unsigned.id_body.operation_kind != RoomOperationKind::MESSAGE {
            continue;
        }
        let publication = decode_scoped_channel_publication(operation).expect("decode publication");
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .expect("derive channel object id");
        if let Some(object) = from
            .app
            .store()
            .room_scoped_object(object_id)
            .expect("read channel object")
        {
            objects.push(object);
        }
    }
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

/// Creates a Space as `owner` and admits `member` into it through an invite,
/// with no channel yet: the member holds each other's authority and the
/// owner's Space scope. Consumes `at_ms ..= at_ms + 30`.
fn space_with_member(owner: &TestAccount, member: &TestAccount, at_ms: u64) -> RoomId {
    let owner_rooms = owner.app.scoped_rooms();
    let room_id = owner_rooms
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    for (a, b) in [(owner, member), (member, owner)] {
        a.app.scoped_rooms().register_account_authority(
            b.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("peer local authority"),
        );
    }
    join(owner, member, room_id, at_ms + 10);
    room_id
}

/// `member` joins `room_id` through an invite by `owner`, whose open
/// channels' keys nobody seals to it. Consumes `at_ms ..= at_ms + 20`.
fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let owner_rooms = owner.app.scoped_rooms();
    let member_rooms = member.app.scoped_rooms();
    let ticket = owner_rooms
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite the member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member_rooms
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("the member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
}

/// `account`'s listed channel `channel_id`, if it lists it.
fn listed_channel(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Option<ScopedChannelSummary> {
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the channels")
        .into_iter()
        .find(|channel| channel.channel_id == channel_id)
}

/// `account`'s governance of `room_id`.
fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

/// Whether an admitted sealed key of `channel_id`'s current epoch reaches
/// `account_id`, as `holder` sees it.
fn holds_current_key(
    holder: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: AccountId,
) -> bool {
    let state = space_state(holder, room_id);
    let epoch_id: ChannelKeyEpochId = state
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id;
    index::counted_key_grants(holder.app.store(), &state, epoch_id, None)
        .expect("read the sealed keys")
        .iter()
        .any(|counted| counted.target_account_id == account_id)
}

#[test]
fn the_owner_renames_a_channel_and_sets_and_clears_its_topic() {
    let owner = TestAccount::create("s41c-topic-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(device, room_id, "general", 1_010)
        .expect("create channel");
    assert_eq!(
        listed_channel(&owner, room_id, channel_id)
            .expect("listed")
            .topic,
        None
    );

    rooms
        .update_channel(
            device,
            room_id,
            channel_id,
            Some("plans"),
            Some("Where we go\nand when"),
            None,
            1_020,
        )
        .expect("rename the channel and set its topic");
    let channel = listed_channel(&owner, room_id, channel_id).expect("listed");
    assert_eq!(channel.name.as_str(), "plans");
    assert_eq!(
        channel.topic.as_ref().map(|topic| topic.as_str()),
        Some("Where we go\nand when")
    );

    rooms
        .update_channel(device, room_id, channel_id, None, Some(""), None, 1_030)
        .expect("clear the topic");
    let channel = listed_channel(&owner, room_id, channel_id).expect("listed");
    assert_eq!(channel.name.as_str(), "plans");
    assert_eq!(channel.topic, None);

    assert!(matches!(
        rooms.update_channel(device, room_id, channel_id, None, None, None, 1_040),
        Err(ScopedRoomError::ControlShape(
            RoomScopedControlShapeError::EmptyChannelUpdate
        ))
    ));
    assert!(matches!(
        rooms.update_channel(
            device,
            room_id,
            channel_id,
            Some(" padded"),
            None,
            None,
            1_050,
        ),
        Err(ScopedRoomError::ControlShape(
            RoomScopedControlShapeError::InvalidDisplayName
        ))
    ));
    assert!(matches!(
        rooms.update_channel(device, room_id, channel_id, None, Some("a\tb"), None, 1_060),
        Err(ScopedRoomError::ControlShape(
            RoomScopedControlShapeError::InvalidChannelTopic
        ))
    ));

    rooms
        .rename_space(device, room_id, "Renamed", 1_070)
        .expect("rename the Space");
    let spaces = rooms.list_spaces().expect("list spaces");
    assert_eq!(spaces[0].name.as_str(), "Renamed");
    assert!(!spaces[0].archived);
}

/// Test round 1, T10: a channel lists the icon its creation names, a text
/// or a voice channel alike; an update sets or clears it and leaves the name,
/// and a rename leaves the icon. An icon that is no kebab-case ASCII id is
/// refused before anything is signed.
#[test]
fn a_channel_is_created_with_an_icon_that_updates_set_and_clear() {
    let owner = TestAccount::create("t10-icon-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let everyone = [(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
    )];
    let text = RoomChannelType::TEXT;
    let channel_id = rooms
        .create_channel_of_type(
            device,
            room_id,
            "general",
            text,
            Some("crossed-swords"),
            &everyone,
            1_010,
        )
        .expect("create the channel with an icon");
    let icon_of = |channel_id| {
        listed_channel(&owner, room_id, channel_id)
            .expect("listed")
            .icon
            .map(|icon| icon.as_str().to_owned())
    };
    assert_eq!(icon_of(channel_id).as_deref(), Some("crossed-swords"));

    rooms
        .update_channel(
            device,
            room_id,
            channel_id,
            Some("plans"),
            None,
            None,
            1_020,
        )
        .expect("rename the channel");
    assert_eq!(icon_of(channel_id).as_deref(), Some("crossed-swords"));
    rooms
        .update_channel(
            device,
            room_id,
            channel_id,
            None,
            None,
            Some(Some("crown")),
            1_030,
        )
        .expect("set the icon");
    let channel = listed_channel(&owner, room_id, channel_id).expect("listed");
    assert_eq!(channel.name.as_str(), "plans");
    assert_eq!(icon_of(channel_id).as_deref(), Some("crown"));
    rooms
        .update_channel(device, room_id, channel_id, None, None, Some(None), 1_040)
        .expect("clear the icon");
    assert_eq!(icon_of(channel_id), None);

    for icon in ["Crown", "-crown", "crown-", "cr--own", "cr_own", ""] {
        let updated = rooms.update_channel(
            device,
            room_id,
            channel_id,
            None,
            None,
            Some(Some(icon)),
            1_050,
        );
        assert!(
            matches!(
                updated,
                Err(ScopedRoomError::ControlShape(
                    RoomScopedControlShapeError::InvalidIconId
                ))
            ),
            "{icon:?}"
        );
    }
    let voice = RoomChannelType::VOICE;
    let refused = rooms.create_channel_of_type(
        device,
        room_id,
        "lounge",
        voice,
        Some("Lute"),
        &everyone,
        1_060,
    );
    assert!(matches!(
        refused,
        Err(ScopedRoomError::ControlShape(
            RoomScopedControlShapeError::InvalidIconId
        ))
    ));
    let lounge = rooms
        .create_channel_of_type(
            device,
            room_id,
            "lounge",
            voice,
            Some("lute"),
            &everyone,
            1_070,
        )
        .expect("create the voice channel with an icon");
    assert_eq!(icon_of(lounge).as_deref(), Some("lute"));
}

/// #214: a voice chat must name a live voice channel and a live text channel
/// of the Space; anything else is refused before anything is signed.
#[test]
fn setting_a_voice_chat_to_a_voice_or_missing_channel_is_refused_locally() {
    let owner = TestAccount::create("wire3-voice-chat-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let everyone = [(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
    )];
    let voice = rooms
        .create_channel_of_type(
            device,
            room_id,
            "lounge",
            RoomChannelType::VOICE,
            None,
            &everyone,
            1_010,
        )
        .expect("create the voice channel");
    let other_voice = rooms
        .create_channel_of_type(
            device,
            room_id,
            "studio",
            RoomChannelType::VOICE,
            None,
            &everyone,
            1_020,
        )
        .expect("create another voice channel");
    let text = rooms
        .create_channel_of_type(
            device,
            room_id,
            "chat",
            RoomChannelType::TEXT,
            None,
            &everyone,
            1_030,
        )
        .expect("create the text channel");

    rooms
        .set_channel_chat(device, room_id, voice, Some(text), 1_040)
        .expect("pair the voice channel");
    assert_eq!(
        listed_channel(&owner, room_id, voice)
            .expect("listed")
            .chat_channel_id,
        Some(text)
    );
    rooms
        .set_channel_chat(device, room_id, voice, None, 1_050)
        .expect("clear the pairing");
    assert_eq!(
        listed_channel(&owner, room_id, voice)
            .expect("listed")
            .chat_channel_id,
        None
    );
    for (channel, chat) in [
        (voice, Some(other_voice)),
        (voice, Some(RoomChannelId::from_bytes([0x55; 32]))),
        (text, Some(text)),
    ] {
        assert!(
            matches!(
                rooms.set_channel_chat(device, room_id, channel, chat, 1_060),
                Err(ScopedRoomError::InvalidChannelChatTarget)
            ),
            "{channel:?} {chat:?}"
        );
    }
}

/// #214: the channel list carries the effective chat on the voice channel
/// and nothing on a text channel or once the named text channel is archived.
#[test]
fn the_channel_summary_names_the_effective_chat() {
    let owner = TestAccount::create("wire3-voice-chat-summary");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let everyone = [(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
    )];
    let voice = rooms
        .create_channel_of_type(
            device,
            room_id,
            "lounge",
            RoomChannelType::VOICE,
            None,
            &everyone,
            1_010,
        )
        .expect("create the voice channel");
    let text = rooms
        .create_channel_of_type(
            device,
            room_id,
            "chat",
            RoomChannelType::TEXT,
            None,
            &everyone,
            1_020,
        )
        .expect("create the text channel");
    assert_eq!(
        listed_channel(&owner, room_id, text)
            .expect("listed")
            .chat_channel_id,
        None
    );
    rooms
        .set_channel_chat(device, room_id, voice, Some(text), 1_030)
        .expect("pair the voice channel");
    assert_eq!(
        listed_channel(&owner, room_id, voice)
            .expect("listed")
            .chat_channel_id,
        Some(text)
    );
    rooms
        .archive_channel(device, room_id, text, 1_040)
        .expect("archive the text channel");
    assert_eq!(
        listed_channel(&owner, room_id, voice)
            .expect("the voice channel stays listed")
            .chat_channel_id,
        None
    );
}

#[test]
fn a_member_without_the_permissions_neither_changes_nor_deletes_a_channel_or_the_space() {
    let owner = TestAccount::create("s41c-refused-owner");
    let member = TestAccount::create("s41c-refused-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create channel");
    import_scope(
        &owner,
        &member,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let rooms = member.app.scoped_rooms();
    let device = member.device();

    assert!(matches!(
        rooms.update_channel(device, room_id, channel_id, Some("mine"), None, None, 1_200),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ChannelUpdatePermissionDenied
        ))
    ));
    assert!(matches!(
        rooms.archive_channel(device, room_id, channel_id, 1_210),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::ChannelArchivePermissionDenied
        ))
    ));
    assert!(matches!(
        rooms.rename_space(device, room_id, "Mine", 1_220),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::SpaceUpdatePermissionDenied
        ))
    ));
    assert!(matches!(
        rooms.archive_space(device, room_id, 1_230),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::SpaceArchiveNotOwner
        ))
    ));
}

#[test]
fn a_deleted_channel_leaves_every_list_read_search_and_write() {
    let owner = TestAccount::create("s41c-deleted-channel-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let general = rooms
        .create_channel(device, room_id, "general", 1_010)
        .expect("create general");
    let other = rooms
        .create_channel(device, room_id, "other", 1_020)
        .expect("create other");
    rooms
        .ensure_writer_lane(device, room_id, general, 1_030)
        .expect("open the owner's lane");
    let sent = rooms
        .send_text(device, room_id, general, "hello", 1_040)
        .expect("send a message");

    rooms
        .archive_channel(device, room_id, general, 1_050)
        .expect("delete the channel");

    assert!(listed_channel(&owner, room_id, general).is_none());
    assert!(listed_channel(&owner, room_id, other).is_some());
    assert_eq!(
        rooms.list_spaces().expect("list spaces")[0].channel_count,
        1
    );
    let page = ScopedMessagePageRequest {
        before: None,
        limit: 10,
    };
    assert!(matches!(
        rooms.messages(device, room_id, general, page),
        Err(ScopedProjectionError::Room(ScopedRoomError::ChannelArchived { channel_id, .. }))
            if channel_id == general
    ));
    assert!(matches!(
        rooms.scoped_message_view(device, room_id, general, sent.operation_id),
        Err(ScopedProjectionError::Room(
            ScopedRoomError::ChannelArchived { .. }
        ))
    ));
    assert!(matches!(
        rooms.search_messages(device, room_id, general, "hello", None, 10),
        Err(ScopedMessageSearchError::Projection(
            ScopedProjectionError::Room(ScopedRoomError::ChannelArchived { .. })
        ))
    ));
    assert!(matches!(
        rooms.send_text(device, room_id, general, "again", 1_060),
        Err(ScopedRoomError::ChannelArchived { .. })
    ));
    assert!(matches!(
        rooms.update_channel(device, room_id, general, Some("back"), None, None, 1_070),
        Err(ScopedRoomError::ChannelArchived { .. })
    ));
    assert!(matches!(
        rooms.archive_channel(device, room_id, general, 1_080),
        Err(ScopedRoomError::ChannelArchived { .. })
    ));
    assert!(matches!(
        rooms.set_reaction(
            device,
            room_id,
            general,
            sent.message_id,
            "\u{1f44d}",
            true,
            1_090,
        ),
        Err(ScopedRoomError::ChannelArchived { .. })
    ));
}

#[test]
fn a_deleted_channel_serves_its_authority_scope_and_none_of_its_lanes() {
    let owner = TestAccount::create("s41c-served-owner");
    let member = TestAccount::create("s41c-served-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let channel_id = rooms
        .create_channel(device, room_id, "general", 1_100)
        .expect("create channel");
    rooms
        .ensure_writer_lane(device, room_id, channel_id, 1_110)
        .expect("open the owner's lane");
    rooms
        .send_text(device, room_id, channel_id, "hello", 1_120)
        .expect("send a message");
    let channel = authoring::channel_scope(room_id, channel_id);
    let lanes = authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the channel's lanes");
    assert!(!lanes.is_empty());
    let served = visible_scopes_for_peer(&owner.app, room_id, member.account_id())
        .expect("the member's visible scopes");
    assert!(served.contains(&channel));
    assert!(lanes.iter().all(|lane| served.contains(lane)));

    rooms
        .archive_channel(device, room_id, channel_id, 1_130)
        .expect("delete the channel");
    let served = visible_scopes_for_peer(&owner.app, room_id, member.account_id())
        .expect("the member's visible scopes");
    assert!(
        served.contains(&channel),
        "the deletion itself still spreads"
    );
    assert!(lanes.iter().all(|lane| !served.contains(lane)));
}

#[test]
fn a_deleted_space_shows_as_deleted_to_a_member_and_leaves_its_owners_list() {
    let owner = TestAccount::create("s41c-deleted-space-owner");
    let member = TestAccount::create("s41c-deleted-space-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let channel_id = owner_rooms
        .create_channel(device, room_id, "general", 1_100)
        .expect("create channel");
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &member, room_id, channel);

    owner_rooms
        .archive_space(device, room_id, 1_200)
        .expect("delete the Space");
    assert!(owner_rooms.list_spaces().expect("list spaces").is_empty());
    assert_eq!(
        visible_scopes_for_peer(&owner.app, room_id, member.account_id())
            .expect("the member's visible scopes"),
        vec![authoring::space_scope(room_id)]
    );
    let stranger = AccountId::from_bytes([9; 32]);
    assert!(matches!(
        owner_rooms.invite(device, room_id, stranger, 1_210),
        Err(ScopedRoomError::SpaceArchived { .. })
    ));
    assert!(matches!(
        owner_rooms.create_channel(device, room_id, "later", 1_220),
        Err(ScopedRoomError::SpaceArchived { .. })
    ));
    assert!(matches!(
        owner_rooms.rename_space(device, room_id, "Back", 1_230),
        Err(ScopedRoomError::SpaceArchived { .. })
    ));
    assert!(matches!(
        owner_rooms.archive_space(device, room_id, 1_240),
        Err(ScopedRoomError::SpaceArchived { .. })
    ));
    assert!(matches!(
        owner_rooms.record_join_request(
            room_id,
            stranger,
            None,
            None,
            &super::join_request::test_link(),
            1_250
        ),
        Err(ScopedJoinRequestError::PolicyDoesNotAcceptRequests { .. })
    ));

    let mut member_invalidations = member.app.subscribe_state_invalidations();
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let mut woken = Vec::new();
    while let Ok(published) = member_invalidations.try_recv() {
        woken.extend(published.scopes.as_ref().iter().copied());
    }
    assert!(woken.contains(&StateInvalidationScope::SpaceList));
    assert!(woken.contains(&StateInvalidationScope::SpaceChannel {
        room_id,
        channel_id,
    }));
    let member_rooms = member.app.scoped_rooms();
    let spaces = member_rooms.list_spaces().expect("list spaces");
    assert_eq!(spaces.len(), 1);
    assert!(spaces[0].archived);
    assert_eq!(spaces[0].channel_count, 0);
    assert!(
        member_rooms
            .channels(room_id)
            .expect("list channels")
            .is_empty()
    );

    let channel_operations = authoring::fetch_scope_operations(member.app.store(), channel)
        .expect("read the channel scope")
        .len();
    member_rooms
        .leave_space(member.device(), room_id, 1_300)
        .expect("remove the deleted Space by leaving it");
    assert_eq!(
        authoring::fetch_scope_operations(member.app.store(), channel)
            .expect("read the channel scope")
            .len(),
        channel_operations,
        "leaving a deleted Space records nothing in its channels"
    );
    assert!(member_rooms.list_spaces().expect("list spaces").is_empty());
}

#[test]
fn a_deleted_voice_channel_ends_every_voice_standing() {
    let owner = TestAccount::create("s41c-voice-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let lounge = rooms
        .create_voice_channel(
            device,
            room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            1_010,
        )
        .expect("create a voice channel");
    assert!(
        listed_channel(&owner, room_id, lounge)
            .expect("listed")
            .voice_standing
            .is_some()
    );

    rooms
        .archive_channel(device, room_id, lounge, 1_020)
        .expect("delete the voice channel");
    assert!(listed_channel(&owner, room_id, lounge).is_none());
    assert_eq!(
        space_state(&owner, room_id).voice_standing(owner.account_id(), lounge),
        None
    );
    assert!(matches!(
        rooms.voice_participants(room_id, lounge),
        Err(ScopedProjectionError::Room(
            ScopedRoomError::ChannelArchived { .. }
        ))
    ));
}

#[test]
fn neither_a_join_nor_a_sweep_seals_a_key_of_a_deleted_channel() {
    let owner = TestAccount::create("s41c-sealing-owner");
    let late = TestAccount::create("s41c-sealing-late");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    for (a, b) in [(&owner, &late), (&late, &owner)] {
        a.app.scoped_rooms().register_account_authority(
            b.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("peer local authority"),
        );
    }
    let kept = rooms
        .create_channel(device, room_id, "kept", 1_010)
        .expect("create kept");
    let deleted = rooms
        .create_channel(device, room_id, "deleted", 1_020)
        .expect("create deleted");
    // Both channels were created before `late` joined, and nothing sealed
    // their keys to it at its join.
    join(&owner, &late, room_id, 1_100);
    rooms
        .archive_channel(device, room_id, deleted, 1_200)
        .expect("delete a channel");

    rooms
        .seal_open_channels(device, room_id, late.account_id(), 1_210)
        .expect("seal the open channels to the late member");
    assert!(holds_current_key(&owner, room_id, kept, late.account_id()));
    assert!(!holds_current_key(
        &owner,
        room_id,
        deleted,
        late.account_id()
    ));

    let target = SweepTarget {
        channels: SweptChannels::Every,
        losses: None,
        accounts: Some(std::collections::BTreeSet::new()),
        seal_others: true,
    };
    rooms
        .sweep_channels(device, room_id, &target, 1_300)
        .expect("sweep the room's channels");
    assert!(!holds_current_key(
        &owner,
        room_id,
        deleted,
        late.account_id()
    ));
    assert!(
        space_state(&owner, room_id)
            .channel_readers(deleted)
            .contains(&late.account_id()),
        "the late member reads the deleted channel, yet is sealed nothing of it"
    );
}

#[test]
fn a_deleted_channel_opens_no_writer_lane() {
    let owner = TestAccount::create("s41c-no-lane-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = rooms
        .create_channel(device, room_id, "general", 1_010)
        .expect("create channel");
    // The channel's first keys opened the owner's lane (ADR 0055 plan slice
    // S46a); nothing opens another once the channel is deleted.
    let lanes = authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
        .expect("list the channel's lanes");
    rooms
        .archive_channel(device, room_id, channel_id, 1_020)
        .expect("delete the channel");

    assert!(matches!(
        rooms.ensure_writer_lane(device, room_id, channel_id, 1_030),
        Err(ScopedRoomError::ChannelArchived { .. })
    ));
    assert_eq!(
        authoring::channel_writer_scopes(&owner.app, room_id, channel_id)
            .expect("list the channel's lanes"),
        lanes
    );
}

#[test]
fn a_channel_deletion_from_a_peer_wakes_the_space_list() {
    let owner = TestAccount::create("s41c-remote-delete-owner");
    let member = TestAccount::create("s41c-remote-delete-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let channel_id = owner_rooms
        .create_channel(owner.device(), room_id, "general", 1_100)
        .expect("create channel");
    let channel = authoring::channel_scope(room_id, channel_id);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    import_scope(&owner, &member, room_id, channel);
    let member_rooms = member.app.scoped_rooms();
    assert_eq!(
        member_rooms.list_spaces().expect("list spaces")[0].channel_count,
        1
    );

    owner_rooms
        .archive_channel(owner.device(), room_id, channel_id, 1_200)
        .expect("delete the channel");
    let mut member_invalidations = member.app.subscribe_state_invalidations();
    import_scope(&owner, &member, room_id, channel);
    let mut woken = Vec::new();
    while let Ok(published) = member_invalidations.try_recv() {
        woken.extend(published.scopes.as_ref().iter().copied());
    }
    assert!(woken.contains(&StateInvalidationScope::SpaceList));
    assert_eq!(
        member_rooms.list_spaces().expect("list spaces")[0].channel_count,
        0
    );
}

/// Every invalidation `account` receives while `step` runs, flattened.
fn woken_by(account: &TestAccount, step: impl FnOnce()) -> Vec<StateInvalidationScope> {
    let mut invalidations = account.app.subscribe_state_invalidations();
    step();
    let mut woken = Vec::new();
    while let Ok(published) = invalidations.try_recv() {
        woken.extend(published.scopes.as_ref().iter().copied());
    }
    woken
}

#[test]
fn space_relay_pins_keep_raw_text_and_wake_only_for_effective_changes() {
    let owner = TestAccount::create("relay-owner");
    let member = TestAccount::create("relay-member");
    let room = space_with_member(&owner, &member, 1_000);
    let rooms = owner.app.scoped_rooms();
    let mut wakes = owner
        .app
        .scoped_room_runtime
        .relay_pin_changes()
        .subscribe();
    let urls = vec!["https://Case.Example.org".to_owned()];
    rooms
        .set_space_relays(owner.device(), room, &urls, 2_000)
        .unwrap();
    assert!(wakes.has_changed().unwrap());
    let first = *wakes.borrow_and_update();
    assert_eq!(rooms.space_relays(room).unwrap(), urls);
    rooms
        .set_space_relays(owner.device(), room, &urls, 2_001)
        .unwrap();
    assert!(!wakes.has_changed().unwrap());
    import_scope(&owner, &member, room, authoring::space_scope(room));
    assert_eq!(member.app.scoped_rooms().space_relays(room).unwrap(), urls);
    assert!(
        member
            .app
            .scoped_rooms()
            .set_space_relays(member.device(), room, &[], 2_002)
            .is_err()
    );
    let before =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room)).unwrap();
    assert!(
        rooms
            .set_space_relays(owner.device(), room, &["http://bad.example".into()], 2_003)
            .is_err()
    );
    assert_eq!(
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room)).unwrap(),
        before
    );
    assert!(!wakes.has_changed().unwrap());
    rooms
        .set_space_relays(owner.device(), room, &[], 2_004)
        .unwrap();
    assert_eq!(*wakes.borrow_and_update(), first + 1);
    assert!(rooms.space_relays(room).unwrap().is_empty());
}

#[test]
fn space_relay_selection_uses_join_order_skips_bad_rooms_and_removes_cleared_or_archived_pins() {
    let owner = TestAccount::create("relay-selection");
    let rooms = owner.app.scoped_rooms();
    let mut ids = Vec::new();
    for (index, urls) in [
        [
            "https://own.example/",
            "https://Same.Example",
            "https://a.example/",
        ],
        [
            "https://same.example/",
            "https://b.example/",
            "https://c.example/",
        ],
        [
            "https://d.example/",
            "https://e.example/",
            "https://f.example/",
        ],
    ]
    .into_iter()
    .enumerate()
    {
        let now = 1_000 + index as u64 * 100;
        let room = rooms
            .create_space(owner.device(), &format!("Relays {index}"), now)
            .unwrap()
            .room_id;
        rooms
            .set_space_relays(owner.device(), room, &urls.map(str::to_owned), now + 1)
            .unwrap();
        rooms
            .reconcile_space_directory(
                owner.device(),
                now + 10,
                |_| Vec::new(),
                &mut Default::default(),
            )
            .unwrap();
        ids.push(room);
    }
    rooms.set_relay_trusted_spaces(
        ids.iter()
            .map(|room| (*room, rooms.space_relays(*room).unwrap()))
            .collect(),
    );
    let custom = hub_net::RelayChoice::Custom(
        hub_net::CustomRelays::parse(&["https://own.example/"]).unwrap(),
    );
    let choice = super::infrastructure::space_relay_choice(&owner.app, &custom).unwrap();
    let urls = |choice: &hub_net::RelayChoice| {
        choice
            .space_urls()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    let expected = |hosts: &[&str]| {
        hosts
            .iter()
            .map(|host| format!("https://{host}.example/"))
            .collect::<Vec<_>>()
    };
    assert_eq!(urls(&choice), expected(&["same", "a", "b", "c", "d", "e"]));
    assert_eq!(choice.configured(), custom);
    let skipped = super::infrastructure::space_relay_choice_with(&owner.app, &custom, |room| {
        if room == ids[0] {
            Err(ScopedRoomError::SpaceNotFound { room_id: room })
        } else {
            governance::committed_state(&owner.app, room)
        }
    })
    .unwrap();
    assert_eq!(urls(&skipped), expected(&["same", "b", "c", "d", "e", "f"]));
    rooms
        .set_space_relays(owner.device(), ids[0], &[], 3_000)
        .unwrap();
    assert_eq!(
        super::infrastructure::space_relay_choice(&owner.app, &custom).unwrap(),
        skipped
    );
    let mut wakes = owner
        .app
        .scoped_room_runtime
        .relay_pin_changes()
        .subscribe();
    rooms.archive_space(owner.device(), ids[1], 3_001).unwrap();
    assert!(wakes.has_changed().unwrap());
    assert_eq!(
        urls(&super::infrastructure::space_relay_choice(&owner.app, &custom).unwrap()),
        expected(&["d", "e", "f"])
    );
    wakes.borrow_and_update();
}

/// A Space's pin, which its admin chose, joins the relay choice in every endpoint mode only
/// once the user trusts that relay for that Space. Trusting or no longer trusting wakes the
/// relay plan, and the same set again does not. Trust names the relay the user saw: once the
/// admin pins another one, the new relay is not used until the user trusts it again.
#[test]
fn every_mode_takes_only_the_pins_of_trusted_spaces() {
    let owner = TestAccount::create("relay-trust");
    let rooms = owner.app.scoped_rooms();
    let mut ids = Vec::new();
    for (index, host) in ["first", "second"].into_iter().enumerate() {
        let now = 1_000 + index as u64 * 100;
        let room = rooms
            .create_space(owner.device(), &format!("Trust {index}"), now)
            .unwrap()
            .room_id;
        rooms
            .set_space_relays(
                owner.device(),
                room,
                &[format!("https://{host}.example/")],
                now + 1,
            )
            .unwrap();
        rooms
            .reconcile_space_directory(
                owner.device(),
                now + 10,
                |_| Vec::new(),
                &mut Default::default(),
            )
            .unwrap();
        ids.push(room);
    }
    let custom = hub_net::RelayChoice::Custom(
        hub_net::CustomRelays::parse(&["https://own.example/"]).unwrap(),
    );
    let pins = || {
        super::infrastructure::space_relay_choice(&owner.app, &custom)
            .unwrap()
            .space_urls()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert!(pins().is_empty(), "no Space is trusted by default");
    assert_eq!(
        super::infrastructure::space_relay_choice(&owner.app, &custom).unwrap(),
        custom,
        "the user's own relays stay"
    );

    let mut wakes = owner
        .app
        .scoped_room_runtime
        .relay_pin_changes()
        .subscribe();
    let trust = |seen: &[&str]| {
        std::collections::BTreeMap::from([(
            ids[1],
            seen.iter().map(|url| (*url).to_owned()).collect::<Vec<_>>(),
        )])
    };
    // The dialog shows the raw pin; trust takes its canonical form.
    assert_eq!(
        super::canonical_space_relays(&rooms.space_relays(ids[1]).unwrap()),
        vec!["https://second.example/".to_owned()]
    );
    rooms.set_relay_trusted_spaces(trust(&["https://second.example/"]));
    assert!(wakes.has_changed().unwrap());
    wakes.borrow_and_update();
    assert_eq!(
        rooms.space_relay_trust(ids[1]).unwrap(),
        super::SpaceRelayTrust::Trusted
    );
    assert_eq!(
        rooms.space_relay_trust(ids[0]).unwrap(),
        super::SpaceRelayTrust::Off
    );
    assert_eq!(pins(), vec!["https://second.example/".to_owned()]);
    rooms.set_relay_trusted_spaces(trust(&["https://second.example/"]));
    assert!(
        !wakes.has_changed().unwrap(),
        "the same set does not wake the plan"
    );

    // The admin pins another relay: it is not used until the user trusts it again.
    rooms
        .set_space_relays(
            owner.device(),
            ids[1],
            &["https://third.example/".to_owned()],
            2_000,
        )
        .unwrap();
    assert_eq!(
        rooms.space_relay_trust(ids[1]).unwrap(),
        super::SpaceRelayTrust::Changed
    );
    assert!(pins().is_empty(), "the new relay is not used");
    // Beside the one the user saw, only that one is used.
    rooms
        .set_space_relays(
            owner.device(),
            ids[1],
            &[
                "https://second.example/".to_owned(),
                "https://third.example/".to_owned(),
            ],
            2_001,
        )
        .unwrap();
    assert_eq!(
        rooms.space_relay_trust(ids[1]).unwrap(),
        super::SpaceRelayTrust::Changed
    );
    assert_eq!(pins(), vec!["https://second.example/".to_owned()]);
    rooms.set_relay_trusted_spaces(trust(&[
        "https://second.example/",
        "https://third.example/",
    ]));
    assert_eq!(
        rooms.space_relay_trust(ids[1]).unwrap(),
        super::SpaceRelayTrust::Trusted
    );
    assert_eq!(
        pins(),
        vec![
            "https://second.example/".to_owned(),
            "https://third.example/".to_owned()
        ]
    );

    wakes.borrow_and_update();
    rooms.set_relay_trusted_spaces(Default::default());
    assert!(wakes.has_changed().unwrap());
    assert!(pins().is_empty());
    assert_eq!(
        rooms.space_relay_trust(ids[1]).unwrap(),
        super::SpaceRelayTrust::Off
    );
}

/// A Standard-mode member is routed through an admin-chosen relay only after the same
/// per-Space trust the Privacy-mode path already requires. The pin also never replaces the
/// bundled relays as the endpoint's only tier.
#[test]
fn standard_mode_uses_a_space_relay_only_after_the_user_trusts_it() {
    use std::collections::BTreeMap;

    let owner = TestAccount::create("relay-trust-standard");
    let rooms = owner.app.scoped_rooms();
    let room = rooms
        .create_space(owner.device(), "Standard trust", 1_000)
        .unwrap()
        .room_id;
    rooms
        .set_space_relays(
            owner.device(),
            room,
            &["https://admin.example/".to_owned()],
            1_001,
        )
        .unwrap();
    rooms
        .reconcile_space_directory(
            owner.device(),
            1_010,
            |_| Vec::new(),
            &mut Default::default(),
        )
        .unwrap();
    let custom = hub_net::RelayChoice::Custom(
        hub_net::CustomRelays::parse(&["https://own.example/"]).unwrap(),
    );
    let pins = || {
        super::infrastructure::space_relay_choice(&owner.app, &custom)
            .unwrap()
            .space_urls()
            .to_vec()
    };
    assert!(
        pins().is_empty(),
        "a Standard-mode member is not routed through an admin's relay without consent"
    );
    rooms.set_relay_trusted_spaces(BTreeMap::from([(
        room,
        vec!["https://admin.example/".to_owned()],
    )]));
    assert_eq!(pins(), vec!["https://admin.example/".parse().unwrap()]);
}

#[test]
fn a_channel_created_or_granted_from_a_peer_wakes_the_space_list() {
    let owner = TestAccount::create("s41c-remote-create-owner");
    let member = TestAccount::create("s41c-remote-create-member");
    let room_id = space_with_member(&owner, &member, 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff = owner_rooms
        .create_channel_with_access(owner.device(), room_id, "staff", &[], 1_100)
        .expect("create a private channel");
    let channel = authoring::channel_scope(room_id, staff);
    let member_rooms = member.app.scoped_rooms();

    let woken = woken_by(&member, || import_scope(&owner, &member, room_id, channel));
    assert!(woken.contains(&StateInvalidationScope::SpaceList));
    assert_eq!(
        member_rooms.list_spaces().expect("list spaces")[0].channel_count,
        0
    );

    let membership = space_state(&owner, room_id)
        .membership(member.account_id())
        .expect("the member joined");
    owner_rooms
        .grant_channel_access(
            owner.device(),
            room_id,
            staff,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: membership,
            },
            RoomChannelAccessMode::READ_WRITE,
            1_200,
        )
        .expect("grant the member the channel");
    let woken = woken_by(&member, || import_scope(&owner, &member, room_id, channel));
    assert!(woken.contains(&StateInvalidationScope::SpaceList));
    assert_eq!(
        member_rooms.list_spaces().expect("list spaces")[0].channel_count,
        1
    );
}

/// Yapps round C: an app channel's chat is the same #214 link. A channel
/// manager turns it on by naming a text channel and off by clearing it; the
/// channel list then carries it or nothing, and with it off the app channel
/// has no chat (`sendToChat` is refused `webxdc_draft_no_chat` there).
#[test]
fn an_app_channel_chat_turns_on_and_off_like_a_voice_chat() {
    let owner = TestAccount::create("round-c-app-chat-owner");
    let rooms = owner.app.scoped_rooms();
    let device = owner.device();
    let room_id = rooms
        .create_space(device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let everyone = [(
        RoomChannelAccessGrantee::Everyone,
        RoomChannelAccessMode::READ_WRITE,
    )];
    let app = rooms
        .create_channel_of_type(
            device,
            room_id,
            "games",
            RoomChannelType::APP,
            None,
            &everyone,
            1_010,
        )
        .expect("create the app channel");
    let text = rooms
        .create_channel_of_type(
            device,
            room_id,
            "games-chat",
            RoomChannelType::TEXT,
            None,
            &everyone,
            1_020,
        )
        .expect("create the text channel");
    assert_eq!(
        listed_channel(&owner, room_id, app)
            .expect("listed")
            .chat_channel_id,
        None,
        "an app channel starts with its chat off"
    );
    rooms
        .set_channel_chat(device, room_id, app, Some(text), 1_030)
        .expect("turn the chat on");
    assert_eq!(
        listed_channel(&owner, room_id, app)
            .expect("listed")
            .chat_channel_id,
        Some(text)
    );
    rooms
        .set_channel_chat(device, room_id, app, None, 1_040)
        .expect("turn the chat off");
    assert_eq!(
        listed_channel(&owner, room_id, app)
            .expect("listed")
            .chat_channel_id,
        None
    );
    // An app channel is not a chat for another one.
    let other_app = rooms
        .create_channel_of_type(
            device,
            room_id,
            "board",
            RoomChannelType::APP,
            None,
            &everyone,
            1_050,
        )
        .expect("create another app channel");
    assert!(matches!(
        rooms.set_channel_chat(device, room_id, app, Some(other_app), 1_060),
        Err(ScopedRoomError::InvalidChannelChatTarget)
    ));
}
