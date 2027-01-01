//! One account receive actor. Desktop has a five-minute backstop; phones run
//! only explicit startup/foreground/wake opportunities. Bursts share active work.
use crate::{MailboxInbox, MailboxInboxError, MailboxPollReport};
use hub_net::IrohEndpoint;
use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

mod health;
mod run;
pub use health::DeliveryHealth;
#[cfg(test)]
mod tests;

/// Desktop backstop interval; it never creates per-contact polling.
pub const MAILBOX_DESKTOP_BACKSTOP: Duration = Duration::from_secs(300);
/// Stop budget for this actor; detached store work retains its account lease.
pub const MAILBOX_FETCH_SHUTDOWN: Duration = Duration::from_secs(3);
const COMMAND_CAPACITY: usize = 32;
const COMPLETION_CAPACITY: usize = 32;

/// Shell-selected receive scheduling; protocol budgets are fixed independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxFetchSchedule {
    /// Existing desktop networking plus one five-minute backstop.
    Desktop,
    /// Foreground/push/network events only; no mailbox timer.
    Phone,
}
/// Current receive owner configuration, without legacy endpoint or item knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRuntimeConfig {
    /// Explicit shell scheduling mode.
    pub schedule: MailboxFetchSchedule,
}
impl Default for MailboxPollRuntimeConfig {
    fn default() -> Self {
        Self {
            schedule: if cfg!(any(target_os = "android", target_os = "ios")) {
                MailboxFetchSchedule::Phone
            } else {
                MailboxFetchSchedule::Desktop
            },
        }
    }
}
/// One existing application/lifecycle event, never a per-contact timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPollTrigger {
    /// The owner was constructed on the existing account endpoint.
    Startup,
    /// Desktop backstop deadline.
    Interval,
    /// Foreground, push or explicit user retry.
    Manual,
    /// Explicit catalog/control/network-change notification.
    ConfigurationChanged,
    /// The application returned to the foreground.
    Foreground,
    /// The existing endpoint regained network connectivity.
    Reconnect,
    /// Current authority or configuration changed on the same endpoint/device.
    Configuration,
    /// Retained local ciphertext reached its retry deadline; the only run without network.
    Due,
    /// A later desktop check that follows a start, reconnect or foreground.
    Recheck,
}
impl MailboxPollTrigger {
    /// Whether an opportunity begun by this trigger asks the mailboxes.
    const fn uses_network(self) -> bool {
        !matches!(self, Self::Due)
    }
}
/// Receive observations contain no user-level Delivered/Read promise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPollRuntimeOutcome {
    /// One shared opportunity is active.
    Running,
    /// At least one current reader completed bounded receive work.
    Completed(MailboxPollReport),
    /// No current reader completed; pending setup or scoped failure remains visible.
    Failed(MailboxPollReport),
}
/// Small Settings/runtime snapshot; packet/key material is never carried here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRuntimeSnapshot {
    /// Actual trigger that began this opportunity.
    pub trigger: MailboxPollTrigger,
    /// Actual observation, without inferred recipient persistence.
    pub outcome: MailboxPollRuntimeOutcome,
    /// When the last opportunity finished, in Unix milliseconds; zero before one did.
    pub last_checked_at_ms: u64,
}

/// Account-owned current fetch worker, sharing the existing endpoint and inbox.
pub struct MailboxPollRuntime {
    handle: MailboxPollHandle,
    startup: Option<oneshot::Receiver<()>>,
    join: Option<JoinHandle<()>>,
    completions: broadcast::Sender<MailboxPollRuntimeSnapshot>,
}
/// Wake handle captured without holding application/shell locks over I/O.
#[derive(Clone)]
pub(crate) struct MailboxPollHandle(
    mpsc::Sender<Command>,
    watch::Receiver<Option<MailboxPollRuntimeSnapshot>>,
);
impl MailboxPollHandle {
    pub(crate) fn trigger(
        &self,
        trigger: MailboxPollTrigger,
    ) -> Result<bool, MailboxPollRuntimeError> {
        match self.0.try_send(Command::Fetch {
            trigger,
            reply: None,
        }) {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => Ok(false),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(MailboxPollRuntimeError::RuntimeClosed)
            }
        }
    }
    /// Waits for a network opportunity begun after this wake, coalescing concurrent waiters.
    pub(crate) async fn poll_now(&self) -> Result<MailboxPollReport, MailboxPollRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.0
            .send(Command::Fetch {
                trigger: MailboxPollTrigger::Manual,
                reply: Some(reply),
            })
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?
    }
}
impl MailboxPollRuntime {
    /// Starts one bounded actor without reading storage or waiting for a mailbox.
    pub fn spawn(
        inbox: Arc<MailboxInbox>,
        endpoint: IrohEndpoint,
        config: MailboxPollRuntimeConfig,
    ) -> Result<Self, MailboxPollRuntimeError> {
        Self::spawn_work(Arc::new(AccountWork { inbox, endpoint }), config)
    }
    fn spawn_work<W: ReceiveWork>(
        work: Arc<W>,
        config: MailboxPollRuntimeConfig,
    ) -> Result<Self, MailboxPollRuntimeError> {
        let (commands, rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshots_tx, snapshots) = watch::channel(None);
        let handle = MailboxPollHandle(commands, snapshots);
        work.register(handle.clone())?;
        let (completions, _) = broadcast::channel(COMPLETION_CAPACITY);
        let (ready, startup) = oneshot::channel();
        let join = tokio::spawn(run::run(
            work,
            config,
            rx,
            snapshots_tx,
            completions.clone(),
            ready,
        ));
        Ok(Self {
            handle,
            startup: Some(startup),
            join: Some(join),
            completions,
        })
    }
    /// Captures the same account wake owner used by foreground/manual events.
    pub(crate) fn push_handle(&self) -> MailboxPollHandle {
        self.handle.clone()
    }
    /// Settings/lifecycle observer; no caller can reset the active opportunity budget.
    pub fn subscribe(&self) -> watch::Receiver<Option<MailboxPollRuntimeSnapshot>> {
        self.handle.1.clone()
    }

