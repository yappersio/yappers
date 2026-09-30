//! Scoped-room desktop commands for the Space's word filter and its review
//! queue (test round 1, T34): beside `scoped_moderation_commands.rs` rather
//! than folding into that file. Each forwards straight to its
//! `DesktopState` method; see `state/scoped_word_filter.rs` for the guards,
//! DTOs, wire names and error mapping.

use tauri::State;

use crate::commands::CommandError;
use crate::state::{
    DesktopState, ScopedHeldMessagesResponse, ScopedOperationResponse, ScopedOperationsResponse,
    ScopedOutgoingTextCheckResponse, ScopedWordFilterEntryInput, ScopedWordFilterPresetInput,
    ScopedWordFilterResponse,
};

#[tauri::command]
pub async fn scoped_word_filter(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedWordFilterResponse, CommandError> {
    state.scoped_word_filter(space_id).await.map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_word_filter(
    space_id: String,
    entries: Vec<ScopedWordFilterEntryInput>,
    presets: Vec<ScopedWordFilterPresetInput>,
    hold_days: u8,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationsResponse, CommandError> {
    state
        .scoped_set_word_filter(space_id, entries, presets, hold_days)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_held_messages(
    space_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedHeldMessagesResponse, CommandError> {
    state
        .scoped_held_messages(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_approve_message(
    space_id: String,
    channel_id: String,
    create_operation_id: String,
    revision_operation_id: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_approve_message(
            space_id,
            channel_id,
            create_operation_id,
            revision_operation_id,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_check_outgoing_text(
    space_id: String,
    text: String,
    state: State<'_, DesktopState>,
) -> Result<ScopedOutgoingTextCheckResponse, CommandError> {
    state
        .scoped_check_outgoing_text(space_id, text)
        .await
        .map_err(Into::into)
}
