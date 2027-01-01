//! The microphone test (test round 1, T27): an input level meter for the
//! voice settings, and a loopback that plays the processed microphone back to
//! the user. It works whether or not this device is in a voice channel or a
//! DM call:
//!
//! - Outside a call, the test opens the selected devices itself
//!   (`VoiceAudioBackend::open_mic_test`) and runs what the microphone hears
//!   through the capture chain of a call, tuned as the voice settings say.
//! - In a call, the devices belong to the call, so the test opens nothing and
//!   reads the level of the call's own capture chain. Hearing oneself is then
//!   not offered: the loopback turns off when a call begins and stays off
//!   after it, and the response says the level is the call's.
//!
//! The UI states what it wants -- the test on or off, hearing oneself or not
//! -- and one task, ticking about twenty times a second while the test is
//! wanted, makes it so: it opens the devices when there is no call and closes
//! them when a call takes them, reopens them after the call, notices a device
//! that failed, and publishes the level and the test's status for the
//! desktop's `scoped-voice-level` and `scoped-voice-mic-test` events. A
//! device that failed to open is reported and not retried until the UI asks
//! again or the devices change.

use std::{sync::Arc, time::Duration};

use hub_app::MeterReading;
use serde::Serialize;
use tokio::{
    sync::{Mutex as AsyncMutex, watch},
    task::JoinHandle,
    time::MissedTickBehavior,
};

use crate::voice_audio::{MicTestStreams, VoiceAudioError, VoiceDeviceSelection};

use super::DesktopVoice;

/// How often the test reads the level and follows the calls: twenty times a
/// second.
const MIC_TEST_INTERVAL: Duration = Duration::from_millis(50);

/// Where the test's level comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MicTestSource {
    /// The call this device is in: its own capture chain.
    Call,
    /// The devices the test opened itself.
    Device,
}

/// The microphone test as the voice settings show it: the answer of
/// `scoped_voice_mic_test` and the `scoped-voice-mic-test` event's payload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceMicTestResponse {
    /// The test runs.
    active: bool,
    /// The processed microphone plays on the speaker.
    hearing: bool,
    /// Where the level comes from; `None` while the test is off.
    source: Option<MicTestSource>,
    /// Why the test's devices do not run: a stable code, as the voice state's
    /// `mediaError` has them.
    error: Option<&'static str>,
}

/// The `scoped-voice-level` event's payload: the capture level since the
/// last event, `0.0..=1.0`, and whether the voice gate let a frame through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedVoiceLevel {
    level: f32,
    open: bool,
}

/// The microphone test (see the module doc), held by [`DesktopVoice`].
pub(super) struct MicTest {
    /// Grows with each stop from outside the page; an older request of the page no longer counts.
    pub(super) generation: std::sync::atomic::AtomicU64,
    /// The window is in the tray, or the phone app in the background.
    pub(super) hidden: std::sync::atomic::AtomicBool,
    state: AsyncMutex<MicTestState>,
    /// The level, published while the test runs.
    level: watch::Sender<ScopedVoiceLevel>,
    /// The test's status, published at every change.
    status: watch::Sender<ScopedVoiceMicTestResponse>,
}

#[derive(Default)]
struct MicTestState {
    /// The [`MicTest::generation`] the page's last request came under.
    generation: u64,
    /// The UI wants the test.
    wanted: bool,
    /// The UI wants to hear itself; never while a call has the devices.
    hearing: bool,
    /// The devices the voice settings select, kept current.
    selection: VoiceDeviceSelection,
    /// The devices the test opened; never while a call has them.
    running: Option<Box<dyn MicTestStreams>>,
    /// Why the test's devices did not open or stopped.
    failure: Option<VoiceAudioError>,
    /// The level's last source, so a source that changes is read once and
    /// forgotten: what it recorded before the test belongs to no one.
    metered: Option<MicTestSource>,
    ticker: Option<JoinHandle<()>>,
}

