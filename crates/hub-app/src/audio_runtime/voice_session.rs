//! A voice session: one capture and encode fanned out to every link with
//! each link's own key, one receiver per link's remote sender and one mix
//! for playback, over links that join and leave while it runs.
//!
//! A session never ends on silence. A link ends on leave, deadline,
//! authority loss or link loss without disturbing the others; the session
//! ends when its media handle stops, or with its last link once nobody can
//! add links any more, which is how a two-party DIRECT call runs.
//!
//! A link is a DIRECT call's live-audio session ([`DirectLink`]) or a Space
//! voice link ([`SpaceLink`], plan slice V5b); the session drives both alike.
//!
//! In a large call (P-VOICE-FORWARDERS) the link manager hands the session a
//! [`ForwardingPlan`]: the session then signs each frame it encodes once and
//! sends it as a bundle to every forwarder, takes the bundles of its home
//! forwarder speaker by speaker, and, while it forwards itself, sends each of
//! its listeners the loudest speakers it hears (`voice_forwarding`). A link
//! the plan does not name stays a mesh link.
//!
//! The session also plays the call's soundboard (`soundboard`): a play its
//! media handle asks for goes to every mesh link and forwarder, one that
//! arrives is checked and played, and a forwarder relays each play it
//! admitted to its listeners, unchanged.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hub_audio::{
    EchoReport, MediaBinding, MediaDatagram, ReceiverReport, VoiceBitrate, VoiceLinkId,
    VoiceMediaError, VoiceProcessingConfig,
};
#[cfg(test)]
use hub_core::ids::AccountId;
use hub_core::{
    audio_media::{EncryptedMediaDatagram, SignedMediaKeyGrant},
    audio_session::AudioReceiverReport,
    ids::DeviceId,
    personal_sounds::PersonalSoundPlayRef,
    soundboard::{SoundPackRef, SoundRef, SoundboardPlay, SoundboardRunId, SoundboardScope},
    voice_bundle::VoiceBundleEntry,
    voice_state::VoiceJoinId,
};
use hub_net::live_audio::LiveAudioSession;
use tokio::{
    sync::broadcast,
    sync::{mpsc, oneshot},
    time::{Instant, MissedTickBehavior, interval_at, sleep_until},
};

use super::{
    AudioCaptureFrame, AudioPlayoutFrame, HubAudioAuthority, LiveAudioMediaIo, LiveAudioSessionEnd,
    LiveAudioSessionReport, LiveAudioTransportError,
    media_settings::VoiceMediaSettings,
    runtime_time_ms,
    screen_share::StreamAudioOutput,
    soundboard::{
        Admitted, SoundSender, Soundboard, SoundboardPlayError, SoundboardRequest, SoundboardSetup,
    },
    space_link::{SpaceIncoming, SpaceLink, SpaceLinkSetup},
    transport::{DirectLink, DirectRecheck, LinkEvent, LinkEventKind, duration_ms},
    voice_activity::VoiceActivity,
    voice_engine::{LinkReceiveMetrics, VoiceEngine, VoiceLinkKind, VoiceSpeaker},
    voice_forwarding::{
        forwarder::{ForwardingState, entry_datagram},
        plan::{ForwardingPlan, LinkRole},
    },
};
use crate::{HubApp, StateInvalidation, StateInvalidationScope};

/// A change that may move a call's authority (an account projection or route change, or a
/// lost one) rechecks it this long after the first such change: a burst costs one recheck
/// (code review P5 #7).
const AUTHORITY_RECHECK_COALESCE: Duration = Duration::from_secs(1);
/// While a session runs, its authority is also rechecked this often: the backstop for a store
/// write that moved it without publishing a change.
const AUTHORITY_BACKSTOP_INTERVAL: Duration = Duration::from_secs(60);
/// How often every link rotates its outgoing media key (`docs/mvp-plan.md`
/// section 3.7: "her 60 saniyede").
const KEY_ROTATION_INTERVAL: Duration = Duration::from_secs(60);
/// The echo canceller's figures go to the log every this many key rotations, five minutes, and
/// at the call's end.
const ECHO_REPORT_ROTATIONS: u64 = 5;
const LINK_EVENT_CAPACITY: usize = 256;
const LINK_COMMAND_CAPACITY: usize = 8;

type LinkOutcome = Result<LiveAudioSessionReport, LiveAudioTransportError>;

/// The local devices with an active voice session in one application
/// instance: a device holds at most one at a time.
#[derive(Default)]
pub(crate) struct VoiceDeviceClaims {
    active: Arc<Mutex<BTreeSet<DeviceId>>>,
}

impl VoiceDeviceClaims {
    fn claim(&self, device: DeviceId) -> Result<VoiceDeviceClaim, LiveAudioTransportError> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if !active.insert(device) {
            return Err(LiveAudioTransportError::VoiceSessionActive);
        }
        Ok(VoiceDeviceClaim {
            active: Arc::clone(&self.active),
            device,
        })
    }
}

struct VoiceDeviceClaim {
    active: Arc<Mutex<BTreeSet<DeviceId>>>,
    device: DeviceId,
}

impl Drop for VoiceDeviceClaim {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.device);
        }
    }
}

pub(super) enum LinkCommand {
    AddSpace {
        setup: Box<SpaceLinkSetup>,
        reply: oneshot::Sender<Result<VoiceLinkId, LiveAudioTransportError>>,
    },
    Remove {
        link: VoiceLinkId,
        reply: oneshot::Sender<Result<(), LiveAudioTransportError>>,
    },
    /// P-VOICE-FORWARDERS: the large call's plan from now on; `None` for a
    /// mesh.
    Forwarding { plan: Option<Box<ForwardingPlan>> },
    /// The soundboard's call from now on: the voice channel and join this
    /// device moved to, while its media stays attached.
    Soundboard {
        scope: SoundboardScope,
        run_id: SoundboardRunId,
    },
}

/// Joins and leaves links on a running [`VoiceSession`]. Once every clone
/// is dropped the session ends with its last link.
#[derive(Clone)]
pub struct VoiceSessionLinks {
    commands: mpsc::Sender<LinkCommand>,
}

impl VoiceSessionLinks {
    /// Joins an open Space voice link as a link (plan slice V5b). How it
    /// later leaves the session is reported on the setup's `ended` channel.
    pub(crate) async fn add_space_link(
        &self,
        setup: SpaceLinkSetup,
    ) -> Result<VoiceLinkId, LiveAudioTransportError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(LinkCommand::AddSpace {
                setup: Box::new(setup),
                reply,
            })
            .await
            .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)?;
        response
            .await
            .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)?
    }

    /// P-VOICE-FORWARDERS: what each link is for in a large call from now
    /// on; `None` makes every link a mesh link again.
    pub(crate) async fn set_forwarding(
        &self,
        plan: Option<ForwardingPlan>,
    ) -> Result<(), LiveAudioTransportError> {
        self.commands
            .send(LinkCommand::Forwarding {
                plan: plan.map(Box::new),
            })
            .await
            .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)
    }

    /// Moves the session's soundboard to the voice channel and join this
    /// device switched to without detaching its media.
    pub(crate) async fn set_soundboard_scope(
        &self,
        scope: SoundboardScope,
        run_id: SoundboardRunId,
    ) -> Result<(), LiveAudioTransportError> {
        self.commands
            .send(LinkCommand::Soundboard { scope, run_id })
            .await
            .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)
    }

    /// Removes a link as its peer leaves; the other links are undisturbed.
    pub async fn remove(&self, link: VoiceLinkId) -> Result<(), LiveAudioTransportError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(LinkCommand::Remove { link, reply })
            .await
            .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)?;
        response
            .await
            .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)?
    }
}

