//! "Add a bot" against a real room's governance, as the bot reads it on its
//! own synced copy after joining with the requester's invite: an admin's
//! request verifies, the same admin once demoted is refused, forged and
//! mismatched requests are refused before any join, and a group takes its
//! members' add-member right the same way.

use std::sync::Arc;

use hub_core::{
    bot_add::{BotAddMode, BotAddOutcome, BotAddRequest, BotAddRequestUnsigned},
    ids::{AccountId, IrohEndpointId, RoomId},
    room_permissions::RoomPermissions,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_store::LocalIdentity;

use crate::{HubApp, InitialVaultProtector, ScopedInviteLink, UnlockedLocalDevice};

use super::{ScopedEndpointHint, ScopedInviteTicket, authoring};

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

fn hint() -> ScopedEndpointHint {
    let address = hub_net::endpoint_addr_from_id(IrohEndpointId::from_bytes([9; 32]))
        .expect("an endpoint id")
        .with_ip_addr(std::net::SocketAddr::from((
            std::net::Ipv4Addr::LOCALHOST,
            4_433,
        )));
    ScopedEndpointHint::from_endpoint_addr(&address).expect("a loopback hint")
}

fn import_space(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    let operations =
        authoring::fetch_scope_operations(from.app.store(), authoring::space_scope(room_id))
            .expect("read the source scope");
    let report = to
        .app
        .scoped_rooms()
        .admit_batch(room_id, operations, Vec::new())
        .expect("admit the batch");
    assert!(report.rejected.is_empty(), "{report:?}");
}

fn new_room(owner: &TestAccount, accounts: &[&TestAccount], at_ms: u64, group: bool) -> RoomId {
    let room_id = if group {
        owner
            .app
            .scoped_rooms()
            .create_group(owner.device(), "Group", at_ms)
            .expect("create group")
            .room_id
    } else {
        owner
            .app
            .scoped_rooms()
            .create_space(owner.device(), "Space", at_ms)
            .expect("create space")
            .room_id
    };
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(accounts.iter().copied());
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
    room_id
}

/// Copies `room_id`'s whole scope from `from` into `to`.
fn sync(from: &TestAccount, to: &TestAccount, room_id: RoomId) {
    import_space(from, to, room_id);
}

/// `member` joins with `ticket`, which `issuer` made; `owner` admits the
/// acceptance and the member ends with the owner's copy.
fn join_with(
    owner: &TestAccount,
    issuer: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    ticket: &ScopedInviteTicket,
    at_ms: u64,
) {
    if issuer.account_id() != owner.account_id() {
        sync(issuer, owner, room_id);
    }
    sync(owner, member, room_id);
    let request = member
        .app
        .scoped_rooms()
        .request_join(member.device(), ticket, at_ms + 10)
        .expect("build join request");
    let acceptance = member
        .app
        .scoped_rooms()
        .accept_join(member.device(), ticket, request, at_ms + 20)
        .expect("accept the invite");
    let acceptance_id = acceptance.unsigned.operation_id;
    let report = owner
        .app
        .scoped_rooms()
        .admit_batch(room_id, vec![acceptance], Vec::new())
        .expect("admit acceptance");
    assert!(report.admitted.contains(&acceptance_id), "{report:?}");
    sync(owner, member, room_id);
}

fn join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, at_ms: u64) {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room_id, member.account_id(), at_ms)
        .expect("invite member");
    join_with(owner, owner, member, room_id, &ticket, at_ms);
}

fn link_text(invite: &ScopedInviteTicket) -> String {
    ScopedInviteLink::from_ticket(ScopedInviteTicket {
        issuer_endpoint_hint: Some(hint()),
        ..invite.clone()
    })
    .expect("wrap the invite")
    .into_text()
    .expect("text")
}

fn unsigned(
    requester: &TestAccount,
    bot: AccountId,
    room_id: RoomId,
    invite: &ScopedInviteTicket,
    at_ms: u64,
) -> BotAddRequestUnsigned {
    let identity = requester.identity;
    BotAddRequestUnsigned {
        version: WireVersion::new(),
        request_id: [u8::try_from(at_ms % 251).unwrap_or(1).max(1); 16],
        bot,
        requester: requester.account_id(),
        requester_device_id: identity.device_id(),
        requester_device_generation: identity.device_generation(),
        requester_public_key: requester.device().signing_key().public_key(),
        room_id,
        invite: hub_core::bounded::BoundedString::new(link_text(invite)).expect("invite fits"),
        mode: BotAddMode::Standard,
        code: hub_core::bounded::BoundedString::new("ABCDE-FGHJK".to_owned()).expect("code fits"),
        issued_at_ms: at_ms,
        ext: Default::default(),
    }
}

