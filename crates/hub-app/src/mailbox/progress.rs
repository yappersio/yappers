//! In-memory progress of the proof of work a mailbox signup is solving.
//! It never changes durable state and is not part of an account snapshot.

use crate::{
    HubApp,
    state_invalidation::{StateInvalidationPublisher, StateInvalidationScope},
};
use hub_core::{ids::AccountId, sync::LockExt};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// The work a mailbox signup is solving right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxSignupProgress {
    /// The signed offer's leading-zero-bit difficulty.
    pub bits: u8,
    /// When the solve started, in Unix milliseconds.
    pub started_at: u64,
}

/// The one in-memory solve the local account's settings can report.
#[derive(Debug, Default)]
pub(crate) struct MailboxSignupStatus {
    current: Mutex<SignupStatusState>,
}

#[derive(Debug, Default)]
struct SignupStatusState {
    generation: u64,
    current: BTreeMap<AccountId, SignupEntry>,
}

#[derive(Clone, Copy, Debug)]
struct SignupEntry {
    generation: u64,
    progress: MailboxSignupProgress,
}

impl MailboxSignupStatus {
    fn current(&self, account: AccountId) -> Option<MailboxSignupProgress> {
        let state = self.current.lock_unpoisoned();
        state.current.get(&account).map(|entry| entry.progress)
    }
}

/// Clears its own solve when dropped; a newer solve of the same account stays.
pub(crate) struct MailboxSignupGuard {
    status: Arc<MailboxSignupStatus>,
    invalidations: Arc<StateInvalidationPublisher>,
    account: AccountId,
    generation: u64,
}

impl MailboxSignupGuard {
    fn begin(
        status: Arc<MailboxSignupStatus>,
        invalidations: Arc<StateInvalidationPublisher>,
        account: AccountId,
        bits: u8,
        started_at: u64,
    ) -> Self {
        let mut state = status.current.lock_unpoisoned();
        let generation = state.generation.wrapping_add(1);
        state.generation = generation;
        state.current.insert(
            account,
            SignupEntry {
                generation,
                progress: MailboxSignupProgress { bits, started_at },
            },
        );
        drop(state);
        let guard = Self {
            status,
            invalidations,
            account,
            generation,
        };
        guard.invalidate();
        guard
    }

    fn invalidate(&self) {
        let _ = self
            .invalidations
            .publish(self.account, [StateInvalidationScope::AccountProjection]);
    }
}

impl Drop for MailboxSignupGuard {
    fn drop(&mut self) {
        let cleared = {
            let mut state = self.status.current.lock_unpoisoned();
            if state
                .current
                .get(&self.account)
                .is_some_and(|entry| entry.generation == self.generation)
            {
                state.current.remove(&self.account);
                true
            } else {
                false
            }
        };
        if cleared {
            self.invalidate();
        }
    }
}

impl HubApp {
    /// Reports the active solve only for the account that owns it.
    #[must_use]
    pub fn mailbox_signup_progress(&self, account: AccountId) -> Option<MailboxSignupProgress> {
        self.mailbox_signup.current(account)
    }

    /// Marks the start of solving `bits` for `account` and invalidates account readers.
    pub(crate) fn begin_mailbox_signup(&self, account: AccountId, bits: u8) -> MailboxSignupGuard {
        MailboxSignupGuard::begin(
            Arc::clone(&self.mailbox_signup),
            Arc::clone(&self.state_invalidations),
            account,
            bits,
            hub_core::time::unix_now_ms_saturating(),
        )
    }

