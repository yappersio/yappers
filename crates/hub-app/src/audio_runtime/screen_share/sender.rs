//! Sending every publication's frames on one link (`docs/design/screen-share.md`,
//! "Loss and lateness"): the link's mux owns one video key chain for the
//! direction and one bounded lane per publication it sends -- this device's
//! own camera or screen, or a publication it relays. The sharer and a
//! relaying viewer both hand frames to the mux.
//!
//! Each lane's queue holds at most its bound -- half a second of the
//! encoding's bitrate or two keyframes, whichever is more, set with each
//! frame -- and a frame that does not fit skips that lane to the next
//! keyframe: the lane empties and every frame up to a keyframe is dropped,
//! and the hub asks for one and tells the receiver it is catching up. A
//! keyframe supersedes whatever still waits before it in its lane. Inside a
//! lane an older frame always goes first, and a keyframe before the frames
//! it supersedes; across lanes the oldest queued frame goes first. A new
//! lane, and a paused one that resumes, starts at a keyframe.
//!
//! The mux's task seals each frame with the link's one video key and sends it
//! on a stream of its own, a bounded number in flight. It resets a frame's
//! stream once a newer keyframe of the same lane goes out after it, or once
//! it is older than a second. It rotates the link's key every 60 seconds,
//! granting the new one on the control stream before sealing with it.
//!
//! A screen's sound has a lane of its own in the same queue: at most 500 ms
//! of it waits, the oldest giving way, and it goes out ahead of any video,
//! on streams the link writes ahead of the video's. Neither a pause nor a
//! skip to a keyframe touches it -- a hidden stage still plays the sound --
//! and no keyframe resets a sound frame's stream; one still going after half
//! a second is reset, its moment gone.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use hub_core::{
    audio_media::SignedMediaKeyGrant,
    limits::VIDEO_FRAME_HEADER_BYTES,
    video_media::{EncryptedVideoFrame, StreamPeer, TrackKind},
};
use hub_net::voice_link::write_video_frame;
use tokio::{
    sync::{Notify, mpsc},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior, interval_at, sleep_until},
};
use tokio_util::sync::CancellationToken;

use super::{
    carrier::{FrameLane, StreamCarrier},
    frame::ShareFrame,
    keys::{KEY_SWITCH_DELAY, VideoSealer},
};
use crate::audio_runtime::runtime_time_ms;

/// Video frames of one link in flight at once, well inside the peer's
/// stream limit.
const MAX_IN_FLIGHT: usize = 16;
/// Sound frames of one link in flight at once: more than the 25 a stream's
/// half-second age allows, so only that age ever gives one up. With the
/// video's, well inside the peer's stream limit.
const MAX_SOUND_IN_FLIGHT: usize = 32;
/// A frame's stream still going after this long is reset.
const FRAME_STREAM_MAX_AGE: Duration = Duration::from_secs(1);
/// A sound frame's stream still going after this long is reset.
const SOUND_STREAM_MAX_AGE: Duration = Duration::from_millis(500);
/// Sound frames of one link waiting, at most: 500 ms, as long as a stalled
/// path's stream credit takes to come back.
const SOUND_QUEUE_FRAMES: usize = 25;
/// How often the link's video key rotates.
const KEY_ROTATION: Duration = Duration::from_secs(60);

/// Which publication one lane carries: this device's own track, or one it
/// relays from `sharer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LaneSource {
    Own(TrackKind),
    Relayed(StreamPeer, TrackKind),
}

/// One lane of a link: a publication and one of its encodings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LaneKey {
    pub(super) source: LaneSource,
    pub(super) encoding: u8,
}

impl LaneKey {
    pub(super) const fn own(track: TrackKind, encoding: u8) -> Self {
        Self {
            source: LaneSource::Own(track),
            encoding,
        }
    }

    pub(super) const fn relayed(sharer: StreamPeer, track: TrackKind, encoding: u8) -> Self {
        Self {
            source: LaneSource::Relayed(sharer, track),
            encoding,
        }
    }
}

/// What became of one frame handed to a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pushed {
    Queued,
    Dropped,
    /// It did not fit: the lane skips to the next keyframe from here on.
    StartedSkipping,
}

/// What a link's own lanes of one track say of its path since the last look,
/// the strongest last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LanePressure {
    #[default]
    Clear,
    /// A lane waits for its keyframe. It hands the path nothing meanwhile,
    /// so it tells neither that the path is full nor that it has room.
    Waiting,
    /// Frames did not fit, or more than half a lane's bound waits.
    Full,
}

