//! P-VOICE-FORWARDERS end to end: large voice calls of real apps in one
//! process, over `hub_net::voice_link::MemoryVoiceNetwork`, with voice
//! presence carried over real sessions on `hub_net::MemoryNetwork` and a
//! paused clock, which also moves the presence clock. Media is synthetic:
//! tone frames go into a device's capture queue, and what it plays comes
//! out of its media handle.
//!
//! The helpers are trimmed copies of `voice_links_tests.rs`'s own, per the
//! convention of copying rather than sharing across sibling test modules.
//! Every member holds one session, with the Space's owner, which forwards
//! the voice states between them.
//!
//! Screen sharing in such a call links on demand (section 3.12):
//! [`a_listener_watches_another_listeners_share_over_a_share_only_link`],
//! and a camera's viewer opens its publisher's link the same way:
//! [`a_listener_watches_a_camera_over_a_link_opened_on_demand`]. A share's
//! link is dialed by one side only, and a dropped one is dialed again by that
//! side: [`a_dropped_viewer_link_is_dialed_by_one_side`].
//!
//! [`seventy_five_participants_hold_one_forwarded_call`] is `#[ignore]` and
//! runs alone, in release mode:
//!
//! ```text
//! cargo test --release -p hub-app --lib -- --ignored --exact --nocapture \
//!     scoped_room::voice_forward_tests::seventy_five_participants_hold_one_forwarded_call
//! ```

use std::{collections::BTreeSet, sync::Arc, time::Duration};

use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId as CoreEndpointId, RoomChannelId, RoomId},
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode},
    room_scoped_session::ROOM_SCOPED_SESSION_ALPN,
    video_media::TrackKind,
    wire::AudioCodecProfile,
};
use hub_crypto::{DeviceKeyBundle, VaultPassword};
use hub_net::{
    EndpointMode, MemoryNetwork, ScopedDialer, ScopedLink, ScopedListener,
    voice_link::{MAX_PENDING_VOICE_LINKS, MemoryVoiceNetwork},
};
use hub_store::LocalIdentity;
use tokio::{sync::mpsc, time::Instant};

use crate::{
    AudioCaptureFrame, EncodedVideoFrame, HubApp, InitialVaultProtector, LiveAudioMediaHandle,
    PushOutcome, RelaySettings, ScopedRoomError, ScopedVoiceCallFull, ScopedVoiceLinkState,
    ScreenShareError, ShareBestFor, ShareEnd, ShareFrameRate, ShareQuality, ShareResolution,
    ShareSettings, SharerEvent, StreamPeer, StreamSettings, VideoDecoders, ViewerEvent,
    ViewerFrame, WatchAsk, WatchEnd, WatchSession, live_audio_media_channel,
};

use super::{
    authoring, governance, scoped_session_accept, scoped_session_initiate, sync, voice_links,
    voice_presence,
};

/// Bound on waiting for what the live path delivers.
const LIVE_BOUND: Duration = Duration::from_secs(10);
/// Bound on a call settling: links dialed, forwarders claimed in turn,
/// listeners attached, and the mesh links let go after the overlap.
const SETTLE_BOUND: Duration = Duration::from_secs(120);
/// Bound on a call going back to a mesh: the minute it holds small first.
const MESH_BOUND: Duration = Duration::from_secs(240);
/// How long a device listens for a frame another device spoke.
const HEAR_BOUND: Duration = Duration::from_secs(2);
/// How often a speaker speaks again for the devices that did not play it
/// yet: a call that just changed shape (a forwarder gone, a return to the
/// mesh) may still be moving its links and plans when the first words go
/// out, and what matters is that everyone hears once it has settled.
const HEAR_ATTEMPTS: usize = 5;
/// Quiet before a device speaks, so nothing played earlier is taken for
/// what it says.
const QUIET: Duration = Duration::from_secs(2);
/// Frames one device speaks at a time: half a second.
const SPOKEN_FRAMES: usize = 25;
/// The hub's wait for the link a watch needs (the screen share's
/// `LINK_WAIT`).
const LINK_WAIT: Duration = Duration::from_secs(5);

type Key = (AccountId, DeviceId);

/// Prevents paused time from auto-advancing while a store flush runs on the blocking pool.
/// Time progresses only in fixed steps, with at least that much real scheduling time between
/// steps. Protocol deadlines retain their bounds; machine load cannot consume them instantly.
struct TestClock(tokio::task::JoinHandle<()>);

