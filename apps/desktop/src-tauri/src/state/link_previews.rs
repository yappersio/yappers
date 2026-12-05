//! Link previews (`hub_core::link_preview`): the device choice the host keeps and enforces,
//! so a renderer cannot make the host fetch what the user turned off (M10), and the previews
//! this account attaches to the links it sends.
//!
//! The choice in effect (`previews`) is two things: whether this device builds a preview for a
//! link it sends, and whether it shows the previews other people embedded in theirs. Building
//! one asks a mailbox host's link preview service over its own iroh ALPN
//! (`hub_app::fetch_outgoing_link_preview`); this device never fetches the site itself, and a
//! reader never fetches anything for a preview. Private mode builds none at all (`allowed`).
//! An unreadable file means previews off.
//!
//! A link is asked of the preview service only when its message is sent (RT-1): nothing a
//! composer holds as a draft leaves the device. A send waits at most [`SEND_WAIT`] for the
//! preview and otherwise goes without it.
use super::{
    DesktopState, DesktopStateError,
    settings_file::{read_settings_file, write_settings_file},
};
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const FILE: &str = "link-previews.json";
/// How long a send waits for a preview still on its way before it goes without one.
const SEND_WAIT: Duration = Duration::from_secs(2);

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
        *self.choice.lock_unpoisoned()
    }

    fn save(&self, enabled: bool) -> Result<(), DesktopStateError> {
        write_settings_file(
            &self.path,
            &Saved {
                link_previews: enabled,
            },
        )
        .map_err(|_| DesktopStateError::LinkPreviewsUnavailable)?;
        *self.choice.lock_unpoisoned() = Some(enabled);
        Ok(())
    }
}

/// A message's embedded link preview as the timeline draws it: sender-written text, already
/// checked by `hub_app::readable_link_preview` (its url one written in the message, every text
/// clean). `thumbnail` names one of the message's attachments by index, which the row shows in
/// the card and not as a file. Sent only for a message that has one.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinkPreviewSnapshot {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<u8>,
}

impl From<&hub_core::link_preview::LinkPreview> for LinkPreviewSnapshot {
    fn from(preview: &hub_core::link_preview::LinkPreview) -> Self {
        Self {
            url: preview.url.as_str().to_owned(),
            title: preview
                .title
                .as_ref()
                .map(|value| value.as_str().to_owned()),
            description: preview
                .description
                .as_ref()
                .map(|value| value.as_str().to_owned()),
            site_name: preview
                .site_name
                .as_ref()
                .map(|value| value.as_str().to_owned()),
            thumbnail: preview.thumbnail,
        }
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

    /// Whether a link preview may be built now: previews on and Private mode off.
    pub fn link_previews_allowed(&self) -> bool {
        self.link_previews_get().allowed
    }

    /// The preview to attach to a message saying `text`, asked at send time: its first
    /// previewable link's, fetched within [`SEND_WAIT`]. `None` while previews may not be
    /// built, for a text without such a link, and whenever the preview service did not answer
    /// in time.
    pub(super) async fn outgoing_link_preview(
        &self,
        text: &str,
    ) -> Option<hub_app::OutgoingLinkPreview> {
        if !self.link_previews_allowed() {
            return None;
        }
        let url = hub_core::link_preview::first_previewable_url(text)?.to_owned();
        tokio::time::timeout(SEND_WAIT, self.fetch_outgoing_link_preview(url))
            .await
            .ok()
            .flatten()
    }

    /// Asks this account's mailbox hosts for `url`'s preview, never the site.
    async fn fetch_outgoing_link_preview(
        &self,
        url: String,
    ) -> Option<hub_app::OutgoingLinkPreview> {
        if !self.link_previews_allowed() {
            return None;
        }
        let endpoint = {
            self.open_network_content().await;
            let mut network = self.network.lock().await;
            network.account_endpoint(Arc::clone(&self.app)).await.ok()?
        };
        let hosts = self.app.link_preview_hosts();
        // Record what is sent: the url without its fragment.
        #[cfg(any(feature = "swarm-hooks", feature = "runtime-e2e"))]
        let sent = hub_core::link_preview::preview_request_url(&url);
        #[cfg(feature = "swarm-hooks")]
        super::swarm_coverage::note_link_preview_fetch(sent);
        #[cfg(feature = "runtime-e2e")]
        crate::runtime_e2e::capture_outbound("link-preview", sent);
        hub_app::fetch_outgoing_link_preview(&endpoint, &hosts, &url).await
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
