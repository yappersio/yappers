//! Backup buddies (P-ACCOUNT-BACKUP) for the desktop: the backup status, and trust changes the
//! unlocked root signs (see `hub_app::account_backup_buddies`). The account/session binding is
//! captured before the root prompt and checked again before the statement is recorded.
use super::account_state_export::AccountExportCommandError as Error;
use super::{DesktopState, encode_id};
use serde::Serialize;

fn error(code: &'static str) -> Error {
    Error { code }
}

/// A buddy's proof counts as current for this long; older ones read as stale in the UI.
const CHECK_CURRENT_MS: u64 = 14 * 24 * 60 * 60 * 1000;
/// Friends one change names at most; turning backups to friends off names every trusted one.
const MAX_PEERS_PER_CHANGE: usize = hub_core::limits::MAX_RELATIONSHIP_PEERS;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnBackupResponse {
    version_counter: String,
    created_at_ms: u64,
    bytes: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupBuddyResponse {
    account_id: String,
    trusted: bool,
    trusts_back: bool,
    /// When the friend last proved it holds this account's newest backup.
    verified_at_ms: Option<u64>,
    /// The size of the copy this device holds for the friend.
    holding_bytes: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountBackupStatusResponse {
    import_pending: bool,
    own_backup: Option<OwnBackupResponse>,
    buddies: Vec<BackupBuddyResponse>,
    /// "Protect my trusted friends: keep and send backups".
    enabled: bool,
    /// A due backup waits for the root to be unlocked.
    waiting_for_unlock: bool,
    /// The friends whose backup this device keeps, and the bytes they take.
    held_for_others: usize,
    held_bytes: u64,
    /// No buddy proved it holds the newest backup within the last 14 days.
    unverified: bool,
    /// Restored without the earlier backup: friends keep that one and refuse this device's
    /// backups until the person replaces it (HUNT-recovery-1).
    old_backups_kept: bool,
}

/// What one trust change did, so a no-op is visible instead of silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BackupTrustChange {
    /// At least one statement was newly signed and stored.
    Recorded,
    /// The signed statement already stood; the change made no difference.
    AlreadyKnown,
    /// A newer statement stands, so this change was not applied.
    Stale,
}

impl BackupTrustChange {
    /// The outcome of a bulk change: an applied statement wins, then a stale refusal, then a
    /// no-op only when every peer was already at the requested standing.
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Recorded, _) | (_, Self::Recorded) => Self::Recorded,
            (Self::Stale, _) | (_, Self::Stale) => Self::Stale,
            _ => Self::AlreadyKnown,
        }
    }
}

impl From<hub_store::BackupTrustRecordOutcome> for BackupTrustChange {
    fn from(outcome: hub_store::BackupTrustRecordOutcome) -> Self {
        match outcome {
            hub_store::BackupTrustRecordOutcome::Recorded => Self::Recorded,
            hub_store::BackupTrustRecordOutcome::AlreadyKnown => Self::AlreadyKnown,
            hub_store::BackupTrustRecordOutcome::Stale { .. } => Self::Stale,
        }
    }
}

/// One outcome for a bulk change: an applied statement wins, then a stale refusal, then a
/// no-op only when every peer was already at the requested standing.
fn merge_all(
    outcomes: impl IntoIterator<Item = hub_store::BackupTrustRecordOutcome>,
) -> BackupTrustChange {
    outcomes
        .into_iter()
        .map(BackupTrustChange::from)
        .reduce(BackupTrustChange::merge)
        .unwrap_or(BackupTrustChange::Recorded)
}

/// The status after a trust change, plus what that change did.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBackupBuddiesResponse {
    status: AccountBackupStatusResponse,
    outcome: BackupTrustChange,
}

impl SetBackupBuddiesResponse {
    pub(crate) fn new(status: AccountBackupStatusResponse, outcome: BackupTrustChange) -> Self {
        Self { status, outcome }
    }
}

impl DesktopState {
    pub(crate) fn account_backup_status(
        &self,
        now_ms: u64,
    ) -> Result<AccountBackupStatusResponse, Error> {
        let status = self
            .app
            .backup_buddies_status()
            .map_err(|_| error("backup_status_unavailable"))?;
        let own = status.own_backup;
        let old_backups_kept = status.old_backups_kept;
        let buddies = status
            .buddies
            .into_iter()
            .map(|buddy| BackupBuddyResponse {
                account_id: encode_id(buddy.account.as_bytes()),
                trusted: buddy.trusted,
                trusts_back: buddy.trusts_back,
                verified_at_ms: buddy
                    .verified
                    .filter(|verified| {
                        own.is_some_and(|own| verified.backup_version == own.backup_version)
                    })
                    .map(|verified| verified.verified_at_ms),
                holding_bytes: buddy.holding.map(|held| held.file_len),
            })
            .collect::<Vec<_>>();
        let unverified = own.is_some()
            && buddies.iter().any(|buddy| buddy.trusted)
            && !buddies.iter().any(|buddy| {
                buddy
                    .verified_at_ms
                    .is_some_and(|at| now_ms.saturating_sub(at) < CHECK_CURRENT_MS)
            });
        let held = buddies.iter().filter_map(|buddy| buddy.holding_bytes);
        let held_for_others = held.clone().count();
        let held_bytes = held.map(u64::from).sum();
        Ok(AccountBackupStatusResponse {
            import_pending: self.backup_import_pending()?,
            own_backup: own.map(|own| OwnBackupResponse {
                version_counter: own.backup_version.counter.to_string(),
                created_at_ms: own.received_at_ms,
                bytes: own.file_len,
            }),
            buddies,
            enabled: self.backup_friends_enabled(),
            waiting_for_unlock: self.backup_waiting_for_unlock(),
            held_for_others,
            held_bytes,
            unverified,
            old_backups_kept,
        })
    }