impl TestClock {
    fn start() -> Self {
        Self(tokio::spawn(async {
            let step = Duration::from_millis(10);
            let mut last_step = std::time::Instant::now();
            loop {
                // Stay runnable to suppress auto-advance, but let both async tasks and the
                // blocking pool run without a busy loop monopolizing the test's CPU.
                std::thread::sleep(Duration::from_millis(1));
                tokio::task::yield_now().await;
                if last_step.elapsed() >= step {
                    tokio::time::advance(step).await;
                    last_step = std::time::Instant::now();
                }
            }
        }))
    }
}

impl Drop for TestClock {
    fn drop(&mut self) {
        self.0.abort();
    }
}
/// One locally created account plus its data directory.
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

    fn endpoint(&self) -> CoreEndpointId {
        self.identity.iroh_endpoint_id()
    }

    fn key(&self) -> Key {
        (self.account_id(), self.device.device_id())
    }

    /// This device as the screen share names it.
    fn stream_peer(&self) -> StreamPeer {
        StreamPeer {
            account_id: self.account_id(),
            device_id: self.device.device_id(),
        }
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

/// Invites `member` into `owner`'s Space and admits its acceptance.
fn invite_and_join(owner: &TestAccount, member: &TestAccount, room_id: RoomId, base_ms: u64) {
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
}

/// One Space the first of `accounts` creates, every other invited and
/// admitted, each pair holding the other's authority.
fn space_of(accounts: &[TestAccount], base_ms: u64) -> RoomId {
    let owner = &accounts[0];
    let space = owner
        .app
        .scoped_rooms()
        .create_space(&owner.device, "Space", base_ms)
        .expect("create space");
    let room_id = space.room_id;
    for a in accounts {
        for b in accounts {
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
    for (step, member) in (1_u64..).zip(&accounts[1..]) {
        invite_and_join(owner, member, room_id, base_ms + 100 * step);
    }
    room_id
}

fn knows_channel(account: &TestAccount, room_id: RoomId, channel_id: RoomChannelId) -> bool {
    governance::state(&account.app, room_id).is_ok_and(|state| state.channel(channel_id).is_some())
}

/// Waits until `done` holds, checking every 100 ms of virtual time for at
/// most `within`, and fails at once should any of `sessions` end first.
/// The checks walk every device of a large call, so they stay sparse.
async fn eventually(
    within: Duration,
    sessions: &[sync::ScopedSyncHandle],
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
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

/// A real session between `member` and `owner`; returns `member`'s handle,
/// then `owner`'s.
async fn session_with_owner(
    network: &MemoryNetwork,
    member: &TestAccount,
    owner: &TestAccount,
    room_id: RoomId,
    _seeds: (u8, u8),
) -> (sync::ScopedSyncHandle, sync::ScopedSyncHandle) {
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
    let member_session = sync::spawn_scoped_sync(
        Arc::clone(&member.app),
        member_link,
        initiated.expect("the member initiates"),
        Arc::clone(&member.device),
    );
    (member_session, owner_session)
}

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

/// `account` joins `channel_id` and attaches synthetic media.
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

/// The peer devices `account` holds an open link to.
fn connected(account: &TestAccount) -> BTreeSet<Key> {
    account
        .app
        .scoped_rooms()
        .voice_links()
        .into_iter()
        .filter(|status| matches!(status.state, ScopedVoiceLinkState::Connected { .. }))
        .map(|status| (status.account_id, status.device_id))
        .collect()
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

fn tone() -> Vec<i16> {
    (0..hub_audio::FRAME_SAMPLES_PER_CHANNEL)
        .map(|sample| {
            let phase = std::f32::consts::TAU * 440.0 * sample as f32 / 48_000.0;
            (phase.sin() * 8_000.0) as i16
        })
        .collect()
}

fn presence_now_ms() -> u64 {
    voice_presence::presence_now_ms().expect("the presence clock is available")
}

async fn speak(handle: &LiveAudioMediaHandle) {
    for _ in 0..SPOKEN_FRAMES {
        let frame = AudioCaptureFrame::new(tone(), presence_now_ms() * 1_000)
            .expect("a well-formed capture frame");
        let _ = handle.submit_capture(frame);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn quiet(handles: &[&LiveAudioMediaHandle]) {
    tokio::time::sleep(QUIET).await;
    for handle in handles {
        while handle.try_next_playout().is_some() {}
    }
}

async fn hears(handle: &LiveAudioMediaHandle) -> bool {
    tokio::time::timeout(HEAR_BOUND, handle.next_playout())
        .await
        .is_ok_and(|frame| frame.is_some())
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

/// A camera's one encoding: until M5 produces its low one.
fn camera_settings() -> ShareSettings {
    ShareSettings {
        stream: StreamSettings {
            source: TrackKind::CAMERA,
            ..share_settings().stream
        },
        ..share_settings()
    }
}

/// A synthetic encoder behind `app`'s `track` share: `bytes`-byte frames at
/// 30 fps, a keyframe first and whenever the share asks for one. Returns how
/// the share ended, once it did.
fn encode(
    app: &Arc<HubApp>,
    track: TrackKind,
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
                        track,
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

/// `count` accounts in one Space, each with a session to its owner, all
/// knowing one open voice channel, and a voice link transport each.
struct Call {
    accounts: Vec<TestAccount>,
    sessions: Vec<sync::ScopedSyncHandle>,
    room_id: RoomId,
    voice: RoomChannelId,
}

impl Call {
    async fn new(label: &str, count: usize) -> Self {
        Self::build(label, count, None).await
    }

    /// Like [`Self::new`], but the account at `missing` listens for and
    /// dials no voice link: it is in the channel and cannot be reached.
    async fn new_without_transport(label: &str, count: usize, missing: usize) -> Self {
        Self::build(label, count, Some(missing)).await
    }

    async fn build(label: &str, count: usize, missing: Option<usize>) -> Self {
        assert!((2..=120).contains(&count), "seeds run out past 120");
        let mut accounts = Vec::with_capacity(count);
        for index in 0..count {
            accounts.push(TestAccount::create(&format!("{label}-{index}")).await);
        }
        let room_id = space_of(&accounts, 1_000);
        let owner = &accounts[0];
        let voice = owner
            .app
            .scoped_rooms()
            .create_voice_channel(
                &owner.device,
                room_id,
                "stage",
                &[(
                    RoomChannelAccessGrantee::Everyone,
                    RoomChannelAccessMode::READ_WRITE,
                )],
                1_000 + 100 * count as u64,
            )
            .expect("create an open voice channel");
        let network = MemoryNetwork::new();
        let mut sessions = Vec::with_capacity(2 * count);
        for (index, member) in accounts.iter().enumerate().skip(1) {
            let seed = u8::try_from(2 * index).expect("a seed");
            let (member_session, owner_session) =
                session_with_owner(&network, member, owner, room_id, (seed, seed + 1)).await;
            sessions.push(member_session);
            sessions.push(owner_session);
        }
        for member in &accounts[1..] {
            let knows = || knows_channel(member, room_id, voice);
            assert!(
                eventually(LIVE_BOUND, &sessions, knows).await,
                "a member never learned of the voice channel"
            );
        }
        settle().await;
        let voice_network = MemoryVoiceNetwork::new();
        for (index, account) in accounts.iter().enumerate() {
            if missing != Some(index) {
                attach_transport(&voice_network, account);
            }
        }
        Self {
            accounts,
            sessions,
            room_id,
            voice,
        }
    }

    /// The accounts `indices` name join the channel with media, in turn.
    fn join(&self, indices: impl IntoIterator<Item = usize>) -> Vec<(usize, LiveAudioMediaHandle)> {
        indices
            .into_iter()
            .map(|index| {
                (
                    index,
                    join_with_media(&self.accounts[index], self.room_id, self.voice),
                )
            })
            .collect()
    }

    /// The forwarders `account`'s presence shows.
    fn forwarders_seen_by(&self, account: &TestAccount) -> BTreeSet<Key> {
        account
            .app
            .scoped_room_runtime
            .voice_presence()
            .call_members(self.room_id, self.voice)
            .into_iter()
            .filter(|member| member.forwarding)
            .map(|member| (member.speaker.account_id, member.speaker.device_id))
            .collect()
    }

    /// Whether the call of `joined` stands as P-VOICE-FORWARDERS settles it:
    /// on forwarders, every participant seeing the same ones, every other
    /// participant linked to exactly them and attached to one of them, and
    /// the forwarders relaying to everyone else between them.
    fn settled(&self, joined: &[usize]) -> bool {
        let first = &self.accounts[joined[0]];
        let forwarders = self.forwarders_seen_by(first);
        if forwarders.len() < 2 {
            return false;
        }
        let mut relaying = 0;
        for index in joined {
            let account = &self.accounts[*index];
            let status = account.app.scoped_rooms().voice_call_status();
            if !status.forwarded
                || status.notice.is_some()
                || self.forwarders_seen_by(account) != forwarders
            {
                return false;
            }
            let others: BTreeSet<Key> = forwarders
                .iter()
                .copied()
                .filter(|key| *key != account.key())
                .collect();
            if forwarders.contains(&account.key()) {
                relaying += status.relaying_for;
            } else if connected(account) != others {
                return false;
            }
        }
        relaying == joined.len() - forwarders.len()
    }

    /// How the call of `joined` stands, device by device, for a failure message: the
    /// forwarders and links it sees, by account index, and its call status.
    fn describe(&self, joined: &[usize]) -> String {
        let index_of = |key: &Key| {
            self.accounts
                .iter()
                .position(|account| account.key() == *key)
                .map_or_else(|| "?".to_owned(), |index| index.to_string())
        };
        let names = |keys: &BTreeSet<Key>| keys.iter().map(index_of).collect::<Vec<_>>().join(",");
        joined
            .iter()
            .map(|index| {
                let account = &self.accounts[*index];
                let status = account.app.scoped_rooms().voice_call_status();
                let members = account
                    .app
                    .scoped_room_runtime
                    .voice_presence()
                    .call_members(self.room_id, self.voice)
                    .into_iter()
                    .map(|member| (member.speaker.account_id, member.speaker.device_id))
                    .collect::<BTreeSet<Key>>();
                format!(
                    "
  {index}: forwarded={} relaying_for={} notice={:?} forwarders=[{}] linked=[{}] members=[{}]",
                    status.forwarded,
                    status.relaying_for,
                    status.notice,
                    names(&self.forwarders_seen_by(account)),
                    names(&connected(account)),
                    names(&members),
                )
            })
            .collect()
    }

    /// Every account of `joined` but `speaker` plays what `speaker` says,
    /// within [`HEAR_ATTEMPTS`] times of speaking.
    async fn everyone_hears(&self, handles: &[(usize, LiveAudioMediaHandle)], speaker: usize) {
        let playing: Vec<&LiveAudioMediaHandle> =
            handles.iter().map(|(_, handle)| handle).collect();
        quiet(&playing).await;
        let (_, spoken) = handles
            .iter()
            .find(|(index, _)| *index == speaker)
            .expect("the speaker joined");
        let mut waiting: Vec<&(usize, LiveAudioMediaHandle)> = handles
            .iter()
            .filter(|(index, _)| *index != speaker)
            .collect();
        for _ in 0..HEAR_ATTEMPTS {
            speak(spoken).await;
            let mut deaf = Vec::new();
            for entry in waiting {
                if !hears(&entry.1).await {
                    deaf.push(entry);
                }
            }
            waiting = deaf;
            if waiting.is_empty() {
                return;
            }
        }
        let deaf: Vec<usize> = waiting.iter().map(|(index, _)| *index).collect();
        panic!("devices {deaf:?} never played what device {speaker} said");
    }

    async fn stop(self) {
        for session in self.sessions {
            let _ = session.stop().await;
        }
    }
}

/// P-VOICE-FORWARDERS: fourteen participants run on forwarders. Every one
/// sees the same forwarders, every other one links only to them and is
/// relayed by one, and what a listener says reaches everyone, as does what
/// a forwarder says, also after a listener asks for another route.
#[tokio::test(start_paused = true)]
async fn fourteen_participants_switch_to_forwarders_and_everyone_hears_a_speaker() {
    let _clock = TestClock::start();
    let call = Call::new("vf-fourteen", 14).await;
    let joined: Vec<usize> = (0..14).collect();
    let handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled on forwarders"
    );
    let forwarders = call.forwarders_seen_by(&call.accounts[0]);
    // The need: the fewest forwarders whose slots, less the largest one's
    // (the headroom), hold every listener, each reporting what this device's
    // unmeasured voice upload gives it (ten each, so three).
    // A claim that crossed another's keeps one surplus forwarder: only a
    // surplus of more than one retires (`election`'s module doc).
    let need = (2..joined.len())
        .find(|count| {
            let slots = usize::from(voice_links::local_capacity(&call.accounts[0].app, *count));
            (count - 1) * slots >= joined.len() - count
        })
        .expect("some forwarders carry the call");
    assert!(
        (need..=need + 1).contains(&forwarders.len()),
        "need {need}: {forwarders:?}"
    );
    let listener = joined
        .iter()
        .copied()
        .find(|index| !forwarders.contains(&call.accounts[*index].key()))
        .expect("a listener");
    let forwarder = joined
        .iter()
        .copied()
        .find(|index| forwarders.contains(&call.accounts[*index].key()))
        .expect("a forwarder");
    call.everyone_hears(&handles, listener).await;
    call.everyone_hears(&handles, forwarder).await;

    // "Try another route": the listener moves to another forwarder and
    // still hears everyone.
    assert!(
        call.accounts[listener]
            .app
            .scoped_rooms()
            .try_another_voice_route()
    );
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled after another route"
    );
    call.everyone_hears(&handles, forwarder).await;
    call.stop().await;
}

/// P-VOICE-FORWARDERS section 3.8: a forwarder that leaves takes nobody with
/// it: its listeners find another, the election replaces it, and everyone
/// left still hears a speaker.
#[tokio::test(start_paused = true)]
async fn a_forwarder_leaving_moves_its_listeners_and_the_call_goes_on() {
    let _clock = TestClock::start();
    let call = Call::new("vf-leave", 14).await;
    let mut joined: Vec<usize> = (0..14).collect();
    let mut handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled on forwarders"
    );
    let forwarders = call.forwarders_seen_by(&call.accounts[0]);
    let leaving = joined
        .iter()
        .copied()
        .rev()
        .find(|index| forwarders.contains(&call.accounts[*index].key()))
        .expect("a forwarder");
    call.accounts[leaving]
        .app
        .scoped_rooms()
        .leave_voice()
        .expect("the forwarder leaves");
    joined.retain(|index| *index != leaving);
    handles.retain(|(index, _)| *index != leaving);
    // The call stands as it did until the leave reaches everyone: settled
    // again only once nobody holds the leaver as a member any more.
    let left = call.accounts[leaving].key();
    let gone = || {
        joined.iter().all(|index| {
            call.accounts[*index]
                .app
                .scoped_room_runtime
                .voice_presence()
                .call_members(call.room_id, call.voice)
                .iter()
                .all(|member| (member.speaker.account_id, member.speaker.device_id) != left)
        })
    };
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || gone()
            && call.settled(&joined))
        .await,
        "the call never settled again (device {leaving} left):{}",
        call.describe(&joined)
    );
    let now = call.forwarders_seen_by(&call.accounts[joined[0]]);
    assert!(!now.contains(&left));
    let listener = joined
        .iter()
        .copied()
        .find(|index| !now.contains(&call.accounts[*index].key()))
        .expect("a listener");
    call.everyone_hears(&handles, listener).await;
    call.stop().await;
}

/// P-VOICE-FORWARDERS section 3.1: a call that shrinks to eight goes back
/// to a mesh after a minute: nobody forwards any more, every pair links
/// again, and everyone hears a speaker.
#[tokio::test(start_paused = true)]
async fn dropping_to_eight_returns_to_mesh() {
    let _clock = TestClock::start();
    let call = Call::new("vf-mesh", 12).await;
    let mut joined: Vec<usize> = (0..12).collect();
    let mut handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled on forwarders"
    );
    for leaving in [11, 10, 9, 8] {
        call.accounts[leaving]
            .app
            .scoped_rooms()
            .leave_voice()
            .expect("a participant leaves");
    }
    joined.truncate(8);
    handles.truncate(8);
    let mesh = || {
        joined.iter().all(|index| {
            let account = &call.accounts[*index];
            let status = account.app.scoped_rooms().voice_call_status();
            let linked = connected(account);
            !status.forwarded
                && status.relaying_for == 0
                && call.forwarders_seen_by(account).is_empty()
                && joined
                    .iter()
                    .filter(|other| *other != index)
                    .all(|other| linked.contains(&call.accounts[*other].key()))
        })
    };
    assert!(
        eventually(MESH_BOUND, &call.sessions, mesh).await,
        "the call never went back to a mesh"
    );
    call.everyone_hears(&handles, 3).await;
    call.stop().await;
}

/// P-VOICE-FORWARDERS section 3.12: in a call on forwarders a listener
/// that goes live is linked to by everyone, share-only, and another
/// listener watches it over that link while voice stays on the forwarders.
/// Once the share ends, those links close after the linger and the call
/// stands as before.
#[tokio::test(start_paused = true)]
async fn a_listener_watches_another_listeners_share_over_a_share_only_link() {
    let _clock = TestClock::start();
    let call = Call::new("vf-share", 12).await;
    let joined: Vec<usize> = (0..12).collect();
    let handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled on forwarders"
    );
    let forwarders = call.forwarders_seen_by(&call.accounts[0]);
    let mut listeners = joined
        .iter()
        .copied()
        .filter(|index| !forwarders.contains(&call.accounts[*index].key()));
    let sharer = &call.accounts[listeners.next().expect("a listener to share")];
    let viewer = &call.accounts[listeners.next().expect("a listener to watch")];

    let share = sharer
        .app
        .screen_share()
        .start(share_settings())
        .await
        .expect("the listener goes live");
    let encoder = encode(&sharer.app, TrackKind::SCREEN, share.events, 4_000);
    let linked = || connected(viewer).contains(&sharer.key());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, linked).await,
        "the viewer never linked to the sharer"
    );
    let mut watch = viewer
        .app
        .screen_share()
        .watch(
            sharer.stream_peer(),
            TrackKind::SCREEN,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await
        .expect("the viewer watches");
    let first = next_video_frame(&mut watch).await;
    assert!(first.keyframe);
    let mut last = first.sequence;
    for _ in 0..20 {
        let frame = next_video_frame(&mut watch).await;
        assert_eq!(frame.sequence, last + 1);
        last = frame.sequence;
    }
    // Voice still goes through the forwarders, not the share's link.
    let status = viewer.app.scoped_rooms().voice_call_status();
    assert!(status.forwarded && status.relaying_for == 0);
    call.everyone_hears(&handles, joined[0]).await;

    sharer
        .app
        .screen_share()
        .stop(TrackKind::SCREEN)
        .await
        .expect("the sharer stops");
    assert_eq!(watch_end(&mut watch).await, WatchEnd::StreamEnded);
    assert_eq!(
        encoder.await.expect("the encoder ran"),
        Some(ShareEnd::Stopped)
    );
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the share's links never closed"
    );
    call.stop().await;
}

