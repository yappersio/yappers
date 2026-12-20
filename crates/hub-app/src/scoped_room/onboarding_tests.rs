//! In-process tests of Space onboarding (docs/design/space-onboarding.md)
//! on [`super::ScopedRoomUseCases`]: the gate on both join paths (invite and
//! approval), existing members untouched, "ask everyone again", turning it
//! off, rejoining, offline acceptance in either arrival order, self-assigned
//! roles and the exemptions.
//!
//! The fixture is copied from `member_moderation_tests.rs`, per the
//! convention of copying rather than sharing helpers across sibling test
//! modules. Nothing reads the system clock.

use std::sync::Arc;

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        RoomChannelAccessGrantee, RoomChannelAccessMode, RoomRoleAssignedAction,
        RoomScopedControlAction, RoomScopedJoinPolicy,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_room::ScopedRejectReason;
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

use super::{
    ScopedEndpointHint, ScopedJoinLinkCreateError, ScopedJoinLinkOptions, ScopedMessageContent,
    ScopedMessagePageRequest, ScopedOnboardingDraft, ScopedOnboardingOption,
    ScopedOnboardingQuestion, ScopedRoleLook, ScopedRoomError, ScopedSendPace, authoring,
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

fn draft(enabled: bool) -> ScopedOnboardingDraft {
    ScopedOnboardingDraft {
        enabled,
        welcome: "Welcome, traveller.".to_owned(),
        rules: vec!["Be kind.".to_owned(), "No spoilers.".to_owned()],
        questions: Vec::new(),
        ask_everyone_again: false,
    }
}

fn set(owner: &TestAccount, room_id: RoomId, draft: &ScopedOnboardingDraft, at_ms: u64) {
    owner
        .app
        .scoped_rooms()
        .set_onboarding(owner.device(), room_id, draft, at_ms)
        .expect("owner saves the onboarding");
}

fn pending(account: &TestAccount, room_id: RoomId, at_ms: u64) -> bool {
    account
        .app
        .scoped_rooms()
        .onboarding_status(room_id, at_ms)
        .expect("read the onboarding status")
        .pending
}

fn required_version(account: &TestAccount, room_id: RoomId) -> u32 {
    account
        .app
        .scoped_rooms()
        .onboarding_status(room_id, u64::MAX / 2)
        .unwrap()
        .onboarding
        .expect("an onboarding is set")
        .required_version
}

/// For each question of `room_id`'s onboarding, the indexes of the options
/// giving one of `roles`.
fn answers_for(account: &TestAccount, room_id: RoomId, roles: &[RoomOperationId]) -> Vec<Vec<u16>> {
    account
        .app
        .scoped_rooms()
        .onboarding_status(room_id, u64::MAX / 2)
        .unwrap()
        .onboarding
        .expect("an onboarding is set")
        .questions
        .iter()
        .map(|question| {
            question
                .options
                .iter()
                .enumerate()
                .filter(|(_, option)| option.role_ids.iter().any(|role| roles.contains(role)))
                .map(|(index, _)| u16::try_from(index).unwrap())
                .collect()
        })
        .collect()
}

fn accept(member: &TestAccount, room_id: RoomId, roles: &[RoomOperationId], at_ms: u64) {
    let version = required_version(member, room_id);
    let answers = answers_for(member, room_id, roles);
    member
        .app
        .scoped_rooms()
        .accept_onboarding(member.device(), room_id, version, &answers, at_ms)
        .expect("member accepts the onboarding");
}

/// A modified client posts while held.
fn send_anyway(
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    text: &str,
    at_ms: u64,
) {
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    member.send(room_id, channel_id, text, at_ms);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
}

/// Grants `member` the channel and syncs it in, after `join`.
fn admit_to_channel(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    acceptance: &SignedRoomScopedOperation,
    at_ms: u64,
) {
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
            at_ms,
        )
        .expect("grant channel access");
    sync_governance(owner, member, room_id, channel_id);
    let owner_lane = lane_of(owner, room_id, channel_id, owner.account_id());
    import_scope(owner, member, room_id, owner_lane);
}

fn role(
    owner: &TestAccount,
    room_id: RoomId,
    name: &str,
    bits: RoomPermissions,
    at_ms: u64,
) -> RoomOperationId {
    owner
        .app
        .scoped_rooms()
        .define_role(
            owner.device(),
            room_id,
            name,
            bits,
            ScopedRoleLook::default(),
            at_ms,
        )
        .expect("define a role")
}

const ON_AT: u64 = 10_000_000;
/// One step of the tests' clock: ten steps lie further apart than the
/// allowed clock skew, so records ten steps apart are ordered by it.
const STEP: u64 = 40_000;
const _: () = assert!(10 * STEP > hub_core::limits::ALLOWED_CLOCK_SKEW_MS);

