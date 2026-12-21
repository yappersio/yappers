//! Test round 1, T8: the Space join preview (`super`) -- the answering
//! device's verdicts, the asking side's local ones, a round trip over
//! `hub_net::MemoryNetwork`, a Space code, and the bounds. The answering
//! endpoint is a fixed key rather than an account's own: `MemoryNetwork`
//! routes by endpoint id alone, and a link's display hint is signed by the
//! key of the endpoint it names. `TestAccount` is a trimmed copy of
//! `scoped_invite_link`'s own, per the convention of copying rather than
//! sharing across sibling test modules.

use hub_core::limits::ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS;
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    MemoryNetwork,
    short_code_registry::{
        MemoryShortCodeRegistry, ShortCodeLookup, ShortCodeLookupError, ShortCodePublishReport,
        ShortCodeRegistryError, ShortCodeRegistryFuture,
    },
};

use crate::{InitialVaultProtector, ScopedInviteTicket, UnlockedLocalDevice};

use super::*;

/// One locally created account plus its data directory.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create(password: &str) -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let vault_password = VaultPassword::new(password);
        app.create_account(InitialVaultProtector::Password(&vault_password))
            .expect("create account");
        let unlocked = app
            .unlock_local_device_password(&vault_password, 1)
            .expect("unlock device");
        Self {
            _dir: dir,
            app,
            unlocked,
        }
    }

    fn device(&self) -> &DeviceKeyBundle {
        self.unlocked.signing_device()
    }

    fn account_id(&self) -> AccountId {
        let use_cases = self.app.scoped_rooms();
        use_cases.local_account_id().expect("the account exists")
    }

    /// Previews `input` with this account's own state alone.
    async fn offline(&self, input: &str, now_ms: u64) -> ScopedJoinPreview {
        let use_cases = self.app.scoped_rooms();
        use_cases.preview_join_offline(input, now_ms).await
    }
}

fn test_now_ms() -> u64 {
    current_time_ms().expect("system clock is available and in range")
}

/// The key of the endpoint every link here names, and the one answering
/// previews.
fn answering_secret() -> iroh::SecretKey {
    iroh::SecretKey::from_bytes(&[0x61; 32])
}

fn endpoint_id_of(byte: u8) -> IrohEndpointId {
    let secret = iroh::SecretKey::from_bytes(&[byte; 32]);
    IrohEndpointId::from_bytes(*secret.public().as_bytes())
}

/// A dialable hint naming the answering endpoint at one public address
/// (`MemoryNetwork` routes by id alone, so nothing is sent there), which a
/// preview nobody asked for may dial (M-06).
fn answering_hint() -> ScopedEndpointHint {
    hint_at(&["1.1.1.1:4433"], &[])
}

/// A hint naming the answering endpoint at `direct` and `relays`, built
/// behind the checked decoder: a preview must still handle a hint that
/// carries direct addresses (an older link, another build), even though this
/// build no longer writes one beside a relay.
fn hint_at(direct: &[&str], relays: &[&str]) -> ScopedEndpointHint {
    let bytes = postcard::to_allocvec(&(endpoint_id_of(0x61), direct, relays))
        .expect("encode the raw hint");
    let (hint, _) =
        hub_core::scoped_link::LinkEndpointHint::decode(&bytes).expect("the raw hint decodes");
    ScopedEndpointHint::from_wire(hint).expect("a dialable hint")
}

/// A Space named "Book club" `owner` creates at `now_ms`.
fn book_club(owner: &TestAccount, now_ms: u64) -> RoomId {
    let use_cases = owner.app.scoped_rooms();
    let space = use_cases.create_space(owner.device(), "Book club", now_ms);
    space.expect("create space").room_id
}

/// An invite of `target` into `room_id` as its link text, named by the
/// Space's signed display hint, and the invite's operation id.
fn invite_link(
    owner: &TestAccount,
    room_id: RoomId,
    target: AccountId,
    now_ms: u64,
) -> (String, RoomOperationId) {
    let use_cases = owner.app.scoped_rooms();
    let ticket = use_cases
        .invite(owner.device(), room_id, target, now_ms)
        .expect("invite target");
    let invite_id = ticket.invite_operation.unsigned.operation_id;
    let display_hint = use_cases.link_display_hint(room_id, &answering_secret());
    assert!(display_hint.is_some(), "a member holds the Space's name");
    let text = ScopedInviteLink::from_ticket(ScopedInviteTicket {
        issuer_endpoint_hint: Some(answering_hint()),
        ..ticket
    })
    .and_then(|link| link.with_display_hint(display_hint))
    .and_then(ScopedInviteLink::into_text)
    .expect("an invite link");
    (text, invite_id)
}

/// A join link to `room_id`, named by the Space's signed display hint.
fn join_link(owner: &TestAccount, room_id: RoomId) -> String {
    join_link_at(owner, room_id, answering_hint())
}

/// A join link to `room_id` naming its device at `hint`.
fn join_link_at(owner: &TestAccount, room_id: RoomId, hint: ScopedEndpointHint) -> String {
    let use_cases = owner.app.scoped_rooms();
    let display_hint = use_cases.link_display_hint(room_id, &answering_secret());
    ScopedJoinLink::new(
        room_id,
        hub_core::ids::RoomOperationId::from_bytes([0x6e; 32]),
        hub_crypto::RoomJoinLinkKey::from_seed(zeroize::Zeroizing::new([0x6e; 32])),
        hint,
    )
    .with_display_hint(display_hint)
    .and_then(ScopedJoinLink::into_text)
    .expect("a join link")
}

/// Answers every preview the endpoint of `answering_secret` receives on
/// `network`, from `owner`'s state.
fn serve(owner: &TestAccount, network: &MemoryNetwork) {
    let listener = network.listen(endpoint_id_of(0x61), ROOM_JOIN_PREVIEW_ALPN);
    tokio::spawn(serve_join_previews(Arc::downgrade(&owner.app), listener));
}

/// Previews `input` as `account` over `dialer`, `registry` and `cache`, as
/// a card does once its reader pressed "Load preview" (hostile audit PR-1:
/// a card nobody pressed dials nothing).
async fn preview_over(
    account: &TestAccount,
    dialer: &dyn ScopedDialer,
    registry: Option<&dyn ShortCodeRegistry>,
    cache: &ScopedJoinPreviewCache,
    input: &str,
) -> ScopedJoinPreview {
    preview_dialing(
        account,
        dialer,
        registry,
        cache,
        input,
        ScopedPreviewDial::UserAsked,
    )
    .await
}

