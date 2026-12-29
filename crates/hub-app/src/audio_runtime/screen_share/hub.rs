//! One call's share hub: a task that owns every link of the call this device
//! is in, the publications it sends, the subscriptions it watches, and
//! handles them one step at a time -- a command, a link joining or leaving, a
//! stream control or frame from a peer, a frame from an encoder or the sound
//! capture, and the timers: the keyframes, the reorder gaps, and while it
//! publishes or watches, the one-second check. After each step the sound of
//! the screen it watches follows ([`StreamAudioOutput`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    audio_media::SignedMediaKeyGrant,
    ids::AccountId,
    video_media::{StreamControl, StreamInfo, StreamPeer, StreamReport, TrackKind, VideoDecoders},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, MissedTickBehavior, interval_at, sleep_until},
};

use super::{
    EncodedVideoFrame, LinkWants, LiveShare, LiveViewer, PushOutcome, RelaySettings,
    ScreenShareError, ScreenShareState, ShareEnd, ShareScope, ShareScopeKey, ShareSettings,
    SharerEvent, ViewerEvent, WatchAsk, WatchEnd, WatchStatus,
    audio::{StreamAudioFrame, StreamAudioOutput},
    carrier::{CarrierPeer, LinkControl, StreamCarrier, StreamInbox},
    draw::StrokeInput,
    keys::{LinkKeys, VideoOpeners, VideoSealer},
    receiver::{InboundFrame, LinkInbound, spawn_reader},
    sender::{LaneKey, LinkMux, UploadSnapshot},
    sharer::Sharer,
    upload_estimate::{RelayMemory, UploadBinding, UploadEstimate, UploadSampler, VoiceReserve},
    viewer::{Viewer, WatchRequest},
};
use crate::audio_runtime::runtime_time_ms;

/// Stream controls from every link waiting for the hub, at most.
const CONTROL_QUEUE: usize = 256;
/// Encoded frames waiting for the hub, at most: a push beyond it is dropped.
const PUSH_QUEUE: usize = 8;
/// Captured sound frames waiting for the hub, at most, 160 ms: a push
/// beyond it is dropped.
const AUDIO_PUSH_QUEUE: usize = 8;
/// Stream controls waiting for one link's control writer, at most.
const LINK_CONTROL_QUEUE: usize = 64;
/// The one-second check.
const TICK: Duration = Duration::from_secs(1);

/// Numbers every hub, so only the newest publishes the runtime's state.
static NEXT_HUB: AtomicU64 = AtomicU64::new(1);

/// One permission control, its track beside it.
pub(super) fn control_permission(
    track: TrackKind,
    permission: hub_core::video_media::ControlPermission,
) -> StreamControl {
    StreamControl::ControlPermission { track, permission }
}