/// Turning onboarding on never holds a member who joined before it; a
/// member who joins after it through an invite is held -- its honest client
/// refuses to post, react or vote, and what a modified client posts has no
/// effect on any device -- until it accepts, after which it posts. What it
/// signed while held stays hidden.
#[test]
fn a_member_joining_after_onboarding_is_on_is_held_until_it_accepts() {
    let owner = TestAccount::create("ob-invite-owner");
    let early = TestAccount::create("ob-invite-early");
    let late = TestAccount::create("ob-invite-late");
    let (room_id, channel_id) = room_with_members(&owner, &[&early], 1_000);
    register_all(room_id, &[&owner, &early, &late]);
    assert!(!pending(&early, room_id, 2_000), "no onboarding, no gate");

    set(&owner, room_id, &draft(true), ON_AT);
    sync_governance(&owner, &early, room_id, channel_id);
    assert!(
        !pending(&early, room_id, ON_AT + 10 * STEP),
        "existing members are never held"
    );
    early.send(room_id, channel_id, "early", ON_AT + 20 * STEP);

    let acceptance = join(&owner, &late, room_id, ON_AT + 100 * STEP);
    admit_to_channel(
        &owner,
        &late,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 200 * STEP,
    );
    assert!(pending(&late, room_id, ON_AT + 300 * STEP));
    assert!(matches!(
        late.app.scoped_rooms().send_text(
            late.device(),
            room_id,
            channel_id,
            "refused",
            ON_AT + 300 * STEP
        ),
        Err(ScopedRoomError::SendPaced {
            pace: ScopedSendPace::OnboardingPending,
            ..
        })
    ));
    let state = governance::state(&late.app, room_id).unwrap();
    assert_eq!(
        super::member_moderation::timed_out_until(&state, late.account_id(), ON_AT + 300 * STEP),
        Some(u64::MAX),
        "reactions, votes, voice and app writes are refused while held"
    );
    send_anyway(&late, room_id, channel_id, "while held", ON_AT + 400 * STEP);

    accept(&late, room_id, &[], ON_AT + 500 * STEP);
    assert!(!pending(&late, room_id, ON_AT + 600 * STEP));
    late.send(room_id, channel_id, "after", ON_AT + 600 * STEP);

    let early_lane = lane_of(&early, room_id, channel_id, early.account_id());
    let late_lane = lane_of(&late, room_id, channel_id, late.account_id());
    import_scope(&early, &owner, room_id, early_lane);
    import_scope(&late, &owner, room_id, late_lane);
    // The owner holds the content before the acceptance.
    assert_eq!(owner.texts(room_id, channel_id), texts(&["early"]));
    import_scope(&late, &owner, room_id, authoring::space_scope(room_id));
    assert_eq!(owner.texts(room_id, channel_id), texts(&["early", "after"]));
    // The member's own device hides what it signed while held, too.
    import_scope(&early, &late, room_id, early_lane);
    assert_eq!(late.texts(room_id, channel_id), texts(&["early", "after"]));
}

/// The approval path: a request, an approval minting the invite, then the
/// join -- the joiner is held the same way and accepts after the approval.
#[test]
fn a_member_joining_through_approval_is_held_until_it_accepts() {
    let owner = TestAccount::create("ob-approval-owner");
    let member = TestAccount::create("ob-approval-member");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            2_000,
        )
        .unwrap();
    set(&owner, room_id, &draft(true), ON_AT);
    owner
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            member.account_id(),
            None,
            None,
            &super::join_request::test_link(),
            ON_AT + 10 * STEP,
        )
        .unwrap();
    let ticket = owner
        .app
        .scoped_rooms()
        .approve_join_request(
            owner.device(),
            room_id,
            member.account_id(),
            ON_AT + 20 * STEP,
        )
        .expect("owner approves the request");
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), &ticket, ON_AT + 30 * STEP)
        .unwrap();
    let acceptance = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), &ticket, request, ON_AT + 40 * STEP)
        .expect("member joins through the approved invite");
    owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![acceptance.clone()], Vec::new())
        .unwrap();
    admit_to_channel(
        &owner,
        &member,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 50 * STEP,
    );
    assert!(pending(&member, room_id, ON_AT + 60 * STEP));
    assert!(
        !pending(&owner, room_id, ON_AT + 60 * STEP),
        "the owner is never held"
    );
    send_anyway(&member, room_id, channel_id, "held", ON_AT + 70 * STEP);
    accept(&member, room_id, &[], ON_AT + 80 * STEP);
    member.send(room_id, channel_id, "accepted", ON_AT + 90 * STEP);
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["accepted"]));
}