/// P-VOICE-FORWARDERS section 3.12: a camera is not a streamer, so a
/// listener holds no link to its publisher. Its watch waits for one, the
/// call opens that link on demand, frames flow over it, and the camera is
/// never listed as a streamer (which would link everyone to every camera).
#[tokio::test(start_paused = true)]
async fn a_listener_watches_a_camera_over_a_link_opened_on_demand() {
    let _clock = TestClock::start();
    let call = Call::new("vf-camera", 12).await;
    let joined: Vec<usize> = (0..12).collect();
    let _handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled on forwarders"
    );
    let forwarders = call.forwarders_seen_by(&call.accounts[0]);
    let mut listeners = joined
        .iter()
        .copied()
        .filter(|index| !forwarders.contains(&call.accounts[*index].key()));
    let publisher = &call.accounts[listeners.next().expect("a camera to publish")];
    let viewer = &call.accounts[listeners.next().expect("a camera to watch")];

    let share = publisher
        .app
        .screen_share()
        .start(camera_settings())
        .await
        .expect("the listener's camera goes live");
    let encoder = encode(&publisher.app, TrackKind::CAMERA, share.events, 4_000);

    // A camera shows as CAMERA in presence, never as a streamer, and the
    // viewer holds no link to its publisher yet.
    let streamers = publisher
        .app
        .scoped_room_runtime
        .voice_presence()
        .streamers(call.room_id, call.voice);
    assert!(
        !streamers.contains(&publisher.key()),
        "a camera was added to streamers"
    );
    assert!(
        !connected(viewer).contains(&publisher.key()),
        "the viewer already held a link to the camera's publisher"
    );

    let mut watch = tokio::time::timeout(
        LIVE_BOUND,
        viewer.app.screen_share().watch(
            publisher.stream_peer(),
            TrackKind::CAMERA,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        ),
    )
    .await
    .expect("the watch answered in time")
    .expect("the viewer watches the camera");
    assert!(
        connected(viewer).contains(&publisher.key()),
        "the watch never opened the publisher's link"
    );
    let first = next_video_frame(&mut watch).await;
    assert!(first.keyframe);
    assert_eq!(first.track, TrackKind::CAMERA);
    let mut last = first.sequence;
    for _ in 0..20 {
        let frame = next_video_frame(&mut watch).await;
        assert_eq!(frame.sequence, last + 1);
        last = frame.sequence;
    }
    // Past the share-only linger the link stands still: the viewer asks for
    // it while it is fed directly, and the publisher keeps the link of a
    // viewer placed under its own publication.
    tokio::time::sleep(Duration::from_secs(36)).await;
    assert!(
        connected(viewer).contains(&publisher.key()),
        "the camera's link closed while the watch ran"
    );

    publisher
        .app
        .screen_share()
        .stop(TrackKind::CAMERA)
        .await
        .expect("the camera stops");
    assert_eq!(watch_end(&mut watch).await, WatchEnd::StreamEnded);
    assert_eq!(
        encoder.await.expect("the encoder ran"),
        Some(ShareEnd::Stopped)
    );
    call.stop().await;
}