    /// The latest opportunity, without waiting for a change.
    #[must_use]
    pub fn snapshot(&self) -> Option<MailboxPollRuntimeSnapshot> {
        *self.handle.1.borrow()
    }
    /// Existing runtime completion edge, without replaying transport authority.
    pub fn subscribe_completions(&self) -> broadcast::Receiver<MailboxPollRuntimeSnapshot> {
        self.completions.subscribe()
    }
    /// Waits for one finite account opportunity begun after this wake.
    pub async fn poll_now(&self) -> Result<MailboxPollReport, MailboxPollRuntimeError> {
        self.handle.poll_now().await
    }
    /// Coalesces explicit source/control changes; the next turn reads the new catalog.
    pub fn configuration_changed(&self) -> Result<bool, MailboxPollRuntimeError> {
        self.handle
            .trigger(MailboxPollTrigger::ConfigurationChanged)
    }
    /// Acknowledges actor startup/queue ownership; it makes no remote-readiness claim.
    pub async fn wait_startup(&mut self) -> Result<(), MailboxPollRuntimeError> {
        self.startup
            .take()
            .ok_or(MailboxPollRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)
    }
    /// Cancels active network work and joins within the normal three-second bound.
    pub async fn shutdown(mut self) -> Result<(), MailboxPollRuntimeError> {
        let (reply, response) = oneshot::channel();
        tokio::time::timeout(MAILBOX_FETCH_SHUTDOWN, async {
            self.handle
                .0
                .send(Command::Stop(reply))
                .await
                .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
            let settled = response
                .await
                .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
            if let Some(join) = self.join.take() {
                join.await
                    .map_err(|_| MailboxPollRuntimeError::RuntimeJoin)?;
            }
            settled.map_err(|error| MailboxPollRuntimeError::Inbox(Arc::new(error)))
        })
        .await
        .map_err(|_| MailboxPollRuntimeError::ShutdownTimeout)?
    }
}
impl Drop for MailboxPollRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}
type Reply = oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>;
enum Command {
    Fetch {
        trigger: MailboxPollTrigger,
        reply: Option<Reply>,
    },
    Stop(oneshot::Sender<Result<(), MailboxInboxError>>),
}
/// Current owner/control failures remain typed; none implies storage or delivery.
#[derive(Clone, Debug, thiserror::Error)]
pub enum MailboxPollRuntimeError {
    /// Actor command/reply ownership ended.
    #[error("mailbox receive runtime is closed")]
    RuntimeClosed,
    /// Bounded manual-waiter capacity is full.
    #[error("mailbox receive runtime is busy")]
    RuntimeBusy,
    /// Startup acknowledgement was already consumed.
    #[error("mailbox receive startup was already observed")]
    StartupAlreadyObserved,
    /// The runtime task failed while joining.
    #[error("mailbox receive runtime task failed")]
    RuntimeJoin,
    /// Endpoint/task stop did not finish inside the shutdown bound.
    #[error("mailbox receive shutdown deadline elapsed")]
    ShutdownTimeout,
    /// The bounded current inbox operation failed and retained its evidence.
    #[error(transparent)]
    Inbox(#[from] Arc<MailboxInboxError>),
}

trait ReceiveWork: Send + Sync + 'static {
    fn register(&self, _handle: MailboxPollHandle) -> Result<(), MailboxPollRuntimeError> {
        Ok(())
    }
    fn foreground(&self) -> bool {
        true
    }
    fn settle_blocking(
        &self,
    ) -> impl std::future::Future<Output = Result<(), MailboxInboxError>> + Send {
        async { Ok(()) }
    }
    fn receive(
        &self,
        trigger: MailboxPollTrigger,
    ) -> impl std::future::Future<Output = Result<MailboxPollReport, MailboxInboxError>> + Send;
}
struct AccountWork {
    inbox: Arc<MailboxInbox>,
    endpoint: IrohEndpoint,
}
impl ReceiveWork for AccountWork {
    fn register(&self, handle: MailboxPollHandle) -> Result<(), MailboxPollRuntimeError> {
        self.inbox
            .register_poll_handle(handle)
            .map_err(|error| MailboxPollRuntimeError::Inbox(Arc::new(error)))
    }
    fn foreground(&self) -> bool {
        self.inbox.foreground()
    }
    async fn settle_blocking(&self) -> Result<(), MailboxInboxError> {
        self.inbox.settle_blocking().await
    }
    async fn receive(
        &self,
        trigger: MailboxPollTrigger,
    ) -> Result<MailboxPollReport, MailboxInboxError> {
        self.inbox
            .fetch_with(&self.endpoint, trigger.uses_network())
            .await
    }
}