/// An acceptance and a post signed offline arrive later, in either order,
/// and every device shows the post: the verdict reads signed times only.
#[test]
fn an_offline_acceptance_counts_in_either_arrival_order() {
    let owner = TestAccount::create("ob-offline-owner");
    let member = TestAccount::create("ob-offline-member");
    let reader = TestAccount::create("ob-offline-reader");
    let (room_id, channel_id) = room_with_members(&owner, &[&reader], 1_000);
    register_all(room_id, &[&owner, &member, &reader]);
    set(&owner, room_id, &draft(true), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    admit_to_channel(
        &owner,
        &member,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 200 * STEP,
    );
    sync_governance(&owner, &reader, room_id, channel_id);
    accept(&member, room_id, &[], ON_AT + 300 * STEP);
    member.send(room_id, channel_id, "offline", ON_AT + 400 * STEP);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    // The owner takes the acceptance first, the reader the post first.
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    import_scope(&member, &owner, room_id, lane);
    import_scope(&member, &reader, room_id, lane);
    assert!(reader.texts(room_id, channel_id).is_empty());
    import_scope(&member, &reader, room_id, authoring::space_scope(room_id));
    assert_eq!(owner.texts(room_id, channel_id), texts(&["offline"]));
    assert_eq!(reader.texts(room_id, channel_id), texts(&["offline"]));
}

/// "Ask everyone again" holds every member, an earlier one included, until
/// it accepts the new version; a plain edit asks nobody again.
#[test]
fn ask_everyone_again_holds_every_member_until_it_accepts_the_new_version() {
    let owner = TestAccount::create("ob-again-owner");
    let member = TestAccount::create("ob-again-member");
    let (room_id, channel_id) = room_with_members(&owner, &[&member], 1_000);
    set(&owner, room_id, &draft(true), ON_AT);
    let mut edit = draft(true);
    edit.rules.push("Stay in character.".to_owned());
    set(&owner, room_id, &edit, ON_AT + 10 * STEP);
    sync_governance(&owner, &member, room_id, channel_id);
    assert_eq!(required_version(&member, room_id), 1);
    assert!(
        !pending(&member, room_id, ON_AT + 20 * STEP),
        "an edit asks nobody again"
    );

    edit.ask_everyone_again = true;
    set(&owner, room_id, &edit, ON_AT + 30 * STEP);
    sync_governance(&owner, &member, room_id, channel_id);
    assert_eq!(required_version(&member, room_id), 2);
    assert!(pending(&member, room_id, ON_AT + 40 * STEP));
    assert!(
        !pending(&owner, room_id, ON_AT + 40 * STEP),
        "the owner is exempt"
    );
    assert!(matches!(
        member.app.scoped_rooms().accept_onboarding(
            member.device(),
            room_id,
            1,
            &[],
            ON_AT + 50 * STEP
        ),
        Err(ScopedRoomError::OnboardingChanged)
    ));
    accept(&member, room_id, &[], ON_AT + 60 * STEP);
    assert!(!pending(&member, room_id, ON_AT + 70 * STEP));
}

/// Turning onboarding off lifts the gate for what is signed after it; what
/// was signed while it held stays hidden. Turned on again, it holds nobody
/// who joined while it was off.
#[test]
fn turning_onboarding_off_lifts_the_gate() {
    let owner = TestAccount::create("ob-off-owner");
    let member = TestAccount::create("ob-off-member");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    set(&owner, room_id, &draft(true), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    admit_to_channel(
        &owner,
        &member,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 200 * STEP,
    );
    send_anyway(&member, room_id, channel_id, "held", ON_AT + 300 * STEP);
    set(&owner, room_id, &draft(false), ON_AT + 400 * STEP);
    sync_governance(&owner, &member, room_id, channel_id);
    assert!(!pending(&member, room_id, ON_AT + 500 * STEP));
    member.send(room_id, channel_id, "free", ON_AT + 500 * STEP);
    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["free"]));
    set(&owner, room_id, &draft(true), ON_AT + 600 * STEP);
    sync_governance(&owner, &member, room_id, channel_id);
    assert!(!pending(&member, room_id, ON_AT + 700 * STEP));
}

/// A rejoin after a leave is a new membership, which onboards again.
#[test]
fn a_rejoin_onboards_again() {
    let owner = TestAccount::create("ob-rejoin-owner");
    let member = TestAccount::create("ob-rejoin-member");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    set(&owner, room_id, &draft(true), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    admit_to_channel(
        &owner,
        &member,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 200 * STEP,
    );
    accept(&member, room_id, &[], ON_AT + 300 * STEP);
    assert!(!pending(&member, room_id, ON_AT + 400 * STEP));
    member
        .app
        .scoped_rooms()
        .leave_space(member.device(), room_id, ON_AT + 500 * STEP)
        .expect("member leaves");
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    join(&owner, &member, room_id, ON_AT + 600 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    assert!(pending(&member, room_id, ON_AT + 700 * STEP));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.onboarding_pending(member.account_id(), ON_AT + 700 * STEP));
}

/// A member gives itself a role an answer offers and nothing else; a role
/// with more than taking part is never offered; an Admin is never held.
#[test]
fn self_assigned_roles_are_valid_only_when_offered() {
    let owner = TestAccount::create("ob-roles-owner");
    let member = TestAccount::create("ob-roles-member");
    let admin = TestAccount::create("ob-roles-admin");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member, &admin]);
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_000);
    let dwarf = role(&owner, room_id, "Dwarf", RoomPermissions::NONE, 2_010);
    let warden = role(&owner, room_id, "Warden", RoomPermissions::KICK, 2_020);
    let mut with_roles = draft(true);
    with_roles.questions = vec![ScopedOnboardingQuestion {
        title: "Choose your race".to_owned(),
        multiple: false,
        required: true,
        options: vec![
            ScopedOnboardingOption {
                label: "Elf".to_owned(),
                role_ids: vec![elf],
            },
            ScopedOnboardingOption {
                label: "Dwarf".to_owned(),
                role_ids: vec![dwarf],
            },
        ],
    }];
    let mut managing = with_roles.clone();
    managing.questions[0].options[1].role_ids = vec![warden];
    assert!(matches!(
        owner.app.scoped_rooms().set_onboarding(
            owner.device(),
            room_id,
            &managing,
            ON_AT - 10 * STEP
        ),
        Err(ScopedRoomError::OnboardingInvalid)
    ));
    set(&owner, room_id, &with_roles, ON_AT);

    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    admit_to_channel(
        &owner,
        &member,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 200 * STEP,
    );
    // The offer's structure: one answer to a single-choice question, a
    // required one answered, indexes in range and unique.
    for answers in [
        vec![vec![0, 1]],
        vec![vec![]],
        vec![vec![2]],
        vec![vec![0, 0]],
        vec![vec![0], vec![0]],
    ] {
        assert!(matches!(
            member.app.scoped_rooms().accept_onboarding(
                member.device(),
                room_id,
                1,
                &answers,
                ON_AT + 250 * STEP
            ),
            Err(ScopedRoomError::OnboardingInvalid)
        ));
    }
    accept(&member, room_id, &[elf], ON_AT + 300 * STEP);
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.member_roles(member.account_id()).contains(&elf));
    assert!(!state.onboarding_pending(member.account_id(), ON_AT + 400 * STEP));

    // A modified client gives itself a role no answer offers: no effect.
    let control = RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id: dwarf,
        subject_account_id: member.account_id(),
        subject_membership_operation_id: acceptance.unsigned.operation_id,
        ext: Default::default(),
    })
    .unwrap();
    // The offer is withdrawn first: the onboarding in force lists no role.
    let mut no_roles = with_roles.clone();
    no_roles.questions.clear();
    set(&owner, room_id, &no_roles, ON_AT + 450 * STEP);
    sync_governance(&owner, &member, room_id, channel_id);
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let forged = governance::sign(
        &member.app,
        member.device(),
        authoring::space_scope(room_id),
        &authority,
        &control,
        &[],
        ON_AT + 500 * STEP,
    );
    // Whether or not this device signs it, no device gives it effect.
    if let Ok(forged) = forged {
        let _ = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![forged], Vec::new());
    }
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(!state.member_roles(member.account_id()).contains(&dwarf));
    assert!(state.member_roles(member.account_id()).contains(&elf));

    // An Admin who joined after onboarding was on is never held.
    let admin_acceptance = join(&owner, &admin, room_id, ON_AT + 600 * STEP);
    admit_to_channel(
        &owner,
        &admin,
        room_id,
        channel_id,
        &admin_acceptance,
        ON_AT + 650 * STEP,
    );
    owner
        .app
        .scoped_rooms()
        .appoint_admin(
            owner.device(),
            room_id,
            admin.account_id(),
            ON_AT + 700 * STEP,
        )
        .expect("owner appoints the admin");
    sync_governance(&owner, &admin, room_id, channel_id);
    assert!(!pending(&admin, room_id, ON_AT + 800 * STEP));
    admin.send(room_id, channel_id, "admin", ON_AT + 800 * STEP);
    let lane = lane_of(&admin, room_id, channel_id, admin.account_id());
    import_scope(&admin, &owner, room_id, lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["admin"]));
}

