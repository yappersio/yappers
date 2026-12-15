//! Meets this account's backup buddies when one is due and whenever trust or this account's
//! own backup changes. A buddy that proved it holds the newest backup is met again only after
//! [`VERIFIED_FOR`]; a meeting that fails retries with a doubling delay up to [`RETRY_MAX`],
//! which a change (a trust statement, a new own backup) cuts short (#53). Buddies are met one after another, so at most one
//! transfer runs at a time.
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::ids::AccountId;
use hub_net::IrohEndpoint;
use tokio::time::Instant;

use super::protocol::{BackupExchangeError, MeetOutcome, meet};
use crate::HubApp;

/// A meeting carries at most one backup each way after its control frames.
const MEETING_TIMEOUT: Duration = super::protocol::FILE_EXCHANGE_TIMEOUT;
const VERIFIED_FOR: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY_MIN: Duration = Duration::from_secs(60);
const RETRY_MAX: Duration = Duration::from_secs(6 * 60 * 60);

pub(crate) struct BackupBuddyRuntime {
    cancel: tokio_util::sync::CancellationToken,
    join: tokio::task::JoinHandle<()>,
}

impl BackupBuddyRuntime {
    pub(crate) fn spawn(app: Arc<HubApp>, endpoint: IrohEndpoint, account: AccountId) -> Self {
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancellation = cancel.clone();
        let join = tokio::spawn(async move {
            let mut schedule = BTreeMap::new();
            loop {
                let next = tokio::select! {
                    () = cancellation.cancelled() => return,
                    met = meet_due(&app, &endpoint, account, &mut schedule) => {
                        // #9: an unreadable status is read again after the shortest retry.
                        if met { next_due(&schedule) } else { Some(Instant::now() + RETRY_MIN) }
                    }
                };
                tokio::select! {
                    () = cancellation.cancelled() => return,
                    () = sleep_until(next) => {}
                    () = app.backup_buddy_wake.notified() => forget_verified(&mut schedule),
                }
            }
        });
        Self { cancel, join }
    }

    pub(crate) async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        self.join.await
    }
}

/// When a buddy is met next, how many meetings in a row failed, and whether the last one
/// verified the buddy holds the newest backup.
#[derive(Clone, Copy)]
pub(super) struct Due {
    at: Instant,
    failures: u32,
    verified: bool,
    /// The own backup version the buddy refused to keep: it is not offered again until this
    /// account's newest backup changes (a lineage the buddy may accept).
    refused: Option<hub_core::account_backup::AccountBackupVersion>,
    /// This signed withdrawal already had a successful exchange this session.
    /// This says nothing about other devices or deletion on the remote side.
    sent_withdrawal: Option<u64>,
}

/// The soonest meeting due; `None` with no buddy to meet, until a change wakes the runtime.
pub(super) fn next_due(schedule: &BTreeMap<AccountId, Due>) -> Option<Instant> {
    schedule
        .values()
        .filter(|due| due.sent_withdrawal.is_none())
        .map(|due| due.at)
        .min()
}