/// P-VOICE-FORWARDERS section 3.12: one side dials a share's link. A
/// viewer opens its camera's link, the lower-keyed publisher waits, and a
/// dropped link comes back as exactly one link that stays put.
#[tokio::test(start_paused = true)]
async fn a_dropped_viewer_link_is_dialed_by_one_side() {
    let _clock = TestClock::start();
    let call = Call::new("vf-viewer-redial", 12).await;
    let joined: Vec<usize> = (0..12).collect();
    let _handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, || call.settled(&joined)).await,
        "the call never settled on forwarders"
    );
    let forwarders = call.forwarders_seen_by(&call.accounts[0]);
    let mut listeners: Vec<&TestAccount> = joined
        .iter()
        .copied()
        .filter(|index| !forwarders.contains(&call.accounts[*index].key()))
        .map(|index| &call.accounts[index])
        .collect();
    listeners.sort_by_key(|account| account.key());
    let publisher = listeners.remove(0);
    let viewer = listeners[0];
    assert!(
        publisher.key() < viewer.key(),
        "the publisher is not the lower device"
    );

    let share = publisher
        .app
        .screen_share()
        .start(camera_settings())
        .await
        .expect("the camera goes live");
    let _encoder = encode(&publisher.app, TrackKind::CAMERA, share.events, 4_000);
    let mut watch = tokio::time::timeout(
        LIVE_BOUND,
        viewer.app.screen_share().watch(
            publisher.stream_peer(),
            TrackKind::CAMERA,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        ),
    )
    .await
    .expect("the watch answered in time")
    .expect("the viewer watches the camera");
    assert!(next_video_frame(&mut watch).await.keyframe);
    // The camera's viewer opens the link; the publisher has no viewer of its
    // own to dial yet.
    assert!(matches!(
        link_to(viewer, publisher),
        Some(ScopedVoiceLinkState::Connected {
            initiator: true,
            ..
        })
    ));
    assert!(matches!(
        link_to(publisher, viewer),
        Some(ScopedVoiceLinkState::Connected {
            initiator: false,
            ..
        })
    ));

    // Dropped, the watch ends with its link; whichever side's want is still
    // there dials it again, and the duplicate-inbound rule keeps one link.
    viewer
        .app
        .scoped_rooms()
        .close_voice_link_for_test(publisher.account_id(), publisher.device.device_id());
    assert_eq!(watch_end(&mut watch).await, WatchEnd::LinkLost);
    let back = || {
        matches!(
            link_to(publisher, viewer),
            Some(ScopedVoiceLinkState::Connected { .. })
        ) && matches!(
            link_to(viewer, publisher),
            Some(ScopedVoiceLinkState::Connected { .. })
        )
    };
    assert!(
        eventually(LIVE_BOUND, &call.sessions, back).await,
        "the link never came back: {:?} / {:?}",
        link_to(publisher, viewer),
        link_to(viewer, publisher)
    );
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            back(),
            "the link flapped: {:?} / {:?}",
            link_to(publisher, viewer),
            link_to(viewer, publisher)
        );
    }

    publisher
        .app
        .screen_share()
        .stop(TrackKind::CAMERA)
        .await
        .expect("the camera stops");
    call.stop().await;
}

