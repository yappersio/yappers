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

/// Every poll state `from` holds of `target`, as one session page.
fn poll_page(
    from: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    target: RoomOperationId,
) -> RoomScopedPollStatePage {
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
    RoomScopedPollStatePage {
        target,
        definition,
        votes: RoomScopedPollVotes::new(votes).expect("a bounded page"),
        end,
        next: None,
    }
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
    let page = poll_page(from, room_id, channel_id, target);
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
            gif: None,
            gif_invalid: false,
            sticker: None,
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

/// A poll by `owner` in a Space shared with `member`, the card on both
/// devices, and both accounts' votes held by the owner.
fn poll_with_two_votes(
    owner: &TestAccount,
    member: &TestAccount,
) -> (RoomId, RoomChannelId, ScopedMessageSent) {
    let (room, channel) = room_with_member(owner, member, 1_000);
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
    catch_up(owner, member, room, channel);
    move_poll(owner, member, room, channel, sent.operation_id);
    member
        .rooms()
        .set_poll_vote(
            member.device(),
            room,
            channel,
            sent.message_id,
            0b001,
            2_100,
        )
        .expect("the member votes");
    move_poll(member, owner, room, channel, sent.operation_id);
    owner
        .rooms()
        .set_poll_vote(owner.device(), room, channel, sent.message_id, 0b010, 2_200)
        .expect("the owner votes");
    (room, channel, sent)
}

/// H1 (opus-branch-polls): a catch-up page's cursor names the first vote it
/// did not send, so the next page starts at that vote, not after it.
#[test]
fn poll_catch_up_pages_lose_no_vote_at_the_boundary() {
    let owner = TestAccount::create("owner-paging");
    let member = TestAccount::create("member-paging");
    let (room, channel, sent) = poll_with_two_votes(&owner, &member);
    let target = sent.operation_id;
    let mut pages = owner
        .rooms()
        .poll_states_for(room, channel, member.account_id(), &[target], (None, 2))
        .expect("the first page");
    let first = pages.pop().expect("one poll");
    assert_eq!(first.votes.len(), 2, "one vote plus the lookahead");
    let cursor = hub_core::room_scoped_session::RoomScopedPollCursor {
        target,
        voter: first.votes[1].unsigned.voter_account_id,
    };
    let mut pages = owner
        .rooms()
        .poll_states_for(
            room,
            channel,
            member.account_id(),
            &[target],
            (Some(cursor), 2),
        )
        .expect("the next page");
    let next = pages.pop().expect("the poll again");
    assert_eq!(
        next.votes
            .first()
            .map(|vote| vote.unsigned.voter_account_id),
        Some(cursor.voter),
        "the next page starts at the cursor's voter"
    );
}

/// H3 (opus-branch-polls): a deleted poll's definition and votes are never
/// served to a peer that names it.
#[test]
fn poll_catch_up_serves_nothing_of_a_deleted_target() {
    let owner = TestAccount::create("owner-deleted");
    let member = TestAccount::create("member-deleted");
    let (room, channel, sent) = poll_with_two_votes(&owner, &member);
    owner
        .rooms()
        .delete_message(owner.device(), room, channel, sent.operation_id, 2_300)
        .expect("the author deletes the poll message");
    super::test_support::finish_deferred_index(&owner.app, room);
    let pages = owner
        .rooms()
        .poll_states_for(
            room,
            channel,
            member.account_id(),
            &[sent.operation_id],
            (None, 8),
        )
        .expect("serve");
    assert!(pages.is_empty(), "served a deleted poll: {pages:?}");
}

/// Runs `account`'s derived work for `room` to the end: the poll recounts
/// and cleanups a background worker would run.
fn derive_all(account: &TestAccount, room: RoomId) {
    super::test_support::finish_deferred_index(&account.app, room);
    while !account
        .rooms()
        .run_decrypt_chunk(account.device(), room)
        .expect("run the derived work")
        .emptied
    {}
}

/// The option counts and the voter total `account`'s tally row holds.
fn tally_of(
    account: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    target: RoomOperationId,
) -> (Vec<u32>, u32) {
    derive_all(account, room);
    let topic = index::channel_topic(room, channel).expect("topic");
    let tally = poll_states::tally_store(account.app.store(), topic, target)
        .expect("read the tally")
        .expect("a tally row");
    (
        tally.counts[..usize::from(tally.option_count)].to_vec(),
        tally.voters,
    )
}

/// H2 (opus-branch-polls): a vote changed after the author's end gives the
/// same tally on a device that held the end first and on one that held the
/// change first.
#[test]
fn a_space_vote_changed_after_the_end_counts_the_same_in_any_order() {
    let owner = TestAccount::create("owner-order");
    let member = TestAccount::create("member-order");
    let (room, channel, sent) = poll_with_two_votes(&owner, &member);
    let target = sent.operation_id;
    owner
        .rooms()
        .end_poll(owner.device(), room, channel, sent.message_id, 2_500)
        .expect("the author ends the poll");
    let late = 2_500 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS + 1_000;
    member
        .rooms()
        .set_poll_vote(member.device(), room, channel, sent.message_id, 0b100, late)
        .expect("the member, without the end, changes the vote");
    // The owner holds the end first, then the change.
    move_poll(&member, &owner, room, channel, target);
    // The member holds the change first, then the end.
    move_poll(&owner, &member, room, channel, target);
    assert_eq!(
        tally_of(&owner, room, channel, target),
        tally_of(&member, room, channel, target)
    );
    assert_eq!(tally_of(&owner, room, channel, target), (vec![0, 1, 0], 1));
}

/// M2 (opus-branch-polls): the author ends a poll in a channel where its
/// role lacks `add_reactions`.
#[test]
fn the_author_ends_a_poll_without_add_reactions() {
    use hub_core::{
        room_permission_controls::RoomPermissionOverrideTarget, room_permissions::RoomPermissions,
    };
    let owner = TestAccount::create("owner-no-react");
    let member = TestAccount::create("member-no-react");
    let (room, channel) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room, channel);
    member
        .rooms()
        .ensure_writer_lane(member.device(), room, channel, 1_900)
        .expect("open the member's writer lane");
    let sent = member
        .rooms()
        .create_poll(
            member.device(),
            room,
            channel,
            "Announce?",
            &poll_options(),
            false,
            true,
            None,
            2_000,
        )
        .expect("the member creates a poll");
    owner
        .rooms()
        .set_channel_permission_override(
            owner.device(),
            room,
            channel,
            RoomPermissionOverrideTarget::Everyone,
            RoomPermissions::NONE,
            RoomPermissions::ADD_REACTIONS,
            2_100,
        )
        .expect("take add_reactions from everyone");
    catch_up(&owner, &member, room, channel);
    super::test_support::finish_deferred_index(&member.app, room);
    member
        .rooms()
        .end_poll(member.device(), room, channel, sent.message_id, 2_200)
        .expect("the author ends the poll");
}

