use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use hub_audio::{EchoReference, FRAME_SAMPLES_PER_CHANNEL, ReceiverReport, SoundClip};
use hub_core::soundboard::{SoundPackRef, SoundRef};
use tokio::{
    sync::{Notify, broadcast, mpsc, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use super::{
    media_settings::VoiceMediaSettings,
    soundboard::{
        PLAYED_EVENTS, SoundboardCounters, SoundboardPlayError, SoundboardPlayed, SoundboardRequest,
    },
    voice_activity::VoiceActivity,
};

/// Soundboard requests waiting for the voice session.
const SOUNDBOARD_REQUESTS: usize = 4;

const MEDIA_QUEUE_FRAMES: usize = 8;

pub struct AudioCaptureFrame {
    pcm: Vec<i16>,
    capture_timestamp_us: u64,
    discontinuous: bool,
    reference: Option<EchoReference>,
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
            reference: None,
        })
    }

    #[must_use]
    pub const fn with_discontinuity(mut self) -> Self {
        self.discontinuous = true;
        self
    }

    /// The frame with what the speakers played meanwhile, for the echo canceller; without it,
    /// the session's own mix is the reference.
    #[must_use]
    pub fn with_echo_reference(mut self, reference: Option<EchoReference>) -> Self {
        self.reference = reference;
        self
    }

    pub(crate) const fn take_echo_reference(&mut self) -> Option<EchoReference> {
        self.reference.take()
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

/// What one voice session's receivers took from every link's remote sender
/// so far, summed over the receiver reports the session sends: read from
/// beside the media handle by tools that measure a session, such as the
/// dev-cli G4 real-network kit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VoiceReceiveTotals {
    pub received_frames: u64,
    pub lost_frames: u64,
    pub late_frames: u64,
    pub max_jitter_ms: u16,
}

impl VoiceReceiveTotals {
    pub(crate) fn observe(&mut self, report: ReceiverReport) {
        self.received_frames = self
            .received_frames
            .saturating_add(u64::from(report.received_frames));
        self.lost_frames = self
            .lost_frames
            .saturating_add(u64::from(report.lost_frames));
        self.late_frames = self
            .late_frames
            .saturating_add(u64::from(report.late_frames));
        self.max_jitter_ms = self.max_jitter_ms.max(report.jitter_ms);
    }
}

/// Who speaks in one voice session's media at one instant (plan slice V8),
/// read from beside its handle: a DM call shows it, the one call link's
/// remote sender being the other person.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MediaSpeaking {
    /// This device speaks; never while it is muted.
    pub local: bool,
    /// A link's remote sender speaks.
    pub remote: bool,
    /// When the first speaker stops counting unless it speaks again; `None`
    /// while nobody speaks.
    pub stops_at: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum MediaQueuePush {
    Queued,
    DroppedStale,
    IgnoredMuted,
}

/// The call's sample clock and when it last advanced.
#[derive(Debug, Default)]
struct CaptureClock {
    timestamp_us: u64,
    advanced_at: Option<Instant>,
}

pub struct LiveAudioMediaHandle {
    /// The call owns the hardware capture timeline, across worker replacements.
    capture_clock: Mutex<CaptureClock>,
    capture: Arc<BoundedQueue<AudioCaptureFrame>>,
    playout: Arc<BoundedQueue<AudioPlayoutFrame>>,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    transmit_gate: Arc<Mutex<()>>,
    activity: Arc<VoiceActivity>,
    receive: Arc<Mutex<VoiceReceiveTotals>>,
    settings: VoiceMediaSettings,
    /// Soundboard plays and previews for the voice session.
    soundboard: mpsc::Sender<SoundboardRequest>,
    soundboard_counters: Arc<Mutex<SoundboardCounters>>,
    soundboard_played: broadcast::Sender<SoundboardPlayed>,
    stop: CancellationToken,
}

pub struct LiveAudioMediaIo {
    capture: Arc<BoundedQueue<AudioCaptureFrame>>,
    playout: Arc<BoundedQueue<AudioPlayoutFrame>>,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    /// Set while the local participant may only listen (a Space voice
    /// channel's server mute, ADR 0055 decision 43): nothing is sent,
    /// whatever the handle's own mute says.
    server_muted: Arc<AtomicBool>,
    transmit_gate: Arc<Mutex<()>>,
    /// Who speaks in the voice session this media feeds (plan slice V8).
    activity: Arc<VoiceActivity>,
    receive: Arc<Mutex<VoiceReceiveTotals>>,
    settings: VoiceMediaSettings,
    /// The handle's soundboard requests, until the voice session takes them.
    soundboard: Option<mpsc::Receiver<SoundboardRequest>>,
    soundboard_counters: Arc<Mutex<SoundboardCounters>>,
    soundboard_played: broadcast::Sender<SoundboardPlayed>,
    stop: CancellationToken,
}

