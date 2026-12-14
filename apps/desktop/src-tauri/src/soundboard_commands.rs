//! Soundboard S4 Tauri commands and event (2026-11-18 design, section 7.1):
//! the default pack (`soundboard_pack.rs`), a Space's sound pack
//! (`state/scoped_space_sounds.rs`), the soundboard's settings and favourites
//! (`state/scoped_voice/soundboard.rs`), and playing and previewing sounds
//! (`state/scoped_voice/soundboard_play.rs`). Each command forwards straight
//! to its owner, which holds the DTOs and error mapping.
//!
//! ## Event
//!
//! `soundboard-played` carries every play this device sends or hears, in any
//! call ([`SoundboardPlayedEvent`]); a reader that falls behind loses the
//! oldest. `soundboard-personal-clip` says how each personal clip a call asked
//! for ended: fetched, or unreachable ([`PersonalClipEvent`]).

use tauri::{AppHandle, Manager};
use tokio::sync::broadcast::error::RecvError;

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::soundboard_pack::{DefaultSoundDto, default_clips, default_pack};
use crate::state::{
    DesktopState, PersonalClipEvent, PersonalSoundDto, SoundRefDto, SoundboardAddResultDto,
    SoundboardPlayedEvent, SoundboardPreviewDto, SoundboardSettings, SpaceSoundDto,
};

pub(crate) const SOUNDBOARD_PLAYED_EVENT: &str = "soundboard-played";
pub(crate) const SOUNDBOARD_PERSONAL_CLIP_EVENT: &str = "soundboard-personal-clip";

/// Registers the default pack's clips with the account's app, then turns its
/// plays into the `soundboard-played` event until the account closes.
pub(crate) fn spawn_events(
    app: AppHandle,
    runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
) {
    let state = std::sync::Arc::clone(runtime.state());
    let mut plays = state.subscribe_soundboard_played();
    let mut clips = state.subscribe_personal_clips();
    let clip_app = app.clone();
    let clip_state = std::sync::Arc::clone(&state);
    runtime.spawn("soundboard-personal-clips", async move {
        loop {
            match clips.recv().await {
                Ok(outcome) => crate::account_events::emit_account(
                    &clip_app,
                    clip_state.event_session_id(),
                    SOUNDBOARD_PERSONAL_CLIP_EVENT,
                    &PersonalClipEvent::of(outcome),
                ),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
    runtime.spawn("soundboard-events", async move {
        let clips = default_clips(app.path().resource_dir().ok()).await;
        state.set_default_sound_clips(clips.clone());
        loop {
            match plays.recv().await {
                Ok(event) => emit_played(&app, &state, &event),
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
}

fn emit_played(app: &AppHandle, state: &DesktopState, event: &SoundboardPlayedEvent) {
    crate::account_events::emit_account(
        app,
        state.event_session_id(),
        SOUNDBOARD_PLAYED_EVENT,
        event,
    );
}

/// The default pack, with which clips this install holds.
#[tauri::command]
pub async fn soundboard_default_pack(app: AppHandle) -> Vec<DefaultSoundDto> {
    default_pack(default_clips(app.path().resource_dir().ok()).await)
}

#[tauri::command]
pub async fn scoped_space_sounds(
    space_id: String,
    state: Active,
) -> Result<Vec<SpaceSoundDto>, CommandError> {
    state
        .scoped_space_sounds(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_add_space_sound(
    space_id: String,
    name: String,
    emoji: Option<String>,
    source_base64: String,
    trim_start_ms: u16,
    trim_end_ms: u16,
    state: Active,
) -> Result<SoundboardAddResultDto, CommandError> {
    state
        .scoped_add_space_sound(
            space_id,
            name,
            emoji,
            source_base64,
            trim_start_ms,
            trim_end_ms,
        )
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_update_space_sound(
    space_id: String,
    sound_id: String,
    name: String,
    emoji: Option<String>,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_update_space_sound(space_id, sound_id, name, emoji)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_remove_space_sound(
    space_id: String,
    sound_id: String,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_remove_space_sound(space_id, sound_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_fetch_space_sound(
    space_id: String,
    sound_id: String,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_fetch_space_sound(space_id, sound_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_space_personal_sounds(
    space_id: String,
    state: Active,
) -> Result<bool, CommandError> {
    state
        .scoped_space_personal_sounds(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_space_personal_sounds(
    space_id: String,
    allowed: bool,
    state: Active,
) -> Result<(), CommandError> {
    state
        .scoped_set_space_personal_sounds(space_id, allowed)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn personal_sounds(state: Active) -> Result<Vec<PersonalSoundDto>, CommandError> {
    state.personal_sounds().await.map_err(Into::into)
}

#[tauri::command]
pub async fn add_personal_sound(
    name: String,
    emoji: Option<String>,
    source_base64: String,
    trim_start_ms: u16,
    trim_end_ms: u16,
    state: Active,
) -> Result<PersonalSoundDto, CommandError> {
    state
        .add_personal_sound(name, emoji, source_base64, trim_start_ms, trim_end_ms)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn update_personal_sound(
    clip_hash: String,
    name: String,
    emoji: Option<String>,
    state: Active,
) -> Result<(), CommandError> {
    state
        .update_personal_sound(clip_hash, name, emoji)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn remove_personal_sound(clip_hash: String, state: Active) -> Result<(), CommandError> {
    state
        .remove_personal_sound(clip_hash)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn fetch_personal_sound(clip_hash: String, state: Active) -> Result<(), CommandError> {
    state
        .fetch_personal_sound(clip_hash)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn soundboard_settings(state: Active) -> SoundboardSettings {
    state.soundboard_settings()
}

#[tauri::command]
pub async fn soundboard_set_settings(
    settings: SoundboardSettings,
    state: Active,
) -> Result<SoundboardSettings, CommandError> {
    state
        .soundboard_set_settings(settings)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn soundboard_favourites(state: Active) -> Vec<SoundRefDto> {
    state.soundboard_favourites()
}

#[tauri::command]
pub async fn soundboard_set_favourites(
    favourites: Vec<SoundRefDto>,
    state: Active,
) -> Result<Vec<SoundRefDto>, CommandError> {
    state
        .soundboard_set_favourites(favourites)
        .map_err(Into::into)
}

#[tauri::command]
pub async fn soundboard_play(sound: SoundRefDto, state: Active) -> Result<(), CommandError> {
    state.soundboard_play(sound).await.map_err(Into::into)
}

#[tauri::command]
pub async fn soundboard_preview(
    sound: SoundRefDto,
    state: Active,
) -> Result<SoundboardPreviewDto, CommandError> {
    state.soundboard_preview(sound).await.map_err(Into::into)
}

#[tauri::command]
pub async fn soundboard_preview_source(
    source_base64: String,
    trim_start_ms: u16,
    trim_end_ms: u16,
    state: Active,
) -> Result<SoundboardPreviewDto, CommandError> {
    state
        .soundboard_preview_source(source_base64, trim_start_ms, trim_end_ms)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn soundboard_stop_preview(state: Active) -> Result<(), CommandError> {
    state.soundboard_stop_preview().await.map_err(Into::into)
}