    /// Clears the solve this guard owns and invalidates account readers once more.
    pub(crate) fn finish_mailbox_signup(&self, guard: MailboxSignupGuard) {
        drop(guard);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::{MailboxSignupGuard, MailboxSignupProgress, MailboxSignupStatus};
    use crate::state_invalidation::{StateInvalidationPublisher, StateInvalidationScope};
    use hub_core::ids::AccountId;
    use std::sync::Arc;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    fn invalidations() -> Arc<StateInvalidationPublisher> {
        Arc::new(StateInvalidationPublisher::new())
    }

    fn mentions_account(
        events: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>,
    ) -> bool {
        std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
            event
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::AccountProjection)
        })
    }

    #[test]
    fn a_solve_is_visible_only_to_its_account_until_its_guard_ends() {
        let status = Arc::new(MailboxSignupStatus::default());
        let alice = account(1);
        let bob = account(2);
        let guard =
            MailboxSignupGuard::begin(Arc::clone(&status), invalidations(), alice, 12, 1_000);
        assert_eq!(
            status.current(alice),
            Some(MailboxSignupProgress {
                bits: 12,
                started_at: 1_000,
            })
        );
        assert_eq!(status.current(bob), None);
        drop(guard);
        assert_eq!(status.current(alice), None);
    }

    #[test]
    fn two_accounts_keep_their_own_solves() {
        let status = Arc::new(MailboxSignupStatus::default());
        let alice = account(1);
        let bob = account(2);
        let alice_guard =
            MailboxSignupGuard::begin(Arc::clone(&status), invalidations(), alice, 12, 1_000);
        let bob_guard =
            MailboxSignupGuard::begin(Arc::clone(&status), invalidations(), bob, 16, 2_000);
        assert_eq!(
            status.current(alice),
            Some(MailboxSignupProgress {
                bits: 12,
                started_at: 1_000,
            })
        );
        assert_eq!(
            status.current(bob),
            Some(MailboxSignupProgress {
                bits: 16,
                started_at: 2_000,
            })
        );
        drop(alice_guard);
        assert_eq!(status.current(alice), None);
        assert_eq!(
            status.current(bob),
            Some(MailboxSignupProgress {
                bits: 16,
                started_at: 2_000,
            })
        );
        drop(bob_guard);
        assert_eq!(status.current(bob), None);
    }

    #[test]
    fn a_solve_start_and_end_tell_account_readers() {
        use crate::friend_test_support::account::Account;

        const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let account = Account::new(WORDS, 91);
        let mut events = account.app.subscribe_state_invalidations();
        while events.try_recv().is_ok() {}

        let guard = account.app.begin_mailbox_signup(account.id, 12);
        let progress = account
            .app
            .mailbox_signup_progress(account.id)
            .expect("the solve is visible");
        assert_eq!(progress.bits, 12);
        assert!(progress.started_at > 0);
        assert!(mentions_account(&mut events), "start invalidation");

        account.app.finish_mailbox_signup(guard);
        assert_eq!(account.app.mailbox_signup_progress(account.id), None);
        assert!(mentions_account(&mut events), "end invalidation");
    }

    #[test]
    fn a_dropped_solve_clears_and_invalidates_account_readers() {
        use crate::friend_test_support::account::Account;

        const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let account = Account::new(WORDS, 92);
        let mut events = account.app.subscribe_state_invalidations();
        while events.try_recv().is_ok() {}

        let guard = account.app.begin_mailbox_signup(account.id, 15);
        assert!(mentions_account(&mut events), "start invalidation");
        drop(guard);
        assert_eq!(account.app.mailbox_signup_progress(account.id), None);
        assert!(mentions_account(&mut events), "drop invalidation");
    }

    #[test]
    fn a_newer_solve_owns_the_status_and_an_older_guard_leaves_it() {
        let status = Arc::new(MailboxSignupStatus::default());
        let alice = account(1);
        let older =
            MailboxSignupGuard::begin(Arc::clone(&status), invalidations(), alice, 12, 1_000);
        let newer =
            MailboxSignupGuard::begin(Arc::clone(&status), invalidations(), alice, 16, 2_000);
        assert_eq!(
            status.current(alice),
            Some(MailboxSignupProgress {
                bits: 16,
                started_at: 2_000,
            })
        );
        drop(older);
        assert_eq!(
            status.current(alice),
            Some(MailboxSignupProgress {
                bits: 16,
                started_at: 2_000,
            })
        );
        drop(newer);
        assert_eq!(status.current(alice), None);
    }
}