/// [`preview_over`] with `dial` saying whether the user asked.
async fn preview_dialing(
    account: &TestAccount,
    dialer: &dyn ScopedDialer,
    registry: Option<&dyn ShortCodeRegistry>,
    cache: &ScopedJoinPreviewCache,
    input: &str,
    dial: ScopedPreviewDial,
) -> ScopedJoinPreview {
    let network = PreviewNetwork {
        dialer,
        registry,
        cache,
        dial,
    };
    preview_join(&account.app, Some(network), input, test_now_ms()).await
}

/// The answering device's verdict on `invite` in `room_id` as of `now_ms`.
fn answer(
    owner: &TestAccount,
    room_id: RoomId,
    invite: Option<RoomOperationId>,
    now_ms: u64,
) -> RoomJoinPreviewResponse {
    let request = RoomJoinPreviewRequest {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id,
        invite_operation_id: invite,
    };
    answer_preview(&owner.app, &request, now_ms)
}

fn open_preview(response: RoomJoinPreviewResponse) -> RoomJoinPreview {
    assert_eq!(response.status, RoomJoinPreviewStatus::OPEN);
    response
        .preview
        .expect("an open answer carries its preview")
}

/// The answering device shows an open invite, and a join link only while
/// the Space's policy takes requests.
#[tokio::test]
async fn the_answering_device_previews_an_open_invite_and_a_join_link() {
    let now = test_now_ms();
    let owner = TestAccount::create("t8-answer-open-owner");
    let target = AccountId::from_bytes([0x24; 32]);
    let room_id = book_club(&owner, now);
    let (_, invite_id) = invite_link(&owner, room_id, target, now + 10);

    let invite = open_preview(answer(&owner, room_id, Some(invite_id), now + 20));
    assert_eq!(invite.space_name.as_str(), "Book club");
    assert_eq!(invite.member_count, 1);
    assert!(invite.online_count.is_none_or(|online| online <= 1));
    assert_eq!(invite.join_policy, RoomScopedJoinPolicy::INVITE_ONLY);
    assert_eq!(
        invite.ext.history_policy,
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    let state = governance::state(&owner.app, room_id).expect("read the Space");
    let issued = state.invite(invite_id).expect("the invite is admitted");
    assert_eq!(invite.invite_expires_at_ms, Some(issued.expires_at_ms));

    let join = answer(&owner, room_id, None, now + 20);
    assert_eq!(join.status, RoomJoinPreviewStatus::REVOKED);
    assert_eq!(join.preview, None);

    let approval = RoomScopedJoinPolicy::APPROVAL;
    let use_cases = owner.app.scoped_rooms();
    use_cases
        .set_join_policy(owner.device(), room_id, approval, now + 30)
        .expect("open the Space to requests");
    let join = open_preview(answer(&owner, room_id, None, now + 40));
    assert_eq!(join.join_policy, RoomScopedJoinPolicy::APPROVAL);
    assert_eq!(join.invite_expires_at_ms, None);
}

/// S35-round 5: the answer carries the history policy this device enforces
/// for the next join, and the asking side reads a policy it does not know as
/// absent (which shows the history line, as before).
#[tokio::test]
async fn the_answering_device_carries_the_history_policy_a_join_reads() {
    let now = test_now_ms();
    let owner = TestAccount::create("r5-history-policy-owner");
    let target = AccountId::from_bytes([0x24; 32]);
    let room_id = book_club(&owner, now);
    let (_, invite_id) = invite_link(&owner, room_id, target, now + 10);

    let open = open_preview(answer(&owner, room_id, Some(invite_id), now + 20));
    assert_eq!(
        open.ext.history_policy,
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );

    owner
        .app
        .scoped_rooms()
        .set_history_policy(
            owner.device(),
            room_id,
            RoomHistoryEntitlement::FROM_GRANT,
            now + 30,
        )
        .expect("hold a joiner from its grant");
    let from_grant = open_preview(answer(&owner, room_id, Some(invite_id), now + 40));
    assert_eq!(
        from_grant.ext.history_policy,
        Some(RoomHistoryEntitlement::FROM_GRANT)
    );
    assert_eq!(
        ScopedJoinPreviewDetails::from(from_grant.clone()).history_policy,
        Some(RoomHistoryEntitlement::FROM_GRANT)
    );

    let unknown = postcard::from_bytes::<RoomHistoryEntitlement>(&[3])
        .expect("a future policy code decodes as its value");
    let details = ScopedJoinPreviewDetails::from(RoomJoinPreview {
        ext: RoomJoinPreviewExt {
            history_policy: Some(unknown),
            ..Default::default()
        },
        ..from_grant
    });
    assert_eq!(details.history_policy, None, "unknown reads as absent");
}

/// A cancelled, an expired and an unknown invite, and an unknown Space, are
/// told apart.
#[tokio::test]
async fn the_answering_device_tells_cancelled_expired_and_unknown_invites_apart() {
    let now = test_now_ms();
    let owner = TestAccount::create("t8-answer-closed-owner");
    let room_id = book_club(&owner, now);
    let first = AccountId::from_bytes([0x24; 32]);
    let second = AccountId::from_bytes([0x25; 32]);
    let (_, cancelled) = invite_link(&owner, room_id, first, now + 10);
    let (_, lapsing) = invite_link(&owner, room_id, second, now + 20);
    let use_cases = owner.app.scoped_rooms();
    use_cases
        .cancel_invite(owner.device(), room_id, cancelled, now + 30)
        .expect("cancel the first invite");

    let status = |room_id, invite, now_ms| answer(&owner, room_id, invite, now_ms).status;
    let revoked = status(room_id, Some(cancelled), now + 40);
    assert_eq!(revoked, RoomJoinPreviewStatus::REVOKED);
    let state = governance::state(&owner.app, room_id).expect("read the Space");
    let past_expiry = state.invite(lapsing).expect("the invite").expires_at_ms;
    let expired = status(room_id, Some(lapsing), past_expiry);
    assert_eq!(expired, RoomJoinPreviewStatus::EXPIRED);
    let unknown_invite = RoomOperationId::from_bytes([0x77; 32]);
    let unknown = status(room_id, Some(unknown_invite), now + 40);
    assert_eq!(unknown, RoomJoinPreviewStatus::UNKNOWN);
    let unknown_room = status(RoomId::from_bytes([0x78; 32]), None, now + 40);
    assert_eq!(unknown_room, RoomJoinPreviewStatus::UNKNOWN);
}

/// Owner decision (2026-10-25): a Space the account's directory hides here
/// -- a leave another device of the account recorded, while this device's
/// state still shows the membership -- previews, for an invite and a join
/// link alike, byte for byte as a Space this device never held, and the
/// next republish forgets its Space codes.
#[tokio::test]
async fn a_hidden_space_previews_as_one_never_held() {
    let now = test_now_ms();
    let owner = TestAccount::create("t8-answer-hidden-owner");
    let room_id = book_club(&owner, now);
    let kept_room = book_club(&owner, now + 1);
    let target = AccountId::from_bytes([0x24; 32]);
    let (link_text, invite_id) = invite_link(&owner, room_id, target, now + 10);
    let (kept_text, _) = invite_link(&owner, kept_room, target, now + 11);
    let use_cases = owner.app.scoped_rooms();
    use_cases
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::OPEN,
            now + 20,
        )
        .expect("open the Space to requests");
    open_preview(answer(&owner, room_id, Some(invite_id), now + 30));
    open_preview(answer(&owner, room_id, None, now + 30));
    let registry = MemoryShortCodeRegistry::default();
    let expires_at_ms = now + ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS;
    let short_codes = owner.app.short_codes();
    for text in [&link_text, &kept_text] {
        short_codes
            .create_space_code(&registry, text, Some(expires_at_ms), None, now + 30)
            .await
            .expect("share a Space code");
    }

    let state = governance::state(&owner.app, room_id).expect("read the Space");
    let incarnation = state.membership(owner.account_id()).expect("a member");
    use_cases
        .record_space_left(owner.device(), room_id, incarnation, now + 40)
        .expect("record the leave another device made");
    let never_held = RoomId::from_bytes([0x78; 32]);
    for invite in [Some(invite_id), None] {
        let hidden = answer(&owner, room_id, invite, now + 50);
        assert_eq!(hidden.status, RoomJoinPreviewStatus::UNKNOWN);
        let unknown = answer(&owner, never_held, invite, now + 50);
        assert_eq!(
            encode_canonical_body(&hidden).expect("encode"),
            encode_canonical_body(&unknown).expect("encode")
        );
    }
    let report = short_codes
        .republish(&registry, now + 60)
        .await
        .expect("republish");
    assert_eq!((report.expired, report.published), (1, 1));
    let left = short_codes.space_codes(room_id, now + 60).expect("codes");
    assert!(left.is_empty(), "the hidden Space's code is forgotten");
    let kept = short_codes.space_codes(kept_room, now + 60).expect("codes");
    assert_eq!(kept.len(), 1, "a Space still held keeps its code");
}