/// #9/#53: a change (a new own backup, a trust statement, a friend's accept) makes every
/// verified buddy due again, and a buddy waiting out failures too: the change is the event
/// the backoff waited for. Only a confirmed protocol refusal (`PeerLacksProtocol`, no failure
/// counted) keeps its block.
fn forget_verified(schedule: &mut BTreeMap<AccountId, Due>) {
    schedule.retain(|_, due| {
        due.sent_withdrawal.is_some()
            || due.refused.is_some()
            || (!due.verified && due.failures == 0)
    });
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn meet_due(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    account: AccountId,
    schedule: &mut BTreeMap<AccountId, Due>,
) -> bool {
    let Ok(status) = app.backup_buddies_status() else {
        return false;
    };
    if app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .is_none_or(|identity| identity.account_id() != account)
    {
        schedule.clear();
        return true;
    }
    let own = status.own_backup;
    // RS-6: a buddy whose friendship ended (removed, ignored or blocked) is not met, and the
    // copy this device held for them goes. A friendship the view merely lost -- the freeze
    // window after a device removal, until its cutoffs arrive -- keeps its copy and is not met
    // for now; only an explicit ending drops a copy.
    let mut former = std::collections::HashSet::new();
    let mut absent = std::collections::HashSet::new();
    if let Ok(contacts) = app.backup_contact_states(account) {
        for buddy in &status.buddies {
            let state = contacts.get(&buddy.account).copied();
            if matches!(
                state,
                Some(
                    hub_core::wire::ContactState::ACCEPTED | hub_core::wire::ContactState::PENDING
                )
            ) {
                continue;
            }
            if !buddy.withdrawn {
                schedule.remove(&buddy.account);
            }
            if !app.backup_friend_ended(account, buddy.account, state) {
                absent.insert(buddy.account);
                continue;
            }
            former.insert(buddy.account);
            if buddy.holding.is_some()
                && app
                    .store()
                    .backup_buddies()
                    .drop_held(buddy.account)
                    .unwrap_or(false)
            {
                tracing::info!(peer = ?buddy.account, "backup buddies: dropped a former friend's copy");
                app.notify_backup_buddies_changed(account);
            }
        }
    } else {
        schedule.clear();
        return false;
    }
    let scheduled: std::collections::HashSet<_> = status
        .buddies
        .iter()
        .filter(|buddy| buddy.trusted || (buddy.withdrawn && (buddy.eligible || buddy.trusts_back)))
        .map(|buddy| buddy.account)
        .collect();
    schedule.retain(|peer, _| scheduled.contains(peer));
    // A buddy either side still trusts is met: to hand over and check the backup, to learn
    // whether trust is returned, or to deliver a revocation so the friend drops the copy.
    // #53: a friend who trusts this account but whom this account never answered has no
    // statement of ours to meet with; that is no failure and backs nothing off. The local
    // accept records our statement and wakes this runtime, which meets the friend at once.
    for buddy in status
        .buddies
        .iter()
        .filter(|buddy| scheduled.contains(&buddy.account))
        .filter(|buddy| {
            buddy.withdrawn
                || (!former.contains(&buddy.account) && !absent.contains(&buddy.account))
        })
    {
        if buddy.trusted && !app.friend_backup_exchange_enabled() {
            schedule.remove(&buddy.account);
            continue;
        }
        let withdrawal = buddy
            .own_statement
            .as_ref()
            .filter(|statement| !statement.unsigned.granted)
            .map(|statement| statement.unsigned.sequence);
        if let Some(sent) = schedule
            .get(&buddy.account)
            .and_then(|due| due.sent_withdrawal)
        {
            if withdrawal == Some(sent) {
                continue;
            }
            schedule.remove(&buddy.account);
        }
        let now = Instant::now();
        let own_version = own.map(|own| own.backup_version);
        match schedule
            .get(&buddy.account)
            .map(|due| (due.at, due.refused))
        {
            // #58/#59: the buddy refused this very copy; it waits for a new lineage. 0.0.3
            // review B5: the row's deadline moves on, or an overdue refusal made every pass
            // due at once and the worker spun; and a revocation of ours (we no longer trust
            // the buddy) is still delivered, whatever the buddy refused.
            Some((at, Some(refused))) if Some(refused) == own_version && buddy.trusted => {
                if at <= now
                    && let Some(due) = schedule.get_mut(&buddy.account)
                {
                    due.at = now + RETRY_MAX;
                }
                continue;
            }
            // The newest backup changed since the refusal: offer it at once.
            Some((_, Some(_))) => {}
            Some((at, None)) if at > now => continue,
            _ => {}
        }
        let current = buddy.trusted
            && buddy.trusts_back
            && own.is_some_and(|own| {
                buddy.verified.is_some_and(|verified| {
                    verified.backup_version == own.backup_version
                        && verified.ciphertext_hash == own.ciphertext_hash
                        && wall_clock_ms().saturating_sub(verified.verified_at_ms)
                            < VERIFIED_FOR.as_millis() as u64
                })
            });
        if current {
            schedule.insert(
                buddy.account,
                Due {
                    at: now + VERIFIED_FOR,
                    failures: 0,
                    verified: true,
                    refused: None,
                    sent_withdrawal: None,
                },
            );
            continue;
        }
        let Some(transfer) = app.backup_meeting(account, buddy) else {
            schedule.remove(&buddy.account);
            continue;
        };
        let meeting = tokio::time::timeout(
            MEETING_TIMEOUT,
            meet(app, endpoint, buddy.account, wall_clock_ms()),
        );
        let result = tokio::select! {
            biased;
            () = transfer.cancelled() => {
                schedule.remove(&buddy.account);
                continue;
            }
            result = meeting => result,
        };
        tracing::info!(
            peer = ?buddy.account,
            outcome = ?result.as_ref().map(|met| met.as_ref().map_err(ToString::to_string)),
            "backup buddies: met a buddy"
        );
        let sent_withdrawal = withdrawal.filter(|sequence| {
            app.backup_trust_floor(account, buddy.account)
                .is_none_or(|held| held <= *sequence)
        });
        let next = match result {
            Ok(Ok(MeetOutcome::Verified | MeetOutcome::Exchanged)) => Due {
                at: Instant::now() + VERIFIED_FOR,
                failures: 0,
                verified: true,
                refused: None,
                sent_withdrawal,
            },
            // A buddy whose every device refused the protocol with a confirmed
            // refusal is met again once its block ends (D7).
            Ok(Err(BackupExchangeError::PeerLacksProtocol { retry_after })) => Due {
                at: Instant::now() + retry_after,
                failures: schedule.get(&buddy.account).map_or(0, |due| due.failures),
                verified: false,
                refused: None,
                sent_withdrawal: None,
            },
            // A refused copy is not offered again until the newest backup changes.
            Ok(Ok(MeetOutcome::Refused)) if own_version.is_some() => Due {
                at: Instant::now() + RETRY_MAX,
                failures: 0,
                verified: false,
                refused: own_version,
                sent_withdrawal: None,
            },
            // A refusal, a buddy whose disk is full, or an unreachable buddy is retried later,
            // never in a tight loop; a full disk never marks the version refused.
            Ok(Ok(MeetOutcome::Refused | MeetOutcome::HolderFull) | Err(_)) | Err(_) => {
                let failures = schedule
                    .get(&buddy.account)
                    .map_or(0, |due| due.failures)
                    .saturating_add(1);
                let delay = RETRY_MIN
                    .saturating_mul(1 << failures.min(16))
                    .min(RETRY_MAX);
                Due {
                    at: Instant::now() + delay,
                    failures,
                    verified: false,
                    refused: None,
                    sent_withdrawal: None,
                }
            }
        };
        schedule.insert(buddy.account, next);
    }
    true
}

/// Check timestamps are shown to the user as "verified 2 h ago"; they are wall-clock times
/// this device records, never compared with a peer's clock.
fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[cfg(test)]
impl Due {
    /// A row whose buddy refused `version`, due at `at`.
    pub(super) fn refused_for_test(
        at: Instant,
        version: hub_core::account_backup::AccountBackupVersion,
    ) -> Self {
        Self {
            at,
            failures: 0,
            verified: false,
            refused: Some(version),
            sent_withdrawal: None,
        }
    }

    pub(super) fn at_for_test(&self) -> Instant {
        self.at
    }

    pub(super) fn refused_for_check(
        &self,
    ) -> Option<hub_core::account_backup::AccountBackupVersion> {
        self.refused
    }
}

#[cfg(test)]
pub(super) async fn meet_due_for_test(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    account: AccountId,
    schedule: &mut BTreeMap<AccountId, Due>,
) -> bool {
    meet_due(app, endpoint, account, schedule).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn revoked_buddy_is_removed_from_the_schedule() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("revoked-buddy");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let root = app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(identity.account_id(), hub_crypto::VaultRecordKind::Root),
                &password,
                1,
            )
            .unwrap();
        let peer = AccountId::from_bytes([7; 32]);
        app.set_backup_buddy(Some(&root), peer, false).unwrap();
        let node = app
            .unlock_local_device_password(&password, 1)
            .unwrap()
            .bind(hub_net::EndpointMode::LocalOnly)
            .await
            .unwrap();
        let mut schedule = BTreeMap::from([(
            peer,
            Due {
                at: Instant::now() - RETRY_MIN,
                failures: 1,
                verified: false,
                refused: None,
                sent_withdrawal: None,
            },
        )]);
        assert!(meet_due(&app, node.endpoint(), identity.account_id(), &mut schedule).await);
        assert!(schedule.is_empty());
        assert_eq!(next_due(&schedule), None);
        node.endpoint().close().await;
    }

    /// #9/#53: the runtime sleeps until the soonest buddy is due, and a change re-meets
    /// verified buddies and those in a failure backoff at once; only a confirmed protocol
    /// refusal keeps its block.
    #[test]
    fn a_change_cuts_failure_backoff_and_keeps_a_refusal_block() {
        let now = Instant::now();
        let mut schedule = BTreeMap::new();
        assert_eq!(next_due(&schedule), None);
        let (verified, failing, refused) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([3; 32]),
        );
        schedule.insert(
            verified,
            Due {
                at: now + VERIFIED_FOR,
                failures: 0,
                verified: true,
                refused: None,
                sent_withdrawal: None,
            },
        );
        schedule.insert(
            failing,
            Due {
                at: now + RETRY_MAX,
                failures: 9,
                verified: false,
                refused: None,
                sent_withdrawal: None,
            },
        );
        schedule.insert(
            refused,
            Due {
                at: now + RETRY_MIN,
                failures: 0,
                verified: false,
                refused: None,
                sent_withdrawal: None,
            },
        );
        assert_eq!(next_due(&schedule), Some(now + RETRY_MIN));
        forget_verified(&mut schedule);
        assert!(!schedule.contains_key(&verified));
        assert!(
            !schedule.contains_key(&failing),
            "an accept must not wait out a backoff"
        );
        assert_eq!(next_due(&schedule), Some(now + RETRY_MIN));
    }

    /// #58/#59: a copy the buddy refused stays unsent across changes until the newest backup
    /// itself changes.
    #[test]
    fn a_refused_copy_survives_a_change_and_waits_for_a_new_lineage() {
        let refused = AccountId::from_bytes([4; 32]);
        let version = hub_core::account_backup::AccountBackupVersion {
            counter: 3,
            author_device_id: hub_core::ids::DeviceId::from_bytes([5; 32]),
        };
        let mut schedule = BTreeMap::from([(
            refused,
            Due {
                at: Instant::now() + RETRY_MAX,
                failures: 0,
                verified: false,
                refused: Some(version),
                sent_withdrawal: None,
            },
        )]);
        forget_verified(&mut schedule);
        assert_eq!(schedule[&refused].refused, Some(version));
    }
}
