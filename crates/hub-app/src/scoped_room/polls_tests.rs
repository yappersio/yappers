//! In-process tests for Space/group polls: creation with the fallback
//! marker, the card, votes changing and withdrawing, the deadline, ending
//! early, and the wire receive path. Accounts exchange operations with
//! [`ScopedRoomUseCases::import_operations`] and poll states with
//! [`ScopedRoomUseCases::receive_poll_states`], so every admission step is
//! explicit; no session or runtime runs.

use std::sync::Arc;

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_session::{RoomScopedPollStatePage, RoomScopedPollVotes},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedAdmissionReport, ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageSent,
    ScopedMessageView, ScopedRoomError, ScopedRoomUseCases, authoring, index, poll_states,
};

/// One locally created account plus its data directory.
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

    fn rooms(&self) -> ScopedRoomUseCases {
        self.app.scoped_rooms()
    }
}

fn import_scope(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    scope: RoomScopeIdBody,
) -> ScopedAdmissionReport {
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
        .rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
    report
}

fn register_each_other(first: &TestAccount, second: &TestAccount, room_id: RoomId) {
    for (a, b) in [(first, second), (second, first)] {
        a.rooms().register_account_authority(
            b.rooms()
                .local_account_authority(room_id)
                .expect("peer local authority"),
        );
    }
}

fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let ticket = owner
        .rooms()
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite the member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member
        .rooms()
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member
        .rooms()
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("the member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner
        .rooms()
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
}

fn catch_up(from: &TestAccount, to: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) {
    import_scope(from, to, room_id, authoring::space_scope(room_id));
    import_scope(
        from,
        to,
        room_id,
        authoring::channel_scope(room_id, channel_id),
    );
    let lanes = authoring::channel_writer_scopes(&from.app, room_id, channel_id)
        .expect("list the channel's writer lanes");
    for lane in lanes {
        import_scope(from, to, room_id, lane);
    }
}

/// A Space `owner` with `member` in it and one open channel.
fn room_with_member(
    owner: &TestAccount,
    member: &TestAccount,
    at_ms: u64,
) -> (RoomId, RoomChannelId) {
    let room_id = owner
        .rooms()
        .create_space(owner.device(), "Space", at_ms)
        .expect("create space")
        .room_id;
    register_each_other(owner, member, room_id);
    join(owner, member, room_id, at_ms + 10);
    let channel_id = owner
        .rooms()
        .create_channel(owner.device(), room_id, "general", at_ms + 40)
        .expect("create channel");
    (room_id, channel_id)
}

/// `account`'s view of the message `message_id`.
fn view_of(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    message_id: RoomMessageId,
) -> ScopedMessageView {
    super::test_support::finish_deferred_index(&account.app, room_id);
    account
        .rooms()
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
        .messages
        .into_iter()
        .find(|view| view.message_id == message_id)
        .expect("the message is listed")
}

/// Hands `to` every poll state `from` holds of `target`, as a session's
/// `PollStates` page would.
fn move_poll(
    from: &TestAccount,
    to: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target: RoomOperationId,
) {
    let topic = index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let definition = poll_states::definition_store(from.app.store(), topic, target)
        .expect("read the definition")
        .map(|definition| definition.record);
    let end = poll_states::end_store(from.app.store(), topic, target).expect("read the end");
    let votes = poll_states::channel_votes(from.app.store(), topic)
        .expect("read the votes")
        .into_iter()
        .filter(|vote| vote.record.unsigned.target_create_operation_id == target)
        .map(|vote| vote.record)
        .collect();
    let page = RoomScopedPollStatePage {
        target,
        definition,
        votes: RoomScopedPollVotes::new(votes).expect("a bounded page"),
        end,
        next: None,
    };
    to.rooms()
        .receive_poll_states(to.device(), room_id, channel_id, page)
        .expect("take the poll states");
}

fn poll_options() -> Vec<String> {
    vec!["Pizza".into(), "Sushi".into(), "Tacos".into()]
}