/// One link's sending state (see the module doc): its lanes and its task.
pub(super) struct LinkMux {
    queue: Arc<SendQueue>,
    task: JoinHandle<()>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct UploadCounters {
    pub offered_bytes: u64,
    pub completed_bytes: u64,
    pub completed_frames: u64,
    pub failures: u64,
    pub congested_drops: u64,
    pub stalls: u64,
    pub local_errors: u64,
    pub intentional_retirements: u64,
}
impl UploadCounters {
    fn since(self, before: Self) -> Self {
        Self {
            offered_bytes: self.offered_bytes.saturating_sub(before.offered_bytes),
            completed_bytes: self.completed_bytes.saturating_sub(before.completed_bytes),
            completed_frames: self
                .completed_frames
                .saturating_sub(before.completed_frames),
            failures: self.failures.saturating_sub(before.failures),
            congested_drops: self.congested_drops.saturating_sub(before.congested_drops),
            stalls: self.stalls.saturating_sub(before.stalls),
            local_errors: self.local_errors.saturating_sub(before.local_errors),
            intentional_retirements: self
                .intentional_retirements
                .saturating_sub(before.intentional_retirements),
        }
    }
    pub(super) fn regressed(self, before: Self) -> bool {
        [
            self.offered_bytes,
            self.completed_bytes,
            self.completed_frames,
            self.failures,
            self.congested_drops,
            self.stalls,
            self.local_errors,
            self.intentional_retirements,
        ]
        .into_iter()
        .zip([
            before.offered_bytes,
            before.completed_bytes,
            before.completed_frames,
            before.failures,
            before.congested_drops,
            before.stalls,
            before.local_errors,
            before.intentional_retirements,
        ])
        .any(|(after, before)| after < before)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct UploadTransportCounters {
    pub sent_bytes: u64,
    pub lost_packets: u64,
}

#[derive(Clone, Debug)]
pub(super) struct UploadSnapshot {
    pub sender: Arc<()>,
    pub activity: Arc<()>,
    pub counters: UploadCounters,
    pub paused: bool,
    pub queued_bytes: usize,
    pub bound: usize,
    pub pending_video: u32,
    pub oldest_queued_age: Option<Duration>,
    /// Aggregate link counters, never a video ACK; None means unavailable.
    pub transport: Option<UploadTransportCounters>,
}

struct QueuedVideo {
    frame: Arc<ShareFrame>,
    at: Instant,
}

struct LaneState {
    /// The frames waiting, oldest sequence first.
    frames: BTreeMap<u64, QueuedVideo>,
    bytes: usize,
    bound: usize,
    skipping: bool,
    paused: bool,
    /// A keyframe took every older frame; an older one arriving later is
    /// dropped.
    last_keyframe: Option<u64>,
    /// Frames that did not fit since the last check. One turned back while
    /// the lane waits for a keyframe is not among them: it never met the
    /// path, and counting it took a share with a clean path down to half its
    /// frame rate for as long as the keyframe was missing.
    overflowed: u32,
}

impl LaneState {
    fn new() -> Self {
        Self {
            frames: BTreeMap::new(),
            bytes: 0,
            bound: usize::MAX,
            skipping: true,
            paused: false,
            last_keyframe: None,
            overflowed: 0,
        }
    }

    fn clear(&mut self) -> u32 {
        let dropped = u32::try_from(self.frames.len()).unwrap_or(u32::MAX);
        self.frames.clear();
        self.bytes = 0;
        dropped
    }
}

struct SendQueue {
    state: Mutex<QueueState>,
    wake: Notify,
    identity: Arc<()>,
}

struct QueueState {
    lanes: BTreeMap<LaneKey, LaneState>,
    /// The screens' sound, apart from the video and in arrival order.
    sound: VecDeque<(LaneKey, Arc<ShareFrame>)>,
    closed: bool,
    upload: UploadCounters,
    activity_start: UploadCounters,
    activity: Arc<()>,
    /// Frames in flight, by lane, added as they are sealed.
    pending: BTreeMap<LaneKey, u32>,
}

impl QueueState {
    /// Whether no lane on the link sends video now.
    fn all_paused(&self) -> bool {
        self.lanes.values().all(|lane| lane.paused)
    }
}

impl SendQueue {
    fn state(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LinkMux {
    /// Starts a link's mux with `sealer`, whose grant went out already; the
    /// link's key epochs continue from `epochs`, and rotated keys are granted
    /// on `video_keys`.
    pub(super) fn spawn(
        carrier: Arc<dyn StreamCarrier>,
        sealer: VideoSealer,
        epochs: Arc<AtomicU32>,
        video_keys: mpsc::Sender<SignedMediaKeyGrant>,
    ) -> Self {
        let queue = Arc::new(SendQueue {
            state: Mutex::new(QueueState {
                lanes: BTreeMap::new(),
                sound: VecDeque::with_capacity(SOUND_QUEUE_FRAMES),
                closed: false,
                upload: UploadCounters::default(),
                activity_start: UploadCounters::default(),
                activity: Arc::new(()),
                pending: BTreeMap::new(),
            }),
            wake: Notify::new(),
            identity: Arc::new(()),
        });
        let task = tokio::spawn(run(Arc::clone(&queue), carrier, sealer, epochs, video_keys));
        Self { queue, task }
    }

    /// Hands `frame` to `lane`, the queue bounded to `bound` bytes. A lane
    /// that was never started (or was stopped) takes nothing.
    pub(super) fn push(&self, lane: LaneKey, frame: &Arc<ShareFrame>, bound: usize) -> Pushed {
        let pushed = {
            let mut state = self.queue.state();
            if state.closed {
                return Pushed::Dropped;
            }
            let margin = frame.len();
            let (pushed, offered, retired, congested) = {
                let Some(lane_state) = state.lanes.get_mut(&lane) else {
                    return Pushed::Dropped;
                };
                lane_state.bound = bound;
                if lane_state.paused {
                    lane_state.skipping = true;
                    return Pushed::Dropped;
                }
                let offered = if frame.is_keyframe() || !lane_state.skipping {
                    margin
                } else {
                    0
                };
                let mut retired = 0;
                let mut congested = 0;
                let pushed = if frame.is_keyframe() {
                    retired = usize::try_from(lane_state.clear()).unwrap_or(usize::MAX);
                    lane_state.skipping = false;
                    lane_state.last_keyframe = Some(frame.sequence());
                    lane_state.bytes = margin;
                    lane_state.frames.insert(
                        frame.sequence(),
                        QueuedVideo {
                            frame: Arc::clone(frame),
                            at: Instant::now(),
                        },
                    );
                    Pushed::Queued
                } else if lane_state.skipping
                    || lane_state
                        .last_keyframe
                        .is_some_and(|keyframe| frame.sequence() <= keyframe)
                {
                    Pushed::Dropped
                } else if !lane_state.frames.is_empty()
                    && lane_state.bytes.saturating_add(margin) > bound
                {
                    congested = usize::try_from(lane_state.clear()).unwrap_or(usize::MAX) + 1;
                    lane_state.overflowed = lane_state
                        .overflowed
                        .saturating_add(u32::try_from(congested).unwrap_or(u32::MAX));
                    lane_state.skipping = true;
                    Pushed::StartedSkipping
                } else {
                    lane_state.bytes = lane_state.bytes.saturating_add(margin);
                    lane_state.frames.insert(
                        frame.sequence(),
                        QueuedVideo {
                            frame: Arc::clone(frame),
                            at: Instant::now(),
                        },
                    );
                    Pushed::Queued
                };
                (pushed, offered, retired, congested)
            };
            state.upload.offered_bytes = state
                .upload
                .offered_bytes
                .saturating_add(u64::try_from(offered).unwrap_or(u64::MAX));
            state.upload.intentional_retirements = state
                .upload
                .intentional_retirements
                .saturating_add(u64::try_from(retired).unwrap_or(u64::MAX));
            state.upload.congested_drops = state
                .upload
                .congested_drops
                .saturating_add(u64::try_from(congested).unwrap_or(u64::MAX));
            pushed
        };
        if pushed == Pushed::Queued {
            self.queue.wake.notify_one();
        }
        pushed
    }

    /// Hands a frame of a screen's sound to the link; the oldest waiting
    /// gives way when the lane is full. A lane that was never started (or
    /// was stopped) takes nothing.
    pub(super) fn push_audio(&self, lane: LaneKey, frame: &Arc<ShareFrame>) {
        {
            let mut state = self.queue.state();
            if state.closed || !state.lanes.contains_key(&lane) {
                return;
            }
            if state.sound.len() == SOUND_QUEUE_FRAMES {
                state.sound.pop_front();
            }
            state.sound.push_back((lane, Arc::clone(frame)));
        }
        self.queue.wake.notify_one();
    }

    /// Pauses one lane's video (its receiver's stage is hidden, or it asked
    /// for no video), or resumes it from the next keyframe.
    ///
    /// The link's upload accounting starts again only when the link as a
    /// whole pauses or resumes; another lane's writes keep counting.
    pub(super) fn set_paused(&self, lane: LaneKey, paused: bool) {
        let mut state = self.queue.state();
        let link_was_paused = state.all_paused();
        let lane_state = state.lanes.entry(lane).or_insert_with(LaneState::new);
        if lane_state.paused != paused || lane_state.skipping {
            lane_state.clear();
        }
        lane_state.paused = paused;
        lane_state.skipping = true;
        if state.all_paused() != link_was_paused {
            state.activity = Arc::new(());
            state.activity_start = state.upload;
            state.pending.clear();
        }
    }

    pub(super) fn is_paused(&self, lane: LaneKey) -> bool {
        self.queue
            .state()
            .lanes
            .get(&lane)
            .is_none_or(|state| state.paused)
    }

    /// Takes `lane` off the link; the mux is empty once no lane remains.
    pub(super) fn remove_lane(&self, lane: LaneKey) {
        let mut state = self.queue.state();
        state.lanes.remove(&lane);
        state.sound.retain(|(key, _)| *key != lane);
        state.pending.remove(&lane);
    }

    pub(super) fn is_empty(&self) -> bool {
        let state = self.queue.state();
        state.lanes.is_empty() && state.sound.is_empty()
    }

    /// Whether `lane` is on this link now.
    #[cfg(test)]
    pub(super) fn has_lane(&self, lane: LaneKey) -> bool {
        self.queue.state().lanes.contains_key(&lane)
    }

    pub(super) fn upload_snapshot(&self, now: Instant) -> UploadSnapshot {
        let state = self.queue.state();
        let queued_bytes = state.lanes.values().map(|lane| lane.bytes).sum::<usize>();
        // A lane that took no frame yet has no bound: the sum saturates.
        let bound = state
            .lanes
            .values()
            .map(|lane| lane.bound)
            .fold(0, usize::saturating_add);
        UploadSnapshot {
            sender: Arc::clone(&self.queue.identity),
            activity: Arc::clone(&state.activity),
            counters: state.upload.since(state.activity_start),
            paused: state.all_paused(),
            queued_bytes,
            bound,
            pending_video: state.pending.values().copied().sum(),
            oldest_queued_age: state
                .lanes
                .values()
                .filter_map(|lane| lane.frames.values().next())
                .filter_map(|frame| now.checked_duration_since(frame.at))
                .min(),
            transport: None,
        }
    }

    /// What the link's own lanes of `track` say of its path since the last
    /// call ([`LanePressure`]). A paused lane says nothing of it.
    pub(super) fn take_pressure(&self, track: TrackKind) -> LanePressure {
        let mut state = self.queue.state();
        let mut pressure = LanePressure::Clear;
        for (key, lane) in &mut state.lanes {
            if key.source != LaneSource::Own(track) {
                continue;
            }
            let overflowed = std::mem::take(&mut lane.overflowed) > 0;
            let says = if lane.paused {
                LanePressure::Clear
            } else if overflowed || lane.bytes > lane.bound / 2 {
                LanePressure::Full
            } else if lane.skipping {
                LanePressure::Waiting
            } else {
                LanePressure::Clear
            };
            pressure = pressure.max(says);
        }
        pressure
    }

    /// The sound frames waiting on `lane`, oldest first.
    #[cfg(test)]
    pub(super) fn sound_waiting(&self, lane: LaneKey) -> Vec<u64> {
        self.queue
            .state()
            .sound
            .iter()
            .filter(|(key, _)| *key == lane)
            .map(|(_, frame)| frame.sequence())
            .collect()
    }

    /// The video frames waiting on `lane`, oldest sequence first.
    #[cfg(test)]
    pub(super) fn video_waiting(&self, lane: LaneKey) -> Vec<u64> {
        self.queue
            .state()
            .lanes
            .get(&lane)
            .map(|state| state.frames.keys().copied().collect())
            .unwrap_or_default()
    }
}

impl Drop for LinkMux {
    fn drop(&mut self) {
        {
            let mut state = self.queue.state();
            state.closed = true;
            state.lanes.clear();
            state.sound.clear();
        }
        self.queue.wake.notify_one();
        self.task.abort();
    }
}

/// The next frame to send -- sound first, while `sound` has room in flight,
/// then the oldest queued video across lanes, while `video` has room -- or
/// `None` once the link closed.
async fn next_frame(
    queue: &SendQueue,
    sound: bool,
    video: bool,
) -> Option<(LaneKey, Arc<ShareFrame>, Arc<()>)> {
    loop {
        {
            let mut state = queue.state();
            if state.closed {
                return None;
            }
            if sound && let Some((lane, frame)) = state.sound.pop_front() {
                return Some((lane, frame, Arc::clone(&state.activity)));
            }
            if video {
                let next = state
                    .lanes
                    .iter()
                    .filter_map(|(lane, state)| {
                        state
                            .frames
                            .values()
                            .next()
                            .map(|queued| (queued.at, *lane, queued.frame.sequence()))
                    })
                    .min()
                    .map(|(_, lane, sequence)| (lane, sequence));
                if let Some((lane, sequence)) = next
                    && let Some(queued) = state
                        .lanes
                        .get_mut(&lane)
                        .and_then(|state| state.frames.remove(&sequence))
                {
                    if let Some(state) = state.lanes.get_mut(&lane) {
                        state.bytes = state.bytes.saturating_sub(queued.frame.len());
                    }
                    return Some((lane, queued.frame, Arc::clone(&state.activity)));
                }
            }
        }
        queue.wake.notified().await;
    }
}

/// One frame's stream in flight.
struct Flight {
    lane: LaneKey,
    started: Instant,
    /// A frame of a screen's sound: no keyframe supersedes it, and its
    /// stream lives half as long.
    sound: bool,
    cancel: CancellationToken,
    activity: Arc<()>,
}

#[derive(Clone)]
struct FlightIdentity {
    id: u64,
    lane: LaneKey,
    sound: bool,
    activity: Arc<()>,
}
enum WriteOutcome {
    Complete(u64),
    Failed,
    Cancelled,
}
struct FlightDone {
    identity: FlightIdentity,
    outcome: WriteOutcome,
}

impl Flight {
    fn deadline(&self) -> Instant {
        let age = if self.sound {
            SOUND_STREAM_MAX_AGE
        } else {
            FRAME_STREAM_MAX_AGE
        };
        self.started + age
    }
}

async fn run(
    queue: Arc<SendQueue>,
    carrier: Arc<dyn StreamCarrier>,
    mut sealer: VideoSealer,
    epochs: Arc<AtomicU32>,
    video_keys: mpsc::Sender<SignedMediaKeyGrant>,
) {
    let mut writes = JoinSet::new();
    let mut flights: BTreeMap<u64, Flight> = BTreeMap::new();
    let mut next_flight = 0_u64;
    let mut rotation = interval_at(Instant::now() + KEY_ROTATION, KEY_ROTATION);
    rotation.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        let oldest = flights.values().map(Flight::deadline).min();
        let sound_flying = flights.values().filter(|flight| flight.sound).count();
        let open = writes.len() < MAX_IN_FLIGHT + MAX_SOUND_IN_FLIGHT;
        let sound_room = open && sound_flying < MAX_SOUND_IN_FLIGHT;
        let video_room = open && flights.len() - sound_flying < MAX_IN_FLIGHT;
        tokio::select! {
            biased;
            _ = rotation.tick() => {
                let epoch = epochs.fetch_add(1, Ordering::Relaxed);
                let Ok(now_ms) = runtime_time_ms() else {
                    continue;
                };
                match sealer.rotate(epoch, now_ms, Instant::now() + KEY_SWITCH_DELAY) {
                    Ok(grant) => {
                        if video_keys.try_send(grant).is_err() {
                            sealer.abort_rotation();
                        }
                    }
                    Err(error) => {
                        tracing::debug!(?error, "screen share: a video key did not rotate");
                    }
                }
            }
            Some(done) = writes.join_next(), if !writes.is_empty() => {
                if let Ok(FlightDone { identity, outcome }) = done {
                    let removed = flights.remove(&identity.id).is_some();
                    let mut state = queue.state();
                    if !identity.sound && !Arc::ptr_eq(&identity.activity, &state.activity) {
                        continue;
                    }
                    if !identity.sound {
                        if removed
                            && let Some(pending) = state.pending.get_mut(&identity.lane)
                        {
                            *pending = pending.saturating_sub(1);
                        }
                        match outcome {
                            WriteOutcome::Complete(bytes) => {
                                state.upload.completed_bytes = state.upload.completed_bytes.saturating_add(bytes);
                                state.upload.completed_frames = state.upload.completed_frames.saturating_add(1);
                            }
                            WriteOutcome::Failed => state.upload.failures = state.upload.failures.saturating_add(1),
                            WriteOutcome::Cancelled => {},
                        }
                    }
                }
            }
            () = until(oldest) => {
                let now = Instant::now();
                flights.retain(|_, flight| {
                    let expired = now >= flight.deadline();
                    if expired {
                        let mut state = queue.state();
                        if !flight.sound && Arc::ptr_eq(&flight.activity, &state.activity) {
                            state.upload.stalls = state.upload.stalls.saturating_add(1);
                            if let Some(pending) = state.pending.get_mut(&flight.lane) {
                                *pending = pending.saturating_sub(1);
                            }
                        }
                        flight.cancel.cancel();
                    }
                    !expired
                });
            }
            frame = next_frame(&queue, sound_room, video_room), if sound_room || video_room => {
                let Some((lane, frame, activity)) = frame else {
                    break;
                };
                let sound = frame.origin.codec.is_stream_audio();
                if !sound && frame.is_keyframe() {
                    // Every older frame of this lane is superseded; another
                    // lane's flights are untouched.
                    flights.retain(|_, flight| {
                        if !flight.sound && flight.lane == lane {
                            let mut state = queue.state();
                            if Arc::ptr_eq(&flight.activity, &state.activity) {
                                state.upload.intentional_retirements = state.upload.intentional_retirements.saturating_add(1);
                                if let Some(pending) = state.pending.get_mut(&flight.lane) {
                                    *pending = pending.saturating_sub(1);
                                }
                            }
                            flight.cancel.cancel();
                        }
                        flight.sound || flight.lane != lane
                    });
                }
                let sealed = match sealer.seal(&frame, Instant::now()) {
                    Ok(sealed) => sealed,
                    Err(error) => {
                        if !sound {
                            let mut state = queue.state();
                            if Arc::ptr_eq(&activity, &state.activity) {
                                state.upload.local_errors = state.upload.local_errors.saturating_add(1);
                            }
                        }
                        tracing::debug!(?error, "screen share: a frame did not seal");
                        continue;
                    }
                };
                let cancel = CancellationToken::new();
                let id = next_flight;
                next_flight = next_flight.wrapping_add(1);
                if !sound {
                    let mut state = queue.state();
                    if Arc::ptr_eq(&activity, &state.activity) {
                        *state.pending.entry(lane).or_default() += 1;
                    }
                }
                flights.insert(
                    id,
                    Flight {
                        lane,
                        started: Instant::now(),
                        sound,
                        cancel: cancel.clone(),
                        activity: Arc::clone(&activity),
                    },
                );
                writes.spawn(send_one(Arc::clone(&carrier), sealed, cancel, FlightIdentity { id, lane, sound, activity }));
            }
        }
    }
    for flight in flights.values() {
        flight.cancel.cancel();
    }
    while writes.join_next().await.is_some() {}
}

/// Sends one sealed frame on a stream of its own; resets the stream when
/// `cancel` fires first. Completion is local write acceptance, never a video ACK.
async fn send_one(
    carrier: Arc<dyn StreamCarrier>,
    frame: EncryptedVideoFrame,
    cancel: CancellationToken,
    identity: FlightIdentity,
) -> FlightDone {
    let bytes = u64::try_from(VIDEO_FRAME_HEADER_BYTES.saturating_add(frame.ciphertext.len()))
        .unwrap_or(u64::MAX);
    let lane = if identity.sound {
        FrameLane::Sound
    } else if frame.header.track == TrackKind::CAMERA.code() {
        FrameLane::Camera
    } else {
        FrameLane::Video
    };
    let opened = tokio::select! {
        biased;
        () = cancel.cancelled() => return FlightDone { identity, outcome: WriteOutcome::Cancelled },
        opened = carrier.open_frame_stream(lane) => opened,
    };
    let Ok(mut stream) = opened else {
        return FlightDone {
            identity,
            outcome: WriteOutcome::Failed,
        };
    };
    if !identity.sound && frame.header.flags.is_keyframe() {
        stream.set_priority(lane.priority() + hub_net::voice_link::KEYFRAME_PRIORITY_RAISE);
    }
    let outcome = tokio::select! {
        biased;
        () = cancel.cancelled() => WriteOutcome::Cancelled,
        written = write_video_frame(&mut stream, &frame) => {
            if let Err(error) = written {
                tracing::debug!(?error, "screen share: a frame's stream failed");
                WriteOutcome::Failed
            } else {
                WriteOutcome::Complete(bytes)
            }
        }
    };
    if matches!(outcome, WriteOutcome::Cancelled) {
        stream.reset();
    }
    FlightDone { identity, outcome }
}

/// Resolves at `deadline`, or never without one.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hub_core::{
        ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId},
        video_media::{
            SignedVideoFrame, StreamPeer, TrackKind, VideoFrameFlags, VideoFrameOrigin,
            video_payload_digest,
        },
        wire::{AudioCodecProfile, Ed25519Signature, WireVersion},
    };
    use hub_crypto::{DeviceKeyBundle, OsEntropy};
    use tokio::sync::mpsc;
    use tokio::time::Instant;

