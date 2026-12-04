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
//! A composer asks for a link's preview as the user types it ([`DesktopState::link_preview_prepare`]),
//! so the send finds it ready; a send waits at most [`SEND_WAIT`] for one still on its way and
//! otherwise goes without it. Prepared previews are kept per account, at most
//! [`PREPARED_PREVIEWS`] of them, for [`PREPARED_FOR`]; a link that got none is asked again
//! after [`NO_PREVIEW_FOR`].
use super::{
    DesktopState, DesktopStateError,
    settings_file::{read_settings_file, write_settings_file},
};
use hub_core::sync::LockExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FILE: &str = "link-previews.json";
/// The most prepared previews one account keeps.
const PREPARED_PREVIEWS: usize = 32;
/// How long a prepared preview is kept for a send.
const PREPARED_FOR: Duration = Duration::from_secs(10 * 60);
/// How long a send waits for a preview still on its way before it goes without one.
const SEND_WAIT: Duration = Duration::from_secs(2);
/// How long a link that got no preview stays without one before it is asked again.
const NO_PREVIEW_FOR: Duration = Duration::from_secs(5);

/// One link's preview, fetched once and shared by the composer's prepare and the send.
type PreparedPreview = Arc<tokio::sync::OnceCell<Option<hub_app::OutgoingLinkPreview>>>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    link_previews: bool,
}

pub(super) struct DesktopLinkPreviews {
    path: PathBuf,
    /// The user's explicit choice; `None` follows the connection privacy.
    choice: Mutex<Option<bool>>,
    /// Previews prepared for links this account is about to send, newest last.
    prepared: Mutex<VecDeque<(String, Instant, PreparedPreview)>>,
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
            prepared: Mutex::new(VecDeque::new()),
        }
    }

    /// The prepared preview of `url`, a new empty one when none is kept or it is stale.
    fn prepared(&self, url: &str, now: Instant) -> PreparedPreview {
        let mut prepared = self.prepared.lock_unpoisoned();
        // Only a preview is kept for long; a link that got none is asked again soon.
        prepared.retain(|(_, at, cell)| {
            let age = now.saturating_duration_since(*at);
            match cell.get() {
                Some(None) => age < NO_PREVIEW_FOR,
                _ => age < PREPARED_FOR,
            }
        });
        if let Some((_, _, cell)) = prepared.iter().find(|(held, _, _)| held == url) {
            return Arc::clone(cell);
        }
        let cell = PreparedPreview::default();
        prepared.push_back((url.to_owned(), now, Arc::clone(&cell)));
        while prepared.len() > PREPARED_PREVIEWS {
            prepared.pop_front();
        }
        cell
    }

    /// Forgets every prepared preview (previews turned off, or Private mode on).
    pub(super) fn forget_prepared(&self) {
        self.prepared.lock_unpoisoned().clear();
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
        if !enabled {
            self.link_previews.forget_prepared();
        }
        Ok(self.link_previews_get())
    }

    /// Whether a link preview may be built now: previews on and Private mode off.
    pub fn link_previews_allowed(&self) -> bool {
        self.link_previews_get().allowed
    }

    /// Prepares the preview of `url`, a link the user is typing, so a send finds it ready.
    /// Nothing happens while previews may not be built, or for a url no preview names.
    pub async fn link_preview_prepare(&self, url: String) {
        if !self.link_previews_allowed() || !hub_core::link_preview::preview_url_is_valid(&url) {
            return;
        }
        let cell = self.link_previews.prepared(&url, Instant::now());
        cell.get_or_init(|| self.fetch_outgoing_link_preview(url))
            .await;
    }

    /// The preview to attach to a message saying `text`: its first previewable link's, once
    /// prepared or fetched within [`SEND_WAIT`]. `None` while previews may not be built, for a
    /// text without such a link, and whenever the preview service did not answer in time.
    pub(super) async fn outgoing_link_preview(
        &self,
        text: &str,
    ) -> Option<hub_app::OutgoingLinkPreview> {
        if !self.link_previews_allowed() {
            return None;
        }
        let url = hub_core::link_preview::first_previewable_url(text)?.to_owned();
        let cell = self.link_previews.prepared(&url, Instant::now());
        tokio::time::timeout(
            SEND_WAIT,
            cell.get_or_init(|| self.fetch_outgoing_link_preview(url)),
        )
        .await
        .ok()
        .and_then(Option::clone)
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
        #[cfg(feature = "swarm-hooks")]
        super::swarm_coverage::note_link_preview_fetch(&url);
        #[cfg(feature = "runtime-e2e")]
        crate::runtime_e2e::capture_outbound("link-preview", &url);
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

    #[tokio::test]
    async fn only_a_preview_is_kept_and_a_missing_one_is_asked_again_soon() {
        let dir = tempfile::tempdir().unwrap();
        let previews = DesktopLinkPreviews::open(dir.path());
        let start = Instant::now();
        let none = previews.prepared("https://a.example/", start);
        none.get_or_init(|| async { None }).await;
        let some = previews.prepared("https://b.example/", start);
        let preview = hub_core::link_preview::LinkPreview::from_parts(
            "https://b.example/",
            Some("B"),
            None,
            None,
            None,
        )
        .unwrap();
        some.get_or_init(|| async {
            Some(hub_app::OutgoingLinkPreview {
                preview,
                thumbnail: None,
            })
        })
        .await;
        let later = start + NO_PREVIEW_FOR + Duration::from_secs(1);
        assert!(
            previews
                .prepared("https://a.example/", later)
                .get()
                .is_none(),
            "a missing preview is asked again"
        );
        assert!(
            previews
                .prepared("https://b.example/", later)
                .get()
                .is_some_and(Option::is_some),
            "a preview is kept"
        );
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
