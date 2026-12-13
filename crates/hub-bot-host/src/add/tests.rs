//! The add service's decisions with a scripted account: real signed requests
//! over a real targeted invite, the account's answers (code, owner device,
//! the room copy's verdict) set per test.
use super::*;
use crate::bot::fake::{AddAnswers, FakeAccount};
use crate::bot::{ACCOUNT_DIR, create_root};
use crate::mirrors::HostMirrors;
use crate::supervisor;
use hub_app::{
    HubApp, InitialVaultProtector, ScopedEndpointHint, ScopedInviteLink, ScopedInviteTicket,
    UnlockedLocalDevice,
};
use hub_core::bot_add::BotAddRequestUnsigned;
use hub_core::ids::IrohEndpointId;

struct Person {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    device: UnlockedLocalDevice,
}

impl Person {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = hub_crypto::VaultPassword::new(password);
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let device = app.unlock_local_device_password(&password, 1).unwrap();
        Self {
            _dir: dir,
            app,
            device,
        }
    }

    fn account(&self) -> AccountId {
        self.app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id()
    }
}

/// One requester's Space, a targeted invite for `bot`, and the signed
/// request built from it.
struct Fixture {
    requester: Person,
    bot: AccountId,
    room: RoomId,
    link: String,
    _bot_person: Person,
}

impl Fixture {
    fn new() -> Self {
        let requester = Person::create("add-requester");
        let bot_person = Person::create("add-bot");
        let bot = bot_person.account();
        let room = requester
            .app
            .scoped_rooms()
            .create_space(requester.device.signing_device(), "Space", 1_000)
            .unwrap()
            .room_id;
        requester.app.scoped_rooms().register_account_authority(
            bot_person
                .app
                .scoped_rooms()
                .local_account_authority(room)
                .unwrap(),
        );
        let ticket = requester
            .app
            .scoped_rooms()
            .invite(requester.device.signing_device(), room, bot, 1_100)
            .unwrap();
        let address = hub_net::endpoint_addr_from_id(IrohEndpointId::from_bytes([9; 32]))
            .unwrap()
            .with_ip_addr(std::net::SocketAddr::from((
                std::net::Ipv4Addr::LOCALHOST,
                4_433,
            )));
        let link = ScopedInviteLink::from_ticket(ScopedInviteTicket {
            issuer_endpoint_hint: Some(ScopedEndpointHint::from_endpoint_addr(&address).unwrap()),
            ..ticket
        })
        .unwrap()
        .into_text()
        .unwrap();
        Self {
            requester,
            bot,
            room,
            link,
            _bot_person: bot_person,
        }
    }

    fn unsigned(&self, request_id: u8, mode: BotAddMode) -> BotAddRequestUnsigned {
        let identity = self
            .requester
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap();
        let device = self.requester.device.signing_device();
        BotAddRequestUnsigned {
            version: WireVersion::new(),
            request_id: [request_id; 16],
            bot: self.bot,
            requester: self.requester.account(),
            requester_device_id: identity.device_id(),
            requester_device_generation: identity.device_generation(),
            requester_public_key: device.signing_key().public_key(),
            room_id: self.room,
            invite: BoundedString::new(self.link.clone()).unwrap(),
            mode,
            code: BoundedString::new("ABCDE-FGHJK".to_owned()).unwrap(),
            issued_at_ms: now_ms(),
            ext: OpaqueExtensions::default(),
        }
    }

    fn request(&self, request_id: u8, mode: BotAddMode) -> BotAddRequest {
        self.requester
            .device
            .signing_device()
            .sign_bot_add_request(self.unsigned(request_id, mode))
            .unwrap()
    }
}

struct Host {
    _root: tempfile::TempDir,
    account: Arc<FakeAccount>,
    service: Arc<AddService>,
    bot: Arc<Bot>,
}

fn start_host(fixture: &Fixture, answers: AddAnswers) -> Host {
    start_host_verifying(fixture, answers, Duration::from_millis(50))
}