fn request(
    requester: &TestAccount,
    bot: &TestAccount,
    room_id: RoomId,
    invite: &ScopedInviteTicket,
    at_ms: u64,
) -> BotAddRequest {
    requester
        .device()
        .sign_bot_add_request(unsigned(
            requester,
            bot.account_id(),
            room_id,
            invite,
            at_ms,
        ))
        .expect("sign the request")
}

fn verdict(
    bot: &TestAccount,
    room_id: RoomId,
    request: &BotAddRequest,
) -> Result<(), BotAddOutcome> {
    bot.app
        .scoped_rooms()
        .verify_bot_add_request(room_id, request, request.unsigned.invite.as_str())
        .expect("the bot reads its copy")
}

/// The add request's invite bound is the longest invite link text.
#[test]
fn the_request_holds_the_longest_invite_link() {
    assert_eq!(
        hub_core::bot_add::BOT_ADD_ROOM_INVITE_BYTES,
        crate::scoped_invite_link::SCOPED_INVITE_LINK_VISIBLE_CHARS
    );
}

/// After the bot joins by its targeted invite, the owner still makes a join
/// link for everyone else (rank 66's next step).
#[tokio::test]
async fn the_owner_makes_a_join_link_after_the_bot_joined() {
    let owner = TestAccount::create("add-link-owner");
    let bot = TestAccount::create("add-link-bot");
    let room = new_room(&owner, &[&bot], 1_000, false);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room,
            hub_core::room_scoped_control::RoomScopedJoinPolicy::OPEN,
            1_050,
        )
        .expect("open the Space");
    let invite = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, bot.account_id(), 2_000)
        .expect("owner invite");
    join_with(&owner, &owner, &bot, room, &invite, 2_000);
    let created = owner.app.scoped_rooms().create_join_link(
        owner.device(),
        room,
        super::ScopedJoinLinkOptions {
            expires_in_ms: None,
            max_uses: Some(12),
            requires_approval: false,
        },
        hint(),
        3_000,
    );
    assert!(created.is_ok(), "{:?}", created.err());
}

#[tokio::test]
async fn an_admins_request_verifies_and_a_demoted_admins_is_refused() {
    let owner = TestAccount::create("add-owner");
    let admin = TestAccount::create("add-admin");
    let bot = TestAccount::create("add-bot");
    let room = new_room(&owner, &[&admin, &bot], 1_000, false);
    join(&owner, &admin, room, 1_100);
    owner
        .app
        .scoped_rooms()
        .appoint_admin(owner.device(), room, admin.account_id(), 1_500)
        .expect("appoint admin");
    sync(&owner, &admin, room);

    // The admin makes the bot's invite; the bot joins with it, then reads
    // the admin's right on its own copy.
    let invite = admin
        .app
        .scoped_rooms()
        .invite(admin.device(), room, bot.account_id(), 2_000)
        .expect("admin invite");
    join_with(&owner, &admin, &bot, room, &invite, 2_000);
    let signed = request(&admin, &bot, room, &invite, 2_100);
    assert_eq!(crate::precheck_bot_add_request(&signed), Ok(()));
    assert_eq!(verdict(&bot, room, &signed), Ok(()));
    assert!(
        bot.app
            .scoped_rooms()
            .member_can_invite(room, admin.account_id())
            .unwrap()
    );

    // A forged signature is refused before any join.
    let mut tampered = signed.clone();
    tampered.device_signature = hub_core::wire::Ed25519Signature::from_bytes([7; 64]);
    assert_eq!(
        crate::precheck_bot_add_request(&tampered),
        Err(BotAddOutcome::Unverified)
    );
    assert_eq!(
        verdict(&bot, room, &tampered),
        Err(BotAddOutcome::Unverified)
    );

    // A request naming another room than its invite's is refused.
    let mut other_room = unsigned(&admin, bot.account_id(), room, &invite, 2_150);
    other_room.room_id = RoomId::from_bytes([3; 32]);
    let other_room = admin.device().sign_bot_add_request(other_room).unwrap();
    assert_eq!(
        crate::precheck_bot_add_request(&other_room),
        Err(BotAddOutcome::Invalid)
    );

    // The owner demotes the admin: the very same request no longer verifies.
    owner
        .app
        .scoped_rooms()
        .remove_admin(owner.device(), room, admin.account_id(), 3_000)
        .expect("remove admin");
    sync(&owner, &bot, room);
    assert!(
        !bot.app
            .scoped_rooms()
            .member_can_invite(room, admin.account_id())
            .unwrap()
    );
    assert_eq!(verdict(&bot, room, &signed), Err(BotAddOutcome::NotAllowed));
}