/// A camera's publisher the call can never link to is refused
/// `SharerUnreachable` only when [`LINK_WAIT`] is over, never at once.
#[tokio::test(start_paused = true)]
async fn a_camera_whose_link_never_stands_is_unreachable_only_after_the_link_wait() {
    let _clock = TestClock::start();
    let call = Call::new_without_transport("vf-unreachable", 3, 2).await;
    let _handles = call.join([0, 1, 2]);
    settle().await;
    let publisher = &call.accounts[2];
    let viewer = &call.accounts[1];
    let _share = publisher
        .app
        .screen_share()
        .start(camera_settings())
        .await
        .expect("the unreachable camera goes live");

    // The viewer's link manager knows the channel, and has no link to the
    // publisher (it never listens).
    let knows_publisher = || {
        viewer
            .app
            .scoped_rooms()
            .voice_links()
            .iter()
            .any(|status| (status.account_id, status.device_id) == publisher.key())
    };
    assert!(
        eventually(LIVE_BOUND, &call.sessions, knows_publisher).await,
        "the viewer never learned of the unreachable publisher"
    );
    assert!(!connected(viewer).contains(&publisher.key()));

    let started = Instant::now();
    let result = viewer
        .app
        .screen_share()
        .watch(
            publisher.stream_peer(),
            TrackKind::CAMERA,
            VideoDecoders::H264_ANNEXB,
            WatchAsk::MAIN,
        )
        .await;
    assert_eq!(result.err(), Some(ScreenShareError::SharerUnreachable));
    assert!(
        started.elapsed() >= LINK_WAIT,
        "the watch was refused before the wait: {:?}",
        started.elapsed()
    );
    call.stop().await;
}

