//! Meets this account's backup buddies when one is due and whenever trust or this account's
//! own backup changes. A buddy that proved it holds the newest backup is met again only after
//! [`VERIFIED_FOR`]; a meeting that fails retries with a doubling delay up to [`RETRY_MAX`],
//! which a change does not cut short. Buddies are met one after another, so at most one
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

const MEETING_TIMEOUT: Duration = Duration::from_secs(120);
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
struct Due {
    at: Instant,
    failures: u32,
    verified: bool,
}

/// The soonest meeting due; `None` with no buddy to meet, until a change wakes the runtime.
fn next_due(schedule: &BTreeMap<AccountId, Due>) -> Option<Instant> {
    schedule.values().map(|due| due.at).min()
}

/// #9: a change (a new own backup, a trust statement) makes every verified buddy due again;
/// a buddy in its failure or refusal backoff keeps it, and one never met has no entry.
fn forget_verified(schedule: &mut BTreeMap<AccountId, Due>) {
    schedule.retain(|_, due| !due.verified);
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
    schedule.retain(|peer, _| {
        status
            .buddies
            .iter()
            .any(|buddy| buddy.account == *peer && (buddy.trusted || buddy.trusts_back))
    });
    // A buddy either side still trusts is met: to hand over and check the backup, to learn
    // whether trust is returned, or to deliver a revocation so the friend drops the copy.
    for buddy in status
        .buddies
        .iter()
        .filter(|buddy| buddy.trusted || buddy.trusts_back)
    {
        let now = Instant::now();
        if schedule.get(&buddy.account).is_some_and(|due| due.at > now) {
            continue;
        }
        let current = buddy.trusted
            && buddy.trusts_back
            && own.is_some_and(|own| {
                buddy.verified.is_some_and(|verified| {
                    verified.backup_version == own.backup_version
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
                },
            );
            continue;
        }
        let result = tokio::time::timeout(
            MEETING_TIMEOUT,
            meet(app, endpoint, buddy.account, wall_clock_ms()),
        )
        .await;
        let next = match result {
            Ok(Ok(MeetOutcome::Verified | MeetOutcome::Exchanged)) => Due {
                at: Instant::now() + VERIFIED_FOR,
                failures: 0,
                verified: true,
            },
            // A buddy whose every device refused the protocol with a confirmed
            // refusal is met again once its block ends (D7).
            Ok(Err(BackupExchangeError::PeerLacksProtocol { retry_after })) => Due {
                at: Instant::now() + retry_after,
                failures: schedule.get(&buddy.account).map_or(0, |due| due.failures),
                verified: false,
            },
            // A refusal or an unreachable buddy is retried later, never in a tight loop.
            Ok(Ok(MeetOutcome::Refused) | Err(_)) | Err(_) => {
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
            },
        )]);
        assert!(meet_due(&app, node.endpoint(), identity.account_id(), &mut schedule).await);
        assert!(schedule.is_empty());
        assert_eq!(next_due(&schedule), None);
        node.endpoint().close().await;
    }

    /// #9: the runtime sleeps until the soonest buddy is due, and a change re-meets verified
    /// buddies at once while one in its failure backoff keeps waiting.
    #[test]
    fn a_change_keeps_failure_backoff_and_the_soonest_due_wakes() {
        let now = Instant::now();
        let mut schedule = BTreeMap::new();
        assert_eq!(next_due(&schedule), None);
        let (verified, failing) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        schedule.insert(
            verified,
            Due {
                at: now + VERIFIED_FOR,
                failures: 0,
                verified: true,
            },
        );
        schedule.insert(
            failing,
            Due {
                at: now + RETRY_MAX,
                failures: 9,
                verified: false,
            },
        );
        assert_eq!(next_due(&schedule), Some(now + RETRY_MAX));
        forget_verified(&mut schedule);
        assert!(!schedule.contains_key(&verified));
        assert_eq!(schedule[&failing].failures, 9);
        assert_eq!(next_due(&schedule), Some(now + RETRY_MAX));
    }
}