    use super::{LaneKey, LanePressure, LinkMux, Pushed};
    use crate::audio_runtime::screen_share::{
        carrier::{CarrierError, CarrierFuture, CarrierPeer, FrameLane, StreamCarrier},
        frame::ShareFrame,
        keys::{LinkKeys, VideoSealer},
    };
    use hub_net::{
        ScopedRecvStream,
        voice_link::{VideoSendStream, VoiceLinkStats},
    };

    struct NeverOpens;

    impl StreamCarrier for NeverOpens {
        fn peer(&self) -> CarrierPeer {
            CarrierPeer {
                peer: StreamPeer {
                    account_id: AccountId::from_bytes([1; 32]),
                    device_id: DeviceId::from_bytes([2; 32]),
                },
                device_generation: 1,
                signing_public_key: DeviceKeyBundle::generate(1, &mut OsEntropy)
                    .unwrap()
                    .signing_key()
                    .public_key(),
                encryption_public_key: DeviceKeyBundle::generate(1, &mut OsEntropy)
                    .unwrap()
                    .encryption_key()
                    .public_key(),
            }
        }
        fn video_session_id(&self) -> AudioSessionId {
            AudioSessionId::from_bytes([3; 16])
        }
        fn send_control(
            &self,
            _control: hub_core::video_media::StreamControl,
        ) -> CarrierFuture<'_, Result<(), CarrierError>> {
            Box::pin(async { Ok(()) })
        }
        fn send_video_key(
            &self,
            _grant: hub_core::audio_media::SignedMediaKeyGrant,
        ) -> CarrierFuture<'_, Result<(), CarrierError>> {
            Box::pin(async { Ok(()) })
        }
        fn open_frame_stream(
            &self,
            _lane: FrameLane,
        ) -> CarrierFuture<'_, Result<VideoSendStream, CarrierError>> {
            Box::pin(std::future::pending())
        }
        fn accept_frame_stream(&self) -> CarrierFuture<'_, Result<ScopedRecvStream, CarrierError>> {
            Box::pin(std::future::pending())
        }
        fn stats(&self) -> VoiceLinkStats {
            VoiceLinkStats {
                path: hub_net::HubTransportPath::Direct,
                rtt: None,
                congestion_window_bytes: None,
                lost_packets: 0,
                sent_bytes: 0,
            }
        }
    }

    fn frame(sequence: u64, keyframe: bool) -> Arc<ShareFrame> {
        let payload = vec![0x42; 64];
        let origin = VideoFrameOrigin {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([4; 32]),
            channel_id: RoomChannelId::from_bytes([5; 32]),
            sharer_device_id: DeviceId::from_bytes([6; 32]),
            generation: 7,
            track: TrackKind::SCREEN,
            encoding: 0,
            temporal: 0,
            sequence,
            depends_on: if keyframe {
                sequence
            } else {
                sequence.saturating_sub(1)
            },
            capture_timestamp_us: sequence,
            capture_unix_us: 1,
            flags: if keyframe {
                VideoFrameFlags::KEYFRAME
            } else {
                VideoFrameFlags::NONE
            },
            codec: AudioCodecProfile::H264_ANNEXB,
            payload_digest: video_payload_digest(&payload),
        };
        let signed = SignedVideoFrame {
            origin,
            signature: Ed25519Signature::from_bytes([9; 64]),
            payload,
        };
        Arc::new(ShareFrame::parse(signed.encode().unwrap()).unwrap())
    }

    fn mux() -> LinkMux {
        let local = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let peer = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let keys = LinkKeys {
            local_device: Arc::new(local),
            local_account_id: AccountId::from_bytes([1; 32]),
            peer: CarrierPeer {
                peer: StreamPeer {
                    account_id: AccountId::from_bytes([2; 32]),
                    device_id: peer.device_id(),
                },
                device_generation: peer.generation(),
                signing_public_key: peer.signing_key().public_key(),
                encryption_public_key: peer.encryption_key().public_key(),
            },
            session_id: AudioSessionId::from_bytes([3; 16]),
            room_id: RoomId::from_bytes([4; 32]),
            channel_id: RoomChannelId::from_bytes([5; 32]),
        };
        let (sealer, _grant) =
            VideoSealer::new(keys, 1, crate::audio_runtime::runtime_time_ms().unwrap()).unwrap();
        let (controls, _) = mpsc::channel(8);
        LinkMux::spawn(
            Arc::new(NeverOpens),
            sealer,
            Arc::new(std::sync::atomic::AtomicU32::new(2)),
            controls,
        )
    }

    /// MD-03: inside a lane an older frame outranks a newer one, and a
    /// keyframe outranks the frames before it.
    #[tokio::test]
    async fn older_frames_and_keyframes_lead_their_lane() {
        let mux = mux();
        let lane = LaneKey::own(TrackKind::SCREEN, 0);
        mux.set_paused(lane, false);
        assert_eq!(mux.push(lane, &frame(0, true), 1 << 20), Pushed::Queued);
        for sequence in [3, 1, 2] {
            assert_eq!(
                mux.push(lane, &frame(sequence, false), 1 << 20),
                Pushed::Queued
            );
        }
        assert_eq!(mux.video_waiting(lane), [0, 1, 2, 3]);
        assert_eq!(mux.push(lane, &frame(5, true), 1 << 20), Pushed::Queued);
        assert_eq!(mux.video_waiting(lane), [5]);
        assert_eq!(mux.push(lane, &frame(4, false), 1 << 20), Pushed::Dropped);
        let _ = Instant::now();
    }

    /// Only what met the path tells of it: a lane that did not fit is full,
    /// and one that waits for its keyframe, however much it turns back, says
    /// nothing.
    #[tokio::test]
    async fn a_lane_that_waits_for_a_keyframe_tells_nothing_of_its_path() {
        let mux = mux();
        let track = TrackKind::SCREEN;
        let lane = LaneKey::own(track, 0);
        mux.set_paused(lane, false);
        // Room for four frames, whose encoded sizes differ by a few bytes.
        let bound = frame(4, false).len() * 4 + 64;
        // A viewer just joined.
        assert_eq!(mux.push(lane, &frame(0, false), bound), Pushed::Dropped);
        assert_eq!(mux.take_pressure(track), LanePressure::Waiting);
        assert_eq!(mux.push(lane, &frame(1, true), bound), Pushed::Queued);
        assert_eq!(mux.take_pressure(track), LanePressure::Clear);
        for sequence in 2..=4 {
            assert_eq!(
                mux.push(lane, &frame(sequence, false), bound),
                Pushed::Queued
            );
        }
        assert_eq!(mux.take_pressure(track), LanePressure::Full, "half full");
        assert_eq!(
            mux.push(lane, &frame(5, false), bound),
            Pushed::StartedSkipping
        );
        assert_eq!(mux.take_pressure(track), LanePressure::Full, "overflowed");
        for sequence in 6..40 {
            assert_eq!(
                mux.push(lane, &frame(sequence, false), bound),
                Pushed::Dropped
            );
        }
        assert_eq!(mux.take_pressure(track), LanePressure::Waiting);
        assert_eq!(mux.push(lane, &frame(40, true), bound), Pushed::Queued);
        assert_eq!(mux.take_pressure(track), LanePressure::Clear);
        mux.set_paused(lane, true);
        assert_eq!(mux.take_pressure(track), LanePressure::Clear);
    }

    /// A lane exists only once it was started: a frame for any other is
    /// dropped and leaves no lane behind.
    #[tokio::test]
    async fn a_frame_for_a_lane_never_started_is_dropped_and_makes_no_lane() {
        let mux = mux();
        let lane = LaneKey::own(TrackKind::SCREEN, 0);
        assert_eq!(mux.push(lane, &frame(0, true), 1 << 20), Pushed::Dropped);
        mux.push_audio(lane, &frame(1, false));
        assert!(!mux.has_lane(lane));
        assert!(mux.sound_waiting(lane).is_empty());
        assert!(mux.is_empty());
    }

    /// Starting or pausing one lane leaves the link's upload accounting alone
    /// while another lane keeps sending; it starts again only when the whole
    /// link pauses or resumes.
    #[tokio::test]
    async fn one_lanes_pause_keeps_the_links_upload_accounting() {
        let mux = mux();
        let screen = LaneKey::own(TrackKind::SCREEN, 0);
        let camera = LaneKey::own(TrackKind::CAMERA, 0);
        mux.set_paused(screen, false);
        let active = mux.upload_snapshot(Instant::now()).activity;
        mux.set_paused(camera, false);
        mux.set_paused(screen, false);
        mux.set_paused(camera, true);
        let after = mux.upload_snapshot(Instant::now());
        assert!(Arc::ptr_eq(&active, &after.activity));
        assert!(!after.paused);
        mux.set_paused(screen, true);
        let paused = mux.upload_snapshot(Instant::now());
        assert!(paused.paused);
        assert!(!Arc::ptr_eq(&active, &paused.activity));
    }
}
