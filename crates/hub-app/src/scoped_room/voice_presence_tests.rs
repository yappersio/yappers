//! In-process tests for plan slice V4: voice channels and voice presence
//! (`super::voice_presence`) over `hub_net::scoped_link::MemoryNetwork` with
//! a paused clock, which also moves the presence clock
//! (`voice_presence::presence_now_ms`), so heartbeats and expiry run on
//! virtual time. Some tests run real sessions on both sides; others drive a
//! member's side of a session with the owner by hand ([`ManualPeer`]), so a
//! test writes voice state frames of its own -- stale, forged or requests --
//! and sees every frame the owner's session sends back.
//!
//! `TestAccount`, `dial_pair`, `invite_and_join`, `handshake_with_owner`,
//! `session_with_owner`, `ManualPeer` and `settle` are trimmed copies of
//! `gossip_tests.rs`'s own helpers, per the convention of copying rather than
//! sharing across sibling test modules; [`fresh_join`] is a copy of
//! `space_presence_tests.rs`'s own. Operations are authored at small
//! fixed times, as `gossip_tests.rs`'s hand-driven tests author them: no
//! session runtime stamps wall time on a dial here.

use std::{sync::Arc, time::Duration};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId, RoomScopeId},
    message::MessageType,
    presence_state::{
        PresenceFlags, PresenceIncarnation, PresenceStateExt, PresenceStateUnsigned,
        SignedPresenceState,
    },
    room_scope::derive_room_scope_id,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_session::{
        ROOM_SCOPED_SESSION_ALPN, RoomScopedFrame, RoomScopedFrameKind, RoomScopedVoiceStates,
    },
    voice_state::{
        PublishedTracks, SignedVoiceState, VoiceJoinId, VoiceStateExt, VoiceStateFlags,
        VoiceStateUnsigned,
    },
    wire::{Ed25519Signature, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener, ScopedSendStream,
    read_frame_generic, write_frame_generic,
};
use hub_room::{GovernanceState, ScopedRejectReason, ScopedVoiceStanding};
use hub_store::LocalIdentity;
use tokio::sync::mpsc;

use crate::{HubApp, InitialVaultProtector};

use super::{
    EstablishedScopedSession, ScopedInviteTicket, ScopedRoomError, authoring, governance, join,
    scoped_session_accept, scoped_session_initiate, space_presence, sync, voice_presence,
};

/// Bound on waiting for what the live path delivers: well inside a
/// heartbeat, so no heartbeat can be what delivered it.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// How long a test listens for something that must never arrive: past a
/// heartbeat and an anti-entropy round.
const QUIET: Duration = Duration::from_secs(35);

/// Bound on a hand-driven member reading one frame: longer than any test
/// here runs.
const FRAME_BOUND: Duration = Duration::from_secs(600);

/// One locally created account plus its data directory, closed over its own
/// `HubApp`, with an owned `Arc<DeviceKeyBundle>` moved out of its vault
/// session by binding one throwaway `LocalOnly` endpoint.
struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

impl TestAccount {
    async fn create(password: &str) -> Self {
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
        let node = unlocked
            .bind(EndpointMode::LocalOnly)
            .await
            .expect("bind a throwaway endpoint for its device key bundle");
        let device = node.shared_signing_device();
        Self {
            _dir: dir,
            app,
            identity,
            device,
        }
    }

    fn account_id(&self) -> AccountId {
        self.identity.account_id()
    }

    /// The iroh endpoint this device's manifest entry names (TH-35).
    fn endpoint_id(&self) -> hub_core::ids::IrohEndpointId {
        self.identity.iroh_endpoint_id()
    }
}

/// TH-35: one connected pair of `ScopedLink`s between two given endpoints --
/// the ones two devices' manifest entries name, as a session requires.
async fn dial_between(
    network: &MemoryNetwork,
    dialer_id: hub_core::ids::IrohEndpointId,
    listener_id: hub_core::ids::IrohEndpointId,
) -> (Arc<dyn ScopedLink>, Arc<dyn ScopedLink>) {
    let listener_public =
        iroh::EndpointId::from_bytes(listener_id.as_bytes()).expect("a valid endpoint key");
    let listener = network.listen(listener_id, ROOM_SCOPED_SESSION_ALPN);
    let dialer = network.dialer(dialer_id);
    let (dial_result, accept_result) = tokio::join!(
        dialer.dial(
            iroh::EndpointAddr::new(listener_public),
            ROOM_SCOPED_SESSION_ALPN
        ),
        listener.accept()
    );
    (
        dial_result.expect("dial scoped link"),
        accept_result.expect("accept scoped link"),
    )
}

/// Invites `member` into `owner`'s Space and admits its acceptance into
/// `owner`'s store, `member` importing the Space's history first. Returns
/// the acceptance's operation id.
fn invite_and_join(
    owner: &TestAccount,
    member: &TestAccount,
    room_id: RoomId,
    base_ms: u64,
) -> RoomOperationId {
    let ticket = owner
        .app
        .scoped_rooms()
        .invite(&owner.device, room_id, member.account_id(), base_ms + 10)
        .expect("invite member");
    let space_ops =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .expect("read owner's space scope operations");
    member
        .app
        .scoped_rooms()
        .import_operations(room_id, space_ops, Vec::new())
        .expect("member imports space ops");
    let request = member
        .app
        .scoped_rooms()
        .request_join(&member.device, &ticket, base_ms + 20)
        .expect("build join request");
    let accept_op = member
        .app
        .scoped_rooms()
        .accept_join(&member.device, &ticket, request, base_ms + 30)
        .expect("member accepts invite");
    let report = owner
        .app
        .scoped_rooms()
        .import_operations(room_id, vec![accept_op.clone()], Vec::new())
        .expect("owner imports acceptance");
    assert!(report.admitted.contains(&accept_op.unsigned.operation_id));
    accept_op.unsigned.operation_id
}

/// One Space `owner` creates, every account of `members` invited and
/// admitted in `owner`'s store, each pair holding the other's authority.
/// Returns the room and each member's acceptance, in `members`' order.
fn space_with_members(
    owner: &TestAccount,
    members: &[&TestAccount],
    base_ms: u64,
) -> (RoomId, Vec<RoomOperationId>) {
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    let mut everyone: Vec<&TestAccount> = vec![owner];
    everyone.extend(members.iter().copied());
    for a in &everyone {
        for b in &everyone {
            if a.account_id() == b.account_id() {
                continue;
            }
            a.app.scoped_rooms().register_account_authority(
                b.app
                    .scoped_rooms()
                    .local_account_authority(room_id)
                    .expect("peer local authority"),
            );
        }
    }
    let mut step_ms = base_ms + 100;
    let mut memberships = Vec::with_capacity(members.len());
    for member in members {
        memberships.push(invite_and_join(owner, member, room_id, step_ms));
        step_ms += 100;
    }
    (room_id, memberships)
}

/// A voice channel every member reads and speaks in, `owner` creates.
fn open_voice_channel(
    owner: &TestAccount,
    room_id: RoomId,
    name: &str,
    now_ms: u64,
) -> RoomChannelId {
    owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room_id,
            name,
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_WRITE,
            )],
            now_ms,
        )
        .expect("create an open voice channel")
}

