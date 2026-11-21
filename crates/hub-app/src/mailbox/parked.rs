//! One finite startup/foreground replay page uses current authority and shared semantic commits.
//! No network, transport ACK, receipt, timer or unbounded parked-table scan is created here.

mod process;
use super::fetch::{FetchLease, FetchOpportunity};
use hub_core::ids::AccountId;
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{
    MailboxError, MailboxResult, MailboxScanCursor, parked::ParkedMailboxIssue,
};
pub(crate) use process::{notify, own_reads};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Semaphore;

struct InFlight(Arc<AtomicBool>);
impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
#[derive(Clone)]
struct Lease {
    _active: Arc<InFlight>,
    _account: FetchLease,
}

/// Scoped failures leave their exact original evidence available for a later opportunity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayIssue {
    /// Stored metadata or content requires another house format.
    Unsupported,
    /// Current authority, retained keys, or a local CAS is not ready.
    Deferred,
    /// One malformed/misbound item was isolated while later known rows continued.
    Invalid,
    /// One stored value exceeds the bounded replay page allowance.
    TooLarge,
}
/// Result of at most 64 scanned rows and one MiB of encoded house values.
pub struct ReplayReport {
    /// Actual inspected rows, including skipped malformed entries.
    pub scanned: usize,
    /// Complete inspected key/value bytes.
    pub bytes: usize,
    /// Known semantic items whose parked originals were atomically settled.
    pub settled: usize,
    /// Current unsupported items retained with an updated format marker.
    pub retained: usize,
    /// At most one scoped diagnostic per scanned row.
    pub issues: Vec<ReplayIssue>,
    /// A later explicitly triggered opportunity can continue the saved cursor.
    pub more: bool,
}

