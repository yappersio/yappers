//! In-process tests for ADR 0055 plan slice S35, history entitlement: what a
//! member joining after rotations, or granted a private channel, is sealed
//! and shown of the channel's earlier messages under the Space's history
//! policy and the grant's own entitlement, and how an epoch the join's issuer
//! cannot open still reaches the new member. Accounts exchange operations
//! with [`super::ScopedRoomUseCases::import_operations`], and a join runs the
//! issuer's own sealing ([`super::ScopedRoomUseCases::seal_open_channels`])
//! directly, so every admission step is explicit; no session or runtime
//! runs, so every test authors against small constants. `TestAccount` and
//! the fixtures are trimmed copies of `epoch_rotation_tests.rs`' own, per
//! its doc comment about copying rather than sharing helpers across sibling
//! test modules.

use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication,
    ids::{AccountId, ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
    room_scope::RoomScopeIdBody,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::GovernanceState;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedMessageContent, ScopedMessagePageRequest, ScopedMessageView, authoring, governance, index,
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

/// Registers each of `first` and `second`'s account authority for `room_id`
/// with the other, as a session handshake would.
fn register_each_other(first: &TestAccount, second: &TestAccount, room_id: RoomId) {
    for (a, b) in [(first, second), (second, first)] {
        a.app.scoped_rooms().register_account_authority(
            b.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("peer local authority"),
        );
    }
}

/// Registers every pair of `accounts`' account authorities for `room_id`
/// with each other: an account importing a scope must resolve every author
/// in it.
fn register_all(accounts: &[&TestAccount], room_id: RoomId) {
    for (index, first) in accounts.iter().enumerate() {
        for second in &accounts[index + 1..] {
            register_each_other(first, second, room_id);
        }
    }
}

/// Creates a Space and one open channel as `owner`, then admits every
/// account in `members` as a member granted that channel, and once everyone
/// has joined imports everything the owner holds of the channel into every
/// member ([`catch_up`]), its keys among it. Consumes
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
    register_all(&everyone, room_id);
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
        let report = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![acceptance.clone()], Vec::new())
            .expect("owner imports the acceptance");
        assert!(
            report.admitted.contains(&acceptance.unsigned.operation_id),
            "{report:?}"
        );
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
    for member in members {
        catch_up(owner, member, room_id, channel_id);
    }
    (room_id, channel_id)
}