/// The topic a channel's voice states travel on: its authority scope's id.
fn channel_topic(room_id: RoomId, channel_id: RoomChannelId) -> RoomScopeId {
    derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))
        .expect("derive the channel's topic")
}

/// Whether `account`'s own folded state knows `channel_id`.
fn knows_channel(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> bool {
    governance::state(&account.app, room_id).is_ok_and(|state| state.channel(channel_id).is_some())
}

/// Who `account`'s book shows in `channel_id` now -- a lock and a map walk,
/// cheap enough to poll.
fn in_voice(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> Vec<AccountId> {
    account
        .app
        .scoped_room_runtime
        .voice_presence()
        .participants(room_id, channel_id)
        .iter()
        .map(|participant| participant.account_id)
        .collect()
}

/// Whether `account`'s book holds any state of `participant` in `room_id`.
fn holds_state(account: &TestAccount, room_id: RoomId, participant: AccountId) -> bool {
    account
        .app
        .scoped_room_runtime
        .voice_presence()
        .holds_state_of(room_id, participant)
}

/// Waits until `done` holds, checking every 10 ms of virtual time for at most
/// `within`, and fails at once should any of `sessions` end first. `false`
/// when the bound passes first.
async fn eventually(
    within: Duration,
    sessions: &[&sync::ScopedSyncHandle],
    mut done: impl FnMut() -> bool,
) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        assert!(
            sessions.iter().all(|session| !session.is_finished()),
            "a session ended"
        );
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Cooperatively yields long enough for already-queued, non-timer work to
/// settle, without advancing the clock.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// The presence clock's now.
fn presence_now_ms() -> u64 {
    voice_presence::presence_now_ms().expect("the presence clock is available")
}

/// A state of `account`'s device in `channel_id`, signed by it.
fn signed_state(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
    join_id: VoiceJoinId,
    sequence: u64,
    flags: VoiceStateFlags,
    created_at_ms: u64,
) -> SignedVoiceState {
    account
        .device
        .sign_voice_state(VoiceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            account_id: account.account_id(),
            device_id: account.device.device_id(),
            device_generation: account.device.generation(),
            join_id,
            sequence,
            flags,
            created_at_ms,
            ext: VoiceStateExt::default(),
        })
        .expect("sign a voice state")
}

/// A `VoiceState` frame of `states` on `topic`.
fn voice_states(topic: RoomScopeId, states: Vec<SignedVoiceState>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::VoiceState {
        topic,
        states: RoomScopedVoiceStates::new(states).expect("bounded voice states"),
    }
}

/// The state of `account_id` a `VoiceState` frame carries, if `kind` is one
/// carrying any.
fn carried_state(kind: &RoomScopedFrameKind, account_id: AccountId) -> Option<VoiceStateUnsigned> {
    let RoomScopedFrameKind::VoiceState { states, .. } = kind else {
        return None;
    };
    states
        .as_slice()
        .iter()
        .find(|state| state.unsigned.account_id == account_id)
        .map(|state| state.unsigned.clone())
}

/// Whether `kind` shows anything of the voice channel `topic` names: its
/// states, or a request for them.
fn touches_voice(kind: &RoomScopedFrameKind, topic: RoomScopeId) -> bool {
    match kind {
        RoomScopedFrameKind::VoiceState { topic: sent, .. }
        | RoomScopedFrameKind::VoiceStateRequest { topic: sent } => *sent == topic,
        _ => false,
    }
}

/// Completes a real handshake between `member`, dialing, and `owner` over a
/// fresh link pair, and starts `owner`'s sync loop -- which only accepts the
/// sync stream, so it runs once `member` opens and writes to it. Returns
/// `member`'s link and established session, and `owner`'s session handle.
async fn handshake_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    _seeds: (u8, u8),
) -> (
    Arc<dyn ScopedLink>,
    EstablishedScopedSession,
    sync::ScopedSyncHandle,
) {
    let (member_link, owner_link) =
        dial_between(network, member.endpoint_id(), owner.endpoint_id()).await;
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &member.app,
            member_link.clone(),
            room_id,
            &member.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    let owner_session = sync::spawn_scoped_sync(
        Arc::clone(&owner.app),
        owner_link,
        accepted.expect("the owner accepts"),
        Arc::clone(&owner.device),
    );
    (
        member_link,
        initiated.expect("the member initiates"),
        owner_session,
    )
}

/// `joiner`, holding nothing of `room_id` but `ticket`, runs a real
/// handshake and join exchange with `owner` over a fresh link pair, as a
/// device redeeming an invite does: its session starts before it holds the
/// Space's state. Returns the owner's session handle, then the joiner's.
async fn fresh_join(
    network: &MemoryNetwork,
    owner: &TestAccount,
    joiner: &TestAccount,
    room_id: RoomId,
    ticket: &ScopedInviteTicket,
    _seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (joiner_link, owner_link) =
        dial_between(network, joiner.endpoint_id(), owner.endpoint_id()).await;
    let (initiated, accepted) = tokio::join!(
        scoped_session_initiate(
            &joiner.app,
            joiner_link.clone(),
            room_id,
            &joiner.device,
            2_000
        ),
        scoped_session_accept(&owner.app, owner_link.clone(), &owner.device, 2_000),
    );
    let (joined, admitted) = tokio::join!(
        join::establish_and_join_scoped_session(
            Arc::clone(&joiner.app),
            joiner_link,
            initiated.expect("the joiner initiates"),
            Arc::clone(&joiner.device),
            Some(ticket),
            2_100,
        ),
        join::establish_and_join_scoped_session(
            Arc::clone(&owner.app),
            owner_link,
            accepted.expect("the owner accepts"),
            Arc::clone(&owner.device),
            None,
            2_100,
        ),
    );
    (
        admitted.expect("the owner admits the join"),
        joined.expect("the joiner joins"),
    )
}

/// A real session between `member` and `owner`, each side running its own
/// sync loop; returns `member`'s handle, then `owner`'s.
async fn session_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
    let (link, session, owner_session) =
        handshake_with_owner(network, member, owner, room_id, seeds).await;
    let member_session = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        link,
        session,
        Arc::clone(&member.device),
    );
    (member_session, owner_session)
}

/// A member's side of a session with the owner, driven by hand (see the
/// module doc): the member completes a real handshake as the dialer, the
/// owner runs its real session, and every frame the owner sends arrives on
/// `frames`.
struct ManualPeer {
    _link: Arc<dyn ScopedLink>,
    send: ScopedSendStream,
    frames: mpsc::UnboundedReceiver<RoomScopedFrameKind>,
    owner_session: sync::ScopedSyncHandle,
}