/// One account's replay cursor and blocking lane, shared across trigger clones.
#[derive(Clone)]
pub struct ParkedReplayCoordinator {
    account: AccountId,
    busy: Arc<AtomicBool>,
    cursor: Arc<Mutex<Option<MailboxScanCursor>>>,
    cpu: Arc<Semaphore>,
}
impl ParkedReplayCoordinator {
    /// Creates an account runtime component without starting any task.
    pub fn new(account: AccountId) -> Self {
        Self {
            account,
            busy: Arc::new(AtomicBool::new(false)),
            cursor: Arc::new(Mutex::new(None)),
            cpu: Arc::new(Semaphore::new(1)),
        }
    }
    fn enter(&self, account_lease: FetchLease) -> MailboxResult<Lease> {
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| MailboxError::StateChanged)?;
        Ok(Lease {
            _active: Arc::new(InFlight(Arc::clone(&self.busy))),
            _account: account_lease,
        })
    }
    async fn blocking<T: Send + 'static>(
        &self,
        lease: Lease,
        app: Arc<crate::HubApp>,
        work: impl FnOnce(&crate::HubApp) -> MailboxResult<T> + Send + 'static,
    ) -> MailboxResult<T> {
        let permit = Arc::clone(&self.cpu)
            .acquire_owned()
            .await
            .map_err(|_| MailboxError::StateChanged)?;
        tokio::task::spawn_blocking(move || {
            let (_lease, _permit) = (lease, permit);
            work(&app)
        })
        .await
        .map_err(|_| MailboxError::StateChanged)?
    }
    /// Replays one page after a format/key/authority trigger. A cancelled waiter
    /// leaves its lease and any owned delivery lock in the admitted blocking job.
    /// `now_ms` is the current corrected time for postcommit profile caching only;
    /// original accepted time controls historical packet reopening.
    pub async fn opportunity(
        &self,
        app: Arc<crate::HubApp>,
        device: Arc<DeviceKeyBundle>,
        retained: Vec<Arc<DeviceKeyBundle>>,
        now_ms: u64,
        opportunity: &mut FetchOpportunity,
    ) -> MailboxResult<ReplayReport> {
        let reservation = opportunity.reserve_replay_page(self.account)?;
        let report = tokio::time::timeout_at(
            opportunity.deadline(),
            self.run(app, device, retained, now_ms, opportunity.lease()),
        )
        .await
        .map_err(|_| MailboxError::StateChanged)??;
        opportunity
            .settle_local(reservation, report.scanned, report.bytes)
            .map_err(|_| MailboxError::Integrity("parked replay allowance"))?;
        Ok(report)
    }
    async fn run(
        &self,
        app: Arc<crate::HubApp>,
        device: Arc<DeviceKeyBundle>,
        retained: Vec<Arc<DeviceKeyBundle>>,
        now_ms: u64,
        account_lease: FetchLease,
    ) -> MailboxResult<ReplayReport> {
        if retained.len() > 32
            || retained.iter().any(|key| {
                key.device_id() != device.device_id() || key.generation() != device.generation()
            })
        {
            return Err(MailboxError::InvalidInput("retained replay keys"));
        }
        let lease = self.enter(account_lease)?;
        let account = self.account;
        let after = self
            .cursor
            .lock()
            .map_err(|_| MailboxError::StateChanged)?
            .clone();
        let preflight_device = Arc::clone(&device);
        let page = self
            .blocking(lease.clone(), Arc::clone(&app), move |app| {
                let identity = app
                    .store()
                    .local_identity()?
                    .ok_or(MailboxError::PendingAuthority)?;
                if identity.account_id() != account
                    || identity.device_id() != preflight_device.device_id()
                    || identity.device_generation() != preflight_device.generation()
                {
                    return Err(MailboxError::StateChanged);
                }
                app.store().mailbox().parked_mailbox_page(
                    account,
                    hub_core::FORMAT_LEVEL,
                    after.as_ref(),
                    64,
                )
            })
            .await?;
        let mut report = ReplayReport {
            scanned: page.scanned,
            bytes: page.bytes,
            settled: 0,
            retained: 0,
            issues: page
                .issues
                .into_iter()
                .filter(|issue| *issue != ParkedMailboxIssue::Unsupported)
                .map(|issue| match issue {
                    ParkedMailboxIssue::Unsupported | ParkedMailboxIssue::UnsupportedOpaque => {
                        ReplayIssue::Unsupported
                    }
                    ParkedMailboxIssue::Invalid => ReplayIssue::Invalid,
                    ParkedMailboxIssue::TooLarge => ReplayIssue::TooLarge,
                })
                .collect(),
            more: page.more,
        };
        let retained = Arc::new(retained);
        for row in page.rows {
            let keys = Arc::clone(&retained);
            let local = Arc::clone(&device);
            let action = self
                .blocking(lease.clone(), Arc::clone(&app), move |app| {
                    process::prepare(app, row, &local, &keys, now_ms)
                })
                .await;
            let action = match action {
                Ok(action) => action,
                Err(error @ MailboxError::Store(_)) => return Err(error),
                Err(error) => {
                    report.issues.push(process::issue(&error));
                    continue;
                }
            };
            match action {
                process::Action::Retained => {
                    report.retained += 1;
                    report.issues.push(ReplayIssue::Unsupported);
                }
                process::Action::Done => report.settled += 1,
                process::Action::Own(prepared) => {
                    let guard = match prepared.delete_target() {
                        Some(target) => Some(
                            app.delivery_lock(target)
                                .ok_or(MailboxError::StateChanged)?
                                .lock_owned()
                                .await,
                        ),
                        None => None,
                    };
                    let result = self
                        .blocking(lease.clone(), Arc::clone(&app), move |app| {
                            let _guard = guard;
                            let result = app.store().mailbox().commit_own_history(*prepared)?;
                            if !result.parked {
                                process::own_reads(app, account, &result);
                                process::notify(app, account, result.peer, result.cancelled);
                            }
                            Ok(result.parked)
                        })
                        .await;
                    match result {
                        Ok(true) => {
                            report.retained += 1;
                            report.issues.push(ReplayIssue::Unsupported);
                        }
                        Ok(false) => report.settled += 1,
                        Err(error @ MailboxError::Store(_)) => return Err(error),
                        Err(error) => report.issues.push(process::issue(&error)),
                    }
                }
            }
        }
        *self.cursor.lock().map_err(|_| MailboxError::StateChanged)? =
            if page.more { page.next } else { None };
        Ok(report)
    }
}

#[cfg(test)]
mod tests;