/// What the local state settles needs no network: a Space the account
/// belongs to, an invite for another account, one that expired, and input
/// that is no link. Anything else is unreachable offline, still named by
/// the link's display hint.
#[tokio::test]
async fn the_local_state_settles_members_foreign_and_expired_links() {
    let now = test_now_ms();
    let owner = TestAccount::create("t8-local-owner");
    let invitee = TestAccount::create("t8-local-invitee");
    let stranger = TestAccount::create("t8-local-stranger");
    let room_id = book_club(&owner, now);
    let (link_text, _) = invite_link(&owner, room_id, invitee.account_id(), now + 10);

    let own = owner.offline(&link_text, now + 20).await;
    let ScopedJoinPreviewStatus::AlreadyMember(Some(details)) = &own.status else {
        panic!("the owner belongs to its Space: {own:?}");
    };
    assert_eq!(details.space_name, "Book club");
    assert_eq!(details.member_count, 1);
    assert_eq!(
        details.history_policy,
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    let link = own.link.expect("the link parsed");
    assert_eq!(link.room_id, room_id);
    assert_eq!(link.kind, ScopedJoinLinkKind::Invite);
    assert_eq!(link.hinted_name.as_deref(), Some("Book club"));
    assert_eq!(link.link_text, link_text);

    let foreign = stranger.offline(&link_text, now + 20).await;
    assert_eq!(foreign.status, ScopedJoinPreviewStatus::NotForYou);

    let past = now + 11 + ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS + ALLOWED_CLOCK_SKEW_MS;
    let expired = invitee.offline(&link_text, past).await;
    assert_eq!(expired.status, ScopedJoinPreviewStatus::Expired);

    let offline = invitee.offline(&link_text, now + 20).await;
    assert_eq!(offline.status, ScopedJoinPreviewStatus::Unreachable);
    let hinted = offline.link.and_then(|link| link.hinted_name);
    assert_eq!(hinted.as_deref(), Some("Book club"));

    for input in ["", "hello", "yapinvite1:AAAA", "yapjoin1:AAAA"] {
        let preview = invitee.offline(input, now).await;
        assert_eq!(preview.link, None, "{input:?}");
        assert_eq!(
            preview.status,
            ScopedJoinPreviewStatus::Invalid,
            "{input:?}"
        );
    }
    let code = invitee.offline("ABCDE-FGHJK", now).await;
    assert_eq!(code.status, ScopedJoinPreviewStatus::Unreachable);
}

/// An invite link and a join link preview over the network; the answer is
/// kept, so a revocation shows only once it lapses; nobody listening is
/// unreachable.
#[tokio::test(start_paused = true)]
async fn links_preview_over_the_network_and_answers_are_kept_a_while() {
    let now = test_now_ms();
    let owner = TestAccount::create("t8-network-owner");
    let invitee = TestAccount::create("t8-network-invitee");
    let room_id = book_club(&owner, now);
    let (invite_text, invite_id) = invite_link(&owner, room_id, invitee.account_id(), now + 10);
    let join_text = join_link(&owner, room_id);

    let network = MemoryNetwork::new();
    serve(&owner, &network);
    let dialer = network.dialer(endpoint_id_of(0x62));
    let cache = ScopedJoinPreviewCache::default();

    let open = preview_over(&invitee, &*dialer, None, &cache, &invite_text).await;
    let ScopedJoinPreviewStatus::Open(details) = &open.status else {
        panic!("the invite is open: {open:?}");
    };
    assert_eq!(details.space_name, "Book club");
    assert_eq!(details.member_count, 1);
    assert_eq!(details.join_policy, RoomScopedJoinPolicy::INVITE_ONLY);
    assert_eq!(
        details.history_policy,
        Some(RoomHistoryEntitlement::ALL_RETAINED)
    );
    assert!(details.invite_expires_at_ms.is_some());
    let kind = open.link.as_ref().map(|link| link.kind);
    assert_eq!(kind, Some(ScopedJoinLinkKind::Invite));

    let join = preview_over(&invitee, &*dialer, None, &cache, &join_text).await;
    assert_eq!(join.status, ScopedJoinPreviewStatus::Revoked);

    let use_cases = owner.app.scoped_rooms();
    use_cases
        .cancel_invite(owner.device(), room_id, invite_id, now + 20)
        .expect("cancel the invite");
    let kept = preview_over(&invitee, &*dialer, None, &cache, &invite_text).await;
    assert_eq!(kept.status, open.status, "the answer is kept");
    tokio::time::sleep(PREVIEW_ANSWER_TTL).await;
    let lapsed = preview_over(&invitee, &*dialer, None, &cache, &invite_text).await;
    assert_eq!(lapsed.status, ScopedJoinPreviewStatus::Revoked);

    let silent = MemoryNetwork::new();
    let nobody = silent.dialer(endpoint_id_of(0x63));
    let fresh = ScopedJoinPreviewCache::default();
    let unanswered = preview_over(&invitee, &*nobody, None, &fresh, &join_text).await;
    assert_eq!(unanswered.status, ScopedJoinPreviewStatus::Unreachable);
    let hinted = unanswered.link.and_then(|link| link.hinted_name);
    assert_eq!(hinted.as_deref(), Some("Book club"));
}

/// D7: the link's device runs a build without join previews, so the preview
/// protocol is refused in the handshake (`PeerLacksProtocol`); the preview
/// says it needs to update, and that answer is kept like any other.
#[tokio::test(start_paused = true)]
async fn a_device_without_join_previews_needs_to_update() {
    struct LacksPreviews;
    impl ScopedDialer for LacksPreviews {
        fn dial<'a>(
            &'a self,
            remote: IrohEndpointAddr,
            alpn: &'a [u8],
        ) -> hub_net::ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
            Box::pin(async move {
                Err(ScopedLinkError::PeerLacksProtocol(
                    hub_net::PeerLacksProtocol::new(remote.id, alpn, None),
                ))
            })
        }
    }

    let now = test_now_ms();
    let owner = TestAccount::create("d7-preview-owner");
    let invitee = TestAccount::create("d7-preview-invitee");
    let room_id = book_club(&owner, now);
    let join_text = join_link(&owner, room_id);
    let cache = ScopedJoinPreviewCache::default();
    let preview = preview_over(&invitee, &LacksPreviews, None, &cache, &join_text).await;
    assert_eq!(preview.status, ScopedJoinPreviewStatus::NeedsUpdate);
    let hinted = preview.link.and_then(|link| link.hinted_name);
    assert_eq!(hinted.as_deref(), Some("Book club"));
}