impl ManualPeer {
    async fn connect(
        network: &MemoryNetwork,
        member: &TestAccount,
        owner: &TestAccount,
        room_id: RoomId,
        seeds: (u8, u8),
    ) -> Self {
        let (link, _session, owner_session) =
            handshake_with_owner(network, member, owner, room_id, seeds).await;
        let (send, mut recv) = link.open_bi().await.expect("open the sync stream");
        let (frames_tx, frames) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            loop {
                let read = read_frame_generic(&mut recv, &[MessageType::RoomScoped], FRAME_BOUND);
                let Ok(frame) = read.await else {
                    return;
                };
                let Ok(frame) = decode_canonical_body::<RoomScopedFrame>(frame.body()) else {
                    return;
                };
                if frames_tx.send(frame.kind).is_err() {
                    return;
                }
            }
        });
        Self {
            _link: link,
            send,
            frames,
            owner_session,
        }
    }

    /// Writes one frame to the owner; the first one starts its session.
    async fn write(&mut self, kind: RoomScopedFrameKind) {
        let frame = RoomScopedFrame {
            version: WireVersion::new(),
            kind,
        };
        let body = encode_canonical_body(&frame).expect("encode a frame");
        write_frame_generic(&mut self.send, MessageType::RoomScoped, &body, LIVE_BOUND)
            .await
            .expect("write a frame");
    }

    /// What `wanted` picks from the next frame the owner sends that it picks
    /// anything from, skipping the others; `None` when no such frame arrives
    /// within `within` of virtual time, or the owner's session ended.
    async fn next_frame<T>(
        &mut self,
        within: Duration,
        mut wanted: impl FnMut(&RoomScopedFrameKind) -> Option<T>,
    ) -> Option<T> {
        let frames = &mut self.frames;
        tokio::time::timeout(within, async move {
            loop {
                let kind = frames.recv().await?;
                if let Some(found) = wanted(&kind) {
                    return Some(found);
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    /// Writes `kind` as the first frame, and waits until the owner's session
    /// has started, which its opening heads round shows.
    async fn start(&mut self, kind: RoomScopedFrameKind) {
        self.write(kind).await;
        let started = self
            .next_frame(LIVE_BOUND, |kind| {
                matches!(kind, RoomScopedFrameKind::Heads { .. }).then_some(())
            })
            .await;
        assert!(started.is_some(), "the owner's session never started");
    }

    async fn stop(self) {
        let _ = self.owner_session.stop().await;
    }
}

/// Plan slice V4: a voice channel names its type and the local account's
/// standing in the channel list, carries no content, and only a voice
/// channel can be joined.
#[tokio::test(start_paused = true)]
async fn voice_channel_names_its_type_and_refuses_text() {
    let owner = TestAccount::create("v4-type-owner").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let text = rooms
        .create_channel(&owner.device, room_id, "general", 1_010)
        .expect("create a text channel");
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_020);

    let channels = rooms.channels(room_id).expect("list channels");
    let kind_of = |channel_id: RoomChannelId| {
        channels
            .iter()
            .find(|summary| summary.channel_id == channel_id)
            .map(|summary| (summary.channel_type, summary.voice_standing))
            .expect("the channel is listed")
    };
    assert_eq!(kind_of(text), (RoomChannelType::TEXT, None));
    assert_eq!(
        kind_of(voice),
        (RoomChannelType::VOICE, Some(ScopedVoiceStanding::Speak))
    );

    let refused = rooms.send_text(&owner.device, room_id, voice, "hello", 1_030);
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::Rejected(
                ScopedRejectReason::VoiceChannelContent
            ))
        ),
        "text in a voice channel is refused before signing: {refused:?}"
    );
    let refused = rooms.join_voice(&owner.device, room_id, text);
    assert!(
        matches!(refused, Err(ScopedRoomError::NoVoiceStanding { .. })),
        "a text channel cannot be joined: {refused:?}"
    );
    rooms
        .join_voice(&owner.device, room_id, voice)
        .expect("the owner joins the voice channel");
    let participants = rooms
        .voice_participants(room_id, voice)
        .expect("list the voice channel's participants");
    assert_eq!(
        participants
            .iter()
            .map(|participant| participant.account_id)
            .collect::<Vec<_>>(),
        vec![owner.account_id()]
    );
}

/// Plan slice V4: in a line A-B-C, A's state reaches C through B, whose
/// session with C is the only way it can; heartbeats keep A listed long
/// past a state's expiry, and a mute reaches C too.
#[tokio::test(start_paused = true)]
async fn voice_state_reaches_a_third_device_through_a_line() {
    let a = TestAccount::create("v4-line-a").await;
    let b = TestAccount::create("v4-line-b").await;
    let c = TestAccount::create("v4-line-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (10, 11)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (12, 13)).await;
    let sessions = [&a_session, &b_with_a, &c_session, &b_with_c];
    for member in [&a, &c] {
        let knows = || knows_channel(member, room_id, voice);
        assert!(
            eventually(LIVE_BOUND, &sessions, knows).await,
            "a member never learned of the voice channel"
        );
    }
    settle().await;

    a.app
        .scoped_rooms()
        .join_voice(&a.device, room_id, voice)
        .expect("A joins the voice channel");
    let a_id = a.account_id();
    let c_sees_a = || in_voice(&c, room_id, voice) == [a_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, c_sees_a).await,
        "C never saw A through B"
    );
    assert_eq!(in_voice(&b, room_id, voice), [a_id]);

    let past_expiry = Duration::from_millis(2 * voice_presence::VOICE_STATE_EXPIRY_MS);
    tokio::time::sleep(past_expiry).await;
    let listed = c
        .app
        .scoped_rooms()
        .voice_participants(room_id, voice)
        .expect("C lists the voice channel");
    assert_eq!(listed.len(), 1, "heartbeats keep A listed: {listed:?}");
    assert_eq!(listed[0].account_id, a_id);
    assert_eq!(listed[0].device_id, a.device.device_id());
    assert!(!listed[0].muted && !listed[0].deafened);

    a.app
        .scoped_rooms()
        .set_voice_flags(true, false)
        .expect("A mutes itself");
    let muted = || {
        c.app
            .scoped_room_runtime
            .voice_presence()
            .participants(room_id, voice)
            .iter()
            .any(|participant| participant.muted)
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, muted).await,
        "C never saw A mute"
    );

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Plan slice V4, owner decision 37: a member outside a private voice
/// channel never hears of a state in it -- not a forwarded state, not a
/// heartbeat, not an answer to a request of its own -- while the owner, a
/// reader, holds the participant's state.
#[tokio::test(start_paused = true)]
async fn non_reader_of_a_private_voice_channel_never_receives_a_state() {
    let owner = TestAccount::create("v4-private-owner").await;
    let reader = TestAccount::create("v4-private-reader").await;
    let outsider = TestAccount::create("v4-private-outsider").await;
    let (room_id, memberships) = space_with_members(&owner, &[&reader, &outsider], 1_000);
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: reader.account_id(),
        membership_operation_id: memberships[0],
    };
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room_id,
            "private",
            &[(grantee, RoomChannelAccessMode::READ_WRITE)],
            1_500,
        )
        .expect("create the private voice channel");
    let topic = channel_topic(room_id, voice);

    let network = MemoryNetwork::new();
    let mut outside = ManualPeer::connect(&network, &outsider, &owner, room_id, (20, 21)).await;
    outside
        .start(RoomScopedFrameKind::VoiceStateRequest { topic })
        .await;
    let (reader_session, owner_session) =
        session_with_owner(&network, &reader, &owner, room_id, (22, 23)).await;
    let sessions = [&reader_session, &owner_session, &outside.owner_session];
    let knows = || knows_channel(&reader, room_id, voice);
    assert!(
        eventually(LIVE_BOUND, &sessions, knows).await,
        "the reader never learned of the private voice channel"
    );
    settle().await;

    reader
        .app
        .scoped_rooms()
        .join_voice(&reader.device, room_id, voice)
        .expect("the reader joins the private voice channel");
    let reader_id = reader.account_id();
    let held = || in_voice(&owner, room_id, voice) == [reader_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, held).await,
        "the owner never held the reader's state"
    );
    outside
        .write(RoomScopedFrameKind::VoiceStateRequest { topic })
        .await;
    let heard = outside
        .next_frame(QUIET, |kind| touches_voice(kind, topic).then_some(()))
        .await;
    assert_eq!(
        heard, None,
        "the member outside the channel hears of its voice"
    );

    let _ = reader_session.stop().await;
    let _ = owner_session.stop().await;
    outside.stop().await;
}