fn start_host_verifying(fixture: &Fixture, answers: AddAnswers, verify: Duration) -> Host {
    let root = tempfile::tempdir().unwrap();
    let bots = root.path().join("bots");
    let bot_root = create_root(&bots, "helper").unwrap();
    let account = FakeAccount::new(&bot_root.join(ACCOUNT_DIR));
    *lock(&account.id) = hex(fixture.bot.as_bytes());
    *lock(&account.add) = AddAnswers {
        joined: Some(hex(fixture.room.as_bytes())),
        ..answers
    };
    let bot = Bot::open(
        "helper",
        &bot_root,
        &bots,
        account.clone(),
        supervisor::Limits::default(),
        false,
        Arc::new(HostMirrors::default()),
    )
    .unwrap();
    let mut service = AddService::new(account.clone(), Arc::clone(&bot));
    Arc::get_mut(&mut service).unwrap().verify_within = verify;
    Host {
        _root: root,
        account,
        service,
        bot,
    }
}

fn answers() -> AddAnswers {
    AddAnswers {
        live: true,
        verified: true,
        ..AddAnswers::default()
    }
}

impl Host {
    async fn add(&self, request: BotAddRequest) -> BotAddOutcome {
        self.service.add(request, None).await.outcome
    }

    async fn add_from(&self, request: BotAddRequest, source: &str) -> BotAddOutcome {
        self.service
            .add(request, Some(source.parse().unwrap()))
            .await
            .outcome
    }

    fn joins(&self) -> usize {
        lock(&self.account.calls)
            .iter()
            .filter(|call| matches!(call, AccountCall::Join { .. }))
            .count()
    }

    fn leaves(&self) -> usize {
        lock(&self.account.calls)
            .iter()
            .filter(|call| matches!(call, AccountCall::Leave { .. }))
            .count()
    }
}

#[tokio::test]
async fn codes_resolve_before_the_operator_claims_or_the_add_checks_the_invite() {
    use crate::control::BotController;
    let fixture = Fixture::new();
    for code in ["9PZ4R-T2MWB", "YAPPERS:HRGRGG6PDDQHTBVMOZM3YAGDRI"] {
        let host = start_host(
            &fixture,
            AddAnswers {
                resolved: Some(fixture.link.clone()),
                ..answers()
            },
        );
        host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
        let mut unsigned = fixture.unsigned(1, BotAddMode::Standard);
        unsigned.invite = BoundedString::new(code.to_owned()).unwrap();
        let request = fixture
            .requester
            .device
            .signing_device()
            .sign_bot_add_request(unsigned)
            .unwrap();
        assert_eq!(host.add(request).await, BotAddOutcome::Joined);
        crate::bot::LocalController(Arc::clone(&host.bot))
            .control(ControlCommand::JoinSpace {
                invite: code.to_owned(),
                mode: Some(SpaceMode::Standard),
            })
            .await
            .unwrap();
        let calls = lock(&host.account.calls);
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, AccountCall::Join { link } if link == &fixture.link))
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|call| matches!(call, AccountCall::ResolveJoin { .. }))
                .count(),
            2
        );
    }
}

#[tokio::test]
async fn an_add_code_cannot_substitute_another_rooms_invite() {
    let fixture = Fixture::new();
    let other = Fixture::new();
    let host = start_host(
        &fixture,
        AddAnswers {
            resolved: Some(other.link),
            ..answers()
        },
    );
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    let mut unsigned = fixture.unsigned(1, BotAddMode::Standard);
    unsigned.invite = BoundedString::new("9PZ4R-T2MWB".to_owned()).unwrap();
    let request = fixture
        .requester
        .device
        .signing_device()
        .sign_bot_add_request(unsigned)
        .unwrap();
    assert_eq!(host.add(request).await, BotAddOutcome::Invalid);
    assert_eq!(host.joins(), 0);
}

#[tokio::test]
async fn public_policy_takes_a_verified_admin_and_joins_standard() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::Joined
    );
    assert_eq!(host.joins(), 1);
    assert_eq!(host.leaves(), 0);
    // Standard mode: no mirror was turned on.
    assert!(host.bot.settings().mirrors.is_empty());
}

#[tokio::test]
async fn the_default_owners_policy_refuses_a_stranger_before_any_join() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    assert_eq!(host.bot.settings().add_policy, BotAddPolicy::Owners);
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::OwnersOnly
    );
    assert_eq!(host.joins(), 0);
}

