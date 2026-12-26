//! Voice channel Tauri commands and events (plan slice V8). Each command
//! forwards straight to its `DesktopState` method; see
//! `state/scoped_voice.rs` for the media lifecycle, DTOs and error mapping.
//!
//! ## Events
//!
//! Participants and their flags reach the frontend as the existing
//! `app-state-changed` event's `spaceChannel` invalidation, which voice
//! presence already publishes for every change of who is in a channel or of
//! their flags. This module adds four events, fed by subscriptions and never
//! by polling:
//!
//! - `scoped-voice-changed` invalidates: `{ "kind": "state" }` at every
//!   change of the local voice state (joined, left, flags, push-to-talk,
//!   devices, media attached, detached or failed, the AI switch and the
//!   voice gate's sensitivity, and how a large call stands: on forwarders,
//!   relaying, or a notice), `{ "kind": "links" }` when this device's
//!   voice links change; the frontend asks `scoped_voice_state` or
//!   `scoped_voice_participants` again.
//! - `scoped-voice-speaking` carries the current speaking set
//!   ([`ScopedVoiceSpeakersResponse`]) whenever it changes.
//! - `scoped-voice-level` carries the microphone test's input level
//!   ([`ScopedVoiceLevel`]), about twenty times a second while the test runs
//!   and its level moves.
//! - `scoped-voice-mic-test` carries how the microphone test stands
//!   ([`ScopedVoiceMicTestResponse`]) whenever that changes: a call took the
//!   devices, a device failed or stopped.
//!
//! The links and speaking events are each held to at most one per
//! [`VOICE_EVENT_INTERVAL`]: a change inside the interval is sent once the
//! interval has passed, reading the state as it is then. The level event is
//! not held: the microphone test paces it itself.

use std::time::Duration;

use serde::Serialize;
use tauri::AppHandle;
use tokio::{sync::watch, time::Instant};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{
    ScopedVoiceDevicesResponse, ScopedVoiceLevel, ScopedVoiceMicTestResponse,
    ScopedVoiceParticipantsResponse, ScopedVoicePeerVolumeResponse, ScopedVoicePeerVolumesResponse,
    ScopedVoiceSpeakersResponse, ScopedVoiceStateResponse, ScopedVoiceTransmitResponse,
};

pub(crate) const VOICE_CHANGED_EVENT: &str = "scoped-voice-changed";
pub(crate) const VOICE_SPEAKING_EVENT: &str = "scoped-voice-speaking";
pub(crate) const VOICE_LEVEL_EVENT: &str = "scoped-voice-level";
pub(crate) const VOICE_MIC_TEST_EVENT: &str = "scoped-voice-mic-test";

/// The least time between two links events, and between two speaking
/// events: ten a second at most.
pub(crate) const VOICE_EVENT_INTERVAL: Duration = Duration::from_millis(100);

/// The webview saw the system's audio devices change (code review P5 #7).
#[tauri::command]
pub async fn voice_devices_changed(state: Active) -> Result<(), CommandError> {
    state.voice_devices_changed().await;
    Ok(())
}