/// Plan slice V4: a kick removes the kicked participant everywhere at once --
/// at the owner that kicks, and at a third member the kick reaches -- and
/// its heartbeats never bring it back.
#[tokio::test(start_paused = true)]
async fn kick_removes_the_kicked_participant_everywhere() {
    let a = TestAccount::create("v4-kick-a").await;
    let b = TestAccount::create("v4-kick-b").await;
    let c = TestAccount::create("v4-kick-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (30, 31)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (32, 33)).await;
    let sessions = [&c_session, &b_with_c];
    for member in [&a, &c] {
        let knows = || knows_channel(member, room_id, voice);
        assert!(
            eventually(LIVE_BOUND, &sessions, knows).await,
            "a member never learned of the voice channel"
        );
    }
    settle().await;

    a.app
        .scoped_rooms()
        .join_voice(&a.device, room_id, voice)
        .expect("A joins the voice channel");
    let a_id = a.account_id();
    let c_sees_a = || in_voice(&c, room_id, voice) == [a_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, c_sees_a).await,
        "C never saw A join"
    );

    b.app
        .scoped_rooms()
        .kick_member(&b.device, room_id, a_id, 5_000)
        .expect("B kicks A");
    let b_dropped = || !holds_state(&b, room_id, a_id);
    assert!(
        eventually(Duration::from_millis(100), &sessions, b_dropped).await,
        "the owner still holds the kicked participant"
    );
    let c_dropped = || !holds_state(&c, room_id, a_id);
    assert!(
        eventually(LIVE_BOUND, &sessions, c_dropped).await,
        "C still holds the kicked participant"
    );

    tokio::time::sleep(QUIET).await;
    assert!(in_voice(&b, room_id, voice).is_empty());
    assert!(in_voice(&c, room_id, voice).is_empty());

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Plan slice V4: a state nobody repeats stops counting 75 seconds after its
/// creation, and the sweep drops it then.
#[tokio::test(start_paused = true)]
async fn voice_state_expires_75_seconds_after_its_creation_without_a_heartbeat() {
    let owner = TestAccount::create("v4-expiry-owner").await;
    let member = TestAccount::create("v4-expiry-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);
    let topic = channel_topic(room_id, voice);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (40, 41)).await;
    let created_at_ms = presence_now_ms();
    let join_id = VoiceJoinId::from_bytes([7; 16]);
    let state = signed_state(
        &member,
        room_id,
        voice,
        join_id,
        1,
        VoiceStateFlags::NONE,
        created_at_ms,
    );
    peer.write(voice_states(topic, vec![state])).await;
    let sessions = [&peer.owner_session];
    let taken = || in_voice(&owner, room_id, voice) == [member_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, taken).await,
        "the owner never took the member's state"
    );

    let almost = created_at_ms + voice_presence::VOICE_STATE_EXPIRY_MS - 1_000;
    tokio::time::sleep(Duration::from_millis(almost - presence_now_ms())).await;
    let listed = owner
        .app
        .scoped_rooms()
        .voice_participants(room_id, voice)
        .expect("the owner lists the voice channel");
    assert_eq!(listed.len(), 1, "the state still counts a second early");

    tokio::time::sleep(Duration::from_millis(1_001)).await;
    let listed = owner
        .app
        .scoped_rooms()
        .voice_participants(room_id, voice)
        .expect("the owner lists the voice channel");
    assert!(listed.is_empty(), "the state expired: {listed:?}");
    settle().await;
    assert!(
        !holds_state(&owner, room_id, member_id),
        "the sweep dropped the expired state"
    );

    peer.stop().await;
}

/// Plan slice V4: a state older than the one held, and one whose signature
/// does not verify, are dropped -- never held, never forwarded -- while the
/// valid one before them reaches a third member.
#[tokio::test(start_paused = true)]
async fn old_sequence_or_forged_signature_is_dropped() {
    let owner = TestAccount::create("v4-forged-owner").await;
    let member = TestAccount::create("v4-forged-member").await;
    let third = TestAccount::create("v4-forged-third").await;
    let (room_id, _) = space_with_members(&owner, &[&member, &third], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);
    let topic = channel_topic(room_id, voice);
    let member_id = member.account_id();

    let network = MemoryNetwork::new();
    let mut listener = ManualPeer::connect(&network, &third, &owner, room_id, (50, 51)).await;
    listener
        .start(RoomScopedFrameKind::VoiceStateRequest { topic })
        .await;
    let mut peer = ManualPeer::connect(&network, &member, &owner, room_id, (52, 53)).await;

    let join_id = VoiceJoinId::from_bytes([9; 16]);
    let now_ms = presence_now_ms();
    let muted = signed_state(
        &member,
        room_id,
        voice,
        join_id,
        2,
        VoiceStateFlags::SELF_MUTED,
        now_ms,
    );
    let older = signed_state(
        &member,
        room_id,
        voice,
        join_id,
        1,
        VoiceStateFlags::NONE,
        now_ms,
    );
    let mut forged = signed_state(
        &member,
        room_id,
        voice,
        join_id,
        3,
        VoiceStateFlags::SELF_DEAFENED,
        now_ms + 1,
    );
    let mut signature = *forged.device_signature.as_bytes();
    signature[0] ^= 0xFF;
    forged.device_signature = Ed25519Signature::from_bytes(signature);
    peer.write(voice_states(topic, vec![muted])).await;
    peer.write(voice_states(topic, vec![older])).await;
    peer.write(voice_states(topic, vec![forged])).await;

    let forwarded = listener
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, member_id))
        .await
        .expect("the valid state reaches the third member");
    assert_eq!(forwarded.sequence, 2);
    assert_eq!(forwarded.flags, VoiceStateFlags::SELF_MUTED);
    let more = listener
        .next_frame(Duration::from_secs(5), |kind| {
            carried_state(kind, member_id)
        })
        .await;
    assert_eq!(more, None, "a dropped state was forwarded");

    let listed = owner
        .app
        .scoped_rooms()
        .voice_participants(room_id, voice)
        .expect("the owner lists the voice channel");
    assert_eq!(listed.len(), 1);
    assert!(listed[0].muted, "the owner holds the valid state");
    assert!(!listed[0].deafened, "the forged state was dropped");

    peer.stop().await;
    listener.stop().await;
}

