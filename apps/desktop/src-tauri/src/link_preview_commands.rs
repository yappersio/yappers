//! Link previews as Tauri commands: a Space join preview for an invite link,
//! a join link or a Space code (test round 1, T8, `state/join_preview.rs`),
//! and the link preview setting. Nothing here fetches a site: a message's preview
//! is built by its sender at send time (`state/link_previews.rs`) through a
//! mailbox host's preview service, and a reader only shows it. The host builds
//! none while previews are off or Private mode is on (M10).

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{LinkPreviewsResponse, ScopedJoinPreviewResponse};

/// Whether a join preview is refused for the host's link preview setting: Private mode and
/// previews turned off refuse the looks a card makes by itself. A look the user asked for (a
/// link typed, pasted, scanned or deep-linked into the join dialog, or a "Load preview" click)
/// is never refused: it dials what joining would dial, through the same network and privacy
/// settings, and joining reveals the same to the host.
fn join_preview_refused(previews_allowed: bool, user_asked: bool) -> bool {
    !previews_allowed && !user_asked
}

/// M-06: `user_asked` is true when the user asked for the preview (the join dialog's own input,
/// or a "Load preview" click on a card that read `needsClick`); a card showing itself
/// leaves it out, and names in `from_friend` the friend who sent the link in
/// a direct message, if one did ([`hub_app::ScopedPreviewDial::FromFriend`]).
#[tauri::command]
pub async fn scoped_preview_join(
    link_or_code: String,
    user_asked: Option<bool>,
    from_friend: Option<String>,
    state: Active,
) -> Result<ScopedJoinPreviewResponse, CommandError> {
    // Private mode refuses every preview a card makes by itself, as it does for a sent link's.
    if join_preview_refused(state.link_previews_allowed(), user_asked.unwrap_or(false)) {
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

#[cfg(test)]
mod tests {
    use super::join_preview_refused;

    /// The user's own input is never refused; a card's own look is, while previews are off.
    #[test]
    fn user_asked_join_preview_is_never_refused() {
        assert!(!join_preview_refused(false, true));
        assert!(!join_preview_refused(true, true));
        assert!(!join_preview_refused(true, false));
        assert!(join_preview_refused(false, false));
    }

    /// A reader never fetches a message's link: the direct-fetch commands and the
    /// receiver-side fetcher are gone, and no command asks for a preview before a send.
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
        assert!(!commands.contains("link_preview_prepare"));
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in ["link_image.rs", "link_image_tests.rs", "link_metadata.rs"] {
            assert!(!source.join(file).exists(), "{file} is back");
        }
    }
}
