//! Sending one share's frames on one link (`docs/design/screen-share.md`,
//! "Loss and lateness"), as the sharer does to its children and a relaying
//! viewer to its own.
//!
//! The link's queue holds at most its bound -- half a second of the
//! stream's bitrate or two keyframes, whichever is more, set by the hub with
//! each frame -- and a frame that does not fit skips the link to the next
//! keyframe: the queue empties and every frame up to a keyframe is dropped,
//! and the hub asks for one and tells the receiver it is catching up. A
//! keyframe supersedes whatever still waits. A new link, and a paused one
//! that resumes, starts at a keyframe.
//!
//! The link's task seals each frame with the link's video key and sends it
//! on a stream of its own, a bounded number in flight. It resets a frame's
//! stream once a newer keyframe goes out after it, or once it is older than
//! a second. It rotates the link's key every 60 seconds, granting the new
//! one on the control stream before sealing with it.
//!
//! The share's sound has a lane of its own in the same queue: at most 200 ms
//! of it waits, the oldest giving way, and it goes out ahead of any video.
//! Neither a pause nor a skip to a keyframe touches it -- a hidden stage
//! still plays the sound -- and no keyframe resets a sound frame's stream;
//! one still going after half a second is reset, its moment gone.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use hub_core::video_media::{EncryptedVideoFrame, StreamControl};
use hub_net::voice_link::write_video_frame;
use tokio::{
    sync::{Notify, mpsc},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior, interval_at, sleep_until},
};
use tokio_util::sync::CancellationToken;

use super::{
    carrier::StreamCarrier,
    frame::ShareFrame,
    keys::{KEY_SWITCH_DELAY, VideoSealer},
};
use crate::audio_runtime::runtime_time_ms;

/// Video frames of one link in flight at once, well inside the peer's
/// stream limit.
const MAX_IN_FLIGHT: usize = 16;
/// Sound frames of one link in flight at once; with the video's, still
/// inside the peer's stream limit.
const MAX_SOUND_IN_FLIGHT: usize = 8;
/// A frame's stream still going after this long is reset.
const FRAME_STREAM_MAX_AGE: Duration = Duration::from_secs(1);
/// A sound frame's stream still going after this long is reset.
const SOUND_STREAM_MAX_AGE: Duration = Duration::from_millis(500);
/// Sound frames of one link waiting, at most: 200 ms.
const SOUND_QUEUE_FRAMES: usize = 10;
/// How often the link's video key rotates.
const KEY_ROTATION: Duration = Duration::from_secs(60);

/// What became of one frame handed to a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pushed {
    Queued,
    Dropped,
    /// It did not fit: the link skips to the next keyframe from here on.
    StartedSkipping,
}

/// One link's sending state (see the module doc): its queue and its task.
pub(super) struct LinkSender {
    queue: Arc<SendQueue>,
    task: JoinHandle<()>,
}

struct SendQueue {
    state: Mutex<QueueState>,
    wake: Notify,
}

struct QueueState {
    frames: VecDeque<Arc<ShareFrame>>,
    /// The share's sound, apart from the video.
    sound: VecDeque<Arc<ShareFrame>>,
    bytes: usize,
    bound: usize,
    skipping: bool,
    paused: bool,
    closed: bool,
    /// Frames dropped since the last check.
    dropped: u32,
}