    /// The person confirmed that this restored device's backups replace the earlier backup
    /// their friends hold; refused when there is no such earlier backup to replace.
    pub(crate) fn replace_old_backups(&self) -> Result<(), Error> {
        if hub_app::run_store_work(|| self.app.replace_old_backups_with_fresh_start()) {
            Ok(())
        } else {
            Err(error("backup_status_unavailable"))
        }
    }

    /// Trusts or stops trusting each of `peers` with this account's backup, under one root
    /// unlock. Stopping also drops the copy held for the friend. Returns what the change did:
    /// an already-standing statement is a no-op the UI reports honestly.
    pub(crate) async fn set_desktop_backup_buddies(
        &self,
        account_id: String,
        peers: Vec<String>,
        trusted: bool,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> Result<BackupTrustChange, Error> {
        if peers.is_empty() || peers.len() > MAX_PEERS_PER_CHANGE {
            return Err(error("backup_buddy_invalid"));
        }
        let peers = peers
            .iter()
            .map(|peer| {
                super::scoped_spaces::decode_hex_32(peer).map(hub_core::ids::AccountId::from_bytes)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| error("backup_buddy_invalid"))?;
        let prepared = self.prepare_account_backup_action(account_id).await?;
        let root = self.unlock_backup_root(prepared.identity, password).await?;
        let result = async {
            self.require_account_backup_binding(&prepared).await?;
            hub_app::run_store_work(|| {
                let outcomes = peers
                    .iter()
                    .map(|peer| self.app.set_backup_buddy(Some(&root), *peer, trusted))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok::<BackupTrustChange, hub_app::BackupBuddyError>(merge_all(outcomes))
            })
            .map_err(|error_value| {
                error(match error_value {
                    hub_app::BackupBuddyError::WaitingForUnlock => "account_export_waiting_unlock",
                    hub_app::BackupBuddyError::NotAFriend => "backup_buddy_not_friend",
                    _ => "backup_buddy_failed",
                })
            })
        }
        .await;
        root.lock();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_store::BackupTrustRecordOutcome;

    /// LOW-3: a single already-standing statement reaches the UI as `AlreadyKnown`, and a bulk
    /// change reports an applied statement over a stale refusal over a no-op.
    #[test]
    fn trust_change_outcomes_merge_for_the_ui() {
        assert_eq!(
            merge_all([BackupTrustRecordOutcome::AlreadyKnown]),
            BackupTrustChange::AlreadyKnown
        );
        assert_eq!(
            merge_all([
                BackupTrustRecordOutcome::Recorded,
                BackupTrustRecordOutcome::AlreadyKnown,
            ]),
            BackupTrustChange::Recorded
        );
        assert_eq!(
            merge_all([
                BackupTrustRecordOutcome::AlreadyKnown,
                BackupTrustRecordOutcome::Stale { held_sequence: 9 },
            ]),
            BackupTrustChange::Stale
        );
        assert_eq!(
            merge_all([]),
            BackupTrustChange::Recorded,
            "an empty list cannot claim a no-op"
        );
    }
}

#[cfg(feature = "swarm-hooks")]
impl DesktopState {
    /// Test-only (the bot swarm's backup fault, `swarm_hooks::faults`): every
    /// backup copy this device holds, its own and its friends', as
    /// `(owner, version counter, ciphertext hash, bytes)`.
    pub(crate) fn swarm_held_backups(&self) -> Result<Vec<(String, u64, String, u32)>, String> {
        let held = self
            .app
            .store()
            .backup_buddies()
            .held_copies()
            .map_err(|error| format!("{error:?}"))?;
        Ok(held
            .into_iter()
            .map(|meta| {
                (
                    encode_id(meta.owner.as_bytes()),
                    meta.backup_version.counter,
                    encode_id(&meta.ciphertext_hash),
                    meta.file_len,
                )
            })
            .collect())
    }

    /// Test-only (the bot swarm's bloat scenario, `swarm_hooks`): every table
    /// of this device's database with its size.
    pub(crate) fn swarm_table_sizes(
        &self,
    ) -> Result<Vec<hub_store::swarm_hooks::TableSize>, String> {
        hub_store::swarm_hooks::table_sizes(self.app.store())
    }

    /// Test-only (the bot swarm's bloat scenario, `swarm_hooks`): this
    /// device's database file against the pages redb holds in it.
    pub(crate) fn swarm_database_space(
        &self,
    ) -> Result<hub_store::swarm_hooks::DatabaseSpace, String> {
        hub_store::swarm_hooks::database_space(self.app.store())
    }

    /// Test-only (the bot swarm's bloat scenario, `swarm_hooks`): the
    /// entries of the app's big in-memory tables and the main database's
    /// page cache.
    pub(crate) fn swarm_memory_components(
        &self,
    ) -> (Vec<(&'static str, u64)>, hub_store::swarm_hooks::CacheStats) {
        (
            hub_app::swarm_hooks::memory_components(&self.app),
            hub_store::swarm_hooks::cache_stats(self.app.store()),
        )
    }
}