#[test]
fn a_space_poll_creates_votes_changes_withdraws_and_ends() {
    let owner = TestAccount::create("owner-polls");
    let member = TestAccount::create("member-polls");
    let (room, channel) = room_with_member(&owner, &member, 1_000);
    let sent = owner
        .rooms()
        .create_poll(
            owner.device(),
            room,
            channel,
            "Lunch?",
            &poll_options(),
            true,
            true,
            None,
            2_000,
        )
        .expect("create a poll");
    assert_eq!(
        owner
            .rooms()
            .messages(
                owner.device(),
                room,
                channel,
                ScopedMessagePageRequest {
                    before: None,
                    limit: 10,
                },
            )
            .unwrap()
            .messages[0]
            .content,
        ScopedMessageContent::Available {
            text: Some("Poll: Lunch? (update to vote)".to_owned()),
            attachments: Vec::new(),
        }
    );
    let mut view = view_of(&owner, room, channel, sent.message_id);
    let poll = view.poll.as_mut().expect("the owner's card");
    assert_eq!(poll.question, "Lunch?");
    assert_eq!(poll.options.len(), 3);
    assert!(poll.multiple && poll.show_voters);
    assert!(poll.can_vote && poll.can_end);
    assert_eq!(poll.total_votes, 0);

    catch_up(&owner, &member, room, channel);
    move_poll(&owner, &member, room, channel, sent.operation_id);
    let vote = member
        .rooms()
        .set_poll_vote(
            member.device(),
            room,
            channel,
            sent.message_id,
            0b101,
            2_100,
        )
        .expect("the member votes");
    assert_ne!(vote, RoomOperationId::from_bytes([0; 32]));
    let poll = view_of(&member, room, channel, sent.message_id)
        .poll
        .expect("the member's card");
    assert_eq!(
        poll.options
            .iter()
            .map(|option| option.count)
            .collect::<Vec<_>>(),
        vec![1, 0, 1]
    );
    assert_eq!(poll.total_votes, 1);
    assert_eq!(poll.my_choices, 0b101);
    assert!(poll.options[0].chosen && poll.options[2].chosen);

    move_poll(&member, &owner, room, channel, sent.operation_id);
    let poll = view_of(&owner, room, channel, sent.message_id)
        .poll
        .expect("the owner's card after the member votes");
    assert_eq!(poll.total_votes, 1);

    owner
        .rooms()
        .set_poll_vote(owner.device(), room, channel, sent.message_id, 0b010, 2_200)
        .expect("the owner votes");
    move_poll(&owner, &member, room, channel, sent.operation_id);
    let poll = view_of(&member, room, channel, sent.message_id)
        .poll
        .expect("the member's card after the owner votes");
    assert_eq!(
        poll.options
            .iter()
            .map(|option| option.count)
            .collect::<Vec<_>>(),
        vec![1, 1, 1]
    );
    assert_eq!(poll.total_votes, 2);

    member
        .rooms()
        .set_poll_vote(
            member.device(),
            room,
            channel,
            sent.message_id,
            0b001,
            2_300,
        )
        .expect("the member changes the vote");
    move_poll(&member, &owner, room, channel, sent.operation_id);
    let poll = view_of(&owner, room, channel, sent.message_id)
        .poll
        .expect("the owner's card after the change");
    assert_eq!(
        poll.options
            .iter()
            .map(|option| option.count)
            .collect::<Vec<_>>(),
        vec![1, 1, 0]
    );
    assert_eq!(poll.total_votes, 2);

    member
        .rooms()
        .set_poll_vote(member.device(), room, channel, sent.message_id, 0, 2_400)
        .expect("the member withdraws");
    move_poll(&member, &owner, room, channel, sent.operation_id);
    let poll = view_of(&owner, room, channel, sent.message_id)
        .poll
        .expect("the owner's card after the withdrawal");
    assert_eq!(
        poll.options
            .iter()
            .map(|option| option.count)
            .collect::<Vec<_>>(),
        vec![0, 1, 0]
    );
    assert_eq!(poll.total_votes, 1);

    owner
        .rooms()
        .end_poll(owner.device(), room, channel, sent.message_id, 2_500)
        .expect("the author ends the poll");
    move_poll(&owner, &member, room, channel, sent.operation_id);
    let poll = view_of(&member, room, channel, sent.message_id)
        .poll
        .expect("the member's ended card");
    assert!(!poll.can_vote && !poll.can_end);
    assert_eq!(poll.total_votes, 1);
    assert!(matches!(
        member.rooms().set_poll_vote(
            member.device(),
            room,
            channel,
            sent.message_id,
            0b010,
            2_600
        ),
        Err(ScopedRoomError::PollClosed { .. })
    ));
}

