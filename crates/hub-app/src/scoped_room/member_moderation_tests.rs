//! In-process tests of the moderation pack on [`super::ScopedRoomUseCases`]:
//! a member's timeout in every arrival order and lifted early, a mass kick
//! rotating each channel once, and the join guard's lockdown and join rate.
//!
//! The fixture is copied from `moderation_pacing_tests.rs`, per the
//! convention of copying rather than sharing helpers across sibling test
//! modules. Every test authors against small constants; nothing reads the
//! system clock.

use std::sync::Arc;

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomChannelAccessGrantee, RoomChannelAccessMode,
        RoomScopedJoinPolicy, decode_room_scoped_control_action,
    },
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedJoinGuard, ScopedJoinRequestError, ScopedJoinRequestRecorded, ScopedMassDenial,
    ScopedMessageContent, ScopedMessagePageRequest, ScopedRoomError, ScopedSendPace, authoring,
    governance, pacing,
};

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

fn objects_of(
    from: &TestAccount,
    operations: &[SignedRoomScopedOperation],
) -> Vec<hub_store::RoomScopedAdmissionObject> {
    operations
        .iter()
        .filter_map(|operation| {
            if operation.unsigned.id_body.operation_kind
                != hub_core::room_operation::RoomOperationKind::MESSAGE
            {
                return None;
            }
            let publication =
                hub_core::channel_publication::decode_scoped_channel_publication(operation).ok()?;
            let digest = hub_core::channel_object::derive_channel_object_commitment_digest(
                &publication.commitment,
            )
            .ok()?;
            from.app
                .store()
                .room_scoped_object(digest)
                .expect("read channel object")
        })
        .collect()
}

fn import_scope(from: &TestAccount, to: &TestAccount, room_id: RoomId, scope: RoomScopeIdBody) {
    let operations = authoring::fetch_scope_operations(from.app.store(), scope)
        .expect("read the source scope's operations");
    let objects = objects_of(from, &operations);
    let report = to
        .app
        .scoped_rooms()
        .import_operations(room_id, operations, objects)
        .expect("import the scope");
    assert!(report.rejected.is_empty(), "import rejected: {report:?}");
}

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

fn register_all(room_id: RoomId, everyone: &[&TestAccount]) {
    for a in everyone {
        for b in everyone {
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
}

/// `member` joins `room_id` through `owner`'s invite at `at_ms ..= at_ms +
/// 20`; returns its acceptance.
fn join(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    at_ms: u64,
) -> SignedRoomScopedOperation {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite member");
    import_scope(owner, member, room_id, authoring::space_scope(room_id));
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, at_ms + 20)
        .expect("member accepts the invite");
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![acceptance.clone()], Vec::new())
        .expect("owner imports the acceptance");
    acceptance
}