#[tokio::test]
async fn an_owner_is_trusted_only_with_a_known_device() {
    let fixture = Fixture::new();
    // The requester's account is a paired owner, but this account does not
    // know the request's device as that owner's: refused, nothing joined.
    let host_unknown = start_host(&fixture, answers());
    host_unknown
        .bot
        .add_owner_for_test(&hex(fixture.requester.account().as_bytes()));
    assert_eq!(
        host_unknown
            .add(fixture.request(1, BotAddMode::Mirror))
            .await,
        BotAddOutcome::Unverified
    );
    assert_eq!(host_unknown.joins(), 0);

    // With the device known, the owner may add under `owners` and mirror.
    let host_known = start_host(
        &fixture,
        AddAnswers {
            known: true,
            ..answers()
        },
    );
    host_known
        .bot
        .add_owner_for_test(&hex(fixture.requester.account().as_bytes()));
    assert_eq!(
        host_known.add(fixture.request(2, BotAddMode::Mirror)).await,
        BotAddOutcome::Joined
    );
    assert_eq!(host_known.joins(), 1);
}

#[tokio::test]
async fn a_stranger_may_not_ask_for_mirror_mode() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Mirror)).await,
        BotAddOutcome::MirrorNotAllowed
    );
    assert_eq!(host.joins(), 0);
}

#[tokio::test]
async fn forged_replayed_stale_and_foreign_requests_are_refused_before_any_join() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();

    let mut forged = fixture.request(1, BotAddMode::Standard);
    forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes([5; 64]);
    assert_eq!(host.add(forged).await, BotAddOutcome::Unverified);

    // The signed body changed after signing: the signature no longer holds.
    let mut altered = fixture.request(2, BotAddMode::Standard);
    altered.unsigned.mode = BotAddMode::Mirror;
    assert_eq!(host.add(altered).await, BotAddOutcome::Unverified);

    let mut stale = fixture.unsigned(3, BotAddMode::Standard);
    stale.issued_at_ms = now_ms() - 2 * hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    let stale = fixture
        .requester
        .device
        .signing_device()
        .sign_bot_add_request(stale)
        .unwrap();
    assert_eq!(host.add(stale).await, BotAddOutcome::Expired);

    // A request for another bot is not this bot's to answer.
    let mut foreign = fixture.unsigned(4, BotAddMode::Standard);
    foreign.bot = AccountId::from_bytes([8; 32]);
    let foreign = fixture
        .requester
        .device
        .signing_device()
        .sign_bot_add_request(foreign)
        .unwrap();
    assert_eq!(host.add(foreign).await, BotAddOutcome::Unavailable);
    assert_eq!(host.joins(), 0);

    // The first delivery joins; the very same request again is a replay.
    let request = fixture.request(9, BotAddMode::Standard);
    assert_eq!(host.add(request.clone()).await, BotAddOutcome::Joined);
    assert_eq!(host.add(request).await, BotAddOutcome::Expired);
    assert_eq!(host.joins(), 1);
}

#[tokio::test]
async fn a_dead_or_foreign_code_is_refused() {
    let fixture = Fixture::new();
    let host = start_host(
        &fixture,
        AddAnswers {
            live: false,
            ..answers()
        },
    );
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::UnknownCode
    );
    assert_eq!(host.joins(), 0);
}

#[tokio::test]
async fn a_requester_the_room_copy_refuses_is_left_behind() {
    let fixture = Fixture::new();
    let host = start_host(
        &fixture,
        AddAnswers {
            verified: false,
            refusal: Some("not_allowed"),
            ..answers()
        },
    );
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::NotAllowed
    );
    // It joined to read the room, and left the room this call joined.
    assert_eq!(host.joins(), 1);
    assert_eq!(host.leaves(), 1);
}

#[tokio::test]
async fn a_room_the_bot_is_in_stays_when_verification_fails() {
    let fixture = Fixture::new();
    let host = start_host(
        &fixture,
        AddAnswers {
            member: true,
            verified: false,
            refusal: Some("unverified"),
            ..answers()
        },
    );
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::Unverified
    );
    assert_eq!(host.joins(), 0);
    assert_eq!(host.leaves(), 0);
}

#[tokio::test]
async fn strangers_are_rate_limited_and_owners_are_not() {
    let fixture = Fixture::new();
    let host = start_host(
        &fixture,
        AddAnswers {
            member: true,
            ..answers()
        },
    );
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    for id in 1..=u8::try_from(PER_REQUESTER).unwrap() {
        assert_eq!(
            host.add(fixture.request(id, BotAddMode::Standard)).await,
            BotAddOutcome::AlreadyMember
        );
    }
    assert_eq!(
        host.add(fixture.request(100, BotAddMode::Standard)).await,
        BotAddOutcome::RateLimited
    );

    let owner_host = start_host(
        &fixture,
        AddAnswers {
            member: true,
            known: true,
            ..answers()
        },
    );
    owner_host
        .bot
        .add_owner_for_test(&hex(fixture.requester.account().as_bytes()));
    for id in 1..=u8::try_from(PER_REQUESTER * 3).unwrap() {
        assert_eq!(
            owner_host
                .add(fixture.request(id, BotAddMode::Standard))
                .await,
            BotAddOutcome::AlreadyMember
        );
    }
}

