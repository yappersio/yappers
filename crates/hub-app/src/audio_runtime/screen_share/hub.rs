//! One call's share hub: a task that owns every link of the call this device
//! is in, its share if it is live, and the stream it watches, and handles
//! them one step at a time -- a command, a link joining or leaving, a stream
//! control or frame from a peer, a frame from the encoder or the sound
//! capture, and the timers: the one keyframe a second, the reorder gap, and
//! while it shares or watches, the one-second check. After each step the
//! sound of the stream it watches follows ([`StreamAudioOutput`]).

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
    AnnouncedStream, EncodedVideoFrame, LiveShare, LiveViewer, PushOutcome, RelaySettings,
    ScreenShareError, ScreenShareState, ShareEnd, ShareScope, ShareScopeKey, ShareSettings,
    SharerEvent, ViewerEvent, WatchEnd, WatchStatus,
    audio::{StreamAudioFrame, StreamAudioOutput},
    carrier::{CarrierPeer, LinkControl, StreamCarrier, StreamInbox},
    keys::{LinkKeys, VideoOpeners, VideoSealer},
    receiver::{InboundFrame, spawn_reader},
    sender::LinkSender,
    sharer::Sharer,
    upload_estimate::{RelayMemory, UploadBinding, UploadEstimate, UploadSampler, VoiceReserve},
    viewer::Viewer,
};
use crate::audio_runtime::runtime_time_ms;

/// Stream controls from every link waiting for the hub, at most.
const CONTROL_QUEUE: usize = 256;
/// Received frames waiting for the hub, at most.
const INBOUND_QUEUE: usize = 64;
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