/// `member` joins `room_id` through an invite by `issuer`, which already
/// holds the Space: `member` imports `issuer`'s Space scope and accepts,
/// and `issuer` admits the acceptance and seals `member` the keys of every
/// open channel it reads, exactly as its side of the join exchange does
/// (`super::join`). `member` must already hold the authority of every
/// author in that scope, and `issuer` its ([`register_all`]). Consumes
/// `step_ms ..= step_ms + 30`, and returns the acceptance's operation id:
/// `member`'s membership incarnation.
fn join_through(
    issuer: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    step_ms: u64,
) -> RoomOperationId {
    let issuer_rooms = issuer.app.scoped_rooms();
    let ticket = issuer_rooms
        .invite(issuer.device(), room_id, member.account_id(), step_ms)
        .expect("invite the member");
    import_scope(issuer, member, room_id, authoring::space_scope(room_id));
    let member_rooms = member.app.scoped_rooms();
    let request = member_rooms
        .request_join(member.device(), &ticket, step_ms + 10)
        .expect("build join request");
    let acceptance = member_rooms
        .accept_join(member.device(), &ticket, request, step_ms + 20)
        .expect("the member accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = issuer_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the issuer imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    issuer_rooms
        .seal_open_channels(issuer.device(), room_id, member.account_id(), step_ms + 30)
        .expect("the issuer seals the member the open channels' keys");
    acceptance_id
}

/// Imports into `to` everything `from` holds of `channel_id`: the Space
/// scope, the channel's authority scope and every writer lane of it.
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

/// `account`'s governance of `room_id`.
fn space_state(account: &TestAccount, room_id: RoomId) -> Arc<GovernanceState> {
    governance::state(&account.app, room_id).expect("read the Space's governance")
}

/// `channel_id`'s current epoch id, as `account` sees it.
fn current_epoch(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> ChannelKeyEpochId {
    space_state(account, room_id)
        .channel_key_epoch(channel_id)
        .expect("the channel has an epoch")
        .epoch_id
}

/// The accounts the sealed keys of `epoch_id` that count reach in `state`,
/// `account`'s governance, as its content index holds the seals (ADR 0055
/// plan slice S46a).
fn sealed_accounts(
    account: &TestAccount,
    state: &GovernanceState,
    epoch_id: ChannelKeyEpochId,
) -> BTreeSet<AccountId> {
    index::counted_key_grants(account.app.store(), state, epoch_id, None)
        .expect("read the sealed keys")
        .into_iter()
        .map(|counted| counted.target_account_id)
        .collect()
}

/// Sends `text` in `channel_id` as `author`, opening its writer lane first
/// if it has none, and returns the message's operation id.
fn send(
    author: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    now_ms: u64,
) -> RoomOperationId {
    let scoped = author.app.scoped_rooms();
    scoped
        .ensure_writer_lane(author.device(), room_id, channel_id, now_ms)
        .expect("open the author's writer lane");
    scoped
        .send_text(author.device(), room_id, channel_id, text, now_ms)
        .expect("send a message")
        .operation_id
}

/// Every message `account` lists in `channel_id`, oldest first.
fn channel_messages(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<ScopedMessageView> {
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
    page
}

fn text_of(view: &ScopedMessageView) -> Option<&str> {
    match &view.content {
        ScopedMessageContent::Available { text, .. } => text.as_deref(),
        _ => None,
    }
}

/// The text of every message `account` lists in `channel_id`, oldest
/// first, each of which it must be able to read.
fn readable_texts(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<String> {
    channel_messages(account, room_id, channel_id)
        .iter()
        .map(|view| text_of(view).expect("a readable message").to_owned())
        .collect()
}

/// Under the default history policy a member joining after two rotations is
/// sealed all three epochs by the join's issuer and reads the messages of
/// each. A kick within ten minutes of the line's epoch leaves its rotation to
/// the send path, so each message after a kick opens the next epoch.
#[test]
fn a_member_joining_after_two_rotations_reads_every_epoch_by_default() {
    let owner = TestAccount::create("s35-default-owner");
    let bob = TestAccount::create("s35-default-bob");
    let carol = TestAccount::create("s35-default-carol");
    let dave = TestAccount::create("s35-default-dave");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob, &carol], 1_000);
    register_all(&[&owner, &bob, &carol, &dave], room_id);
    let owner_rooms = owner.app.scoped_rooms();
    let first = current_epoch(&owner, room_id, channel_id);
    send(&owner, room_id, channel_id, "first epoch", 2_000);
    owner_rooms
        .kick_member(owner.device(), room_id, bob.account_id(), 2_100)
        .expect("owner kicks bob");
    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        first,
        "a kick inside the window leaves its rotation to the send path"
    );
    send(&owner, room_id, channel_id, "second epoch", 2_200);
    let second = current_epoch(&owner, room_id, channel_id);
    assert_ne!(
        second, first,
        "the send after the kick opens the next epoch"
    );
    owner_rooms
        .kick_member(owner.device(), room_id, carol.account_id(), 2_300)
        .expect("owner kicks carol");
    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        second,
        "a second kick inside the window stays lazy too"
    );
    send(&owner, room_id, channel_id, "third epoch", 2_400);
    let third = current_epoch(&owner, room_id, channel_id);
    assert_eq!(BTreeSet::from([first, second, third]).len(), 3);

    let joined = join_through(&owner, &dave, room_id, 3_000);
    let state = space_state(&owner, room_id);
    assert_eq!(
        state.join_history(joined),
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    for epoch in [first, second, third] {
        assert!(
            sealed_accounts(&owner, &state, epoch).contains(&dave.account_id()),
            "the issuer seals dave every retained epoch"
        );
    }

    catch_up(&owner, &dave, room_id, channel_id);
    let expected = ["first epoch", "second epoch", "third epoch"];
    assert_eq!(readable_texts(&dave, room_id, channel_id), expected);
}

/// Under a `FROM_GRANT` history policy a member joining after a rotation is
/// sealed the current epoch alone and is shown only what is sent after its
/// join (less the clock-skew margin): an earlier message of that same epoch,
/// signed more than `ALLOWED_CLOCK_SKEW_MS` before the join, stays admitted with effect,
/// but is neither listed nor counted unread, while the owner reads all. The
/// kick's rotation waits for the send path, so the message before the join is
/// in the epoch after the rotation.
#[test]
fn a_member_joining_under_from_grant_reads_only_from_its_join() {
    let owner = TestAccount::create("s35-from-owner");
    let bob = TestAccount::create("s35-from-bob");
    let dave = TestAccount::create("s35-from-dave");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    register_all(&[&owner, &bob, &dave], room_id);
    let owner_rooms = owner.app.scoped_rooms();
    let replaced = current_epoch(&owner, room_id, channel_id);
    send(&owner, room_id, channel_id, "before the rotation", 2_000);
    owner_rooms
        .kick_member(owner.device(), room_id, bob.account_id(), 2_100)
        .expect("owner kicks bob");
    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        replaced,
        "a kick inside the window leaves its rotation to the send path"
    );
    let before_join = send(&owner, room_id, channel_id, "before the join", 2_200);
    let current = current_epoch(&owner, room_id, channel_id);
    assert_ne!(
        current, replaced,
        "the send after the kick opens the next epoch"
    );
    owner_rooms
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::FROM_GRANT,
            2_300,
        )
        .expect("owner shows new members only what follows their join");
    assert_eq!(
        owner_rooms
            .history_policy(room_id)
            .expect("read the policy"),
        RoomHistoryEntitlement::FROM_GRANT
    );

    let joined = join_through(&owner, &dave, room_id, 400_000);
    send(&owner, room_id, channel_id, "after the join", 400_100);
    let state = space_state(&owner, room_id);
    assert_eq!(
        state.join_history(joined),
        Some(RoomHistoryEntitlement::FROM_GRANT)
    );
    assert!(sealed_accounts(&owner, &state, current).contains(&dave.account_id()));
    assert!(
        !sealed_accounts(&owner, &state, replaced).contains(&dave.account_id()),
        "no epoch before the join reaches dave"
    );

    catch_up(&owner, &dave, room_id, channel_id);
    assert_eq!(
        readable_texts(&dave, room_id, channel_id),
        ["after the join"]
    );
    let dave_content = authoring::fetch_channel_content_state(&dave.app, room_id, channel_id)
        .expect("fold dave's channel content");
    assert!(
        dave_content.is_effective(before_join),
        "effect={:?}, rejected={:?}",
        dave_content.ineffective_reason(before_join),
        dave_content.rejection_reason(before_join)
    );
    let dave_rooms = dave.app.scoped_rooms();
    let listed = dave_rooms.channels(room_id).expect("list dave's channels");
    let general = listed
        .iter()
        .find(|summary| summary.channel_id == channel_id)
        .expect("dave lists the channel");
    assert_eq!(general.unread_count, 1, "only the message after the join");
    let expected = ["before the rotation", "before the join", "after the join"];
    assert_eq!(readable_texts(&owner, room_id, channel_id), expected);
}

