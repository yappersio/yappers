//! The local per-friend poke mute list.
//!
//! It is stored only on this device (`poke-settings.json`, sealed like the
//! other documents that name people). A friend is never told of a mute; the
//! sender only observes that pokes do not arrive.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Mutex,
};

use hub_core::{ids::AccountId, sync::LockExt};
use serde::{Deserialize, Serialize};

use super::settings_file::{read_sealed_settings_file, write_sealed_settings_file};
use super::{DesktopState, DesktopStateError, StartupAccount, encode_id, parse_account_id};

pub(crate) const POKE_SETTINGS_FILE: &str = "poke-settings.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredPokeSettings {
    /// Account ids in lowercase hex, sorted.
    #[serde(default)]
    muted_peers: Vec<String>,
}

pub(super) struct DesktopPokeSettings {
    path: PathBuf,
    muted: Mutex<BTreeSet<AccountId>>,
}

impl DesktopPokeSettings {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(POKE_SETTINGS_FILE);
        let stored = match read_sealed_settings_file::<StoredPokeSettings>(&path) {
            Ok(stored) => stored.unwrap_or_default(),
            Err(error) => {
                eprintln!("Hub desktop poke settings unreadable; no friend is muted: {error}");
                StoredPokeSettings::default()
            }
        };
        let muted = stored
            .muted_peers
            .iter()
            .filter_map(|peer| parse_account_id(peer).ok())
            .collect();
        Self {
            path,
            muted: Mutex::new(muted),
        }
    }

    pub(super) fn is_muted(&self, peer: AccountId) -> bool {
        self.muted.lock_unpoisoned().contains(&peer)
    }

    pub(super) fn list(&self) -> BTreeSet<AccountId> {
        self.muted.lock_unpoisoned().clone()
    }

    /// Persists the choice and applies it for this run; a failed write leaves
    /// the old list in place and reports the failure.
    pub(super) fn set(&self, peer: AccountId, muted: bool) -> Result<(), DesktopStateError> {
        let mut current = self.muted.lock_unpoisoned();
        let mut next = current.clone();
        if muted {
            next.insert(peer);
        } else {
            next.remove(&peer);
        }
        let stored = StoredPokeSettings {
            muted_peers: next.iter().map(|peer| encode_id(peer.as_bytes())).collect(),
        };
        write_sealed_settings_file(&self.path, &stored)
            .map_err(|_| DesktopStateError::PokeSettingsUnavailable)?;
        *current = next;
        Ok(())
    }

    /// Drops the mutes of peers `keep` no longer names, in the same pass as an
    /// unfriend, and persists the shorter list when it changed.
    pub(super) fn prune(
        &self,
        keep: impl Fn(AccountId) -> bool,
    ) -> Result<bool, DesktopStateError> {
        let mut current = self.muted.lock_unpoisoned();
        let next: BTreeSet<AccountId> =
            current.iter().copied().filter(|peer| keep(*peer)).collect();
        if next == *current {
            return Ok(false);
        }
        let stored = StoredPokeSettings {
            muted_peers: next.iter().map(|peer| encode_id(peer.as_bytes())).collect(),
        };
        write_sealed_settings_file(&self.path, &stored)
            .map_err(|_| DesktopStateError::PokeSettingsUnavailable)?;
        *current = next;
        Ok(true)
    }

    /// Applies every stored mute to a freshly opened app.
    pub(super) fn apply(&self, app: &hub_app::HubApp, account: AccountId) {
        for peer in self.list() {
            app.set_dm_poke_muted(account, peer, true);
        }
    }
}

impl DesktopState {
    /// Applies the stored poke mutes and the profile opt-in to this device's
    /// running receiver; harmless before the account or network is ready.
    pub(super) fn apply_poke_settings(&self) {
        let account = match &*self
            .account
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            StartupAccount::Ready(identity) => identity.account_id(),
            _ => return,
        };
        self.poke_settings.apply(&self.app, account);
        self.app.sync_dm_poke_acceptance(account);
    }

    /// A relationship change drops the persisted mutes of peers no longer accepted.
    pub(crate) fn prune_poke_mutes(&self) {
        let account = match &*self
            .account
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            StartupAccount::Ready(identity) => identity.account_id(),
            _ => return,
        };
        let Some(view) = self
            .app
            .store()
            .account_views()
            .current_view(account)
            .ok()
            .flatten()
        else {
            return;
        };
        let accepted: BTreeSet<AccountId> = view
            .contacts()
            .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        if let Err(error) = self.poke_settings.prune(|peer| accepted.contains(&peer)) {
            tracing::warn!(?error, "poke mutes were not pruned after an unfriend");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutes_persist_whole_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let peer = AccountId::from_bytes([7; 32]);
        let settings = DesktopPokeSettings::open(directory.path());
        assert!(!settings.is_muted(peer));
        settings.set(peer, true).unwrap();
        assert!(settings.is_muted(peer));
        let reopened = DesktopPokeSettings::open(directory.path());
        assert!(reopened.is_muted(peer));
        reopened.set(peer, false).unwrap();
        assert!(!reopened.is_muted(peer));
        assert!(!DesktopPokeSettings::open(directory.path()).is_muted(peer));
    }

    #[test]
    fn pruning_an_unfriended_peer_persists_the_shorter_list() {
        let directory = tempfile::tempdir().unwrap();
        let kept = AccountId::from_bytes([7; 32]);
        let gone = AccountId::from_bytes([8; 32]);
        let settings = DesktopPokeSettings::open(directory.path());
        settings.set(kept, true).unwrap();
        settings.set(gone, true).unwrap();
        assert!(settings.prune(|peer| peer == kept).unwrap());
        assert!(settings.is_muted(kept));
        assert!(!settings.is_muted(gone));
        let reopened = DesktopPokeSettings::open(directory.path());
        assert!(reopened.is_muted(kept));
        assert!(!reopened.is_muted(gone));
        assert!(!reopened.prune(|peer| peer == kept).unwrap());
    }
}