/// M-06 and hostile audit PR-1: a card previewing with nobody asking dials
/// nothing -- not even a link whose direct addresses are all public and whose
/// relays are the build's own, since that dial would tell the link's author
/// this device's address and when it read the message. It waits for a click
/// and still shows the link's signed name. A preview the user asked for dials
/// the link's public addresses and relays, never the others, and nothing when
/// no public address is left.
#[tokio::test(start_paused = true)]
async fn a_preview_nobody_asked_for_dials_nothing() {
    /// Records each address dialed, then dials `inner`.
    struct Recording {
        inner: Arc<dyn ScopedDialer>,
        dialed: Mutex<Vec<IrohEndpointAddr>>,
    }
    impl ScopedDialer for Recording {
        fn dial<'a>(
            &'a self,
            remote: IrohEndpointAddr,
            alpn: &'a [u8],
        ) -> hub_net::ScopedLinkFuture<'a, Result<Arc<dyn ScopedLink>, ScopedLinkError>> {
            self.dialed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(remote.clone());
            self.inner.dial(remote, alpn)
        }
    }

    let now = test_now_ms();
    let owner = TestAccount::create("m06-preview-owner");
    let invitee = TestAccount::create("m06-preview-invitee");
    let room_id = book_club(&owner, now);
    owner
        .app
        .scoped_rooms()
        .set_join_policy(
            owner.device(),
            room_id,
            RoomScopedJoinPolicy::APPROVAL,
            now + 5,
        )
        .expect("take requests");
    let network = MemoryNetwork::new();
    serve(&owner, &network);
    let dialer = Recording {
        inner: network.dialer(endpoint_id_of(0x62)),
        dialed: Mutex::default(),
    };
    let dialed =
        || std::mem::take(&mut *dialer.dialed.lock().unwrap_or_else(PoisonError::into_inner));
    let bundled = hub_net::BUNDLED_RELAY_URLS[0];
    let stranger = "https://relay.stranger.example";

    for (direct, relays) in [
        // Public addresses and the build's relay: still nothing until a click.
        (
            &["1.1.1.1:4433", "[2606:4700::1111]:4433"][..],
            &[bundled][..],
        ),
        (&["1.1.1.1:4433"][..], &[][..]),
        (&["127.0.0.1:4433"][..], &[][..]),
        (&["1.1.1.1:4433", "192.168.1.20:4433"][..], &[][..]),
        (&["10.0.0.7:4433"][..], &[bundled][..]),
        (&["169.254.10.1:4433"][..], &[][..]),
        (&["[fd00::1]:4433"][..], &[][..]),
        (&["[::1]:4433"][..], &[][..]),
        (&["1.1.1.1:4433"][..], &[stranger][..]),
        (&[][..], &[stranger][..]),
    ] {
        let text = join_link_at(&owner, room_id, hint_at(direct, relays));
        let cache = ScopedJoinPreviewCache::default();
        let unasked = preview_dialing(
            &invitee,
            &dialer,
            None,
            &cache,
            &text,
            ScopedPreviewDial::Unasked,
        )
        .await;
        assert_eq!(
            unasked.status,
            ScopedJoinPreviewStatus::NeedsClick,
            "{direct:?} {relays:?}"
        );
        assert!(
            dialed().is_empty(),
            "nothing dialed for {direct:?} {relays:?}"
        );
        assert_eq!(
            unasked.link.and_then(|link| link.hinted_name).as_deref(),
            Some("Book club"),
            "the card still shows the signed name"
        );
        // A card naming a sender who is no accepted friend dials nothing either.
        let not_friend = preview_dialing(
            &invitee,
            &dialer,
            None,
            &cache,
            &text,
            ScopedPreviewDial::FromFriend(owner.account_id()),
        )
        .await;
        assert_eq!(
            not_friend.status,
            ScopedJoinPreviewStatus::NeedsClick,
            "{direct:?} {relays:?}"
        );
        assert!(dialed().is_empty(), "nothing dialed for a non-friend");
    }

    // The user asks: the public address and the stranger's relay are dialed,
    // the private address never.
    let mixed = join_link_at(
        &owner,
        room_id,
        hint_at(&["1.1.1.1:4433", "192.168.1.20:4433"], &[stranger]),
    );
    let cache = ScopedJoinPreviewCache::default();
    let asked = preview_dialing(
        &invitee,
        &dialer,
        None,
        &cache,
        &mixed,
        ScopedPreviewDial::UserAsked,
    )
    .await;
    assert!(
        matches!(asked.status, ScopedJoinPreviewStatus::Open(_)),
        "{asked:?}"
    );
    let remote = dialed().pop().expect("one dial");
    assert_eq!(
        remote.ip_addrs().copied().collect::<Vec<_>>(),
        vec!["1.1.1.1:4433".parse().unwrap()]
    );
    assert_eq!(
        remote
            .relay_urls()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        vec![format!("{stranger}/")]
    );

    // Only private addresses: even asked, nothing is dialed.
    let loopback = join_link_at(&owner, room_id, hint_at(&["127.0.0.1:4433"], &[]));
    let asked = preview_dialing(
        &invitee,
        &dialer,
        None,
        &ScopedJoinPreviewCache::default(),
        &loopback,
        ScopedPreviewDial::UserAsked,
    )
    .await;
    assert_eq!(asked.status, ScopedJoinPreviewStatus::Unreachable);
    assert!(dialed().is_empty());
}

