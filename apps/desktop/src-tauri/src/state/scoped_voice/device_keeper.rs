//! Keeps a media's audio devices open for as long as the media runs, a voice
//! channel's or a DM call's (owner bug 2026-10-03: a sound card turned off
//! and on, or a changed input, cut the call and its screen share).
//!
//! One task owns the streams. A device fault -- the device gone, disabled,
//! or the system default it followed changed -- shuts them down and opens
//! the devices again on the same media, which never stops for it: the call,
//! its voice links and its share go on, on silence meanwhile.
//!
//! Each attempt lists the devices first. A selected device the system no
//! longer lists gives way to the system default of its direction until it
//! is listed again ([`DeviceState::Fallback`]); a selected set that faults
//! twice before running [`STABLE_RUN`] also gives way to the default, and is
//! tried again only when the person selects again or the system's devices
//! change. Devices that do not open at all leave the media without them
//! ([`DeviceState::Lost`]) and are tried again, each try the same fresh
//! listing and open a person's Try again makes. Retries pause
//! [`FIRST_RETRY`] at first and twice as long each time, up to [`MAX_RETRY`]
//! ([`RetrySchedule`]); the system's own word that its devices changed
//! (`devices_changed`, and on Windows the device watch the backend runs for
//! the keeper's lifetime) tries again at once. The retry pause and the
//! outage start over when a run lasts [`STABLE_RUN`], not when it opens, and
//! streams that faulted after running [`STABLE_RUN`] reopen at once, as a
//! changed system default does. Selecting other devices, or the same ones
//! again (Try again), goes through the same task, so a switch that fails
//! never stops the media either.
//!
//! 0.0.1 report (2026-12): a call's devices failed as a bare `Failed`, and the
//! log never said when they came back. Every failure is logged with what the
//! backend said ([`VoiceAudioFailure`]), every change of cause again, and a
//! recovery with how long audio was down and after how many tries.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use hub_app::LiveAudioMediaHandle;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};

use crate::voice_audio::{
    VoiceAudioDevice, VoiceAudioDevices, VoiceAudioError, VoiceAudioFailure, VoiceAudioPurpose,
    VoiceAudioStreams, VoiceDeviceSelection, next_audio_session,
};

use super::{DesktopVoice, shutdown_streams};

/// The pause before the first retry, doubled after each until [`MAX_RETRY`].
const FIRST_RETRY: Duration = Duration::from_millis(250);
/// The longest pause between two tries while a device is missing or lost. Low: a person in a
/// call without audio waits at most this long once the device can open again (the 0.0.1
/// report sat on a 60 s pause), and the system's own device change tries at once meanwhile.
const MAX_RETRY: Duration = Duration::from_secs(5);
/// Streams that ran this long before a fault reopen at once.
const STABLE_RUN: Duration = Duration::from_secs(5);

/// The pauses between retries: [`FIRST_RETRY`], doubling up to [`MAX_RETRY`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RetrySchedule {
    pause: Duration,
}

impl RetrySchedule {
    const fn new() -> Self {
        Self { pause: FIRST_RETRY }
    }

    /// Starts over from the first pause: a selection, a device change, a stable run.
    const fn reset(&mut self) {
        self.pause = FIRST_RETRY;
    }

    /// The pause before the next try; the one after it doubles.
    fn next_pause(&mut self) -> Duration {
        let pause = self.pause;
        self.pause = (pause * 2).min(MAX_RETRY);
        pause
    }
}

/// How a media's devices stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::state) enum DeviceState {
    /// The selected devices run.
    Ready,
    /// A selected device is missing: the system default stands in for it.
    Fallback,
    /// The system default found no microphone (only a loopback, or nothing): the call is heard
    /// and this device stays silent until one is plugged in.
    NoMicrophone,
    /// No devices open: the media runs on without them, and they are tried
    /// again.
    Lost(VoiceAudioError),
}

impl DeviceState {
    /// The stable code the bridge reports the state under.
    pub(in crate::state) const fn code(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Fallback => "fallback",
            Self::NoMicrophone => "no_microphone",
            Self::Lost(_) => "lost",
        }
    }

    /// Whether a person's Try again has anything to try: devices that do not run, or run
    /// without a microphone.
    pub(in crate::state) const fn needs_retry(self) -> bool {
        matches!(self, Self::Lost(_) | Self::NoMicrophone)
    }
}

