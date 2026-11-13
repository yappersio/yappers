//! Whether link previews (embedded images, player metadata, direct media) may
//! fetch at all: a device choice the host keeps and enforces, so a renderer
//! cannot make the host fetch what the user turned off (M10). Private mode
//! refuses every fetch, since a preview tells the site this device's address.
//! An unreadable file means previews off.
use super::{
    DesktopState, DesktopStateError,
    settings_file::{read_settings_file, write_settings_file},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

const FILE: &str = "link-previews.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    link_previews: bool,
}

pub(super) struct DesktopLinkPreviews {
    path: PathBuf,
    /// The user's explicit choice; `None` follows the connection privacy.
    choice: Mutex<Option<bool>>,
}

impl DesktopLinkPreviews {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let choice = match read_settings_file::<Saved>(&path) {
            Ok(saved) => saved.map(|saved| saved.link_previews),
            Err(error) => {
                tracing::warn!(%error, "link preview setting could not be read; previews off");
                Some(false)
            }
        };
        Self {
            path,
            choice: Mutex::new(choice),
        }
    }

    fn choice(&self) -> Option<bool> {
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, enabled: bool) -> Result<(), DesktopStateError> {
        write_settings_file(
            &self.path,
            &Saved {
                link_previews: enabled,
            },
        )
        .map_err(|_| DesktopStateError::LinkPreviewsUnavailable)?;
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = Some(enabled);
        Ok(())
    }
}

/// `previews`: the choice in effect (the explicit one, else on in Standard
/// and off in Private). `allowed`: whether the host fetches at all, which is
/// never in Private mode.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreviewsResponse {
    pub previews: bool,
    pub choice: Option<bool>,
    pub allowed: bool,
}

impl DesktopState {
    pub fn link_previews_get(&self) -> LinkPreviewsResponse {
        let choice = self.link_previews.choice();
        let private = self.connection_privacy.is_private();
        let previews = choice.unwrap_or(!private);
        LinkPreviewsResponse {
            previews,
            choice,
            allowed: previews && !private,
        }
    }

    pub fn link_previews_set(
        &self,
        enabled: bool,
    ) -> Result<LinkPreviewsResponse, DesktopStateError> {
        self.link_previews.save(enabled)?;
        Ok(self.link_previews_get())
    }

    /// Whether a link preview fetch may go out now.
    pub fn link_previews_allowed(&self) -> bool {
        self.link_previews_get().allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ConnectionPrivacy;

    #[tokio::test]
    async fn previews_follow_the_choice_and_private_mode_refuses_every_fetch() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert!(state.link_previews_allowed(), "Standard defaults on");
        state.link_previews_set(false).unwrap();
        assert!(!state.link_previews_allowed());
        state.link_previews_set(true).unwrap();
        assert!(state.link_previews_allowed());
        state
            .connection_privacy_set(ConnectionPrivacy::Private)
            .await
            .unwrap();
        let response = state.link_previews_get();
        assert!(response.previews, "the explicit choice is kept");
        assert!(!response.allowed, "Private mode never fetches");
        drop(state);
        let reopened = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(reopened.link_previews_get().choice, Some(true));
        assert!(!reopened.link_previews_allowed());
    }

    #[test]
    fn an_unreadable_setting_means_previews_off() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{broken").unwrap();
        assert_eq!(DesktopLinkPreviews::open(dir.path()).choice(), Some(false));
        let fresh = tempfile::tempdir().unwrap();
        assert_eq!(DesktopLinkPreviews::open(fresh.path()).choice(), None);
    }
}
