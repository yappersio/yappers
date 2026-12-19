//! In-process tests for plan slices V5b and V8: this device's voice links
//! (`super::voice_links`), and who speaks over them, over
//! `hub_net::voice_link::MemoryVoiceNetwork`,
//! with voice presence carried over real sessions on
//! `hub_net::MemoryNetwork` and a paused clock, which also moves the
//! presence clock. Media is synthetic: tone frames go into a device's
//! capture queue, and what it plays comes out of its media handle.
//!
//! `TestAccount`, `dial_pair`, `invite_and_join`, `space_with_members`,
//! `open_voice_channel`, `knows_channel`, `eventually`, `settle`,
//! `handshake_with_owner`, `session_with_owner` and `fresh_join` are trimmed
//! copies of `voice_presence_tests.rs`'s own helpers, per the convention of
//! copying rather than sharing across sibling test modules. Operations are
//! authored at small fixed times, as those tests author them: no session
//! runtime stamps wall time on a dial here.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    ids::{
        AccountId, DeviceId, IrohEndpointId as CoreEndpointId, ManifestId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    message::MessageType,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
    video_media::TrackKind,
    voice_link::{
        VoiceLinkCloseReason, VoiceLinkFrame, VoiceLinkFrameKind, VoiceLinkHello, VoiceLinkRole,
        VoiceLinkTranscript,
    },
    voice_state::VoiceJoinId,
    wire::{AudioCodecProfile, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    AuthenticatedTransportPeer, EndpointMode, HubTransportPath, MemoryNetwork, ScopedDialer,
    ScopedLink, ScopedListener, endpoint_addr_from_device_route, read_frame_generic,
    voice_link::{
        MAX_PENDING_VOICE_LINKS, MemoryVoiceNetwork, VoiceLink, VoiceLinkAuthority,
        VoiceLinkCapacity, VoiceLinkDialer, VoiceLinkError, VoiceLinkParticipant,
        VoiceLinkTransport, dial_voice_link,
    },
    write_frame_generic,
};
use hub_room::ScopedVoiceStanding;
use hub_store::LocalIdentity;
use tokio::{sync::mpsc, time::Instant};

use crate::{
    AudioCaptureFrame, EncodedVideoFrame, HubApp, InitialVaultProtector, LiveAudioMediaHandle,
    LiveShare, LiveViewer, PushOutcome, ScopedVoiceLinkRetry, ScopedVoiceLinkState,
    ScreenShareError, ScreenShareState, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality,
    ShareResolution, ShareSettings, SharerEvent, StreamPeer, StreamSettings, VideoDecoders,
    ViewerEvent, ViewerFrame, WatchAsk, WatchEnd, WatchSession, live_audio_media_channel,
};

use super::{
    EstablishedScopedSession, ScopedInviteTicket, authoring, blocks, governance, join,
    scoped_session_accept, scoped_session_initiate, sync, voice_links, voice_presence,
};

/// Bound on waiting for what the live path delivers.
const LIVE_BOUND: Duration = Duration::from_secs(10);

/// Bound on every device of a channel ending up linked: past a first dial's
/// jitter and a few retries while presence spreads.
const LINK_BOUND: Duration = Duration::from_secs(30);

/// How long a device listens for a frame another device spoke.
const HEAR_BOUND: Duration = Duration::from_secs(2);

/// Quiet before a device speaks, so nothing played earlier is taken for
/// what it says.
const QUIET: Duration = Duration::from_secs(2);

/// Frames one device speaks at a time: half a second.
const SPOKEN_FRAMES: usize = 25;

/// Bound on a hand-driven voice link reading one frame.
const FRAME_BOUND: Duration = Duration::from_secs(600);