/// Bots resolve through the preview without dialing the issuer before redemption.
#[tokio::test(start_paused = true)]
async fn bot_inputs_resolve_to_the_same_room_kind_and_signed_link() {
    let now = test_now_ms();
    let owner = TestAccount::create("bot-code-owner");
    let bot = TestAccount::create("bot-code-joiner");
    let rooms = owner.app.scoped_rooms();
    let room = rooms
        .create_space_with_policy(owner.device(), "Book club", RoomScopedJoinPolicy::OPEN, now)
        .unwrap()
        .room_id;
    let (invite, _) = invite_link(&owner, room, bot.account_id(), now + 10);
    let join = rooms
        .create_join_link(
            owner.device(),
            room,
            crate::scoped_room::ScopedJoinLinkOptions {
                expires_in_ms: None,
                max_uses: None,
                requires_approval: false,
            },
            answering_hint(),
            now + 20,
        )
        .unwrap()
        .into_text()
        .unwrap();
    let registry = MemoryShortCodeRegistry::default();
    let network = MemoryNetwork::new();
    let dialer = network.dialer(endpoint_id_of(0x62));
    let cache = ScopedJoinPreviewCache::default();
    for (link, kind, expiry) in [
        (
            invite,
            ScopedJoinLinkKind::Invite,
            Some(now + ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS),
        ),
        (join, ScopedJoinLinkKind::Join, None),
    ] {
        let shared = owner
            .app
            .short_codes()
            .create_space_code(&registry, &link, expiry, None, now + 30)
            .await
            .unwrap();
        let short = shared.short.unwrap().code;
        // Publishing the fixture can warm the crypto cache. Clear this
        // unique code before each spelling so only the preview can reuse it.
        let permanent = shared.code.encode();
        let body = permanent.strip_prefix("YAPPERS:").unwrap();
        for (input, roots) in [
            (short.clone(), 1),
            // The bot host passes the resolved signed link into redemption.
            (link.clone(), 0),
            (permanent.clone(), 0),
            (format!("https://yapp.contact/space#{short}"), 0),
            (format!("https://yapp.contact/space#{body}"), 0),
            (format!("https://yapp.contact/space#{link}"), 0),
            (short.to_lowercase().replace('-', " "), 0),
        ] {
            hub_crypto::forget_record_root_for_test(&short);
            let prior = hub_crypto::record_root_computations_for_test(&short);
            let normalized = ScopedJoinPreviewer::join_input(&input);
            let preview = preview_join(
                &bot.app,
                Some(PreviewNetwork {
                    dialer: &*dialer,
                    registry: Some(&registry),
                    cache: &cache,
                    dial: ScopedPreviewDial::Unasked,
                }),
                &normalized,
                now + 30,
            )
            .await;
            let resolved = preview.link.expect("a resolved Space link");
            assert_eq!(resolved.kind, kind);
            assert_eq!(resolved.room_id, room);
            assert_eq!(resolved.link_text, link);
            assert_eq!(
                hub_crypto::record_root_computations_for_test(&short),
                prior + roots
            );
        }
    }
}

/// A Space code previews as the link it stands for.
#[tokio::test(start_paused = true)]
async fn a_space_code_previews_as_its_link() {
    let now = test_now_ms();
    let owner = TestAccount::create("t8-code-owner");
    let invitee = TestAccount::create("t8-code-invitee");
    let room_id = book_club(&owner, now);
    let (link_text, _) = invite_link(&owner, room_id, invitee.account_id(), now + 10);
    let registry = MemoryShortCodeRegistry::default();
    let expires_at_ms = now + ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS;
    let short_codes = owner.app.short_codes();
    let shared = short_codes
        .create_space_code(&registry, &link_text, Some(expires_at_ms), None, now)
        .await
        .expect("share a Space code");
    let code = shared.code.encode();

    let network = MemoryNetwork::new();
    serve(&owner, &network);
    let dialer = network.dialer(endpoint_id_of(0x62));
    let cache = ScopedJoinPreviewCache::default();
    let preview = preview_over(&invitee, &*dialer, Some(&registry), &cache, &code).await;
    let ScopedJoinPreviewStatus::Open(details) = &preview.status else {
        panic!("the code's invite is open: {preview:?}");
    };
    assert_eq!(details.space_name, "Book club");
    let resolved = preview.link.expect("the code stands for its link");
    assert_eq!(resolved.link_text, link_text);
    assert_eq!(
        resolved.hinted_name.as_deref(),
        Some("Book club"),
        "the code's record keeps the link's signed name"
    );

    registry.set_unreachable(true);
    let fresh = ScopedJoinPreviewCache::default();
    let down = preview_over(&invitee, &*dialer, Some(&registry), &fresh, &code).await;
    assert_eq!(down.status, ScopedJoinPreviewStatus::Unreachable);
    assert_eq!(down.link, None);
}

/// PM-3: recognizing a Space code must not derive any record keys.
#[test]
fn a_space_code_syntax_check_computes_no_record_root() {
    const CODE: &str = "9PZ4R-T2MWB";
    let before = hub_crypto::record_root_computations_for_test(CODE);
    assert!(is_space_code(CODE));
    assert!(is_space_code("YAPPERS:HRGRGG6PDDQHTBVMOZM3YAGDRI"));
    assert!(!is_space_code("not a code"));
    assert_eq!(
        hub_crypto::record_root_computations_for_test(CODE),
        before,
        "is_space_code computes no record root"
    );
}

/// Count the record days requested by this preview alone, independently
/// of other tests warming or evicting entries in the process root cache.
#[derive(Default)]
struct PreviewRecords {
    registry: MemoryShortCodeRegistry,
    days: Mutex<Vec<u32>>,
}

