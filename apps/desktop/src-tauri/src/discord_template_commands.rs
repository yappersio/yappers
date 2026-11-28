//! The Discord template import's commands (`discord_template.rs`): a
//! preview on a person's action, then Create from that preview.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::discord_template::{
    self, DiscordTemplateCreated, DiscordTemplatePreview, DiscordTemplatePreviewRequest,
};

/// Reads a pasted template link and previews the Space it makes. In Private
/// mode it is refused `discord_template_privacy_required` before any request
/// until the person confirms the IP notice.
#[tauri::command]
pub(crate) async fn discord_template_preview(
    state: Active,
    request: DiscordTemplatePreviewRequest,
) -> Result<DiscordTemplatePreview, CommandError> {
    discord_template::preview(&state, request).await
}

/// Builds the last previewed template as a new Space named `name`.
#[tauri::command]
pub(crate) async fn discord_template_create(
    state: Active,
    code: String,
    name: String,
) -> Result<DiscordTemplateCreated, CommandError> {
    discord_template::create(&state, &code, &name).await
}
