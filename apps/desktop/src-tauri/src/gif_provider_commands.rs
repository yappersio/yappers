//! The user's own GIF provider key and the GIPHY calls made with it.
//!
//! The key never leaves Rust after it is saved: the webview asks whether one is
//! saved, saves a new one, clears it, or asks for a page. No handler logs the
//! key or returns it.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{GifKeyTestResponse, GifPageRequest, GifPageResponse};

/// Saves a provider key in this account's settings store.
#[tauri::command]
pub fn gif_provider_key_set(
    state: Active,
    provider: String,
    key: String,
) -> Result<(), CommandError> {
    state
        .gif_provider_key_set(&provider, &key)
        .map_err(Into::into)
}

/// Whether this account has a saved key for the provider.
#[tauri::command]
pub fn gif_provider_key_presence(state: Active, provider: String) -> Result<bool, CommandError> {
    state
        .gif_provider_key_presence(&provider)
        .map_err(Into::into)
}

/// Removes this account's saved key for the provider.
#[tauri::command]
pub fn gif_provider_key_clear(state: Active, provider: String) -> Result<(), CommandError> {
    state.gif_provider_key_clear(&provider).map_err(Into::into)
}

/// One trending or search page, fetched here with the saved key.
#[tauri::command]
pub async fn gif_provider_page(
    state: Active,
    request: GifPageRequest,
) -> Result<GifPageResponse, CommandError> {
    state.gif_provider_page(request).await.map_err(Into::into)
}

/// Sends one test search with a candidate key, without saving it.
#[tauri::command]
pub async fn gif_provider_key_test(
    state: Active,
    provider: String,
    key: String,
) -> Result<GifKeyTestResponse, CommandError> {
    state
        .gif_provider_key_test(&provider, &key)
        .await
        .map_err(Into::into)
}