/// The devices kept open on one media (see the module doc). Dropping it
/// shuts them down too, without waiting.
pub(in crate::state) struct KeptDevices {
    session_key: u64,
    commands: mpsc::UnboundedSender<Command>,
    state: watch::Receiver<DeviceState>,
    task: JoinHandle<()>,
}

enum Command {
    /// Opens these devices instead, answering how they stand.
    Select(VoiceDeviceSelection, oneshot::Sender<DeviceState>),
    /// The system added or removed an audio device.
    DevicesChanged,
    Shutdown,
}

impl KeptDevices {
    /// Opens `devices` on `handle` and keeps them open until shut down or
    /// until the media stops. Answers once the first attempt is done;
    /// `changed` runs at every change of [`Self::state`] from then on. The
    /// media's soundboard plays are followed for as long as it runs.
    pub(in crate::state) async fn open(
        voice: &Arc<DesktopVoice>,
        devices: VoiceDeviceSelection,
        handle: Arc<LiveAudioMediaHandle>,
        purpose: VoiceAudioPurpose,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        voice.follow_soundboard(&handle);
        let (state, receiver) = watch::channel(DeviceState::Ready);
        let session_key = next_audio_session();
        let (commands, commands_rx) = mpsc::unbounded_channel();
        // The system's device changes reach the keeper as a command; a weak sender, so the
        // watch never keeps the keeper running once its owner let go.
        let notify = commands.downgrade();
        let watch = voice
            .watch_devices(Box::new(move || {
                if let Some(commands) = notify.upgrade() {
                    let _ = commands.send(Command::DevicesChanged);
                }
            }))
            .await;
        let mut keeper = Keeper {
            voice: Arc::downgrade(voice),
            handle,
            purpose,
            session: session_key,
            chosen: devices,
            running: None,
            state,
            changed: Box::new(changed),
            retry: RetrySchedule::new(),
            next: None,
            outage: None,
            announced: false,
            selection_faults: 0,
            failed_listing: None,
            stable_at: None,
            _watch: watch,
        };
        keeper.attempt().await;
        let task = tokio::spawn(keeper.run(commands_rx));
        Self {
            session_key,
            commands,
            state: receiver,
            task,
        }
    }

    pub(in crate::state) fn state(&self) -> DeviceState {
        *self.state.borrow()
    }
    pub(in crate::state) fn session_key(&self) -> u64 {
        self.session_key
    }

    /// Opens `devices` in place of the ones open now, on the same media,
    /// and answers how they stand.
    pub(in crate::state) async fn select(&self, devices: VoiceDeviceSelection) -> DeviceState {
        let (answer, answered) = oneshot::channel();
        if self
            .commands
            .send(Command::Select(devices, answer))
            .is_err()
        {
            return self.state();
        }
        answered.await.unwrap_or_else(|_| self.state())
    }

    /// The system's audio devices changed: a missing or lost device is tried again now.
    pub(in crate::state) fn devices_changed(&self) {
        let _ = self.commands.send(Command::DevicesChanged);
    }

    /// Shuts the devices down and waits until they are.
    pub(in crate::state) async fn shutdown(self) {
        let _ = self.commands.send(Command::Shutdown);
        let _ = self.task.await;
    }
}

/// The task behind [`KeptDevices`].
struct Keeper {
    purpose: VoiceAudioPurpose,
    session: u64,
    voice: Weak<DesktopVoice>,
    handle: Arc<LiveAudioMediaHandle>,
    /// The devices selected; what runs may be the default in their place.
    chosen: VoiceDeviceSelection,
    running: Option<Running>,
    state: watch::Sender<DeviceState>,
    changed: Box<dyn Fn() + Send + Sync>,
    /// The pauses between retries.
    retry: RetrySchedule,
    /// When the devices are tried again: after a failure, and while the
    /// default stands in.
    next: Option<Instant>,
    /// While no device runs: since when, after how many tries, and the last failure.
    outage: Option<Outage>,
    /// Whether the devices running was logged once.
    announced: bool,
    /// How many runs of the selected devices faulted before [`STABLE_RUN`].
    selection_faults: u8,
    /// What the system listed when the selected devices failed for good.
    failed_listing: Option<VoiceAudioDevices>,
    /// When the running streams reach [`STABLE_RUN`].
    stable_at: Option<Instant>,
    /// The system's device watch, for as long as the keeper runs.
    _watch: Option<Box<dyn Send>>,
}

