use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_audio::{
    AudioChannels, FRAME_SAMPLES_PER_CHANNEL, OpusFrameAssembler, PROCESSING_BLOCK_SAMPLES,
    PlayoutSource, SAMPLE_RATE_HZ, VoiceProcessingConfig, VoiceProcessingError, VoiceProcessor,
    pcm16_to_float,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const MEDIA_QUEUE_FRAMES: usize = 8;
/// Bounded FIFO of pending 10 ms render-reference blocks, fed from playout
/// and drained by capture processing's echo-cancellation reference. Sized
/// generously relative to [`MEDIA_QUEUE_FRAMES`] (in 10 ms blocks rather
/// than 20 ms frames) since render and capture are only loosely paced
/// against each other.
const RENDER_FIFO_BLOCKS: usize = 2 * MEDIA_QUEUE_FRAMES;

/// Echo cancellation, noise suppression, AGC2 and high-pass processing for
/// one live-audio call's capture path, plus the 10 ms render-reference
/// blocks it needs before each capture block ([`VoiceProcessor`] requires
/// the far-end reference to be pushed first). [`LiveAudioMediaIo`] holds
/// this behind a [`Mutex`] purely so its own methods can keep taking
/// `&self` (every branch of the live-audio session's `tokio::select!`
/// borrows `media` at once); only one task ever calls in, so the lock is
/// always immediately available.
struct CaptureProcessingPipeline {
    processor: VoiceProcessor,
    assembler: OpusFrameAssembler,
    render_fifo: VecDeque<[f32; PROCESSING_BLOCK_SAMPLES]>,
}

impl CaptureProcessingPipeline {
    fn new() -> Result<Self, VoiceProcessingError> {
        Ok(Self {
            processor: VoiceProcessor::new(
                VoiceProcessingConfig::default(),
                SAMPLE_RATE_HZ,
                AudioChannels::Mono,
            )?,
            assembler: OpusFrameAssembler::new(),
            render_fifo: VecDeque::with_capacity(RENDER_FIFO_BLOCKS),
        })
    }

    /// Queues the mixed playback about to reach the speaker as future
    /// render-reference blocks. `pcm` must be one 20 ms frame; anything
    /// else is ignored rather than treated as a processing failure, since a
    /// malformed playout frame is a decoder problem, not a capture one.
    fn feed_render(&mut self, pcm: &[i16]) {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return;
        }
        for half in pcm.chunks_exact(PROCESSING_BLOCK_SAMPLES) {
            if self.render_fifo.len() == RENDER_FIFO_BLOCKS {
                self.render_fifo.pop_front();
            }
            self.render_fifo.push_back(to_float_block(half));
        }
    }

    fn next_render_block(&mut self) -> [f32; PROCESSING_BLOCK_SAMPLES] {
        self.render_fifo
            .pop_front()
            .unwrap_or([0.0; PROCESSING_BLOCK_SAMPLES])
    }

    /// Processes one 20 ms capture frame: splits it into its two 10 ms
    /// blocks, feeds the matching render reference ahead of each, runs
    /// [`VoiceProcessor`], and reassembles the processed halves into one
    /// 20 ms PCM frame via [`OpusFrameAssembler`].
    fn process(&mut self, pcm: &[i16]) -> Result<Vec<i16>, VoiceProcessingError> {
        if pcm.len() != FRAME_SAMPLES_PER_CHANNEL {
            return Err(VoiceProcessingError::BlockLength {
                expected: FRAME_SAMPLES_PER_CHANNEL,
                actual: pcm.len(),
            });
        }
        let _ = self.process_one_block(&pcm[..PROCESSING_BLOCK_SAMPLES])?;
        let frame = self
            .process_one_block(&pcm[PROCESSING_BLOCK_SAMPLES..])?
            .unwrap_or([0_i16; FRAME_SAMPLES_PER_CHANNEL]);
        Ok(frame.to_vec())
    }

    fn process_one_block(
        &mut self,
        half: &[i16],
    ) -> Result<Option<[i16; FRAME_SAMPLES_PER_CHANNEL]>, VoiceProcessingError> {
        let mut block = to_float_block(half);
        let render = self.next_render_block();
        self.processor.process_render_10ms(&render)?;
        self.processor.process_capture_10ms(&mut block)?;
        Ok(self.assembler.push_block(&block)?)
    }
}

fn to_float_block(pcm: &[i16]) -> [f32; PROCESSING_BLOCK_SAMPLES] {
    let mut block = [0.0_f32; PROCESSING_BLOCK_SAMPLES];
    for (dest, &sample) in block.iter_mut().zip(pcm) {
        *dest = pcm16_to_float(sample);
    }
    block
}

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