/// A Space with one channel every member reads and writes.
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
    register_all(room_id, &everyone);
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", base_ms + 10)
        .expect("create channel");
    let mut step_ms = base_ms + 20;
    for member in members {
        let acceptance = join(owner, member, room_id, step_ms);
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

fn texts(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

const TIMEOUT_AT: u64 = 1_000_000;
const HOUR: u64 = 3_600_000;

/// A timeout hides what its subject signs while it lasts -- on the device
/// that holds it before the content, on one that holds the content first,
/// and on the subject's own -- never what it signed before; an honest client
/// refuses to send meanwhile; a lift ends it early, and what was signed
/// during it stays hidden.
#[test]
fn a_timeout_hides_what_is_signed_while_it_lasts_in_every_arrival_order() {
    let owner = TestAccount::create("mp-timeout-owner");
    let member = TestAccount::create("mp-timeout-member");
    let reader = TestAccount::create("mp-timeout-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    member.send(room_id, channel_id, "before", 10_000);

    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(HOUR),
            TIMEOUT_AT,
        )
        .expect("owner times the member out");
    sync_governance(&owner, &member, room_id, channel_id);
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .send_text(member.device(), room_id, channel_id, "refused", 1_500_000),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::TimedOut,
            retry_at_ms,
            ..
        }) if retry_at_ms == TIMEOUT_AT + HOUR
    ));
    assert_eq!(
        member
            .app
            .scoped_rooms()
            .member_timed_out_until(room_id, member.account_id(), 1_500_000)
            .unwrap(),
        Some(TIMEOUT_AT + HOUR)
    );
    // A modified client sends anyway.
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, "during", 1_500_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));

    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    // The reader holds the content before the timeout.
    import_scope(&member, &reader, room_id, lane);
    assert_eq!(
        reader.texts(room_id, channel_id),
        texts(&["before", "during"])
    );
    sync_governance(&owner, &reader, room_id, channel_id);
    assert_eq!(reader.texts(room_id, channel_id), texts(&["before"]));
    // The owner holds the timeout before the content.
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["before"]));
    assert_eq!(member.texts(room_id, channel_id), texts(&["before"]));

    // Lifted early: the member posts again; what it signed during stays hidden.
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            None,
            2_500_000,
        )
        .expect("owner lifts the timeout");
    sync_governance(&owner, &member, room_id, channel_id);
    member.send(room_id, channel_id, "after", 3_000_000);
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(
        owner.texts(room_id, channel_id),
        texts(&["before", "after"])
    );
    // A timeout is no loss: the member keeps its membership and access.
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.is_member(member.account_id()));
    assert!(
        state
            .channel_lane_basis(channel_id, member.account_id())
            .is_some()
    );
}

/// A member writes right after its timeout was lifted, and the message reaches a reader
/// before the lift does. Once the lift arrives the reader shows the message, so it must hold its
/// object, or list it as missing so that sync fetches it.
#[test]
fn a_message_that_overtakes_the_lift_of_a_timeout_keeps_its_text() {
    let owner = TestAccount::create("p2p3-2-owner");
    let member = TestAccount::create("p2p3-2-member");
    let reader = TestAccount::create("p2p3-2-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    member.send(room_id, channel_id, "before", 10_000);
    let time_out = |duration, at_ms| {
        owner
            .app
            .scoped_rooms()
            .time_out_member(
                owner.device(),
                room_id,
                member.account_id(),
                duration,
                at_ms,
            )
            .expect("owner sets the timeout");
    };
    time_out(Some(HOUR), TIMEOUT_AT);
    sync_governance(&owner, &member, room_id, channel_id);
    sync_governance(&owner, &reader, room_id, channel_id);

    // The lift reaches the member first; its message reaches the reader before the lift.
    time_out(None, 2_500_000);
    sync_governance(&owner, &member, room_id, channel_id);
    member.send(room_id, channel_id, "after", 3_000_000);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &reader, room_id, lane);
    sync_governance(&owner, &reader, room_id, channel_id);

    let shown = reader.texts(room_id, channel_id);
    let topic = super::index::channel_topic(room_id, channel_id).expect("the channel's topic");
    let asked_for = super::objects::objectless_from(reader.app.store(), room_id, topic, 0, 10)
        .expect("read the objectless list")
        .len();
    assert!(
        shown == texts(&["before", "after"]) || asked_for == 1,
        "the reader shows {shown:?} and asks for {asked_for} missing objects"
    );
}

