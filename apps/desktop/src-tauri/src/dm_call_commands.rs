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
//!   optional local authority explanation. Only the entry is persisted.

use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::broadcast::error::RecvError;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, DmCallLogResponse, DmCallOwnerDto, DmCallStartResponse, DmCallStateResponse,
    incoming_ring,
};

pub(crate) const DM_CALL_INCOMING_EVENT: &str = "dm-call-incoming";
pub(crate) const DM_CALL_CHANGED_EVENT: &str = "dm-call-changed";
pub(crate) const DM_CALL_ENDED_EVENT: &str = "dm-call-ended";

#[tauri::command]
pub async fn dm_call_start(
    peer_account_id: String,
    owner: DmCallOwnerDto,
    state: State<'_, DesktopState>,
) -> Result<DmCallStartResponse, CommandError> {
    state
        .dm_call_start(peer_account_id, owner)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_accept(
    call_id: String,
    owner: DmCallOwnerDto,
    state: State<'_, DesktopState>,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_accept(call_id, owner)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_decline(
    call_id: String,
    owner: DmCallOwnerDto,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<DmCallStateResponse, CommandError> {
    state
        .dm_call_set_flags(call_id, owner, muted, deafened)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn dm_call_state(
    state: State<'_, DesktopState>,
) -> Result<DmCallStateResponse, CommandError> {
    state.dm_call_state().await.map_err(Into::into)
}

#[tauri::command]
pub fn dm_call_log(
    peer_account_id: String,
    state: State<'_, DesktopState>,
) -> Result<DmCallLogResponse, CommandError> {
    state.dm_call_log(peer_account_id).map_err(Into::into)
}

/// Starts the task that turns DM call changes into the desktop's DM call
/// events (see the module doc); it ends once a subscription closed.
pub(crate) fn spawn_events(app: AppHandle) {
    let (mut calls, mut media, mut ended) = {
        let state = app.state::<DesktopState>();
        (
            state.subscribe_dm_call(),
            state.subscribe_dm_call_media(),
            state.subscribe_dm_call_ended(),
        )
    };
    tauri::async_runtime::spawn(async move {
        let mut announced = None;
        loop {
            tokio::select! {
                changed = calls.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let ring = incoming_ring(*calls.borrow_and_update());
                    if let Some(ring) = ring.filter(|ring| announced.as_ref() != Some(ring)) {
                        let _ = app.emit(DM_CALL_INCOMING_EVENT, &ring);
                        announced = Some(ring);
                    }
                    emit_state(&app).await;
                }
                changed = media.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    emit_state(&app).await;
                }
                entry = ended.recv() => match entry {
                    Ok(entry) => {
                        if app.state::<DesktopState>().dm_call_notice_is_current(&entry.owner) {
                            let _ = app.emit(DM_CALL_ENDED_EVENT, entry);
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
async fn emit_state(app: &AppHandle) {
    let state = app.state::<DesktopState>();
    if let Ok(response) = state.dm_call_state().await {
        let _ = app.emit(DM_CALL_CHANGED_EVENT, response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dm_call_events_have_stable_names() {
        assert_eq!(DM_CALL_INCOMING_EVENT, "dm-call-incoming");
        assert_eq!(DM_CALL_CHANGED_EVENT, "dm-call-changed");
        assert_eq!(DM_CALL_ENDED_EVENT, "dm-call-ended");
    }
}