impl MicTest {
    pub(super) fn new() -> Self {
        Self {
            generation: std::sync::atomic::AtomicU64::new(0),
            hidden: std::sync::atomic::AtomicBool::new(false),
            state: AsyncMutex::new(MicTestState::default()),
            level: watch::Sender::new(ScopedVoiceLevel::default()),
            status: watch::Sender::new(ScopedVoiceMicTestResponse::default()),
        }
    }

    pub(super) fn subscribe_level(&self) -> watch::Receiver<ScopedVoiceLevel> {
        self.level.subscribe()
    }

    pub(super) fn subscribe_status(&self) -> watch::Receiver<ScopedVoiceMicTestResponse> {
        self.status.subscribe()
    }
}

/// Shuts `streams` down on a blocking thread.
async fn shutdown_mic_test(streams: Box<dyn MicTestStreams>) -> Result<(), VoiceAudioError> {
    tokio::task::spawn_blocking(move || streams.shutdown())
        .await
        .unwrap_or(Err(VoiceAudioError::Failed))
}

impl DesktopVoice {
    /// Turns the test on or off and hearing oneself with it, over the
    /// devices `selection` names, and answers how it stands. Asking again
    /// after a failure tries the devices once more.
    pub(super) async fn set_mic_test(
        self: &Arc<Self>,
        owner: &crate::state::DesktopState,
        generation: u64,
        wanted: bool,
        hearing: bool,
        selection: VoiceDeviceSelection,
    ) -> ScopedVoiceMicTestResponse {
        let mut test = self.mic_test.state.lock().await;
        if generation
            != self
                .mic_test
                .generation
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return self.mic_response(&test);
        }
        let wanted = wanted
            && !owner.app_ui_locked()
            && !self
                .mic_test
                .hidden
                .load(std::sync::atomic::Ordering::Acquire);
        if !test.wanted {
            test.metered = None;
        }
        test.generation = generation;
        test.wanted = wanted;
        test.hearing = wanted && hearing;
        test.selection = selection;
        test.failure = None;
        self.mic_reconcile(&mut test).await;
        let response = self.mic_response(&test);
        self.mic_publish_status(response);
        response
    }

    /// The selected devices changed: the test reopens them, if it runs.
    pub(super) async fn mic_test_devices(self: &Arc<Self>, selection: &VoiceDeviceSelection) {
        let mut test = self.mic_test.state.lock().await;
        if test.selection == *selection {
            return;
        }
        test.selection = selection.clone();
        test.failure = None;
        if let Some(streams) = test.running.take() {
            let _ = shutdown_mic_test(streams).await;
        }
        if test.wanted {
            self.mic_reconcile(&mut test).await;
        }
    }

    /// A media is about to open the devices: the test lets go of them first
    /// and goes on with the call's level.
    pub(super) async fn mic_test_yield(&self) {
        let mut test = self.mic_test.state.lock().await;
        if let Some(streams) = test.running.take() {
            test.hearing = false;
            let _ = shutdown_mic_test(streams).await;
        }
    }

    /// Stops the test and its devices, as the desktop shuts down.
    pub(super) async fn stop_mic_test(&self, generation: Option<u64>) {
        let mut test = self.mic_test.state.lock().await;
        // A fresh page session may have opened before the queued stop acquired the lock.
        if generation.is_some_and(|value| value == test.generation) {
            return;
        }
        test.wanted = false;
        test.hearing = false;
        test.metered = None;
        if let Some(streams) = test.running.take() {
            let _ = shutdown_mic_test(streams).await;
        }
    }

    /// Makes the world match what the UI wants: the devices run exactly
    /// when the test is wanted and no call has them.
    async fn mic_reconcile(self: &Arc<Self>, test: &mut MicTestState) {
        let in_call = self.media_hub.live_media().is_some();
        if in_call {
            test.hearing = false;
        }
        let stopped = test
            .running
            .as_ref()
            .is_some_and(|streams| streams.is_stopped());
        if test.running.is_some()
            && (!test.wanted || in_call || stopped)
            && let Some(streams) = test.running.take()
        {
            let fault = shutdown_mic_test(streams).await.err();
            if stopped && test.wanted && !in_call {
                test.failure = Some(fault.unwrap_or(VoiceAudioError::Failed));
            }
        }
        if test.wanted && !in_call && test.running.is_none() && test.failure.is_none() {
            let backend = self.backend();
            let selection = test.selection.clone();
            let (tuning, hearing) = (self.media_hub.tuning(), test.hearing);
            let opened = tokio::task::spawn_blocking(move || {
                backend.open_mic_test(&selection, tuning, hearing)
            })
            .await
            .unwrap_or(Err(VoiceAudioError::Failed));
            match opened {
                Ok(streams) => test.running = Some(streams),
                Err(error) => test.failure = Some(error),
            }
        }
        if let Some(streams) = &test.running {
            streams.set_tuning(self.media_hub.tuning());
            streams.set_hearing(test.hearing);
        }
        if test.wanted && test.ticker.as_ref().is_none_or(JoinHandle::is_finished) {
            test.ticker = Some(self.mic_spawn_ticker());
        }
    }

    /// The task that follows the test while it is wanted (see the module
    /// doc); it ends by itself once the test is not wanted.
    fn mic_spawn_ticker(self: &Arc<Self>) -> JoinHandle<()> {
        let voice = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(MIC_TEST_INTERVAL);
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let Some(voice) = voice.upgrade() else {
                    return;
                };
                if !voice.mic_step().await {
                    return;
                }
            }
        })
    }

    /// One tick: follows a call that began or ended and a device that failed,
    /// then publishes the level and the status. `false` once the test is not
    /// wanted any more.
    async fn mic_step(self: &Arc<Self>) -> bool {
        let mut test = self.mic_test.state.lock().await;
        if !test.wanted {
            test.ticker = None;
            return false;
        }
        let in_call = self.media_hub.live_media().is_some();
        let stopped = test
            .running
            .as_ref()
            .is_some_and(|streams| streams.is_stopped());
        let call_began = in_call && (test.running.is_some() || test.hearing);
        let call_ended = !in_call && test.running.is_none() && test.failure.is_none();
        if stopped || call_began || call_ended {
            self.mic_reconcile(&mut test).await;
        } else if let Some(streams) = &test.running {
            streams.set_tuning(self.media_hub.tuning());
        }
        let reading = self.mic_read(&mut test);
        let response = self.mic_response(&test);
        drop(test);
        self.mic_test.level.send_if_modified(|level| {
            let next = ScopedVoiceLevel {
                level: reading.level,
                open: reading.open,
            };
            if *level == next {
                return false;
            }
            *level = next;
            true
        });
        self.mic_publish_status(response);
        true
    }

    /// Announces the test's status when it differs from the last one.
    fn mic_publish_status(&self, response: ScopedVoiceMicTestResponse) {
        self.mic_test.status.send_if_modified(|status| {
            if *status == response {
                return false;
            }
            *status = response;
            true
        });
    }

    /// The level since the last look, from the test's own devices or from the
    /// call's capture chain; silence when neither runs. A source seen for the
    /// first time is read once and forgotten.
    fn mic_read(&self, test: &mut MicTestState) -> MeterReading {
        let (source, reading) = if let Some(streams) = &test.running {
            (Some(MicTestSource::Device), Some(streams.read_level()))
        } else if let Some(media) = self.media_hub.live_media() {
            (Some(MicTestSource::Call), Some(media.read_meter()))
        } else {
            (None, None)
        };
        let fresh = test.metered != source;
        test.metered = source;
        match reading {
            Some(reading) if !fresh => reading,
            _ => MeterReading::default(),
        }
    }

    fn mic_response(&self, test: &MicTestState) -> ScopedVoiceMicTestResponse {
        let in_call = self.media_hub.live_media().is_some();
        ScopedVoiceMicTestResponse {
            active: test.wanted,
            hearing: test.hearing && test.running.is_some(),
            source: test.wanted.then_some(if in_call {
                MicTestSource::Call
            } else {
                MicTestSource::Device
            }),
            error: test
                .failure
                .filter(|_| test.wanted && !in_call)
                .map(VoiceAudioError::code),
        }
    }
}