/// Swarm 2026-12-05 (busy Space): a timeout never hides past messages. A
/// member posts several messages in the minutes and moments before its
/// timeout; every member still shows all of them while the timeout lasts --
/// whether it held the messages or the timeout first -- and after it ends.
/// A new message during the timeout is refused; one after it shows.
#[test]
fn a_timeout_keeps_every_message_sent_before_it() {
    const MINUTE: u64 = 60_000;
    let owner = TestAccount::create("mp-history-owner");
    let member = TestAccount::create("mp-history-member");
    let reader = TestAccount::create("mp-history-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    let past = ["four minutes", "two minutes", "one second"];
    for (text, at) in past.iter().zip([
        TIMEOUT_AT - 4 * MINUTE,
        TIMEOUT_AT - 2 * MINUTE,
        TIMEOUT_AT - 1_000,
    ]) {
        member.send(room_id, channel_id, text, at);
    }
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    // The reader shows them within a second of sending, before the timeout.
    import_scope(&member, &reader, room_id, lane);
    assert_eq!(reader.texts(room_id, channel_id), texts(&past));

    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(MINUTE),
            TIMEOUT_AT,
        )
        .expect("owner times the member out for a minute");
    // The reader takes the timeout after the messages; the owner the
    // messages after the timeout; the member holds both.
    sync_governance(&owner, &reader, room_id, channel_id);
    sync_governance(&owner, &member, room_id, channel_id);
    import_scope(&member, &owner, room_id, lane);
    for device in [&owner, &member, &reader] {
        assert_eq!(device.texts(room_id, channel_id), texts(&past));
    }
    // During the timeout the member's honest client refuses to post.
    assert!(matches!(
        member.app.scoped_rooms().send_text(
            member.device(),
            room_id,
            channel_id,
            "refused",
            TIMEOUT_AT + 30_000
        ),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::TimedOut,
            retry_at_ms,
            ..
        }) if retry_at_ms == TIMEOUT_AT + MINUTE
    ));

    // After it ends nothing about history changes; a new message shows.
    member.send(room_id, channel_id, "after", TIMEOUT_AT + 2 * MINUTE);
    import_scope(&member, &owner, room_id, lane);
    import_scope(&member, &reader, room_id, lane);
    let mut all = past.to_vec();
    all.push("after");
    for device in [&owner, &member, &reader] {
        assert_eq!(device.texts(room_id, channel_id), texts(&all));
    }
}

/// External B8 (CLK-A3): a timed-out member cannot keep talking by editing a message it sent
/// before the timeout. An edit signed while the timeout lasts has no effect -- the message shows
/// its earlier text -- in either arrival order, judged as a create is: by the edit's signed time
/// and by its lane's anchor holding the timeout.
#[test]
fn a_timed_out_member_cannot_talk_through_edits() {
    let owner = TestAccount::create("mp-edit-owner");
    let member = TestAccount::create("mp-edit-member");
    let reader = TestAccount::create("mp-edit-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&member, &reader], 1_000);
    let create = member
        .app
        .scoped_rooms()
        .send_text(member.device(), room_id, channel_id, "before", 10_000)
        .expect("send a message")
        .operation_id;
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(HOUR),
            TIMEOUT_AT,
        )
        .expect("owner times the member out");
    sync_governance(&owner, &member, room_id, channel_id);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member
        .app
        .scoped_rooms()
        .edit_text(
            member.device(),
            room_id,
            channel_id,
            create,
            "talking anyway",
            &[],
            1_500_000,
        )
        .expect("a modified client edits anyway");
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    // The owner holds the timeout before the edit.
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["before"]));
    // The reader holds the edit before the timeout.
    import_scope(&member, &reader, room_id, lane);
    sync_governance(&owner, &reader, room_id, channel_id);
    assert_eq!(reader.texts(room_id, channel_id), texts(&["before"]));
    assert_eq!(member.texts(room_id, channel_id), texts(&["before"]));
}

/// A timed-out member plays no soundboard clip -- neither its own device
/// signs one nor does any device take one -- while it lasts; a lift
/// restores it.
#[test]
fn a_timed_out_member_plays_no_soundboard_clip() {
    let owner = TestAccount::create("mp-sound-owner");
    let member = TestAccount::create("mp-sound-member");
    let (room_id, _) = room_with_members(&owner, &[&member], 1_000);
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            owner.device(),
            room_id,
            "lounge",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            5_000,
        )
        .expect("create the voice channel");
    let may_play = || {
        let state = governance::state(&owner.app, room_id).unwrap();
        super::voice_soundboard::may_play(&state, voice, member.account_id())
    };
    assert!(may_play(), "the member plays before its timeout");
    let now_ms = hub_core::time::unix_now_ms().expect("the wall clock is available");
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(HOUR),
            now_ms,
        )
        .expect("owner times the member out");
    assert!(!may_play(), "a timed-out member plays nothing");
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            None,
            now_ms + 1,
        )
        .expect("owner lifts the timeout");
    assert!(may_play(), "the lift restores it");
}

