//! Owner decision 2026-12-05: after any restore -- from the words alone, a backup file, or a
//! friend's copy -- every restored friend gets exactly one "Request history" on its own. The
//! friend still approves it on their side. A 0.0.3 export can silently omit rows, even in a
//! sequence without missing parts. No saved coverage timestamp proves a continuous range.
//!
//! The asks wait while a backup may still bring history (a restored device's search for its
//! friends' copy, at most [`SETTLE_AFTER_MS`]); a friend not re-linked yet is asked once it is
//! a friend again, for as long as a restored device's backup search may run
//! ([`ASK_WINDOW_MS`]). Who was asked is kept in the store, so a restart never asks twice.
use std::collections::BTreeMap;

use hub_core::{ids::AccountId, wire::ContactState};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_store::RestoreHistoryAsks;

use crate::{
    HubApp,
    dm_history_share::{self, DmHistoryShareError},
};

/// How long a restored device's asks wait for a backup to bring history before they go out
/// without it: the foreground of its backup search.
pub(crate) const SETTLE_AFTER_MS: u64 = super::backup_search::FOREGROUND_MS;

/// How long after its restore a friend is still asked: the backup search's window, in which a
/// restored device re-links its friends.
pub(crate) const ASK_WINDOW_MS: u64 = super::backup_search::SEARCH_WINDOW_MS;

/// What one pass of the restore's asks did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RestoreHistoryAskPass {
    /// Friends asked in this pass.
    pub asked: usize,
    /// While the asks still wait for a backup: when they stop waiting.
    pub settles_at_ms: Option<u64>,
}

#[cfg(test)]
tokio::task_local! { static FAIL_ASK_SAVE: (); }

impl HubApp {
    #[cfg(test)]
    pub(crate) async fn fail_file_ask_save<F: std::future::Future>(replay: F) -> F::Output {
        FAIL_ASK_SAVE.scope((), replay).await
    }

    /// A restore began at `now_ms`: every friend is asked afresh, once. `settled` when no
    /// backup is still coming that could bring history first.
    pub(crate) fn arm_restore_history_asks(&self, now_ms: u64, settled: bool) {
        if let Err(error) = self.store().restore_history_asks().and_then(|_| {
            self.store()
                .write_restore_history_asks(&RestoreHistoryAsks {
                    armed_at_ms: now_ms,
                    settled,
                    ..Default::default()
                })
        }) {
            tracing::warn!(?error, "restore: history requests were not armed");
        }
    }

    /// Persist the conservative range before releasing any encrypted input. A resumed
    /// import keeps the peers already asked, including those asked while the file waited.
    pub(crate) fn settle_file_history_asks(
        &self,
        new_restore: bool,
    ) -> Result<(), hub_store::StoreError> {
        let now = hub_core::time::unix_now_ms_saturating();
        let mut asks = self
            .store()
            .restore_history_asks()?
            .unwrap_or_else(|| RestoreHistoryAsks {
                armed_at_ms: now,
                ..Default::default()
            });
        if new_restore {
            asks.asked.clear();
        }
        if new_restore || now > asks.armed_at_ms.saturating_add(ASK_WINDOW_MS) {
            asks.armed_at_ms = now;
        }
        asks.covered.clear();
        asks.settled = true;
        #[cfg(test)]
        if FAIL_ASK_SAVE.try_with(|_| ()).is_ok() {
            return Err(hub_store::StoreError::IdentityInitConflict);
        }
        self.store().write_restore_history_asks(&asks)
    }

    /// The restore worker can settle without a local file. Even older coverage was
    /// calculated from export time alone, so never use it to shorten a new request.
    pub(crate) fn note_restored_history(&self, _covered: BTreeMap<AccountId, u64>) {
        if let Err(error) = self.settle_file_history_asks(false) {
            tracing::warn!(?error, "restore: history requests are still pending");
        }
    }

    /// Sends the restore's "Request history" to every accepted friend not asked yet, signed by
    /// `device`. A friend whose ask is still pending counts as asked; one that is not a friend
    /// (again) yet waits for a later pass.
    pub fn ask_restored_friends_for_history(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> RestoreHistoryAskPass {
        self.try_ask_restored_friends_for_history(device, now_ms)
            .inspect_err(|error| {
                tracing::warn!(?error, "restore: history requests are still pending")
            })
            .unwrap_or_default()
    }

    pub(crate) fn try_ask_restored_friends_for_history(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<RestoreHistoryAskPass, hub_store::StoreError> {
        let mut pass = RestoreHistoryAskPass::default();
        let Some(mut asks) = self.store().restore_history_asks()? else {
            return Ok(pass);
        };
        let Some(identity) = self.store().local_identity()? else {
            return Ok(pass);
        };
        if device.device_id() != identity.device_id()
            || device.generation() != identity.device_generation()
        {
            return Err(hub_store::StoreError::IdentityInitConflict);
        }
        let local = identity.account_id();
        if now_ms > asks.armed_at_ms.saturating_add(ASK_WINDOW_MS) {
            return Ok(pass);
        }
        if !asks.settled {
            let settles_at_ms = asks.armed_at_ms.saturating_add(SETTLE_AFTER_MS);
            let search_done = self
                .store()
                .restore_backup_search_window()
                .ok()
                .flatten()
                .is_some_and(|window| {
                    window.skipped || window.started_empty || window.until_ms <= now_ms
                });
            if now_ms < settles_at_ms && !search_done {
                pass.settles_at_ms = Some(settles_at_ms);
                return Ok(pass);
            }
            asks.settled = true;
            self.store().write_restore_history_asks(&asks)?;
        }
        let Ok(view) = self.current_view(local) else {
            return Ok(pass);
        };
        let friends: Vec<AccountId> = view
            .contacts()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .filter(|peer| !asks.asked.contains(peer))
            .collect();
        let mut changed = false;
        for peer in friends {
            // Zero requests the full range. The peer still has to approve it.
            let days = 0;
            match dm_history_share::ask(self, device, local, peer, days, now_ms, &mut OsEntropy) {
                Ok(_) => {
                    pass.asked += 1;
                    asks.asked.insert(peer);
                    changed = true;
                }
                Err(DmHistoryShareError::Pending) => {
                    asks.asked.insert(peer);
                    changed = true;
                }
                Err(DmHistoryShareError::NotFriend) => {}
                Err(error) => {
                    tracing::debug!(%error, "restore: a friend's history ask waits for a later pass");
                }
            }
        }
        if changed {
            self.store().write_restore_history_asks(&asks)?;
        }
        Ok(pass)
    }
}
