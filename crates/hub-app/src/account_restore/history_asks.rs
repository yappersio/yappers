//! Owner decision 2026-12-05: after any restore -- from the words alone, a backup file, or a
//! friend's copy -- every restored friend gets exactly one "Request history" on its own. The
//! friend still approves it on their side. A conversation the backup brought back is asked
//! for only from where the backup ends.
//!
//! The asks wait while a backup may still bring history (a restored device's search for its
//! friends' copy, at most [`SETTLE_AFTER_MS`]); a friend not re-linked yet is asked once it is
//! a friend again, for as long as a restored device's backup search may run
//! ([`ASK_WINDOW_MS`]). Who was asked is kept in the store, so a restart never asks twice.
use std::collections::BTreeMap;

use hub_core::{dm_history_share::DM_HISTORY_SHARE_MAX_DAYS, ids::AccountId, wire::ContactState};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_store::RestoreHistoryAsks;

use crate::{
    HubApp,
    dm_history_share::{self, DmHistoryShareError},
};

const DAY_MS: u64 = 86_400_000;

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

/// The days one ask covers: everything (0) for a conversation the backup did not bring back,
/// else from a day before the backup's end.
///
/// 0.0.3 review H4: the friend's grant counts the days back from when they approve, which may
/// be up to the ask's lifetime later, so the ask adds that lifetime: an approval on its last
/// day still reaches back before the backup's end. A range past the longest a request may
/// name asks for everything rather than leave a gap.
pub(crate) fn ask_days(covered_until_ms: Option<u64>, now_ms: u64) -> u32 {
    covered_until_ms.map_or(0, |until_ms| {
        let days = now_ms
            .saturating_sub(until_ms)
            .div_ceil(DAY_MS)
            .saturating_add(1)
            .saturating_add(hub_store::SHARE_ASK_LIFETIME_MS.div_ceil(DAY_MS));
        match u32::try_from(days) {
            Ok(days) if days <= DM_HISTORY_SHARE_MAX_DAYS => days.max(1),
            _ => 0,
        }
    })
}

fn read(app: &HubApp) -> Option<RestoreHistoryAsks> {
    app.store()
        .restore_history_asks()
        .inspect_err(|error| tracing::warn!(?error, "restore: the history asks are unreadable"))
        .ok()
        .flatten()
}

fn write(app: &HubApp, asks: &RestoreHistoryAsks) {
    if let Err(error) = app.store().write_restore_history_asks(asks) {
        tracing::warn!(?error, "restore: the history asks were not saved");
    }
}

impl HubApp {
    /// A restore began at `now_ms`: every friend is asked afresh, once. `settled` when no
    /// backup is still coming that could bring history first.
    pub(crate) fn arm_restore_history_asks(&self, now_ms: u64, settled: bool) {
        write(
            self,
            &RestoreHistoryAsks {
                armed_at_ms: now_ms,
                settled,
                ..Default::default()
            },
        );
    }

    /// A backup brought back the conversations in `covered`, each up to its time: their asks
    /// start there, and the asks wait for no backup any more.
    pub(crate) fn note_restored_history(&self, covered: BTreeMap<AccountId, u64>) {
        let mut asks = read(self).unwrap_or_else(|| RestoreHistoryAsks {
            armed_at_ms: hub_core::time::unix_now_ms_saturating(),
            ..Default::default()
        });
        for (peer, until_ms) in covered {
            let held = asks.covered.entry(peer).or_default();
            *held = (*held).max(until_ms);
        }
        asks.settled = true;
        write(self, &asks);
    }

    /// Sends the restore's "Request history" to every accepted friend not asked yet, signed by
    /// `device`. A friend whose ask is still pending counts as asked; one that is not a friend
    /// (again) yet waits for a later pass.
    pub fn ask_restored_friends_for_history(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> RestoreHistoryAskPass {
        let mut pass = RestoreHistoryAskPass::default();
        let Some(mut asks) = read(self) else {
            return pass;
        };
        let Ok(Some(identity)) = self.store().local_identity() else {
            return pass;
        };
        let local = identity.account_id();
        if now_ms > asks.armed_at_ms.saturating_add(ASK_WINDOW_MS) {
            return pass;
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
                return pass;
            }
            asks.settled = true;
            write(self, &asks);
        }
        let Ok(view) = self.current_view(local) else {
            return pass;
        };
        let friends: Vec<AccountId> = view
            .contacts()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .filter(|peer| !asks.asked.contains(peer))
            .collect();
        let mut changed = false;
        for peer in friends {
            let days = ask_days(asks.covered.get(&peer).copied(), now_ms);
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
            write(self, &asks);
        }
        pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_covered_conversation_is_asked_from_a_day_before_the_backup_ends() {
        let now = 100 * DAY_MS;
        let lifetime = 7;
        assert_eq!(ask_days(None, now), 0, "nothing restored: all of it");
        assert_eq!(ask_days(Some(now), now), 1 + lifetime);
        assert_eq!(ask_days(Some(now - DAY_MS / 2), now), 2 + lifetime);
        assert_eq!(ask_days(Some(now - 3 * DAY_MS), now), 4 + lifetime);
        assert_eq!(
            ask_days(Some(0), u64::MAX),
            0,
            "past the longest range: all of it"
        );
    }

    /// 0.0.3 review H4: a file made and imported Monday asks for its days; a friend who
    /// approves on the ask's last day still grants from before the backup's end.
    #[test]
    fn a_late_approval_still_reaches_before_the_backup_end() {
        let backup_end = 100 * DAY_MS;
        let asked_at = backup_end + DAY_MS / 4;
        let days = ask_days(Some(backup_end), asked_at);
        let approved_at = asked_at + hub_store::SHARE_ASK_LIFETIME_MS;
        let since = crate::dm_history_share::grant_since_ms(days, approved_at);
        assert!(
            since <= backup_end,
            "the grant starts {} ms after the backup ends",
            since.saturating_sub(backup_end)
        );
    }
}