/// Runs `session` on its own thread with its own single-threaded runtime,
/// registered as a real-time audio thread (`hub_audio::AudioThreadPriority`,
/// MMCSS on Windows): the app's other work -- sync, the store, uploads -- can
/// never hold a playout tick up. Store reads it needs run back on the app's
/// runtime. The returned handle finishes with the session.
///
/// The crate's unit tests drive voice on tokio's paused clock, which a session on its own
/// thread and runtime cannot follow (its ticks run on the wall clock while the test's
/// waits jump ahead); there the session runs on the caller's runtime instead.
pub(crate) fn spawn_voice_session(
    session: VoiceSession,
) -> tokio::task::JoinHandle<Result<VoiceSessionReport, LiveAudioTransportError>> {
    #[cfg(test)]
    {
        tokio::spawn(session.run())
    }
    #[cfg(not(test))]
    {
        spawn_voice_session_thread(session)
    }
}

/// [`spawn_voice_session`]'s own thread with its own runtime.
pub(crate) fn spawn_voice_session_thread(
    session: VoiceSession,
) -> tokio::task::JoinHandle<Result<VoiceSessionReport, LiveAudioTransportError>> {
    let (reply, report) = oneshot::channel();
    let thread = std::thread::Builder::new()
        .name("hub-voice".to_owned())
        .spawn(move || {
            let _priority = hub_audio::AudioThreadPriority::enter();
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(session.run()),
                Err(_) => Err(LiveAudioTransportError::VoiceSessionEnded),
            };
            let _ = reply.send(result);
        });
    tokio::spawn(async move {
        thread.map_err(|_| LiveAudioTransportError::VoiceSessionEnded)?;
        report
            .await
            .unwrap_or(Err(LiveAudioTransportError::VoiceSessionEnded))
    })
}

/// Every link a voice session held, each with its own report or the error
/// that ended it.
#[derive(Debug)]
pub struct VoiceSessionReport {
    pub duration_ms: u64,
    pub links: Vec<(
        VoiceLinkId,
        Result<LiveAudioSessionReport, LiveAudioTransportError>,
    )>,
}

/// Starts a voice session for `local_device` on `media` at the default
/// 24 kbps profile, playing the soundboard as `soundboard` says, refused
/// while the device already has one. Links join and leave through the
/// returned [`VoiceSessionLinks`].
pub(crate) fn start_voice_session(
    app: &HubApp,
    local_device: DeviceId,
    media: LiveAudioMediaIo,
    soundboard: SoundboardSetup,
) -> Result<(VoiceSession, VoiceSessionLinks), LiveAudioTransportError> {
    let (commands, receiver) = mpsc::channel(LINK_COMMAND_CAPACITY);
    let device = local_device
        .as_bytes()
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    tracing::info!(call_kind = "voice", device, "media: call start");
    tracing::info!(
        capture = "microphone",
        track = "microphone",
        "media: local capture start"
    );
    let session = VoiceSession::new(
        app,
        local_device,
        media,
        VoiceBitrate::default(),
        soundboard,
        Some(receiver),
    )?;
    Ok((session, VoiceSessionLinks { commands }))
}

pub struct VoiceSession {
    core: SessionCore,
    media: LiveAudioMediaIo,
    /// How the capture chain is tuned, how loud each person plays and the
    /// capture level, beside the media handle.
    settings: VoiceMediaSettings,
    /// The sound of the screen share this device watches, mixed in at its
    /// own volume.
    stream_audio: Arc<StreamAudioOutput>,
    commands: Option<mpsc::Receiver<LinkCommand>>,
    /// The media handle's soundboard plays and previews; `None` once closed.
    soundboard: Option<mpsc::Receiver<SoundboardRequest>>,
    events: mpsc::Receiver<LinkEvent>,
    /// The app's state changes, which wake an authority recheck; `None` once closed.
    invalidations: Option<broadcast::Receiver<StateInvalidation>>,
    /// The authority recheck running on the app's runtime, off the audio thread.
    recheck: Option<oneshot::Receiver<RecheckResults>>,
    /// How many rechecks have started: the running one is the latest.
    rechecks_started: u64,
    _claim: VoiceDeviceClaim,
}

/// Each DIRECT link's recheck: `Some` end when the link ends, or the error that ended it.
type RecheckResults = Vec<(
    VoiceLinkId,
    Result<Option<LiveAudioSessionEnd>, LiveAudioTransportError>,
)>;

// Keep media inline on this one-turn dispatch path; no allocation per received packet.
#[allow(clippy::large_enum_variant)]
enum VoiceWork {
    Command(Option<LinkCommand>),
    Soundboard(Option<SoundboardRequest>),
    Capture(AudioCaptureFrame),
    Event(Option<LinkEvent>),
    Playout,
    Flush,
    Volumes,
    Report,
    Rotate,
}

struct SessionCore {
    engine: VoiceEngine,
    bitrate: VoiceBitrate,
    local_device: DeviceId,
    /// Who speaks: every voiced frame this device encodes and each link's
    /// remote sender delivers (plan slice V8).
    activity: Arc<VoiceActivity>,
    /// Every receiver report this session sends, summed for its media
    /// handle.
    receive: Arc<Mutex<super::VoiceReceiveTotals>>,
    /// The media settings: how loud each person plays here.
    settings: VoiceMediaSettings,
    links: BTreeMap<VoiceLinkId, SessionLink>,
    finished: Vec<(VoiceLinkId, LinkOutcome)>,
    event_sender: mpsc::Sender<LinkEvent>,
    next_link: u64,
    /// The large call's data plane while the call runs on forwarders.
    forwarding: Option<ForwardingState>,
    /// The origin of the milliseconds the data plane counts in.
    started: Instant,
    /// The call's soundboard: its player, buckets and sender runs.
    soundboard: Soundboard,
    /// The app's runtime: authority rechecks read the store there, and a Space
    /// link's network tasks run there, never on the session's audio thread.
    main: tokio::runtime::Handle,
}

/// One link of a voice session: a DIRECT call or a Space voice link.
// Links stay inline in the session map, with const access to their bindings.
#[allow(clippy::large_enum_variant)]
enum SessionLink {
    Direct(DirectLink),
    Space(SpaceLink),
}

impl SessionLink {
    const fn binding(&self) -> MediaBinding {
        match self {
            Self::Direct(direct) => direct.binding(),
            Self::Space(space) => space.binding(),
        }
    }

    /// The device whose voice this link carries.
    const fn peer(&self) -> VoiceSpeaker {
        match self {
            Self::Direct(direct) => VoiceSpeaker {
                account_id: direct.peer_account_id(),
                device_id: direct.peer_device_id(),
            },
            Self::Space(space) => VoiceSpeaker {
                account_id: space.peer_account_id(),
                device_id: space.peer_device_id(),
            },
        }
    }

    fn send_media(
        &mut self,
        frame: &MediaDatagram,
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        match self {
            Self::Direct(direct) => direct.send_media(frame, now_ms),
            Self::Space(space) => space.send_media(frame, now_ms),
        }
    }