/// Only a `moderate_members` holder times out, never the owner.
#[test]
fn a_timeout_is_refused_without_the_bit_and_of_the_owner() {
    let owner = TestAccount::create("mp-refuse-owner");
    let member = TestAccount::create("mp-refuse-member");
    let (room_id, _) = room_with_members(&owner, &[&member], 1_000);
    assert!(matches!(
        member.app.scoped_rooms().time_out_member(
            member.device(),
            room_id,
            owner.account_id(),
            Some(60_000),
            TIMEOUT_AT,
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::TimeoutPermissionDenied
        ))
    ));
    assert!(matches!(
        owner.app.scoped_rooms().time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(hub_core::limits::MEMBER_TIMEOUT_MAX_MS + 1),
            TIMEOUT_AT,
        ),
        Err(ScopedRoomError::Limit(_))
    ));
}

const MASS: usize = 100;

/// A mass kick of a hundred members is one batch: a denial each, and one
/// key rotation per channel line, never one per member.
#[test]
fn a_mass_kick_of_a_hundred_members_rotates_each_channel_once() {
    let owner = TestAccount::create("mp-mass-owner");
    let members: Vec<TestAccount> = (0..MASS)
        .map(|index| TestAccount::create(&format!("mp-mass-{index}")))
        .collect();
    let room_id = owner
        .app
        .scoped_rooms()
        .create_space(owner.device(), "Space", 1_000)
        .expect("create space")
        .room_id;
    let channel_id = owner
        .app
        .scoped_rooms()
        .create_channel(owner.device(), room_id, "general", 1_010)
        .expect("create channel");
    let mut everyone: Vec<&TestAccount> = vec![&owner];
    everyone.extend(members.iter());
    register_all(room_id, &everyone);
    for (index, member) in members.iter().enumerate() {
        join(&owner, member, room_id, 2_000 + 100 * index as u64);
    }
    let epochs = |scope: RoomScopeIdBody| {
        authoring::fetch_scope_operations(owner.app.store(), scope)
            .expect("read the scope")
            .iter()
            .filter(|operation| {
                matches!(
                    decode_room_scoped_control_action(operation),
                    Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(_))
                )
            })
            .count()
    };
    // A message after the joins opens an epoch every member could read.
    owner.send(room_id, channel_id, "hello all", 2_000 + 100 * MASS as u64);
    let space = authoring::space_scope(room_id);
    let channel = authoring::channel_scope(room_id, channel_id);
    let before = (epochs(space), epochs(channel));
    let subjects: Vec<AccountId> = members.iter().map(TestAccount::account_id).collect();
    // Past the in-batch rotation window, so the batch rotates itself.
    let report = owner
        .app
        .scoped_rooms()
        .mass_deny_members(
            owner.device(),
            room_id,
            ScopedMassDenial::Kick,
            &subjects,
            2_000 + 100 * MASS as u64 + 20 * 60_000,
        )
        .expect("mass kick");
    assert_eq!(report.denied.len(), MASS);
    assert!(report.skipped.is_empty());
    let after = (epochs(space), epochs(channel));
    let rotations = (after.0 - before.0) + (after.1 - before.1);
    assert!(
        (1..=2).contains(&rotations),
        "one rotation per line, got {rotations}"
    );
    assert!(after.0 - before.0 <= 1 && after.1 - before.1 <= 1);
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.member_count(), 1);
    // A second run skips every one of them: none is a member now.
    let again = owner
        .app
        .scoped_rooms()
        .mass_deny_members(
            owner.device(),
            room_id,
            ScopedMassDenial::Kick,
            &subjects[..3],
            2_000 + 100 * MASS as u64 + 21 * 60_000,
        )
        .expect("second mass kick");
    assert!(again.denied.is_empty());
    assert_eq!(again.skipped.len(), 3);
}