/// Only `manage_space` saves the onboarding; a member's attempt is refused
/// and leaves no gate.
#[test]
fn only_manage_space_sets_the_onboarding() {
    let owner = TestAccount::create("ob-perm-owner");
    let member = TestAccount::create("ob-perm-member");
    let (room_id, _) = room_with_members(&owner, &[&member], 1_000);
    assert!(matches!(
        member
            .app
            .scoped_rooms()
            .set_onboarding(member.device(), room_id, &draft(true), ON_AT),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingPermissionDenied
        ))
    ));
    let status = member
        .app
        .scoped_rooms()
        .onboarding_status(room_id, ON_AT)
        .unwrap();
    assert!(status.onboarding.is_none() && !status.pending && !status.can_manage);
    assert!(
        owner
            .app
            .scoped_rooms()
            .onboarding_status(room_id, ON_AT)
            .unwrap()
            .can_manage
    );
    // Saving and turning off show in the moderation log.
    set(&owner, room_id, &draft(true), ON_AT + 10 * STEP);
    set(&owner, room_id, &draft(false), ON_AT + 20 * STEP);
    let actions: Vec<&str> = owner
        .app
        .scoped_rooms()
        .moderation_log(room_id, None)
        .unwrap()
        .rows
        .iter()
        .map(|row| row.action)
        .collect();
    assert!(actions.contains(&"onboarding_set"), "{actions:?}");
    assert!(actions.contains(&"onboarding_disabled"), "{actions:?}");
}

/// A bot's host accepts for it whenever it is held.
#[test]
fn a_bot_host_accepts_for_its_bot() {
    let owner = TestAccount::create("ob-bot-owner");
    let bot = TestAccount::create("ob-bot-bot");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &bot]);
    set(&owner, room_id, &draft(true), ON_AT);
    join(&owner, &bot, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &bot, room_id, authoring::space_scope(room_id));
    assert!(pending(&bot, room_id, ON_AT + 200 * STEP));
    let accepted = bot
        .app
        .scoped_rooms()
        .accept_onboarding_as_bot(bot.device(), room_id, ON_AT + 200 * STEP)
        .unwrap();
    assert!(accepted.is_some());
    assert!(!pending(&bot, room_id, ON_AT + 300 * STEP));
    assert_eq!(
        bot.app
            .scoped_rooms()
            .accept_onboarding_as_bot(bot.device(), room_id, ON_AT + 300 * STEP)
            .unwrap(),
        None
    );
}

/// A self-assigned role that opens a private channel: the member holds no
/// key of it, so a key holder's sweep, which every role assignment asks
/// for, seals the channel's current epoch to the member, who then reads it.
#[test]
fn a_self_assigned_role_opens_its_private_channel_through_the_sweep() {
    let owner = TestAccount::create("ob-seal-owner");
    let member = TestAccount::create("ob-seal-member");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_000);
    let grove = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "grove",
            &[(
                RoomChannelAccessGrantee::Role { role_id: elf },
                RoomChannelAccessMode::READ_WRITE,
            )],
            2_100,
        )
        .expect("create the elves' channel");
    owner.send(room_id, grove, "for elves", 2_200);
    let mut with_roles = draft(true);
    with_roles.questions = vec![ScopedOnboardingQuestion {
        title: "Choose your race".to_owned(),
        multiple: false,
        required: true,
        options: vec![ScopedOnboardingOption {
            label: "Elf".to_owned(),
            role_ids: vec![elf],
        }],
    }];
    set(&owner, room_id, &with_roles, ON_AT);
    join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    accept(&member, room_id, &[elf], ON_AT + 200 * STEP);
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.channel_access(member.account_id(), grove).is_some());

    let target = super::sweep::SweepTarget {
        channels: super::sweep::SweptChannels::Every,
        losses: None,
        accounts: Some(std::collections::BTreeSet::new()),
        seal_others: true,
    };
    owner
        .app
        .scoped_rooms()
        .sweep_channels(owner.device(), room_id, &target, ON_AT + 300 * STEP)
        .expect("the owner's device sweeps after the assignment");
    sync_governance(&owner, &member, room_id, grove);
    let owner_lane = lane_of(&owner, room_id, grove, owner.account_id());
    import_scope(&owner, &member, room_id, owner_lane);
    assert_eq!(member.texts(room_id, grove), texts(&["for elves"]));
}