#[tokio::test]
async fn the_preview_answers_only_a_live_code_of_this_bot() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    let request = |bot| BotAddPreviewRequest {
        version: WireVersion::new(),
        request_id: [1; 16],
        bot,
        requester: fixture.requester.account(),
        code: BoundedString::new("ABCDE-FGHJK".to_owned()).unwrap(),
        ext: OpaqueExtensions::default(),
    };
    let card = host.service.preview(request(fixture.bot)).await.unwrap();
    assert_eq!(card.name.as_str(), "Helper");
    assert_eq!(card.policy, BotAddPolicy::Owners);
    assert_eq!(card.commands.as_slice()[0].name.as_str(), "roll");
    assert!(
        host.service
            .preview(request(AccountId::from_bytes([8; 32])))
            .await
            .is_none()
    );
    // Knowing the bot's account without a live code of it reads nothing.
    lock(&host.account.add).live = false;
    assert!(host.service.preview(request(fixture.bot)).await.is_none());
}

#[tokio::test]
async fn the_preview_never_says_whether_the_requester_is_an_owner() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    let request = BotAddPreviewRequest {
        version: WireVersion::new(),
        request_id: [1; 16],
        bot: fixture.bot,
        requester: fixture.requester.account(),
        code: BoundedString::new("ABCDE-FGHJK".to_owned()).unwrap(),
        ext: OpaqueExtensions::default(),
    };
    let stranger = host.service.preview(request.clone()).await.unwrap();
    host.bot
        .add_owner_for_test(&hex(fixture.requester.account().as_bytes()));
    let owner = host.service.preview(request).await.unwrap();
    assert_eq!(stranger, owner);
}

/// Another device signs a request naming the requester's account over the
/// requester's own real invite: refused before any join, so it never holds
/// the room or a join slot while a verification runs.
#[tokio::test]
async fn a_borrowed_invite_never_joins_nor_holds_the_room() {
    let fixture = Fixture::new();
    let attacker = Person::create("add-attacker");
    let identity = attacker.app.store().local_identity().unwrap().unwrap();
    let mut unsigned = fixture.unsigned(1, BotAddMode::Standard);
    unsigned.requester_device_id = identity.device_id();
    unsigned.requester_device_generation = identity.device_generation();
    unsigned.requester_public_key = attacker.device.signing_device().signing_key().public_key();
    let forged = attacker
        .device
        .signing_device()
        .sign_bot_add_request(unsigned)
        .unwrap();
    let host = start_host_verifying(
        &fixture,
        AddAnswers {
            verified: false,
            refusal: Some("not_allowed"),
            ..answers()
        },
        Duration::from_secs(30),
    );
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    let started = Instant::now();
    assert_eq!(host.add(forged).await, BotAddOutcome::Unverified);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(host.joins(), 0);
    assert!(lock(&host.service.in_flight).is_empty());
    assert_eq!(*lock(&host.service.stranger_joins), 0);
}