#[tokio::test]
async fn a_member_cannot_borrow_another_accounts_invite_or_name() {
    let owner = TestAccount::create("add-borrow-owner");
    let member = TestAccount::create("add-borrow-member");
    let bot = TestAccount::create("add-borrow-bot");
    let outsider = TestAccount::create("add-borrow-outsider");
    let room = new_room(&owner, &[&member, &bot, &outsider], 5_000, false);
    join(&owner, &member, room, 5_100);
    let invite = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, bot.account_id(), 6_000)
        .expect("owner invite");
    join_with(&owner, &owner, &bot, room, &invite, 6_000);

    // A plain member holds no invite right in a Space.
    assert!(
        !bot.app
            .scoped_rooms()
            .member_can_invite(room, member.account_id())
            .unwrap()
    );
    // The member signs with its own key over the owner's invite: the
    // invite's author is not the requester.
    let borrowed = request(&member, &bot, room, &invite, 6_100);
    assert_eq!(
        crate::precheck_bot_add_request(&borrowed),
        Err(BotAddOutcome::NotAllowed)
    );
    assert_eq!(
        verdict(&bot, room, &borrowed),
        Err(BotAddOutcome::NotAllowed)
    );

    // The member names the owner as requester and signs with its own key
    // (naming that key) over the owner's real invite: the invite was not made
    // by the signing device, so it is refused before any join.
    let mut claimed = unsigned(&owner, bot.account_id(), room, &invite, 6_200);
    claimed.requester_device_id = member.identity.device_id();
    claimed.requester_device_generation = member.identity.device_generation();
    claimed.requester_public_key = member.device().signing_key().public_key();
    let claimed = member
        .device()
        .sign_bot_add_request(claimed)
        .expect("the member's device signs");
    assert_eq!(
        crate::precheck_bot_add_request(&claimed),
        Err(BotAddOutcome::Unverified)
    );
    assert_eq!(
        verdict(&bot, room, &claimed),
        Err(BotAddOutcome::Unverified)
    );

    // The owner's invite with its device signature broken: the invite itself
    // must verify under the request's key.
    let mut broken = invite.clone();
    broken.invite_operation.device_signature =
        hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
    let broken = request(&owner, &bot, room, &broken, 6_250);
    assert_eq!(
        crate::precheck_bot_add_request(&broken),
        Err(BotAddOutcome::Unverified)
    );

    // An invite for another account than the bot is no add request.
    let elsewhere = owner
        .app
        .scoped_rooms()
        .invite(owner.device(), room, outsider.account_id(), 6_300)
        .expect("invite another account");
    let elsewhere = request(&owner, &bot, room, &elsewhere, 6_300);
    assert_eq!(
        crate::precheck_bot_add_request(&elsewhere),
        Err(BotAddOutcome::Invalid)
    );
}

#[tokio::test]
async fn a_group_member_adds_by_the_groups_add_member_right() {
    let owner = TestAccount::create("add-group-owner");
    let member = TestAccount::create("add-group-member");
    let bot = TestAccount::create("add-group-bot");
    let room = new_room(&owner, &[&member, &bot], 10_000, true);
    join(&owner, &member, room, 10_100);

    // A plain group member may add members by default: its request verifies.
    let invite = member
        .app
        .scoped_rooms()
        .invite(member.device(), room, bot.account_id(), 11_000)
        .expect("group member invite");
    join_with(&owner, &member, &bot, room, &invite, 11_000);
    let signed = request(&member, &bot, room, &invite, 11_100);
    assert_eq!(verdict(&bot, room, &signed), Ok(()));

    // Once the group stops letting members add people, it is refused.
    owner
        .app
        .scoped_rooms()
        .set_everyone_permissions(
            owner.device(),
            room,
            RoomPermissions::GROUP_MEMBER_BASE,
            12_000,
        )
        .expect("members may no longer add");
    sync(&owner, &bot, room);
    assert_eq!(verdict(&bot, room, &signed), Err(BotAddOutcome::NotAllowed));

    let stranger = TestAccount::create("add-group-stranger");
    assert!(
        !bot.app
            .scoped_rooms()
            .member_can_invite(room, stranger.account_id())
            .unwrap()
    );
}