/// M4 (opus-branch-polls): a definition and an end signed while the author
/// was a member stay valid on a device that takes them after the author
/// left.
#[test]
fn a_departed_authors_definition_and_end_still_count() {
    let owner = TestAccount::create("owner-departed");
    let member = TestAccount::create("member-departed");
    let (room, channel) = room_with_member(&owner, &member, 1_000);
    catch_up(&owner, &member, room, channel);
    member
        .rooms()
        .ensure_writer_lane(member.device(), room, channel, 1_900)
        .expect("open the member's writer lane");
    let sent = member
        .rooms()
        .create_poll(
            member.device(),
            room,
            channel,
            "Bye?",
            &poll_options(),
            false,
            true,
            None,
            2_000,
        )
        .expect("the member creates a poll");
    member
        .rooms()
        .end_poll(member.device(), room, channel, sent.message_id, 2_100)
        .expect("the member ends it");
    catch_up(&member, &owner, room, channel);
    let page = poll_page(&member, room, channel, sent.operation_id);
    member
        .rooms()
        .leave_space(member.device(), room, 3_000)
        .expect("the member leaves");
    import_scope(&member, &owner, room, authoring::space_scope(room));
    super::test_support::finish_deferred_index(&owner.app, room);
    owner
        .rooms()
        .receive_poll_states(owner.device(), room, channel, page)
        .expect("take the departed author's poll");
    let poll = view_of(&owner, room, channel, sent.message_id)
        .poll
        .expect("the card shows");
    assert_eq!(poll.ended_at_ms, Some(2_100));
    assert!(!poll.can_vote);
}