pub struct AudioPlayoutFrame {
    sequence: u64,
    pcm: Vec<i16>,
    source: PlayoutSource,
}

impl AudioPlayoutFrame {
    pub(crate) fn new(sequence: u64, pcm: Vec<i16>, source: PlayoutSource) -> Self {
        Self {
            sequence,
            pcm,
            source,
        }
    }

    #[must_use]
    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    #[must_use]
    pub fn pcm(&self) -> &[i16] {
        &self.pcm
    }

    #[must_use]
    pub const fn source(&self) -> PlayoutSource {
        self.source
    }
}

impl std::fmt::Debug for AudioPlayoutFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AudioPlayoutFrame")
            .field("sequence", &self.sequence)
            .field("samples", &self.pcm.len())
            .field("source", &self.source)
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
    transmit_gate: Arc<Mutex<()>>,
    stop: CancellationToken,
}

pub struct LiveAudioMediaIo {
    capture: Arc<BoundedQueue<AudioCaptureFrame>>,
    playout: Arc<BoundedQueue<AudioPlayoutFrame>>,
    muted: Arc<AtomicBool>,
    transmit_gate: Arc<Mutex<()>>,
    stop: CancellationToken,
    // Mutex, not a plain field: `LiveAudioMediaIo`'s other methods take
    // `&self` so every branch of the live-audio session's `tokio::select!`
    // can borrow `media` at once; this is the one piece of per-call state
    // that needs mutation through that same shared `&self`.
    capture_pipeline: Mutex<CaptureProcessingPipeline>,
}

/// Builds the paired capture/playout handle and consumer for one live-audio
/// call, including this call's dedicated echo-cancellation/noise-suppression
/// pipeline. Fails only if [`VoiceProcessor::new`] rejects this crate's own
/// fixed sample rate and channel count, which does not happen in practice.
pub fn live_audio_media_channel()
-> Result<(LiveAudioMediaHandle, LiveAudioMediaIo), AudioCaptureFrameError> {
    let capture = Arc::new(BoundedQueue::new(MEDIA_QUEUE_FRAMES));
    let playout = Arc::new(BoundedQueue::new(MEDIA_QUEUE_FRAMES));
    let muted = Arc::new(AtomicBool::new(false));
    let transmit_gate = Arc::new(Mutex::new(()));
    let stop = CancellationToken::new();
    let capture_pipeline = Mutex::new(CaptureProcessingPipeline::new()?);
    Ok((
        LiveAudioMediaHandle {
            capture: Arc::clone(&capture),
            playout: Arc::clone(&playout),
            muted: Arc::clone(&muted),
            transmit_gate: Arc::clone(&transmit_gate),
            stop: stop.clone(),
        },
        LiveAudioMediaIo {
            capture,
            playout,
            muted,
            transmit_gate,
            stop,
            capture_pipeline,
        },
    ))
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

    /// Pulls the next raw capture frame and runs it through this call's
    /// [`CaptureProcessingPipeline`]: echo cancellation against the most
    /// recently queued playout, noise suppression, AGC2 and the high-pass
    /// filter, reassembled into one processed 20 ms frame. The original
    /// frame's timestamp and discontinuity flag pass through unchanged.
    pub(crate) async fn next_processed_capture(
        &self,
    ) -> Result<(AudioCaptureFrame, bool), AudioCaptureFrameError> {
        let (frame, dropped_stale) = self.next_capture().await;
        let (pcm, capture_timestamp_us, discontinuous) = frame.into_parts();
        let processed = self
            .capture_pipeline
            .lock()
            .expect("live-audio capture pipeline lock poisoned")
            .process(&pcm)?;
        let mut frame = AudioCaptureFrame::new(processed, capture_timestamp_us)?;
        if discontinuous {
            frame = frame.with_discontinuity();
        }
        Ok((frame, dropped_stale))
    }

    /// Queues one decoded frame for local playout and, before that, feeds
    /// it to this call's render-reference FIFO so the next capture frames'
    /// echo cancellation sees what is about to reach the speaker.
    pub(crate) fn push_playout(&self, frame: AudioPlayoutFrame) -> MediaQueuePush {
        self.capture_pipeline
            .lock()
            .expect("live-audio capture pipeline lock poisoned")
            .feed_render(frame.pcm());
        self.playout.push(frame)
    }

    pub(crate) fn clear_capture(&self) {
        self.capture.clear();
    }

    pub(crate) fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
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
    #[error(transparent)]
    Processing(#[from] VoiceProcessingError),
}

#[cfg(test)]
mod tests;