/// HUNT-sync-3/4: a `FROM_GRANT` reader is shown content from its anchor's floor on -- the
/// anchor's signed time less `ALLOWED_CLOCK_SKEW_MS` -- and nothing a millisecond below it.
#[test]
fn a_signed_anchor_excludes_the_millisecond_below_its_floor_on_each_read_path() {
    let owner = TestAccount::create("history-anchor-owner");
    let member = TestAccount::create("history-anchor-member");
    let (room, channel) = room_with_members(&owner, &[], 1_000);
    register_all(&[&owner, &member], room);
    let rooms = owner.app.scoped_rooms();
    rooms
        .set_history_policy(
            owner.device(),
            room,
            RoomHistoryEntitlement::FROM_GRANT,
            2_000,
        )
        .unwrap();
    let before = send(&owner, room, channel, "preanchor", 100_019);
    let view = rooms
        .scoped_message_view(owner.device(), room, channel, before)
        .unwrap()
        .unwrap();
    rooms
        .pin_message(owner.device(), room, channel, view.message_id, 100_019)
        .unwrap();
    assert_eq!(
        rooms
            .search_messages(owner.device(), room, channel, "preanchor", None, 20)
            .unwrap()
            .results
            .len(),
        1
    );
    let joined = join_through(&owner, &member, room, 400_000);
    send(&owner, room, channel, "postanchor", 400_200);
    catch_up(&owner, &member, room, channel);
    let state = space_state(&member, room);
    assert_eq!(
        state.channel_history(member.account_id(), channel),
        Some(hub_room::ScopedChannelHistory::FromAnchor(
            hub_room::ScopedHistoryAnchor {
                created_at_ms: 400_020,
                operation_id: joined,
            }
        ))
    );
    assert_eq!(
        index::history_position_time(owner.app.store(), before).unwrap(),
        Some(100_019)
    );
    let reader = member.app.scoped_rooms();
    assert_eq!(readable_texts(&member, room, channel), ["postanchor"]);
    assert!(
        reader
            .scoped_message_view(member.device(), room, channel, before)
            .unwrap()
            .is_none()
    );
    assert!(
        reader
            .messages_around(member.device(), room, channel, before, 20)
            .unwrap()
            .is_none()
    );
    assert!(
        reader
            .search_messages(member.device(), room, channel, "preanchor", None, 20)
            .unwrap()
            .results
            .is_empty()
    );
    assert!(
        reader
            .pinned_messages(member.device(), room, channel, None)
            .unwrap()
            .messages
            .is_empty()
    );
}