    fn open_media(
        &mut self,
        envelope: &EncryptedMediaDatagram,
        now_ms: u64,
    ) -> Result<Option<SpaceIncoming>, LiveAudioTransportError> {
        match self {
            Self::Direct(direct) => Ok(direct
                .open_media(envelope, now_ms)?
                .map(SpaceIncoming::Frame)),
            Self::Space(space) => space.open_media(envelope, now_ms),
        }
    }

    /// The join a Space voice link's peer signs its own frames under;
    /// `None` on a DIRECT call, which carries no bundles.
    const fn peer_join_id(&self) -> Option<VoiceJoinId> {
        match self {
            Self::Direct(_) => None,
            Self::Space(space) => Some(space.peer_join_id()),
        }
    }

    /// Sends one bundle of signed frames on a Space voice link; nothing on a
    /// DIRECT call.
    fn send_bundle(
        &mut self,
        entries: &[VoiceBundleEntry],
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        match self {
            Self::Direct(_) => Ok(()),
            Self::Space(space) => space.send_bundle(entries, now_ms),
        }
    }

    /// The frames this link skipped as stale since its last report; a DIRECT
    /// call adds its own in `accept_peer_report`.
    fn take_send_pressure(&mut self) -> u16 {
        match self {
            Self::Direct(_) => 0,
            Self::Space(space) => space.take_send_pressure(),
        }
    }

    fn send_report(&mut self, report: ReceiverReport) -> Result<(), LiveAudioTransportError> {
        match self {
            Self::Direct(direct) => direct.send_report(report),
            Self::Space(space) => space.send_report(report),
        }
    }

    /// A DIRECT call peer's report as sender feedback; `None` on a Space
    /// voice link, whose reader hands feedback over itself.
    fn accept_peer_report(
        &mut self,
        report: AudioReceiverReport,
    ) -> Result<Option<ReceiverReport>, LiveAudioTransportError> {
        match self {
            Self::Direct(direct) => direct.accept_peer_report(report).map(Some),
            Self::Space(_) => Ok(None),
        }
    }

    fn accept_key_grant(
        &mut self,
        grant: &SignedMediaKeyGrant,
        now_ms: u64,
    ) -> Result<(), LiveAudioTransportError> {
        match self {
            Self::Direct(direct) => direct.accept_key_grant(grant, now_ms),
            Self::Space(space) => space.accept_key_grant(grant, now_ms),
        }
    }

    fn rotate_key(&mut self, now_ms: u64) -> Result<(), LiveAudioTransportError> {
        match self {
            Self::Direct(direct) => direct.rotate_key(now_ms),
            Self::Space(space) => space.rotate_key(now_ms),
        }
    }

    /// The Unix millisecond a DIRECT call ends at the latest; a Space voice link's is kept by
    /// whoever added it.
    const fn deadline_ms(&self) -> Option<u64> {
        match self {
            Self::Direct(direct) => Some(direct.absolute_deadline_ms()),
            Self::Space(_) => None,
        }
    }

    /// What a recheck of the link's authority and deadline needs, taken off
    /// the audio thread; `None` for a Space voice link, whose authority is
    /// kept by whoever added it, who removes it once it lapses.
    fn rechecker(&self) -> Option<DirectRecheck> {
        match self {
            Self::Direct(direct) => Some(direct.rechecker()),
            Self::Space(_) => None,
        }
    }

    fn finish(
        self,
        end: LiveAudioSessionEnd,
        receive: LinkReceiveMetrics,
    ) -> LiveAudioSessionReport {
        match self {
            Self::Direct(direct) => direct.finish(end, receive),
            Self::Space(space) => space.finish(end, receive),
        }
    }

    /// Closes a link that failed, or that the engine could not take or give
    /// back.
    fn close(self) {
        match self {
            Self::Direct(direct) => direct.close(),
            Self::Space(space) => space.close(),
        }
    }
}

impl VoiceSession {
    /// A session without `commands` accepts no links but those added before
    /// it runs and ends with the last of them.
    pub(super) fn new(
        app: &HubApp,
        local_device: DeviceId,
        mut media: LiveAudioMediaIo,
        bitrate: VoiceBitrate,
        soundboard: SoundboardSetup,
        commands: Option<mpsc::Receiver<LinkCommand>>,
    ) -> Result<Self, LiveAudioTransportError> {
        let claim = app.voice_devices.claim(local_device)?;
        let settings = media.settings();
        let tuning = settings.tuning();
        let mut engine = VoiceEngine::new(
            VoiceProcessingConfig {
                ai_noise_suppression: tuning.ai_noise_suppression,
                ..VoiceProcessingConfig::default()
            },
            bitrate,
        )?;
        engine.set_tuning(tuning)?;
        engine.set_sound_master_volume(settings.soundboard_master());
        let soundboard = Soundboard::new(
            soundboard,
            media.soundboard_counters(),
            media.soundboard_played(),
            runtime_time_ms()?,
        );
        let (event_sender, events) = mpsc::channel(LINK_EVENT_CAPACITY);
        Ok(Self {
            core: SessionCore {
                engine,
                bitrate,
                local_device,
                activity: media.activity(),
                receive: media.receive_totals(),
                settings: settings.clone(),
                links: BTreeMap::new(),
                finished: Vec::new(),
                event_sender,
                next_link: 1,
                forwarding: None,
                started: Instant::now(),
                soundboard,
                main: tokio::runtime::Handle::try_current()
                    .map_err(|_| LiveAudioTransportError::VoiceSessionEnded)?,
            },
            soundboard: media.take_soundboard_requests(),
            media,
            settings,
            stream_audio: app.screen_share_runtime.stream_audio(),
            commands,
            events,
            invalidations: Some(app.subscribe_state_invalidations()),
            recheck: None,
            rechecks_started: 0,
            _claim: claim,
        })
    }

    pub(super) fn add_direct_link(
        &mut self,
        session: LiveAudioSession<HubAudioAuthority>,
    ) -> Result<VoiceLinkId, LiveAudioTransportError> {
        self.core.add_direct_link(session)
    }

    /// Carries each frame again with the next (RFC 2198 RED); see
    /// `hub_audio::VoiceSender::set_redundancy`.
    pub(super) fn set_redundancy(&mut self, redundancy: bool) -> Result<(), VoiceMediaError> {
        self.core.engine.set_redundancy(redundancy)
    }

    /// Starts rechecking every DIRECT link's authority and deadline on the
    /// app's runtime, where reading the store blocks nothing that plays.
    /// Returns the recheck whose answer covers the state as of now: the one
    /// it starts or, with one running already, the one that follows it;
    /// `None` with nothing to recheck.
    fn start_recheck(&mut self, again: &mut bool) -> Option<u64> {
        if self.recheck.is_some() {
            *again = true;
            return Some(self.rechecks_started.saturating_add(1));
        }
        let checks: Vec<(VoiceLinkId, DirectRecheck)> = self
            .core
            .links
            .iter()
            .filter_map(|(link, entry)| Some((*link, entry.rechecker()?)))
            .collect();
        if checks.is_empty() {
            return None;
        }
        let (reply, results) = oneshot::channel();
        self.core.main.spawn_blocking(move || {
            let results = checks
                .into_iter()
                .map(|(link, check)| (link, check.recheck()))
                .collect();
            let _ = reply.send(results);
        });
        self.recheck = Some(results);
        self.rechecks_started = self.rechecks_started.saturating_add(1);
        Some(self.rechecks_started)
    }