impl SendQueue {
    fn state(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LinkSender {
    /// Starts sending on `carrier` with `sealer`, whose grant went out
    /// already; the link's key epochs continue from `epochs`, and rotated
    /// keys are granted on `controls`.
    pub(super) fn spawn(
        carrier: Arc<dyn StreamCarrier>,
        sealer: VideoSealer,
        epochs: Arc<AtomicU32>,
        controls: mpsc::Sender<StreamControl>,
    ) -> Self {
        let queue = Arc::new(SendQueue {
            state: Mutex::new(QueueState {
                frames: VecDeque::new(),
                sound: VecDeque::with_capacity(SOUND_QUEUE_FRAMES),
                bytes: 0,
                bound: usize::MAX,
                skipping: true,
                paused: false,
                closed: false,
                dropped: 0,
            }),
            wake: Notify::new(),
        });
        let task = tokio::spawn(run(Arc::clone(&queue), carrier, sealer, epochs, controls));
        Self { queue, task }
    }

    /// Hands `frame` to the link, the queue bounded to `bound` bytes.
    pub(super) fn push(&self, frame: &Arc<ShareFrame>, bound: usize) -> Pushed {
        let pushed = {
            let mut state = self.queue.state();
            state.bound = bound;
            if state.closed {
                return Pushed::Dropped;
            }
            if state.paused {
                state.skipping = true;
                return Pushed::Dropped;
            }
            if frame.is_keyframe() {
                let superseded = u32::try_from(state.frames.len()).unwrap_or(u32::MAX);
                state.dropped = state.dropped.saturating_add(superseded);
                state.frames.clear();
                state.bytes = 0;
                state.skipping = false;
            } else if state.skipping {
                state.dropped = state.dropped.saturating_add(1);
                return Pushed::Dropped;
            }
            if !state.frames.is_empty() && state.bytes.saturating_add(frame.len()) > bound {
                let skipped = u32::try_from(state.frames.len() + 1).unwrap_or(u32::MAX);
                state.dropped = state.dropped.saturating_add(skipped);
                state.frames.clear();
                state.bytes = 0;
                state.skipping = true;
                Pushed::StartedSkipping
            } else {
                state.bytes = state.bytes.saturating_add(frame.len());
                state.frames.push_back(Arc::clone(frame));
                Pushed::Queued
            }
        };
        if pushed == Pushed::Queued {
            self.queue.wake.notify_one();
        }
        pushed
    }

    /// Hands a frame of the share's sound to the link; the oldest waiting
    /// gives way when the lane is full.
    pub(super) fn push_audio(&self, frame: &Arc<ShareFrame>) {
        {
            let mut state = self.queue.state();
            if state.closed {
                return;
            }
            if state.sound.len() == SOUND_QUEUE_FRAMES {
                state.sound.pop_front();
            }
            state.sound.push_back(Arc::clone(frame));
        }
        self.queue.wake.notify_one();
    }

    /// The numbers of the sound frames waiting, oldest first.
    #[cfg(test)]
    pub(super) fn sound_waiting(&self) -> Vec<u64> {
        self.queue
            .state()
            .sound
            .iter()
            .map(|frame| frame.sequence())
            .collect()
    }

    /// Pauses the link's video (its receiver's stage is hidden), or resumes
    /// it, from the next keyframe.
    pub(super) fn set_paused(&self, paused: bool) {
        let mut state = self.queue.state();
        state.paused = paused;
        state.frames.clear();
        state.bytes = 0;
        state.skipping = true;
    }

    pub(super) fn is_paused(&self) -> bool {
        self.queue.state().paused
    }

    /// Whether the link could not keep up since the last check: it dropped
    /// frames, or more than half its bound waits.
    pub(super) fn take_congested(&self) -> bool {
        let mut state = self.queue.state();
        let congested = state.dropped > 0 || state.bytes > state.bound / 2;
        state.dropped = 0;
        congested && !state.paused
    }
}

impl Drop for LinkSender {
    fn drop(&mut self) {
        {
            let mut state = self.queue.state();
            state.closed = true;
            state.frames.clear();
            state.sound.clear();
            state.bytes = 0;
        }
        self.queue.wake.notify_one();
        self.task.abort();
    }
}

/// The next frame to send -- sound first, while `sound` has room in flight,
/// then video, while `video` has -- or `None` once the link closed.
async fn next_frame(queue: &SendQueue, sound: bool, video: bool) -> Option<Arc<ShareFrame>> {
    loop {
        {
            let mut state = queue.state();
            if state.closed {
                return None;
            }
            if sound && let Some(frame) = state.sound.pop_front() {
                return Some(frame);
            }
            if video && let Some(frame) = state.frames.pop_front() {
                state.bytes = state.bytes.saturating_sub(frame.len());
                return Some(frame);
            }
        }
        queue.wake.notified().await;
    }
}

/// One frame's stream in flight.
struct Flight {
    started: Instant,
    /// A frame of the share's sound: no keyframe supersedes it, and its
    /// stream lives half as long.
    sound: bool,
    cancel: CancellationToken,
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
    controls: mpsc::Sender<StreamControl>,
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
                        if controls.try_send(StreamControl::KeyGrant(grant)).is_err() {
                            sealer.abort_rotation();
                        }
                    }
                    Err(error) => {
                        tracing::debug!(?error, "screen share: a video key did not rotate");
                    }
                }
            }
            Some(done) = writes.join_next(), if !writes.is_empty() => {
                if let Ok(flight) = done {
                    flights.remove(&flight);
                }
            }
            () = until(oldest) => {
                let now = Instant::now();
                flights.retain(|_, flight| {
                    let expired = now >= flight.deadline();
                    if expired {
                        flight.cancel.cancel();
                    }
                    !expired
                });
            }
            frame = next_frame(&queue, sound_room, video_room), if sound_room || video_room => {
                let Some(frame) = frame else {
                    break;
                };
                let sound = frame.origin.codec.is_stream_audio();
                if !sound && frame.is_keyframe() {
                    // Every older video frame is superseded.
                    flights.retain(|_, flight| {
                        if !flight.sound {
                            flight.cancel.cancel();
                        }
                        flight.sound
                    });
                }
                let sealed = match sealer.seal(&frame, Instant::now()) {
                    Ok(sealed) => sealed,
                    Err(error) => {
                        tracing::debug!(?error, "screen share: a frame did not seal");
                        continue;
                    }
                };
                let cancel = CancellationToken::new();
                let id = next_flight;
                next_flight = next_flight.wrapping_add(1);
                flights.insert(
                    id,
                    Flight {
                        started: Instant::now(),
                        sound,
                        cancel: cancel.clone(),
                    },
                );
                writes.spawn(send_one(Arc::clone(&carrier), sealed, cancel, id));
            }
        }
    }
    for flight in flights.values() {
        flight.cancel.cancel();
    }
    while writes.join_next().await.is_some() {}
}

/// Sends one sealed frame on a stream of its own; resets the stream when
/// `cancel` fires first. Returns `id`.
async fn send_one(
    carrier: Arc<dyn StreamCarrier>,
    frame: EncryptedVideoFrame,
    cancel: CancellationToken,
    id: u64,
) -> u64 {
    let opened = tokio::select! {
        biased;
        () = cancel.cancelled() => return id,
        opened = carrier.open_frame_stream() => opened,
    };
    let Ok(mut stream) = opened else {
        return id;
    };
    let cancelled = tokio::select! {
        biased;
        () = cancel.cancelled() => true,
        written = write_video_frame(&mut stream, &frame) => {
            if let Err(error) = written {
                tracing::debug!(?error, "screen share: a frame's stream failed");
            }
            false
        }
    };
    if cancelled {
        stream.reset();
    }
    id
}

/// Resolves at `deadline`, or never without one.
async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