/// M5 (opus-branch-polls): a recount while the target is hidden does not
/// zero its votes, so a restore shows the same counts.
#[test]
fn a_recount_while_hidden_keeps_the_votes_for_the_restore() {
    let owner = TestAccount::create("owner-hidden");
    let member = TestAccount::create("member-hidden");
    let (room, channel, sent) = poll_with_two_votes(&owner, &member);
    let target = sent.operation_id;
    let topic = index::channel_topic(room, channel).expect("topic");
    let commit = |change: &dyn Fn(&mut index::Rows<'_>)| {
        let mut batch = index::IndexBatch::new(&owner.app, room);
        change(batch.rows());
        let delta = batch.into_delta().expect("the delta");
        owner
            .app
            .store()
            .commit_room_scoped_index(&delta)
            .expect("commit");
        derive_all(&owner, room);
    };
    commit(&|rows| {
        poll_states::hide_target(rows, topic, target);
        poll_states::recount_channel(rows, room, topic).expect("queue the recount");
    });
    commit(&|rows| poll_states::unhide_target(rows, topic, target));
    assert_eq!(tally_of(&owner, room, channel, target), (vec![1, 1, 0], 2));
}

/// A definition of `target` signed by `author` with `options`, sealed under
/// the target's epoch key: what an equivocating author could send.
fn signed_definition(
    author: &TestAccount,
    room: RoomId,
    channel: RoomChannelId,
    target: RoomOperationId,
    question: &str,
    options: &[&str],
) -> hub_core::room_scoped_poll::RoomScopedPollDefinitionState {
    use hub_core::{
        codec::encode_canonical_body,
        direct_message::{PollExt, PollOption, PollOptions, PollQuestion},
        room_scoped_poll::{
            PollDefinitionPayload, PollDefinitionSealHeader, RoomScopedPollDefinitionStateUnsigned,
            definition_seal_aad,
        },
        wire::WireVersion,
    };
    let rooms = author.rooms();
    let mut batch = index::IndexBatch::new(&author.app, room);
    let found = batch
        .reaction_target(target)
        .expect("read the target")
        .expect("the target is indexed");
    let epoch_key = rooms
        .resolve_channel_epoch_key(room, channel, author.device(), found.epoch)
        .expect("resolve the epoch key")
        .expect("the epoch key");
    let payload = PollDefinitionPayload {
        version: WireVersion::new(),
        question: PollQuestion::new(question.to_owned()).unwrap(),
        options: PollOptions::new(
            options
                .iter()
                .map(|option| PollOption::new((*option).to_owned()).unwrap())
                .collect(),
        )
        .unwrap(),
        multiple: false,
        show_voters: true,
        ends_at_ms: None,
        ext: PollExt::default(),
    };
    let header = PollDefinitionSealHeader {
        room_id: room,
        channel_id: channel,
        target_create_operation_id: target,
        author_account_id: author.account_id(),
    };
    let device = author.device();
    let aad = definition_seal_aad(&header, device.device_id(), device.generation());
    let sealed = hub_crypto::seal_poll_definition(
        &epoch_key,
        &header,
        &aad,
        &encode_canonical_body(&payload).unwrap(),
        &mut hub_crypto::OsEntropy,
    )
    .unwrap();
    let state = super::governance::state(&author.app, room).expect("state");
    device
        .sign_room_scoped_poll_definition_state(RoomScopedPollDefinitionStateUnsigned {
            version: WireVersion::new(),
            room_id: room,
            channel_id: channel,
            target_create_operation_id: target,
            author_account_id: author.account_id(),
            membership_operation_id: state.membership(author.account_id()).unwrap(),
            device_id: device.device_id(),
            device_generation: device.generation(),
            sealed,
            ext: Default::default(),
        })
        .unwrap()
}