    /// Runs the session until its media handle stops, or until its last link
    /// ends once nobody can add links. Every link still open is closed as a
    /// local stop.
    pub async fn run(mut self) -> Result<VoiceSessionReport, LiveAudioTransportError> {
        let started = Instant::now();
        let frame_interval = Duration::from_millis(hub_audio::FRAME_DURATION_MS.into());
        let report_interval = Duration::from_millis(hub_audio::RECEIVER_REPORT_INTERVAL_MS.into());
        let mut playout_tick = interval_at(started + frame_interval, frame_interval);
        let mut report_tick = interval_at(started + report_interval, report_interval);
        let mut backstop_tick = interval_at(
            started + AUTHORITY_BACKSTOP_INTERVAL,
            AUTHORITY_BACKSTOP_INTERVAL,
        );
        let mut recheck_due: Option<Instant> = None;
        let mut rotation_tick = interval_at(started + KEY_ROTATION_INTERVAL, KEY_ROTATION_INTERVAL);
        // A tick the thread missed is skipped, never played late in a burst:
        // replaying held-up ticks back to back plays old audio and garbles the
        // order. NetEq sees the gap on its own clock and adapts its delay; the
        // device pipeline's 60 ms queue covers the hole.
        for tick in [
            &mut playout_tick,
            &mut report_tick,
            &mut backstop_tick,
            &mut rotation_tick,
        ] {
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        }
        let mut commands = self.commands.take();
        let mut muted_since_validation = self.media.is_muted();
        // Speaking after a mute waits for a recheck started after it ended.
        let mut unmute = UnmuteGate::default();
        let mut recheck_again = false;
        // A capture frame was left out: the next one the engine gets does not follow the last.
        let mut capture_skipped = false;
        let mut rotations = 0_u64;
        let mut mix_sequence = 0_u64;

        let result = loop {
            if commands.is_none() && self.core.links.is_empty() {
                break Ok(());
            }
            // Read before the select, as every branch is: the work future below then holds no
            // borrow of the core (whose NetEqs are Send, not Sync), so the session's future is
            // Send.
            let flush_due = self.core.flush_due();
            tokio::select! {
                biased;
                () = self.media.stop_token().cancelled() => break Ok(()),
                // A link's deadline needs no store read: it ends here, on the audio thread, the
                // moment it passes, whatever a recheck is doing.
                () = until(self.core.next_deadline()) => {
                    if let Err(error) = self.core.end_expired_links() {
                        break Err(error);
                    }
                }
                // Authority is rechecked on a change that may move it and on the slow
                // backstop; never on a short tick. While one runs, the next waits for it.
                () = until(recheck_due.filter(|_| self.recheck.is_none())) => {
                    recheck_due = None;
                    self.start_recheck(&mut recheck_again);
                }
                _ = backstop_tick.tick() => {
                    self.start_recheck(&mut recheck_again);
                }
                results = next_recheck(&mut self.recheck) => {
                    self.recheck = None;
                    let answered = self.rechecks_started;
                    let Some(results) = results else {
                        break Err(LiveAudioTransportError::VoiceSessionEnded);
                    };
                    if let Err(error) = self.core.apply_recheck(results) {
                        break Err(error);
                    }
                    if std::mem::take(&mut recheck_again) {
                        self.start_recheck(&mut recheck_again);
                    }
                    unmute.answered(answered, self.recheck.is_some());
                }
                changed = next_invalidation(&mut self.invalidations) => {
                    if changed && recheck_due.is_none() {
                        recheck_due = Some(Instant::now() + AUTHORITY_RECHECK_COALESCE);
                    }
                }
                work = async {tokio::select! {
                    biased;
                    // Due bounded timer work cannot be hidden by a ready media or
                    // nonterminal command lane. Flush/report/rotation precede burst
                    // playout catch-up, so delayed playout cannot starve them either.
                    ()=until(flush_due)=>VoiceWork::Flush,
                    _=report_tick.tick()=>VoiceWork::Report,
                    _=rotation_tick.tick()=>VoiceWork::Rotate,
                    _=playout_tick.tick()=>VoiceWork::Playout,
                    input=async {tokio::select! {
                        command=next_command(&mut commands)=>VoiceWork::Command(command),
                        request=next_request(&mut self.soundboard)=>VoiceWork::Soundboard(request),
                        capture=self.media.next_capture()=>VoiceWork::Capture(capture),
                        event=self.events.recv()=>VoiceWork::Event(event),
                        ()=self.settings.volumes_changed()=>VoiceWork::Volumes,
                    }}=>input,
                }} => match work {
                VoiceWork::Command(command)=> {
                    let Some(command)=command else{commands=None;continue;};
                    if let Err(error)=self.core.handle_command(command){break Err(error);}
                }
                VoiceWork::Soundboard(request) => {
                    let Some(request) = request else {
                        self.soundboard = None;
                        continue;
                    };
                    self.core.handle_soundboard(request);
                }
                VoiceWork::Capture(mut capture) => {
                    if self.media.stop_token().is_cancelled() {
                        break Ok(());
                    }
                    let muted = self.media.is_muted();
                    self.core.engine.set_muted(muted);
                    if muted {
                        muted_since_validation = true;
                        capture_skipped = true;
                        self.media.clear_capture();
                        continue;
                    }
                    if muted_since_validation {
                        // Speaking resumes only under current authority: the
                        // frames until the recheck answers are not sent.
                        muted_since_validation = false;
                        unmute.await_recheck(self.start_recheck(&mut recheck_again));
                    }
                    if unmute.holds() {
                        // The frame that said so may be the one left out here.
                        capture_skipped = true;
                        continue;
                    }
                    // A change of the voice settings reaches the capture chain
                    // with the next frame.
                    if let Err(error) = self.core.engine.set_tuning(self.settings.tuning()) {
                        break Err(error.into());
                    }
                    let reference = capture.take_echo_reference();
                    let (pcm, capture_timestamp_us, discontinuous) = capture.into_parts();
                    let discontinuous = std::mem::take(&mut capture_skipped) || discontinuous;
                    let outgoing = match self.core.engine.encode_capture(
                        &pcm,
                        reference.as_ref(),
                        capture_timestamp_us,
                        discontinuous,
                    ) {
                        Ok(outgoing) => outgoing,
                        Err(error) => break Err(error.into()),
                    };
                    if let Some(reading) = self.core.engine.last_capture() {
                        self.settings.record_capture(reading);
                    }
                    if self.core.engine.last_capture_speech() {
                        self.settings.record_voice_activity();
                    }
                    if self.core.engine.last_frame_voiced() && self.core.engine.last_capture_speech() {
                        self.core.activity.voiced_local(Instant::now());
                    }
                    if outgoing.is_empty() && !self.core.sends_signed_frames() {
                        continue;
                    }
                    let Some(_transmit_permit) = self.media.transmit_permit() else {
                        muted_since_validation = self.media.is_muted();
                        continue;
                    };
                    if let Err(error) = self.core.send_media(outgoing) {
                        break Err(error);
                    }
                }
                VoiceWork::Event(event) => {
                    // The session holds a sender itself, so the channel never closes.
                    let Some(LinkEvent { link, kind }) = event else {
                        break Err(LiveAudioTransportError::ControlClosed);
                    };
                    if let Err(error) = self.core.handle_event(link, kind, elapsed_us(started)) {
                        break Err(error);
                    }
                }
                VoiceWork::Playout => {
                    self.core.engine.set_deafened(self.media.is_deafened());
                    self.core.engine.set_stream_volume(self.stream_audio.volume());
                    // Taken every tick, deafened or not, so the stream's
                    // sound keeps its place and never piles up.
                    let stream = self.stream_audio.next_frame();
                    match self.core.playout(stream.as_deref()) {
                        Ok(Some(pcm)) => {
                            mix_sequence = mix_sequence.saturating_add(1);
                            let _ = self
                                .media
                                .push_playout(AudioPlayoutFrame::new(mix_sequence, pcm));
                        }
                        Ok(None) => {}
                        Err(error) => break Err(error.into()),
                    }
                    if let Err(error) = self.core.forwarding_tick() {
                        break Err(error);
                    }
                }
                VoiceWork::Flush => {
                    if let Err(error) = self.core.flush_forwarding() {
                        break Err(error);
                    }
                }
                VoiceWork::Volumes => {
                    self.core.apply_volumes();
                }
                VoiceWork::Report => {
                    if let Err(error) = self.core.send_reports() {
                        break Err(error);
                    }
                }
                VoiceWork::Rotate => {
                    if let Err(error) = self.core.rotate_keys() {
                        break Err(error);
                    }
                    rotations += 1;
                    if rotations.is_multiple_of(ECHO_REPORT_ROTATIONS) {
                        log_echo_report(self.core.engine.take_echo_report());
                    }
                }
                },
            }
        };

        log_echo_report(self.core.engine.take_echo_report());
        let closed = self.core.finish_all(LiveAudioSessionEnd::LocalStop);
        self.media.clear_capture();
        self.media.stop_token().cancel();
        tracing::info!(
            duration_ms = duration_ms(started.elapsed()),
            reason = if result.is_ok() {
                "local-stop"
            } else {
                "failed"
            },
            "media: call end"
        );
        tracing::info!(
            capture = "microphone",
            track = "microphone",
            reason = "call-end",
            "media: local capture stop"
        );
        result?;
        closed?;
        Ok(VoiceSessionReport {
            duration_ms: duration_ms(started.elapsed()),
            links: self.core.finished,
        })
    }
}