/// Mute, deafen and server mute of one voice session's media, set from
/// beside its capture and playout handle (plan slice V5b): a Space voice
/// channel keeps them one state with the device's presence flags and its
/// voice standing. Also who speaks in the session (plan slice V8).
#[derive(Clone)]
pub(crate) struct LiveAudioMediaControls {
    capture: Arc<BoundedQueue<AudioCaptureFrame>>,
    playout: Arc<BoundedQueue<AudioPlayoutFrame>>,
    muted: Arc<AtomicBool>,
    deafened: Arc<AtomicBool>,
    server_muted: Arc<AtomicBool>,
    transmit_gate: Arc<Mutex<()>>,
    activity: Arc<VoiceActivity>,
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
    let activity = Arc::new(VoiceActivity::default());
    let receive = Arc::new(Mutex::new(VoiceReceiveTotals::default()));
    let (soundboard, soundboard_requests) = mpsc::channel(SOUNDBOARD_REQUESTS);
    let soundboard_counters = Arc::new(Mutex::new(SoundboardCounters::default()));
    let (soundboard_played, _) = broadcast::channel(PLAYED_EVENTS);
    let stop = CancellationToken::new();
    let settings = VoiceMediaSettings::new(stop.clone());
    (
        LiveAudioMediaHandle {
            capture_clock: Mutex::default(),
            capture: Arc::clone(&capture),
            playout: Arc::clone(&playout),
            muted: Arc::clone(&muted),
            deafened: Arc::clone(&deafened),
            transmit_gate: Arc::clone(&transmit_gate),
            activity: Arc::clone(&activity),
            receive: Arc::clone(&receive),
            settings: settings.clone(),
            soundboard,
            soundboard_counters: Arc::clone(&soundboard_counters),
            soundboard_played: soundboard_played.clone(),
            stop: stop.clone(),
        },
        LiveAudioMediaIo {
            capture,
            playout,
            muted,
            deafened,
            server_muted: Arc::new(AtomicBool::new(false)),
            transmit_gate,
            activity,
            receive,
            settings,
            soundboard: Some(soundboard_requests),
            soundboard_counters,
            soundboard_played,
            stop,
        },
    )
}

/// Mutes or unmutes under the transmit gate; muting drops queued capture
/// and ends this device's speaking at once.
fn apply_mute(
    gate: &Mutex<()>,
    flag: &AtomicBool,
    capture: &BoundedQueue<AudioCaptureFrame>,
    activity: &VoiceActivity,
    muted: bool,
) {
    let _gate = gate.lock().unwrap_or_else(PoisonError::into_inner);
    flag.store(muted, Ordering::Release);
    if muted {
        capture.clear();
        activity.clear_local();
    }
}

/// Deafens or undeafens; deafening drops queued playout.
fn apply_deafen(flag: &AtomicBool, playout: &BoundedQueue<AudioPlayoutFrame>, deafened: bool) {
    flag.store(deafened, Ordering::Release);
    if deafened {
        playout.clear();
    }
}

impl LiveAudioMediaHandle {
    /// Advances the call's sample clock to the next hardware frame: by one frame, or, for a
    /// `discontinuous` one, by the time that really passed since the last. A receiver then knows
    /// how long a mute or a device switch was. Replacing a worker never resets this clock.
    pub fn next_capture_timestamp_us(&self, discontinuous: bool) -> u64 {
        let now = Instant::now();
        let mut clock = self
            .capture_clock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let paused_us = clock
            .advanced_at
            .filter(|_| discontinuous)
            .map_or(0, |last| {
                u64::try_from(now.duration_since(last).as_micros()).unwrap_or(u64::MAX)
            });
        clock.timestamp_us = clock
            .timestamp_us
            .saturating_add(paused_us.max(hub_audio::FRAME_TIMESTAMP_STEP_US));
        clock.advanced_at = Some(now);
        clock.timestamp_us
    }

