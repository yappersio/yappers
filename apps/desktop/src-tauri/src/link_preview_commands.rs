//! Link previews as Tauri commands: a Space join preview for an invite link,
//! a join link or a Space code (test round 1, T8, `state/join_preview.rs`),
//! the link preview setting, and the preview of a link the user is about to
//! send (`state/link_previews.rs`), built through a mailbox host's preview
//! service. Nothing here fetches a site: a message's preview is embedded by
//! its sender, and a reader only shows it. The host builds none while
//! previews are off or Private mode is on (M10), whatever the renderer asks.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{LinkPreviewsResponse, ScopedJoinPreviewResponse};

/// M-06: `user_asked` is true when the user asked for the preview (a "Load
/// preview" click on a card that read `needsClick`); a card showing itself
/// leaves it out, and names in `from_friend` the friend who sent the link in
/// a direct message, if one did ([`hub_app::ScopedPreviewDial::FromFriend`]).
#[tauri::command]
pub async fn scoped_preview_join(
    link_or_code: String,
    user_asked: Option<bool>,
    from_friend: Option<String>,
    state: Active,
) -> Result<ScopedJoinPreviewResponse, CommandError> {
    // Private mode refuses every preview, as it does for a sent link's. This path used to dial
    // while the host reported `allowed: false`.
    if !state.link_previews_allowed() {
        return Err(CommandError::from_code("link_previews_off"));
    }
    let from_friend = from_friend
        .as_deref()
        .map(crate::state::parse_account_id)
        .transpose()?;
    let dial = match (user_asked.unwrap_or(false), from_friend) {
        (true, _) => hub_app::ScopedPreviewDial::UserAsked,
        (false, Some(friend)) => hub_app::ScopedPreviewDial::FromFriend(friend),
        (false, None) => hub_app::ScopedPreviewDial::Unasked,
    };
    state
        .scoped_preview_join(link_or_code, dial)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub fn link_previews_get(state: Active) -> LinkPreviewsResponse {
    state.link_previews_get()
}

#[tauri::command]
pub async fn link_previews_set(
    enabled: bool,
    state: Active,
) -> Result<LinkPreviewsResponse, CommandError> {
    state.link_previews_set(enabled).map_err(Into::into)
}

/// Prepares the preview of `url`, a link the user is typing, so the send finds it ready
/// (`state/link_previews.rs`): asked of this account's mailbox hosts, never the site, and
/// nothing at all while previews are off or Private mode is on. Answers nothing; a send that
/// finds no preview goes without one.
#[tauri::command]
pub async fn link_preview_prepare(url: String, state: Active) -> Result<(), CommandError> {
    state.link_preview_prepare(url).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// A reader never fetches a message's link: the direct-fetch commands and the
    /// receiver-side fetcher are gone, and the only link preview command left asks the
    /// mailbox hosts' preview service for a link this account sends.
    #[test]
    fn no_direct_link_fetch_remains() {
        let commands = include_str!("lib.rs");
        for gone in [
            "fetch_link_image",
            "cancel_link_image",
            "fetch_link_metadata",
            "fetch_link_media",
            "mod link_image",
            "mod link_metadata",
        ] {
            assert!(!commands.contains(gone), "{gone} is still wired");
        }
        assert!(commands.contains("link_preview_commands::link_preview_prepare"));
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in ["link_image.rs", "link_image_tests.rs", "link_metadata.rs"] {
            assert!(!source.join(file).exists(), "{file} is back");
        }
    }
}