/// M6 (opus-branch-polls): a replacing definition rewrites the tally's
/// option count, so votes for its later options fit.
#[test]
fn a_replacing_definition_rewrites_the_option_count() {
    let owner = TestAccount::create("owner-equivocate");
    let member = TestAccount::create("member-equivocate");
    let (room, channel) = room_with_member(&owner, &member, 1_000);
    let sent = owner
        .rooms()
        .create_poll(
            owner.device(),
            room,
            channel,
            "Size?",
            &["S".to_owned(), "M".to_owned()],
            false,
            true,
            None,
            2_000,
        )
        .expect("create a two-option poll");
    catch_up(&owner, &member, room, channel);
    move_poll(&owner, &member, room, channel, sent.operation_id);
    let topic = index::channel_topic(room, channel).expect("topic");
    let first = poll_states::definition_store(member.app.store(), topic, sent.operation_id)
        .unwrap()
        .expect("the first definition")
        .record
        .state_id()
        .unwrap();
    let smaller = std::iter::repeat_with(|| {
        signed_definition(
            &owner,
            room,
            channel,
            sent.operation_id,
            "Size?",
            &["S", "M", "L", "XL", "XXL"],
        )
    })
    .find(|record| record.state_id().unwrap() < first)
    .expect("a smaller state id");
    member
        .rooms()
        .receive_poll_states(
            member.device(),
            room,
            channel,
            RoomScopedPollStatePage {
                target: sent.operation_id,
                definition: Some(smaller),
                votes: RoomScopedPollVotes::new(Vec::new()).unwrap(),
                end: None,
                next: None,
            },
        )
        .expect("take the replacing definition");
    derive_all(&member, room);
    member
        .rooms()
        .set_poll_vote(
            member.device(),
            room,
            channel,
            sent.message_id,
            0b10000,
            2_100,
        )
        .expect("the fifth option fits");
    assert_eq!(
        tally_of(&member, room, channel, sent.operation_id),
        (vec![0, 0, 0, 0, 1], 1)
    );
}

/// M8 (opus-branch-polls): a departed voter's vote leaves the want summary,
/// so a peer that never held it matches this one.
#[test]
fn a_departed_voters_vote_leaves_the_summary() {
    let owner = TestAccount::create("owner-summary");
    let member = TestAccount::create("member-summary");
    let (room, channel, sent) = poll_with_two_votes(&owner, &member);
    member
        .rooms()
        .leave_space(member.device(), room, 3_000)
        .expect("the member leaves");
    import_scope(&member, &owner, room, authoring::space_scope(room));
    derive_all(&owner, room);
    let topic = index::channel_topic(room, channel).expect("topic");
    let (count, _) = poll_states::summary(owner.app.store(), topic, sent.operation_id)
        .expect("read the summary");
    assert_eq!(count, 1, "only the owner's own vote stays in the summary");
}

/// M3 (opus-branch-polls): the author's vote within the debounce does not
/// drop the definition from the author's flush.
#[test]
fn the_authors_quick_vote_keeps_the_definition_in_the_flush() {
    let owner = TestAccount::create("owner-flush");
    let room = owner
        .rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel = owner
        .rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .expect("create channel");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let _entered = runtime.enter();
    let sent = owner
        .rooms()
        .create_poll(
            owner.device(),
            room,
            channel,
            "Quick?",
            &poll_options(),
            false,
            true,
            None,
            1_200,
        )
        .expect("create a poll");
    owner
        .rooms()
        .set_poll_vote(owner.device(), room, channel, sent.message_id, 0b1, 1_300)
        .expect("the author votes at once");
    let topic = index::channel_topic(room, channel).expect("topic");
    let page = super::poll_sync::pending_authored(&owner.app, room, topic, sent.operation_id)
        .expect("a pending flush");
    assert!(page.definition.is_some(), "the definition goes out");
    assert_eq!(page.votes.len(), 1);
}