/// Logs how the echo canceller did, in levels and counts alone: whether it had a reference, what
/// it found and what it left. A figure the call never gave is left out.
fn log_echo_report(report: Option<EchoReport>) {
    let Some(report) = report else {
        return;
    };
    let rounded = |value: Option<f32>| value.map(|value| f64::from((value * 10.0).round()) / 10.0);
    let canceller = report.canceller;
    tracing::info!(
        frames = report.frames,
        reference_percent = report.reference_percent,
        system_percent = report.system_percent,
        reference_missing = report.missing_blocks,
        reference_dropped = report.dropped_blocks,
        erl_db = rounded(canceller.map(|stats| stats.return_loss_db)),
        erle_db = rounded(canceller.map(|stats| stats.enhancement_db)),
        delay_ms = canceller.map(|stats| stats.delay_ms),
        echo_in_dbfs = rounded(report.echo_in_dbfs),
        echo_out_dbfs = rounded(report.echo_out_dbfs),
        voice_gain_db = rounded(report.voice_gain_db),
        "media: echo report"
    );
}

/// Holds speaking back after an unmute until a recheck that started after
/// the unmute answers, so frames resume only under current authority.
#[derive(Debug, Default)]
struct UnmuteGate {
    /// The recheck whose answer releases speaking.
    awaited: Option<u64>,
}

impl UnmuteGate {
    /// Speaking waits for recheck `recheck`; `None`, with nothing to
    /// recheck, waits for nothing.
    fn await_recheck(&mut self, recheck: Option<u64>) {
        self.awaited = recheck;
    }

    /// Recheck `answered` answered; `running` says whether another one runs
    /// now. An earlier recheck than the awaited one releases nothing, unless
    /// nothing is left to recheck.
    fn answered(&mut self, answered: u64, running: bool) {
        if self
            .awaited
            .is_some_and(|awaited| answered >= awaited || !running)
        {
            self.awaited = None;
        }
    }

    const fn holds(&self) -> bool {
        self.awaited.is_some()
    }
}

impl SessionCore {
    fn add_direct_link(
        &mut self,
        session: LiveAudioSession<HubAudioAuthority>,
    ) -> Result<VoiceLinkId, LiveAudioTransportError> {
        // Never reused, not even after a refused start: events of a link
        // that failed to start must not reach a later one.
        let link = VoiceLinkId::new(self.next_link);
        self.next_link = self.next_link.saturating_add(1);
        let direct = DirectLink::start(
            session,
            self.local_device,
            self.bitrate,
            link,
            self.event_sender.clone(),
        )?;
        self.insert_link(link, SessionLink::Direct(direct))
    }

    fn add_space_link(
        &mut self,
        setup: SpaceLinkSetup,
    ) -> Result<VoiceLinkId, LiveAudioTransportError> {
        // Never reused, as for a DIRECT link.
        let link = VoiceLinkId::new(self.next_link);
        self.next_link = self.next_link.saturating_add(1);
        // Its network tasks run on the app's runtime, not the session's audio thread.
        let _main = self.main.enter();
        let space = SpaceLink::start(setup, self.local_device, link, self.event_sender.clone())?;
        self.insert_link(link, SessionLink::Space(space))
    }

    /// Gives a started link its receiver and sending state in the engine.
    fn insert_link(
        &mut self,
        link: VoiceLinkId,
        entry: SessionLink,
    ) -> Result<VoiceLinkId, LiveAudioTransportError> {
        let peer = entry.peer();
        if let Err(error) = self
            .engine
            .add_link(link, VoiceLinkKind::Peer, entry.binding(), peer)
        {
            entry.close();
            return Err(error);
        }
        self.links.insert(link, entry);
        tracing::info!(
            call_kind = "voice",
            link = ?link,
            peer = %peer.device_id.as_bytes().iter().take(4).map(|byte| format!("{byte:02x}")).collect::<String>(),
            "media: link up"
        );
        self.engine
            .set_account_volume(peer.account_id, self.settings.peer_volume(peer.account_id));
        Ok(link)
    }

    /// Plays every speaker at the volume its person has now, as a volume
    /// changed.
    fn apply_volumes(&mut self) {
        // Every speaker, those heard only through a forwarder too.
        for account_id in self.engine.speaker_accounts() {
            self.engine
                .set_account_volume(account_id, self.settings.peer_volume(account_id));
        }
        self.engine
            .set_sound_master_volume(self.settings.soundboard_master());
        let playing: Vec<VoiceSpeaker> = self.soundboard.playing_speakers().collect();
        for speaker in playing {
            self.engine.set_sound_volume(
                SoundSender::Speaker(speaker),
                self.settings.soundboard_peer_volume(speaker.account_id),
            );
        }
    }

    /// Plays one 20 ms tick, this tick's soundboard frames with it; every
    /// clip advances, deafened or not.
    fn playout(&mut self, stream: Option<&[i16]>) -> Result<Option<Vec<i16>>, VoiceMediaError> {
        let sounds = self.soundboard.next_frames();
        let mixed = self.engine.playout(stream, &sounds)?;
        let now = Instant::now();
        for speaker in self.engine.audible_speakers() {
            self.activity.voiced(speaker, now);
        }
        Ok(mixed)
    }

