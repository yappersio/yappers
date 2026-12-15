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
    withdrawn: bool,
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
    import_unavailable: bool,
    own_backup: Option<OwnBackupResponse>,
    buddies: Vec<BackupBuddyResponse>,
    buddy_pages: Vec<Vec<BackupBuddyResponse>>,
    /// "Protect my trusted friends: keep and send backups".
    enabled: bool,
    /// A due backup waits for the root to be unlocked.
    waiting_for_unlock: bool,
    /// The friends whose backup this device keeps, and the bytes they take.
    held_for_others: usize,
    held_bytes: u64,
    /// No buddy proved it holds the newest backup within the last 14 days.
    unverified: bool,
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
#[cfg(test)]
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
        let enabled = self.backup_friends_enabled();
        let mut buddies = status
            .buddies
            .into_iter()
            .map(|buddy| BackupBuddyResponse {
                account_id: encode_id(buddy.account.as_bytes()),
                trusted: buddy.trusted,
                withdrawn: buddy.withdrawn,
                trusts_back: buddy.trusts_back,
                verified_at_ms: buddy
                    .verified
                    .filter(|verified| {
                        enabled
                            && buddy.eligible
                            && buddy.trusted
                            && buddy.trusts_back
                            && now_ms
                                .checked_sub(verified.verified_at_ms)
                                .is_some_and(|age| age < CHECK_CURRENT_MS)
                            && own.is_some_and(|own| {
                                verified.backup_version == own.backup_version
                                    && verified.ciphertext_hash == own.ciphertext_hash
                            })
                    })
                    .map(|verified| verified.verified_at_ms),
                holding_bytes: buddy.holding.map(|held| held.file_len),
            })
            .collect::<Vec<_>>();
        let unverified = enabled
            && own.is_some()
            && buddies.iter().any(|buddy| buddy.trusted)
            && !buddies.iter().any(|buddy| buddy.verified_at_ms.is_some());
        let held = buddies.iter().filter_map(|buddy| buddy.holding_bytes);
        let held_for_others = held.clone().count();
        let held_bytes = held.map(u64::from).sum();
        let import = self.backup_import_pending();
        // Keep the legacy bridge's first page valid. Every subsequent page has
        // the same row schema and can be consumed without a spread or truncation.
        let mut buddy_pages = Vec::new();
        while buddies.len() > 65_536 {
            let start = ((buddies.len() - 1) / 65_536) * 65_536;
            buddy_pages.push(buddies.split_off(start));
        }
        buddy_pages.reverse();
        Ok(AccountBackupStatusResponse {
            import_unavailable: import.is_err(),
            import_pending: import.unwrap_or(false),
            buddy_pages,
            own_backup: own.map(|own| OwnBackupResponse {
                version_counter: own.backup_version.counter.to_string(),
                created_at_ms: own.received_at_ms,
                bytes: own.file_len,
            }),
            buddies,
            enabled,
            waiting_for_unlock: self.backup_waiting_for_unlock(),
            held_for_others,
            held_bytes,
            unverified,
        })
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
        // Turning Off is a signed bulk withdrawal against the native standing, after the
        // local setting has been persisted. An empty grant is invalid.
        if peers.is_empty() && trusted {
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
        let turn_off = peers.is_empty();
        if turn_off {
            // The choice is local. Only the withdrawal statements require a root.
            let _operation = self.operations.write().await;
            self.require_app_unlocked()
                .map_err(|_| error("account_export_waiting_unlock"))?;
            if self
                .app
                .store()
                .local_identity()
                .map_err(|_| error("account_export_stale"))?
                != Some(prepared.identity)
            {
                return Err(error("account_export_stale"));
            }
            self.persist_backup_friends_policy(false)?;
            if hub_app::run_store_work(|| {
                self.app
                    .trusted_backup_buddies(prepared.identity.account_id())
            })
            .map_err(|_| error("backup_buddy_failed"))?
            .is_empty()
            {
                return Ok(BackupTrustChange::AlreadyKnown);
            }
        }
        let no_password = password.is_none();
        let root = match self.unlock_backup_root(prepared.identity, password).await {
            Ok(root) => root,
            // The status still exposes all unsigned grants, so a later unlock can retry.
            Err(_) if turn_off && no_password => {
                self.require_account_backup_binding(&prepared).await?;
                return Ok(BackupTrustChange::AlreadyKnown);
            }
            Err(e) => return Err(e),
        };
        let result = async {
            self.require_account_backup_binding(&prepared).await?;
            if turn_off && self.backup_friends_enabled() {
                return Err(error("account_export_stale"));
            }
            hub_app::run_store_work(|| {
                let peers = if turn_off {
                    self.app
                        .trusted_backup_buddies(prepared.identity.account_id())?
                } else {
                    peers
                };
                let mut result = BackupTrustChange::AlreadyKnown;
                let mut failure = None;
                for peer in peers {
                    match self.app.set_backup_buddy(Some(&root), peer, trusted) {
                        Ok(outcome) => result = result.merge(outcome.into()),
                        Err(error) => {
                            failure.get_or_insert(error);
                        }
                    }
                }
                if let Some(error) = failure {
                    return Err(error);
                }
                Ok::<_, hub_app::BackupBuddyError>(result)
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

#[cfg(test)]
mod tests {
    use super::*;
    use hub_store::BackupTrustRecordOutcome;

    #[tokio::test]
    async fn off_003_root_unavailable_saves_off_before_signing_zero_or_many_withdrawals() {
        for count in [0_u8, 3] {
            let dir = tempfile::tempdir().unwrap();
            let state = DesktopState::open(Some(dir.path())).unwrap();
            let password = || Some(zeroize::Zeroizing::new("root-unavailable-test".to_owned()));
            state
                .create_account_with_password(Some("root-unavailable-test".to_owned()))
                .await
                .unwrap();
            let identity = state.app.store().local_identity().unwrap().unwrap();
            let owner = identity.account_id();
            let root = state
                .unlock_backup_root(identity, password())
                .await
                .unwrap();
            for marker in 1..=count {
                let signed = root
                    .root()
                    .sign_backup_trust(hub_core::account_backup_buddy::BackupTrustUnsigned {
                        version: hub_core::wire::WireVersion::new(),
                        grantor: owner,
                        grantee: hub_core::ids::AccountId::from_bytes([marker; 32]),
                        sequence: 1,
                        granted: true,
                        ext: Default::default(),
                    })
                    .unwrap();
                state
                    .app
                    .store()
                    .backup_buddies()
                    .record_trust(owner, &signed)
                    .unwrap();
            }
            root.lock();
            drop(state);
            let state = DesktopState::open(Some(dir.path())).unwrap();
            state
                .app_unlock("root-unavailable-test".to_owned())
                .await
                .unwrap();
            state.app.release_unlock_root();
            assert!(state.unlock_backup_root(identity, None).await.is_err());
            let id = encode_id(owner.as_bytes());
            state
                .set_desktop_backup_buddies(id.clone(), vec![], false, None)
                .await
                .unwrap();
            let status = state.account_backup_status(10).unwrap();
            assert!(!status.enabled);
            assert_eq!(
                status.buddies.iter().filter(|buddy| buddy.trusted).count(),
                usize::from(count)
            );
            drop(state);
            let state = DesktopState::open(Some(dir.path())).unwrap();
            assert!(!state.backup_friends_enabled());
            state
                .app_unlock("root-unavailable-test".to_owned())
                .await
                .unwrap();
            state
                .set_desktop_backup_buddies(id, vec![], false, password())
                .await
                .unwrap();
            let status = state.account_backup_status(11).unwrap();
            assert_eq!(
                status
                    .buddies
                    .iter()
                    .filter(|buddy| buddy.withdrawn)
                    .count(),
                usize::from(count)
            );
        }
    }

    #[tokio::test]
    async fn off_003_damaged_adoption_preserves_status_and_off_control() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state
            .create_account_with_password(Some("damaged-adoption-test".to_owned()))
            .await
            .unwrap();
        let owner = state
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        state
            .app
            .store()
            .account_backup_adoptions()
            .write_raw_for_test(owner, b"torn")
            .unwrap();
        drop(state);
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state
            .app_unlock("damaged-adoption-test".to_owned())
            .await
            .unwrap();
        let status = state.account_backup_status(10).unwrap();
        assert!(status.enabled && status.import_unavailable && !status.import_pending);
        state
            .set_desktop_backup_buddies(encode_id(owner.as_bytes()), vec![], false, None)
            .await
            .unwrap();
        assert!(!state.account_backup_status(11).unwrap().enabled);
        assert!(
            state
                .app
                .store()
                .account_backup_adoptions()
                .pending(owner)
                .is_err()
        );
    }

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
