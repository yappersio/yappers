use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_audio::FRAME_SAMPLES_PER_CHANNEL;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const MEDIA_QUEUE_FRAMES: usize = 8;

pub struct AudioCaptureFrame {
    pcm: Vec<i16>,
    capture_timestamp_us: u64,
    discontinuous: bool,
}

impl AudioCaptureFrame {
    pub fn new(pcm: Vec<i16>, capture_timestamp_us: u64) -> Result<Self, AudioCaptureFrameError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(AudioCaptureFrameError::SampleCount(pcm.len()));
        }
        if capture_timestamp_us == 0 {
            return Err(AudioCaptureFrameError::ZeroTimestamp);
        }
        Ok(Self {
            pcm,
            capture_timestamp_us,
            discontinuous: false,
        })
    }

    #[must_use]
    pub const fn with_discontinuity(mut self) -> Self {
        self.discontinuous = true;
        self
    }

    pub(crate) fn into_parts(self) -> (Vec<i16>, u64, bool) {
        (self.pcm, self.capture_timestamp_us, self.discontinuous)
    }
}

impl std::fmt::Debug for AudioCaptureFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AudioCaptureFrame")
            .field("samples", &self.pcm.len())
            .field("capture_timestamp_us", &self.capture_timestamp_us)
            .field("discontinuous", &self.discontinuous)
            .finish()
    }
}

/// One 20 ms frame of the voice session's playback mix, numbered in play
/// order.
pub struct AudioPlayoutFrame {
    sequence: u64,
    pcm: Vec<i16>,
}

impl AudioPlayoutFrame {
    pub(crate) fn new(sequence: u64, pcm: Vec<i16>) -> Self {
        Self { sequence, pcm }
    }

    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }
}

impl std::fmt::Debug for AudioPlayoutFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AudioPlayoutFrame")
            .field("sequence", &self.sequence)
            .field("samples", &self.pcm.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum MediaQueuePush {
    Queued,
    DroppedStale,
    IgnoredMuted,
}

pub struct LiveAudioMediaHandle {
    capture: Arc<BoundedQueue<AudioCaptureFrame>>,
    playout: Arc<BoundedQueue<AudioPlayoutFrame>>,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    transmit_gate: Arc<Mutex<()>>,
    stop: CancellationToken,
}

pub struct LiveAudioMediaIo {
    capture: Arc<BoundedQueue<AudioCaptureFrame>>,
    playout: Arc<BoundedQueue<AudioPlayoutFrame>>,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    transmit_gate: Arc<Mutex<()>>,
    stop: CancellationToken,
}

/// Builds the paired capture/playout handle and consumer for one voice
/// session.
#[must_use]
pub fn live_audio_media_channel() -> (LiveAudioMediaHandle, LiveAudioMediaIo) {
    let capture = Arc::new(BoundedQueue::new(MEDIA_QUEUE_FRAMES));
    let playout = Arc::new(BoundedQueue::new(MEDIA_QUEUE_FRAMES));
    let muted = Arc::new(AtomicBool::new(false));
    let deafened = Arc::new(AtomicBool::new(false));
    let transmit_gate = Arc::new(Mutex::new(()));
    let stop = CancellationToken::new();
    (
        LiveAudioMediaHandle {
            capture: Arc::clone(&capture),
            playout: Arc::clone(&playout),
            muted: Arc::clone(&muted),
            deafened: Arc::clone(&deafened),
            transmit_gate: Arc::clone(&transmit_gate),
            stop: stop.clone(),
        },
        LiveAudioMediaIo {
            capture,
            playout,
            muted,
            deafened,
            transmit_gate,
            stop,
        },
    )
}

impl LiveAudioMediaHandle {
    pub fn submit_capture(&self, frame: AudioCaptureFrame) -> MediaQueuePush {
        let _gate = self
            .transmit_gate
            .lock()
            .expect("live-audio transmit gate poisoned");
        if self.muted.load(Ordering::Acquire) || self.stop.is_cancelled() {
            return MediaQueuePush::IgnoredMuted;
        }
        self.capture.push(frame)
    }

    pub fn set_muted(&self, muted: bool) {
        let _gate = self
            .transmit_gate
            .lock()
            .expect("live-audio transmit gate poisoned");
        self.muted.store(muted, Ordering::Release);
        if muted {
            self.capture.clear();
        }
    }

    #[must_use]
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    /// Deafened, nothing received is played; sending still follows mute.
    pub fn set_deafened(&self, deafened: bool) {
        self.deafened.store(deafened, Ordering::Release);
        if deafened {
            self.playout.clear();
        }
    }

    #[must_use]
    pub fn is_deafened(&self) -> bool {
        self.deafened.load(Ordering::Acquire)
    }

    pub async fn next_playout(&self) -> Option<AudioPlayoutFrame> {
        tokio::select! {
            biased;
            _ = self.stop.cancelled() => None,
            frame = self.playout.pop_oldest_wait() => Some(frame),
        }
    }

    pub fn try_next_playout(&self) -> Option<AudioPlayoutFrame> {
        self.playout.pop_oldest()
    }

    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stop.is_cancelled()
    }

    pub fn stop(&self) {
        let _gate = self
            .transmit_gate
            .lock()
            .expect("live-audio transmit gate poisoned");
        self.stop.cancel();
    }
}