/// M1 (opus-branch-polls): a create that fails after its fallback message
/// was signed leaves neither the message nor a definition behind.
#[test]
fn a_failed_poll_create_leaves_no_fallback_message() {
    let owner = TestAccount::create("owner-atomic");
    let room = owner
        .rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel = owner
        .rooms()
        .create_channel(owner.device(), room, "general", 1_100)
        .expect("create channel");
    poll_states::fail_definitions(true);
    let created = owner.rooms().create_poll(
        owner.device(),
        room,
        channel,
        "Atomic?",
        &poll_options(),
        false,
        true,
        None,
        1_200,
    );
    poll_states::fail_definitions(false);
    assert!(created.is_err());
    let messages = owner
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
        .expect("read the channel")
        .messages;
    assert!(
        messages.is_empty(),
        "a fallback without its poll: {messages:?}"
    );
}

/// External findings 5, B9: a poll's question and options are message text to the word filter
/// and AutoMod: the card masks what the rule masks in them, and a holding word in an option
/// holds the poll's message for review as one in its text would.
#[test]
fn a_poll_question_and_options_pass_the_word_filter() {
    use hub_core::{
        bounded::BoundedString,
        room_scoped_control::{RoomWordFilterAction, RoomWordFilterEntry, RoomWordFilterMatch},
    };
    let owner = TestAccount::create("owner-poll-filter");
    let member = TestAccount::create("member-poll-filter");
    let base = hub_core::time::unix_now_ms().expect("a clock") - 3_600_000;
    let (room, channel) = room_with_member(&owner, &member, base);
    let entry = |text: &str, match_mode, action| RoomWordFilterEntry {
        text: BoundedString::new(text.to_owned()).expect("an entry"),
        match_mode,
        action,
    };
    let rule = super::word_filter::ScopedWordFilterRule {
        entries: vec![
            entry(
                "salak",
                RoomWordFilterMatch::PREFIX,
                RoomWordFilterAction::MASK,
            ),
            entry(
                "pills",
                RoomWordFilterMatch::WORD,
                RoomWordFilterAction::HOLD,
            ),
        ],
        presets: Vec::new(),
        hold_days: 7,
    };
    owner
        .rooms()
        .set_word_filter(owner.device(), room, &rule, base + 60_000)
        .expect("set the word filter");
    catch_up(&owner, &member, room, channel);
    member
        .rooms()
        .ensure_writer_lane(member.device(), room, channel, base + 120_000)
        .expect("open the writer lane");
    let sent = member
        .rooms()
        .create_poll(
            member.device(),
            room,
            channel,
            "salak or not?",
            &["salak".into(), "cheap pills".into(), "fine".into()],
            false,
            false,
            None,
            base + 120_000,
        )
        .expect("create a poll");
    catch_up(&member, &owner, room, channel);
    // Before its definition is held, the poll's wake waits: its options are not judged yet.
    let early = owner
        .rooms()
        .space_wake_message_facts(owner.device(), room, channel, sent.operation_id)
        .expect("read the wake facts")
        .expect("the message is known");
    assert!(early.poll_pending && !early.held_for_review);
    move_poll(&member, &owner, room, channel, sent.operation_id);
    for account in [&owner, &member] {
        let view = view_of(account, room, channel, sent.message_id);
        let poll = view.poll.as_ref().expect("the card");
        assert_eq!(poll.question, "*** or not?");
        let options: Vec<&str> = poll.options.iter().map(|o| o.text.as_str()).collect();
        assert_eq!(options, ["***", "cheap pills", "fine"]);
        assert_eq!(view.review.as_ref().expect("held").entries, ["pills"]);
    }
    // A poll held for its options wakes nobody.
    let facts = owner
        .rooms()
        .space_wake_message_facts(owner.device(), room, channel, sent.operation_id)
        .expect("read the wake facts")
        .expect("the message is known");
    assert!(facts.held_for_review && !facts.poll_pending);
}