/// The lockdown refuses every join path before anything is signed; the
/// join rate sends link joins past it to approval.
#[test]
fn lockdown_refuses_joins_and_the_join_rate_queues_the_overflow() {
    let owner = TestAccount::create("mp-guard-owner");
    let member = TestAccount::create("mp-guard-member");
    let (room_id, _) = room_with_members(&owner, &[&member], 10_000);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 11_000)
        .unwrap();
    let requester = AccountId::from_bytes([0xA1; 32]);
    let link = super::join_request::test_link();
    assert_eq!(
        rooms
            .record_join_request(room_id, requester, None, None, &link, 11_100)
            .unwrap(),
        ScopedJoinRequestRecorded::ApproveNow
    );

    // One link join per hour: the member joined minutes ago, so the next waits.
    rooms
        .set_join_guard(
            owner.device(),
            room_id,
            ScopedJoinGuard {
                lockdown: false,
                max_joins: 1,
                per_minutes: 60,
            },
            11_200,
        )
        .unwrap();
    assert_eq!(rooms.join_guard(room_id).unwrap().max_joins, 1);
    assert_eq!(
        rooms
            .record_join_request(room_id, requester, None, None, &link, 11_300)
            .unwrap(),
        ScopedJoinRequestRecorded::Stored
    );
    // Past the window it admits at once again.
    assert_eq!(
        rooms
            .record_join_request(
                room_id,
                AccountId::from_bytes([0xA2; 32]),
                None,
                None,
                &link,
                10_000 + 2 * HOUR,
            )
            .unwrap(),
        ScopedJoinRequestRecorded::ApproveNow
    );

    rooms
        .set_join_guard(
            owner.device(),
            room_id,
            ScopedJoinGuard {
                lockdown: true,
                max_joins: 0,
                per_minutes: 0,
            },
            11_400,
        )
        .unwrap();
    assert!(matches!(
        rooms.record_join_request(
            room_id,
            AccountId::from_bytes([0xA3; 32]),
            None,
            None,
            &link,
            11_500,
        ),
        Err(ScopedJoinRequestError::Room(
            ScopedRoomError::SpaceLockedDown { .. }
        ))
    ));
    assert!(matches!(
        rooms.invite(
            owner.device(),
            room_id,
            AccountId::from_bytes([0xA4; 32]),
            11_600
        ),
        Err(ScopedRoomError::SpaceLockedDown { .. })
    ));
    // A member without manage_space sets no guard.
    assert!(matches!(
        member.app.scoped_rooms().set_join_guard(
            member.device(),
            room_id,
            ScopedJoinGuard::default(),
            11_700,
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::JoinGuardPermissionDenied
        ))
    ));
}

/// An invite minted before a lockdown admits nobody after it, and still
/// none once the lockdown is lifted: lifting keeps the raised invite
/// generation. A fresh invite of the new generation admits.
#[test]
fn an_invite_from_before_a_lockdown_stays_dead_after_it_is_lifted() {
    let owner = TestAccount::create("mp-gen-owner");
    let member = TestAccount::create("mp-gen-member");
    let late = TestAccount::create("mp-gen-late");
    let (room_id, _) = room_with_members(&owner, &[&member], 10_000);
    register_all(room_id, &[&owner, &member, &late]);
    let rooms = owner.app.scoped_rooms();
    let old_ticket = rooms
        .invite(owner.device(), room_id, late.account_id(), 20_000)
        .expect("invite before the lockdown");
    let guard = |lockdown| ScopedJoinGuard {
        lockdown,
        max_joins: 0,
        per_minutes: 0,
    };
    rooms
        .set_join_guard(owner.device(), room_id, guard(true), 400_000)
        .unwrap();
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .moderation()
            .join_guard()
            .unwrap()
            .invite_generation,
        1
    );
    rooms
        .set_join_guard(owner.device(), room_id, guard(false), 800_000)
        .unwrap();
    // Lifting keeps the generation.
    assert_eq!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .moderation()
            .join_guard()
            .unwrap()
            .invite_generation,
        1
    );
    import_scope(&owner, &late, room_id, authoring::space_scope(room_id));
    let request = late
        .app
        .scoped_rooms()
        .request_join(late.device(), &old_ticket, 1_200_000)
        .expect("build join request");
    if let Ok(acceptance) =
        late.app
            .scoped_rooms()
            .accept_join(late.device(), &old_ticket, request, 1_200_010)
    {
        let _ = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance], Vec::new());
    }
    assert!(
        !governance::state(&owner.app, room_id)
            .unwrap()
            .is_member(late.account_id()),
        "an invite from before the lockdown admitted"
    );
    // A fresh invite carries the new generation and admits.
    join(&owner, &late, room_id, 1_300_000);
    assert!(
        governance::state(&owner.app, room_id)
            .unwrap()
            .is_member(late.account_id())
    );
}

