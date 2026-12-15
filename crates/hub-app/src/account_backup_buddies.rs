//! P-ACCOUNT-BACKUP backup buddies (see `hub_core::account_backup_buddy`).
//!
//! An account trusts any number of accepted friends with its backup, each by a statement its
//! root signs, so changing trust needs the unlocked root. Two friends hold each
//! other's encrypted backup only while both statements grant it; a revocation by either side
//! drops the copy. This device hands out its account's newest backup -- produced only while the
//! root is unlocked -- and, at each meeting, challenges a buddy's copy and sends the newest one
//! when the copy is missing, stale or fails the challenge (see `protocol` and `runtime`). A
//! device restored from the recovery words fetches both copies a friend holds and merges them
//! (A5, see [`retrieve_backup_for_restore`]).
use hub_core::{
    account_backup_buddy::BackupTrustUnsigned,
    codec::OpaqueExtensions,
    ids::AccountId,
    wire::{ContactState, WireVersion},
};
use hub_crypto::RootVaultSession;
use hub_store::{BackupBuddyStoreError, BackupHolderCheck, HeldBackupMeta, HoldOutcome};
#[cfg(feature = "swarm-hooks")]
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    collections::{HashMap, HashSet},
    sync::PoisonError,
};
use tokio_util::sync::CancellationToken;

use crate::HubApp;

pub(crate) mod protocol;
mod runtime;

/// Harness only: far-future grants the backup exchange refused as stale.
#[cfg(feature = "swarm-hooks")]
static BACKUP_TRUST_REFUSALS: AtomicU64 = AtomicU64::new(0);

/// Harness only: one more refused far-future grant was observed.
#[cfg(feature = "swarm-hooks")]
pub(crate) fn note_backup_trust_refusal() {
    BACKUP_TRUST_REFUSALS.fetch_add(1, Ordering::AcqRel);
}

/// Harness only: how many far-future grants this process refused.
#[cfg(feature = "swarm-hooks")]
#[must_use]
pub fn backup_trust_refusals() -> u64 {
    BACKUP_TRUST_REFUSALS.load(Ordering::Acquire)
}

/// Harness only: clear the refusal count for one probe step.
#[cfg(feature = "swarm-hooks")]
pub fn reset_backup_trust_refusals() {
    BACKUP_TRUST_REFUSALS.store(0, Ordering::Release);
}

pub(crate) use protocol::{
    BackupBuddyHandler, FetchedBackup, RetrieveOutcome, fetch_backup_copy, fetch_relink_invite,
    fetch_shared_spaces, retrieve_backup_for_restore,
};
pub(crate) use runtime::BackupBuddyRuntime;

pub(crate) struct FriendBackupPolicy {
    enabled: bool,
    transfer: CancellationToken,
    updating: bool,
    commits: usize,
}

impl Default for FriendBackupPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            transfer: CancellationToken::new(),
            updating: false,
            commits: 0,
        }
    }
}

struct ExchangeCommit<'a>(&'a HubApp);

impl Drop for ExchangeCommit<'_> {
    fn drop(&mut self) {
        let mut policy = self
            .0
            .friend_backup_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        policy.commits -= 1;
        if policy.commits == 0 {
            self.0.friend_backup_idle.notify_all();
        }
    }
}

