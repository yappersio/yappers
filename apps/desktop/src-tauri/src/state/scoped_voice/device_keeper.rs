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
//! is listed again ([`DeviceState::Fallback`]); devices that do not open at
//! all leave the media without them ([`DeviceState::Lost`]) and are tried
//! again. Retries pause [`FIRST_RETRY`] at first and twice as long each
//! time, up to [`MAX_RETRY`]; streams that faulted after running
//! [`STABLE_RUN`] reopen at once, as a changed system default does.
//! Selecting other devices goes through the same task, so a switch that
//! fails never stops the media either.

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
    VoiceAudioDevice, VoiceAudioDevices, VoiceAudioError, VoiceAudioPurpose, VoiceAudioStreams,
    VoiceDeviceSelection, next_audio_session,
};

use super::{DesktopVoice, shutdown_streams};

/// The pause before the first retry, doubled after each until [`MAX_RETRY`].
const FIRST_RETRY: Duration = Duration::from_millis(250);
/// The longest pause between two tries while a device is missing or lost: the backoff doubles
/// up to it, and the system's own device change (`devices_changed`) tries at once meanwhile
/// (code review P5 #7).
const MAX_RETRY: Duration = Duration::from_secs(60);
/// Streams that ran this long before a fault reopen at once.
const STABLE_RUN: Duration = Duration::from_secs(5);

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
        let mut keeper = Keeper {
            voice: Arc::downgrade(voice),
            handle,
            purpose,
            session: session_key,
            chosen: devices,
            running: None,
            state,
            changed: Box::new(changed),
            retry: FIRST_RETRY,
            next: None,
        };
        keeper.attempt().await;
        let (commands, commands_rx) = mpsc::unbounded_channel();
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

    /// Shuts the devices down and waits until they are.
    /// The system's audio devices changed: a missing or lost device is tried again now.
    pub(in crate::state) fn devices_changed(&self) {
        let _ = self.commands.send(Command::DevicesChanged);
    }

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
    /// The pause before the next retry is scheduled.
    retry: Duration,
    /// When the devices are tried again: after a failure, and while the
    /// default stands in.
    next: Option<Instant>,
}

/// Streams open now.
struct Running {
    streams: Box<dyn VoiceAudioStreams>,
    /// Taken once it answered, so it is never polled again.
    fault: Option<oneshot::Receiver<VoiceAudioError>>,
    opened_at: Instant,
}

impl Keeper {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        loop {
            let next = self.next;
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(Command::Select(devices, answer)) => {
                        self.chosen = devices;
                        self.retry = FIRST_RETRY;
                        self.stop_streams().await;
                        self.attempt().await;
                        let _ = answer.send(*self.state.borrow());
                    }
                    Some(Command::DevicesChanged) => {
                        if *self.state.borrow() != DeviceState::Ready {
                            self.retry = FIRST_RETRY;
                            self.retry_due().await;
                        }
                    }
                    Some(Command::Shutdown) | None => break,
                },
                () = self.handle.stopped() => break,
                error = next_fault(&mut self.running) => self.faulted(error).await,
                () = until(next) => self.retry_due().await,
            }
        }
        self.stop_streams().await;
    }

    /// The running streams stopped on `error`.
    async fn faulted(&mut self, error: VoiceAudioError) {
        let stable = self
            .running
            .as_ref()
            .is_some_and(|running| running.opened_at.elapsed() >= STABLE_RUN);
        self.stop_streams().await;
        tracing::debug!(?error, stable, "voice audio: the devices failed");
        if stable {
            self.retry = FIRST_RETRY;
            self.attempt().await;
        } else {
            self.set_state(DeviceState::Lost(error));
            self.schedule();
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
    /// system default.
    async fn attempt(&mut self) {
        self.next = None;
        let Some(voice) = self.voice.upgrade() else {
            return;
        };
        if self.handle.is_stopped() {
            return;
        }
        let listed = voice.listed_devices().await;
        let present = present_selection(&self.chosen, listed.as_ref());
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
                    self.running = Some(Running {
                        streams,
                        fault: Some(faults),
                        opened_at: Instant::now(),
                    });
                    if !microphone {
                        self.set_state(DeviceState::NoMicrophone);
                        self.schedule();
                    } else if selection == self.chosen {
                        self.set_state(DeviceState::Ready);
                    } else {
                        self.set_state(DeviceState::Fallback);
                        self.schedule();
                    }
                    return;
                }
                Err(error) => failure = failure.or(Some(error)),
            }
        }
        self.set_state(DeviceState::Lost(
            failure.unwrap_or(VoiceAudioError::Failed),
        ));
        self.schedule();
    }

    async fn stop_streams(&mut self) {
        if let Some(running) = self.running.take() {
            let _ = shutdown_streams(running.streams).await;
        }
    }

    /// The next retry, after the current pause, which doubles.
    fn schedule(&mut self) {
        self.next = Some(Instant::now() + self.retry);
        self.retry = (self.retry * 2).min(MAX_RETRY);
    }

    fn set_state(&self, state: DeviceState) {
        let was = *self.state.borrow();
        if was == state {
            return;
        }
        match state {
            DeviceState::Lost(error) if !matches!(was, DeviceState::Lost(_)) => {
                tracing::warn!(?error, "voice audio: no device opens; the call goes on");
            }
            DeviceState::Fallback => {
                tracing::warn!("voice audio: a selected device is missing; using the default");
            }
            DeviceState::NoMicrophone => {
                tracing::warn!("voice audio: no microphone; the call is heard, this device silent");
            }
            DeviceState::Ready => tracing::info!("voice audio: the selected devices run"),
            DeviceState::Lost(_) => {}
        }
        self.state.send_replace(state);
        (self.changed)();
    }
}

/// The fault the running streams report; pending while none run or once
/// they stopped without one.
async fn next_fault(running: &mut Option<Running>) -> VoiceAudioError {
    let Some(fault) = running.as_mut().and_then(|running| running.fault.as_mut()) else {
        return std::future::pending().await;
    };
    let reported = fault.await;
    if let Some(running) = running.as_mut() {
        running.fault = None;
    }
    match reported {
        Ok(error) => error,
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