    /// Answers one request of the media handle's.
    fn handle_soundboard(&mut self, request: SoundboardRequest) {
        match request {
            SoundboardRequest::Play {
                pack,
                sound,
                personal,
                reply,
            } => {
                let played = match runtime_time_ms() {
                    Ok(now_ms) => self.play_sound(pack, sound, personal, now_ms),
                    Err(_) => Err(SoundboardPlayError::Unavailable),
                };
                let _ = reply.send(played);
            }
            SoundboardRequest::Preview { clip } => self.soundboard.preview(clip),
            SoundboardRequest::StopPreview => self.soundboard.stop_preview(),
        }
    }

    /// Plays `sound` of `pack` here at once and writes it to every link
    /// that carries it (see [`Self::play_links`]); with none, it plays here
    /// only and answers [`SoundboardPlayError::Alone`].
    fn play_sound(
        &mut self,
        pack: SoundPackRef,
        sound: SoundRef,
        personal: Option<PersonalSoundPlayRef>,
        now_ms: u64,
    ) -> Result<(), SoundboardPlayError> {
        let play = self.start_play(pack, sound, personal, now_ms)?;
        let links = self.play_links();
        if links.is_empty() {
            return Err(SoundboardPlayError::Alone);
        }
        self.send_play(&links, &play);
        Ok(())
    }

    /// Signs this device's play (see `Soundboard::sign_own`) and starts it
    /// on its own player, at the master volume alone.
    fn start_play(
        &mut self,
        pack: SoundPackRef,
        sound: SoundRef,
        personal: Option<PersonalSoundPlayRef>,
        now_ms: u64,
    ) -> Result<SoundboardPlay, SoundboardPlayError> {
        let (play, clip) = self.soundboard.sign_own(pack, sound, personal, now_ms)?;
        let muted = self.settings.soundboard_master().factor() == 0.0;
        self.soundboard.start_own(&play, clip, muted);
        Ok(play)
    }

    /// The links this device's own play goes on: every mesh link, every
    /// forwarder, and the listeners it forwards to itself. A listener of
    /// another forwarder hears it from that forwarder.
    fn play_links(&self) -> Vec<VoiceLinkId> {
        self.links
            .keys()
            .copied()
            .filter(
                |link| match self.forwarding.as_ref().and_then(|state| state.role(*link)) {
                    None | Some(LinkRole::Forwarder { .. } | LinkRole::Listener { .. }) => true,
                    Some(LinkRole::Passive | LinkRole::ShareOnly) => false,
                },
            )
            .collect()
    }

    /// Writes `play` unchanged to each of `links`.
    fn send_play(&self, links: &[VoiceLinkId], play: &SoundboardPlay) {
        for link in links {
            match self.links.get(link) {
                Some(SessionLink::Direct(direct)) => direct.send_soundboard(play),
                Some(SessionLink::Space(space)) => space.send_soundboard(play),
                None => {}
            }
        }
    }

    /// Takes a play that arrived on `link`: once admitted, a forwarder
    /// relays it to every listener it feeds but `link`, and it plays here
    /// unless the local account blocked its sender -- relayed all the same,
    /// so the block shows to nobody. Returns the links it was relayed on.
    fn receive_play(
        &mut self,
        link: VoiceLinkId,
        play: &SoundboardPlay,
        now_ms: u64,
    ) -> Vec<VoiceLinkId> {
        let direct = match self.links.get(&link) {
            Some(SessionLink::Direct(direct)) => Some(direct.soundboard_origin()),
            Some(SessionLink::Space(_)) | None => None,
        };
        let Some(admitted) = self.soundboard.admit(play, direct, now_ms) else {
            return Vec::new();
        };
        let relayed: Vec<VoiceLinkId> = self
            .forwarding
            .as_ref()
            .map(ForwardingState::listener_links)
            .unwrap_or_default()
            .into_iter()
            .filter(|listener| *listener != link)
            .collect();
        self.send_play(&relayed, play);
        if !self.soundboard.blocks_sender(admitted.sender.account_id) {
            self.play_admitted(admitted);
        }
        relayed
    }

    /// Plays an admitted play at its sender's soundboard volume, which the
    /// sender's voice volume never touches.
    fn play_admitted(&mut self, admitted: Admitted) {
        let volume = self
            .settings
            .soundboard_peer_volume(admitted.sender.account_id);
        let muted = volume.factor() == 0.0 || self.settings.soundboard_master().factor() == 0.0;
        let sender = admitted.sender;
        if self.soundboard.play_admitted(admitted, muted) {
            self.engine
                .set_sound_volume(SoundSender::Speaker(sender), volume);
        }
    }

    fn handle_command(&mut self, command: LinkCommand) -> Result<(), LiveAudioTransportError> {
        match command {
            LinkCommand::AddSpace { setup, reply } => {
                let _ = reply.send(self.add_space_link(*setup));
            }
            LinkCommand::Remove { link, reply } => {
                let outcome = if self.links.contains_key(&link) {
                    self.finish_link(link, Ok(LiveAudioSessionEnd::Left))?;
                    Ok(())
                } else {
                    Err(LiveAudioTransportError::UnknownVoiceLink)
                };
                let _ = reply.send(outcome);
            }
            LinkCommand::Forwarding { plan } => self.set_forwarding(plan.map(|plan| *plan)),
            LinkCommand::Soundboard { scope, run_id } => self.soundboard.rescope(scope, run_id),
        }
        Ok(())
    }

    /// Milliseconds since the session started, the large call's clock.
    fn clock_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Takes the large call's plan; the speakers it no longer names leave.
    fn set_forwarding(&mut self, plan: Option<ForwardingPlan>) {
        let now_ms = self.clock_ms();
        let Some(plan) = plan else {
            self.forwarding = None;
            return;
        };
        let gone = if let Some(state) = self.forwarding.as_mut() {
            state.replace_plan(plan, now_ms)
        } else {
            self.forwarding = Some(ForwardingState::new(plan, now_ms));
            Vec::new()
        };
        for speaker in gone {
            self.engine.forget_forwarded(speaker);
            if !self.engine.has_speaker(speaker) {
                self.activity.forget(speaker);
            }
        }
    }

    /// Whether this device's last encoded frame goes out signed: the call
    /// runs on forwarders.
    fn sends_signed_frames(&self) -> bool {
        self.forwarding.is_some() && self.engine.last_encoded().is_some()
    }

    /// When the forwarded tick flushes, if anything waits.
    fn flush_due(&self) -> Option<Instant> {
        let at_ms = self.forwarding.as_ref()?.flush_at_ms()?;
        Some(self.started + Duration::from_millis(at_ms))
    }

    /// Sends every listener its bundle of the gathered tick.
    fn flush_forwarding(&mut self) -> Result<(), LiveAudioTransportError> {
        let now_ms = self.clock_ms();
        let Some(state) = self.forwarding.as_mut() else {
            return Ok(());
        };
        let bundles = state.flush(now_ms);
        self.send_bundles(bundles)
    }

    /// Each playout tick: a silent home is told, and every listener sent
    /// nothing for a while gets an empty bundle.
    fn forwarding_tick(&mut self) -> Result<(), LiveAudioTransportError> {
        let now_ms = self.clock_ms();
        let Some(state) = self.forwarding.as_mut() else {
            return Ok(());
        };
        state.check_home(now_ms);
        let keepalives = state
            .keepalives(now_ms)
            .into_iter()
            .map(|link| (link, Vec::new()))
            .collect();
        self.send_bundles(keepalives)
    }