/// A private channel's grant decides its grantee's history there: bob,
/// granted `FROM_GRANT`, is shown only what follows his grant (less the
/// clock-skew margin), while carol,
/// granted `ALL_RETAINED`, reads the message sent before both grants too.
#[test]
fn a_private_channel_grant_decides_whether_earlier_messages_show() {
    let owner = TestAccount::create("s35-grant-owner");
    let bob = TestAccount::create("s35-grant-bob");
    let carol = TestAccount::create("s35-grant-carol");
    let (room_id, _) = room_with_members(&owner, &[&bob, &carol], 1_000);
    let owner_rooms = owner.app.scoped_rooms();
    let staff = owner_rooms
        .create_channel_with_access(owner.device(), room_id, "staff", &[], 2_000)
        .expect("create a private channel");
    send(&owner, room_id, staff, "before the grants", 2_100);
    let state = space_state(&owner, room_id);
    for (member, history, now_ms) in [
        (&bob, RoomHistoryEntitlement::FROM_GRANT, 400_000),
        (&carol, RoomHistoryEntitlement::ALL_RETAINED, 400_100),
    ] {
        let membership_operation_id = state
            .membership(member.account_id())
            .expect("the grantee is a member");
        owner_rooms
            .grant_channel_access_with_history(
                owner.device(),
                room_id,
                staff,
                RoomChannelAccessGrantee::Member {
                    account_id: member.account_id(),
                    membership_operation_id,
                },
                RoomChannelAccessMode::READ_WRITE,
                Some(history),
                now_ms,
            )
            .expect("grant the private channel");
    }
    send(&owner, room_id, staff, "after the grants", 400_200);

    for member in [&bob, &carol] {
        catch_up(&owner, member, room_id, staff);
    }
    assert_eq!(readable_texts(&bob, room_id, staff), ["after the grants"]);
    let expected = ["before the grants", "after the grants"];
    assert_eq!(readable_texts(&carol, room_id, staff), expected);
}