/// One friend this account exchanges backup trust with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupBuddy {
    pub account: AccountId,
    /// This account's standing statement grants trust.
    pub trusted: bool,
    /// The friend's standing statement grants trust back.
    pub trusts_back: bool,
    pub eligible: bool,
    pub withdrawn: bool,
    own_statement: Option<hub_core::account_backup_buddy::SignedBackupTrust>,
    /// The newest copy of this account's backup the friend proved it holds.
    pub verified: Option<BackupHolderCheck>,
    /// The copy this device holds of the friend's backup.
    pub holding: Option<HeldBackupMeta>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupBuddiesStatus {
    /// This account's newest backup, which this device hands out.
    pub own_backup: Option<HeldBackupMeta>,
    pub buddies: Vec<BackupBuddy>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackupBuddyError {
    #[error("no account is open on this device")]
    NoAccount,
    #[error("backup waiting for unlock")]
    WaitingForUnlock,
    #[error("only an accepted friend can be a backup buddy")]
    NotAFriend,
    #[error("friend backup transfers are disabled")]
    Disabled,
    #[error(transparent)]
    Buddies(#[from] BackupBuddyStoreError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
}

impl HubApp {
    pub fn friend_backup_exchange_enabled(&self) -> bool {
        self.friend_backup_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .enabled
    }

    /// Stop new admissions first. Drain only already admitted commits before writing.
    /// Readers and cancellation stay live throughout the settings and directory syncs.
    pub fn set_friend_backup_policy(
        &self,
        enabled: bool,
        persist: impl FnOnce() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        crate::run_store_work(|| {
            let policy = self
                .friend_backup_policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut policy = self
                .friend_backup_idle
                .wait_while(policy, |p| p.updating)
                .unwrap_or_else(PoisonError::into_inner);
            policy.updating = true;
            policy.enabled = false;
            policy.transfer.cancel();
            policy.transfer = CancellationToken::new();
            drop(
                self.friend_backup_idle
                    .wait_while(policy, |p| p.commits != 0)
                    .unwrap_or_else(PoisonError::into_inner),
            );
            let result = persist();
            let mut policy = self
                .friend_backup_policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // Sync failure after a rename is uncertain. Fail closed until a successful write or reopen.
            policy.enabled = result.is_ok() && enabled;
            policy.updating = false;
            self.friend_backup_idle.notify_all();
            self.backup_buddy_wake.notify_one();
            result
        })
    }

    /// Final authorization for a friend hold, outgoing offer or recorded possession proof.
    /// The callback is a short commit only. Network and staging work stay outside this guard.
    pub fn with_friend_backup_exchange<T>(&self, commit: impl FnOnce() -> T) -> Option<T> {
        let mut policy = self
            .friend_backup_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !policy.enabled {
            return None;
        }
        policy.commits += 1;
        let _permit = ExchangeCommit(self);
        drop(policy);
        Some(crate::run_store_work(commit))
    }

    #[cfg(test)]
    fn friend_backup_transfer(&self) -> Option<CancellationToken> {
        let policy = self
            .friend_backup_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        policy.enabled.then(|| policy.transfer.clone())
    }

    /// A queued withdrawal can only run as a withdrawal. An own grant replacing
    /// it invalidates the token even while transfers are already disabled.
    fn backup_meeting(&self, local: AccountId, buddy: &BackupBuddy) -> Option<CancellationToken> {
        let policy = self
            .friend_backup_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let expected = buddy.own_statement.as_ref()?;
        if expected.unsigned.granted && !policy.enabled {
            return None;
        }
        let token = policy.transfer.clone();
        drop(policy);
        let standing = self
            .store()
            .backup_buddies()
            .trust(local, buddy.account)
            .ok()?;
        (standing.own.as_ref() == Some(expected) && !token.is_cancelled()).then_some(token)
    }

    /// Grants or revokes this account's trust in `peer` with a statement the unlocked root
    /// signs. Granting needs an accepted, unblocked friend; revoking always works.
    pub fn set_backup_buddy(
        &self,
        root: Option<&RootVaultSession>,
        peer: AccountId,
        granted: bool,
    ) -> Result<hub_store::BackupTrustRecordOutcome, BackupBuddyError> {
        let root = root.ok_or(BackupBuddyError::WaitingForUnlock)?;
        let local = self
            .store()
            .local_identity()?
            .ok_or(BackupBuddyError::NoAccount)?
            .account_id();
        if root.root().account_id() != local {
            return Err(BackupBuddyError::WaitingForUnlock);
        }
        if peer == local {
            return Err(BackupBuddyError::NotAFriend);
        }
        if granted && !self.is_backup_friend(local, peer)? {
            return Err(BackupBuddyError::NotAFriend);
        }
        let standing = self.store().backup_buddies().trust(local, peer)?;
        // RS-8: a restored device does not hold its earlier statements; a sequence that
        // restarted at 1 would lose to them at the friend. The wall clock in milliseconds
        // carries it past any earlier one, and the stored statement keeps it rising.
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let limit = now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
        let floor = self.backup_trust_floor(local, peer);
        let sequence = standing
            .own
            .as_ref()
            .map_or(1, |own| own.unsigned.sequence.saturating_add(1))
            .max(now_ms)
            .max(floor.map_or(0, |held| held.saturating_add(1)))
            .min(limit);
        let statement = root.root().sign_backup_trust(BackupTrustUnsigned {
            version: WireVersion::new(),
            grantor: local,
            grantee: peer,
            sequence,
            granted,
            ext: OpaqueExtensions::default(),
        })?;
        let outcome = self
            .record_backup_trust_evidence_at(local, &statement, now_ms, true)
            .map_err(|error| match error {
                BackupBuddyStoreError::NotTrusted if granted => BackupBuddyError::Disabled,
                other => other.into(),
            })?;
        Ok(outcome)
    }

    /// The next automatic trust renewal for `peer` is due at `now_ms`, and starts its ten
    /// minute window. Only one remote-triggered root unlock per peer is allowed in it.
    pub(crate) fn admit_backup_trust_renewal(
        &self,
        local: AccountId,
        peer: AccountId,
        now_ms: u64,
    ) -> bool {
        const RENEWAL_SPACING_MS: u64 = 10 * 60 * 1_000;
        let mut renewals = self
            .backup_trust_renewals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let previous = renewals.get(&(local, peer)).copied();
        if previous.is_some_and(|at| now_ms < at.saturating_add(RENEWAL_SPACING_MS)) {
            return false;
        }
        renewals.insert((local, peer), now_ms);
        true
    }

    /// The sequence a holder reported ours was below, if a meeting learned it without a root
    /// to re-sign under. The next root-signed statement passes it.
    pub(crate) fn backup_trust_floor(&self, local: AccountId, peer: AccountId) -> Option<u64> {
        self.backup_trust_floors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(local, peer))
            .copied()
    }

    /// Keeps `held_sequence` for `peer` until a later own statement exceeds it.
    pub(crate) fn note_backup_trust_floor(
        &self,
        local: AccountId,
        peer: AccountId,
        held_sequence: u64,
    ) {
        self.backup_trust_floors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((local, peer))
            .and_modify(|held| *held = (*held).max(held_sequence))
            .or_insert(held_sequence);
    }

    pub(crate) fn record_backup_trust(
        &self,
        local: AccountId,
        statement: &hub_core::account_backup_buddy::SignedBackupTrust,
    ) -> Result<hub_store::BackupTrustRecordOutcome, BackupBuddyStoreError> {
        self.record_backup_trust_evidence_at(
            local,
            statement,
            hub_core::time::unix_now_ms_saturating(),
            false,
        )
    }

    /// [`Self::record_backup_trust`] at the time the statement was received.
    pub(crate) fn record_backup_trust_at(
        &self,
        local: AccountId,
        statement: &hub_core::account_backup_buddy::SignedBackupTrust,
        now_ms: u64,
    ) -> Result<hub_store::BackupTrustRecordOutcome, BackupBuddyStoreError> {
        self.record_backup_trust_evidence_at(local, statement, now_ms, true)
    }

    fn record_backup_trust_evidence_at(
        &self,
        local: AccountId,
        statement: &hub_core::account_backup_buddy::SignedBackupTrust,
        now_ms: u64,
        require_enabled: bool,
    ) -> Result<hub_store::BackupTrustRecordOutcome, BackupBuddyStoreError> {
        let record = || {
            self.store()
                .backup_buddies()
                .record_trust_at(local, statement, now_ms)
        };
        let outcome = if require_enabled && statement.unsigned.granted {
            self.with_friend_backup_exchange(record)
                .ok_or(BackupBuddyStoreError::NotTrusted)??
        } else {
            crate::run_store_work(record)?
        };
        if outcome == hub_store::BackupTrustRecordOutcome::Recorded
            && statement.unsigned.grantor == local
        {
            let mut policy = self
                .friend_backup_policy
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            policy.transfer.cancel();
            policy.transfer = CancellationToken::new();
        }
        if outcome == hub_store::BackupTrustRecordOutcome::Recorded {
            if statement.unsigned.grantor == local {
                self.backup_trust_floors
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&(local, statement.unsigned.grantee));
            }
            self.backup_buddy_wake.notify_one();
            self.notify_account_projection_changed(local);
        }
        Ok(outcome)
    }

    /// Harness only: wake the backup runtime now, as a trust change would.
    #[cfg(feature = "swarm-hooks")]
    pub fn wake_backup_buddies(&self) {
        self.backup_buddy_wake.notify_one();
    }

    /// #53: a possession check or a held copy changed; the UI refreshes the backup status at
    /// once. A scope of its own, so backup production does not run again on it.
    pub(crate) fn notify_backup_buddies_changed(&self, local: AccountId) {
        let _ =
            self.publish_state_invalidation(local, [crate::StateInvalidationScope::BackupBuddies]);
    }

    /// Keeps `file` -- a backup this account's unlocked root just sealed -- as the newest copy
    /// this device hands out to its buddies. A5: a restored device's still empty account goes
    /// out too; it never builds on the friends' copy, so it takes their second slot and never
    /// displaces the copy that does.
    pub fn keep_own_backup_for_buddies(
        &self,
        file: &[u8],
        now_ms: u64,
    ) -> Result<HoldOutcome, BackupBuddyError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(BackupBuddyError::NoAccount)?;
        let local = identity.account_id();
        let outcome = self
            .with_friend_backup_exchange(|| {
                self.store()
                    .backup_buddies()
                    .hold(local, local, file, now_ms)
            })
            .ok_or(BackupBuddyError::Disabled)??;
        self.backup_buddy_wake.notify_one();
        Ok(outcome)
    }

    /// Every friend with a backup trust statement either way, with what each holds.
    pub fn backup_buddies_status(&self) -> Result<BackupBuddiesStatus, BackupBuddyError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(BackupBuddyError::NoAccount)?;
        let local = identity.account_id();
        let buddies = self.store().backup_buddies();
        let checks: HashMap<_, _> = buddies
            .holder_checks()?
            .into_iter()
            .map(|check| (check.holder, check))
            .collect();
        let held: HashMap<_, _> = buddies
            .held_copies()?
            .into_iter()
            .map(|copy| (copy.owner, copy))
            .collect();
        let eligible: HashSet<_> = self
            .backup_contact_states(local)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(peer, state)| (state == ContactState::ACCEPTED).then_some(peer))
            .collect();
        let mut status = BackupBuddiesStatus {
            own_backup: held.get(&local).copied(),
            buddies: Vec::new(),
        };
        for (account, standing) in buddies.standings(local)? {
            status.buddies.push(BackupBuddy {
                account,
                trusted: standing.own_granted(),
                trusts_back: standing
                    .peer
                    .as_ref()
                    .is_some_and(|peer| peer.unsigned.granted),
                eligible: eligible.contains(&account),
                withdrawn: standing
                    .own
                    .as_ref()
                    .is_some_and(|statement| !statement.unsigned.granted),
                own_statement: standing.own,
                verified: checks.get(&account).copied(),
                holding: held.get(&account).copied(),
            });
        }
        Ok(status)
    }

    /// The account's latest own grants, including signed evidence from its other devices.
    pub fn trusted_backup_buddies(
        &self,
        local: AccountId,
    ) -> Result<Vec<AccountId>, BackupBuddyError> {
        Ok(self
            .store()
            .backup_buddies()
            .standings(local)?
            .into_iter()
            .filter_map(|(peer, standing)| standing.own_granted().then_some(peer))
            .collect())
    }

    fn backup_contact_states(
        &self,
        local: AccountId,
    ) -> Result<HashMap<AccountId, ContactState>, BackupBuddyError> {
        let blocks = self.store().account_blocks(local)?;
        let view = self.current_view(local)?;
        Ok(view
            .contacts()
            .map(|contact| {
                let state = if blocks.contains_key(&contact.peer_account) {
                    ContactState::BLOCKED
                } else {
                    contact.state
                };
                (contact.peer_account, state)
            })
            .chain(blocks.keys().map(|peer| (*peer, ContactState::BLOCKED)))
            .collect())
    }

    /// RS-6: whether this account explicitly ended its friendship with `peer`: a standing
    /// block, an ignored or blocked contact, a retired pair, or a signed removal. A friendship
    /// the view merely lost -- the freeze window after a device removal -- is not an ending, so
    /// the copy held for that friend stays.
    fn backup_friend_ended(
        &self,
        local: AccountId,
        peer: AccountId,
        state: Option<ContactState>,
    ) -> bool {
        // L11: a retired pair is deleted whole; its retired-set entries remain, so a pair
        // retired and not asked again since is still known ended.
        matches!(state, Some(ContactState::IGNORED | ContactState::BLOCKED))
            || self
                .store()
                .relationships()
                .pair_is_retired(local, peer)
                .unwrap_or(false)
            || crate::relationship_freeze_evidence::pair_ended_by_removal(self, local, peer)
    }

    /// An accepted friend this account has not blocked.
    pub(crate) fn is_backup_friend(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<bool, BackupBuddyError> {
        if self.account_block(local, peer)?.is_some() {
            return Ok(false);
        }
        let view = self.current_view(local)?;
        Ok(view
            .contact(peer)
            .is_some_and(|contact| contact.state == ContactState::ACCEPTED))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "account_backup_buddies/tests/sync.rs"]
mod sync_tests;