/// Plan slice V4: a device joining a channel asks for its states (frame 25)
/// and is answered with every participant already in it.
#[tokio::test(start_paused = true)]
async fn joining_device_gets_the_current_participants_through_a_state_request() {
    let owner = TestAccount::create("v4-request-owner").await;
    let present = TestAccount::create("v4-request-present").await;
    let joiner = TestAccount::create("v4-request-joiner").await;
    let (room_id, _) = space_with_members(&owner, &[&present, &joiner], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);
    let topic = channel_topic(room_id, voice);

    let network = MemoryNetwork::new();
    let (present_session, owner_session) =
        session_with_owner(&network, &present, &owner, room_id, (60, 61)).await;
    let sessions = [&present_session, &owner_session];
    let knows = || knows_channel(&present, room_id, voice);
    assert!(
        eventually(LIVE_BOUND, &sessions, knows).await,
        "the present member never learned of the voice channel"
    );
    settle().await;
    present
        .app
        .scoped_rooms()
        .join_voice(&present.device, room_id, voice)
        .expect("the present member joins");
    let present_id = present.account_id();
    let held = || in_voice(&owner, room_id, voice) == [present_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, held).await,
        "the owner never held the present member's state"
    );

    // The joiner's device asks as it joins, the way `join_voice` does.
    let mut joiner_peer = ManualPeer::connect(&network, &joiner, &owner, room_id, (62, 63)).await;
    joiner_peer
        .write(RoomScopedFrameKind::VoiceStateRequest { topic })
        .await;
    let answered = joiner_peer
        .next_frame(LIVE_BOUND, |kind| carried_state(kind, present_id))
        .await
        .expect("the request is answered with the channel's participants");
    assert_eq!(answered.channel_id, voice);
    assert_eq!(answered.device_id, present.device.device_id());

    joiner_peer.stop().await;
    let _ = present_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice V4: a device in one voice channel that joins another leaves
/// the first, for itself and for the peers that hear of it.
#[tokio::test(start_paused = true)]
async fn joining_another_voice_channel_leaves_the_first() {
    let owner = TestAccount::create("v4-switch-owner").await;
    let member = TestAccount::create("v4-switch-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let first = open_voice_channel(&owner, room_id, "first", 1_500);
    let second = open_voice_channel(&owner, room_id, "second", 1_600);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (70, 71)).await;
    let sessions = [&member_session, &owner_session];
    let knows =
        || knows_channel(&member, room_id, first) && knows_channel(&member, room_id, second);
    assert!(
        eventually(LIVE_BOUND, &sessions, knows).await,
        "the member never learned of both voice channels"
    );
    settle().await;

    let member_id = member.account_id();
    let rooms = member.app.scoped_rooms();
    rooms
        .join_voice(&member.device, room_id, first)
        .expect("the member joins the first channel");
    let in_first = || in_voice(&owner, room_id, first) == [member_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, in_first).await,
        "the owner never saw the member in the first channel"
    );
    rooms
        .join_voice(&member.device, room_id, second)
        .expect("the member joins the second channel");
    let moved = || {
        in_voice(&owner, room_id, first).is_empty()
            && in_voice(&owner, room_id, second) == [member_id]
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, moved).await,
        "the owner never saw the member move to the second channel"
    );
    let first_listed = rooms
        .voice_participants(room_id, first)
        .expect("list the first channel");
    let second_listed = rooms
        .voice_participants(room_id, second)
        .expect("list the second channel");
    assert!(first_listed.is_empty(), "the member left the first channel");
    assert_eq!(second_listed.len(), 1);
    assert_eq!(second_listed[0].account_id, member_id);

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice S44e, found by a real two-node run: a device joining a Space
/// knows none of its voice channels as its session starts, so it asks for
/// their states only once the session brought the Space's state -- and then
/// shows who is in them within seconds, not at their next heartbeat.
#[tokio::test(start_paused = true)]
async fn a_fresh_joiner_sees_who_is_in_voice_within_seconds() {
    let owner = TestAccount::create("s44e-voice-owner").await;
    let joiner = TestAccount::create("s44e-voice-joiner").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_050);
    rooms
        .join_voice(&owner.device, room_id, voice)
        .expect("the owner joins the voice channel");
    let ticket = rooms
        .invite(&owner.device, room_id, joiner.account_id(), 1_100)
        .expect("invite the joiner");

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (80, 81)).await;
    let sessions = [&owner_session, &joiner_session];
    let owner_id = owner.account_id();
    let sees_owner = || in_voice(&joiner, room_id, voice) == [owner_id];
    assert!(
        eventually(LIVE_BOUND, &sessions, sees_owner).await,
        "the joiner saw the owner in voice only at its heartbeat"
    );

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

struct SplitVoiceAdmission {
    owner: TestAccount,
    joiner: TestAccount,
    room_id: RoomId,
    voice: RoomChannelId,
    grants: Vec<SignedRoomScopedOperation>,
}