#[test]
fn poll_bounds_are_checked_before_anything_is_signed() {
    let owner = TestAccount::create("owner-bounds");
    let room = owner
        .rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel = owner
        .rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .expect("create channel");
    let _ = channel;
    assert!(matches!(
        owner.rooms().create_poll(
            owner.device(),
            room,
            channel,
            &"x".repeat(301),
            &poll_options(),
            false,
            true,
            None,
            1_200,
        ),
        Err(ScopedRoomError::Poll(_))
    ));
    let eleven: Vec<String> = (0..11).map(|index| format!("option {index}")).collect();
    assert!(
        owner
            .rooms()
            .create_poll(
                owner.device(),
                room,
                channel,
                "Question?",
                &eleven,
                false,
                true,
                None,
                1_200,
            )
            .is_err()
    );
    assert!(matches!(
        owner.rooms().create_poll(
            owner.device(),
            room,
            channel,
            "Question?",
            &["same".to_owned(), "same".to_owned()],
            false,
            true,
            None,
            1_200,
        ),
        Err(ScopedRoomError::Poll(_))
    ));
}

#[test]
fn a_single_choice_poll_refuses_two_bits() {
    let owner = TestAccount::create("owner-single");
    let room = owner
        .rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel = owner
        .rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .expect("create channel");
    let sent: ScopedMessageSent = owner
        .rooms()
        .create_poll(
            owner.device(),
            room,
            channel,
            "Pick one",
            &poll_options(),
            false,
            true,
            None,
            1_200,
        )
        .expect("create a single-choice poll");
    assert!(matches!(
        owner
            .rooms()
            .set_poll_vote(owner.device(), room, channel, sent.message_id, 0b11, 1_300),
        Err(ScopedRoomError::PollChoices { .. })
    ));
    owner
        .rooms()
        .set_poll_vote(owner.device(), room, channel, sent.message_id, 0b10, 1_300)
        .expect("one bit fits");
    let poll = view_of(&owner, room, channel, sent.message_id)
        .poll
        .expect("the card");
    assert!(!poll.multiple);
    assert_eq!(poll.total_votes, 1);
    assert_eq!(poll.my_choices, 0b10);
}

#[test]
fn a_poll_message_is_not_editable() {
    let owner = TestAccount::create("owner-edit");
    let room = owner
        .rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel = owner
        .rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .expect("create channel");
    let sent = owner
        .rooms()
        .create_poll(
            owner.device(),
            room,
            channel,
            "Edit me?",
            &poll_options(),
            false,
            true,
            None,
            1_200,
        )
        .expect("create a poll");
    assert!(matches!(
        owner.rooms().edit_text(
            owner.device(),
            room,
            channel,
            sent.operation_id,
            "changed",
            &[],
            1_300,
        ),
        Err(ScopedRoomError::PollMessageNotEditable { .. })
    ));
}

#[test]
fn a_poll_costs_one_definition_one_tally_and_one_vote_row() {
    let owner = TestAccount::create("owner-cost");
    let room = owner
        .rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel = owner
        .rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .expect("create channel");
    let sent = owner
        .rooms()
        .create_poll(
            owner.device(),
            room,
            channel,
            "Cost?",
            &poll_options(),
            false,
            true,
            None,
            1_200,
        )
        .expect("create a poll");
    let topic = index::channel_topic(room, channel).expect("topic");
    let before = owner
        .app
        .store()
        .room_scoped_index_range(
            hub_store::RoomScopedIndexTable::PollVotes,
            &[],
            &[255; 256],
            usize::MAX,
        )
        .unwrap()
        .len();
    owner
        .rooms()
        .set_poll_vote(owner.device(), room, channel, sent.message_id, 0b1, 1_300)
        .expect("vote");
    let votes = owner
        .app
        .store()
        .room_scoped_index_range(
            hub_store::RoomScopedIndexTable::PollVotes,
            &[],
            &[255; 256],
            usize::MAX,
        )
        .unwrap();
    assert_eq!(votes.len(), before + 1);
    let tally = poll_states::tally_store(owner.app.store(), topic, sent.operation_id)
        .unwrap()
        .expect("one tally row");
    assert_eq!(tally.counts[0], 1);
    assert_eq!(tally.voters, 1);
}
