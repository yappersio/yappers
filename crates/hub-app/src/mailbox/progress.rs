//! In-memory progress of the proof of work a mailbox signup is solving.
//! It never changes durable state and is not part of an account snapshot.

use crate::HubApp;
use hub_core::{ids::AccountId, sync::LockExt};
use std::sync::{Arc, Mutex};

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
    current: Option<(AccountId, u64, MailboxSignupProgress)>,
}

impl MailboxSignupStatus {
    fn current(&self, account: AccountId) -> Option<MailboxSignupProgress> {
        let state = self.current.lock_unpoisoned();
        let (owner, _, progress) = state.current.as_ref()?;
        (*owner == account).then_some(*progress)
    }
}

/// Clears its own solve when dropped; a newer solve of the same account stays.
pub(crate) struct MailboxSignupGuard {
    status: Arc<MailboxSignupStatus>,
    account: AccountId,
    generation: u64,
}

impl MailboxSignupGuard {
    fn begin(
        status: Arc<MailboxSignupStatus>,
        account: AccountId,
        bits: u8,
        started_at: u64,
    ) -> Self {
        let mut state = status.current.lock_unpoisoned();
        let generation = state.generation.wrapping_add(1);
        state.generation = generation;
        state.current = Some((
            account,
            generation,
            MailboxSignupProgress { bits, started_at },
        ));
        drop(state);
        Self {
            status,
            account,
            generation,
        }
    }

    const fn account(&self) -> AccountId {
        self.account
    }
}

impl Drop for MailboxSignupGuard {
    fn drop(&mut self) {
        let mut state = self.status.current.lock_unpoisoned();
        if state
            .current
            .as_ref()
            .is_some_and(|(account, generation, _)| {
                *account == self.account && *generation == self.generation
            })
        {
            state.current = None;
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
        let guard = MailboxSignupGuard::begin(
            Arc::clone(&self.mailbox_signup),
            account,
            bits,
            hub_core::time::unix_now_ms_saturating(),
        );
        self.notify_account_projection_changed(account);
        guard
    }

    /// Clears the solve this guard owns and invalidates account readers once more.
    pub(crate) fn finish_mailbox_signup(&self, guard: MailboxSignupGuard) {
        let account = guard.account();
        drop(guard);
        self.notify_account_projection_changed(account);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::{MailboxSignupGuard, MailboxSignupProgress, MailboxSignupStatus};
    use hub_core::ids::AccountId;
    use std::sync::Arc;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    #[test]
    fn a_solve_is_visible_only_to_its_account_until_its_guard_ends() {
        let status = Arc::new(MailboxSignupStatus::default());
        let alice = account(1);
        let bob = account(2);
        let guard = MailboxSignupGuard::begin(Arc::clone(&status), alice, 12, 1_000);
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
    fn a_solve_start_and_end_tell_account_readers() {
        use crate::{StateInvalidationScope, friend_test_support::account::Account};

        const WORDS: &str =
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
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
        let mentions_account =
            |events: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>| {
                std::iter::from_fn(|| events.try_recv().ok()).any(|event| {
                    event
                        .scopes
                        .as_slice()
                        .contains(&StateInvalidationScope::AccountProjection)
                })
            };
        assert!(mentions_account(&mut events), "start invalidation");

        account.app.finish_mailbox_signup(guard);
        assert_eq!(account.app.mailbox_signup_progress(account.id), None);
        assert!(mentions_account(&mut events), "end invalidation");
    }

    #[test]
    fn a_newer_solve_owns_the_status_and_an_older_guard_leaves_it() {
        let status = Arc::new(MailboxSignupStatus::default());
        let alice = account(1);
        let older = MailboxSignupGuard::begin(Arc::clone(&status), alice, 12, 1_000);
        let newer = MailboxSignupGuard::begin(Arc::clone(&status), alice, 16, 2_000);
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