/// P-VOICE-FORWARDERS section 3.10: with relaying turned off everywhere a
/// call has no forwarder, so an eleventh joiner is refused before anything
/// is signed; one that brings capacity of its own is let in.
#[tokio::test(start_paused = true)]
async fn a_joiner_over_capacity_is_refused_with_the_full_reason() {
    let _clock = TestClock::start();
    let call = Call::new("vf-full", 11).await;
    let off = RelaySettings {
        help_relay: false,
        ..RelaySettings::default()
    };
    for account in &call.accounts {
        account.app.screen_share().set_relay_settings(off);
    }
    let joined: Vec<usize> = (0..10).collect();
    let _handles = call.join(joined.clone());
    let all_in = || {
        joined.iter().all(|index| {
            call.accounts[*index]
                .app
                .scoped_room_runtime
                .voice_presence()
                .call_members(call.room_id, call.voice)
                .len()
                == 10
        })
    };
    assert!(
        eventually(SETTLE_BOUND, &call.sessions, all_in).await,
        "the ten never saw each other"
    );
    let joiner = &call.accounts[10];
    let refused = joiner
        .app
        .scoped_rooms()
        .join_voice(&joiner.device, call.room_id, call.voice);
    assert!(
        matches!(
            refused,
            Err(ScopedRoomError::VoiceCallFull {
                reason: ScopedVoiceCallFull::Capacity,
                ..
            })
        ),
        "{refused:?}"
    );
    assert_eq!(joiner.app.scoped_rooms().local_voice_channel(), None);

    joiner
        .app
        .screen_share()
        .set_relay_settings(RelaySettings::default());
    joiner
        .app
        .scoped_rooms()
        .join_voice(&joiner.device, call.room_id, call.voice)
        .expect("a joiner with capacity of its own joins");
    call.stop().await;
}