    /// Sends each bundle on its link; a link that fails to send ends.
    fn send_bundles(
        &mut self,
        bundles: Vec<(VoiceLinkId, Vec<VoiceBundleEntry>)>,
    ) -> Result<(), LiveAudioTransportError> {
        if bundles.is_empty() {
            return Ok(());
        }
        let now_ms = runtime_time_ms()?;
        let mut failed = Vec::new();
        for (link, entries) in bundles {
            if let Some(entry) = self.links.get_mut(&link)
                && let Err(error) = entry.send_bundle(&entries, now_ms)
            {
                failed.push((link, error));
            }
        }
        self.finish_failed(failed)
    }

    /// Seals and sends one frame per mesh link. In a large call the frame
    /// is also signed once and goes as a bundle to every forwarder, and a
    /// forwarder adds it to the tick it forwards. A link that fails to send
    /// ends; the others are undisturbed.
    fn send_media(
        &mut self,
        outgoing: Vec<(VoiceLinkId, hub_audio::MediaDatagram)>,
    ) -> Result<(), LiveAudioTransportError> {
        let now_ms = runtime_time_ms()?;
        let mut failed = Vec::new();
        for (link, frame) in outgoing {
            let mesh = self
                .forwarding
                .as_ref()
                .is_none_or(|state| state.role(link).is_none());
            if mesh
                && let Some(entry) = self.links.get_mut(&link)
                && let Err(error) = entry.send_media(&frame, now_ms)
            {
                failed.push((link, error));
            }
        }
        let signed = match (&self.forwarding, self.engine.last_encoded()) {
            (Some(state), Some(own)) => Some((
                state.sign_own(own)?,
                state.forwarder_links(),
                state.local_speaker(),
            )),
            _ => None,
        };
        if let Some((entry, forwarders, speaker)) = signed {
            for link in forwarders {
                if let Some(link_entry) = self.links.get_mut(&link)
                    && let Err(error) = link_entry.send_bundle(std::slice::from_ref(&entry), now_ms)
                {
                    failed.push((link, error));
                }
            }
            let clock_ms = self.clock_ms();
            if let Some(state) = self.forwarding.as_mut() {
                state.observe(speaker, entry, clock_ms);
            }
        }
        self.finish_failed(failed)
    }

    fn handle_event(
        &mut self,
        link: VoiceLinkId,
        kind: LinkEventKind,
        arrival_us: u64,
    ) -> Result<(), LiveAudioTransportError> {
        let Some(entry) = self.links.get_mut(&link) else {
            return Ok(());
        };
        let now_ms = runtime_time_ms()?;
        let clock_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = match kind {
            LinkEventKind::Media(envelope) => match entry.open_media(&envelope, now_ms) {
                Ok(Some(SpaceIncoming::Frame(frame))) => self
                    .engine
                    .ingest(link, frame, arrival_us)
                    .map_err(Into::into),
                Ok(Some(SpaceIncoming::Bundle(bundle))) => match entry.peer_join_id() {
                    Some(peer_join) => ingest_bundle(
                        &mut self.forwarding,
                        &mut self.engine,
                        &self.settings,
                        Arrival {
                            link,
                            peer_join,
                            binding: entry.binding(),
                            arrival_us,
                            clock_ms,
                        },
                        bundle,
                    )
                    .map_err(Into::into),
                    None => Ok(()),
                },
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            },
            LinkEventKind::Report(report) => match entry.accept_peer_report(report) {
                Ok(Some(feedback)) => self
                    .engine
                    .apply_receiver_report(link, feedback)
                    .map_err(Into::into),
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            },
            // A listener's reports are about the speakers this device
            // forwards it, for its ladder, never about this device's encoder.
            LinkEventKind::Feedback(mut feedback) => {
                feedback.send_pressure_drops = entry.take_send_pressure();
                match self.forwarding.as_mut() {
                    Some(state) if state.is_listener(link) => {
                        state.listener_report(link, &feedback, clock_ms);
                        Ok(())
                    }
                    _ => self
                        .engine
                        .apply_receiver_report(link, feedback)
                        .map_err(Into::into),
                }
            }
            LinkEventKind::MediaKeyGrant(grant) => entry.accept_key_grant(&grant, now_ms),
            LinkEventKind::Soundboard(play) => {
                self.receive_play(link, &play, now_ms);
                Ok(())
            }
            LinkEventKind::Failed(error) => Err(error),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(error) => self.finish_link(link, Err(error)),
        }
    }

    fn send_reports(&mut self) -> Result<(), LiveAudioTransportError> {
        let mut failed = Vec::new();
        let reports = self.engine.take_receiver_reports();
        {
            let mut totals = self.receive.lock().unwrap_or_else(PoisonError::into_inner);
            for (_, report) in &reports {
                totals.observe(*report);
            }
        }
        for (link, report) in reports {
            if let Some(entry) = self.links.get_mut(&link)
                && let Err(error) = entry.send_report(report)
            {
                failed.push((link, error));
            }
        }
        self.finish_failed(failed)
    }

    fn rotate_keys(&mut self) -> Result<(), LiveAudioTransportError> {
        let now_ms = runtime_time_ms()?;
        let mut failed = Vec::new();
        for (link, entry) in &mut self.links {
            if let Err(error) = entry.rotate_key(now_ms) {
                failed.push((*link, error));
            }
        }
        self.finish_failed(failed)
    }

    /// When the earliest link reaches its call's deadline; `None` without a deadline.
    fn next_deadline(&self) -> Option<Instant> {
        let deadline_ms = self
            .links
            .values()
            .filter_map(SessionLink::deadline_ms)
            .min()?;
        let now_ms = runtime_time_ms().ok()?;
        Some(Instant::now() + Duration::from_millis(deadline_ms.saturating_sub(now_ms)))
    }

    /// Ends every link whose call deadline has passed on the wall clock.
    fn end_expired_links(&mut self) -> Result<(), LiveAudioTransportError> {
        let now_ms = runtime_time_ms()?;
        let expired = self
            .links
            .iter()
            .filter(|(_, entry)| {
                entry
                    .deadline_ms()
                    .is_some_and(|deadline| deadline <= now_ms)
            })
            .map(|(link, _)| *link)
            .collect::<Vec<_>>();
        for link in expired {
            self.finish_link(link, Ok(LiveAudioSessionEnd::Deadline))?;
        }
        Ok(())
    }

    /// Ends the links a recheck found without authority or past their
    /// deadline. A link that left while the recheck ran is gone already.
    fn apply_recheck(&mut self, results: RecheckResults) -> Result<(), LiveAudioTransportError> {
        for (link, end) in results {
            match end {
                Ok(None) => {}
                Ok(Some(end)) => self.finish_link(link, Ok(end))?,
                Err(error) => self.finish_link(link, Err(error))?,
            }
        }
        Ok(())
    }

    fn finish_failed(
        &mut self,
        failed: Vec<(VoiceLinkId, LiveAudioTransportError)>,
    ) -> Result<(), LiveAudioTransportError> {
        for (link, error) in failed {
            self.finish_link(link, Err(error))?;
        }
        Ok(())
    }

