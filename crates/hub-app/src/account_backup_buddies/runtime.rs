//! Meets this account's backup buddies on a coarse tick and whenever trust or this account's
//! own backup changes. A buddy that proved it holds the newest backup is met again only after
//! [`VERIFIED_FOR`]; a meeting that fails retries with a doubling delay up to [`RETRY_MAX`].
//! Buddies are met one after another, so at most one transfer runs at a time.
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

const TICK: Duration = Duration::from_secs(10 * 60);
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
            let mut tick = tokio::time::interval(TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut schedule = BTreeMap::new();
            loop {
                tokio::select! {
                    () = cancellation.cancelled() => return,
                    _ = tick.tick() => {}
                    () = app.backup_buddy_wake.notified() => schedule.clear(),
                }
                tokio::select! {
                    () = cancellation.cancelled() => return,
                    () = meet_due(&app, &endpoint, account, &mut schedule) => {}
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

/// When a buddy is met next, and how many meetings in a row failed.
#[derive(Clone, Copy)]
struct Due {
    at: Instant,
    failures: u32,
}

async fn meet_due(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    account: AccountId,
    schedule: &mut BTreeMap<AccountId, Due>,
) {
    let Ok(status) = app.backup_buddies_status() else {
        return;
    };
    if app
        .store()
        .local_identity()
        .ok()
        .flatten()
        .is_none_or(|identity| identity.account_id() != account)
    {
        return;
    }
    let own = status.own_backup;
    schedule.retain(|peer, _| status.buddies.iter().any(|buddy| buddy.account == *peer));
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
            },
            // A buddy whose every device refused the protocol with a confirmed
            // refusal is met again once its block ends (D7).
            Ok(Err(BackupExchangeError::PeerLacksProtocol { retry_after })) => Due {
                at: Instant::now() + retry_after,
                failures: schedule.get(&buddy.account).map_or(0, |due| due.failures),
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
                }
            }
        };
        schedule.insert(buddy.account, next);
    }
}

/// Check timestamps are shown to the user as "verified 2 h ago"; they are wall-clock times
/// this device records, never compared with a peer's clock.
fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}