pub(super) enum HubCommand {
    Start {
        settings: ShareSettings,
        events: mpsc::Sender<SharerEvent>,
        reply: oneshot::Sender<Result<u64, ScreenShareError>>,
    },
    UpdateStream {
        track: TrackKind,
        generation: u64,
        settings: ShareSettings,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    Stop {
        track: TrackKind,
        end: ShareEnd,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    /// Ends every publication: the app lock and the call's end.
    StopAll {
        end: ShareEnd,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    Watch {
        id: u64,
        sharer: StreamPeer,
        track: TrackKind,
        decoders: VideoDecoders,
        ask: WatchAsk,
        events: mpsc::Sender<ViewerEvent>,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    WatchAsk {
        id: u64,
        ask: WatchAsk,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    RequestKeyframe {
        id: u64,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    Unwatch {
        id: u64,
        end: WatchEnd,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    StopWatches {
        end: WatchEnd,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    WatchStatus {
        id: u64,
        reply: oneshot::Sender<Result<WatchStatus, ScreenShareError>>,
    },
    AnswerDraw {
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    RevokeDraw {
        track: TrackKind,
        viewer: StreamPeer,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    RequestDraw {
        id: u64,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    AnswerControl {
        track: TrackKind,
        viewer: StreamPeer,
        allow: bool,
        allow_shortcuts: bool,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    RevokeControl {
        track: TrackKind,
        viewer: StreamPeer,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    RequestControl {
        id: u64,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    ReleaseControl {
        id: u64,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    /// Ends control on every screen publication.
    StopControlAll {
        reason: super::ControlEnd,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
}

pub(super) enum HubInput {
    Command(HubCommand),
    LinkUp {
        serial: u64,
        carrier: Arc<dyn StreamCarrier>,
        blocked: bool,
    },
    LinkDown {
        serial: u64,
        interrupted: bool,
    },
    Blocked(BTreeSet<AccountId>),
    MayShare(bool),
    StreamPermissions(BTreeSet<StreamPeer>),
    Relay(RelaySettings, Arc<()>),
    DecoderQueue {
        id: u64,
        queued: u16,
        decoded: u16,
    },
    /// A batch of a stroke this device draws on the publication watch `id`
    /// follows.
    Stroke {
        id: u64,
        stroke: StrokeInput,
    },
    /// A batch of this device's input on the screen watch `id` follows.
    ControlInput {
        id: u64,
        events: Vec<hub_core::video_media::ControlEvent>,
    },
    /// The captured monitor's bounds changed: every viewer hears whether control is available.
    AnnounceControl,
    /// Control ends for a local reason (a new source, a lock).
    StopControlAll(super::ControlEnd),
    /// The call is over for this device.
    End {
        share: ShareEnd,
        watch: WatchEnd,
    },
}

/// The runtime's handle on one call's hub.
pub(super) struct HubHandle {
    pub(super) key: ShareScopeKey,
    inputs: mpsc::UnboundedSender<HubInput>,
    controls: mpsc::Sender<(u64, LinkControl)>,
    pushes: mpsc::Sender<EncodedVideoFrame>,
    audio_pushes: mpsc::Sender<StreamAudioFrame>,
    _task: JoinHandle<()>,
}

impl HubHandle {
    /// Starts `scope`'s hub, publishing to `state` and `link_wants`, and
    /// playing the sound of the screen it watches on `stream_audio`, while
    /// `current` names it.
    pub(super) fn spawn(
        scope: ShareScope,
        upload_memory: Arc<Mutex<RelayMemory>>,
        state: watch::Sender<ScreenShareState>,
        link_wants: watch::Sender<LinkWants>,
        voice: Arc<VoiceReserve>,
        current: Arc<AtomicU64>,
        stream_audio: Arc<StreamAudioOutput>,
    ) -> Self {
        let id = NEXT_HUB.fetch_add(1, Ordering::Relaxed);
        let (relay, token) = {
            let memory = upload_memory.lock().unwrap_or_else(PoisonError::into_inner);
            // Publisher writes and generation installation share this lock.
            current.store(id, Ordering::Release);
            // Every call starts from the settings' seed (decision 2026-11-23): a previous call's
            // measurement is shown in stats but never lowers a new call's start.
            (memory.settings, Arc::clone(&memory.token))
        };
        state.send_replace(ScreenShareState::default());
        link_wants.send_replace(LinkWants::default());
        let (inputs, inputs_rx) = mpsc::unbounded_channel();
        let (controls, controls_rx) = mpsc::channel(CONTROL_QUEUE);
        // Bounded per link by each link's share (see `receiver`).
        let (inbound, inbound_rx) = mpsc::unbounded_channel();
        let (pushes, pushes_rx) = mpsc::channel(PUSH_QUEUE);
        let (audio_pushes, audio_pushes_rx) = mpsc::channel(AUDIO_PUSH_QUEUE);
        let key = scope.key;
        let publisher = Publisher {
            state,
            link_wants,
            voice,
            id,
            current,
            upload_memory,
            token,
        };
        super::log::call_start("media", &key.log_id());
        let hub = ShareHub::new(scope, relay, inbound, publisher, stream_audio);
        let task = tokio::spawn(hub.run(
            inputs_rx,
            controls_rx,
            inbound_rx,
            pushes_rx,
            audio_pushes_rx,
        ));
        Self {
            key,
            inputs,
            controls,
            pushes,
            audio_pushes,
            _task: task,
        }
    }

    pub(super) fn input(&self, input: HubInput) {
        let _ = self.inputs.send(input);
    }

    /// Where the link numbered `serial` delivers its peer's controls.
    pub(super) fn inbox(&self, serial: u64) -> StreamInbox {
        StreamInbox::new(serial, self.controls.clone())
    }

    /// Hands an encoded frame to the hub at once, or drops it.
    pub(super) fn push(&self, frame: EncodedVideoFrame) -> PushOutcome {
        match self.pushes.try_send(frame) {
            Ok(()) => PushOutcome::Accepted,
            Err(_) => PushOutcome::Dropped,
        }
    }

    /// How many more encoded frames the hub's queue takes now.
    pub(super) fn push_room(&self) -> usize {
        self.pushes.capacity()
    }

    /// Hands a captured sound frame to the hub at once, or drops it.
    pub(super) fn push_audio(&self, frame: StreamAudioFrame) -> PushOutcome {
        match self.audio_pushes.try_send(frame) {
            Ok(()) => PushOutcome::Accepted,
            Err(_) => PushOutcome::Dropped,
        }
    }

    /// Ends the call's publications with `share` and its watches with
    /// `watch`; the hub stops.
    pub(super) fn end(self, share: ShareEnd, watch: WatchEnd) {
        self.input(HubInput::End { share, watch });
    }
}

/// Publishes the runtime's state, while its hub is the newest, and reads
/// what voice takes of the upload.
pub(super) struct Publisher {
    state: watch::Sender<ScreenShareState>,
    /// The peers a share or watch of this hub needs a link to, and which
    /// side dials each (P-VOICE-FORWARDERS section 3.12).
    link_wants: watch::Sender<LinkWants>,
    pub(super) voice: Arc<VoiceReserve>,
    id: u64,
    current: Arc<AtomicU64>,
    upload_memory: Arc<Mutex<RelayMemory>>,
    token: Arc<()>,
}

impl Publisher {
    fn learn_upload(&self, bps: u64) -> bool {
        let mut memory = self
            .upload_memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        memory.publish(
            self.current.load(Ordering::Acquire),
            self.id,
            &self.token,
            bps,
        )
    }
    /// Whether its hub is the newest.
    fn is_current(&self) -> bool {
        self.current.load(Ordering::Acquire) == self.id
    }

    fn publish(&self, value: ScreenShareState, link_wants: LinkWants) {
        if !self.is_current() {
            return;
        }
        self.state.send_if_modified(|held| {
            if *held == value {
                return false;
            }
            *held = value;
            true
        });
        self.link_wants.send_if_modified(|held| {
            if *held == link_wants {
                return false;
            }
            *held = link_wants;
            true
        });
    }
}

/// One link of the call (see the module doc): its carrier, its control
/// writer and frame reader, its video keys each way, and, while it sends
/// any publication, its mux. Dropping it stops its reader; its writer
/// finishes what it queued, bounded by the link's own write timeout, since a
/// control cut in half would break the link's shared control stream.
pub(super) struct HubLink {
    pub(super) carrier: Arc<dyn StreamCarrier>,
    pub(super) peer: CarrierPeer,
    controls: mpsc::Sender<StreamControl>,
    video_keys: mpsc::Sender<SignedMediaKeyGrant>,
    pub(super) openers: Arc<Mutex<VideoOpeners>>,
    pub(super) epochs: Arc<AtomicU32>,
    pub(super) mux: Option<LinkMux>,
    /// Frames from this link whose sharer signature failed.
    pub(super) forged: u8,
    /// Where this link's frames reach the hub.
    inbound: LinkInbound,
    reader: JoinHandle<()>,
}

impl HubLink {
    /// Queues `control` for the link's control stream; dropped when the
    /// link cannot take it.
    pub(super) fn send(&self, control: StreamControl) {
        if self.controls.try_send(control).is_err() {
            tracing::debug!("screen share: a stream control to a peer was dropped");
        }
    }

    /// Queues `grant`, this side's link-level video key, for the link's
    /// control stream.
    pub(super) fn send_video_key(&self, grant: SignedMediaKeyGrant) {
        if self.video_keys.try_send(grant).is_err() {
            tracing::debug!("screen share: a video key grant was dropped");
        }
    }

    pub(super) fn video_keys(&self) -> mpsc::Sender<SignedMediaKeyGrant> {
        self.video_keys.clone()
    }
}

impl Drop for HubLink {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// One call's hub (see the module doc).
pub(super) struct ShareHub {
    pub(super) scope: ShareScope,
    pub(super) relay: RelaySettings,
    pub(super) upload: UploadEstimate,
    upload_sampler: UploadSampler,
    /// What the busiest link completed in the last second, for G-11.
    pub(super) last_delivered_bps: Option<u32>,
    pub(super) links: BTreeMap<u64, HubLink>,
    /// The link of each peer now, by its number.
    pub(super) peers: BTreeMap<StreamPeer, u64>,
    pub(super) blocked: BTreeSet<AccountId>,
    pub(super) may_share: bool,
    /// The publications this device sends, by track.
    pub(super) published: BTreeMap<TrackKind, Sharer>,
    /// The publications this device watches, by publisher and track.
    pub(super) subscriptions: BTreeMap<(StreamPeer, TrackKind), Viewer>,
    /// The subscription a handler is working on, out of the map.
    pub(super) focus: Option<Viewer>,
    /// The state changed and is published after this step; a change only of
    /// who watches below the root waits for the one-second check.
    pub(super) metadata_dirty: bool,
    /// The streams peers announced, by publisher and track.
    pub(super) announced: BTreeMap<(StreamPeer, TrackKind), StreamInfo>,
    stream_permissions: BTreeSet<StreamPeer>,
    pub(super) inbound: mpsc::UnboundedSender<InboundFrame>,
    publisher: Publisher,
    /// Where the sound of the screen this device watches plays.
    pub(super) stream_audio: Arc<StreamAudioOutput>,
}

/// Resolves when the platform reports real input during a live grant.
async fn local_input_changed(rx: &mut Option<tokio::sync::watch::Receiver<u64>>) {
    match rx {
        Some(watch) => {
            if watch.changed().await.is_err() {
                // The sender is gone: stop selecting rather than spinning.
                *rx = None;
                std::future::pending::<()>().await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

impl ShareHub {
    fn new(
        scope: ShareScope,
        relay: RelaySettings,
        inbound: mpsc::UnboundedSender<InboundFrame>,
        publisher: Publisher,
        stream_audio: Arc<StreamAudioOutput>,
    ) -> Self {
        Self {
            may_share: scope.may_share,
            scope,
            relay,
            upload: UploadEstimate::new(relay.upload_estimate_bps, Instant::now()),
            upload_sampler: UploadSampler::default(),
            last_delivered_bps: None,
            links: BTreeMap::new(),
            peers: BTreeMap::new(),
            blocked: BTreeSet::new(),
            published: BTreeMap::new(),
            subscriptions: BTreeMap::new(),
            focus: None,
            metadata_dirty: true,
            announced: BTreeMap::new(),
            stream_permissions: BTreeSet::new(),
            inbound,
            publisher,
            stream_audio,
        }
    }

    /// This hub's number, which the sound output knows it by.
    pub(super) const fn id(&self) -> u64 {
        self.publisher.id
    }

    async fn run(
        mut self,
        mut inputs: mpsc::UnboundedReceiver<HubInput>,
        mut controls: mpsc::Receiver<(u64, LinkControl)>,
        mut inbound: mpsc::UnboundedReceiver<InboundFrame>,
        mut pushes: mpsc::Receiver<EncodedVideoFrame>,
        mut audio_pushes: mpsc::Receiver<StreamAudioFrame>,
    ) {
        let mut tick = interval_at(Instant::now() + TICK, TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut local_input = self.scope.control.local_input();
        loop {
            let keyframe_due = self
                .published
                .values()
                .filter_map(|sharer| sharer.keyframes_due())
                .min();
            let gap_due = self
                .subscriptions
                .values()
                .filter_map(|viewer| viewer.reorder.gap_deadline())
                .min();
            let active = !self.published.is_empty() || !self.subscriptions.is_empty();
            tokio::select! {
                biased;
                input = inputs.recv() => match input {
                    None => {
                        self.end(ShareEnd::CallLeft, WatchEnd::CallLeft);
                        break;
                    }
                    Some(HubInput::End { share, watch }) => {
                        self.end(share, watch);
                        break;
                    }
                    Some(input) => self.handle_input(input),
                },
                Some((serial, control)) = controls.recv() => self.handle_control(serial, control),
                Some(frame) = pushes.recv() => self.push_local(frame),
                Some(frame) = audio_pushes.recv() => self.push_local_audio(&frame),
                Some(frame) = inbound.recv() => self.receive_frame(frame),
                () = until(keyframe_due) => self.fire_keyframes(),
                () = until(gap_due) => self.expire_gaps(),
                _ = local_input_changed(&mut local_input) => self.scope.control.release_all(),
                _ = tick.tick(), if active => self.tick(),
            }
            self.publish();
            self.follow_stream_audio();
        }
    }

    fn handle_input(&mut self, input: HubInput) {
        self.metadata_dirty |= !matches!(
            &input,
            HubInput::DecoderQueue { .. }
                | HubInput::Stroke { .. }
                | HubInput::Command(
                    HubCommand::WatchStatus { .. }
                        | HubCommand::WatchAsk { .. }
                        | HubCommand::RequestKeyframe { .. }
                )
        );
        match input {
            HubInput::Command(command) => self.handle_command(command),
            HubInput::LinkUp {
                serial,
                carrier,
                blocked,
            } => self.link_up(serial, carrier, blocked),
            HubInput::LinkDown {
                serial,
                interrupted,
            } => self.link_down(serial, interrupted),
            HubInput::Blocked(blocked) => self.set_blocked(blocked),
            HubInput::MayShare(may_share) => {
                self.may_share = may_share;
                if !may_share {
                    let _ = self.stop_all_shares(ShareEnd::ListenStanding);
                }
            }
            HubInput::StreamPermissions(allowed) => {
                self.stream_permissions = allowed;
                let removed: Vec<_> = self
                    .announced
                    .keys()
                    .copied()
                    .filter(|(peer, _)| !self.stream_allowed(*peer))
                    .collect();
                for key in removed {
                    self.announced.remove(&key);
                }
                self.stop_disallowed_watches();
            }
            HubInput::Relay(relay, token) => {
                self.relay = relay;
                self.publisher.token = token;
                self.upload = UploadEstimate::new(relay.upload_estimate_bps, Instant::now());
                self.upload_sampler.reset();
                let peers: Vec<_> = self.peers.keys().copied().collect();
                for peer in peers {
                    self.prime_upload_sender(peer);
                }
            }
            HubInput::DecoderQueue {
                id,
                queued,
                decoded,
            } => {
                let _ = self.with_watch(id, |hub| {
                    let viewer = hub.focus.as_mut().ok_or(ScreenShareError::NotWatching)?;
                    viewer.decoder_queue = queued;
                    viewer.decoded_frames = decoded;
                    Ok::<(), ScreenShareError>(())
                });
            }
            HubInput::Stroke { id, stroke } => {
                let _ = self.with_watch(id, |hub| hub.send_stroke(stroke));
            }
            HubInput::ControlInput { id, events } => {
                let _ = self.with_watch(id, |hub| hub.send_control_input(id, events));
            }
            HubInput::AnnounceControl => {
                let tracks: Vec<_> = self.published.keys().copied().collect();
                for track in tracks {
                    if track.is_screen()
                        && let Some(generation) =
                            self.published.get(&track).map(|sharer| sharer.generation)
                    {
                        self.broadcast_control(track, generation);
                    }
                }
            }
            HubInput::StopControlAll(reason) => {
                let tracks: Vec<_> = self.published.keys().copied().collect();
                for track in tracks {
                    if track.is_screen()
                        && self.published.get(&track).is_some_and(|sharer| {
                            let controls = sharer.control.controls();
                            controls.controller.is_some() || !controls.requests.is_empty()
                        })
                    {
                        let _ = self.stop_control(track, reason);
                    }
                }
            }
            HubInput::End { share, watch } => self.end(share, watch),
        }
    }

    fn handle_command(&mut self, command: HubCommand) {
        match command {
            HubCommand::Start {
                settings,
                events,
                reply,
            } => {
                let _ = reply.send(self.start_share(settings, events));
            }
            HubCommand::UpdateStream {
                track,
                generation,
                settings,
                reply,
            } => {
                let _ = reply.send(self.update_share(track, generation, settings));
            }
            HubCommand::Stop { track, end, reply } => {
                let _ = reply.send(self.stop_share(track, end));
            }
            HubCommand::StopAll { end, reply } => {
                let _ = reply.send(self.stop_all_shares(end));
            }
            HubCommand::Watch {
                id,
                sharer,
                track,
                decoders,
                ask,
                events,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let mut reply = Some(reply);
                let result = self.start_watch(
                    WatchRequest {
                        id,
                        sharer,
                        track,
                        decoders,
                        ask,
                        events,
                    },
                    &mut reply,
                );
                if let Err(error) = result
                    && let Some(reply) = reply
                {
                    let _ = reply.send(Err(error));
                }
            }
            HubCommand::WatchAsk { id, ask, reply } => {
                let _ = reply.send(self.with_watch(id, |hub| hub.set_watch_ask(ask)));
            }
            HubCommand::RequestKeyframe { id, reply } => {
                let _ = reply.send(self.with_watch(id, Self::viewer_wants_keyframe));
            }
            HubCommand::Unwatch { id, end, reply } => {
                let _ = reply.send(self.stop_watch(id, end));
            }
            HubCommand::StopWatches { end, reply } => {
                let _ = reply.send(self.stop_watches(end));
            }
            HubCommand::WatchStatus { id, reply } => {
                let _ = reply.send(self.with_watch(id, |hub| hub.watch_status()));
            }
            HubCommand::AnswerDraw {
                track,
                viewer,
                allow,
                reply,
            } => {
                let _ = reply.send(self.answer_draw(track, viewer, allow));
            }
            HubCommand::RevokeDraw {
                track,
                viewer,
                reply,
            } => {
                let _ = reply.send(self.revoke_draw(track, viewer));
            }
            HubCommand::RequestDraw { id, reply } => {
                let _ = reply.send(self.with_watch(id, Self::request_draw));
            }
            HubCommand::AnswerControl {
                track,
                viewer,
                allow,
                allow_shortcuts,
                reply,
            } => {
                let _ = reply.send(self.answer_control(track, viewer, allow, allow_shortcuts));
            }
            HubCommand::RevokeControl {
                track,
                viewer,
                reply,
            } => {
                let _ = reply.send(self.revoke_control(track, viewer));
            }
            HubCommand::RequestControl { id, reply } => {
                let _ = reply.send(self.with_watch(id, Self::request_control));
            }
            HubCommand::ReleaseControl { id, reply } => {
                let _ = reply.send(self.with_watch(id, |hub| hub.release_viewer_control(id)));
            }
            HubCommand::StopControlAll { reason, reply } => {
                let tracks: Vec<_> = self.published.keys().copied().collect();
                let mut stopped = false;
                for track in tracks {
                    if track.is_screen()
                        && self.published.get(&track).is_some_and(|sharer| {
                            let controls = sharer.control.controls();
                            controls.controller.is_some() || !controls.requests.is_empty()
                        })
                    {
                        stopped |= self.stop_control(track, reason);
                    }
                }
                let _ = reply.send(if stopped {
                    Ok(())
                } else {
                    Err(ScreenShareError::NotControlling)
                });
            }
        }
    }

    /// A link of the call joins: its writer and reader start, and a peer's
    /// earlier link, if any, gives way to it.
    fn link_up(&mut self, serial: u64, carrier: Arc<dyn StreamCarrier>, blocked: bool) {
        let peer = carrier.peer();
        super::log::link_up(&super::log::short_peer(peer.peer));
        if let Some(previous) = self.peers.get(&peer.peer).copied() {
            self.link_down(previous, false);
        }
        if blocked {
            self.blocked.insert(peer.peer.account_id);
        }
        let keys = LinkKeys {
            local_device: Arc::clone(&self.scope.device),
            local_account_id: self.scope.local.account_id,
            peer,
            session_id: carrier.video_session_id(),
            room_id: self.scope.room_id,
            channel_id: self.scope.channel_id,
        };
        let openers = Arc::new(Mutex::new(VideoOpeners::new(keys)));
        let (controls, controls_rx) = mpsc::channel(LINK_CONTROL_QUEUE);
        let (video_keys, video_keys_rx) = mpsc::channel(LINK_CONTROL_QUEUE);
        tokio::spawn(run_control_writer(Arc::clone(&carrier), controls_rx));
        tokio::spawn(run_video_key_writer(Arc::clone(&carrier), video_keys_rx));
        let inbound = LinkInbound::new(serial, self.inbound.clone());
        let reader = spawn_reader(Arc::clone(&carrier), Arc::clone(&openers), inbound.clone());
        let link = HubLink {
            carrier,
            peer,
            controls,
            video_keys,
            openers,
            epochs: Arc::new(AtomicU32::new(1)),
            mux: None,
            forged: 0,
            inbound,
            reader,
        };
        // A new peer of the call learns every publication this device sends.
        for (track, sharer) in &self.published {
            link.send(StreamControl::Info {
                track: *track,
                info: sharer.info(),
            });
        }
        self.links.insert(serial, link);
        self.peers.insert(peer.peer, serial);
        self.subscriptions_link_up(peer.peer);
        self.draw_link_up(peer.peer);
        self.control_link_up(peer.peer);
        // A new viewer hears whether this monitor can be controlled.
        let tracks: Vec<_> = self.published.keys().copied().collect();
        for track in tracks {
            if track.is_screen() {
                self.announce_control(peer.peer, track);
            }
        }
    }

    /// A link of the call is gone: whatever this device published or watched
    /// over it repairs around it.
    fn link_down(&mut self, serial: u64, interrupted: bool) {
        let Some(link) = self.links.remove(&serial) else {
            return;
        };
        let peer = link.peer.peer;
        super::log::link_down(&super::log::short_peer(peer));
        if self.peers.get(&peer) == Some(&serial) {
            self.peers.remove(&peer);
        }
        drop(link);
        let announced: Vec<_> = self
            .announced
            .keys()
            .filter(|(sharer, _)| *sharer == peer)
            .copied()
            .collect();
        for key in announced {
            self.announced.remove(&key);
        }
        let tracks: Vec<_> = self.published.keys().copied().collect();
        for track in tracks {
            self.publication_peer_gone(track, peer);
        }
        let keys: Vec<_> = self.subscriptions.keys().copied().collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                hub.viewer_peer_gone(peer, interrupted);
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    fn set_blocked(&mut self, blocked: BTreeSet<AccountId>) {
        let newly: BTreeSet<AccountId> = blocked.difference(&self.blocked).copied().collect();
        self.blocked = blocked;
        if newly.is_empty() {
            return;
        }
        let tracks: Vec<_> = self.published.keys().copied().collect();
        for track in tracks {
            self.publication_blocked(track, &newly);
        }
        let keys: Vec<_> = self.subscriptions.keys().copied().collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                hub.viewer_blocked(&newly);
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    /// The link to `peer` now, if any.
    pub(super) fn link_of(&self, peer: StreamPeer) -> Option<&HubLink> {
        self.peers
            .get(&peer)
            .and_then(|serial| self.links.get(serial))
    }

    pub(super) fn link_of_mut(&mut self, peer: StreamPeer) -> Option<&mut HubLink> {
        let serial = *self.peers.get(&peer)?;
        self.links.get_mut(&serial)
    }

    /// Sends `control` to `peer`, when a link to it stands.
    pub(super) fn send_to(&self, peer: StreamPeer, control: StreamControl) {
        if let Some(link) = self.link_of(peer) {
            link.send(control);
        }
    }

    pub(super) fn stream_allowed(&self, peer: StreamPeer) -> bool {
        matches!(self.scope.key, ShareScopeKey::Call { .. })
            || self.stream_permissions.contains(&peer)
    }

    pub(super) fn is_blocked(&self, peer: StreamPeer) -> bool {
        self.blocked.contains(&peer.account_id)
    }

    /// Starts sending `lane` to `peer`, with a fresh video key granted first
    /// when this link sends nothing yet; paused from the start when `paused`.
    /// `false` without a link to `peer`.
    pub(super) fn start_lane(&mut self, peer: StreamPeer, lane: LaneKey, paused: bool) -> bool {
        let Ok(now_ms) = runtime_time_ms() else {
            return false;
        };
        let local_device = Arc::clone(&self.scope.device);
        let local_account_id = self.scope.local.account_id;
        let (room_id, channel_id) = (self.scope.room_id, self.scope.channel_id);
        let Some(link) = self.link_of_mut(peer) else {
            return false;
        };
        if link.mux.is_none() {
            let keys = LinkKeys {
                local_device,
                local_account_id,
                peer: link.peer,
                session_id: link.carrier.video_session_id(),
                room_id,
                channel_id,
            };
            let epoch = link.epochs.fetch_add(1, Ordering::Relaxed);
            let (sealer, grant) = match VideoSealer::new(keys, epoch, now_ms) {
                Ok(sealer) => sealer,
                Err(error) => {
                    tracing::debug!(?error, "screen share: a link's video key did not start");
                    return false;
                }
            };
            link.send_video_key(grant);
            super::log::key_grant_sent(&super::log::short_peer(peer), epoch);
            link.mux = Some(LinkMux::spawn(
                Arc::clone(&link.carrier),
                sealer,
                Arc::clone(&link.epochs),
                link.video_keys(),
            ));
        }
        if let Some(mux) = link.mux.as_ref() {
            mux.set_paused(lane, paused);
        }
        true
    }

    /// Stops sending `lane` to `peer`; the link's key chain ends with its
    /// last lane.
    pub(super) fn stop_lane(&mut self, peer: StreamPeer, lane: LaneKey) {
        let Some(link) = self.link_of_mut(peer) else {
            return;
        };
        let Some(mux) = link.mux.as_ref() else {
            return;
        };
        mux.remove_lane(lane);
        if mux.is_empty() {
            link.mux = None;
        }
    }

    pub(super) fn lane_paused(&self, peer: StreamPeer, lane: LaneKey) -> bool {
        self.link_of(peer)
            .and_then(|link| link.mux.as_ref())
            .is_none_or(|mux| mux.is_paused(lane))
    }

    fn upload_link(
        &self,
        serial: u64,
    ) -> Option<(UploadBinding, hub_net::HubTransportPath, UploadSnapshot)> {
        let link = self.links.get(&serial)?;
        let peer = link.peer.peer;
        if self.peers.get(&peer) != Some(&serial) || self.is_blocked(peer) {
            return None;
        }
        let mux = link.mux.as_ref()?;
        let mut snapshot = mux.upload_snapshot(Instant::now());
        let stats = link.carrier.stats();
        if stats.congestion_window_bytes.is_some() || stats.sent_bytes > 0 || stats.lost_packets > 0
        {
            snapshot.transport = Some(super::sender::UploadTransportCounters {
                sent_bytes: stats.sent_bytes,
                lost_packets: stats.lost_packets,
            });
        }
        let binding = UploadBinding {
            serial,
            peer,
            session: link.carrier.video_session_id(),
            sender: Arc::clone(&snapshot.sender),
            activity: Arc::clone(&snapshot.activity),
        };
        Some((binding, stats.path, snapshot))
    }

    pub(super) fn prime_upload_sender(&mut self, peer: StreamPeer) {
        let Some(serial) = self.peers.get(&peer).copied() else {
            return;
        };
        if let Some((binding, path, snapshot)) = self.upload_link(serial) {
            self.upload_sampler.prime(binding, path, snapshot);
        }
    }

    /// `peer` reports one publication it watches of this device.
    fn upload_report(&mut self, serial: u64, track: TrackKind, report: StreamReport) {
        let Some((binding, _, snapshot)) = self.upload_link(serial) else {
            return;
        };
        if snapshot.paused {
            return;
        }
        let generation = self
            .published
            .get(&track)
            .filter(|sharer| sharer.tree.viewers().contains(&binding.peer))
            .map(|sharer| sharer.generation)
            .or_else(|| {
                self.subscriptions
                    .values()
                    .find(|viewer| viewer.track == track && viewer.children.contains(&binding.peer))
                    .and_then(|viewer| viewer.generation())
            });
        if generation == Some(report.generation) {
            self.upload_sampler
                .feedback(binding, report, Instant::now());
        }
    }

    /// What forwarding a large voice call takes of the upload now, before
    /// any publication's children (P-VOICE-FORWARDERS section 3.12).
    pub(super) fn voice_upload_bps(&self) -> u64 {
        self.publisher.voice.upload_bps()
    }

    /// What forwarding a large voice call sends over relays now, before any
    /// publication's relayed children.
    pub(super) fn voice_relay_bps(&self) -> u64 {
        self.publisher.voice.relay_bps()
    }

    pub(super) fn own_video_reserved_bps(&self) -> u64 {
        let mut total = 0_u64;
        for (track, sharer) in &self.published {
            let lane = LaneKey::own(*track, 0);
            let fed = sharer
                .tree
                .root_children()
                .into_iter()
                .filter(|peer| !self.lane_paused(*peer, lane))
                .count();
            total = total.saturating_add(
                u64::from(sharer.rate.bitrate_bps())
                    .saturating_mul(u64::try_from(fed).unwrap_or(u64::MAX)),
            );
        }
        total
    }

    pub(super) fn relay_video_reserved_bps(&self) -> u64 {
        self.subscriptions
            .values()
            .map(|viewer| {
                let fed = viewer
                    .children
                    .iter()
                    .filter(|child| {
                        !self.lane_paused(
                            **child,
                            LaneKey::relayed(viewer.sharer, viewer.track, viewer.encoding),
                        )
                    })
                    .count();
                viewer
                    .upload_bitrate_bps()
                    .unwrap_or(0)
                    .saturating_mul(u64::try_from(fed).unwrap_or(u64::MAX))
            })
            .sum()
    }

    fn upload_tick(&mut self) {
        if !self.publisher.is_current() {
            return;
        }
        let now = Instant::now();
        let links: Vec<_> = self
            .links
            .keys()
            .copied()
            .filter_map(|serial| self.upload_link(serial))
            .collect();
        let mut window = self.upload_sampler.sample(links, now);
        window.room_bps = self.root_room_bps();
        // G-11 reads what the busiest link completed, per second.
        self.last_delivered_bps = window.busiest_delivered_bps;
        if self.upload.record(window, now) {
            self.relay.upload_estimate_bps = self.upload.admission_bps();
            self.publisher.learn_upload(self.upload.admission_bps());
        }
        self.reconsider_upload_room();
    }

    /// The one-second check, while this device publishes or watches.
    fn tick(&mut self) {
        self.metadata_dirty = true;
        self.upload_tick();
        let screens: Vec<_> = self
            .published
            .keys()
            .copied()
            .filter(|track| track.is_screen())
            .collect();
        for track in screens {
            self.control_tick(track);
        }
        self.publications_tick();
        let keys: Vec<_> = self.subscriptions.keys().copied().collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                hub.viewer_tick();
                hub.viewer_draw_tick();
                hub.viewer_control_tick();
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    fn handle_control(&mut self, serial: u64, control: LinkControl) {
        // A control that only moves this device's own audience waits for the
        // one-second check to publish it, so a herd of watches publishes the
        // audience once a second, not once per watch. A change of the root's
        // own children, at most the tree's fan-out, publishes at once: the
        // call's links follow them.
        self.metadata_dirty |= match &control {
            LinkControl::VideoKey(_) => false,
            LinkControl::Stream(control) => !matches!(
                control,
                StreamControl::Report { .. }
                    | StreamControl::KeyframeRequest { .. }
                    | StreamControl::CatchingUp { .. }
                    | StreamControl::Progress { .. }
                    | StreamControl::Serving { .. }
                    | StreamControl::Subscribe { .. }
                    | StreamControl::Unsubscribe { .. }
                    | StreamControl::Capacity { .. }
                    | StreamControl::Reparent { .. }
                    | StreamControl::DrawRequest { .. }
                    | StreamControl::DrawPermission { .. }
                    | StreamControl::DrawStroke { .. }
                    | StreamControl::DrawRelay { .. }
                    | StreamControl::ControlRequest { .. }
                    | StreamControl::ControlPermission { .. }
                    | StreamControl::ControlInput { .. }
                    | StreamControl::ControlRelease { .. }
            ),
        };
        let Some(link) = self.links.get(&serial) else {
            return;
        };
        let from = link.peer.peer;
        let control = match control {
            LinkControl::VideoKey(grant) => {
                self.install_grant(serial, &grant);
                return;
            }
            LinkControl::Stream(control) => control,
        };
        // A control naming a track this build does not know is ignored, so a
        // later track never starts, ends or moves anything here.
        let Some(track) = control.track() else {
            return;
        };
        if !track.is_known() {
            return;
        }
        match control {
            StreamControl::Info { track, info } => {
                if !self.stream_allowed(from) {
                    return;
                }
                if track.is_camera()
                    && self
                        .announced
                        .get(&(from, track))
                        .is_none_or(|old| old.generation != info.generation)
                {
                    tracing::info!(
                        peer = super::log::short_peer(from),
                        generation = info.generation,
                        "media: a peer's camera was announced"
                    );
                }
                self.announced.insert((from, track), info.clone());
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_info(track, info);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::Ended { track, generation } => {
                if self
                    .announced
                    .get(&(from, track))
                    .is_some_and(|info| info.generation == generation)
                {
                    self.announced.remove(&(from, track));
                }
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_ended(generation);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::Subscribe { track, request } => {
                self.sharer_watch(from, track, request);
            }
            StreamControl::Unsubscribe { track } => {
                self.sharer_stop(from, track);
            }
            StreamControl::KeyframeRequest {
                track,
                generation,
                encoding,
            } => {
                self.publication_keyframe_request(from, track, generation, encoding);
            }
            StreamControl::Report { track, report } => {
                self.upload_report(serial, track, report.clone());
                self.publication_report(from, track, report);
            }
            StreamControl::Capacity { track, capacity } => {
                self.publication_capacity(from, track, capacity);
            }
            StreamControl::Reparent { track, reparent } => {
                self.publication_reparent(from, track, reparent);
            }
            StreamControl::Child { track, child } => {
                // From the sharer to a relaying viewer, or from a relaying
                // viewer that refuses a child back to the sharer.
                let ours = self
                    .published
                    .get(&track)
                    .is_some_and(|sharer| sharer.generation == child.generation);
                if ours {
                    self.publication_child_refused(from, track, child);
                } else {
                    let _ = self.with_subscription((from, track), |hub| {
                        hub.viewer_child(child);
                        Ok::<(), ScreenShareError>(())
                    });
                }
            }
            StreamControl::Refused { track, reason } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_refused(reason);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::Parent { track, parent } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_parent(parent);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::CatchingUp {
                track,
                generation,
                encoding,
            } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_catching_up(generation, encoding);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::Progress { track, progress } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_progress(progress);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::Serving { track, serving } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_serving(serving);
                    Ok::<(), ScreenShareError>(())
                });
            }
            StreamControl::DrawRequest { track, generation } => {
                self.sharer_draw_request(from, track, generation);
            }
            StreamControl::DrawStroke { track, stroke } => {
                self.sharer_draw_stroke(from, track, stroke);
            }
            // Only from the publisher's own link: the subscription is keyed
            // by the link's verified peer.
            StreamControl::DrawPermission { track, permission } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_draw_permission(permission);
                });
            }
            StreamControl::ControlRequest { track, generation } => {
                self.sharer_control_request(from, track, generation);
            }
            // Never relayed: only the publisher's own link answers a viewer,
            // and only the controller's own link carries its input.
            StreamControl::ControlPermission { track, permission } => {
                let _ = self.with_subscription((from, track), |hub| {
                    hub.viewer_control_permission(permission);
                });
            }
            StreamControl::ControlInput { track, input } => {
                self.sharer_control_input(from, track, input);
            }
            StreamControl::ControlRelease { track, generation } => {
                self.release_control(from, track, generation);
            }
            // From the link that feeds the watch: its publisher, or its
            // relay parent. A relay names no publisher, and one parent may
            // feed several watches of the track: the watch whose publisher
            // signed it takes it.
            StreamControl::DrawRelay { track, relay } => {
                let fed: Vec<_> = self
                    .subscriptions
                    .iter()
                    .filter(|((_, watched), viewer)| {
                        *watched == track && viewer.fed_by() == Some(from)
                    })
                    .map(|(key, _)| *key)
                    .collect();
                let fed_any = !fed.is_empty();
                let taken = fed.into_iter().any(|key| {
                    self.with_subscription(key, |hub| hub.viewer_draw_relay(&relay))
                        .unwrap_or(false)
                });
                if fed_any && !taken {
                    super::log::media_error(&super::log::short_peer(from), "draw-signature");
                }
            }
            // The link reader never decodes one; nothing to do.
            StreamControl::Unknown { .. } => {}
        }
    }

    /// Test-only: hands the hub one stream control as a link's inbox does.
    #[cfg(test)]
    pub(super) fn handle_stream_control(&mut self, serial: u64, control: StreamControl) {
        self.handle_control(serial, LinkControl::Stream(control));
    }

    /// Test-only: runs `action` on the subscription at `key`.
    #[cfg(test)]
    pub(super) fn focus_on(
        &mut self,
        key: (StreamPeer, TrackKind),
        action: impl FnOnce(&mut Self) -> Result<(), ScreenShareError>,
    ) {
        let _ = self.with_subscription(key, action);
    }

    /// Test-only: the one-second check of every subscription.
    #[cfg(test)]
    pub(super) fn viewer_tick_all(&mut self) {
        let keys: Vec<_> = self.subscriptions.keys().copied().collect();
        for key in keys {
            let _ = self.with_subscription(key, |hub| {
                hub.viewer_tick();
                Ok::<(), ScreenShareError>(())
            });
        }
    }

    /// Runs `action` on the subscription at `key`, out of the map, and puts
    /// it back unless the action ended it.
    pub(super) fn with_subscription<T>(
        &mut self,
        key: (StreamPeer, TrackKind),
        action: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        let viewer = self.subscriptions.remove(&key)?;
        let previous = self.focus.replace(viewer);
        let result = action(self);
        let viewer = self.focus.take();
        if let Some(viewer) = viewer {
            self.subscriptions.insert(key, viewer);
        }
        self.focus = previous;
        Some(result)
    }

    fn stop_disallowed_watches(&mut self) {
        let keys: Vec<_> = self
            .subscriptions
            .iter()
            .filter(|((sharer, _), _)| !self.stream_allowed(*sharer))
            .map(|(key, _)| *key)
            .collect();
        for key in keys {
            self.stop_subscription_key(key, WatchEnd::Unavailable);
        }
    }

    /// Installs a peer's video key grant on its link, and hands over the
    /// frames that waited for it.
    fn install_grant(&mut self, serial: u64, grant: &hub_core::audio_media::SignedMediaKeyGrant) {
        let Some(link) = self.links.get(&serial) else {
            return;
        };
        let Ok(now_ms) = runtime_time_ms() else {
            return;
        };
        let installed = link
            .openers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .install(grant, now_ms, Instant::now());
        let peer = link.peer.peer;
        match installed {
            Ok(opened) => {
                super::log::key_grant_installed(
                    &super::log::short_peer(peer),
                    grant.unsigned.aad.key_epoch,
                );
                for (header, plaintext) in opened {
                    super::receiver::deliver(header, plaintext, &link.inbound);
                }
            }
            Err(error) => {
                super::log::key_grant_refused(&super::log::short_peer(peer));
                tracing::debug!(?error, "screen share: a video key grant was refused");
            }
        }
    }

    /// The call is over for this device: its publications and watches end.
    fn end(&mut self, share: ShareEnd, watch: WatchEnd) {
        super::log::call_end("media", &self.scope.key.log_id());
        let _ = self.stop_all_shares(share);
        let _ = self.stop_watches(watch);
        self.links.clear();
        self.peers.clear();
        self.announced.clear();
        self.sync_control_session();
        self.follow_stream_audio();
    }

    /// The sound output follows the screen this hub watches now.
    fn follow_stream_audio(&self) {
        self.stream_audio.follow(
            self.publisher.id,
            self.publisher.is_current(),
            self.watched_stream(),
        );
    }

    fn publish(&mut self) -> bool {
        self.sync_control_session();
        if !std::mem::replace(&mut self.metadata_dirty, false) {
            return false;
        }
        let live = self
            .published
            .iter()
            .map(|(track, sharer)| {
                (
                    *track,
                    LiveShare {
                        generation: sharer.generation,
                        settings: sharer.settings,
                        viewers: sharer
                            .tree
                            .placed()
                            .into_iter()
                            .map(|(peer, placement)| LiveViewer {
                                peer,
                                parent: placement.parent,
                                depth: placement.depth,
                            })
                            .collect(),
                    },
                )
            })
            .collect();
        let watching = self.subscriptions.keys().copied().collect();
        self.publisher.publish(
            ScreenShareState {
                live,
                watching,
                streams: self.announced.clone(),
            },
            self.subscriptions_link_wants(),
        );
        true
    }
}

/// Writes the stream controls queued for one link, in order, until the link
/// fails or is dropped.
async fn run_control_writer(
    carrier: Arc<dyn StreamCarrier>,
    mut controls: mpsc::Receiver<StreamControl>,
) {
    while let Some(control) = controls.recv().await {
        if let Err(error) = carrier.send_control(control).await {
            tracing::debug!(?error, "screen share: a link's control stream failed");
            return;
        }
    }
}

/// Writes the link-level video keys queued for one link, in order, so a key
/// reaches the peer before the frames sealed under it.
async fn run_video_key_writer(
    carrier: Arc<dyn StreamCarrier>,
    mut grants: mpsc::Receiver<SignedMediaKeyGrant>,
) {
    while let Some(grant) = grants.recv().await {
        if let Err(error) = carrier.send_video_key(grant).await {
            tracing::debug!(?error, "screen share: a link's video key did not go out");
            return;
        }
    }
}

/// Resolves at `deadline`, or never without one.
pub(super) async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod upload_feedback_tests;
