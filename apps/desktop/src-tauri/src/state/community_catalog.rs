//! What the community relay and mailbox list needs from an account's state:
//! where its cache lives, whether this device may fetch directly, what the
//! person selected, and which mailbox pins it already trusts.
//!
//! The cache is per account (`community-catalog.json` in its data folder), so
//! wiping an account wipes it; the list itself is public and re-verified on
//! every read.

use std::path::PathBuf;

use hub_net::{EndpointMode, RelayChoice};

use super::{DesktopState, encode_id};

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
}