/// Review 1: a post dated before "ask everyone again", written by a device
/// that already held it (its lane anchor holds the new version), is judged
/// by that version: the member is held until it accepts again, on every
/// device, whatever time the post claims.
#[test]
fn a_backdated_post_whose_anchor_holds_a_re_ask_stays_held() {
    let owner = TestAccount::create("ob-backdate-owner");
    let member = TestAccount::create("ob-backdate-member");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    set(&owner, room_id, &draft(true), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    admit_to_channel(
        &owner,
        &member,
        room_id,
        channel_id,
        &acceptance,
        ON_AT + 150 * STEP,
    );
    accept(&member, room_id, &[], ON_AT + 200 * STEP);
    member.send(room_id, channel_id, "accepted", ON_AT + 300 * STEP);
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));

    let mut again = draft(true);
    again.ask_everyone_again = true;
    set(&owner, room_id, &again, ON_AT + 1_000 * STEP);
    sync_governance(&owner, &member, room_id, channel_id);
    assert!(pending(&member, room_id, ON_AT + 1_000 * STEP));
    // A modified client signs a time before the re-ask, under an anchor
    // that holds it.
    send_anyway(
        &member,
        room_id,
        channel_id,
        "backdated",
        ON_AT + 900 * STEP,
    );

    let lane = lane_of(&member, room_id, channel_id, member.account_id());
    import_scope(&member, &owner, room_id, lane);
    assert_eq!(owner.texts(room_id, channel_id), texts(&["accepted"]));
}

/// The offer for `room_id` with one question giving `roles`, one option
/// each.
fn offering(roles: &[(&str, RoomOperationId)]) -> ScopedOnboardingDraft {
    let mut with_roles = draft(true);
    with_roles.questions = vec![ScopedOnboardingQuestion {
        title: "Choose your race".to_owned(),
        multiple: false,
        required: false,
        options: roles
            .iter()
            .map(|(label, role_id)| ScopedOnboardingOption {
                label: (*label).to_owned(),
                role_ids: vec![*role_id],
            })
            .collect(),
    }];
    with_roles
}

/// Review 2: a role the onboarding withdrew is never self-assigned through
/// a view that had not seen the withdrawal: a withdrawal concurrent with
/// the assignment refuses it, as a lagging kick voids a join it had not
/// seen. Its acceptance stands.
#[test]
fn a_withdrawn_role_is_refused_to_an_assignment_that_had_not_seen_the_withdrawal() {
    let owner = TestAccount::create("ob-withdraw-owner");
    let member = TestAccount::create("ob-withdraw-member");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_000);
    set(&owner, room_id, &offering(&[("Elf", elf)]), ON_AT);
    join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    // Offline: the member takes Elf; meanwhile the owner withdraws it.
    accept(&member, room_id, &[elf], ON_AT + 200 * STEP);
    let mut withdrawn = offering(&[("Elf", elf)]);
    withdrawn.questions.clear();
    set(&owner, room_id, &withdrawn, ON_AT + 1_000 * STEP);
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(!state.member_roles(member.account_id()).contains(&elf));
    assert!(!state.onboarding_pending(member.account_id(), ON_AT + 1_100 * STEP));
}

/// Review 3: a self-assignment counts only after its incarnation's
/// acceptance (in its batch or causal past).
#[test]
fn a_self_assignment_without_an_acceptance_has_no_effect() {
    let owner = TestAccount::create("ob-noaccept-owner");
    let member = TestAccount::create("ob-noaccept-member");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_000);
    set(&owner, room_id, &offering(&[("Elf", elf)]), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let control = RoomScopedControlAction::role_assigned(&RoomRoleAssignedAction {
        version: WireVersion::new(),
        role_id: elf,
        subject_account_id: member.account_id(),
        subject_membership_operation_id: acceptance.unsigned.operation_id,
        ext: Default::default(),
    })
    .unwrap();
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    if let Ok(forged) = governance::sign(
        &member.app,
        member.device(),
        authoring::space_scope(room_id),
        &authority,
        &control,
        &[],
        ON_AT + 200 * STEP,
    ) {
        let _ = owner
            .app
            .scoped_rooms()
            .import_operations(room_id, vec![forged], Vec::new());
    }
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(!state.member_roles(member.account_id()).contains(&elf));
}