/// While the bot verifies a room it just joined, the room is pending: the
/// script cannot send into it, and it is released after.
#[tokio::test]
async fn a_room_is_pending_until_the_requester_is_verified() {
    let fixture = Fixture::new();
    let host = Arc::new(start_host_verifying(
        &fixture,
        AddAnswers {
            verified: false,
            refusal: Some("not_allowed"),
            ..answers()
        },
        Duration::from_secs(2),
    ));
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    let room = hex(fixture.room.as_bytes());
    let request = fixture.request(1, BotAddMode::Standard);
    let running = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.add(request).await })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.joins() == 0 {
        assert!(Instant::now() < deadline, "the add never joined");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(host.bot.host().is_room_pending(&room));
    let refused = host
        .bot
        .host()
        .execute(
            "send_message",
            serde_json::json!({"space": room, "channel": "c", "text": "hi"}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, crate::protocol::ErrorCode::Forbidden);
    assert_eq!(running.await.unwrap(), BotAddOutcome::NotAllowed);
    assert!(!host.bot.host().is_room_pending(&room));
}

/// A proven owner's mirror starts only once the room is verified.
#[tokio::test]
async fn an_owners_mirror_starts_after_verification() {
    let fixture = Fixture::new();
    let host = start_host(
        &fixture,
        AddAnswers {
            known: true,
            ..answers()
        },
    );
    host.bot
        .add_owner_for_test(&hex(fixture.requester.account().as_bytes()));
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Mirror)).await,
        BotAddOutcome::Joined
    );
    let calls = lock(&host.account.calls);
    let position = |pick: fn(&AccountCall) -> bool| calls.iter().position(pick);
    let verified =
        position(|call| matches!(call, AccountCall::VerifyBotAddRequest { .. })).unwrap();
    let mirror =
        position(|call| matches!(call, AccountCall::SetMirror { enabled: true, .. })).unwrap();
    let joined = position(|call| matches!(call, AccountCall::Join { .. })).unwrap();
    assert!(
        joined < verified && verified < mirror,
        "{joined} {verified} {mirror}"
    );
}

/// Fresh keys from one place cannot keep the strangers' join slots busy: a
/// window per transport source refuses them, and other places still add.
#[tokio::test]
async fn one_source_is_limited_whatever_keys_it_uses() {
    let fixture = Fixture::new();
    let host = start_host(&fixture, answers());
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    {
        let mut sources = lock(&host.service.sources);
        let busy = TransportSource::of(Some("198.51.100.1".parse().unwrap()));
        for _ in 0..PER_SOURCE {
            assert!(sources.admit(busy, Instant::now()));
        }
    }
    assert_eq!(
        host.add_from(fixture.request(1, BotAddMode::Standard), "198.51.100.200")
            .await,
        BotAddOutcome::RateLimited
    );
    assert_eq!(host.joins(), 0);
    assert_eq!(
        host.add_from(fixture.request(2, BotAddMode::Standard), "203.0.113.5")
            .await,
        BotAddOutcome::Joined
    );
}

#[test]
fn transport_sources_group_by_prefix_and_relays_together() {
    let of = |text: &str| TransportSource::of(Some(text.parse().unwrap()));
    assert_eq!(of("198.51.100.1"), of("198.51.100.250"));
    assert_ne!(of("198.51.100.1"), of("198.51.101.1"));
    assert_eq!(of("2001:db8:1:2::1"), of("2001:db8:1:ffff::9"));
    assert_eq!(TransportSource::of(None), TransportSource::Relayed);
}

/// A stranger's join that hangs is cut off well within the app's wait, and
/// whatever it did is left: the add task never outlives its answer.
#[tokio::test]
async fn a_hanging_join_is_cut_off_and_left() {
    let fixture = Fixture::new();
    let mut host = start_host(
        &fixture,
        AddAnswers {
            join_delay: Some(Duration::from_secs(30)),
            ..answers()
        },
    );
    Arc::get_mut(&mut host.service)
        .unwrap()
        .stranger_join_within = Duration::from_millis(200);
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    let started = Instant::now();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::JoinFailed
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(host.leaves(), 1);
    assert_eq!(*lock(&host.service.stranger_joins), 0);
}

/// A cut-off join that lands later never runs unverified: its room stays
/// pending, the bot leaves it as soon as its copy shows the membership, and
/// only then is the room released.
#[tokio::test]
async fn a_cut_off_join_that_lands_later_is_left_while_still_pending() {
    let fixture = Fixture::new();
    let mut host = start_host(
        &fixture,
        AddAnswers {
            join_delay: Some(Duration::from_secs(30)),
            ..answers()
        },
    );
    {
        let service = Arc::get_mut(&mut host.service).unwrap();
        service.stranger_join_within = Duration::from_millis(200);
        service.cut_off_poll = Duration::from_millis(20);
        service.cut_off_watch = Duration::from_secs(30);
    }
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    let room = hex(fixture.room.as_bytes());
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::JoinFailed
    );
    assert_eq!(host.leaves(), 1);
    // The answer is out, but the room is still held while the watch runs.
    assert!(host.bot.host().is_room_pending(&room));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(host.bot.host().is_room_pending(&room));
    // The late acceptance lands: the bot leaves it and only then lets go.
    lock(&host.account.add).member = true;
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.bot.host().is_room_pending(&room) {
        assert!(Instant::now() < deadline, "the cut-off room was never left");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(host.leaves(), 2);
}