/// Devices that do not open, as the log tells them.
struct Outage {
    since: Instant,
    tries: u32,
    failure: VoiceAudioFailure,
}

/// Streams open now.
struct Running {
    streams: Box<dyn VoiceAudioStreams>,
    /// Taken once it answered, so it is never polled again.
    fault: Option<oneshot::Receiver<VoiceAudioFailure>>,
    opened_at: Instant,
    /// Whether these are the selected devices, not the default in their place.
    selected: bool,
}

impl Keeper {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        loop {
            let next = self.next;
            let stable = self.stable_at;
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(Command::Select(devices, answer)) => {
                        self.chosen = devices;
                        self.retry.reset();
                        self.selection_faults = 0;
                        self.stop_streams().await;
                        self.attempt().await;
                        let _ = answer.send(*self.state.borrow());
                    }
                    Some(Command::DevicesChanged) => {
                        if *self.state.borrow() != DeviceState::Ready
                            && !self.failed_listing_stands().await
                        {
                            tracing::debug!("voice audio: the system's devices changed; trying now");
                            self.retry.reset();
                            self.selection_faults = 0;
                            self.retry_due().await;
                        }
                    }
                    Some(Command::Shutdown) | None => break,
                },
                () = self.handle.stopped() => break,
                failure = next_fault(&mut self.running) => self.faulted(failure).await,
                () = until(next) => self.retry_due().await,
                () = until(stable) => self.confirmed_stable(),
            }
        }
        self.stop_streams().await;
    }

    /// The running streams stopped on `failure`.
    async fn faulted(&mut self, failure: VoiceAudioFailure) {
        let stable = self
            .running
            .as_ref()
            .is_some_and(|running| running.opened_at.elapsed() >= STABLE_RUN);
        let selected = self.chosen != VoiceDeviceSelection::default()
            && self
                .running
                .as_ref()
                .is_some_and(|running| running.selected);
        if stable {
            tracing::info!(%failure, "voice audio: the devices stopped; reopening");
            self.confirmed_stable();
            self.stop_streams().await;
            self.attempt().await;
            return;
        }
        self.stop_streams().await;
        if selected {
            self.selection_faults = self.selection_faults.saturating_add(1);
            if self.selection_failed() {
                tracing::warn!(
                    %failure,
                    "voice audio: the selected devices failed twice; opening the default"
                );
                self.attempt().await;
                return;
            }
        }
        self.lost(failure);
    }

    /// Whether the selected devices failed twice before a stable run and wait
    /// for a new selection or a system device change.
    fn selection_failed(&self) -> bool {
        self.chosen != VoiceDeviceSelection::default() && self.selection_faults >= 2
    }

    /// Whether the selected devices failed for good and the system still lists what it did then.
    /// Opening and closing streams makes a phone report a change of its own, which must not start
    /// the failed devices over.
    async fn failed_listing_stands(&mut self) -> bool {
        if !self.selection_failed() || self.running.is_none() {
            return false;
        }
        let Some(voice) = self.voice.upgrade() else {
            return false;
        };
        let listed = voice.listed_devices().await;
        listed.is_some() && listed == self.failed_listing
    }

    /// The running devices lasted [`STABLE_RUN`]: the retry pause and the
    /// outage start over and a stable selection's short faults are forgotten.
    fn confirmed_stable(&mut self) {
        self.stable_at = None;
        self.retry.reset();
        if self.next.is_some() {
            self.next = Some(Instant::now() + self.retry.next_pause());
        }
        if self.chosen != VoiceDeviceSelection::default()
            && self
                .running
                .as_ref()
                .is_some_and(|running| running.selected)
        {
            self.selection_faults = 0;
        }
        if let Some(outage) = self.outage.take() {
            let state = *self.state.borrow();
            tracing::info!(
                state = state.code(),
                down_ms = millis(outage.since.elapsed()),
                tries = outage.tries,
                last_failure = %outage.failure,
                "voice audio: devices open again after an outage"
            );
        }
    }

    /// A retry is due: devices that do not run are opened; the default
    /// standing in gives way once the selected devices are listed again.
    async fn retry_due(&mut self) {
        self.next = None;
        if self.running.is_none() {
            self.attempt().await;
            return;
        }
        if self.selection_failed() {
            return;
        }
        let Some(voice) = self.voice.upgrade() else {
            return;
        };
        let listed = voice.listed_devices().await;
        // Without a microphone the streams open again once the system lists one.
        let back = if *self.state.borrow() == DeviceState::NoMicrophone {
            listed
                .as_ref()
                .is_some_and(|listed| listed.inputs.iter().any(|device| device.is_default))
        } else {
            present_selection(&self.chosen, listed.as_ref()) == self.chosen
        };
        if back {
            self.stop_streams().await;
            self.attempt().await;
        } else {
            self.schedule();
        }
    }

    /// Opens the selected devices, those of them the system lists, else the
    /// system default: the whole of a manual Try again, from a fresh listing.
    async fn attempt(&mut self) {
        self.next = None;
        let Some(voice) = self.voice.upgrade() else {
            return;
        };
        if self.handle.is_stopped() {
            return;
        }
        let listed = voice.listed_devices().await;
        let present = if self.selection_failed() {
            self.failed_listing.clone_from(&listed);
            VoiceDeviceSelection::default()
        } else {
            present_selection(&self.chosen, listed.as_ref())
        };
        let mut candidates = vec![present];
        if candidates[0] != VoiceDeviceSelection::default() {
            candidates.push(VoiceDeviceSelection::default());
        }
        let mut failure = None;
        for selection in candidates {
            let (fault, faults) = oneshot::channel();
            match voice
                .open_streams(&selection, &self.handle, fault, self.purpose, self.session)
                .await
            {
                Ok(streams) => {
                    let microphone = streams.has_microphone();
                    let selected = selection == self.chosen;
                    let opened_at = Instant::now();
                    self.running = Some(Running {
                        streams,
                        fault: Some(faults),
                        opened_at,
                        selected,
                    });
                    self.stable_at = Some(opened_at + STABLE_RUN);
                    if !microphone {
                        self.set_state(DeviceState::NoMicrophone);
                        self.schedule();
                    } else if selected {
                        self.set_state(DeviceState::Ready);
                    } else {
                        self.set_state(DeviceState::Fallback);
                        if !self.selection_failed() {
                            self.schedule();
                        }
                    }
                    return;
                }
                Err(error) => {
                    tracing::debug!(failure = %error, ?selection, "voice audio: devices do not open");
                    failure = failure.or(Some(error));
                }
            }
        }
        self.lost(failure.unwrap_or_else(|| VoiceAudioError::Failed.into()));
    }

    /// No device opens, on `failure`: the media runs on without them and they are tried again.
    fn lost(&mut self, failure: VoiceAudioFailure) {
        let pause = self.retry.pause;
        match &mut self.outage {
            Some(outage) => {
                outage.tries = outage.tries.saturating_add(1);
                if outage.failure != failure {
                    tracing::warn!(
                        %failure,
                        tries = outage.tries,
                        down_ms = millis(outage.since.elapsed()),
                        "voice audio: still no device opens, now for another reason"
                    );
                    outage.failure = failure.clone();
                }
            }
            None => {
                tracing::warn!(
                    %failure,
                    retry_ms = millis(pause),
                    "voice audio: no device opens; the call goes on, retrying"
                );
                self.outage = Some(Outage {
                    since: Instant::now(),
                    tries: 1,
                    failure: failure.clone(),
                });
            }
        }
        self.set_state(DeviceState::Lost(failure.error));
        self.schedule();
    }

    async fn stop_streams(&mut self) {
        if let Some(running) = self.running.take() {
            self.stable_at = None;
            let _ = shutdown_streams(running.streams).await;
        }
    }

    /// The next retry, after the current pause, which doubles.
    fn schedule(&mut self) {
        self.next = Some(Instant::now() + self.retry.next_pause());
    }

    fn set_state(&mut self, state: DeviceState) {
        let was = *self.state.borrow();
        let first = !self.announced && !matches!(state, DeviceState::Lost(_));
        if first {
            self.announced = true;
        }
        if was == state && !first {
            return;
        }
        match state {
            DeviceState::Fallback => {
                tracing::warn!("voice audio: a selected device is unavailable; using the default");
            }
            DeviceState::NoMicrophone => {
                tracing::warn!("voice audio: no microphone; the call is heard, this device silent");
            }
            DeviceState::Ready => tracing::info!("voice audio: the selected devices run"),
            DeviceState::Lost(_) => {}
        }
        if was == state {
            return;
        }
        self.state.send_replace(state);
        (self.changed)();
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The fault the running streams report; pending while none run or once
/// they stopped without one.
async fn next_fault(running: &mut Option<Running>) -> VoiceAudioFailure {
    let Some(fault) = running.as_mut().and_then(|running| running.fault.as_mut()) else {
        return std::future::pending().await;
    };
    let reported = fault.await;
    if let Some(running) = running.as_mut() {
        running.fault = None;
    }
    match reported {
        Ok(failure) => failure,
        Err(_) => std::future::pending().await,
    }
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// `chosen` with every device `listed` does not hold given to the system
/// default; `chosen` itself when the devices could not be listed.
fn present_selection(
    chosen: &VoiceDeviceSelection,
    listed: Option<&VoiceAudioDevices>,
) -> VoiceDeviceSelection {
    let Some(listed) = listed else {
        return chosen.clone();
    };
    let present = |id: &Option<String>, devices: &[VoiceAudioDevice]| {
        id.clone()
            .filter(|id| devices.iter().any(|device| device.id == *id))
    };
    VoiceDeviceSelection {
        input_device_id: present(&chosen.input_device_id, &listed.inputs),
        output_device_id: present(&chosen.output_device_id, &listed.outputs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str) -> VoiceAudioDevice {
        VoiceAudioDevice {
            id: id.to_owned(),
            name: id.to_owned(),
            is_default: false,
        }
    }

    #[test]
    fn a_missing_device_gives_way_to_the_default_of_its_direction_only() {
        let chosen = VoiceDeviceSelection {
            input_device_id: Some("headset-mic".to_owned()),
            output_device_id: Some("headset".to_owned()),
        };
        let listed = VoiceAudioDevices {
            inputs: vec![device("mic")],
            outputs: vec![device("headset"), device("speakers")],
        };
        assert_eq!(
            present_selection(&chosen, Some(&listed)),
            VoiceDeviceSelection {
                input_device_id: None,
                output_device_id: Some("headset".to_owned()),
            }
        );
        assert_eq!(
            present_selection(&chosen, None),
            chosen,
            "unlisted: as chosen"
        );
        assert_eq!(
            present_selection(&VoiceDeviceSelection::default(), Some(&listed)),
            VoiceDeviceSelection::default()
        );
    }

    /// The 0.0.1 report sat on a 60 s pause: in a call the pause doubles from 250 ms and stops
    /// at 5 s, and a device change or a selection starts it over.
    #[test]
    fn retries_pause_250_ms_doubling_to_at_most_5_s_and_start_over_on_reset() {
        let mut schedule = RetrySchedule::new();
        let pauses: Vec<u64> = (0..8).map(|_| millis(schedule.next_pause())).collect();
        assert_eq!(pauses, [250, 500, 1_000, 2_000, 4_000, 5_000, 5_000, 5_000]);
        schedule.reset();
        assert_eq!(schedule.next_pause(), FIRST_RETRY);
        assert!(MAX_RETRY <= Duration::from_secs(5));
    }

    #[test]
    fn try_again_has_something_to_try_only_without_working_devices() {
        assert!(DeviceState::Lost(VoiceAudioError::Failed).needs_retry());
        assert!(DeviceState::NoMicrophone.needs_retry());
        assert!(!DeviceState::Ready.needs_retry());
        assert!(!DeviceState::Fallback.needs_retry());
    }

    #[test]
    fn a_state_crosses_the_bridge_by_its_code() {
        assert_eq!(DeviceState::Ready.code(), "ready");
        assert_eq!(DeviceState::Fallback.code(), "fallback");
        assert_eq!(DeviceState::NoMicrophone.code(), "no_microphone");
        assert_eq!(
            DeviceState::Lost(VoiceAudioError::DeviceBusy).code(),
            "lost"
        );
    }
}