    /// Ends one link: its receiver and sending stop, its connection closes
    /// and its report joins the session's. Only a media core failure is a
    /// session error.
    fn finish_link(
        &mut self,
        link: VoiceLinkId,
        end: Result<LiveAudioSessionEnd, LiveAudioTransportError>,
    ) -> Result<(), LiveAudioTransportError> {
        let Some(entry) = self.links.remove(&link) else {
            return Ok(());
        };
        tracing::debug!(?link, ?end, "voice session: a link ended");
        tracing::info!(call_kind = "voice", link = ?link, "media: link down");
        let min_bitrate_bps = self.engine.link_min_bitrate_bps(link).unwrap_or_default();
        let receive = match self.engine.remove_link(link) {
            Ok(receive) => receive.unwrap_or_default(),
            Err(error) => {
                entry.close();
                return Err(error.into());
            }
        };
        let peer = entry.peer();
        if !self.engine.has_speaker(peer) {
            self.activity.forget(peer);
        }
        let outcome = match end {
            Ok(end) => {
                let encoder = self.engine.encoder_settings();
                let report = LiveAudioSessionReport {
                    final_bitrate_bps: encoder.bitrate_bps,
                    min_bitrate_bps,
                    final_fec: encoder.fec,
                    ..entry.finish(end, receive)
                };
                log_link_report(link, &report, encoder, self.engine.redundancy_on());
                Ok(report)
            }
            Err(error) => {
                // A failed link (the peer hung up first, the transport broke) still logs its
                // totals: those are the calls a report must explain.
                let encoder = self.engine.encoder_settings();
                let report = LiveAudioSessionReport {
                    final_bitrate_bps: encoder.bitrate_bps,
                    min_bitrate_bps,
                    final_fec: encoder.fec,
                    ..entry.finish(LiveAudioSessionEnd::Failed, receive)
                };
                tracing::info!(link = ?link, %error, "media: link failed");
                log_link_report(link, &report, encoder, self.engine.redundancy_on());
                Err(error)
            }
        };
        self.finished.push((link, outcome));
        Ok(())
    }

    /// Ends every link still open, closing all of them even if one fails.
    fn finish_all(&mut self, end: LiveAudioSessionEnd) -> Result<(), LiveAudioTransportError> {
        let links = self.links.keys().copied().collect::<Vec<_>>();
        let mut first_error = None;
        for link in links {
            if let Err(error) = self.finish_link(link, Ok(end))
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

/// Logs one link's end-of-call totals: the path and round trip it ran on, what its remote
/// sender's frames did here (played, stretched, concealed, lost, late, jitter, NetEq's delay
/// target) and the shared encoder's
/// settings as the link ended. Without them a broken call cannot be told network from code.
fn log_link_report(
    link: VoiceLinkId,
    report: &LiveAudioSessionReport,
    encoder: hub_audio::EncoderSettings,
    red: bool,
) {
    tracing::info!(
        link = ?link,
        end = ?report.end,
        path = ?report.path,
        duration_ms = report.duration_ms,
        final_rtt_ms = report.final_rtt_ms,
        link_failure = ?report.link_failure,
        sent_frames = report.sent_frames,
        send_pressure_drops = report.send_pressure_drops,
        playout_frames = report.playout_frames,
        packet_frames = report.packet_frames,
        fec_frames = report.fec_frames,
        plc_frames = report.plc_frames,
        stretched_frames = report.stretched_frames,
        accelerated_frames = report.accelerated_frames,
        concealed_ms = report.concealed_ms,
        mean_delay_ms = report.mean_delay_ms,
        max_delay_ms = report.max_delay_ms,
        min_bitrate_bps = report.min_bitrate_bps,
        received_frames = report.received_frames,
        lost_frames = report.lost_frames,
        late_frames = report.late_frames,
        max_jitter_ms = report.max_jitter_ms,
        max_queue_frames = report.max_queue_frames,
        max_target_ms = report.max_target_ms,
        bitrate_bps = encoder.bitrate_bps,
        fec = encoder.fec,
        red,
        loss_hint_percent = encoder.packet_loss_percent,
        "media: link report"
    );
}

/// The media handle's next soundboard request; pending forever once closed.
async fn next_request(
    requests: &mut Option<mpsc::Receiver<SoundboardRequest>>,
) -> Option<SoundboardRequest> {
    match requests {
        Some(requests) => requests.recv().await,
        None => std::future::pending().await,
    }
}

/// The running recheck's results; pending forever while none runs, `None`
/// when its task was lost.
async fn next_recheck(
    recheck: &mut Option<oneshot::Receiver<RecheckResults>>,
) -> Option<RecheckResults> {
    match recheck {
        Some(results) => results.await.ok(),
        None => std::future::pending().await,
    }
}

async fn next_command(commands: &mut Option<mpsc::Receiver<LinkCommand>>) -> Option<LinkCommand> {
    match commands {
        Some(commands) => commands.recv().await,
        None => std::future::pending().await,
    }
}

/// Where and when one bundle arrived.
struct Arrival {
    link: VoiceLinkId,
    /// The join the link's peer signs its own frames under.
    peer_join: VoiceJoinId,
    binding: MediaBinding,
    arrival_us: u64,
    /// The large call's clock.
    clock_ms: u64,
}

/// Takes one bundle (P-VOICE-FORWARDERS): every entry the data plane accepts
/// plays when its speaker is heard here, and a speaker heard directly joins
/// the tick this device forwards. Outside a large call a bundle is dropped.
fn ingest_bundle(
    forwarding: &mut Option<ForwardingState>,
    engine: &mut VoiceEngine,
    settings: &VoiceMediaSettings,
    arrival: Arrival,
    bundle: Vec<VoiceBundleEntry>,
) -> Result<(), VoiceMediaError> {
    let Some(state) = forwarding.as_mut() else {
        return Ok(());
    };
    state.heard_on(arrival.link, arrival.clock_ms);
    for entry in bundle {
        let Some(directed) = state.accept(arrival.link, arrival.peer_join, &entry) else {
            continue;
        };
        if directed.heard {
            let frame = entry_datagram(&entry, arrival.binding);
            let created = engine.ingest_forwarded(
                arrival.link,
                directed.speaker,
                frame,
                arrival.arrival_us,
            )?;
            if created {
                // A speaker heard through a forwarder plays at the volume its person has here.
                let account_id = directed.speaker.account_id;
                engine.set_account_volume(account_id, settings.peer_volume(account_id));
            }
        }
        if entry.join_id == arrival.peer_join && directed.speaks {
            state.observe(directed.speaker, entry, arrival.clock_ms);
        }
    }
    Ok(())
}

/// The next state change; `true` when it may move a call's authority (or changes were lost).
/// Pending forever once the channel closed, which is then dropped so the arm never spins.
async fn next_invalidation(
    invalidations: &mut Option<broadcast::Receiver<StateInvalidation>>,
) -> bool {
    let Some(receiver) = invalidations.as_mut() else {
        return std::future::pending().await;
    };
    match receiver.recv().await {
        Ok(invalidation) => moves_authority(&invalidation),
        Err(broadcast::error::RecvError::Lagged(_)) => true,
        Err(broadcast::error::RecvError::Closed) => {
            *invalidations = None;
            false
        }
    }
}

/// Whether `invalidation` may move a DM call's authority: the account projection (contacts,
/// blocks, manifests) or its routes.
fn moves_authority(invalidation: &StateInvalidation) -> bool {
    invalidation.scopes.as_slice().iter().any(|scope| {
        matches!(
            scope,
            StateInvalidationScope::AccountProjection | StateInvalidationScope::NetworkRoutes
        )
    })
}

/// Resolves at `deadline`, or never without one.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn elapsed_us(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros())
        .unwrap_or(u64::MAX)
        .saturating_add(1)
}

#[cfg(test)]
mod soundboard_tests;
#[cfg(test)]
mod tests;