/// A host whose stranger joins are cut off quickly and whose cut-off watch
/// polls fast, with a stranger's add already cut off.
async fn cut_off_host(fixture: &Fixture, poll: Duration) -> Host {
    let mut host = start_host(
        fixture,
        AddAnswers {
            join_delay: Some(Duration::from_secs(30)),
            known: true,
            ..answers()
        },
    );
    {
        let service = Arc::get_mut(&mut host.service).unwrap();
        service.stranger_join_within = Duration::from_millis(200);
        service.cut_off_poll = poll;
        service.cut_off_watch = Duration::from_secs(30);
    }
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::JoinFailed
    );
    assert_eq!(host.leaves(), 1);
    host
}

/// External finding 4: a stranger's cut-off add must not make the bot leave
/// a room a verified add (here its owner's) brings it into within the hour.
#[tokio::test]
async fn a_later_verified_add_takes_the_room_from_a_cut_off_watch() {
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_millis(300)).await;
    let room = hex(fixture.room.as_bytes());
    // The owner adds the bot to the same room; its join goes through now.
    lock(&host.account.add).join_delay = None;
    host.bot
        .add_owner_for_test(&hex(fixture.requester.account().as_bytes()));
    assert_eq!(
        host.add(fixture.request(2, BotAddMode::Standard)).await,
        BotAddOutcome::Joined
    );
    assert!(!host.bot.host().is_room_pending(&room));
    // The bot is a member by the verified add; the old watch never sees it.
    lock(&host.account.add).member = true;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(host.leaves(), 1, "the verified room was left");
    assert!(!host.bot.host().is_room_pending(&room));
}

/// An owner's My bots `join_space` of a room under a cut-off watch takes the
/// room over: the watch ends, the room is released, and the bot stays.
#[tokio::test]
async fn an_owners_join_space_takes_the_room_from_a_cut_off_watch() {
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_millis(300)).await;
    let room = hex(fixture.room.as_bytes());
    lock(&host.account.add).join_delay = None;
    let owner = hex(fixture.requester.account().as_bytes());
    host.bot.add_owner_for_test(&owner);
    host.bot
        .execute(
            ControlCommand::JoinSpace {
                invite: fixture.link.clone(),
                mode: Some(SpaceMode::Standard),
            },
            &Origin::Owner(owner),
        )
        .await
        .unwrap();
    assert!(!host.bot.host().is_room_pending(&room));
    lock(&host.account.add).member = true;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(host.leaves(), 1, "the owner's room was left");
    assert!(!host.bot.host().is_room_pending(&room));
}

/// The operator's `join_space` (yappers-server's control, through
/// `LocalController`) takes a room over from a cut-off watch like an owner's.
#[tokio::test]
async fn the_operators_join_space_takes_the_room_from_a_cut_off_watch() {
    use crate::control::BotController;
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_millis(300)).await;
    let room = hex(fixture.room.as_bytes());
    lock(&host.account.add).join_delay = None;
    crate::bot::LocalController(Arc::clone(&host.bot))
        .control(ControlCommand::JoinSpace {
            invite: fixture.link.clone(),
            mode: Some(SpaceMode::Standard),
        })
        .await
        .unwrap();
    assert!(!host.bot.host().is_room_pending(&room));
    lock(&host.account.add).member = true;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(host.leaves(), 1, "the operator's room was left");
}

/// A watch's leave already under way and an operator's join of the same
/// room: the room's lock orders them, so the join lands after the leave and
/// the bot ends in the room the operator chose.
#[tokio::test]
async fn a_leave_under_way_lands_before_an_operators_join_never_after() {
    use crate::control::BotController;
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_millis(50)).await;
    let room = hex(fixture.room.as_bytes());
    {
        let mut add = lock(&host.account.add);
        add.join_delay = None;
        add.leave_delay = Some(Duration::from_millis(600));
        add.member = true;
    }
    // The watch sees the membership and starts its (paused) leave.
    tokio::time::sleep(Duration::from_millis(200)).await;
    crate::bot::LocalController(Arc::clone(&host.bot))
        .control(ControlCommand::JoinSpace {
            invite: fixture.link.clone(),
            mode: Some(SpaceMode::Standard),
        })
        .await
        .unwrap();
    // Let any leave still in flight land before reading the order.
    tokio::time::sleep(Duration::from_millis(900)).await;
    let calls = lock(&host.account.calls);
    let last = |pick: fn(&AccountCall) -> bool| calls.iter().rposition(pick).unwrap();
    let left = last(|call| matches!(call, AccountCall::Leave { .. }));
    let joined = last(|call| matches!(call, AccountCall::Join { .. }));
    assert!(left < joined, "the leave landed after the operator's join");
    assert!(!host.bot.host().is_room_pending(&room));
}