/// Review 4: the client of a member the onboarding gate holds mints neither
/// an invite nor a join link. The refusal is the client's own: the rules
/// every device judges by are those of 0.0.2 and count both, as a modified
/// client's show here, so no verdict stands behind it. Once the member
/// accepts, the same client mints both.
#[test]
fn a_held_members_client_mints_no_invite_or_join_link() {
    let owner = TestAccount::create("ob-invite-held-owner");
    let member = TestAccount::create("ob-invite-held-member");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            owner.device(),
            room_id,
            RoomPermissions::VIEW_CHANNEL
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::INVITE),
            2_000,
        )
        .expect("everyone may invite");
    owner
        .app
        .scoped_rooms()
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, 3_000)
        .expect("join links admit");
    set(&owner, room_id, &draft(true), ON_AT);
    let joined = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    let space = authoring::space_scope(room_id);
    import_scope(&owner, &member, room_id, space);
    let held_at = ON_AT + 200 * STEP;
    assert!(pending(&member, room_id, held_at));
    let before = governance::state(&member.app, room_id).unwrap();
    assert_eq!(
        before.membership(member.account_id()),
        Some(joined.unsigned.operation_id)
    );
    assert!(
        before
            .permission_of(member.account_id())
            .unwrap()
            .contains(RoomPermissions::INVITE),
        "only the gate stands between the member and an invite"
    );

    let address = hub_net::endpoint_addr_from_id(member.identity.iroh_endpoint_id())
        .unwrap()
        .with_ip_addr(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            4_433,
        )));
    let hint = ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint");
    let invite = |target: AccountId, at_ms: u64| {
        member
            .app
            .scoped_rooms()
            .invite(member.device(), room_id, target, at_ms)
            .map(|ticket| ticket.invite_operation.unsigned.operation_id)
    };
    let link = |at_ms: u64| {
        let options = ScopedJoinLinkOptions {
            expires_in_ms: None,
            max_uses: None,
            requires_approval: false,
        };
        member
            .app
            .scoped_rooms()
            .create_join_link(member.device(), room_id, options, hint.clone(), at_ms)
            .map(|link| link.link_operation_id())
    };
    let signed = || {
        authoring::fetch_scope_operations(member.app.store(), space)
            .unwrap()
            .len()
    };
    let link_keys = || {
        member
            .app
            .store()
            .own_room_link_keys(room_id)
            .unwrap()
            .len()
    };

    // The honest client refuses both, and leaves nothing behind.
    let had = signed();
    let target = AccountId::from_bytes([0x5a; 32]);
    assert!(matches!(
        invite(target, held_at),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingPending
        ))
    ));
    assert!(matches!(
        link(held_at),
        Err(ScopedJoinLinkCreateError::Room(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingPending
        )))
    ));
    assert_eq!(signed(), had, "a refused client signs nothing");
    assert_eq!(link_keys(), 0, "nor keeps a link's key");

    // Without that check both are signed, and count on another device.
    let other_target = AccountId::from_bytes([0x5b; 32]);
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(true));
    let unchecked = (
        invite(other_target, held_at + STEP),
        link(held_at + 2 * STEP),
    );
    pacing::MODIFIED_CLIENT.with(|modified| modified.set(false));
    let unchecked_invite = unchecked.0.expect("a modified client signs the invite");
    let unchecked_link = unchecked.1.expect("a modified client signs the link");
    import_scope(&member, &owner, room_id, space);
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.onboarding_pending(member.account_id(), held_at + 3 * STEP));
    assert!(state.is_effective(unchecked_invite));
    assert!(state.is_effective(unchecked_link));
    assert_eq!(
        state
            .open_invites_to(other_target, held_at + 3 * STEP)
            .count(),
        1
    );

    // Accepting lifts the refusal.
    accept(&member, room_id, &[], held_at + 100 * STEP);
    let invited = invite(target, held_at + 110 * STEP).expect("an onboarded member invites");
    let linked = link(held_at + 120 * STEP).expect("an onboarded member creates a link");
    import_scope(&member, &owner, room_id, space);
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.is_effective(invited));
    assert!(state.is_effective(linked));
    assert_eq!(
        state.open_invites_to(target, held_at + 130 * STEP).count(),
        1
    );
}

/// The same in a group, whose invites the client signs on a path of their
/// own: a held member's client refuses one before it signs anything, and
/// signs it once the member accepted.
#[test]
fn a_held_group_members_client_mints_no_invite() {
    let owner = TestAccount::create("ob-group-held-owner");
    let member = TestAccount::create("ob-group-held-member");
    let room_id = owner
        .app
        .scoped_rooms()
        .create_group(owner.device(), "Friends", 1_000)
        .expect("create the group")
        .room_id;
    register_all(room_id, &[&owner, &member]);
    set(&owner, room_id, &draft(true), ON_AT);
    let space = authoring::space_scope(room_id);
    join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, space);
    let held_at = ON_AT + 200 * STEP;
    assert!(pending(&member, room_id, held_at));
    let state = governance::state(&member.app, room_id).unwrap();
    assert!(
        state
            .permission_of(member.account_id())
            .unwrap()
            .contains(RoomPermissions::INVITE),
        "only the gate stands between the member and an invite"
    );
    let target = AccountId::from_bytes([0x5c; 32]);
    let invite = |at_ms: u64| {
        member
            .app
            .scoped_rooms()
            .request_group_invite(member.device(), room_id, target, at_ms)
            .map(|ticket| ticket.invite_operation.unsigned.operation_id)
    };
    let signed = || {
        authoring::fetch_scope_operations(member.app.store(), space)
            .unwrap()
            .len()
    };

    let had = signed();
    assert!(matches!(
        invite(held_at),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingPending
        ))
    ));
    assert_eq!(signed(), had, "a refused client signs nothing");

    accept(&member, room_id, &[], held_at + 100 * STEP);
    let invited = invite(held_at + 110 * STEP).expect("an onboarded member invites");
    import_scope(&member, &owner, room_id, space);
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.is_effective(invited));
    assert_eq!(
        state.open_invites_to(target, held_at + 120 * STEP).count(),
        1
    );
}