/// The full-size run (see the module doc): 75 participants settle on
/// forwarders with every listener two hops from every speaker, and what a
/// listener and a forwarder say reaches all 74 others.
#[tokio::test(start_paused = true)]
#[ignore = "75 apps in one process: run alone, in release mode"]
async fn seventy_five_participants_hold_one_forwarded_call() {
    let _clock = TestClock::start();
    let started = std::time::Instant::now();
    let call = Call::new("vf-75", 75).await;
    let joined: Vec<usize> = (0..75).collect();
    let handles = call.join(joined.clone());
    assert!(
        eventually(SETTLE_BOUND * 3, &call.sessions, || call.settled(&joined)).await,
        "75 participants never settled on forwarders"
    );
    let forwarders = call.forwarders_seen_by(&call.accounts[0]);
    // At the default upload nine forwarders of eight slots each carry the
    // others, and the tenth is headroom; a step reported while fewer
    // forwarded may let eight do.
    assert!(
        (8..=10).contains(&forwarders.len()),
        "{} forwarders",
        forwarders.len()
    );
    for account in &call.accounts {
        let status = account.app.scoped_rooms().voice_call_status();
        assert!(status.relaying_for <= 12, "{}", status.relaying_for);
    }
    let listener = joined
        .iter()
        .copied()
        .find(|index| !forwarders.contains(&call.accounts[*index].key()))
        .expect("a listener");
    call.everyone_hears(&handles, listener).await;
    println!(
        "75 participants: {} forwarders, settled and heard in {:?} of wall time",
        forwarders.len(),
        started.elapsed()
    );
    call.stop().await;
}