/// A join's issuer that cannot open an epoch the new member is entitled to
/// leaves it to a `manage_channels` holder: carol, who joined under
/// `FROM_GRANT` after a rotation and may invite through a role, lets dave
/// join once the default is back, and seals him the current epoch alone;
/// the owner's next send in the channel seals him the replaced one, and dave
/// reads both epochs' messages. The kick's rotation waits for the send path,
/// so the owner's message after it opens the current epoch.
#[test]
fn an_epoch_the_issuer_cannot_open_is_sealed_by_a_channel_managers_next_send() {
    let owner = TestAccount::create("s35-reseal-owner");
    let bob = TestAccount::create("s35-reseal-bob");
    let carol = TestAccount::create("s35-reseal-carol");
    let dave = TestAccount::create("s35-reseal-dave");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    register_all(&[&owner, &bob, &carol, &dave], room_id);
    let owner_rooms = owner.app.scoped_rooms();
    let replaced = current_epoch(&owner, room_id, channel_id);
    send(&owner, room_id, channel_id, "first epoch", 2_000);
    owner_rooms
        .kick_member(owner.device(), room_id, bob.account_id(), 2_100)
        .expect("owner kicks bob");
    assert_eq!(
        current_epoch(&owner, room_id, channel_id),
        replaced,
        "a kick inside the window leaves its rotation to the send path"
    );
    send(&owner, room_id, channel_id, "second epoch", 2_150);
    let current = current_epoch(&owner, room_id, channel_id);
    assert_ne!(
        current, replaced,
        "the send after the kick opens the next epoch"
    );

    owner_rooms
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::FROM_GRANT,
            2_200,
        )
        .expect("owner shows new members only what follows their join");
    join_through(&owner, &carol, room_id, 2_300);
    owner_rooms
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::ALL_RETAINED,
            2_400,
        )
        .expect("owner shows new members every retained history again");
    let inviters = owner_rooms
        .define_role(
            owner.device(),
            room_id,
            "Inviters",
            RoomPermissions::INVITE,
            Default::default(),
            2_410,
        )
        .expect("define the inviters' role");
    owner_rooms
        .assign_role(owner.device(), room_id, inviters, carol.account_id(), 2_420)
        .expect("carol may invite");
    catch_up(&owner, &carol, room_id, channel_id);
    let carol_state = space_state(&carol, room_id);
    assert!(sealed_accounts(&carol, &carol_state, current).contains(&carol.account_id()));
    assert!(!sealed_accounts(&carol, &carol_state, replaced).contains(&carol.account_id()));

    let joined = join_through(&carol, &dave, room_id, 3_000);
    let carol_state = space_state(&carol, room_id);
    assert_eq!(
        carol_state.join_history(joined),
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    assert!(sealed_accounts(&carol, &carol_state, current).contains(&dave.account_id()));
    assert!(
        !sealed_accounts(&carol, &carol_state, replaced).contains(&dave.account_id()),
        "carol cannot open the replaced epoch"
    );

    catch_up(&carol, &owner, room_id, channel_id);
    send(&owner, room_id, channel_id, "third epoch", 3_100);
    let owner_state = space_state(&owner, room_id);
    assert!(
        sealed_accounts(&owner, &owner_state, replaced).contains(&dave.account_id()),
        "the owner's send seals dave the replaced epoch"
    );

    catch_up(&owner, &dave, room_id, channel_id);
    let expected = ["first epoch", "second epoch", "third epoch"];
    assert_eq!(readable_texts(&dave, room_id, channel_id), expected);
}