/// The cut-off rooms are kept on disk: a restart watches them again, and a
/// cut-off join that landed meanwhile is left.
#[tokio::test]
async fn a_restart_still_leaves_a_cut_off_join_that_landed() {
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_secs(10)).await;
    let room = hex(fixture.room.as_bytes());
    host.service.stop();
    assert_eq!(
        crate::cut_off::CutOffRooms::open(&host.account.dir).rooms(),
        vec![room.clone()],
        "kept on disk"
    );
    // The join lands while the bot is down; the next start watches again.
    lock(&host.account.add).member = true;
    let mut restarted = AddService::new(host.account.clone(), Arc::clone(&host.bot));
    Arc::get_mut(&mut restarted).unwrap().cut_off_poll = Duration::from_millis(20);
    restarted.resume_cut_offs();
    assert!(host.bot.host().is_room_pending(&room));
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.bot.host().is_room_pending(&room) {
        assert!(Instant::now() < deadline, "the landed room was never left");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(host.leaves(), 2);
    assert!(
        crate::cut_off::CutOffRooms::open(&host.account.dir)
            .rooms()
            .is_empty()
    );
}

/// An operator's claim between the cut-off and a restart is kept: the next
/// start does not leave the operator's room.
#[tokio::test]
async fn a_claim_before_a_restart_keeps_the_room() {
    use crate::control::BotController;
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_secs(10)).await;
    host.service.stop();
    lock(&host.account.add).join_delay = None;
    crate::bot::LocalController(Arc::clone(&host.bot))
        .control(ControlCommand::JoinSpace {
            invite: fixture.link.clone(),
            mode: Some(SpaceMode::Standard),
        })
        .await
        .unwrap();
    assert!(
        crate::cut_off::CutOffRooms::open(&host.account.dir)
            .rooms()
            .is_empty()
    );
    lock(&host.account.add).member = true;
    let mut restarted = AddService::new(host.account.clone(), Arc::clone(&host.bot));
    Arc::get_mut(&mut restarted).unwrap().cut_off_poll = Duration::from_millis(20);
    restarted.resume_cut_offs();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(host.leaves(), 1, "the operator's room was left");
}