/// The retry hint the hand-driven `BUSY` responder gives.
const BUSY_HINT_MS: u32 = 4_000;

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

    /// The endpoint its device's manifest entry names, where its voice
    /// links dial from and are accepted.
    fn endpoint(&self) -> CoreEndpointId {
        self.identity.iroh_endpoint_id()
    }

    /// The (account id, device id) pairing compares.
    fn key(&self) -> (AccountId, DeviceId) {
        (self.account_id(), self.device.device_id())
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

/// Whether `account`'s own folded state knows `channel_id`.
fn knows_channel(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> bool {
    governance::state(&account.app, room_id).is_ok_and(|state| state.channel(channel_id).is_some())
}

/// Waits until `done` holds, checking every 10 ms of virtual time for at most
/// `within`, and fails at once should any of `sessions` end first. `false`
/// when the bound passes first.
async fn eventually(
    within: Duration,
    sessions: &[&sync::ScopedSyncHandle],
    mut done: impl FnMut() -> bool,
) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        assert!(
            sessions.iter().all(|session| !session.is_finished()),
            "a session ended"
        );
        if Instant::now() >= deadline {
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

/// Waits until every account of `members` knows `channel_id`, then lets the
/// sessions settle.
async fn wait_known(
    members: &[&TestAccount],
    sessions: &[&sync::ScopedSyncHandle],
    room_id: RoomId,
    channel_id: RoomChannelId,
) {
    for member in members {
        let knows = || knows_channel(member, room_id, channel_id);
        assert!(
            eventually(LIVE_BOUND, sessions, knows).await,
            "a member never learned of the voice channel"
        );
    }
    settle().await;
}

/// Gives `account` a voice link transport on `network`: it dials from its
/// own endpoint, and whatever dials that endpoint reaches its voice links.
fn attach_transport(network: &MemoryVoiceNetwork, account: &TestAccount) {
    let listener = network.listen(account.endpoint());
    let capacity = voice_links::voice_link_capacity(&account.app);
    let (inbound, receiver) = mpsc::channel(MAX_PENDING_VOICE_LINKS);
    tokio::spawn(async move {
        while let Ok(link) = listener.accept().await {
            // As the router admits them: every test peer is a Space member.
            let Some(link) = capacity.admit_inbound(link, hub_net::PeerStanding::Account) else {
                continue;
            };
            if inbound.send(link).await.is_err() {
                return;
            }
        }
    });
    voice_links::attach_voice_link_transport(
        &account.app,
        network.dialer(account.endpoint()),
        receiver,
    );
}

/// `account` joins `channel_id` and attaches synthetic media; returns the
/// media's handle.
fn join_with_media(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> LiveAudioMediaHandle {
    let rooms = account.app.scoped_rooms();
    rooms
        .join_voice(&account.device, room_id, channel_id)
        .expect("join the voice channel");
    let (handle, media) = live_audio_media_channel();
    rooms
        .attach_voice_media(media)
        .expect("attach media to the participation");
    handle
}

/// How `account`'s link to `peer`'s device stands, if it has one.
fn link_to(account: &TestAccount, peer: &TestAccount) -> Option<ScopedVoiceLinkState> {
    account
        .app
        .scoped_rooms()
        .voice_links()
        .into_iter()
        .find(|status| (status.account_id, status.device_id) == peer.key())
        .map(|status| status.state)
}

/// The peer devices `account` holds an open link to, each with whether
/// `account` dialed it.
fn connected(account: &TestAccount) -> Vec<((AccountId, DeviceId), bool)> {
    account
        .app
        .scoped_rooms()
        .voice_links()
        .into_iter()
        .filter_map(|status| match status.state {
            ScopedVoiceLinkState::Connected { initiator, .. } => {
                Some(((status.account_id, status.device_id), initiator))
            }
            _ => None,
        })
        .collect()
}

/// Whether every account of `accounts` holds exactly one open link to each
/// of the others, and nothing else.
fn fully_linked(accounts: &[&TestAccount]) -> bool {
    accounts.iter().all(|account| {
        let others = accounts.len() - 1;
        account.app.scoped_rooms().voice_links().len() == others
            && connected(account).len() == others
    })
}

/// Pairing: a share's link is dialed by the side it feeds, and only that
/// side; an ordinary pair, and two devices that feed each other, keep the
/// lower key.
#[test]
fn a_share_pair_has_exactly_one_dialer() {
    let lower = (
        AccountId::from_bytes([1; 32]),
        DeviceId::from_bytes([1; 32]),
    );
    let higher = (
        AccountId::from_bytes([2; 32]),
        DeviceId::from_bytes([2; 32]),
    );
    // A viewer fed by the higher device dials it; the feeder waits.
    assert!(voice_links::dials_for(lower, higher, true, false));
    assert!(!voice_links::dials_for(higher, lower, false, true));
    // A lower-keyed feeder waits for its viewer, though the lower key would
    // dial in any other pair.
    assert!(!voice_links::dials_for(lower, higher, false, true));
    // Each feeds the other: exactly one side, the lower, dials.
    assert!(voice_links::dials_for(lower, higher, true, true));
    assert!(!voice_links::dials_for(higher, lower, true, true));
    // No share between them: the lower dials.
    assert!(voice_links::dials_for(lower, higher, false, false));
    assert!(!voice_links::dials_for(higher, lower, false, false));
}

/// P-VOICE-FORWARDERS section 3.12: a publisher links only to the viewers its
/// own tree root feeds. A viewer under a relaying one is that viewer's, not
/// the publisher's, and the root's children are bounded by the fan-out.
#[test]
fn a_publisher_links_only_to_the_viewers_it_feeds() {
    let peer = |index: u8| StreamPeer {
        account_id: AccountId::from_bytes([index; 32]),
        device_id: DeviceId::from_bytes([index; 32]),
    };
    let direct = |index: u8| LiveViewer {
        peer: peer(index),
        parent: None,
        depth: 1,
    };
    let relayed = |index: u8| LiveViewer {
        peer: peer(index),
        parent: Some(peer(0)),
        depth: 2,
    };
    let live = LiveShare {
        generation: 1,
        settings: share_settings(),
        viewers: (0..usize::from(hub_core::limits::STREAM_MAX_CHILDREN))
            .map(|index| direct(u8::try_from(index).expect("a small index")))
            .chain((8..40).map(relayed))
            .collect(),
    };
    let state = ScreenShareState {
        live: BTreeMap::from([(TrackKind::CAMERA, live)]),
        ..ScreenShareState::default()
    };
    let watched: BTreeSet<(AccountId, DeviceId)> = voice_links::direct_viewers(&state);
    assert_eq!(
        watched.len(),
        usize::from(hub_core::limits::STREAM_MAX_CHILDREN),
        "the publisher keeps only the viewers its root feeds"
    );
    assert!(
        watched
            .iter()
            .all(|(account_id, _)| account_id.as_bytes()[0] < 8),
        "a viewer beyond the root's fan-out must not stay the publisher's"
    );
}

/// A 440 Hz tone frame, which no processing stage leaves to silence.
fn tone() -> Vec<i16> {
    (0..hub_audio::FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * 440.0 * sample as f32 / 48_000.0;
            (phase.sin() * 8_000.0) as i16
        })
        .collect()
}

/// The presence clock's now.
fn presence_now_ms() -> u64 {
    voice_presence::presence_now_ms().expect("the presence clock is available")
}

/// The device behind `handle` speaks for half a second, one frame each 20 ms
/// captured on the presence clock.
async fn speak(handle: &LiveAudioMediaHandle) {
    for _ in 0..SPOKEN_FRAMES {
        let frame = AudioCaptureFrame::new(tone(), presence_now_ms() * 1_000)
            .expect("a well-formed capture frame");
        let _ = handle.submit_capture(frame);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Lets whatever still plays die down, then drops it from every handle.
async fn quiet(handles: &[&LiveAudioMediaHandle]) {
    tokio::time::sleep(QUIET).await;
    for handle in handles {
        while handle.try_next_playout().is_some() {}
    }
}

/// Whether the device behind `handle` plays anything within [`HEAR_BOUND`].
async fn hears(handle: &LiveAudioMediaHandle) -> bool {
    tokio::time::timeout(HEAR_BOUND, handle.next_playout())
        .await
        .is_ok_and(|frame| frame.is_some())
}

/// An initiator's application for a hand-driven dial: it admits whoever
/// answers.
struct HandAuthority;

impl VoiceLinkAuthority for HandAuthority {
    fn now_ms(&self) -> u64 {
        presence_now_ms()
    }

    async fn local_participant(
        &self,
        _initiator: &VoiceLinkHello,
    ) -> Result<VoiceLinkParticipant, VoiceLinkCloseReason> {
        Err(VoiceLinkCloseReason::UNAUTHORIZED)
    }

    async fn admit_peer(
        &self,
        _peer: AuthenticatedTransportPeer,
        _transcript: &VoiceLinkTranscript,
        _local_role: VoiceLinkRole,
    ) -> Result<(), VoiceLinkCloseReason> {
        Ok(())
    }
}

/// A participation `member`'s device names by hand: `account_id`'s in
/// `channel_id` of `room_id`, under a join id of `join` bytes.
fn hand_participant(
    member: &TestAccount,
    account_id: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    join: u8,
) -> VoiceLinkParticipant {
    VoiceLinkParticipant {
        room_id,
        channel_id,
        account_id,
        manifest_id: ManifestId::from_bytes([0x5a; 32]),
        join_id: VoiceJoinId::from_bytes([join; 16]),
        device: Arc::clone(&member.device),
    }
}

/// `from`'s device dials `to`'s endpoint by hand, naming the participation
/// `participant` in its hello.
async fn hand_dial(
    network: &MemoryVoiceNetwork,
    from: &TestAccount,
    to: &TestAccount,
    participant: &VoiceLinkParticipant,
) -> Result<VoiceLink, VoiceLinkError> {
    let dialer = network.dialer(from.endpoint());
    let remote = endpoint_addr_from_device_route(to.endpoint(), None).expect("a dialable id");
    dial_voice_link(
        dialer.as_ref(),
        remote,
        &VoiceLinkCapacity::new(),
        participant,
        &HandAuthority,
    )
    .await
}

/// Whether a hand-driven dial was refused `UNAUTHORIZED` by its responder.
fn refused_unauthorized(dialed: &Result<VoiceLink, VoiceLinkError>) -> bool {
    matches!(
        dialed,
        Err(VoiceLinkError::ClosedByPeer {
            reason: VoiceLinkCloseReason::UNAUTHORIZED,
            retry_after_ms: None,
        })
    )
}

/// Answers one voice link with a `BUSY` close carrying [`BUSY_HINT_MS`]
/// after its initiator's hello, as a device at its link cap does.
async fn answer_busy(transport: Arc<dyn VoiceLinkTransport>) {
    let Ok((mut send, mut recv)) = transport.accept_bi().await else {
        return;
    };
    if read_frame_generic(&mut recv, &[MessageType::LiveAudio], FRAME_BOUND)
        .await
        .is_err()
    {
        return;
    }
    let close = VoiceLinkFrame {
        version: WireVersion::new(),
        kind: VoiceLinkFrameKind::Close {
            reason: VoiceLinkCloseReason::BUSY,
            retry_after_ms: Some(BUSY_HINT_MS),
        },
    };
    let body = encode_canonical_body(&close).expect("encode a close frame");
    let _ = write_frame_generic(&mut send, MessageType::LiveAudio, &body, FRAME_BOUND).await;
    let _ = transport.closed().await;
}

/// Plan slice V5b: three accounts' devices in one voice channel with media
/// attached end fully linked -- each holds two links, the lower (account,
/// device) of each pair having dialed it -- and what each says reaches the
/// other two.
#[tokio::test(start_paused = true)]
async fn three_devices_link_every_pair_and_hear_each_other() {
    let a = TestAccount::create("v5b-mesh-a").await;
    let b = TestAccount::create("v5b-mesh-b").await;
    let c = TestAccount::create("v5b-mesh-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (10, 11)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (12, 13)).await;
    let sessions = [&a_session, &b_with_a, &c_session, &b_with_c];
    wait_known(&[&a, &c], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&a, &b, &c];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let handles = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the three devices never linked every pair"
    );
    for account in everyone {
        for (peer, initiator) in connected(account) {
            assert_eq!(
                initiator,
                account.key() < peer,
                "the lower device of each pair dials it"
            );
        }
    }

    let playing: Vec<&LiveAudioMediaHandle> = handles.iter().collect();
    for (speaker, handle) in handles.iter().enumerate() {
        quiet(&playing).await;
        speak(handle).await;
        for (listener, other) in handles.iter().enumerate() {
            if listener != speaker {
                assert!(
                    hears(other).await,
                    "device {listener} never played what device {speaker} said"
                );
            }
        }
    }

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Plan slice V5b: a participant that leaves closes its links on both
/// sides; the two that stay keep their link and keep hearing each other.
#[tokio::test(start_paused = true)]
async fn a_leaving_participant_closes_its_links_and_the_others_keep_playing() {
    let a = TestAccount::create("v5b-leave-a").await;
    let b = TestAccount::create("v5b-leave-b").await;
    let c = TestAccount::create("v5b-leave-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (20, 21)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (22, 23)).await;
    let sessions = [&a_session, &b_with_a, &c_session, &b_with_c];
    wait_known(&[&a, &c], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&a, &b, &c];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let [_a_media, b_media, c_media] =
        everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the three devices never linked every pair"
    );

    a.app.scoped_rooms().leave_voice().expect("A leaves");
    assert!(
        a.app.scoped_rooms().voice_links().is_empty(),
        "leaving stops A's voice session with its links"
    );
    let gone = || link_to(&b, &a).is_none() && link_to(&c, &a).is_none();
    assert!(
        eventually(LIVE_BOUND, &sessions, gone).await,
        "B or C still holds a link to A"
    );
    assert!(fully_linked(&[&b, &c]), "B and C lost their own link");

    quiet(&[&b_media, &c_media]).await;
    speak(&b_media).await;
    assert!(hears(&c_media).await, "C stopped hearing B");

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Plan slice V5b: a kick takes the kicked participant's voice standing, and
/// with it every link to its device, at the owner that kicks and at a third
/// device the kick reaches.
#[tokio::test(start_paused = true)]
async fn a_kick_closes_the_kicked_devices_links() {
    let a = TestAccount::create("v5b-kick-a").await;
    let b = TestAccount::create("v5b-kick-b").await;
    let c = TestAccount::create("v5b-kick-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (30, 31)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (32, 33)).await;
    let sessions = [&c_session, &b_with_c];
    wait_known(&[&a, &c], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&a, &b, &c];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let _media = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the three devices never linked every pair"
    );

    b.app
        .scoped_rooms()
        .kick_member(&b.device, room_id, a.account_id(), 5_000)
        .expect("B kicks A");
    let owner_closed = || link_to(&b, &a).is_none();
    assert!(
        eventually(Duration::from_millis(100), &sessions, owner_closed).await,
        "the owner still holds a link to the kicked device"
    );
    let unlinked = || link_to(&c, &a).is_none() && connected(&a).is_empty();
    assert!(
        eventually(LIVE_BOUND, &sessions, unlinked).await,
        "a link to the kicked device stayed open"
    );
    assert_eq!(
        connected(&b),
        vec![(c.key(), b.key() < c.key())],
        "B and C stay linked"
    );

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Pairs a second device to `account`, then revokes `account`'s own device,
/// the one in the voice channel, with its account root, as the second device
/// would: answers the account's governance with both, while the revoked device
/// itself has not heard of them and keeps its own view.
fn revoke_the_device_in_voice(
    account: &TestAccount,
    password: &str,
) -> Vec<hub_core::governance::GovernanceEnvelope> {
    use hub_core::governance::GovernanceRefs;
    use hub_crypto::{OsEntropy, VaultRecordKind};

    let store = account.app.store();
    let governance =
        crate::pairing_authorization::load_current_governance(store, account.account_id())
            .expect("load the account's governance");
    let parents = governance
        .complete()
        .reduction()
        .governance_heads
        .as_slice()
        .to_vec();
    let root = store
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account.account_id(), VaultRecordKind::Root),
            &VaultPassword::new(password),
            1,
        )
        .expect("unlock the account root");
    let second = DeviceKeyBundle::generate(1, &mut OsEntropy).expect("a second device");
    let paired = root
        .root()
        .authorize_device(
            &second,
            CoreEndpointId::from_bytes([0x5e; 32]),
            GovernanceRefs::new(parents.clone()).expect("parents"),
            1,
        )
        .expect("pair the second device");
    let paired_id = paired.unsigned.governance_op_id;
    let revoked = root
        .root()
        .revoke_device(
            account.device.device_id(),
            account.device.generation(),
            0,
            None,
            GovernanceRefs::new(vec![paired_id]).expect("parents"),
            2,
        )
        .expect("revoke the device in voice");
    let mut operations = governance.operations().to_vec();
    operations.extend([paired, revoked]);
    operations
}

/// AS-7 row 15, VO-4 and RV-8 (`docs/design/protocol-guarantees.md`): a
/// device its account revokes while it is in a Space voice channel loses its
/// links there: once the other participants hold the account's governance
/// that no longer lists the device, they close their links to it and do not
/// link with it again, although the revoked device itself has not heard of
/// its revocation and keeps dialing; they keep their own link.
#[tokio::test(start_paused = true)]
async fn a_device_revoked_in_a_voice_channel_loses_its_links() {
    let a = TestAccount::create("as7-vo4-a").await;
    let b = TestAccount::create("as7-vo4-b").await;
    let c = TestAccount::create("as7-vo4-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (34, 35)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (36, 37)).await;
    let sessions = [&c_session, &b_with_c];
    wait_known(&[&a, &c], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&a, &b, &c];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let _media = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the three devices never linked every pair"
    );

    let governance = revoke_the_device_in_voice(&a, "as7-vo4-a");
    for peer in [&b, &c] {
        peer.app
            .store()
            .peer_governance()
            .merge_verified_closure(peer.account_id(), a.account_id(), &governance)
            .expect("the peer holds A's revocation");
    }
    let unlinked = || link_to(&b, &a).is_none() && link_to(&c, &a).is_none();
    assert!(
        eventually(LIVE_BOUND, &sessions, unlinked).await,
        "a link to the revoked device stayed open"
    );
    // It stays unlinked while the revoked device keeps trying.
    assert!(
        !eventually(LINK_BOUND, &sessions, || !unlinked()).await,
        "a link to the revoked device came back"
    );
    assert_eq!(
        connected(&b),
        vec![(c.key(), b.key() < c.key())],
        "B and C stay linked"
    );

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Plan slice V5b, owner decision 43: a participant whose standing is Listen
/// is linked like any other and hears, but is server-muted -- it sends
/// nothing -- and nothing it says is played.
#[tokio::test(start_paused = true)]
async fn a_listener_is_heard_by_nobody_and_hears_the_speakers() {
    let owner = TestAccount::create("v5b-listen-owner").await;
    let speaker = TestAccount::create("v5b-listen-speaker").await;
    let listener = TestAccount::create("v5b-listen-listener").await;
    let (room_id, memberships) = space_with_members(&owner, &[&speaker, &listener], 1_000);
    let access = [
        (
            RoomChannelAccessGrantee::Member {
                account_id: speaker.account_id(),
                membership_operation_id: memberships[0],
            },
            RoomChannelAccessMode::READ_WRITE,
        ),
        (
            RoomChannelAccessGrantee::Member {
                account_id: listener.account_id(),
                membership_operation_id: memberships[1],
            },
            RoomChannelAccessMode::READ_ONLY,
        ),
    ];
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(&owner.device, room_id, "stage", &access, 1_500)
        .expect("create the voice channel");

    let network = MemoryNetwork::new();
    let (speaker_session, owner_with_speaker) =
        session_with_owner(&network, &speaker, &owner, room_id, (40, 41)).await;
    let (listener_session, owner_with_listener) =
        session_with_owner(&network, &listener, &owner, room_id, (42, 43)).await;
    let sessions = [
        &speaker_session,
        &owner_with_speaker,
        &listener_session,
        &owner_with_listener,
    ];
    wait_known(&[&speaker, &listener], &sessions, room_id, voice).await;
    let standing = listener
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("list the listener's channels")
        .into_iter()
        .find(|summary| summary.channel_id == voice)
        .and_then(|summary| summary.voice_standing);
    assert_eq!(standing, Some(ScopedVoiceStanding::Listen));

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&owner, &speaker, &listener];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let [owner_media, speaker_media, listener_media] =
        everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the three devices never linked every pair"
    );
    let server_muted = |account: &TestAccount| account.app.scoped_voice_links.server_muted();
    assert_eq!(
        server_muted(&listener),
        Some(true),
        "a listener sends nothing"
    );
    assert_eq!(server_muted(&speaker), Some(false));
    assert_eq!(server_muted(&owner), Some(false));

    let playing = [&owner_media, &speaker_media, &listener_media];
    quiet(&playing).await;
    speak(&listener_media).await;
    assert!(!hears(&owner_media).await, "the owner played the listener");
    assert!(
        !hears(&speaker_media).await,
        "the speaker played the listener"
    );

    quiet(&playing).await;
    speak(&speaker_media).await;
    assert!(
        hears(&owner_media).await,
        "the owner never heard the speaker"
    );
    assert!(
        hears(&listener_media).await,
        "the listener never heard the speaker"
    );

    for session in [
        speaker_session,
        owner_with_speaker,
        listener_session,
        owner_with_listener,
    ] {
        let _ = session.stop().await;
    }
}

/// Plan slice V5c, the M12 relay-fallback rule: a link whose path is relayed
/// opens and carries media anyway, its status showing the relayed path, and
/// shows the direct path once the connection moves to one, the same link
/// throughout.
#[tokio::test(start_paused = true)]
async fn a_relayed_link_carries_audio_and_shows_its_path() {
    let owner = TestAccount::create("v5c-relay-owner").await;
    let member = TestAccount::create("v5c-relay-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (50, 51)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let pair = (owner.endpoint(), member.endpoint());
    voice_network.set_path(pair.0, pair.1, HubTransportPath::Relay);
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let media = everyone.map(|account| join_with_media(account, room_id, voice));
    let (dialer, other) = if owner.key() < member.key() {
        (0, 1)
    } else {
        (1, 0)
    };
    let relayed = || {
        link_to(everyone[dialer], everyone[other])
            == Some(ScopedVoiceLinkState::Connected {
                path: HubTransportPath::Relay,
                initiator: true,
            })
    };
    assert!(
        eventually(LINK_BOUND, &sessions, relayed).await,
        "the lower device never opened the relayed link"
    );

    // Nothing played before, so whatever plays now crossed the relay.
    speak(&media[dialer]).await;
    assert!(
        hears(&media[other]).await,
        "media never crossed the relayed link"
    );

    voice_network.set_path(pair.0, pair.1, HubTransportPath::Direct);
    let direct = || {
        link_to(everyone[dialer], everyone[other])
            == Some(ScopedVoiceLinkState::Connected {
                path: HubTransportPath::Direct,
                initiator: true,
            })
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, direct).await,
        "the link never showed the direct path"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice V5b: a device answers a hello for another voice channel, one
/// naming a join its account does not hold, and one from a device of its own
/// account with `UNAUTHORIZED`, and links to none of them.
#[tokio::test(start_paused = true)]
async fn hellos_for_another_channel_a_stale_join_or_the_same_account_are_refused() {
    let owner = TestAccount::create("v5b-refuse-owner").await;
    let member = TestAccount::create("v5b-refuse-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);
    let elsewhere = open_voice_channel(&owner, room_id, "elsewhere", 1_600);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (60, 61)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    attach_transport(&voice_network, &owner);
    let _owner_media = join_with_media(&owner, room_id, voice);
    member
        .app
        .scoped_rooms()
        .join_voice(&member.device, room_id, voice)
        .expect("the member joins the voice channel");
    let member_id = member.account_id();
    let seen = || {
        owner
            .app
            .scoped_room_runtime
            .voice_presence()
            .participants(room_id, voice)
            .iter()
            .any(|participant| participant.account_id == member_id)
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, seen).await,
        "the owner never saw the member join"
    );

    let hand = |account_id, channel_id, join| {
        hand_participant(&member, account_id, room_id, channel_id, join)
    };
    let cases = [
        ("another channel", hand(member_id, elsewhere, 0x61)),
        ("a stale join", hand(member_id, voice, 0x62)),
        ("the same account", hand(owner.account_id(), voice, 0x63)),
    ];
    for (case, participant) in cases {
        let dialed = hand_dial(&voice_network, &member, &owner, &participant).await;
        assert!(
            refused_unauthorized(&dialed),
            "{case}: expected UNAUTHORIZED, got {dialed:?}"
        );
    }
    assert!(
        connected(&owner).is_empty(),
        "the owner linked a refused device"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice V5b: a device whose peer answers `BUSY` dials again only once
/// the retry hint has passed.
#[tokio::test(start_paused = true)]
async fn a_busy_peer_is_dialed_again_after_its_retry_hint() {
    let owner = TestAccount::create("v5b-busy-owner").await;
    let member = TestAccount::create("v5b-busy-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (70, 71)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    // The lower device dials; the higher one takes part through presence
    // alone, its endpoint answered by hand at its link cap.
    let (lower, higher) = if owner.key() < member.key() {
        (&owner, &member)
    } else {
        (&member, &owner)
    };
    let voice_network = MemoryVoiceNetwork::new();
    let busy = voice_network.listen(higher.endpoint());
    let (dialed, mut dials) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok(transport) = busy.accept().await {
            if dialed.send(Instant::now()).is_err() {
                return;
            }
            tokio::spawn(answer_busy(transport));
        }
    });
    higher
        .app
        .scoped_rooms()
        .join_voice(&higher.device, room_id, voice)
        .expect("the higher device joins the voice channel");
    attach_transport(&voice_network, lower);
    let _media = join_with_media(lower, room_id, voice);

    let first = tokio::time::timeout(LINK_BOUND, dials.recv())
        .await
        .expect("the lower device dials")
        .expect("the hand responder runs");
    let waiting = || {
        link_to(lower, higher)
            == Some(ScopedVoiceLinkState::Retrying {
                reason: ScopedVoiceLinkRetry::Busy,
            })
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, waiting).await,
        "the lower device never waited out the BUSY refusal"
    );
    let second = tokio::time::timeout(LINK_BOUND, dials.recv())
        .await
        .expect("the lower device dials again")
        .expect("the hand responder runs");
    let waited = second - first;
    let hint = Duration::from_millis(u64::from(BUSY_HINT_MS));
    assert!(
        waited >= hint && waited < hint + Duration::from_secs(1),
        "dialed again {waited:?} after BUSY, not after its {hint:?} hint"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Who speaks at `account`, by (account id, device id).
fn speakers(account: &TestAccount) -> Vec<(AccountId, DeviceId)> {
    account.app.scoped_rooms().voice_speakers()
}

/// The indicator follows gated local speech and audible remote playout
/// within one frame. Silence and muted capture never count as speech.
#[tokio::test(start_paused = true)]
async fn speaking_follows_voiced_frames_and_never_a_muted_device() {
    let a = TestAccount::create("v8-speak-a").await;
    let b = TestAccount::create("v8-speak-b").await;
    let c = TestAccount::create("v8-speak-c").await;
    let (room_id, _) = space_with_members(&b, &[&a, &c], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (80, 81)).await;
    let (c_session, b_with_c) = session_with_owner(&network, &c, &b, room_id, (82, 83)).await;
    let sessions = [&a_session, &b_with_a, &c_session, &b_with_c];
    wait_known(&[&a, &c], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&a, &b, &c];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let [a_media, b_media, c_media] =
        everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the three devices never linked every pair"
    );
    c.app
        .scoped_rooms()
        .set_voice_flags(true, false)
        .expect("C mutes itself");
    quiet(&[&a_media, &b_media, &c_media]).await;
    for account in everyone {
        assert!(speakers(account).is_empty(), "somebody speaks in silence");
    }

    // Use the capture sample clock, just like the desktop audio worker.
    // Give the queued media work a turn at the instant of each capture.
    // The first packet may be comfort noise, so judge the second frame.
    let submit_tone = || {
        let frame = AudioCaptureFrame::new(tone(), a_media.next_capture_timestamp_us())
            .expect("a well-formed capture frame");
        assert_eq!(a_media.submit_capture(frame), crate::MediaQueuePush::Queued);
    };
    let frame_interval = Duration::from_millis(u64::from(hub_audio::FRAME_DURATION_MS));
    let first_frame = Instant::now();
    // A receiver starts its hold in SessionCore::playout. The jitter
    // buffer can still be silent when the sender's second packet arrives.
    let check_listener = async |listener: &TestAccount, media: &LiveAudioMediaHandle| {
        let mut changes = listener.app.scoped_rooms().subscribe_voice_speakers();
        let decoded = || {
            if media.speaking().remote {
                return true;
            }
            assert!(speakers(listener).is_empty(), "lit before audible playout");
            false
        };
        assert!(eventually(HEAR_BOUND, &sessions, decoded).await);
        let audible_at = media.speaking().stops_at.unwrap() - Duration::from_millis(300);
        let deadline = audible_at + frame_interval;
        let _shown = tokio::time::timeout_at(
            deadline,
            changes.wait_for(|active| active.as_slice() == [a.key()]),
        )
        .await
        .expect("the receiver shows A within one frame of audible playout")
        .expect("the speaker publisher is live");
        assert!(Instant::now() <= deadline);
    };
    let capture = async {
        submit_tone();
        settle().await;
        assert_eq!(Instant::now(), first_frame);
        tokio::time::sleep_until(first_frame + frame_interval).await;
        let second_frame = Instant::now();
        submit_tone();
        settle().await;
        assert_eq!(Instant::now(), second_frame);
        assert!(
            eventually(frame_interval, &sessions, || speakers(&a) == [a.key()]).await,
            "A was not speaking locally within one frame of its second capture"
        );
        for frame in 2..5_u32 {
            tokio::time::sleep_until(first_frame + frame_interval * frame).await;
            submit_tone();
        }
    };
    tokio::join!(
        capture,
        check_listener(&b, &b_media),
        check_listener(&c, &c_media)
    );
    assert!(
        everyone
            .iter()
            .all(|account| speakers(account) == [a.key()])
    );
    let last_frame = first_frame + frame_interval * 4;
    tokio::time::sleep_until(last_frame + Duration::from_millis(250)).await;
    assert!(
        everyone
            .iter()
            .all(|account| speakers(account) == [a.key()]),
        "A stopped counting within 300 ms of its last voiced frame"
    );
    tokio::time::sleep_until(last_frame + Duration::from_millis(350)).await;
    for account in everyone {
        assert!(
            speakers(account).is_empty(),
            "A still counts 350 ms after its last voiced frame"
        );
    }

    speak(&c_media).await;
    for account in everyone {
        assert!(
            speakers(account).is_empty(),
            "a self-muted device counts as speaking"
        );
    }

    for session in [a_session, b_with_a, c_session, b_with_c] {
        let _ = session.stop().await;
    }
}

/// Plan slice S44e, as a real two-node run met it: the owner takes part in a
/// voice channel before a device joins its Space; the joiner, once its
/// session brought the Space's state, joins the channel too, and the two end
/// linked within seconds -- well before any heartbeat -- and stay linked.
#[tokio::test(start_paused = true)]
async fn an_owner_and_a_fresh_joiner_in_voice_link_within_seconds() {
    let owner = TestAccount::create("s44e-link-owner").await;
    let joiner = TestAccount::create("s44e-link-joiner").await;
    let rooms = owner.app.scoped_rooms();
    let room_id = rooms
        .create_space(&owner.device, "Space", 1_000)
        .expect("create space")
        .room_id;
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_050);
    let ticket = rooms
        .invite(&owner.device, room_id, joiner.account_id(), 1_100)
        .expect("invite the joiner");
    let voice_network = MemoryVoiceNetwork::new();
    attach_transport(&voice_network, &owner);
    let _owner_media = join_with_media(&owner, room_id, voice);

    let network = MemoryNetwork::new();
    let (owner_session, joiner_session) =
        fresh_join(&network, &owner, &joiner, room_id, &ticket, (90, 91)).await;
    let sessions = [&owner_session, &joiner_session];
    wait_known(&[&joiner], &sessions, room_id, voice).await;
    attach_transport(&voice_network, &joiner);
    let _joiner_media = join_with_media(&joiner, room_id, voice);
    let pair = [&owner, &joiner];
    assert!(
        eventually(LIVE_BOUND, &sessions, || fully_linked(&pair)).await,
        "the owner and the joiner never linked"
    );
    // Past a voice link heartbeat: nothing took the link down again.
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert!(fully_linked(&pair), "the link did not stay");

    let _ = joiner_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Plan slice S40, ADR 0055 decision 52: a member the local account blocked
/// stays in the voice channel and linked, but this device plays nothing it
/// says -- a local mute its participant row flags -- while the blocked
/// member, told nothing, still hears this device; an unblock plays it again
/// over the same link.
#[tokio::test(start_paused = true)]
async fn a_blocked_member_stays_linked_and_is_muted_locally() {
    let owner = TestAccount::create("s40-voice-owner").await;
    let member = TestAccount::create("s40-voice-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (110, 111)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let [owner_media, member_media] =
        everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the two devices never linked"
    );
    let flagged = |account: &TestAccount, peer: &TestAccount| {
        account
            .app
            .scoped_rooms()
            .voice_participants(room_id, voice)
            .expect("list the voice channel's participants")
            .into_iter()
            .find(|participant| participant.account_id == peer.account_id())
            .map(|participant| participant.blocked)
    };
    assert_eq!(flagged(&owner, &member), Some(false));

    blocks::set_blocked_for_test(&owner.app, &[member.account_id()]);
    settle().await;
    assert_eq!(
        flagged(&owner, &member),
        Some(true),
        "the blocked participant is not flagged"
    );
    assert_eq!(flagged(&member, &owner), Some(false));
    let playing = [&owner_media, &member_media];
    quiet(&playing).await;
    speak(&member_media).await;
    assert!(
        !hears(&owner_media).await,
        "the owner played a member it blocked"
    );
    assert!(
        fully_linked(&everyone),
        "the block took the blocked member's link down"
    );
    quiet(&playing).await;
    speak(&owner_media).await;
    assert!(
        hears(&member_media).await,
        "the blocked member stopped hearing the owner"
    );

    blocks::set_blocked_for_test(&owner.app, &[]);
    settle().await;
    assert_eq!(flagged(&owner, &member), Some(false));
    quiet(&playing).await;
    speak(&member_media).await;
    assert!(
        hears(&owner_media).await,
        "the owner never played the member again after the unblock"
    );
    assert!(fully_linked(&everyone), "the link did not stay");

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// T13: `account` as the screen share names it.
fn stream_peer(account: &TestAccount) -> StreamPeer {
    StreamPeer {
        account_id: account.account_id(),
        device_id: account.device.device_id(),
    }
}

fn share_settings() -> ShareSettings {
    ShareSettings {
        quality: ShareQuality {
            resolution: ShareResolution::P720,
            frame_rate: ShareFrameRate::Fps30,
            best_for: ShareBestFor::Motion,
        },
        stream: StreamSettings {
            codec: AudioCodecProfile::H264_ANNEXB,
            width: 1_280,
            height: 720,
            fps: 30,
            audio: false,
            source: hub_core::video_media::TrackKind::SCREEN,
            low: false,
        },
    }
}

/// T13: a synthetic encoder behind `app`'s share: `bytes`-byte frames at
/// 30 fps, a keyframe first and whenever the share asks for one. Returns
/// how the share ended, once it did.
fn encode(
    app: &Arc<HubApp>,
    mut events: mpsc::Receiver<SharerEvent>,
    bytes: usize,
) -> tokio::task::JoinHandle<Option<ShareEnd>> {
    let app = Arc::clone(app);
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(Duration::from_millis(33));
        let mut keyframe = true;
        let mut captured = 0_u64;
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Some(SharerEvent::KeyframeWanted { .. }) => keyframe = true,
                    Some(SharerEvent::Ended(end)) => return Some(end),
                    Some(_) => {}
                    None => return None,
                },
                _ = ticks.tick() => {
                    captured += 1;
                    let frame = EncodedVideoFrame {
                        track: TrackKind::SCREEN,
                        encoding: 0,
                        temporal: 0,
                        keyframe,
                        capture_timestamp_us: captured,
                        capture_unix_us: 0,
                        codec: AudioCodecProfile::H264_ANNEXB,
                        payload: vec![0x5a; bytes],
                    };
                    match app.screen_share().push_frame(frame) {
                        Ok(PushOutcome::Accepted) => keyframe = false,
                        Ok(PushOutcome::Dropped) => keyframe = true,
                        Err(_) => {}
                    }
                }
            }
        }
    })
}

/// The next frame `watch` decodes, within [`LIVE_BOUND`].
async fn next_video_frame(watch: &mut WatchSession) -> ViewerFrame {
    loop {
        let event = tokio::time::timeout(LIVE_BOUND, watch.events.recv())
            .await
            .expect("a video event in time")
            .expect("the watch runs");
        match event {
            ViewerEvent::Frame(frame) => return frame,
            ViewerEvent::Ended(end) => panic!("the watch ended: {end:?}"),
            ViewerEvent::Info(_)
            | ViewerEvent::Notice(_)
            | ViewerEvent::Serving(_)
            | ViewerEvent::Draw(_)
            | ViewerEvent::Stroke(_)
            | ViewerEvent::Control(_) => {}
        }
    }
}

/// How `watch` ends, within [`LIVE_BOUND`].
async fn watch_end(watch: &mut WatchSession) -> WatchEnd {
    loop {
        let event = tokio::time::timeout(LIVE_BOUND, watch.events.recv())
            .await
            .expect("a video event in time")
            .expect("the watch runs");
        if let ViewerEvent::Ended(end) = event {
            return end;
        }
    }
}

/// Who `account` sees streaming in `channel_id`.
fn streamers(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(AccountId, DeviceId)> {
    account
        .app
        .scoped_rooms()
        .voice_streamers(room_id, channel_id)
}

/// T13: a participant goes live in its voice channel; another watches over
/// the voice link between them and gets the stream in order from a
/// keyframe; every reader of the channel sees the LIVE badge until the share
/// stops, and the watch ends with it.
#[tokio::test(start_paused = true)]
async fn a_space_share_reaches_a_viewer_over_its_voice_link_and_shows_live() {
    let owner = TestAccount::create("t13-share-owner").await;
    let member = TestAccount::create("t13-share-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (120, 121)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let _media = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the two devices never linked"
    );
    settle().await;

    let share = owner
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the owner goes live");
    let encoder = encode(&owner.app, share.events, 4_000);
    let live = || streamers(&member, room_id, voice) == [owner.key()];
    assert!(
        eventually(LIVE_BOUND, &sessions, live).await,
        "the member never saw the LIVE badge"
    );
    assert_eq!(streamers(&owner, room_id, voice), [owner.key()]);

    let mut watch = member
        .app
        .screen_share()
        .watch(
            stream_peer(&owner),
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .expect("the member watches");
    let first = next_video_frame(&mut watch).await;
    assert!(first.keyframe);
    let mut last = first.sequence;
    for _ in 0..20 {
        let frame = next_video_frame(&mut watch).await;
        assert_eq!(frame.sequence, last + 1);
        last = frame.sequence;
    }
    let state = owner.app.screen_share().state();
    let viewers: Vec<StreamPeer> = state
        .live
        .get(&TrackKind::SCREEN)
        .expect("the owner is live")
        .viewers
        .iter()
        .map(|viewer| viewer.peer)
        .collect();
    assert_eq!(viewers, [stream_peer(&member)]);

    owner
        .app
        .screen_share()
        .stop(TrackKind::SCREEN)
        .await
        .expect("the owner stops");
    assert_eq!(watch_end(&mut watch).await, WatchEnd::StreamEnded);
    assert_eq!(
        encoder.await.expect("the encoder ran"),
        Some(ShareEnd::Stopped)
    );
    let gone = || streamers(&member, room_id, voice).is_empty();
    assert!(
        eventually(LIVE_BOUND, &sessions, gone).await,
        "the LIVE badge stayed"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// T13: a kicked viewer's voice link closes, and its watch ends with it; the
/// sharer no longer counts it.
#[tokio::test(start_paused = true)]
async fn a_kick_ends_the_kicked_viewers_watch() {
    let owner = TestAccount::create("t13-kick-owner").await;
    let member = TestAccount::create("t13-kick-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (122, 123)).await;
    let sessions = [&owner_session];
    wait_known(
        &[&member],
        &[&member_session, &owner_session],
        room_id,
        voice,
    )
    .await;
    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let _media = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the two devices never linked"
    );
    settle().await;
    let share = owner
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the owner goes live");
    let _encoder = encode(&owner.app, share.events, 2_000);
    let mut watch = member
        .app
        .screen_share()
        .watch(
            stream_peer(&owner),
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .expect("the member watches");
    next_video_frame(&mut watch).await;

    owner
        .app
        .scoped_rooms()
        .kick_member(&owner.device, room_id, member.account_id(), 5_000)
        .expect("the owner kicks the member");
    let end = watch_end(&mut watch).await;
    assert!(
        matches!(end, WatchEnd::LinkLost | WatchEnd::CallLeft),
        "{end:?}"
    );
    let unwatched = || {
        owner
            .app
            .screen_share()
            .state()
            .live
            .get(&TrackKind::SCREEN)
            .is_some_and(|live| live.viewers.is_empty())
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, unwatched).await,
        "the kicked member still counts as a viewer"
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// T13: going live needs Speak standing; a standing that falls to Listen
/// ends the share at once, and the badge goes with it. A viewer the sharer
/// blocked is refused as unavailable.
#[tokio::test(start_paused = true)]
async fn a_listen_standing_ends_the_share_and_a_blocked_viewer_is_refused() {
    let owner = TestAccount::create("t13-listen-owner").await;
    let member = TestAccount::create("t13-listen-member").await;
    let (room_id, memberships) = space_with_members(&owner, &[&member], 1_000);
    let voice = owner
        .app
        .scoped_rooms()
        .create_voice_channel(
            &owner.device,
            room_id,
            "stage",
            &[(
                RoomChannelAccessGrantee::Everyone,
                RoomChannelAccessMode::READ_ONLY,
            )],
            1_500,
        )
        .expect("create the voice channel");
    let speak = owner
        .app
        .scoped_rooms()
        .grant_channel_access(
            &owner.device,
            room_id,
            voice,
            RoomChannelAccessGrantee::Member {
                account_id: member.account_id(),
                membership_operation_id: memberships[0],
            },
            RoomChannelAccessMode::READ_WRITE,
            1_600,
        )
        .expect("the member may speak");

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (124, 125)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;
    let standing = || {
        member
            .app
            .scoped_rooms()
            .channels(room_id)
            .ok()
            .and_then(|channels| {
                channels
                    .into_iter()
                    .find(|summary| summary.channel_id == voice)
                    .and_then(|summary| summary.voice_standing)
            })
    };
    assert!(
        eventually(LIVE_BOUND, &sessions, || standing()
            == Some(ScopedVoiceStanding::Speak))
        .await,
        "the member never held Speak standing"
    );

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let _media = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the two devices never linked"
    );
    settle().await;

    // The owner blocks the member: its watch of the owner is refused.
    blocks::set_blocked_for_test(&owner.app, &[member.account_id()]);
    settle().await;
    let owner_share = owner
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the owner goes live");
    let _owner_encoder = encode(&owner.app, owner_share.events, 2_000);
    let mut refused = member
        .app
        .screen_share()
        .watch(
            stream_peer(&owner),
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .expect("the watch starts");
    assert_eq!(watch_end(&mut refused).await, WatchEnd::Unavailable);

    // The member goes live, then loses Speak standing.
    let share = member
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the member goes live");
    let encoder = encode(&member.app, share.events, 2_000);
    let live = || streamers(&owner, room_id, voice).contains(&member.key());
    assert!(
        eventually(LIVE_BOUND, &sessions, live).await,
        "the owner never saw the member live"
    );
    owner
        .app
        .scoped_rooms()
        .revoke_channel_access(&owner.device, room_id, voice, speak, 5_000)
        .expect("the owner takes the member's Speak standing");
    assert_eq!(
        tokio::time::timeout(LIVE_BOUND, encoder)
            .await
            .expect("the share ends in time")
            .expect("the encoder ran"),
        Some(ShareEnd::ListenStanding)
    );
    let gone = || !streamers(&owner, room_id, voice).contains(&member.key());
    assert!(
        eventually(LIVE_BOUND, &sessions, gone).await,
        "the member's LIVE badge stayed"
    );
    assert_eq!(
        member
            .app
            .screen_share()
            .start(share_settings())
            .await
            .err(),
        Some(ScreenShareError::NoSpeakStanding)
    );

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// Moderation pack: a timed-out member streams nothing. Its share ends as
/// if it had lost Speak standing, a new share is refused, peers drop its
/// LIVE badge and show it unable to stream; its standing itself is
/// untouched.
#[tokio::test(start_paused = true)]
async fn a_timeout_ends_the_members_share_and_refuses_a_new_one() {
    let owner = TestAccount::create("t13-timeout-owner").await;
    let member = TestAccount::create("t13-timeout-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (126, 127)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let _media = everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the two devices never linked"
    );
    settle().await;

    let share = member
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the member goes live");
    let encoder = encode(&member.app, share.events, 2_000);
    let live = || streamers(&owner, room_id, voice).contains(&member.key());
    assert!(
        eventually(LIVE_BOUND, &sessions, live).await,
        "the owner never saw the member live"
    );

    let now_ms = hub_core::time::unix_now_ms().expect("the wall clock is available");
    owner
        .app
        .scoped_rooms()
        .time_out_member(
            &owner.device,
            room_id,
            member.account_id(),
            Some(3_600_000),
            now_ms,
        )
        .expect("the owner times the member out");
    assert_eq!(
        tokio::time::timeout(LIVE_BOUND, encoder)
            .await
            .expect("the share ends in time")
            .expect("the encoder ran"),
        Some(ShareEnd::ListenStanding)
    );
    let gone = || !streamers(&owner, room_id, voice).contains(&member.key());
    assert!(
        eventually(LIVE_BOUND, &sessions, gone).await,
        "the member's LIVE badge stayed"
    );
    assert_eq!(
        member
            .app
            .screen_share()
            .start(share_settings())
            .await
            .err(),
        Some(ScreenShareError::NoSpeakStanding)
    );
    let member_can_stream = owner
        .app
        .scoped_rooms()
        .voice_participants(room_id, voice)
        .expect("the owner reads the participants")
        .into_iter()
        .find(|participant| participant.account_id == member.account_id())
        .map(|participant| participant.can_stream);
    assert_eq!(member_can_stream, Some(false));

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// T13: voice stays clear under video. The sharer's upload is throttled far
/// below what its stream needs and every third frame's stream is lost, yet
/// what it says still reaches the viewer at once, and video keeps coming,
/// caught up at keyframes.
#[tokio::test(start_paused = true)]
async fn voice_stays_clear_under_video_with_loss_and_a_throttle() {
    let owner = TestAccount::create("t13-clear-owner").await;
    let member = TestAccount::create("t13-clear-member").await;
    let (room_id, _) = space_with_members(&owner, &[&member], 1_000);
    let voice = open_voice_channel(&owner, room_id, "lounge", 1_500);

    let network = MemoryNetwork::new();
    let (member_session, owner_session) =
        session_with_owner(&network, &member, &owner, room_id, (126, 127)).await;
    let sessions = [&member_session, &owner_session];
    wait_known(&[&member], &sessions, room_id, voice).await;

    let voice_network = MemoryVoiceNetwork::new();
    voice_network.throttle_uploads(owner.endpoint(), 60_000);
    voice_network.lose_video_streams(owner.endpoint(), member.endpoint(), 3);
    let everyone = [&owner, &member];
    for account in everyone {
        attach_transport(&voice_network, account);
    }
    let [owner_media, member_media] =
        everyone.map(|account| join_with_media(account, room_id, voice));
    assert!(
        eventually(LINK_BOUND, &sessions, || fully_linked(&everyone)).await,
        "the two devices never linked"
    );
    settle().await;

    let share = owner
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the owner goes live");
    // 10 KB a frame at 30 fps: five times what the upload carries.
    let _encoder = encode(&owner.app, share.events, 10_000);
    let mut watch = member
        .app
        .screen_share()
        .watch(
            stream_peer(&owner),
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .expect("the member watches");
    next_video_frame(&mut watch).await;

    quiet(&[&owner_media, &member_media]).await;
    speak(&owner_media).await;
    assert!(
        hears(&member_media).await,
        "the member stopped hearing the owner under video"
    );
    // Video still arrives, at keyframes after what could not be carried.
    let later = next_video_frame(&mut watch).await;
    assert!(later.sequence > 0);

    let _ = member_session.stop().await;
    let _ = owner_session.stop().await;
}

/// BE-01: once the router's channel closes, an inbound handshake still
/// waiting for its peer is aborted and its connection closed at once,
/// instead of running on to its deadline.
#[tokio::test(start_paused = true)]
async fn closing_the_voice_link_channel_closes_waiting_handshakes() {
    let account = TestAccount::create("be01-drain").await;
    let network = MemoryVoiceNetwork::new();
    let listener = network.listen(account.endpoint());
    let (inbound, receiver) = mpsc::channel(MAX_PENDING_VOICE_LINKS);
    voice_links::attach_voice_link_transport(
        &account.app,
        network.dialer(account.endpoint()),
        receiver,
    );
    let capacity = voice_links::voice_link_capacity(&account.app);
    let remote = endpoint_addr_from_device_route(account.endpoint(), None).expect("a dialable id");
    let dialed = network
        .dialer(CoreEndpointId::from_bytes([0x5b; 32]))
        .dial(remote)
        .await
        .expect("the stranger connects");
    let link = listener.accept().await.expect("the link arrives");
    let link = capacity
        .admit_inbound(link, hub_net::PeerStanding::Account)
        .expect("the router admits it");
    inbound.send(link).await.expect("the drain takes it");
    tokio::time::sleep(Duration::from_secs(1)).await;

    drop(inbound);
    tokio::time::timeout(Duration::from_secs(1), dialed.closed())
        .await
        .expect("a waiting handshake outlived its router's channel");
}

/// V1: the call status notice `account` shows now.
fn call_notice(account: &TestAccount) -> Option<voice_links::ScopedVoiceCallNotice> {
    account.app.scoped_rooms().voice_call_status().notice
}

/// Two members in a call, linked over a fresh memory voice network.
async fn linked_pair(
    name: &str,
    seeds: (u8, u8),
) -> (
    TestAccount,
    TestAccount,
    RoomId,
    RoomChannelId,
    LiveAudioMediaHandle,
    LiveAudioMediaHandle,
    [sync::ScopedSyncHandle; 2],
) {
    let voice_network = MemoryVoiceNetwork::new();
    linked_pair_on(name, seeds, &voice_network).await
}

/// Two members in a call, linked over `voice_network`.
async fn linked_pair_on(
    name: &str,
    seeds: (u8, u8),
    voice_network: &MemoryVoiceNetwork,
) -> (
    TestAccount,
    TestAccount,
    RoomId,
    RoomChannelId,
    LiveAudioMediaHandle,
    LiveAudioMediaHandle,
    [sync::ScopedSyncHandle; 2],
) {
    let a = TestAccount::create(&format!("{name}-a")).await;
    let b = TestAccount::create(&format!("{name}-b")).await;
    let (room_id, _) = space_with_members(&b, &[&a], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);
    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, seeds).await;
    wait_known(&[&a], &[&a_session, &b_with_a], room_id, voice).await;
    attach_transport(voice_network, &a);
    attach_transport(voice_network, &b);
    let a_media = join_with_media(&a, room_id, voice);
    let b_media = join_with_media(&b, room_id, voice);
    let sessions = [a_session, b_with_a];
    assert!(
        eventually(LINK_BOUND, &[&sessions[0], &sessions[1]], || fully_linked(
            &[&a, &b]
        ))
        .await,
        "the pair never linked"
    );
    (a, b, room_id, voice, a_media, b_media, sessions)
}

/// V1: the other participant stays in the call but no link to it comes back:
/// the call shows its links down, and past the deadline this device leaves
/// it, its media stopped, showing the connection lost.
#[tokio::test(start_paused = true)]
async fn a_linkless_call_ends_at_its_deadline_and_stops_its_media() {
    let (a, b, _, _, a_media, _b_media, sessions) = linked_pair("v1-ends", (40, 41)).await;
    let handles = [&sessions[0], &sessions[1]];
    // B's media stops; its participation stays, so A expects it.
    voice_links::detach_media(&b.app);
    assert!(
        eventually(LIVE_BOUND, &handles, || call_notice(&a)
            == Some(voice_links::ScopedVoiceCallNotice::LinksDown))
        .await,
        "A never showed its links down"
    );
    assert!(a.app.scoped_rooms().local_voice_channel().is_some());
    assert!(
        eventually(Duration::from_secs(100), &handles, || a_media.is_stopped()).await,
        "A's media never stopped"
    );
    assert_eq!(a.app.scoped_rooms().local_voice_channel(), None, "A left");
    assert_eq!(
        call_notice(&a),
        Some(voice_links::ScopedVoiceCallNotice::ConnectionLost)
    );
    for session in sessions {
        let _ = session.stop().await;
    }
}

/// V1/G4: a call whose links are down past the deadline ends when this
/// device's own network has no reachability evidence, even though the
/// network transport still holds local addresses.
#[tokio::test(start_paused = true)]
async fn a_linkless_call_ends_when_this_device_has_no_network() {
    let voice_network = MemoryVoiceNetwork::new();
    let (a, b, _, _, a_media, _b_media, sessions) =
        linked_pair_on("v1-network", (50, 51), &voice_network).await;
    let handles = [&sessions[0], &sessions[1]];
    voice_links::detach_media(&b.app);
    voice_network.set_network_up(false);
    assert!(
        eventually(LIVE_BOUND, &handles, || call_notice(&a)
            == Some(voice_links::ScopedVoiceCallNotice::LinksDown))
        .await,
        "A never showed its links down"
    );
    assert!(
        eventually(Duration::from_secs(100), &handles, || a_media.is_stopped()).await,
        "A's media never stopped"
    );
    assert_eq!(a.app.scoped_rooms().local_voice_channel(), None, "A left");
    assert_eq!(
        call_notice(&a),
        Some(voice_links::ScopedVoiceCallNotice::ConnectionLost)
    );
    for session in sessions {
        let _ = session.stop().await;
    }
}

/// V1: links back within the deadline resume the call as before.
#[tokio::test(start_paused = true)]
async fn a_short_outage_resumes_the_call() {
    let (a, b, _, _, a_media, _b_media, sessions) = linked_pair("v1-short", (42, 43)).await;
    let handles = [&sessions[0], &sessions[1]];
    voice_links::detach_media(&b.app);
    assert!(
        eventually(LIVE_BOUND, &handles, || call_notice(&a)
            == Some(voice_links::ScopedVoiceCallNotice::LinksDown))
        .await
    );
    tokio::time::sleep(Duration::from_secs(30)).await;
    let (_b_again, media) = live_audio_media_channel();
    b.app
        .scoped_rooms()
        .attach_voice_media(media)
        .expect("B attaches media again");
    assert!(
        eventually(LINK_BOUND, &handles, || fully_linked(&[&a, &b])).await,
        "the pair never linked again"
    );
    assert_eq!(call_notice(&a), None, "the links are back");
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert!(!a_media.is_stopped(), "the call goes on");
    assert!(a.app.scoped_rooms().local_voice_channel().is_some());
    for session in sessions {
        let _ = session.stop().await;
    }
}

/// V1/F4: the only other participant vanishes and its voice state expires
/// while this device's network is fine: nobody is expected, so the call is
/// solo and never ends.
#[tokio::test(start_paused = true)]
async fn a_call_whose_only_other_participant_vanishes_never_ends() {
    let (a, b, _, _, a_media, _b_media, sessions) = linked_pair("v1-vanish", (46, 47)).await;
    b.app.scoped_rooms().leave_voice().expect("B leaves");
    tokio::time::sleep(Duration::from_millis(
        voice_presence::VOICE_STATE_EXPIRY_MS + 1,
    ))
    .await;
    tokio::time::sleep(Duration::from_secs(100)).await;
    assert!(!a_media.is_stopped(), "the solo call ended");
    assert!(a.app.scoped_rooms().local_voice_channel().is_some());
    assert_ne!(
        call_notice(&a),
        Some(voice_links::ScopedVoiceCallNotice::ConnectionLost)
    );
    for session in sessions {
        let _ = session.stop().await;
    }
}

/// V1/F5: a call this device was refused keeps its refusal notice; it is not
/// linkless and does not leave through the linkless path.
#[tokio::test(start_paused = true)]
async fn a_refused_call_keeps_its_refusal_notice() {
    let (a, b, _, _, a_media, _b_media, sessions) = linked_pair("v1-refused", (48, 49)).await;
    a.app.scoped_voice_links.show_call_notice_for_test(Some(
        voice_links::ScopedVoiceCallNotice::Full(voice_links::ScopedVoiceCallFull::NeedsUpdate),
    ));
    voice_links::detach_media(&b.app);
    tokio::time::sleep(Duration::from_secs(100)).await;
    assert_eq!(
        call_notice(&a),
        Some(voice_links::ScopedVoiceCallNotice::Full(
            voice_links::ScopedVoiceCallFull::NeedsUpdate
        )),
        "the refusal notice was replaced"
    );
    assert!(
        !a_media.is_stopped(),
        "the refused call left through linkless"
    );
    assert!(a.app.scoped_rooms().local_voice_channel().is_some());
    for session in sessions {
        let _ = session.stop().await;
    }
}

/// V1: a device alone in its channel has no link to lose; its call never
/// ends.
#[tokio::test(start_paused = true)]
async fn a_solo_call_never_ends() {
    let a = TestAccount::create("v1-solo-a").await;
    let b = TestAccount::create("v1-solo-b").await;
    let (room_id, _) = space_with_members(&b, &[&a], 1_000);
    let voice = open_voice_channel(&b, room_id, "lounge", 1_500);
    let network = MemoryNetwork::new();
    let (a_session, b_with_a) = session_with_owner(&network, &a, &b, room_id, (44, 45)).await;
    wait_known(&[&a], &[&a_session, &b_with_a], room_id, voice).await;
    let voice_network = MemoryVoiceNetwork::new();
    attach_transport(&voice_network, &a);
    let media = join_with_media(&a, room_id, voice);
    tokio::time::sleep(Duration::from_secs(300)).await;
    assert!(!media.is_stopped(), "the solo call goes on");
    assert!(a.app.scoped_rooms().local_voice_channel().is_some());
    assert_eq!(call_notice(&a), None);
    for session in [a_session, b_with_a] {
        let _ = session.stop().await;
    }
}

/// Voice forwarding never counts on the screen-share upload estimate: until
/// the hub has measured the upload, a device reports the voice estimate's
/// capacity whatever that estimate says.
#[tokio::test]
async fn an_unmeasured_device_reports_the_voice_estimate_capacity() {
    let dir = tempfile::tempdir().expect("create test data directory");
    let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
    assert_eq!(app.screen_share().measured_upload_bps(), None);
    for estimate in [1_000_000, 100_000_000] {
        app.screen_share().set_relay_settings(crate::RelaySettings {
            upload_estimate_bps: estimate,
            ..app.screen_share().relay_settings()
        });
        assert_eq!(voice_links::local_capacity(&app, 2), 10, "{estimate}");
    }
}