/// HUNT-sync-3: a `FROM_GRANT` joiner whose clock runs a few minutes ahead -- inside
/// `ALLOWED_CLOCK_SKEW_MS`, so its acceptance is admitted at once -- anchors its history at its
/// own signed acceptance time. Every message the Space's honest clocks stamp in the minutes
/// after the join (the "welcome!" replies) then sits below the anchor, and the joiner never
/// lists it, although it was written after the join was admitted and sealed.
#[test]
fn hunt_sync_a_from_grant_joiner_with_a_fast_clock_misses_messages_sent_after_its_join() {
    let owner = TestAccount::create("hunt-skew-owner");
    let bob = TestAccount::create("hunt-skew-bob");
    let dave = TestAccount::create("hunt-skew-dave");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    register_all(&[&owner, &bob, &dave], room_id);
    let owner_rooms = owner.app.scoped_rooms();
    owner_rooms
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::FROM_GRANT,
            2_000,
        )
        .expect("owner shows new members only what follows their join");
    // Dave's clock runs four minutes ahead of the others: inside the allowed skew.
    let skew_ms = 4 * 60 * 1_000;
    assert!(skew_ms < hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    let ticket = owner_rooms
        .invite(owner.device(), room_id, dave.account_id(), 3_000)
        .expect("invite dave");
    import_scope(&owner, &dave, room_id, authoring::space_scope(room_id));
    let dave_rooms = dave.app.scoped_rooms();
    let request = dave_rooms
        .request_join(dave.device(), &ticket, 3_010 + skew_ms)
        .expect("build join request");
    let acceptance = dave_rooms
        .accept_join(dave.device(), &ticket, request, 3_020 + skew_ms)
        .expect("dave accepts the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner_rooms
        .import_operations(room_id, vec![acceptance], Vec::new())
        .expect("the owner imports the acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    owner_rooms
        .seal_open_channels(owner.device(), room_id, dave.account_id(), 3_030)
        .expect("the owner seals dave the open channel");
    // After the join is admitted and sealed, bob (an honest clock) welcomes dave.
    catch_up(&owner, &bob, room_id, channel_id);
    send(&bob, room_id, channel_id, "welcome dave", 4_000);
    catch_up(&bob, &owner, room_id, channel_id);
    catch_up(&owner, &dave, room_id, channel_id);
    assert_eq!(
        readable_texts(&dave, room_id, channel_id),
        ["welcome dave"],
        "a message written after dave's join was admitted must reach dave"
    );
}

/// HUNT-sync-4: the same anchor, seen from a writer whose clock runs a minute behind: its reply,
/// written after it caught up on the join and the seal, is signed below the joiner's anchor and
/// never reaches the joiner.
#[test]
fn hunt_sync_a_slow_writer_reply_after_a_from_grant_join_never_reaches_the_joiner() {
    let owner = TestAccount::create("hunt-slow-owner");
    let bob = TestAccount::create("hunt-slow-bob");
    let dave = TestAccount::create("hunt-slow-dave");
    let (room_id, channel_id) = room_with_members(&owner, &[&bob], 1_000);
    register_all(&[&owner, &bob, &dave], room_id);
    owner
        .app
        .scoped_rooms()
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::FROM_GRANT,
            2_000,
        )
        .expect("owner shows new members only what follows their join");
    join_through(&owner, &dave, room_id, 100_000);
    // Bob catches up on the join and the seal, then replies; his clock is a minute behind.
    catch_up(&owner, &bob, room_id, channel_id);
    send(&bob, room_id, channel_id, "welcome dave", 100_040 - 60_000);
    catch_up(&bob, &owner, room_id, channel_id);
    catch_up(&owner, &dave, room_id, channel_id);
    assert_eq!(
        readable_texts(&dave, room_id, channel_id),
        ["welcome dave"],
        "a reply written after bob saw dave's join must reach dave"
    );
}
