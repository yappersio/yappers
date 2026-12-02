//! What the community relay and mailbox list needs from an account's state:
//! where its cache lives, whether this device may fetch directly, what the
//! person selected, and which mailbox pins it already trusts.
//!
//! The cache is per account (`community-catalog.json` in its data folder), so
//! wiping an account wipes it; the list itself is public and re-verified on
//! every read.

use std::path::PathBuf;

use hub_net::{EndpointMode, RelayChoice};

use super::mailbox_settings::{MailboxCatalogSource, MailboxTestResponse};
use super::{DesktopState, RelayTestResponse, encode_id};

/// A latency check of a listed (not chosen) relay or mailbox was refused before
/// anything was dialed: privacy mode and the local-only network never contact
/// a service the person has not chosen.
pub(crate) const COMMUNITY_CHECK_REFUSED: &str = "community_check_private";

const COMMUNITY_CATALOG_FILE: &str = "community-catalog.json";

impl DesktopState {
    /// This account's cache file.
    pub(crate) fn community_catalog_path(&self) -> PathBuf {
        self.app.store().data_dir().join(COMMUNITY_CATALOG_FILE)
    }

    /// The endpoint mode the connection privacy setting chooses: only the
    /// standard mode may fetch the list directly.
    pub(crate) fn community_catalog_mode(&self) -> EndpointMode {
        self.connection_privacy.mode()
    }

    /// The custom relays this device uses, canonical, in the order given.
    pub(crate) fn community_selected_relays(&self) -> Vec<String> {
        match self.relay_settings.choice().configured() {
            RelayChoice::Custom(custom) => custom.urls().iter().map(ToString::to_string).collect(),
            _ => Vec::new(),
        }
    }

    /// The mailbox stores the account uses, as lowercase hex.
    pub(crate) fn community_selected_mailboxes(&self) -> Vec<String> {
        let mut stores: Vec<String> = self
            .app
            .mailbox_providers()
            .unwrap_or_default()
            .into_iter()
            .map(|store| encode_id(store.as_bytes()))
            .collect();
        for source in self.mailbox_selected_pins() {
            let store = encode_id(source.store_id.as_bytes());
            if !stores.contains(&store) {
                stores.push(store);
            }
        }
        stores
    }

    /// Whether this device may contact a listed service it has not chosen,
    /// read from the connection setting now: the standard mode only.
    pub(crate) fn community_check_allowed(&self) -> bool {
        self.connection_privacy.mode() == EndpointMode::Public
    }

    /// The relay test for a community list entry: refused before any dial
    /// unless [`Self::community_check_allowed`]. Typed custom relays keep
    /// using [`Self::test_relay`] as they always did.
    pub(crate) async fn community_check_relay(
        &self,
        url: String,
    ) -> Result<RelayTestResponse, &'static str> {
        if !self.community_check_allowed() {
            return Err(COMMUNITY_CHECK_REFUSED);
        }
        Ok(self.test_relay(url).await)
    }

    /// The mailbox test for a community list entry, refused the same way.
    pub(crate) async fn community_check_mailbox(
        &self,
        source: MailboxCatalogSource,
    ) -> Result<MailboxTestResponse, &'static str> {
        if !self.community_check_allowed() {
            return Err(COMMUNITY_CHECK_REFUSED);
        }
        Ok(self.test_mailbox(source).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_in(mode: Option<EndpointMode>) -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let mut state = DesktopState::open(Some(directory.path())).unwrap();
        state.connection_privacy.mode_override = mode;
        (directory, state)
    }

    #[tokio::test]
    async fn a_catalog_check_is_refused_in_privacy_mode_and_on_the_local_network() {
        for mode in [EndpointMode::RelayOnly, EndpointMode::LocalOnly] {
            let (_directory, state) = state_in(Some(mode));
            assert!(!state.community_check_allowed());
            assert_eq!(
                state
                    .community_check_relay("https://relay.example.org".to_owned())
                    .await
                    .err(),
                Some(COMMUNITY_CHECK_REFUSED),
                "{mode:?}"
            );
            let source = crate::state::mailbox_settings::catalog_tests::source(1);
            assert_eq!(
                state.community_check_mailbox(source).await.err(),
                Some(COMMUNITY_CHECK_REFUSED),
                "{mode:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_catalog_check_runs_in_the_standard_mode() {
        let (_directory, state) = state_in(None);
        assert!(state.community_check_allowed());
        // An address the relay rules refuse answers without dialing anything.
        let answer = state
            .community_check_relay("not a relay".to_owned())
            .await
            .expect("the standard mode allows the check");
        let answer = serde_json::to_value(answer).unwrap();
        assert_eq!(answer["ok"], false);
        assert_ne!(answer["error"], COMMUNITY_CHECK_REFUSED);
    }
}
