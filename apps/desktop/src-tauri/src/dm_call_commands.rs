//! DM voice call Tauri commands and events (`docs/design/dm-calls.md`).
//! Each command forwards straight to its `DesktopState` method; see
//! `state/dm_calls.rs` for the media, the call log, the DTOs and the error
//! codes.
//!
//! ## Events
//!
//! Fed by subscriptions, never by polling:
//!
//! - `dm-call-incoming` when a ring starts here: the call id, the caller's
//!   account and since when it rings;
//! - `dm-call-changed` with the whole DM call state
//!   ([`DmCallStateResponse`]) at every change of the call or its media;
//! - `dm-call-ended` with the call's captured owner, unchanged log entry and
//!   optional local authority explanation. Only the entry is persisted;
//! - `dm-call-speaking` with who speaks in the call
//!   ([`DmCallSpeakersResponse`]) whenever that or the call changes, held to
//!   at most one per [`VOICE_EVENT_INTERVAL`] as a voice channel's speaking
//!   event is (`scoped_voice_commands.rs`).
//!
//! The friend's volume here is their voice volume, set and read with the
//! voice channel's `scoped_voice_set_peer_volume` and
//! `scoped_voice_peer_volumes`: it applies to the call's media as well.

use tauri::AppHandle;
use tokio::{sync::broadcast::error::RecvError, time::Instant};

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::scoped_voice_commands::{EventThrottle, VOICE_EVENT_INTERVAL, until};
use crate::state::{
    DesktopState, DmCallLogResponse, DmCallOwnerDto, DmCallSpeakersResponse, DmCallStartResponse,
    DmCallStateResponse, incoming_ring,
};

pub(crate) const DM_CALL_INCOMING_EVENT: &str = "dm-call-incoming";
pub(crate) const DM_CALL_CHANGED_EVENT: &str = "dm-call-changed";
pub(crate) const DM_CALL_ENDED_EVENT: &str = "dm-call-ended";
pub(crate) const DM_CALL_SPEAKING_EVENT: &str = "dm-call-speaking";

#[tauri::command]
pub async fn dm_call_start(
    peer_account_id: String,
    owner: DmCallOwnerDto,
    video: bool,
    state: Active,
) -> Result<DmCallStartResponse, CommandError> {
    state
        .dm_call_start(peer_account_id, owner, video)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_accept(
    call_id: String,
    owner: DmCallOwnerDto,
    video: bool,
    state: Active,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_accept(call_id, owner, video)
        .await
        .map_err(Into::into)
}

/// The webview's OS permission step after a lock-screen or CallKit answer (#187): the granted
/// devices open on the call's media; a refusal keeps the connected call muted.
#[tauri::command]
pub async fn dm_call_accept_permission(
    call_id: String,
    owner: DmCallOwnerDto,
    granted: bool,
    camera: bool,
    state: Active,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_accept_permission(call_id, owner, granted, camera)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_decline(
    call_id: String,
    owner: DmCallOwnerDto,
    state: Active,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_decline(call_id, owner)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_hang_up(
    call_id: String,
    owner: DmCallOwnerDto,
    state: Active,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_hang_up(call_id, owner)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_set_flags(
    call_id: String,
    owner: DmCallOwnerDto,
    muted: bool,
    deafened: bool,
    state: Active,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_set_flags(call_id, owner, muted, deafened)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_state(state: Active) -> Result<DmCallStateResponse, CommandError> {
    state.dm_call_state().await.map_err(Into::into)
}

#[tauri::command]
pub fn dm_call_speakers(state: Active) -> DmCallSpeakersResponse {
    state.dm_call_speakers()
}

#[tauri::command]
pub fn dm_call_log(
    peer_account_id: String,
    state: Active,
) -> Result<DmCallLogResponse, CommandError> {
    state.dm_call_log(peer_account_id).map_err(Into::into)
}

/// Starts the task that turns DM call changes into the desktop's DM call
/// events (see the module doc); it ends once a subscription closed.
pub(crate) fn spawn_events(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let (mut calls, mut media, mut speaking, mut ended) = (
        state.subscribe_dm_call(),
        state.subscribe_dm_call_media(),
        state.subscribe_dm_call_speaking(),
        state.subscribe_dm_call_ended(),
    );
    runtime.spawn("dm-call-events", async move {
        let mut announced = None;
        let mut speakers_throttle = EventThrottle::new(VOICE_EVENT_INTERVAL);
        loop {
            tokio::select! {
                changed = calls.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let ring = incoming_ring(*calls.borrow_and_update());
                    if let Some(ring) = ring.filter(|ring| announced.as_ref() != Some(ring)) {
                        crate::account_events::emit_account(&app, state.event_session_id(), DM_CALL_INCOMING_EVENT, &ring);
                        announced = Some(ring);
                    }
                    emit_state(&app, &state).await;
                    if speakers_throttle.change(Instant::now()) {
                        emit_speakers(&app, &state);
                    }
                }
                changed = media.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    emit_state(&app, &state).await;
                }
                changed = speaking.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    if speakers_throttle.change(Instant::now()) {
                        emit_speakers(&app, &state);
                    }
                }
                () = until(speakers_throttle.due()) => {
                    if speakers_throttle.fire(Instant::now()) {
                        emit_speakers(&app, &state);
                    }
                }
                entry = ended.recv() => match entry {
                    Ok(entry) => {
                        if state.dm_call_notice_is_current(&entry.owner) {
                            crate::account_events::emit_account(&app, state.event_session_id(), DM_CALL_ENDED_EVENT, &entry);
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                },
            }
        }
    });
}

/// Sends the DM call state as it is now.
async fn emit_state(app: &AppHandle, state: &DesktopState) {
    if let Ok(response) = state.dm_call_state().await {
        crate::account_events::emit_account(
            app,
            state.event_session_id(),
            DM_CALL_CHANGED_EVENT,
            &response,
        );
    }
}

/// Sends who speaks in the call as it is now.
fn emit_speakers(app: &AppHandle, state: &DesktopState) {
    let speakers = state.dm_call_speakers();
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        DM_CALL_SPEAKING_EVENT,
        &speakers,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dm_call_events_have_stable_names() {
        assert_eq!(DM_CALL_INCOMING_EVENT, "dm-call-incoming");
        assert_eq!(DM_CALL_CHANGED_EVENT, "dm-call-changed");
        assert_eq!(DM_CALL_ENDED_EVENT, "dm-call-ended");
        assert_eq!(DM_CALL_SPEAKING_EVENT, "dm-call-speaking");
    }
}