async fn split_voice_admission() -> SplitVoiceAdmission {
    let owner = TestAccount::create("TEST-voice-owner").await;
    let joiner = TestAccount::create("TEST-voice-member").await;
    let (room_id, _) = space_with_members(&owner, &[], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_050);
    for (holder, peer) in [(&owner, &joiner), (&joiner, &owner)] {
        holder.app.scoped_rooms().register_account_authority(
            peer.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
    }
    invite_and_join(&owner, &joiner, room_id, 1_100);
    joiner
        .app
        .scoped_room_runtime
        .note_joining(room_id, owner.account_id(), owner.endpoint_id());
    assert!(
        governance::state(&joiner.app, room_id)
            .unwrap()
            .is_member(joiner.account_id())
    );
    assert!(!knows_channel(&joiner, room_id, voice));
    let channel_ops = authoring::fetch_scope_operations(
        owner.app.store(),
        authoring::channel_scope(room_id, voice),
    )
    .unwrap();
    let (creation, grants): (Vec<_>, Vec<_>) = channel_ops
        .into_iter()
        .filter(|operation| operation.unsigned.id_body.author_seq <= 3)
        .partition(|operation| operation.unsigned.id_body.author_seq == 1);
    assert_eq!(creation.len(), 1);
    assert_eq!(grants.len(), 2);
    joiner
        .app
        .scoped_rooms()
        .import_operations(room_id, creation, Vec::new())
        .unwrap();
    let state = governance::state(&joiner.app, room_id).unwrap();
    assert_eq!(state.channel_type(voice), Some(RoomChannelType::VOICE));
    assert!(state.voice_standing(joiner.account_id(), voice).is_none());
    SplitVoiceAdmission {
        owner,
        joiner,
        room_id,
        voice,
        grants,
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_member_can_join_voice_across_channel_creation_and_grant() {
    let SplitVoiceAdmission {
        joiner,
        room_id,
        voice,
        grants,
        ..
    } = split_voice_admission().await;
    let rooms = joiner.app.scoped_rooms();
    let standing = rooms.await_voice_join_standing(room_id, voice);
    tokio::pin!(standing);
    tokio::select! {
        biased;
        result = &mut standing => panic!("the founding grants have not arrived: {result:?}"),
        () = std::future::ready(()) => {}
    }
    assert!(in_voice(&joiner, room_id, voice).is_empty());

    rooms
        .import_operations(room_id, grants, Vec::new())
        .unwrap();
    tokio::time::timeout(Duration::from_millis(100), standing)
        .await
        .expect("the grant wakes the waiting join")
        .unwrap();
    rooms.join_voice(&joiner.device, room_id, voice).unwrap();
    assert_eq!(in_voice(&joiner, room_id, voice), [joiner.account_id()]);
}

#[tokio::test(start_paused = true)]
async fn a_new_member_can_join_voice_when_access_follows_the_first_epoch() {
    let owner = TestAccount::create("TEST-late-voice-grant-owner").await;
    let joiner = TestAccount::create("TEST-late-voice-grant-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .unwrap()
        .room_id;
    let voice = rooms
        .create_voice_channel(&owner.device, room_id, "lounge", &[], 1_050)
        .unwrap();
    let scope = authoring::channel_scope(room_id, voice);
    let private_history = authoring::fetch_scope_operations(owner.app.store(), scope).unwrap();
    let grant_id = rooms
        .grant_channel_access(
            &owner.device,
            room_id,
            voice,
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_WRITE,
            1_075,
        )
        .unwrap();
    let grant = authoring::fetch_scope_operations(owner.app.store(), scope)
        .unwrap()
        .into_iter()
        .find(|operation| operation.unsigned.operation_id == grant_id)
        .unwrap();
    for (holder, peer) in [(&owner, &joiner), (&joiner, &owner)] {
        holder.app.scoped_rooms().register_account_authority(
            peer.app
                .scoped_rooms()
                .local_account_authority(room_id)
                .unwrap(),
        );
    }
    invite_and_join(&owner, &joiner, room_id, 1_100);
    joiner
        .app
        .scoped_room_runtime
        .note_joining(room_id, owner.account_id(), owner.endpoint_id());

    let rooms = joiner.app.scoped_rooms();
    rooms
        .import_operations(room_id, private_history, Vec::new())
        .unwrap();
    let state = governance::committed_state(&joiner.app, room_id).unwrap();
    assert!(state.is_member(joiner.account_id()));
    assert!(state.channel_key_epoch(voice).is_some());
    assert!(state.channel_access(joiner.account_id(), voice).is_none());

    let join = async {
        rooms.await_voice_join_standing(room_id, voice).await?;
        rooms.join_voice(&joiner.device, room_id, voice)
    };
    tokio::pin!(join);
    tokio::select! {
        biased;
        result = &mut join => panic!("the later grant has not arrived: {result:?}"),
        () = std::future::ready(()) => {}
    }
    assert!(in_voice(&joiner, room_id, voice).is_empty());

    rooms
        .import_operations(room_id, vec![grant], Vec::new())
        .unwrap();
    tokio::time::timeout(Duration::from_millis(100), join)
        .await
        .expect("the later access grant wakes the waiting join")
        .unwrap();
    assert_eq!(in_voice(&joiner, room_id, voice), [joiner.account_id()]);
}

#[tokio::test(start_paused = true)]
async fn voice_waits_for_the_roster_after_a_confirmed_invite() {
    let owner = TestAccount::create("TEST-invite-voice-owner").await;
    let joiner = TestAccount::create("TEST-invite-voice-member").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .unwrap()
        .room_id;
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_050);
    let ticket = rooms
        .invite(&owner.device, room_id, joiner.account_id(), 1_100)
        .unwrap();
    let delay = Duration::from_millis(50);
    let network = MemoryNetwork::new().with_link_delay(delay);
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (80, 81)).await;
    assert!(joiner_session.joined());
    assert!(
        governance::committed_state(&owner.app, room_id)
            .unwrap()
            .is_member(joiner.account_id())
    );
    assert_eq!(
        joiner.app.scoped_room_runtime.joining_issuer(room_id),
        Some(owner.account_id())
    );
    match governance::committed_state(&joiner.app, room_id) {
        Ok(state) => assert!(!state.founded_here(joiner.account_id())),
        Err(ScopedRoomError::SpaceNotFound { .. }) => {}
        Err(error) => panic!("unexpected roster read error: {error:?}"),
    }

    let rooms = joiner.app.scoped_rooms();
    let join = async {
        rooms.await_voice_join_standing(room_id, voice).await?;
        rooms.join_voice(&joiner.device, room_id, voice)
    };
    tokio::pin!(join);
    // Keep the clock paused so the roster and channel grant stay on the link.
    tokio::select! {
        biased;
        result = &mut join => panic!("the issuer confirmed the join and the roster is still in flight: {result:?}"),
        () = std::future::ready(()) => {}
    }
    assert!(in_voice(&joiner, room_id, voice).is_empty());

    tokio::time::advance(delay).await;
    tokio::time::timeout(Duration::from_secs(2), join)
        .await
        .expect("the delivered roster and grant wake the waiting join")
        .unwrap();
    assert_eq!(in_voice(&joiner, room_id, voice), [joiner.account_id()]);
    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

#[tokio::test(start_paused = true)]
async fn voice_wait_refuses_missing_access_when_the_opening_settles() {
    let SplitVoiceAdmission {
        joiner,
        room_id,
        voice,
        ..
    } = split_voice_admission().await;
    let rooms = joiner.app.scoped_rooms();
    let standing = rooms.await_voice_join_standing(room_id, voice);
    tokio::pin!(standing);
    tokio::select! {
        biased;
        result = &mut standing => panic!("the channel catalog has not settled: {result:?}"),
        () = std::future::ready(()) => {}
    }

    assert!(joiner.app.scoped_room_runtime.note_room_exchanged(room_id));
    joiner
        .app
        .publish_state_invalidation(
            joiner.account_id(),
            [crate::StateInvalidationScope::SpaceChannels { room_id }],
        )
        .unwrap();
    let result = tokio::time::timeout(Duration::from_millis(100), standing)
        .await
        .expect("the completed opening wakes the waiting join");
    assert!(matches!(
        result,
        Err(ScopedRoomError::NoVoiceStanding { .. })
    ));
    assert!(in_voice(&joiner, room_id, voice).is_empty());

    let unknown = RoomChannelId::from_bytes([42; 32]);
    let standing = rooms.await_voice_join_standing(room_id, unknown);
    tokio::pin!(standing);
    tokio::select! {
        biased;
        result = &mut standing => panic!("an unknown channel can still arrive: {result:?}"),
        () = std::future::ready(()) => {}
    }
}

#[tokio::test(start_paused = true)]
async fn voice_wait_timeout_and_removal_leave_no_participation() {
    let SplitVoiceAdmission {
        owner,
        joiner,
        room_id,
        voice,
        ..
    } = split_voice_admission().await;
    let rooms = joiner.app.scoped_rooms();
    let started = tokio::time::Instant::now();
    let timed_out = tokio::time::timeout(
        Duration::from_secs(3),
        rooms.await_voice_join_standing(room_id, voice),
    )
    .await
    .expect("standing wait has a deadline");
    assert!(matches!(
        timed_out,
        Err(ScopedRoomError::NoVoiceStanding { .. })
    ));
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert!(in_voice(&joiner, room_id, voice).is_empty());

    let standing = rooms.await_voice_join_standing(room_id, voice);
    tokio::pin!(standing);
    tokio::select! {
        biased;
        result = &mut standing => panic!("the member is still waiting for standing: {result:?}"),
        () = std::future::ready(()) => {}
    }
    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, joiner.account_id(), 1_200)
        .unwrap();
    let operations =
        authoring::fetch_scope_operations(owner.app.store(), authoring::space_scope(room_id))
            .unwrap();
    rooms
        .import_operations(room_id, operations, Vec::new())
        .unwrap();
    let removed = tokio::time::timeout(Duration::from_millis(100), standing)
        .await
        .expect("membership removal wakes the waiting join");
    assert!(matches!(
        removed,
        Err(ScopedRoomError::NoVoiceStanding { .. })
    ));
    assert!(in_voice(&joiner, room_id, voice).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_voice_join_carries_no_camera_until_the_hub_publishes_one() {
    let owner = TestAccount::create("camera-listen-owner").await;
    let listener = TestAccount::create("camera-listen-member").await;
    let (room_id, memberships) = space_with_members(&owner, &[&listener], 1_000);
    let grantee = RoomChannelAccessGrantee::Member {
        account_id: listener.account_id(),
        membership_operation_id: memberships[0],
    };
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room_id,
            "stage",
            &[(grantee, RoomChannelAccessMode::READ_ONLY)],
            1_500,
        )
        .expect("create the voice channel");
    let network = MemoryNetwork::new();
    let (listener_session, owner_session) =
        session_with_owner(&network, &listener, &owner, room_id, (24, 25)).await;
    let sessions = [&listener_session, &owner_session];
    let knows = || knows_channel(&listener, room_id, voice);
    assert!(eventually(LIVE_BOUND, &sessions, knows).await);
    listener
        .app
        .scoped_rooms()
        .join_voice(&listener.device, room_id, voice)
        .expect("a listener joins voice");
    let presence = listener.app.scoped_room_runtime.voice_presence();
    let (_, state) = presence.own_state(room_id).unwrap();
    assert!(
        state.unsigned.ext.tracks().is_empty(),
        "only the hub's published set names a track"
    );
    let _ = listener_session.stop().await;
    let _ = owner_session.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_participants_camera_bit_reads_the_hubs_published_tracks() {
    let owner = TestAccount::create("camera-presence-owner").await;
    let (room, _) = space_with_members(&owner, &[], 1_000);
    let voice = open_voice_channel(&owner, room, "Cameras", 1_100);
    let rooms = owner.app.scoped_rooms();
    rooms.join_voice(&owner.device, room, voice).unwrap();
    let presence = owner.app.scoped_room_runtime.voice_presence();
    let (_, first) = presence.own_state(room).unwrap();
    let old = first.unsigned.join_id;
    rooms.leave_voice().unwrap();
    rooms.join_voice(&owner.device, room, voice).unwrap();
    let (_, next) = presence.own_state(room).unwrap();
    let current = next.unsigned.join_id;
    assert_ne!(old, current);

    // The published set is the only source of the participant's camera bit.
    voice_presence::set_streaming(&owner.app, current, PublishedTracks::SCREEN);
    assert!(!rooms.voice_participants(room, voice).unwrap()[0].video);
    assert_eq!(rooms.voice_streamers(room, voice).len(), 1);
    voice_presence::set_streaming(
        &owner.app,
        current,
        PublishedTracks::CAMERA | PublishedTracks::SCREEN,
    );
    assert!(rooms.voice_participants(room, voice).unwrap()[0].video);
    // A state for the ended join incarnation changes nothing.
    voice_presence::set_streaming(&owner.app, old, PublishedTracks::NONE);
    assert!(rooms.voice_participants(room, voice).unwrap()[0].video);
    voice_presence::set_streaming(&owner.app, current, PublishedTracks::NONE);
    assert!(!rooms.voice_participants(room, voice).unwrap()[0].video);
    assert!(rooms.voice_streamers(room, voice).is_empty());
}

#[tokio::test(start_paused = true)]
async fn camera_and_screen_changes_coalesce_with_flags_in_the_pending_heartbeat_path() {
    let owner = TestAccount::create("media-throttle-owner").await;
    let member = TestAccount::create("media-throttle-member").await;
    let (room, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room, "Media", 1_100);
    let network = MemoryNetwork::new();
    let (a, b) = session_with_owner(&network, &member, &owner, room, (20, 21)).await;
    let sessions = [&a, &b];
    assert!(
        eventually(LIVE_BOUND, &sessions, || knows_channel(
            &member, room, voice
        ))
        .await
    );
    settle().await;
    let rooms = owner.app.scoped_rooms();
    rooms.join_voice(&owner.device, room, voice).unwrap();
    let presence = owner.app.scoped_room_runtime.voice_presence();
    let (_, first) = presence.own_state(room).unwrap();
    let join = first.unsigned.join_id;
    voice_presence::set_streaming(&owner.app, join, PublishedTracks::CAMERA);
    rooms.set_voice_flags(true, true).unwrap();
    voice_presence::set_streaming(&owner.app, join, PublishedTracks::SCREEN);
    assert_eq!(presence.own_state(room).unwrap().1, first);
    assert!(!rooms.voice_participants(room, voice).unwrap()[0].video);
    assert_eq!(rooms.voice_streamers(room, voice).len(), 1);
    assert!(
        eventually(LIVE_BOUND, &sessions, || presence
            .own_state(room)
            .unwrap()
            .1
            .unsigned
            .sequence
            > first.unsigned.sequence)
        .await
    );
    let (_, next) = presence.own_state(room).unwrap();
    assert_eq!(next.unsigned.sequence, first.unsigned.sequence + 1);
    assert!(next.unsigned.created_at_ms >= first.unsigned.created_at_ms + 1_000);
    assert!(next.unsigned.ext.tracks().contains(PublishedTracks::SCREEN));
    assert!(next.unsigned.flags.contains(VoiceStateFlags::SELF_MUTED));
    assert!(next.unsigned.flags.contains(VoiceStateFlags::SELF_DEAFENED));
    assert!(!next.unsigned.ext.tracks().contains(PublishedTracks::CAMERA));
    voice_presence::set_streaming(&owner.app, join, PublishedTracks::CAMERA);
    assert_eq!(presence.own_state(room).unwrap().1, next);
    assert!(
        eventually(LIVE_BOUND, &sessions, || presence
            .own_state(room)
            .unwrap()
            .1
            .unsigned
            .ext
            .tracks()
            .contains(PublishedTracks::CAMERA))
        .await
    );
    assert!(rooms.voice_streamers(room, voice).is_empty());
    let _ = a.stop().await;
    let _ = b.stop().await;
}

/// The presence a call's screens read (`voice_channel_presence`) grows with
/// the call, never with the Space: in a 5,000-member Space whose presence
/// book holds 1,000 online mirror states, three people in the call are three
/// rows, read without one walk of the members or of the held states.
#[tokio::test]
async fn a_calls_presence_reads_its_participants_never_the_members() {
    let owner = TestAccount::create("voice-scope-owner").await;
    let (room_id, _) = space_with_members(&owner, &[], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);
    let other = open_voice_channel(&owner, room_id, "stage", 1_600);
    let member = |n: u32| {
        let mut bytes = [0x5c; AccountId::BYTE_LEN];
        bytes[..4].copy_from_slice(&n.to_le_bytes());
        AccountId::from_bytes(bytes)
    };
    let state = governance::state(&owner.app, room_id)
        .expect("the owner's Space")
        .with_member_roster_for_test((0..4_999).map(member));
    assert_eq!(state.member_count(), 5_000);
    let now_ms = presence_now_ms();
    let held = |account_id: AccountId, channel_id: RoomChannelId, marker: u8| SignedVoiceState {
        version: WireVersion::new(),
        unsigned: VoiceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            channel_id,
            account_id,
            device_id: hub_core::ids::DeviceId::from_bytes([marker; 32]),
            device_generation: 1,
            join_id: VoiceJoinId::from_bytes([marker; 16]),
            sequence: 1,
            flags: VoiceStateFlags::NONE,
            created_at_ms: now_ms,
            ext: VoiceStateExt::default(),
        },
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    let in_call = [member(4_998), member(7), member(2_500)];
    let book = owner.app.scoped_room_runtime.voice_presence();
    let states = in_call
        .iter()
        .zip(1..)
        .map(|(id, marker)| held(*id, voice, marker));
    book.admit_validated(room_id, channel_topic(room_id, voice), states.collect());
    let elsewhere = vec![held(member(9), other, 9)];
    book.admit_validated(room_id, channel_topic(room_id, other), elsewhere);
    // A thousand members online, member 7 of the call among them, each hinting a mirror.
    let online = |account_id: AccountId| SignedPresenceState {
        version: WireVersion::new(),
        unsigned: PresenceStateUnsigned {
            version: WireVersion::new(),
            room_id,
            account_id,
            device_id: hub_core::ids::DeviceId::from_bytes([1; 32]),
            device_generation: 1,
            incarnation: PresenceIncarnation::from_bytes([1; 16]),
            sequence: 1,
            flags: PresenceFlags::NONE,
            created_at_ms: now_ms,
            ext: PresenceStateExt {
                mirror: Some(()),
                ..PresenceStateExt::default()
            },
        },
        device_signature: Ed25519Signature::from_bytes([1; 64]),
    };
    let presence = owner.app.scoped_room_runtime.space_presence();
    presence.admit_validated(
        room_id,
        (0..1_000).map(member).map(online).collect(),
        now_ms,
    );

    GovernanceState::take_member_visits_for_test();
    space_presence::take_expiry_reads_for_test();
    let rows = owner.app.scoped_rooms().participant_presence(
        room_id,
        voice,
        &state,
        owner.account_id(),
        now_ms,
    );
    assert_eq!(GovernanceState::take_member_visits_for_test(), 0);
    let reads = space_presence::take_expiry_reads_for_test();
    assert!(reads <= 2 * in_call.len(), "{reads} held states read");
    let mut expected = in_call.to_vec();
    expected.sort();
    let listed: Vec<AccountId> = rows.iter().map(|row| row.account_id).collect();
    assert_eq!(
        listed, expected,
        "the call's participants, in account order"
    );
    let shown = |account_id: AccountId| {
        rows.iter()
            .any(|row| row.account_id == account_id && row.online)
    };
    assert!(shown(member(7)), "the participant online in the book");
    assert!(
        !shown(member(2_500)),
        "a participant the book holds nothing of"
    );
}

#[tokio::test(start_paused = true)]
async fn forwarded_blocked_group_participant_never_rings_and_block_changes_refresh_attention() {
    let caller = TestAccount::create("blocked-group-caller").await;
    let forwarder = TestAccount::create("group-forwarder").await;
    let reader = TestAccount::create("group-reader").await;
    let group = forwarder
        .app
        .scoped_rooms()
        .create_group(&forwarder.device, "Group", 1_000)
        .unwrap();
    let room = group.room_id;
    let voice = group.voice_channel_id;
    for a in [&caller, &forwarder, &reader] {
        for b in [&caller, &forwarder, &reader] {
            if a.account_id() != b.account_id() {
                a.app.scoped_rooms().register_account_authority(
                    b.app.scoped_rooms().local_account_authority(room).unwrap(),
                );
            }
        }
    }
    invite_and_join(&forwarder, &caller, room, 1_100);
    invite_and_join(&forwarder, &reader, room, 1_200);
    super::blocks::set_blocked_for_test(&reader.app, &[caller.account_id()]);
    let network = MemoryNetwork::new();
    let (a, b) = session_with_owner(&network, &caller, &forwarder, room, (10, 11)).await;
    let (c, d) = session_with_owner(&network, &reader, &forwarder, room, (12, 13)).await;
    let sessions = [&a, &b, &c, &d];
    assert!(
        eventually(LIVE_BOUND, &sessions, || knows_channel(
            &caller, room, voice
        ) && knows_channel(
            &reader, room, voice
        ))
        .await
    );
    caller
        .app
        .scoped_rooms()
        .join_voice(&caller.device, room, voice)
        .unwrap();
    assert!(
        eventually(LIVE_BOUND, &sessions, || in_voice(&reader, room, voice)
            == [caller.account_id()])
        .await
    );
    let view = reader.app.scoped_rooms().group_call(room).unwrap();
    assert_eq!(view.participants, [caller.account_id()]);
    assert!(!view.ringing);
    assert_eq!(view.ring_until_ms, None);
    assert!(reader.app.scoped_room_runtime.group_calls().active(room));
    forwarder
        .app
        .scoped_rooms()
        .join_voice(&forwarder.device, room, voice)
        .unwrap();
    assert!(
        eventually(LIVE_BOUND, &sessions, || reader
            .app
            .scoped_rooms()
            .group_call(room)
            .unwrap()
            .ringing)
        .await
    );
    let calls = reader.app.scoped_room_runtime.group_calls();
    calls.take_dirty();
    super::blocks::set_blocked_for_test(
        &reader.app,
        &[caller.account_id(), forwarder.account_id()],
    );
    // Observe the native task's invalidation, without querying group_call to refresh it.
    assert!(eventually(LIVE_BOUND, &sessions, || calls.take_dirty().contains(&room)).await);
    assert!(!reader.app.scoped_rooms().group_call(room).unwrap().ringing);
    assert_eq!(in_voice(&reader, room, voice).len(), 2);
    for session in [a, b, c, d] {
        let _ = session.stop().await;
    }
}