impl Drop for LiveAudioMediaHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl LiveAudioMediaIo {
    pub(crate) async fn next_capture(&self) -> (AudioCaptureFrame, bool) {
        self.capture.pop_latest_wait().await
    }

    pub(crate) fn push_playout(&self, frame: AudioPlayoutFrame) -> MediaQueuePush {
        self.playout.push(frame)
    }

    pub(crate) fn clear_capture(&self) {
        self.capture.clear();
    }

    pub(crate) fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    pub(crate) fn is_deafened(&self) -> bool {
        self.deafened.load(Ordering::Acquire)
    }

    pub(crate) fn stop_token(&self) -> &CancellationToken {
        &self.stop
    }

    pub(crate) fn transmit_permit(&self) -> Option<MutexGuard<'_, ()>> {
        let guard = self
            .transmit_gate
            .lock()
            .expect("live-audio transmit gate poisoned");
        if self.muted.load(Ordering::Acquire) || self.stop.is_cancelled() {
            None
        } else {
            Some(guard)
        }
    }
}

impl Drop for LiveAudioMediaIo {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

struct BoundedQueue<T> {
    capacity: usize,
    entries: Mutex<VecDeque<T>>,
    notify: Notify,
}

impl<T> BoundedQueue<T> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Mutex::new(VecDeque::with_capacity(capacity)),
            notify: Notify::new(),
        }
    }

    fn push(&self, value: T) -> MediaQueuePush {
        let mut entries = self.entries.lock().expect("media queue lock poisoned");
        let outcome = if entries.len() == self.capacity {
            entries.pop_front();
            MediaQueuePush::DroppedStale
        } else {
            MediaQueuePush::Queued
        };
        entries.push_back(value);
        drop(entries);
        self.notify.notify_one();
        outcome
    }

    fn clear(&self) {
        self.entries
            .lock()
            .expect("media queue lock poisoned")
            .clear();
    }

    async fn pop_oldest_wait(&self) -> T {
        loop {
            let notified = self.notify.notified();
            if let Some(value) = self
                .entries
                .lock()
                .expect("media queue lock poisoned")
                .pop_front()
            {
                return value;
            }
            notified.await;
        }
    }

    fn pop_oldest(&self) -> Option<T> {
        self.entries
            .lock()
            .expect("media queue lock poisoned")
            .pop_front()
    }

    async fn pop_latest_wait(&self) -> (T, bool) {
        loop {
            let notified = self.notify.notified();
            let latest = {
                let mut entries = self.entries.lock().expect("media queue lock poisoned");
                entries.pop_back().map(|value| {
                    let dropped_stale = !entries.is_empty();
                    entries.clear();
                    (value, dropped_stale)
                })
            };
            if let Some((value, dropped_stale)) = latest {
                return (value, dropped_stale);
            }
            notified.await;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AudioCaptureFrameError {
    #[error("live-audio capture frame has {0} samples instead of 960")]
    SampleCount(usize),
    #[error("live-audio capture timestamp cannot be zero")]
    ZeroTimestamp,
}

#[cfg(test)]
mod tests;