#[tauri::command]
pub async fn scoped_voice_devices(
    state: Active,
) -> Result<ScopedVoiceDevicesResponse, CommandError> {
    state.scoped_voice_devices().await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_voice_select_devices(
    input_device_id: Option<String>,
    output_device_id: Option<String>,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_voice_select_devices(input_device_id, output_device_id)
        .await
        .map_err(Into::into)
}

/// Once joined, the Space's sound pack clips this device lacks are fetched in
/// the background (soundboard, design 2.5).
#[tauri::command]
pub async fn scoped_voice_join(
    space_id: String,
    channel_id: String,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    let joined = state
        .scoped_voice_join(space_id.clone(), channel_id)
        .await?;
    state.state().prefetch_space_sounds(&space_id);
    Ok(joined)
}

#[tauri::command]
pub async fn scoped_voice_leave(state: Active) -> Result<ScopedVoiceStateResponse, CommandError> {
    state.scoped_voice_leave().await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_voice_set_flags(
    muted: bool,
    deafened: bool,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_voice_set_flags(muted, deafened)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_voice_set_push_to_talk(
    enabled: bool,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_voice_set_push_to_talk(enabled)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_voice_set_noise_suppression(
    enabled: bool,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_voice_set_noise_suppression(enabled)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_voice_set_system_echo(
    enabled: bool,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_voice_set_system_echo(enabled)
        .await
        .map_err(Into::into)
}

/// `commit` keeps the sensitivity across restarts; without it, a slider being
/// dragged only applies it.
#[tauri::command]
pub async fn scoped_voice_set_input_sensitivity(
    percent: u8,
    commit: bool,
    state: Active,
) -> Result<ScopedVoiceStateResponse, CommandError> {
    state
        .scoped_voice_set_input_sensitivity(percent, commit)
        .await
        .map_err(Into::into)
}

/// Turns the microphone test on or off, and hearing oneself with it.
#[tauri::command]
pub async fn scoped_voice_mic_test(
    active: bool,
    hearing: bool,
    state: Active,
) -> Result<ScopedVoiceMicTestResponse, CommandError> {
    Ok(state.scoped_voice_mic_test(active, hearing).await)
}

#[tauri::command]
pub async fn scoped_voice_peer_volumes(
    state: Active,
) -> Result<ScopedVoicePeerVolumesResponse, CommandError> {
    Ok(state.scoped_voice_peer_volumes().await)
}

/// `commit` keeps the volume on this machine; without it, a slider being
/// dragged only applies it.
#[tauri::command]
pub async fn scoped_voice_set_peer_volume(
    account_id: String,
    gain_percent: u16,
    muted: bool,
    commit: bool,
    state: Active,
) -> Result<ScopedVoicePeerVolumeResponse, CommandError> {
    state
        .scoped_voice_set_peer_volume(account_id, gain_percent, muted, commit)
        .await
        .map_err(Into::into)
}

/// Lock-free, so it answers at once on the main thread.
#[tauri::command]
pub fn scoped_voice_set_transmit(held: bool, state: Active) -> ScopedVoiceTransmitResponse {
    state.scoped_voice_set_transmit(held)
}

#[tauri::command]
pub async fn scoped_voice_state(state: Active) -> Result<ScopedVoiceStateResponse, CommandError> {
    state.scoped_voice_state().await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_voice_participants(
    space_id: String,
    channel_id: String,
    state: Active,
) -> Result<ScopedVoiceParticipantsResponse, CommandError> {
    state
        .scoped_voice_participants(space_id, channel_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub fn scoped_voice_speakers(state: Active) -> ScopedVoiceSpeakersResponse {
    state.scoped_voice_speakers()
}

/// "Try another route" in a call on forwarders; `false` without voice
/// media.
#[tauri::command]
pub fn scoped_voice_try_another_route(state: Active) -> bool {
    state.scoped_voice_try_another_route()
}

/// The `scoped-voice-changed` event's payload: which query to ask again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum VoiceChangedEvent {
    State,
    Links,
}

/// Holds one kind of event to at most one per interval (see the module
/// doc's "Events"); a DM call's speaking event is held the same way.
#[derive(Debug)]
pub(crate) struct EventThrottle {
    interval: Duration,
    last: Option<Instant>,
    held: bool,
}

impl EventThrottle {
    pub(crate) const fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
            held: false,
        }
    }

    /// Takes a change at `now`: `true` when its event goes out now, `false`
    /// when it waits for [`Self::due`].
    pub(crate) fn change(&mut self, now: Instant) -> bool {
        if self.last.is_some_and(|last| now < last + self.interval) {
            self.held = true;
            return false;
        }
        self.last = Some(now);
        self.held = false;
        true
    }

    /// When a held change's event goes out, if one is held.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.last
            .filter(|_| self.held)
            .map(|last| last + self.interval)
    }

    /// Takes the time `now`: `true` when a held change's event goes out now.
    pub(crate) fn fire(&mut self, now: Instant) -> bool {
        if self.due().is_some_and(|due| due <= now) {
            self.last = Some(now);
            self.held = false;
            return true;
        }
        false
    }
}

/// One step of the events task, decided inside its `select!` and handled
/// outside it.
enum EventStep {
    State,
    Links,
    Speakers,
    Level,
    MicTest,
    Due,
    /// A subscription's sender is gone.
    Closed(Subscription),
}

#[derive(Clone, Copy)]
enum Subscription {
    State,
    Call,
    Links,
    Speakers,
    Level,
    MicTest,
}

/// Starts the task that turns voice changes into the desktop's voice events
/// (see the module doc's "Events"); it ends once every subscription closed.
pub(crate) fn spawn_events(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let (mut changes, mut call, mut links, mut speakers, mut level, mut mic_test) = (
        Some(state.subscribe_voice_changes()),
        Some(state.subscribe_voice_call()),
        Some(state.subscribe_voice_links()),
        Some(state.subscribe_voice_speakers()),
        Some(state.subscribe_voice_level()),
        Some(state.subscribe_mic_test()),
    );
    runtime.spawn("scoped-voice-events", async move {
        let mut links_throttle = EventThrottle::new(VOICE_EVENT_INTERVAL);
        let mut speakers_throttle = EventThrottle::new(VOICE_EVENT_INTERVAL);
        while changes.is_some()
            || call.is_some()
            || links.is_some()
            || speakers.is_some()
            || level.is_some()
            || mic_test.is_some()
        {
            let due = [links_throttle.due(), speakers_throttle.due()]
                .into_iter()
                .flatten()
                .min();
            let step = tokio::select! {
                changed = next_change(&mut changes) => {
                    if changed { EventStep::State } else { EventStep::Closed(Subscription::State) }
                }
                // How a large call stands is part of the voice state.
                changed = next_change(&mut call) => {
                    if changed { EventStep::State } else { EventStep::Closed(Subscription::Call) }
                }
                changed = next_change(&mut links) => {
                    if changed { EventStep::Links } else { EventStep::Closed(Subscription::Links) }
                }
                changed = next_change(&mut speakers) => {
                    if changed {
                        EventStep::Speakers
                    } else {
                        EventStep::Closed(Subscription::Speakers)
                    }
                }
                changed = next_change(&mut level) => {
                    if changed { EventStep::Level } else { EventStep::Closed(Subscription::Level) }
                }
                changed = next_change(&mut mic_test) => {
                    if changed {
                        EventStep::MicTest
                    } else {
                        EventStep::Closed(Subscription::MicTest)
                    }
                }
                () = until(due) => EventStep::Due,
            };
            let now = Instant::now();
            match step {
                EventStep::State => emit_changed(&app, &state, VoiceChangedEvent::State),
                EventStep::Links => {
                    if links_throttle.change(now) {
                        emit_changed(&app, &state, VoiceChangedEvent::Links);
                    }
                }
                EventStep::Speakers => {
                    if speakers_throttle.change(now) {
                        emit_speakers(&app, &state);
                    }
                }
                EventStep::Level => {
                    if let Some(level) = &level {
                        let payload: ScopedVoiceLevel = *level.borrow();
                        crate::account_events::emit_account(
                            &app,
                            state.event_session_id(),
                            VOICE_LEVEL_EVENT,
                            &payload,
                        );
                    }
                }
                EventStep::MicTest => {
                    if let Some(mic_test) = &mic_test {
                        let payload: ScopedVoiceMicTestResponse = *mic_test.borrow();
                        crate::account_events::emit_account(
                            &app,
                            state.event_session_id(),
                            VOICE_MIC_TEST_EVENT,
                            &payload,
                        );
                    }
                }
                EventStep::Due => {
                    if links_throttle.fire(now) {
                        emit_changed(&app, &state, VoiceChangedEvent::Links);
                    }
                    if speakers_throttle.fire(now) {
                        emit_speakers(&app, &state);
                    }
                }
                // A closed subscription resolves at once on every poll: it
                // is followed no more.
                EventStep::Closed(Subscription::State) => changes = None,
                EventStep::Closed(Subscription::Call) => call = None,
                EventStep::Closed(Subscription::Links) => links = None,
                EventStep::Closed(Subscription::Speakers) => speakers = None,
                EventStep::Closed(Subscription::Level) => level = None,
                EventStep::Closed(Subscription::MicTest) => mic_test = None,
            }
        }
    });
}

fn emit_changed(app: &AppHandle, state: &crate::state::DesktopState, event: VoiceChangedEvent) {
    crate::account_events::emit_account(app, state.event_session_id(), VOICE_CHANGED_EVENT, &event);
}

/// Sends the speaking set as it is now.
fn emit_speakers(app: &AppHandle, state: &crate::state::DesktopState) {
    let speakers = state.scoped_voice_speakers();
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        VOICE_SPEAKING_EVENT,
        &speakers,
    );
}

/// Whether `receiver`'s value changed; `false` once its sender is gone, and
/// never resolves without a receiver.
async fn next_change<T>(receiver: &mut Option<watch::Receiver<T>>) -> bool {
    match receiver {
        Some(receiver) => receiver.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

/// Resolves at `deadline`, or never without one.
pub(crate) async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_inside_the_interval_waits_for_it_and_goes_out_once() {
        let start = Instant::now();
        let interval = Duration::from_millis(100);
        let mut throttle = EventThrottle::new(interval);
        assert!(throttle.change(start), "the first change goes out at once");
        assert_eq!(throttle.due(), None);

        assert!(!throttle.change(start + Duration::from_millis(30)));
        assert!(!throttle.change(start + Duration::from_millis(60)));
        assert_eq!(throttle.due(), Some(start + interval));
        assert!(!throttle.fire(start + Duration::from_millis(99)));
        assert!(throttle.fire(start + interval), "held changes go out once");
        assert_eq!(throttle.due(), None);
        assert!(!throttle.fire(start + Duration::from_millis(300)));

        assert!(
            throttle.change(start + Duration::from_millis(250)),
            "a change after a quiet interval goes out at once"
        );
    }

    #[test]
    fn at_most_ten_events_a_second_go_out_under_a_change_every_frame() {
        let start = Instant::now();
        let mut throttle = EventThrottle::new(VOICE_EVENT_INTERVAL);
        let mut sent = 0;
        for frame in 0..50_u64 {
            let now = start + Duration::from_millis(20 * frame);
            if throttle.fire(now) {
                sent += 1;
            }
            if throttle.change(now) {
                sent += 1;
            }
        }
        assert!(sent <= 10, "{sent} events in one second");
    }

    #[test]
    fn a_voice_changed_event_names_what_to_ask_again() {
        assert_eq!(
            serde_json::to_value(VoiceChangedEvent::State).unwrap(),
            serde_json::json!({ "kind": "state" })
        );
        assert_eq!(
            serde_json::to_value(VoiceChangedEvent::Links).unwrap(),
            serde_json::json!({ "kind": "links" })
        );
    }

    #[test]
    fn the_microphone_test_events_have_stable_names_and_payloads() {
        assert_eq!(VOICE_LEVEL_EVENT, "scoped-voice-level");
        assert_eq!(VOICE_MIC_TEST_EVENT, "scoped-voice-mic-test");
        assert_eq!(
            serde_json::to_value(ScopedVoiceLevel::default()).unwrap(),
            serde_json::json!({ "level": 0.0, "open": false })
        );
        assert_eq!(
            serde_json::to_value(ScopedVoiceMicTestResponse::default()).unwrap(),
            serde_json::json!({
                "active": false, "hearing": false, "source": null, "error": null
            })
        );
    }
}