/// Re-review 1: a held moderator (`invite` without `manage_space`) mints no
/// invite and approves no request while held -- the honest client refuses
/// -- and once it accepts, its invite takes effect on every device.
#[test]
fn a_held_moderator_invites_once_it_accepts() {
    let owner = TestAccount::create("ob-mod-owner");
    let moderator = TestAccount::create("ob-mod-moderator");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &moderator]);
    let inviter = role(&owner, room_id, "Greeter", RoomPermissions::INVITE, 2_000);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            3_000,
        )
        .unwrap();
    set(&owner, room_id, &draft(true), ON_AT);
    join(&owner, &moderator, room_id, ON_AT + 100 * STEP);
    owner
        .app
        .scoped_rooms()
        .assign_role(
            owner.device(),
            room_id,
            inviter,
            moderator.account_id(),
            ON_AT + 150 * STEP,
        )
        .expect("the owner makes the member a greeter");
    import_scope(&owner, &moderator, room_id, authoring::space_scope(room_id));
    assert!(pending(&moderator, room_id, ON_AT + 200 * STEP));
    let target = AccountId::from_bytes([0x6b; 32]);
    assert!(matches!(
        moderator.app.scoped_rooms().invite(
            moderator.device(),
            room_id,
            target,
            ON_AT + 200 * STEP
        ),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingPending
        ))
    ));
    // The approval path mints its invite the same way.
    moderator
        .app
        .scoped_rooms()
        .record_join_request(
            room_id,
            target,
            None,
            None,
            &super::join_request::test_link(),
            ON_AT + 210 * STEP,
        )
        .unwrap();
    assert!(
        matches!(
            moderator.app.scoped_rooms().approve_join_request(
                moderator.device(),
                room_id,
                target,
                ON_AT + 220 * STEP
            ),
            Err(super::ScopedJoinRequestError::Room(
                ScopedRoomError::Rejected(ScopedRejectReason::OnboardingPending)
            ))
        ),
        "a held moderator approves nothing"
    );

    accept(&moderator, room_id, &[], ON_AT + 300 * STEP);
    moderator
        .app
        .scoped_rooms()
        .invite(moderator.device(), room_id, target, ON_AT + 400 * STEP)
        .expect("an onboarded moderator invites");
    import_scope(&moderator, &owner, room_id, authoring::space_scope(room_id));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(state.open_invites_to(target, ON_AT + 500 * STEP).count(), 1);
}

/// Re-review 2: a modified client repeating its acceptance a thousand times
/// leaves one record: an acceptance naming no higher version than one in its
/// causal past is refused.
#[test]
fn repeated_acceptances_of_one_version_keep_one_record() {
    let owner = TestAccount::create("ob-repeat-owner");
    let member = TestAccount::create("ob-repeat-member");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    set(&owner, room_id, &draft(true), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    accept(&member, room_id, &[], ON_AT + 200 * STEP);
    let control = RoomScopedControlAction::onboarding_accepted(
        &hub_core::room_onboarding::RoomOnboardingAcceptedAction {
            version: WireVersion::new(),
            membership_operation_id: acceptance.unsigned.operation_id,
            accepted_version: 1,
            ext: Default::default(),
        },
    )
    .unwrap();
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let mut repeats: Vec<SignedRoomScopedOperation> = Vec::new();
    for index in 0..1_000_u64 {
        match governance::sign(
            &member.app,
            member.device(),
            authoring::space_scope(room_id),
            &authority,
            &control,
            &repeats,
            ON_AT + 300 * STEP + index,
        ) {
            Ok(operation) => repeats.push(operation),
            Err(_) => break,
        }
    }
    let mut all =
        authoring::fetch_scope_operations(member.app.store(), authoring::space_scope(room_id))
            .unwrap();
    all.extend(repeats);
    let _ = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, all, Vec::new());
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        state
            .moderation()
            .onboarding_acceptances(acceptance.unsigned.operation_id)
            .len(),
        1
    );
}

/// Hostile audit of land/c2: a `manage_space` holder without `manage_roles`
/// and `manage_channels` cannot offer a role that carries a private
/// channel's access grant: offering a role is granting it, so the
/// onboarding's author needs every bit the role carries, its access grants
/// included. The owner, who holds them, still offers it.
#[test]
fn offering_a_role_needs_every_bit_and_access_grant_it_carries() {
    let owner = TestAccount::create("ob-offer-owner");
    let manager = TestAccount::create("ob-offer-manager");
    let (room_id, channel_id) = room_with_members(&owner, &[&manager], 1_000);
    let keeper = role(
        &owner,
        room_id,
        "Keeper",
        RoomPermissions::MANAGE_SPACE,
        2_000,
    );
    owner
        .app
        .scoped_rooms()
        .assign_role(owner.device(), room_id, keeper, manager.account_id(), 2_010)
        .expect("the owner makes the manager a Keeper");
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_020);
    let vault = owner
        .app
        .scoped_rooms()
        .create_channel_with_access(
            owner.device(),
            room_id,
            "vault",
            &[(
                RoomChannelAccessGrantee::Role { role_id: elf },
                RoomChannelAccessMode::READ_WRITE,
            )],
            2_100,
        )
        .expect("create the elves' private channel");
    sync_governance(&owner, &manager, room_id, channel_id);
    sync_governance(&owner, &manager, room_id, vault);
    let offered = manager.app.scoped_rooms().set_onboarding(
        manager.device(),
        room_id,
        &offering(&[("Elf", elf)]),
        ON_AT,
    );
    assert!(offered.is_err(), "{offered:?}");
    import_scope(&manager, &owner, room_id, authoring::space_scope(room_id));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.onboarding().is_none());
    set(
        &owner,
        room_id,
        &offering(&[("Elf", elf)]),
        ON_AT + 10 * STEP,
    );
}