pub(super) enum HubCommand {
    PrepareCameras {
        join_id: hub_core::voice_state::VoiceJoinId,
        peers: Vec<StreamPeer>,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    Start {
        settings: ShareSettings,
        events: mpsc::Sender<SharerEvent>,
        reply: oneshot::Sender<Result<u64, ScreenShareError>>,
    },
    UpdateStream {
        generation: u64,
        settings: ShareSettings,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    Stop {
        end: ShareEnd,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    Watch {
        id: u64,
        camera: bool,
        sharer: StreamPeer,
        decoders: VideoDecoders,
        events: mpsc::Sender<ViewerEvent>,
        reply: oneshot::Sender<Result<(), ScreenShareError>>,
    },
    WatchVideo {
        id: u64,
        video: bool,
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
    },
    Blocked(BTreeSet<AccountId>),
    MayShare(bool),
    StreamPermissions(BTreeSet<StreamPeer>),
    Relay(RelaySettings, Arc<()>),
    DecoderQueue(u64, u16),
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
    /// playing the sound of the stream it watches on `stream_audio`, while
    /// `current` names it.
    pub(super) fn spawn(
        scope: ShareScope,
        upload_memory: Arc<Mutex<RelayMemory>>,
        state: watch::Sender<ScreenShareState>,
        link_wants: watch::Sender<BTreeSet<StreamPeer>>,
        voice: Arc<VoiceReserve>,
        current: Arc<AtomicU64>,
        stream_audio: Arc<StreamAudioOutput>,
    ) -> Self {
        let id = NEXT_HUB.fetch_add(1, Ordering::Relaxed);
        let (relay, token) = {
            let memory = upload_memory.lock().unwrap_or_else(PoisonError::into_inner);
            // Publisher writes and generation installation share this lock.
            current.store(id, Ordering::Release);
            let mut relay = memory.settings;
            if let Some(previous) = memory.last_admission_bps {
                // Old-call history is advisory, not confidence on a new path.
                relay.upload_estimate_bps = relay.upload_estimate_bps.min(previous);
            }
            (relay, Arc::clone(&memory.token))
        };
        state.send_replace(ScreenShareState::default());
        link_wants.send_replace(BTreeSet::new());
        let (inputs, inputs_rx) = mpsc::unbounded_channel();
        let (controls, controls_rx) = mpsc::channel(CONTROL_QUEUE);
        let (inbound, inbound_rx) = mpsc::channel(INBOUND_QUEUE);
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

    /// Hands a captured sound frame to the hub at once, or drops it.
    pub(super) fn push_audio(&self, frame: StreamAudioFrame) -> PushOutcome {
        match self.audio_pushes.try_send(frame) {
            Ok(()) => PushOutcome::Accepted,
            Err(_) => PushOutcome::Dropped,
        }
    }

    /// Ends the call's share with `share` and its watch with `watch`; the
    /// hub stops.
    pub(super) fn end(self, share: ShareEnd, watch: WatchEnd) {
        self.input(HubInput::End { share, watch });
    }
}

/// Publishes the runtime's state, while its hub is the newest, and reads
/// what voice takes of the upload.
pub(super) struct Publisher {
    state: watch::Sender<ScreenShareState>,
    /// The peers the hub needs a link to for the stream it watches, beyond
    /// what the call links anyway (P-VOICE-FORWARDERS section 3.12).
    link_wants: watch::Sender<BTreeSet<StreamPeer>>,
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

    fn publish(&self, value: ScreenShareState, link_wants: BTreeSet<StreamPeer>) {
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
/// writer and frame reader, its video keys each way, and, while this device
/// sends it frames of its own share or of one it relays, that sender. A peer
/// receives one root camera or the screen tree on a link. Dropping it
/// stops its reader; its writer finishes what it queued, bounded by the
/// link's own write timeout, since a control cut in half would break the
/// link's shared control stream.
pub(super) struct HubLink {
    pub(super) carrier: Arc<dyn StreamCarrier>,
    pub(super) peer: CarrierPeer,
    controls: mpsc::Sender<StreamControl>,
    video_keys: mpsc::Sender<SignedMediaKeyGrant>,
    pub(super) openers: Arc<Mutex<VideoOpeners>>,
    pub(super) epochs: Arc<AtomicU32>,
    pub(super) share_sender: Option<LinkSender>,
    pub(super) relay_sender: Option<LinkSender>,
    /// Frames from this link whose sharer signature failed.
    pub(super) forged: u8,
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
    pub(super) links: BTreeMap<u64, HubLink>,
    /// The link of each peer now, by its number.
    pub(super) peers: BTreeMap<StreamPeer, u64>,
    pub(super) blocked: BTreeSet<AccountId>,
    pub(super) may_share: bool,
    pub(super) sharer: Option<Sharer>,
    pub(super) viewer: Option<Viewer>,
    pub(super) cameras: BTreeMap<StreamPeer, Viewer>,
    pub(super) prepared_cameras: BTreeSet<StreamPeer>,
    metadata_dirty: bool,
    /// The peers that announced they are live, with the track they announced.
    pub(super) announced: BTreeMap<StreamPeer, (TrackKind, StreamInfo)>,
    stream_permissions: BTreeSet<StreamPeer>,
    pub(super) inbound: mpsc::Sender<InboundFrame>,
    publisher: Publisher,
    /// Where the sound of the stream this device watches plays.
    pub(super) stream_audio: Arc<StreamAudioOutput>,
}

impl ShareHub {
    fn new(
        scope: ShareScope,
        relay: RelaySettings,
        inbound: mpsc::Sender<InboundFrame>,
        publisher: Publisher,
        stream_audio: Arc<StreamAudioOutput>,
    ) -> Self {
        Self {
            may_share: scope.may_share,
            scope,
            relay,
            upload: UploadEstimate::new(relay.upload_estimate_bps, Instant::now()),
            upload_sampler: UploadSampler::default(),
            links: BTreeMap::new(),
            peers: BTreeMap::new(),
            blocked: BTreeSet::new(),
            sharer: None,
            viewer: None,
            cameras: BTreeMap::new(),
            prepared_cameras: BTreeSet::new(),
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
        mut inbound: mpsc::Receiver<InboundFrame>,
        mut pushes: mpsc::Receiver<EncodedVideoFrame>,
        mut audio_pushes: mpsc::Receiver<StreamAudioFrame>,
    ) {
        let mut tick = interval_at(Instant::now() + TICK, TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            let keyframe_due = self
                .sharer
                .as_ref()
                .and_then(|sharer| sharer.keyframes.due());
            let gap_due = self
                .viewer
                .iter()
                .chain(self.cameras.values())
                .filter_map(|viewer| viewer.reorder.gap_deadline())
                .min();
            let active = self.sharer.is_some() || self.viewer.is_some() || !self.cameras.is_empty();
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
                () = until(keyframe_due) => self.fire_keyframe(),
                () = until(gap_due) => { self.expire_gap(); self.each_camera(Self::expire_gap); },
                _ = tick.tick(), if active => self.tick(),
            }
            self.publish();
            self.follow_stream_audio();
        }
    }

    fn handle_input(&mut self, input: HubInput) {
        self.metadata_dirty |= !matches!(
            &input,
            HubInput::DecoderQueue(..)
                | HubInput::Command(
                    HubCommand::WatchStatus { .. }
                        | HubCommand::WatchVideo { .. }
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
            HubInput::LinkDown { serial } => self.link_down(serial),
            HubInput::Blocked(blocked) => self.set_blocked(blocked),
            HubInput::MayShare(may_share) => {
                self.may_share = may_share;
                if !may_share {
                    let _ = self.stop_share(ShareEnd::ListenStanding);
                }
            }
            HubInput::StreamPermissions(allowed) => {
                self.stream_permissions = allowed;
                let removed: Vec<_> = self
                    .announced
                    .keys()
                    .copied()
                    .filter(|peer| !self.stream_allowed(*peer))
                    .collect();
                for peer in removed {
                    self.announced.remove(&peer);
                }
                self.stop_disallowed_watch();
                self.each_camera(Self::stop_disallowed_watch);
            }
            HubInput::Relay(relay, token) => {
                self.relay = relay;
                self.publisher.token = token;
                self.upload = UploadEstimate::new(relay.upload_estimate_bps, Instant::now());
                self.upload_sampler.reset();
                let peers: Vec<_> = self.peers.keys().copied().collect();
                for peer in peers {
                    self.prime_upload_sender(peer, false);
                    self.prime_upload_sender(peer, true);
                }
            }
            HubInput::DecoderQueue(id, frames) => {
                let _ = self.with_watch(id, |hub| {
                    hub.viewer
                        .as_mut()
                        .ok_or(ScreenShareError::NotWatching)?
                        .decoder_queue = frames;
                    Ok(())
                });
            }
            HubInput::End { share, watch } => self.end(share, watch),
        }
    }

    fn handle_command(&mut self, command: HubCommand) {
        match command {
            HubCommand::PrepareCameras {
                join_id,
                peers,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let _ = reply.send(self.prepare_cameras(join_id, peers));
            }
            HubCommand::Start {
                settings,
                events,
                reply,
            } => {
                let _ = reply.send(self.start_share(settings, events));
            }
            HubCommand::UpdateStream {
                generation,
                settings,
                reply,
            } => {
                let _ = reply.send(self.update_share(generation, settings));
            }
            HubCommand::Stop { end, reply } => {
                let _ = reply.send(self.stop_share(end));
            }
            HubCommand::Watch {
                id,
                camera,
                sharer,
                decoders,
                events,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let result = self.open_watch(id, camera, sharer, decoders, events);
                if reply.send(result).is_err() {
                    let _ = self.with_watch(id, |hub| hub.stop_watch(WatchEnd::Stopped));
                }
            }
            HubCommand::WatchVideo { id, video, reply } => {
                let _ = reply.send(self.with_watch(id, |hub| hub.set_watch_video(video)));
            }
            HubCommand::RequestKeyframe { id, reply } => {
                let _ = reply.send(self.with_watch(id, Self::viewer_wants_keyframe));
            }
            HubCommand::Unwatch { id, end, reply } => {
                let _ = reply.send(self.with_watch(id, |hub| hub.stop_watch(end)));
            }
            HubCommand::StopWatches { end, reply } => {
                let _ = reply.send(self.stop_watches(end));
            }
            HubCommand::WatchStatus { id, reply } => {
                let _ = reply.send(self.with_watch(id, |hub| hub.watch_status()));
            }
        }
    }

    /// A link of the call joins: its writer and reader start, and a peer's
    /// earlier link, if any, gives way to it.
    fn link_up(&mut self, serial: u64, carrier: Arc<dyn StreamCarrier>, blocked: bool) {
        let peer = carrier.peer();
        super::log::link_up(&super::log::short_peer(peer.peer));
        if let Some(previous) = self.peers.get(&peer.peer).copied() {
            self.link_down(previous);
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
        let reader = spawn_reader(
            serial,
            Arc::clone(&carrier),
            Arc::clone(&openers),
            self.inbound.clone(),
        );
        let link = HubLink {
            carrier,
            peer,
            controls,
            video_keys,
            openers,
            epochs: Arc::new(AtomicU32::new(1)),
            share_sender: None,
            relay_sender: None,
            forged: 0,
            reader,
        };
        // A new peer of the call learns this device is live.
        if let Some(sharer) = self.sharer.as_ref() {
            link.send(StreamControl::Info {
                track: sharer.track(),
                info: sharer.info(),
            });
        }
        self.links.insert(serial, link);
        self.peers.insert(peer.peer, serial);
        self.viewer_link_up(peer.peer);
    }

    /// A link of the call is gone: whatever this device shared or watched
    /// over it repairs around it.
    fn link_down(&mut self, serial: u64) {
        let Some(link) = self.links.remove(&serial) else {
            return;
        };
        let peer = link.peer.peer;
        super::log::link_down(&super::log::short_peer(peer));
        if self.peers.get(&peer) == Some(&serial) {
            self.peers.remove(&peer);
        }
        drop(link);
        self.announced.remove(&peer);
        self.sharer_peer_gone(peer);
        self.viewer_peer_gone(peer);
        self.each_camera(|hub| hub.viewer_peer_gone(peer));
    }

    fn set_blocked(&mut self, blocked: BTreeSet<AccountId>) {
        let newly: BTreeSet<AccountId> = blocked.difference(&self.blocked).copied().collect();
        self.blocked = blocked;
        if newly.is_empty() {
            return;
        }
        self.sharer_blocked(&newly);
        self.viewer_blocked(&newly);
        self.each_camera(|hub| hub.viewer_blocked(&newly));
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

    /// Starts sending frames to `peer` -- of this device's own share, or of
    /// the one it relays -- with a fresh video key granted first; paused
    /// from the start when `paused`. A sender already running only takes
    /// `paused`. `false` without a link to `peer`.
    pub(super) fn start_sender(&mut self, peer: StreamPeer, relay: bool, paused: bool) -> bool {
        let Ok(now_ms) = runtime_time_ms() else {
            return false;
        };
        let local_device = Arc::clone(&self.scope.device);
        let local_account_id = self.scope.local.account_id;
        let (room_id, channel_id) = (self.scope.room_id, self.scope.channel_id);
        let Some(link) = self.link_of_mut(peer) else {
            return false;
        };
        let running = if relay {
            link.relay_sender.as_ref()
        } else {
            link.share_sender.as_ref()
        };
        if let Some(sender) = running {
            if sender.is_paused() != paused {
                sender.set_paused(paused);
                self.prime_upload_sender(peer, relay);
            }
            return true;
        }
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
        let sender = LinkSender::spawn(
            Arc::clone(&link.carrier),
            sealer,
            Arc::clone(&link.epochs),
            link.video_keys(),
        );
        if paused {
            sender.set_paused(true);
        }
        if relay {
            link.relay_sender = Some(sender);
        } else {
            link.share_sender = Some(sender);
        }
        self.prime_upload_sender(peer, relay);
        true
    }

    fn upload_link(
        &self,
        serial: u64,
        relay: bool,
    ) -> Option<(
        UploadBinding,
        hub_net::HubTransportPath,
        super::sender::UploadSnapshot,
    )> {
        let link = self.links.get(&serial)?;
        let peer = link.peer.peer;
        if self.peers.get(&peer) != Some(&serial) || self.is_blocked(peer) {
            return None;
        }
        let generation = if relay {
            self.viewer.as_ref()?.upload_generation_for_child(peer)?
        } else {
            let sharer = self.sharer.as_ref()?;
            if !sharer.tree.root_children().contains(&peer) {
                return None;
            }
            sharer.generation
        };
        let sender = if relay {
            link.relay_sender.as_ref()?
        } else {
            link.share_sender.as_ref()?
        };
        let mut snapshot = sender.upload_snapshot(Instant::now());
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
            relay,
            peer,
            session: link.carrier.video_session_id(),
            generation,
            sender: Arc::clone(&snapshot.sender),
            activity: Arc::clone(&snapshot.activity),
        };
        Some((binding, stats.path, snapshot))
    }

    pub(super) fn prime_upload_sender(&mut self, peer: StreamPeer, relay: bool) {
        let Some(serial) = self.peers.get(&peer).copied() else {
            return;
        };
        if let Some((binding, path, snapshot)) = self.upload_link(serial, relay) {
            self.upload_sampler.prime(binding, path, snapshot);
        }
    }

    fn upload_report(&mut self, serial: u64, report: StreamReport) {
        let mut current = None;
        for relay in [false, true] {
            let Some((binding, _, snapshot)) = self.upload_link(serial, relay) else {
                continue;
            };
            if !snapshot.paused && binding.generation == report.generation {
                // The existing wire has no stream identity beyond generation.
                // During an ambiguous overlap, neither source earns confidence.
                if current.is_some() {
                    return;
                }
                current = Some(binding);
            }
        }
        if let Some(binding) = current {
            self.upload_sampler
                .feedback(binding, report, Instant::now());
        }
    }

    /// What forwarding a large voice call takes of the upload now, before
    /// any share's children (P-VOICE-FORWARDERS section 3.12).
    pub(super) fn voice_upload_bps(&self) -> u64 {
        self.publisher.voice.upload_bps()
    }

    /// What forwarding a large voice call sends over relays now, before any
    /// share's relayed children.
    pub(super) fn voice_relay_bps(&self) -> u64 {
        self.publisher.voice.relay_bps()
    }

    pub(super) fn own_video_reserved_bps(&self) -> u64 {
        let Some(sharer) = self.sharer.as_ref() else {
            return 0;
        };
        let fed = sharer
            .tree
            .root_children()
            .into_iter()
            .filter(|peer| {
                self.link_of(*peer)
                    .and_then(|link| link.share_sender.as_ref())
                    .is_some_and(|sender| !sender.is_paused())
            })
            .count();
        u64::from(sharer.rate.bitrate_bps()).saturating_mul(u64::try_from(fed).unwrap_or(u64::MAX))
    }

    pub(super) fn relay_video_reserved_bps(&self) -> u64 {
        let Some(viewer) = self.viewer.as_ref() else {
            return 0;
        };
        let fed = self
            .links
            .values()
            .filter(|link| {
                viewer.upload_generation_for_child(link.peer.peer).is_some()
                    && link
                        .relay_sender
                        .as_ref()
                        .is_some_and(|sender| !sender.is_paused())
            })
            .count();
        viewer
            .upload_bitrate_bps()
            .unwrap_or(0)
            .saturating_mul(u64::try_from(fed).unwrap_or(u64::MAX))
    }

    fn upload_tick(&mut self) {
        if !self.publisher.is_current() {
            return;
        }
        let now = Instant::now();
        let mut links = Vec::new();
        for serial in self.links.keys().copied() {
            for relay in [false, true] {
                if let Some(link) = self.upload_link(serial, relay) {
                    links.push(link);
                }
            }
        }
        let window = self.upload_sampler.sample(links, now);
        if self.upload.record(window, now) {
            self.relay.upload_estimate_bps = self.upload.admission_bps();
            self.publisher.learn_upload(self.upload.admission_bps());
        }
        self.reconsider_upload_room();
    }

    /// The one-second check, while this device shares or watches.
    fn tick(&mut self) {
        self.metadata_dirty = true;
        self.upload_tick();
        self.sharer_tick();
        self.viewer_tick();
        self.each_camera(Self::viewer_tick);
    }

    fn handle_control(&mut self, serial: u64, control: LinkControl) {
        self.metadata_dirty |= match &control {
            LinkControl::VideoKey(_) => false,
            LinkControl::Stream(control) => !matches!(
                control,
                StreamControl::Report { .. }
                    | StreamControl::KeyframeRequest { .. }
                    | StreamControl::CatchingUp { .. }
                    | StreamControl::Progress { .. }
                    | StreamControl::Serving { .. }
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
        if control.track().is_some_and(|track| !track.is_known()) {
            return;
        }
        match control {
            StreamControl::Info { track, info } => {
                if !self.stream_allowed(from) {
                    return;
                }
                self.announced.insert(from, (track, info.clone()));
                self.for_viewers(from, |hub| hub.viewer_info(from, track, info.clone()));
            }
            StreamControl::Ended { track, generation } => {
                if self.announced.get(&from).is_some_and(|(held_track, info)| {
                    *held_track == track && info.generation == generation
                }) {
                    self.announced.remove(&from);
                }
                self.for_viewers(from, |hub| hub.viewer_ended(from, track, generation));
            }
            StreamControl::Subscribe { track, request } => {
                let _ = track;
                self.sharer_watch(from, request);
            }
            StreamControl::Unsubscribe { track } => {
                let _ = track;
                self.sharer_stop(from);
            }
            StreamControl::KeyframeRequest {
                track,
                generation,
                encoding,
            } => {
                let _ = track;
                self.sharer_keyframe_request(generation, encoding);
            }
            StreamControl::Report { track, report } => {
                let _ = track;
                self.upload_report(serial, report.clone());
                // Root's existing quality aggregation remains exactly once.
                self.sharer_report(from, report);
            }
            StreamControl::Capacity { track, capacity } => {
                let _ = track;
                self.sharer_capacity(from, capacity);
            }
            StreamControl::Reparent { track, reparent } => {
                let _ = track;
                self.sharer_reparent(from, reparent);
            }
            StreamControl::Child { track, child } => {
                // From the sharer to a relaying viewer, or from a relaying
                // viewer that refuses a child back to the sharer.
                if self
                    .sharer
                    .as_ref()
                    .is_some_and(|sharer| sharer.generation == child.generation)
                {
                    self.sharer_child_refused(from, child);
                } else {
                    self.for_viewers(from, |hub| hub.viewer_child(from, track, child));
                }
            }
            StreamControl::Refused { track, reason } => {
                self.for_viewers(from, |hub| hub.viewer_refused(from, track, reason));
            }
            StreamControl::Parent { track, parent } => {
                self.for_viewers(from, |hub| hub.viewer_parent(from, track, parent));
            }
            StreamControl::CatchingUp {
                track,
                generation,
                encoding,
            } => {
                self.for_viewers(from, |hub| {
                    hub.viewer_catching_up(track, generation, encoding)
                });
            }
            StreamControl::Progress { track, progress } => {
                self.for_viewers(from, |hub| hub.viewer_progress(from, track, progress));
            }
            StreamControl::Serving { track, serving } => {
                self.for_viewers(from, |hub| hub.viewer_serving(from, track, serving.clone()));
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

    /// Hands a control from `from` to the screen watch, then to its camera watch.
    fn for_viewers(&mut self, from: StreamPeer, action: impl Fn(&mut Self)) {
        action(self);
        self.camera_from(from, &action);
    }

    fn stop_disallowed_watch(&mut self) {
        if self
            .viewer
            .as_ref()
            .is_some_and(|viewer| !self.stream_allowed(viewer.sharer))
        {
            let _ = self.stop_watch(WatchEnd::Unavailable);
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
                    super::receiver::deliver(serial, header, plaintext, &self.inbound);
                }
            }
            Err(error) => {
                super::log::key_grant_refused(&super::log::short_peer(peer));
                tracing::debug!(?error, "screen share: a video key grant was refused");
            }
        }
    }

    /// The call is over for this device: its share and watch end.
    fn end(&mut self, share: ShareEnd, watch: WatchEnd) {
        super::log::call_end("media", &self.scope.key.log_id());
        let _ = self.stop_share(share);
        let _ = self.stop_watches(watch);
        self.links.clear();
        self.peers.clear();
        self.announced.clear();
        self.follow_stream_audio();
    }

    /// The sound output follows the stream this hub watches now.
    fn follow_stream_audio(&self) {
        self.stream_audio.follow(
            self.publisher.id,
            self.publisher.is_current(),
            self.watched_stream(),
        );
    }

    fn publish(&mut self) -> bool {
        if !std::mem::replace(&mut self.metadata_dirty, false) {
            return false;
        }
        let live = self.sharer.as_ref().map(|sharer| LiveShare {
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
        });
        let streams = self
            .announced
            .iter()
            .map(|(sharer, (track, info))| AnnouncedStream {
                sharer: *sharer,
                track: *track,
                info: info.clone(),
            })
            .collect();
        self.publisher.publish(
            ScreenShareState {
                live,
                watching: self.viewer.as_ref().map(|viewer| viewer.sharer),
                streams,
            },
            self.viewer_link_wants(),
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