/// At its deadline a watch resolves the room: left if the bot is a member,
/// released and forgotten either way.
#[tokio::test]
async fn a_watch_resolves_its_room_at_the_deadline() {
    let fixture = Fixture::new();
    let mut host = start_host(
        &fixture,
        AddAnswers {
            join_delay: Some(Duration::from_secs(30)),
            ..answers()
        },
    );
    {
        let service = Arc::get_mut(&mut host.service).unwrap();
        service.stranger_join_within = Duration::from_millis(200);
        service.cut_off_poll = Duration::from_secs(60);
        service.cut_off_watch = Duration::from_millis(300);
    }
    host.bot.set_add_policy(BotAddPolicy::Public).unwrap();
    let room = hex(fixture.room.as_bytes());
    assert_eq!(
        host.add(fixture.request(1, BotAddMode::Standard)).await,
        BotAddOutcome::JoinFailed
    );
    lock(&host.account.add).member = true;
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.bot.host().is_room_pending(&room) {
        assert!(
            Instant::now() < deadline,
            "the deadline never resolved the room"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(host.leaves(), 2, "a member at the deadline is left");
    assert!(
        crate::cut_off::CutOffRooms::open(&host.account.dir)
            .rooms()
            .is_empty()
    );
}

/// Room ids strangers name do not pile up: once many cut-off rooms resolve,
/// and an operator joins many rooms, no lock entry is left.
#[tokio::test]
async fn resolved_and_claimed_rooms_leave_no_lock_entry() {
    use crate::control::BotController;
    let fixture = Fixture::new();
    let mut host = start_host(&fixture, answers());
    {
        let service = Arc::get_mut(&mut host.service).unwrap();
        service.cut_off_poll = Duration::from_millis(10);
        service.cut_off_watch = Duration::from_millis(100);
    }
    for index in 0..50u8 {
        host.service.watch_cut_off(hex(&[index; 32]));
    }
    let cut_offs = host.bot.host().cut_offs();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cut_offs.rooms().is_empty() {
        assert!(Instant::now() < deadline, "the watches never resolved");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        cut_offs.lock_entries(),
        0,
        "resolved rooms left lock entries"
    );
    for _ in 0..5 {
        crate::bot::LocalController(Arc::clone(&host.bot))
            .control(ControlCommand::JoinSpace {
                invite: fixture.link.clone(),
                mode: Some(SpaceMode::Standard),
            })
            .await
            .unwrap();
    }
    assert_eq!(
        cut_offs.lock_entries(),
        0,
        "claimed rooms left lock entries"
    );
}

/// A later add that inherits a cut-off join's membership but is refused
/// leaves that membership: it was never verified.
#[tokio::test]
async fn an_inherited_cut_off_membership_is_left_when_the_later_add_is_refused() {
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_secs(10)).await;
    let room = hex(fixture.room.as_bytes());
    // The cut-off join landed meanwhile; the next add's requester is refused.
    {
        let mut add = lock(&host.account.add);
        add.member = true;
        add.verified = false;
        add.refusal = Some("not_allowed");
    }
    assert_eq!(
        host.add(fixture.request(2, BotAddMode::Standard)).await,
        BotAddOutcome::NotAllowed
    );
    assert_eq!(host.leaves(), 2);
    assert!(host.bot.host().is_room_pending(&room), "watched again");
}

/// Stopping the service ends its cut-off watches and lets their rooms go.
#[tokio::test]
async fn stop_ends_the_cut_off_watches() {
    let fixture = Fixture::new();
    let host = cut_off_host(&fixture, Duration::from_millis(100)).await;
    let room = hex(fixture.room.as_bytes());
    assert!(host.bot.host().is_room_pending(&room));
    host.service.stop();
    assert!(!host.bot.host().is_room_pending(&room));
    lock(&host.account.add).member = true;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(host.leaves(), 1, "a stopped watch left the room");
}

#[test]
fn every_join_ends_before_the_app_stops_waiting() {
    // The app waits 110 s for an answer; a join plus a full verification
    // must fit, the owner's longer join too.
    assert!(STRANGER_JOIN_WITHIN + VERIFY_WITHIN < Duration::from_secs(110));
    assert!(OWNER_JOIN_WITHIN + VERIFY_WITHIN < Duration::from_secs(110));
    assert!(STRANGER_JOIN_WITHIN < OWNER_JOIN_WITHIN);
}

#[test]
fn strangers_are_limited_per_signing_key() {
    let mut limits = Limits::default();
    let now = Instant::now();
    let key = |byte: u8| Ed25519PublicKey::from_bytes([byte; 32]);
    for _ in 0..PER_REQUESTER {
        assert!(limits.admit(key(1), now));
    }
    assert!(!limits.admit(key(1), now));
    // One key's burst never locks out another stranger.
    for byte in 2..40 {
        assert!(limits.admit(key(byte), now));
    }
    assert!(limits.admit(key(1), now + WINDOW));
}

#[test]
fn strangers_joins_in_flight_are_capped_and_given_back() {
    let slots = Mutex::new(0);
    let first = JoinSlot::take(&slots).unwrap();
    let second = JoinSlot::take(&slots).unwrap();
    assert!(JoinSlot::take(&slots).is_none());
    drop(first);
    let third = JoinSlot::take(&slots).unwrap();
    drop(second);
    drop(third);
    assert_eq!(*lock(&slots), 0);
}

#[test]
fn owners_only_refuses_strangers_and_public_takes_anyone_with_the_right() {
    assert!(policy_allows(BotAddPolicy::Owners, true));
    assert!(!policy_allows(BotAddPolicy::Owners, false));
    assert!(policy_allows(BotAddPolicy::Public, true));
    assert!(policy_allows(BotAddPolicy::Public, false));
}

#[test]
fn a_replayed_request_id_is_refused_while_it_could_still_be_fresh() {
    let mut replay = ReplayCache::default();
    let now = Instant::now();
    assert!(replay.take([1; 16], now));
    assert!(!replay.take([1; 16], now + Duration::from_secs(1)));
    let window = Duration::from_millis(2 * hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    assert!(!replay.take([1; 16], now + window - Duration::from_secs(1)));
    assert!(replay.take([1; 16], now + window + Duration::from_secs(1)));
}