/// A timeout and AutoMod together: an honest client in timeout is refused
/// by the timeout before AutoMod reads its text; what a modified client
/// sends meanwhile is covered by the timeout and never reaches AutoMod's
/// review queue; the composer's timeout banner stands whatever AutoMod
/// holds, and once the timeout is lifted AutoMod alone judges the member.
#[test]
fn a_timeout_refuses_before_automod_judges_and_automod_leaves_the_banner_alone() {
    let owner = TestAccount::create("mp-am-owner");
    let member = TestAccount::create("mp-am-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    let rule = super::ScopedAutoModRule {
        link_mode: hub_core::room_scoped_control::RoomAutoModLinkMode::BLOCK_ALL,
        link_action: hub_core::room_scoped_control::RoomAutoModAction::HOLD,
        link_exempt_role: None,
        link_domains: Vec::new(),
        mention_limit: 0,
        mention_action: hub_core::room_scoped_control::RoomAutoModAction::HOLD,
        repeat_count: 0,
        repeat_window_seconds: 0,
        rate_count: 0,
        exempt_roles: Vec::new(),
    };
    owner
        .app
        .scoped_rooms()
        .set_automod(owner.device(), room_id, &rule, 2_000)
        .expect("set AutoMod");
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            Some(HOUR),
            TIMEOUT_AT,
        )
        .expect("time the member out");
    sync_governance(&owner, &member, room_id, channel_id);
    let link = "read https://example.com/x";
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .send_text(member.device(), room_id, channel_id, link, 1_500_000),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::TimedOut,
            ..
        })
    ));
    member
        .app
        .scoped_room_runtime
        .word_filters()
        .set_clock(1_500_000);
    let pacing = member
        .app
        .scoped_rooms()
        .send_pacing(room_id, channel_id)
        .expect("read the pacing");
    assert_eq!(
        pacing.wait.map(|wait| wait.pace),
        Some(ScopedSendPace::TimedOut)
    );
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, link, 1_500_000);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    owner
        .app
        .scoped_room_runtime
        .word_filters()
        .set_clock(1_600_000);
    assert!(owner.texts(room_id, channel_id).is_empty());
    assert!(
        owner
            .app
            .scoped_rooms()
            .held_messages(owner.device(), room_id)
            .expect("read the review queue")
            .is_empty(),
        "a message the timeout covers never waits for AutoMod's review"
    );

    owner
        .app
        .scoped_rooms()
        .time_out_member(
            owner.device(),
            room_id,
            member.account_id(),
            None,
            2_500_000,
        )
        .expect("lift the timeout");
    sync_governance(&owner, &member, room_id, channel_id);
    member.send(room_id, channel_id, link, 3_000_000);
    member
        .app
        .scoped_room_runtime
        .word_filters()
        .set_clock(3_000_100);
    assert!(
        member
            .app
            .scoped_rooms()
            .send_pacing(room_id, channel_id)
            .expect("read the pacing")
            .wait
            .is_none_or(|wait| wait.pace != ScopedSendPace::TimedOut)
    );
    import_scope(&member, &owner, room_id, lane);
    owner
        .app
        .scoped_room_runtime
        .word_filters()
        .set_clock(3_000_100);
    let held = owner
        .app
        .scoped_rooms()
        .held_messages(owner.device(), room_id)
        .expect("read the review queue");
    assert_eq!(held.len(), 1, "AutoMod holds the link after the lift");
    assert_eq!(
        held[0].message.review.as_ref().expect("held").reasons,
        [super::ScopedAutoModReason::Link]
    );
}