/// Hostile audit of land/c2, review M1: a self-assignable role never carries
/// an override beyond taking part. An override widening a role the
/// onboarding in force offers is refused, so a self-assignment keeps only
/// taking part; one within taking part stands. The other way round, a role
/// already carrying a wider override cannot be offered.
#[test]
fn a_self_assignable_role_never_carries_a_wider_override() {
    let owner = TestAccount::create("ob-override-owner");
    let member = TestAccount::create("ob-override-member");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_000);
    let dwarf = role(&owner, room_id, "Dwarf", RoomPermissions::NONE, 2_010);
    let target = |role_id| hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
        role_id,
    };
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room_id,
            channel_id,
            target(dwarf),
            RoomPermissions::PIN_MESSAGES,
            RoomPermissions::NONE,
            2_020,
        )
        .expect("dwarves pin in general while no onboarding offers them");
    assert!(
        owner
            .app
            .scoped_rooms()
            .set_onboarding(
                owner.device(),
                room_id,
                &offering(&[("Dwarf", dwarf)]),
                ON_AT - 10 * STEP
            )
            .is_err(),
        "a role carrying a wider override is never offered"
    );
    set(&owner, room_id, &offering(&[("Elf", elf)]), ON_AT);
    let widened = owner.app.scoped_rooms().set_channel_permission_override(
        owner.device(),
        room_id,
        channel_id,
        target(elf),
        RoomPermissions::PIN_MESSAGES,
        RoomPermissions::NONE,
        ON_AT + 10 * STEP,
    );
    assert!(
        matches!(
            widened,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::OnboardingSelfRoleTooWide
            ))
        ),
        "{widened:?}"
    );
    owner
        .app
        .scoped_rooms()
        .set_channel_permission_override(
            owner.device(),
            room_id,
            channel_id,
            target(elf),
            RoomPermissions::ADD_REACTIONS,
            RoomPermissions::NONE,
            ON_AT + 20 * STEP,
        )
        .expect("an override within taking part stands");
    join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    accept(&member, room_id, &[elf], ON_AT + 200 * STEP);
    import_scope(&member, &owner, room_id, authoring::space_scope(room_id));
    let state = governance::state(&owner.app, room_id).unwrap();
    assert!(state.member_roles(member.account_id()).contains(&elf));
}

/// Hostile audit of land/c2: acceptances are latest-state. One naming a
/// version no onboarding in force asks has no effect (an honest client
/// refuses to write it), so a modified client climbing the version on every
/// record leaves one acceptance, whatever it signs.
#[test]
fn acceptances_beyond_the_required_version_leave_one_record() {
    let owner = TestAccount::create("ob-climb-owner");
    let member = TestAccount::create("ob-climb-member");
    let (room_id, _) = room_with_members(&owner, &[], 1_000);
    register_all(room_id, &[&owner, &member]);
    set(&owner, room_id, &draft(true), ON_AT);
    let acceptance = join(&owner, &member, room_id, ON_AT + 100 * STEP);
    import_scope(&owner, &member, room_id, authoring::space_scope(room_id));
    let ahead = required_version(&member, room_id) + 1;
    assert!(matches!(
        member.app.scoped_rooms().accept_onboarding(
            member.device(),
            room_id,
            ahead,
            &[],
            ON_AT + 150 * STEP
        ),
        Err(ScopedRoomError::OnboardingChanged)
    ));
    accept(&member, room_id, &[], ON_AT + 200 * STEP);
    let authority = member
        .app
        .scoped_rooms()
        .local_account_authority(room_id)
        .unwrap();
    let mut climbing: Vec<SignedRoomScopedOperation> = Vec::new();
    for version in 2..200_u32 {
        let control = RoomScopedControlAction::onboarding_accepted(
            &hub_core::room_onboarding::RoomOnboardingAcceptedAction {
                version: WireVersion::new(),
                membership_operation_id: acceptance.unsigned.operation_id,
                accepted_version: version,
                ext: Default::default(),
            },
        )
        .unwrap();
        match governance::sign(
            &member.app,
            member.device(),
            authoring::space_scope(room_id),
            &authority,
            &control,
            &climbing,
            ON_AT + 300 * STEP + u64::from(version),
        ) {
            Ok(operation) => climbing.push(operation),
            Err(_) => break,
        }
    }
    let mut all =
        authoring::fetch_scope_operations(member.app.store(), authoring::space_scope(room_id))
            .unwrap();
    all.extend(climbing);
    let _ = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, all, Vec::new());
    let state = governance::state(&owner.app, room_id).unwrap();
    assert_eq!(
        state
            .moderation()
            .onboarding_acceptances(acceptance.unsigned.operation_id)
            .len(),
        1
    );
    assert!(!state.onboarding_pending(member.account_id(), ON_AT + 1_000 * STEP));
}

/// Review MAJOR 3 (land/c2, M1): an override that would let a role the onboarding offers do
/// more than take part has no effect anywhere, so the client refuses it before signing, with a
/// typed reason the UI words as "remove the role from onboarding first"; one within taking
/// part, and the same wide override of a role not offered, are signed.
#[test]
fn a_wide_override_of_an_offered_role_is_refused_before_signing() {
    let owner = TestAccount::create("ob-wide-override-owner");
    let (room_id, channel_id) = room_with_members(&owner, &[], 1_000);
    let elf = role(&owner, room_id, "Elf", RoomPermissions::NONE, 2_000);
    let dwarf = role(&owner, room_id, "Dwarf", RoomPermissions::NONE, 2_100);
    set(&owner, room_id, &offering(&[("Elf", elf)]), ON_AT);
    let target = |role_id| hub_core::room_permission_controls::RoomPermissionOverrideTarget::Role {
        role_id,
    };
    let override_of = |role_id, allow, at_ms| {
        owner.app.scoped_rooms().set_channel_permission_override(
            owner.device(),
            room_id,
            channel_id,
            target(role_id),
            allow,
            RoomPermissions::NONE,
            at_ms,
        )
    };
    assert!(matches!(
        override_of(elf, RoomPermissions::PIN_MESSAGES, ON_AT + STEP),
        Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingSelfRoleTooWide
        ))
    ));
    override_of(elf, RoomPermissions::ADD_REACTIONS, ON_AT + 2 * STEP)
        .expect("an override within taking part is signed");
    override_of(dwarf, RoomPermissions::PIN_MESSAGES, ON_AT + 3 * STEP)
        .expect("a role the onboarding does not offer may be widened");
}