impl ShortCodeRegistry for PreviewRecords {
    fn publish<'a>(
        &'a self,
        _: &'a [u8; 32],
        _: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        unreachable!("a preview never publishes")
    }

    fn resolve<'a>(
        &'a self,
        _: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        unreachable!("the registry answers complete tickets")
    }

    fn resolve_ticket<'a>(
        &'a self,
        code: ShortCodeLookup<'a>,
        now_ms: u64,
    ) -> ShortCodeRegistryFuture<'a, Result<hub_crypto::OpenedShortTicket, ShortCodeLookupError>>
    {
        if let ShortCodeLookup::Short(records) = &code {
            self.days.lock().unwrap().push(records.day());
        }
        self.registry.resolve_ticket(code, now_ms)
    }
}

impl PreviewRecords {
    /// Check a cold lookup, then the same code spelled differently. Evict only
    /// this fixture's roots both times so a warm process cache cannot hide a
    /// second lookup. The per-code counter and the registry must both agree.
    async fn check_preview(
        &self,
        account: &TestAccount,
        code: &str,
        at: u64,
        dial: ScopedPreviewDial,
        days: &[u32],
    ) -> ScopedJoinPreview {
        let network = MemoryNetwork::new();
        let dialer = network.dialer(endpoint_id_of(0x62));
        let cache = ScopedJoinPreviewCache::default();
        self.days.lock().unwrap().clear();
        let before = hub_crypto::record_root_computations_for_test(code);
        let mut first = None;
        for spelling in [code.to_owned(), code.to_lowercase().replace('-', " ")] {
            hub_crypto::forget_record_root_for_test(code);
            let preview = preview_join(
                &account.app,
                Some(PreviewNetwork {
                    dialer: &*dialer,
                    registry: Some(self),
                    cache: &cache,
                    dial,
                }),
                &spelling,
                at,
            )
            .await;
            assert_eq!(self.days.lock().unwrap().as_slice(), days);
            assert_eq!(
                hub_crypto::record_root_computations_for_test(code) - before,
                days.len() as u64,
                "one root per requested day, none for the cached spelling"
            );
            if let Some(previous) = &first {
                assert_eq!(&preview, previous);
            } else {
                first = Some(preview);
            }
        }
        first.unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn a_short_code_preview_parses_once_and_a_cached_answer_parses_none() {
    let now = test_now_ms();
    let owner = TestAccount::create("same-day-owner");
    let invitee = TestAccount::create("same-day-invitee");
    let room = book_club(&owner, now);
    let (link, _) = invite_link(&owner, room, invitee.account_id(), now + 10);
    let records = PreviewRecords::default();
    let shared = owner
        .app
        .short_codes()
        .create_space_code(
            &records.registry,
            &link,
            Some(now + ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS),
            None,
            now + 20,
        )
        .await
        .unwrap();
    let preview = records
        .check_preview(
            &invitee,
            &shared.short.unwrap().code,
            now + 20,
            ScopedPreviewDial::UserAsked,
            &[hub_crypto::short_code_record_day(now + 20)],
        )
        .await;
    assert_eq!(preview.link.unwrap().link_text, link);
}

/// A miss costs today's and yesterday's roots. A cached negative answer
/// costs neither, even when both underlying roots have been evicted.
#[tokio::test(start_paused = true)]
async fn a_missing_short_code_checks_two_days_and_a_cached_miss_checks_none() {
    let now = test_now_ms();
    let today = hub_crypto::short_code_record_day(now);
    let invitee = TestAccount::create("pm3-short-preview");
    let mut entropy = hub_crypto::OsEntropy;
    let publisher = hub_crypto::ShortCodePublisher::generate(&mut entropy).unwrap();
    let secret = hub_crypto::generate_code_secret(&mut entropy).unwrap();
    let code = hub_crypto::ShortCode::bind(
        &publisher.public_key(),
        &secret,
        now + hub_crypto::SHORT_CODE_MAX_LIFETIME_MS,
        hub_crypto::CodeSubject::None,
    )
    .unwrap()
    .display();
    for dial in [ScopedPreviewDial::UserAsked, ScopedPreviewDial::Unasked] {
        let preview = PreviewRecords::default()
            .check_preview(&invitee, &code, now, dial, &[today, today - 1])
            .await;
        assert_eq!(preview.status, ScopedJoinPreviewStatus::Invalid);
        assert!(preview.link.is_none());
    }
}

/// Only the first day is published synchronously. The issuer goes offline
/// before the republisher can write the next day's records.
#[tokio::test(start_paused = true)]
async fn a_short_code_preview_resolves_yesterdays_only_ticket_after_midnight() {
    use hub_core::time::UTC_DAY_MS;

    let now = test_now_ms();
    let owner = TestAccount::create("rollover-owner");
    let invitee = TestAccount::create("rollover-invitee");
    let room_id = book_club(&owner, now);
    let (link, _) = invite_link(&owner, room_id, invitee.account_id(), now + 10);
    let records = PreviewRecords::default();
    let codes = owner.app.short_codes();
    let midnight = (now / UTC_DAY_MS + 1) * UTC_DAY_MS;
    let published = midnight - UTC_DAY_MS / 24;
    let after = midnight + 60_000;
    let shared = codes
        .create_space_code(
            &records.registry,
            &link,
            Some(now + ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS),
            None,
            published,
        )
        .await
        .unwrap();
    let code = shared.short.unwrap().code;
    let day = hub_crypto::short_code_record_day(published);
    // The same signed invite must resolve even with no answering peer.
    for dial in [ScopedPreviewDial::UserAsked, ScopedPreviewDial::Unasked] {
        let preview = records
            .check_preview(&invitee, &code, after, dial, &[day + 1, day])
            .await;
        let resolved = preview.link.expect("the signed invite is still live");
        assert_eq!(resolved.room_id, room_id);
        assert_eq!(resolved.link_text, link);
    }

    // Revocation today must cover the ticket that is still live yesterday,
    // even before the previous day's retirement is republished.
    assert!(codes.revoke_space_code(&shared.code).unwrap());
    assert_eq!(
        codes
            .retire_pending(&records.registry, after)
            .await
            .unwrap(),
        2
    );
    let retired = records
        .check_preview(
            &invitee,
            &code,
            after,
            ScopedPreviewDial::UserAsked,
            &[day + 1],
        )
        .await;
    assert_eq!(retired.status, ScopedJoinPreviewStatus::Invalid);
    assert!(retired.link.is_none());
}

/// An asking endpoint is answered at most `PREVIEWS_PER_PEER` times a
/// window, and again once the window ends; another asker is not held back.
#[tokio::test(start_paused = true)]
async fn previews_are_limited_per_asking_endpoint() {
    let mut limiter = PreviewLimiter::default();
    let asker = endpoint_id_of(0x64);
    let other = endpoint_id_of(0x65);
    for _ in 0..PREVIEWS_PER_PEER {
        assert!(limiter.allow(asker, Instant::now()));
    }
    assert!(!limiter.allow(asker, Instant::now()));
    assert!(limiter.allow(other, Instant::now()));
    tokio::time::advance(PREVIEW_PEER_WINDOW + Duration::from_millis(1)).await;
    assert!(limiter.allow(asker, Instant::now()));
}

/// Hostile audit PR-2: a stranger cannot hold every answering slot by
/// connecting and staying silent. The request is read under
/// [`PREVIEW_READ_TIMEOUT`] before a slot is taken, so four links that never
/// send leave the answering device free to answer a fifth that asks.
#[tokio::test(start_paused = true)]
async fn silent_links_hold_no_preview_slot() {
    let now = test_now_ms();
    let owner = TestAccount::create("pr2-silent-owner");
    let target = AccountId::from_bytes([0x24; 32]);
    let room_id = book_club(&owner, now);
    let (_, invite_id) = invite_link(&owner, room_id, target, now + 10);

    let network = MemoryNetwork::new();
    serve(&owner, &network);
    let remote = IrohEndpointAddr::new(answering_secret().public());
    let silent = network.dialer(endpoint_id_of(0x62));
    let mut held = Vec::new();
    for _ in 0..PREVIEW_CONCURRENCY {
        held.push(
            silent
                .dial(remote.clone(), ROOM_JOIN_PREVIEW_ALPN)
                .await
                .expect("a silent link"),
        );
    }

    let request = RoomJoinPreviewRequest {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id,
        invite_operation_id: Some(invite_id),
    };
    let asker = network.dialer(endpoint_id_of(0x63));
    let link = asker
        .dial(remote, ROOM_JOIN_PREVIEW_ALPN)
        .await
        .expect("the fifth link");
    let answered = tokio::time::timeout(PREVIEW_SERVE_DEADLINE, async {
        let (mut send, mut recv) = link.open_bi().await.expect("open a stream");
        write_body(&mut send, &request)
            .await
            .expect("write the request");
        read_body::<RoomJoinPreviewResponse>(&mut recv)
            .await
            .expect("read the answer")
    })
    .await
    .expect("the fifth preview is answered while four links stay silent");
    assert_eq!(answered.status, RoomJoinPreviewStatus::OPEN);
    link.close(PREVIEW_CLOSE_DONE, b"");
    drop(held);
}

/// A direct source in the /24 `10.n.0.0`.
fn numbered_source(n: usize) -> SourceAddress {
    let n = u8::try_from(n).expect("a small source number");
    SourceAddress::of(Some([10, n, 0, 1].into()))
}

/// Hostile review of PR-2 and external findings 5, A4: the answering device
/// waits on at most [`PREVIEW_READS`] connections for their request and on at
/// most [`PREVIEW_READS_PER_SOURCE`] from one source, never refusing a new one:
/// an endpoint's new connection ends its own silent one, a source past its
/// share ends its own oldest, and with every place taken the busiest source
/// gives one up, so one source's flood never takes another source's place.
#[test]
fn a_source_flooding_unread_connections_leaves_room_for_others() {
    /// Starts a read the way `PreviewAdmission::start_read` does; returns
    /// the one it ended.
    fn start(
        waiting: &mut Vec<(IrohEndpointId, SourceAddress)>,
        peer: IrohEndpointId,
        source: SourceAddress,
    ) -> Option<(IrohEndpointId, SourceAddress)> {
        let ended = read_to_end(waiting, peer, source).map(|index| waiting.remove(index));
        waiting.push((peer, source));
        ended
    }
    let flooder = SourceAddress::of(Some([203, 0, 113, 7].into()));
    let mut waiting = Vec::new();
    for n in 0..PREVIEW_READS_PER_SOURCE {
        assert_eq!(start(&mut waiting, endpoint_id_of(n as u8), flooder), None);
    }
    let first = waiting[0];
    assert_eq!(
        start(&mut waiting, endpoint_id_of(0x40), flooder),
        Some(first),
        "past its share a source ends its own oldest"
    );
    for n in 0..PREVIEW_READS - PREVIEW_READS_PER_SOURCE {
        let ended = start(
            &mut waiting,
            endpoint_id_of(0x80 + n as u8),
            numbered_source(n),
        );
        assert_eq!(ended, None, "another source still gets a place");
    }
    let ended = start(
        &mut waiting,
        endpoint_id_of(0xf0),
        numbered_source(PREVIEW_READS),
    )
    .expect("every place is taken");
    assert_eq!(ended.1, flooder, "the busiest source gives one up");
    assert_eq!(waiting.len(), PREVIEW_READS);
    let own = endpoint_id_of(0x85);
    let before = waiting.len();
    assert_eq!(
        start(&mut waiting, own, numbered_source(5)),
        Some((own, numbered_source(5))),
        "an endpoint's new connection ends its own silent one"
    );
    assert_eq!(waiting.len(), before);
}

/// Hostile audit of land/c2: two sources -- every relayed asker together and
/// one direct /24 -- never hold every answering slot: a direct source holds
/// one at a time and the relayed bucket its own share, so a third source is
/// still answered.
#[tokio::test(start_paused = true)]
async fn two_sources_never_hold_every_preview_slot() {
    let admission = Arc::new(PreviewAdmission::default());
    let now = Instant::now();
    let relayed = SourceAddress::of(None);
    let direct = numbered_source(1);
    let held: Vec<PreviewSlot> = (0..2 * PREVIEW_CONCURRENCY)
        .filter_map(|n| {
            let source = if n.is_multiple_of(2) { relayed } else { direct };
            admission.try_admit(endpoint_id_of(0x20 + n as u8), source, now)
        })
        .collect();
    assert!(
        held.len() < PREVIEW_CONCURRENCY,
        "{} slots held",
        held.len()
    );
    assert!(
        admission
            .try_admit(endpoint_id_of(0x60), numbered_source(2), now)
            .is_some(),
        "a third source is answered"
    );
}

/// Hostile review of PR-2: a request answered `BUSY` for want of a slot
/// spends none of its asker's window, so a busy moment never locks an honest
/// asker out for the rest of the window.
#[tokio::test(start_paused = true)]
async fn a_busy_answer_spends_none_of_the_askers_window() {
    let admission = Arc::new(PreviewAdmission::default());
    let now = Instant::now();
    let slots: Vec<PreviewSlot> = (0..PREVIEW_CONCURRENCY)
        .map(|n| {
            admission
                .try_admit(endpoint_id_of(0x70 + n as u8), numbered_source(n), now)
                .expect("a free slot")
        })
        .collect();
    let asker = endpoint_id_of(0x66);
    let source = numbered_source(PREVIEW_CONCURRENCY);
    for _ in 0..PREVIEWS_PER_PEER {
        assert!(
            admission.try_admit(asker, source, now).is_none(),
            "every slot is taken"
        );
    }
    drop(slots);
    assert!(
        admission.try_admit(asker, source, now).is_some(),
        "the busy answers spent none of the asker's window"
    );
}

/// External findings 5, A4: strangers who open preview connections and never ask hold no
/// answering slot from an honest asker -- each new connection takes the slot of the oldest one
/// still silent -- so the honest preview is answered, not refused as unreachable.
#[tokio::test(start_paused = true)]
async fn silent_preview_connections_never_crowd_out_an_honest_asker() {
    let now = test_now_ms();
    let owner = TestAccount::create("a4-owner");
    let invitee = TestAccount::create("a4-invitee");
    let room_id = book_club(&owner, now);
    let join_text = join_link(&owner, room_id);
    let network = MemoryNetwork::new();
    serve(&owner, &network);
    let remote = hub_net::IrohEndpointAddr::new(answering_secret().public());
    let mut silent = Vec::new();
    for byte in 0..u8::try_from(PREVIEW_CONCURRENCY * 2).unwrap() {
        let dialer = network.dialer(endpoint_id_of(0x70 + byte));
        silent.push(
            dialer
                .dial(remote.clone(), ROOM_JOIN_PREVIEW_ALPN)
                .await
                .expect("a silent stranger connects"),
        );
        tokio::task::yield_now().await;
    }
    let dialer = network.dialer(endpoint_id_of(0x62));
    let cache = ScopedJoinPreviewCache::default();
    let join = preview_over(&invitee, &*dialer, None, &cache, &join_text).await;
    assert_eq!(join.status, ScopedJoinPreviewStatus::Revoked, "answered");
    drop(silent);
}

/// External findings 5, A4: a flood of fresh asking endpoints never makes the answering
/// device refuse a new honest one; the oldest window is forgotten to make room.
#[tokio::test(start_paused = true)]
async fn many_asking_endpoints_never_lock_a_new_one_out() {
    let mut limiter = PreviewLimiter::default();
    for index in 0..PREVIEW_PEERS_TRACKED * 2 {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        assert!(limiter.allow(IrohEndpointId::from_bytes(bytes), Instant::now()));
    }
    assert!(limiter.allow(endpoint_id_of(0x64), Instant::now()));
    assert!(limiter.windows.len() <= PREVIEW_PEERS_TRACKED);
}

/// A join link's Space code lives as long as the link: with no expiry it is
/// republished pass after pass, and once the link is revoked the next pass
/// forgets it, so nobody republishes it any more.
#[tokio::test(start_paused = true)]
async fn a_join_link_code_ends_when_its_link_is_revoked() {
    let now = test_now_ms();
    let owner = TestAccount::create("code-link-owner");
    let room_id = book_club(&owner, now);
    let use_cases = owner.app.scoped_rooms();
    use_cases
        .set_join_policy(owner.device(), room_id, RoomScopedJoinPolicy::OPEN, now + 5)
        .expect("open the Space to requests");
    let link = use_cases
        .create_join_link(
            owner.device(),
            room_id,
            crate::scoped_room::ScopedJoinLinkOptions {
                expires_in_ms: None,
                max_uses: None,
                requires_approval: false,
            },
            answering_hint(),
            now + 10,
        )
        .expect("create a join link");
    let link_operation_id = link.link_operation_id();
    let link_text = link.into_text().expect("a join link");
    let registry = MemoryShortCodeRegistry::default();
    let short_codes = owner.app.short_codes();
    let shared = short_codes
        .create_space_code(&registry, &link_text, None, None, now + 20)
        .await
        .expect("share the link's code");
    assert_eq!(shared.expires_at_ms, None);
    let kept = short_codes
        .republish(&registry, now + 30)
        .await
        .expect("republish");
    assert_eq!((kept.published, kept.expired), (1, 0));

    use_cases
        .revoke_join_link(owner.device(), room_id, link_operation_id, now + 40)
        .expect("revoke the link");
    let after = short_codes
        .republish(&registry, now + 50)
        .await
        .expect("republish");
    assert_eq!((after.published, after.expired), (0, 1));
    assert!(
        short_codes
            .space_codes(room_id, now + 50)
            .expect("read the codes")
            .is_empty()
    );
}

/// Review (join preview, MAJOR): an attacker spraying fresh IPv6 /64s from one /56 never
/// starves an honest asker. Its /64s are one source (keyed by `SourceAddress::wide`, the /48),
/// so it is the busiest and gives up its own reads; and among equally busy sources the one
/// waiting longest gives way, never the newest read.
#[test]
fn a_spray_of_fresh_sources_never_ends_an_honest_read() {
    fn start(
        waiting: &mut Vec<(IrohEndpointId, SourceAddress)>,
        peer: IrohEndpointId,
        source: SourceAddress,
    ) -> Option<(IrohEndpointId, SourceAddress)> {
        let ended = read_to_end(waiting, peer, source).map(|index| waiting.remove(index));
        waiting.push((peer, source));
        ended
    }
    let sprayed = |n: u16| {
        let ip = std::net::Ipv6Addr::new(0x2001, 0xdb8, 0x77, n, 0, 0, 0, 1);
        SourceAddress::of(Some(ip.into())).wide()
    };
    let honest = SourceAddress::of(Some([198, 51, 100, 9].into())).wide();
    let honest_peer = endpoint_id_of(0xee);
    let mut waiting = vec![(honest_peer, honest)];
    for n in 0..(4 * PREVIEW_READS) {
        let peer = endpoint_id_of((n % 200) as u8);
        if let Some(ended) = start(&mut waiting, peer, sprayed(n as u16)) {
            assert_ne!(ended.0, honest_peer, "round {n}: the honest read was ended");
        }
    }
    assert!(waiting.iter().any(|read| read.0 == honest_peer));

    // Equally busy sources: the one waiting longest gives way.
    let mut waiting: Vec<_> = (0..PREVIEW_READS)
        .map(|n| (endpoint_id_of(n as u8), numbered_source(n)))
        .collect();
    let oldest = waiting[0];
    assert_eq!(
        start(
            &mut waiting,
            endpoint_id_of(0xf1),
            numbered_source(PREVIEW_READS)
        ),
        Some(oldest)
    );
}