    pub fn submit_capture(&self, frame: AudioCaptureFrame) -> MediaQueuePush {
        let _gate = self
            .transmit_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.muted.load(Ordering::Acquire) || self.stop.is_cancelled() {
            return MediaQueuePush::IgnoredMuted;
        }
        self.capture.push(frame)
    }

    pub fn set_muted(&self, muted: bool) {
        apply_mute(
            &self.transmit_gate,
            &self.muted,
            &self.capture,
            &self.activity,
            muted,
        );
    }

    #[must_use]
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    /// Deafened, nothing received is played; sending still follows mute.
    pub fn set_deafened(&self, deafened: bool) {
        apply_deafen(&self.deafened, &self.playout, deafened);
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

    /// What the voice session's receivers took so far (see
    /// [`VoiceReceiveTotals`]).
    #[must_use]
    pub fn receive_totals(&self) -> VoiceReceiveTotals {
        *self.receive.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plays `sound` of `pack` in the call this media feeds (2026-11-18
    /// design, section 1.3): this device hears it at once, and everyone
    /// linked hears it unless the call refuses it; see
    /// [`SoundboardPlayError`] for each refusal. A call with nobody else in
    /// it plays here only and answers [`SoundboardPlayError::Alone`].
    pub async fn play_sound(
        &self,
        pack: SoundPackRef,
        sound: SoundRef,
        personal: Option<hub_core::personal_sounds::PersonalSoundPlayRef>,
    ) -> Result<(), SoundboardPlayError> {
        let (reply, answer) = oneshot::channel();
        self.soundboard
            .send(SoundboardRequest::Play {
                pack,
                sound,
                personal,
                reply,
            })
            .await
            .map_err(|_| SoundboardPlayError::Unavailable)?;
        answer.await.map_err(|_| SoundboardPlayError::Unavailable)?
    }

    /// Plays `clip` on this device only, at the soundboard's master volume
    /// (design 4.6): nothing is signed or sent, and no play is spent.
    pub fn preview_sound(&self, clip: Arc<SoundClip>) -> Result<(), SoundboardPlayError> {
        self.soundboard
            .try_send(SoundboardRequest::Preview { clip })
            .map_err(|_| SoundboardPlayError::Unavailable)
    }

    /// Stops this device's soundboard preview; nothing is sent.
    pub fn stop_sound_preview(&self) -> Result<(), SoundboardPlayError> {
        self.soundboard
            .try_send(SoundboardRequest::StopPreview)
            .map_err(|_| SoundboardPlayError::Unavailable)
    }

    /// How the voice session's soundboard plays went so far (see
    /// [`SoundboardCounters`]).
    #[must_use]
    pub fn soundboard_counters(&self) -> SoundboardCounters {
        *self
            .soundboard_counters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows every play this device sends or hears, for the call's sound
    /// chip; a reader that falls behind loses the oldest.
    #[must_use]
    pub fn subscribe_soundboard(&self) -> broadcast::Receiver<SoundboardPlayed> {
        self.soundboard_played.subscribe()
    }

    /// How the voice session's capture chain is tuned, how loud each person
    /// plays and the capture level, set and read while the session runs
    /// (see [`VoiceMediaSettings`]).
    #[must_use]
    pub fn settings(&self) -> VoiceMediaSettings {
        self.settings.clone()
    }

    #[must_use]
    pub fn is_stopped(&self) -> bool {
        self.stop.is_cancelled()
    }

    /// Actual DSP speech frames, independent of transport packets and UI meter consumption.
    #[must_use]
    pub fn voice_activity_counter(&self) -> u64 {
        self.settings.voice_activity_counter()
    }

    /// Who speaks in the voice session now (see [`MediaSpeaking`]).
    #[must_use]
    pub fn speaking(&self) -> MediaSpeaking {
        let speaking = self.activity.speaking(Instant::now());
        let local = speaking.local.filter(|_| !self.is_muted());
        let remote = speaking.remote.iter().map(|(_, stops)| *stops).min();
        MediaSpeaking {
            local: local.is_some(),
            remote: remote.is_some(),
            stops_at: local.into_iter().chain(remote).min(),
        }
    }

    /// Resolves once a sender started speaking, or this device stopped by
    /// muting, since the last time it resolved; one follower at a time. A
    /// speaker that stops counting moves nothing: wait for
    /// [`MediaSpeaking::stops_at`] beside it.
    pub async fn speaking_changed(&self) {
        self.activity.changed().await;
    }

    /// Resolves once the media stops, whoever stops it: this handle, its
    /// voice session ending, or the session's owner detaching it.
    pub async fn stopped(&self) {
        self.stop.cancelled().await;
    }

    pub fn stop(&self) {
        let _gate = self
            .transmit_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.stop.cancel();
    }
}

impl Drop for LiveAudioMediaHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl LiveAudioMediaIo {
    /// The oldest capture frame queued. Every frame is encoded in order, so
    /// a session that falls behind for a moment catches up instead of
    /// dropping speech; only a backlog beyond the queue's eight frames loses
    /// its oldest, and the sender marks the gap as a discontinuity.
    pub(crate) async fn next_capture(&self) -> AudioCaptureFrame {
        self.capture.pop_oldest_wait().await
    }

    pub(crate) fn push_playout(&self, frame: AudioPlayoutFrame) -> MediaQueuePush {
        self.playout.push(frame)
    }

    pub(crate) fn clear_capture(&self) {
        self.capture.clear();
    }

    /// Muted by the handle or by a server mute: nothing is sent.
    pub(crate) fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire) || self.server_muted.load(Ordering::Acquire)
    }

    /// The controls of this media's mute, deafen and server mute, kept
    /// after the media moves into its voice session.
    pub(crate) fn controls(&self) -> LiveAudioMediaControls {
        LiveAudioMediaControls {
            capture: Arc::clone(&self.capture),
            playout: Arc::clone(&self.playout),
            muted: Arc::clone(&self.muted),
            deafened: Arc::clone(&self.deafened),
            server_muted: Arc::clone(&self.server_muted),
            transmit_gate: Arc::clone(&self.transmit_gate),
            activity: Arc::clone(&self.activity),
        }
    }

    /// Who speaks in the voice session this media feeds.
    pub(crate) fn activity(&self) -> Arc<VoiceActivity> {
        Arc::clone(&self.activity)
    }

    /// Where the voice session sums what its receivers take.
    pub(crate) fn receive_totals(&self) -> Arc<Mutex<VoiceReceiveTotals>> {
        Arc::clone(&self.receive)
    }

    /// The handle's soundboard requests, which only the voice session takes.
    pub(crate) fn take_soundboard_requests(&mut self) -> Option<mpsc::Receiver<SoundboardRequest>> {
        self.soundboard.take()
    }

    /// Where the voice session counts its soundboard plays.
    pub(crate) fn soundboard_counters(&self) -> Arc<Mutex<SoundboardCounters>> {
        Arc::clone(&self.soundboard_counters)
    }

    /// Where the voice session tells each play it sends or hears.
    pub(crate) fn soundboard_played(&self) -> broadcast::Sender<SoundboardPlayed> {
        self.soundboard_played.clone()
    }

    /// What the voice session reads from beside its media handle.
    pub(crate) fn settings(&self) -> VoiceMediaSettings {
        self.settings.clone()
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
            .unwrap_or_else(PoisonError::into_inner);
        if self.is_muted() || self.stop.is_cancelled() {
            None
        } else {
            Some(guard)
        }
    }
}

impl LiveAudioMediaControls {
    /// The same mute as [`LiveAudioMediaHandle::set_muted`].
    pub(crate) fn set_muted(&self, muted: bool) {
        apply_mute(
            &self.transmit_gate,
            &self.muted,
            &self.capture,
            &self.activity,
            muted,
        );
    }

    /// The same deafen as [`LiveAudioMediaHandle::set_deafened`].
    pub(crate) fn set_deafened(&self, deafened: bool) {
        apply_deafen(&self.deafened, &self.playout, deafened);
    }

    /// Server-muted, nothing is sent while the handle's own mute stays as
    /// it is.
    pub(crate) fn set_server_muted(&self, server_muted: bool) {
        apply_mute(
            &self.transmit_gate,
            &self.server_muted,
            &self.capture,
            &self.activity,
            server_muted,
        );
    }

    /// Muted by its own mute or by a server mute: nothing is sent.
    pub(crate) fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Acquire) || self.server_muted.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn is_server_muted(&self) -> bool {
        self.server_muted.load(Ordering::Acquire)
    }

    /// Who speaks in the voice session this media feeds.
    pub(crate) fn activity(&self) -> &Arc<VoiceActivity> {
        &self.activity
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
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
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
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    async fn pop_oldest_wait(&self) -> T {
        loop {
            let notified = self.notify.notified();
            if let Some(value) = self
                .entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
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
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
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
