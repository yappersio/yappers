//! P-ACCOUNT-BACKUP backup buddies (see `hub_core::account_backup_buddy`).
//!
//! An account trusts any number of accepted friends with its backup, each by a statement its
//! root signs, so changing trust needs the unlocked root. Two friends hold each
//! other's encrypted backup only while both statements grant it; a revocation by either side
//! drops the copy. This device hands out its account's newest backup -- produced only while the
//! root is unlocked -- and, at each meeting, challenges a buddy's copy and sends the newest one
//! when the copy is missing, stale or fails the challenge (see `protocol` and `runtime`). A
//! device restored from the recovery words fetches the copy a friend holds (see
//! [`retrieve_backup_for_restore`]).
use hub_core::{
    account_backup_buddy::BackupTrustUnsigned,
    codec::OpaqueExtensions,
    ids::AccountId,
    wire::{ContactState, WireVersion},
};
use hub_crypto::RootVaultSession;
use hub_store::{BackupBuddyStoreError, BackupHolderCheck, HeldBackupMeta, HoldOutcome};
use std::sync::PoisonError;
#[cfg(feature = "swarm-hooks")]
use std::sync::atomic::{AtomicU64, Ordering};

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

/// One friend this account exchanges backup trust with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupBuddy {
    pub account: AccountId,
    /// This account's standing statement grants trust.
    pub trusted: bool,
    /// The friend's standing statement grants trust back.
    pub trusts_back: bool,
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
    /// HUNT-recovery-1: this device was restored without its earlier backup and chose no fresh
    /// start, so a friend who holds that earlier backup keeps it and refuses this device's
    /// backups until the person replaces it ([`HubApp::replace_old_backups_with_fresh_start`]).
    pub old_backups_kept: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum BackupBuddyError {
    #[error("no account is open on this device")]
    NoAccount,
    #[error("backup waiting for unlock")]
    WaitingForUnlock,
    #[error("only an accepted friend can be a backup buddy")]
    NotAFriend,
    #[error("the restore's backup search is still open")]
    RestoreSearchOpen,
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
        Ok(self.record_backup_trust_at(local, &statement, now_ms)?)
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
        self.record_backup_trust_at(local, statement, hub_core::time::unix_now_ms_saturating())
    }

    /// [`Self::record_backup_trust`] at the time the statement was received.
    pub(crate) fn record_backup_trust_at(
        &self,
        local: AccountId,
        statement: &hub_core::account_backup_buddy::SignedBackupTrust,
        now_ms: u64,
    ) -> Result<hub_store::BackupTrustRecordOutcome, BackupBuddyStoreError> {
        let outcome = self
            .store()
            .backup_buddies()
            .record_trust_at(local, statement, now_ms)?;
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

    /// #58/#59: whether this device holds its backups back -- restored from the recovery words,
    /// its restore not Ready yet or its backup search still open -- so a backup to the buddies
    /// has nothing to do yet: its still empty account is never sealed, let alone handed out.
    pub fn backups_held_back_for_restore(&self) -> bool {
        self.store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| self.restore_holds_backups(identity))
    }

    /// Keeps `file` -- a backup this account's unlocked root just sealed -- as the newest copy
    /// this device hands out to its buddies. #58/#59: a device restored from the recovery
    /// words hands out nothing while its backup search is open, so its still empty account
    /// never reaches a friend who holds the full copy.
    pub fn keep_own_backup_for_buddies(
        &self,
        file: &[u8],
        now_ms: u64,
    ) -> Result<HoldOutcome, BackupBuddyError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(BackupBuddyError::NoAccount)?;
        if self.restore_holds_backups(identity) {
            tracing::info!(
                "backup buddies: no backup is handed out while the restore is not finished"
            );
            return Err(BackupBuddyError::RestoreSearchOpen);
        }
        let local = identity.account_id();
        let outcome = self
            .store()
            .backup_buddies()
            .hold(local, local, file, now_ms)?;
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
        let checks = buddies.holder_checks()?;
        let held = buddies.held_copies()?;
        let mut status = BackupBuddiesStatus {
            own_backup: held.iter().find(|copy| copy.owner == local).copied(),
            buddies: Vec::new(),
            old_backups_kept: self.restore_keeps_old_backups(identity),
        };
        for (account, standing) in buddies.standings(local)? {
            status.buddies.push(BackupBuddy {
                account,
                trusted: standing.own_granted(),
                trusts_back: standing
                    .peer
                    .as_ref()
                    .is_some_and(|peer| peer.unsigned.granted),
                verified: checks.iter().find(|check| check.holder == account).copied(),
                holding: held.iter().find(|copy| copy.owner == account).copied(),
            });
        }
        Ok(status)
    }

    /// RS-6: the friends this account has not ended: accepted or pending (a re-link after a
    /// restore), never ignored or blocked, read once. Missing from this set is not by itself an
    /// ending; [`Self::backup_friend_ended`] decides whether a held copy goes.
    pub(crate) fn backup_friends(
        &self,
        local: AccountId,
    ) -> Result<std::collections::BTreeSet<AccountId>, BackupBuddyError> {
        let blocks = self.store().account_blocks(local)?;
        let view = self.current_view(local)?;
        Ok(view
            .contacts()
            .filter(|contact| {
                matches!(
                    contact.state,
                    ContactState::ACCEPTED | ContactState::PENDING
                ) && !blocks.contains_key(&contact.peer_account)
            })
            .map(|contact| contact.peer_account)
            .collect())
    }

    /// RS-6: whether this account explicitly ended its friendship with `peer`: a standing
    /// block, an ignored or blocked contact, a retired pair, or a signed removal. A friendship
    /// the view merely lost -- the freeze window after a device removal -- is not an ending, so
    /// the copy held for that friend stays.
    pub(crate) fn backup_friend_ended(&self, local: AccountId, peer: AccountId) -> bool {
        if self
            .store()
            .account_block(local, peer)
            .is_ok_and(|block| block.is_some())
            || self
                .store()
                .relationships()
                .retired_peers(local)
                .is_ok_and(|peers| peers.contains(&peer))
        {
            return true;
        }
        let ignored_or_blocked = self.current_view(local).is_ok_and(|view| {
            view.contact(peer).is_some_and(|contact| {
                matches!(contact.state, ContactState::IGNORED | ContactState::BLOCKED)
            })
        });
        ignored_or_blocked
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
