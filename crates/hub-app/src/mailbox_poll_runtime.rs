use std::{pin::Pin, sync::Arc, task::Poll, time::Duration};

use hub_core::time::unix_now_ms_saturating;
use hub_core::{ids::MailboxRequestId, mailbox::MAX_MAILBOX_FETCH_ITEMS};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, IrohEndpointId, wait_for_endpoint_addr_change};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    MailboxInbox, MailboxInboxError, MailboxPollReport, MailboxPollRequestIds,
    mailbox_inbox::MailboxPollAttempt,
};

const COMMAND_CAPACITY: usize = 32;
const COMPLETION_EVENT_CAPACITY: usize = 32;
const MAX_CONTINUATION_ROUNDS: u8 = 10;
const POLL_ROUND_TIMEOUT: Duration = Duration::from_secs(75);
/// The longest wait between polls while every mailbox fails.
const POLL_FAILURE_CAP: Duration = Duration::from_secs(5 * 60);
pub const MAX_MAILBOX_POLL_DESTINATIONS: usize = 2;
pub const MAX_MAILBOX_POLL_ITEMS_PER_ROUND: usize =
    MAX_MAILBOX_FETCH_ITEMS * MAX_MAILBOX_POLL_DESTINATIONS;
pub const MAX_MAILBOX_POLL_ITEMS_PER_TRIGGER: usize =
    MAX_MAILBOX_POLL_ITEMS_PER_ROUND * MAX_CONTINUATION_ROUNDS as usize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxPollDestinations(Vec<IrohEndpointAddr>);

impl MailboxPollDestinations {
    pub fn new(destinations: Vec<IrohEndpointAddr>) -> Result<Self, MailboxPollRuntimeError> {
        if destinations.is_empty() || destinations.len() > MAX_MAILBOX_POLL_DESTINATIONS {
            return Err(MailboxPollRuntimeError::InvalidDestinations);
        }
        if destinations.iter().enumerate().any(|(index, destination)| {
            destinations[..index]
                .iter()
                .any(|existing| existing.id == destination.id)
        }) {
            return Err(MailboxPollRuntimeError::InvalidDestinations);
        }
        Ok(Self(destinations))
    }

    #[must_use]
    pub fn single(destination: IrohEndpointAddr) -> Self {
        Self(vec![destination])
    }

    #[must_use]
    pub fn as_slice(&self) -> &[IrohEndpointAddr] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRuntimeConfig {
    pub interval: Duration,
    /// Maximum fetched items per destination; one round is capped at 32 and
    /// one ten-round trigger quantum at 320 total.
    pub max_items: u16,
    /// The mailbox this process serves itself (the desktop's embedded one).
    /// A grace route that names it is never polled: the account endpoint
    /// would dial its own process through the network, and a hung handshake
    /// there cost a poll every interval. What friends still submit there
    /// during the grace waits in that store until it expires; their direct
    /// delivery and the account's sibling history sync cover it. The current
    /// route is always polled, since an account whose card names the
    /// embedded mailbox has no other.
    pub local_mailbox: Option<IrohEndpointId>,
}

impl MailboxPollRuntimeConfig {
    pub fn new(interval: Duration, max_items: u16) -> Result<Self, MailboxPollRuntimeError> {
        if interval.is_zero() || max_items == 0 || usize::from(max_items) > MAX_MAILBOX_FETCH_ITEMS
        {
            return Err(MailboxPollRuntimeError::InvalidConfig);
        }
        Ok(Self {
            interval,
            max_items,
            local_mailbox: None,
        })
    }

    #[must_use]
    pub const fn with_local_mailbox(mut self, local_mailbox: IrohEndpointId) -> Self {
        self.local_mailbox = Some(local_mailbox);
        self
    }
}

impl Default for MailboxPollRuntimeConfig {
    /// Polls every 10 seconds (owner, 2026-09-28): the backstop for whatever
    /// waited in a mailbox while this device was unreachable, which 30
    /// seconds made feel stuck.
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(10),
            max_items: MAX_MAILBOX_FETCH_ITEMS as u16,
            local_mailbox: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPollTrigger {
    Startup,
    Interval,
    EndpointAddressChanged,
    DestinationsChanged,
    Manual,
    Continuation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPollRuntimeOutcome {
    Running,
    Completed(MailboxPollReport),
    Failed(MailboxPollReport),
}

/// One poll's outcome. A startup or manual poll reports every destination it
/// polled together; any other poll reports its one destination, with the
/// `destinations_*` counts summarizing each polled destination's latest
/// attempt, so one unreachable destination never reads as all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRuntimeSnapshot {
    pub trigger: MailboxPollTrigger,
    pub outcome: MailboxPollRuntimeOutcome,
}

pub struct MailboxPollRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    snapshots: watch::Receiver<Option<MailboxPollRuntimeSnapshot>>,
    completions: broadcast::Sender<MailboxPollRuntimeSnapshot>,
    startup: Option<oneshot::Receiver<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    join: Option<JoinHandle<()>>,
}

impl MailboxPollRuntime {
    pub fn spawn(
        inbox: Arc<MailboxInbox>,
        endpoint: IrohEndpoint,
        destination: IrohEndpointAddr,
        config: MailboxPollRuntimeConfig,
    ) -> Result<Self, MailboxPollRuntimeError> {
        Self::spawn_many(
            inbox,
            endpoint,
            MailboxPollDestinations::single(destination),
            config,
        )
    }

    pub fn spawn_many(
        inbox: Arc<MailboxInbox>,
        endpoint: IrohEndpoint,
        destinations: MailboxPollDestinations,
        config: MailboxPollRuntimeConfig,
    ) -> Result<Self, MailboxPollRuntimeError> {
        let poller = Arc::new(InboxPoller {
            inbox,
            endpoint: endpoint.clone(),
        });
        Self::spawn_with(poller, endpoint, destinations, config)
    }

    fn spawn_with<P: MailboxPoller>(
        poller: Arc<P>,
        endpoint: IrohEndpoint,
        destinations: MailboxPollDestinations,
        config: MailboxPollRuntimeConfig,
    ) -> Result<Self, MailboxPollRuntimeError> {
        MailboxPollRuntimeConfig::new(config.interval, config.max_items)?;
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (completions, _) = broadcast::channel(COMPLETION_EVENT_CAPACITY);
        let (startup_reply, startup) = oneshot::channel();
        let scheduler = PollScheduler {
            poller,
            config,
            destinations: Vec::new(),
            waiters: Vec::new(),
            next_waiter: 0,
            summary_snapshots: snapshot_tx,
            completions: completions.clone(),
        };
        let join = tokio::spawn(run_runtime(
            scheduler,
            endpoint,
            destinations,
            startup_reply,
            command_rx,
        ));
        Ok(Self {
            commands,
            snapshots,
            completions,
            startup: Some(startup),
            join: Some(join),
        })
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<MailboxPollRuntimeSnapshot>> {
        self.snapshots.clone()
    }

    #[must_use]
    pub fn subscribe_completions(&self) -> broadcast::Receiver<MailboxPollRuntimeSnapshot> {
        self.completions.subscribe()
    }

    pub async fn poll_now(&self) -> Result<MailboxPollReport, MailboxPollRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::PollNow { reply })
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?
    }

    pub async fn replace_destinations(
        &self,
        destinations: MailboxPollDestinations,
    ) -> Result<bool, MailboxPollRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::ReplaceDestinations {
                destinations,
                reply,
            })
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)
    }

    pub async fn wait_startup(&mut self) -> Result<MailboxPollReport, MailboxPollRuntimeError> {
        self.startup
            .take()
            .ok_or(MailboxPollRuntimeError::StartupAlreadyObserved)?
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?
    }

    pub async fn shutdown(mut self) -> Result<(), MailboxPollRuntimeError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Shutdown { reply })
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
        response
            .await
            .map_err(|_| MailboxPollRuntimeError::RuntimeClosed)?;
        if let Some(join) = self.join.take() {
            join.await
                .map_err(|_| MailboxPollRuntimeError::RuntimeJoin)?;
        }
        Ok(())
    }
}

impl Drop for MailboxPollRuntime {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            join.abort();
        }
    }
}

/// Polls one destination and retries receipt returns; the production poller
/// is the account's mailbox inbox on its endpoint.
trait MailboxPoller: Send + Sync + 'static {
    fn poll(
        &self,
        destination: IrohEndpointAddr,
        request_ids: MailboxPollRequestIds,
        now_ms: u64,
        max_items: u16,
    ) -> impl Future<Output = MailboxPollAttempt> + Send;

    fn retry_receipts(&self) -> impl Future<Output = ()> + Send;
}

struct InboxPoller {
    inbox: Arc<MailboxInbox>,
    endpoint: IrohEndpoint,
}

impl MailboxPoller for InboxPoller {
    fn poll(
        &self,
        destination: IrohEndpointAddr,
        request_ids: MailboxPollRequestIds,
        now_ms: u64,
        max_items: u16,
    ) -> impl Future<Output = MailboxPollAttempt> + Send {
        self.inbox
            .poll_attempt(&self.endpoint, destination, request_ids, now_ms, max_items)
    }

    fn retry_receipts(&self) -> impl Future<Output = ()> + Send {
        let inbox = Arc::clone(&self.inbox);
        let endpoint = self.endpoint.clone();
        async move {
            inbox
                .retry_receipt_obligations(&endpoint, unix_now_ms_saturating())
                .await;
        }
    }
}

enum RuntimeCommand {
    PollNow {
        reply: oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>,
    },
    ReplaceDestinations {
        destinations: MailboxPollDestinations,
        reply: oneshot::Sender<bool>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

type PollReply = oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>;

/// One polled destination. Each runs its own attempts, so a hung destination
/// never holds another's rounds.
struct DestinationState {
    addr: IrohEndpointAddr,
    /// Dropped from the destination set while an attempt still ran; removed
    /// once that attempt ends.
    retired: bool,
    active: Option<ActiveAttempt>,
    pending: Option<PendingAttempt>,
    /// Whether the latest attempt succeeded; `None` before the first.
    last_succeeded: Option<bool>,
}

struct ActiveAttempt {
    trigger: MailboxPollTrigger,
    round: u8,
    waiter: Option<u64>,
    join: JoinHandle<DestinationOutcome>,
}

struct PendingAttempt {
    trigger: MailboxPollTrigger,
    waiter: Option<u64>,
}

/// A startup or manual poll waiting on one attempt at each destination.
struct PollWaiter {
    id: u64,
    trigger: MailboxPollTrigger,
    remaining: usize,
    report: MailboxPollReport,
    failure: Option<AttemptFailure>,
    reply: PollReply,
}

struct DestinationOutcome {
    report: MailboxPollReport,
    failure: Option<AttemptFailure>,
}

enum AttemptFailure {
    Inbox(MailboxInboxError),
    RequestIds(MailboxPollRuntimeError),
    Task,
}

struct PollScheduler<P> {
    poller: Arc<P>,
    config: MailboxPollRuntimeConfig,
    destinations: Vec<DestinationState>,
    waiters: Vec<PollWaiter>,
    next_waiter: u64,
    summary_snapshots: watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
    completions: broadcast::Sender<MailboxPollRuntimeSnapshot>,
}

impl<P: MailboxPoller> PollScheduler<P> {
    fn live(&self) -> Vec<usize> {
        self.destinations
            .iter()
            .enumerate()
            .filter(|(_, destination)| !destination.retired)
            .map(|(index, _)| index)
            .collect()
    }

    /// After a round: whether every destination polled failed (`None` while none was).
    fn all_failed(&self) -> Option<bool> {
        let mut latest = self
            .destinations
            .iter()
            .filter(|destination| !destination.retired)
            .filter_map(|destination| destination.last_succeeded)
            .peekable();
        latest.peek()?;
        Some(latest.all(|succeeded| !succeeded))
    }

    fn has_active(&self) -> bool {
        self.destinations
            .iter()
            .any(|destination| destination.active.is_some())
    }

    /// Adopts `targets`: a destination left out retires (its running attempt
    /// still ends normally) and a new one starts idle.
    fn set_destinations(&mut self, targets: Vec<IrohEndpointAddr>) {
        let mut abandoned = Vec::new();
        for destination in &mut self.destinations {
            if destination.retired
                || targets
                    .iter()
                    .any(|target| target.id == destination.addr.id)
            {
                continue;
            }
            destination.retired = true;
            destination.last_succeeded = None;
            if let Some(waiter) = destination
                .pending
                .take()
                .and_then(|pending| pending.waiter)
            {
                abandoned.push(waiter);
            }
        }
        self.destinations
            .retain(|destination| !destination.retired || destination.active.is_some());
        for target in targets {
            match self
                .destinations
                .iter_mut()
                .find(|destination| destination.addr.id == target.id)
            {
                Some(destination) => {
                    destination.addr = target;
                    destination.retired = false;
                }
                None => self.destinations.push(DestinationState {
                    addr: target,
                    retired: false,
                    active: None,
                    pending: None,
                    last_succeeded: None,
                }),
            }
        }
        for waiter in abandoned {
            self.settle_waiter(waiter, None);
        }
    }

    /// Starts a startup or manual poll of every destination, answered once
    /// each has finished it; `Err` when one is already queued.
    fn request_poll(
        &mut self,
        trigger: MailboxPollTrigger,
        reply: PollReply,
    ) -> Result<(), PollReply> {
        let live = self.live();
        if live.iter().any(|index| {
            self.destinations[*index]
                .pending
                .as_ref()
                .is_some_and(|pending| pending.waiter.is_some())
        }) {
            return Err(reply);
        }
        let id = self.next_waiter;
        self.next_waiter = self.next_waiter.wrapping_add(1);
        self.waiters.push(PollWaiter {
            id,
            trigger,
            remaining: live.len(),
            report: MailboxPollReport::default(),
            failure: None,
            reply,
        });
        for index in live {
            if self.destinations[index].active.is_none() {
                self.start_attempt(index, trigger, 1, Some(id));
            } else {
                self.destinations[index].pending = Some(PendingAttempt {
                    trigger,
                    waiter: Some(id),
                });
            }
        }
        Ok(())
    }

    fn trigger_automatic(&mut self, trigger: MailboxPollTrigger) {
        for index in self.live() {
            let destination = &mut self.destinations[index];
            if destination.active.is_none() {
                self.start_attempt(index, trigger, 1, None);
                continue;
            }
            if destination.pending.is_none() {
                destination.pending = Some(PendingAttempt {
                    trigger,
                    waiter: None,
                });
            } else if let Some(queued) = destination.pending.as_mut()
                && queued.waiter.is_none()
                && automatic_trigger_priority(trigger) > automatic_trigger_priority(queued.trigger)
            {
                queued.trigger = trigger;
            }
        }
    }

    fn start_attempt(
        &mut self,
        index: usize,
        trigger: MailboxPollTrigger,
        round: u8,
        waiter: Option<u64>,
    ) {
        let destination = &mut self.destinations[index];
        let join = tokio::spawn(poll_destination(
            Arc::clone(&self.poller),
            destination.addr.clone(),
            self.config.max_items,
        ));
        destination.active = Some(ActiveAttempt {
            trigger,
            round,
            waiter,
            join,
        });
        self.summary_snapshots
            .send_replace(Some(MailboxPollRuntimeSnapshot {
                trigger,
                outcome: MailboxPollRuntimeOutcome::Running,
            }));
    }

    /// Resolves to the first destination whose running attempt ended.
    fn next_completion(
        &mut self,
    ) -> impl Future<Output = (usize, Result<DestinationOutcome, tokio::task::JoinError>)> + '_
    {
        std::future::poll_fn(move |context| {
            for (index, destination) in self.destinations.iter_mut().enumerate() {
                if let Some(active) = destination.active.as_mut()
                    && let Poll::Ready(result) = Pin::new(&mut active.join).poll(context)
                {
                    return Poll::Ready((index, result));
                }
            }
            Poll::Pending
        })
    }

    fn complete(
        &mut self,
        index: usize,
        result: Result<DestinationOutcome, tokio::task::JoinError>,
    ) {
        let destination = &mut self.destinations[index];
        let active = destination
            .active
            .take()
            .expect("a completed attempt was running");
        let outcome = result.unwrap_or(DestinationOutcome {
            report: MailboxPollReport::default(),
            failure: Some(AttemptFailure::Task),
        });
        if destination.retired {
            self.destinations.remove(index);
            if let Some(waiter) = active.waiter {
                self.settle_waiter(waiter, Some(outcome));
            }
            return;
        }
        destination.last_succeeded = Some(outcome.failure.is_none());
        let continues = should_continue_quantum(&outcome, self.config.max_items, active.round);
        match active.waiter {
            Some(waiter) => self.settle_waiter(waiter, Some(outcome)),
            None => self.publish_destination(active.trigger, &outcome),
        }
        if let Some(pending) = self.destinations[index].pending.take() {
            self.start_attempt(index, pending.trigger, 1, pending.waiter);
        } else if continues {
            self.start_attempt(
                index,
                MailboxPollTrigger::Continuation,
                active.round + 1,
                None,
            );
        }
    }

    /// Counts one destination's attempt toward `waiter`, or `None` for a
    /// destination that retired before it ran, and answers it after the last.
    fn settle_waiter(&mut self, waiter: u64, outcome: Option<DestinationOutcome>) {
        let Some(position) = self.waiters.iter().position(|entry| entry.id == waiter) else {
            return;
        };
        let entry = &mut self.waiters[position];
        if let Some(outcome) = outcome {
            merge_report(&mut entry.report, outcome.report);
            entry.report.destinations_attempted =
                entry.report.destinations_attempted.saturating_add(1);
            match outcome.failure {
                None => {
                    entry.report.destinations_succeeded =
                        entry.report.destinations_succeeded.saturating_add(1);
                }
                Some(failure) => {
                    entry.report.destinations_failed =
                        entry.report.destinations_failed.saturating_add(1);
                    entry.failure.get_or_insert(failure);
                }
            }
        }
        entry.remaining = entry.remaining.saturating_sub(1);
        if entry.remaining > 0 {
            return;
        }
        let entry = self.waiters.remove(position);
        let report = entry.report;
        let (outcome, result) = if report.destinations_succeeded > 0 {
            (MailboxPollRuntimeOutcome::Completed(report), Ok(report))
        } else {
            let error = match entry.failure {
                Some(AttemptFailure::Inbox(source)) => {
                    MailboxPollRuntimeError::Poll(Box::new(MailboxPollBatchError {
                        report,
                        source: Box::new(source),
                    }))
                }
                Some(AttemptFailure::RequestIds(error)) => error,
                Some(AttemptFailure::Task) => MailboxPollRuntimeError::PollTask,
                None => MailboxPollRuntimeError::DestinationsReplaced,
            };
            (MailboxPollRuntimeOutcome::Failed(report), Err(error))
        };
        self.publish(MailboxPollRuntimeSnapshot {
            trigger: entry.trigger,
            outcome,
        });
        let _ = entry.reply.send(result);
    }

    fn publish_destination(&self, trigger: MailboxPollTrigger, outcome: &DestinationOutcome) {
        let mut report = outcome.report;
        let latest = self
            .destinations
            .iter()
            .filter(|destination| !destination.retired)
            .filter_map(|destination| destination.last_succeeded);
        let (attempted, succeeded) = latest.fold((0_u8, 0_u8), |(attempted, succeeded), ok| {
            (
                attempted.saturating_add(1),
                succeeded.saturating_add(u8::from(ok)),
            )
        });
        report.destinations_attempted = attempted;
        report.destinations_succeeded = succeeded;
        report.destinations_failed = attempted - succeeded;
        let outcome = if succeeded > 0 {
            MailboxPollRuntimeOutcome::Completed(report)
        } else {
            MailboxPollRuntimeOutcome::Failed(report)
        };
        self.publish(MailboxPollRuntimeSnapshot { trigger, outcome });
    }

    fn publish(&self, snapshot: MailboxPollRuntimeSnapshot) {
        self.summary_snapshots.send_replace(Some(snapshot));
        let _ = self.completions.send(snapshot);
    }

    fn abort_all(&mut self) {
        for destination in &mut self.destinations {
            if let Some(active) = destination.active.take() {
                active.join.abort();
            }
        }
    }
}

/// The destinations actually polled: every one but a grace route naming the
/// process's own mailbox (see [`MailboxPollRuntimeConfig::local_mailbox`]).
fn poll_targets(
    destinations: &MailboxPollDestinations,
    local_mailbox: Option<IrohEndpointId>,
) -> Vec<IrohEndpointAddr> {
    destinations
        .as_slice()
        .iter()
        .enumerate()
        .filter(|(index, destination)| *index == 0 || Some(destination.id) != local_mailbox)
        .map(|(_, destination)| destination.clone())
        .collect()
}

async fn poll_destination<P: MailboxPoller>(
    poller: Arc<P>,
    destination: IrohEndpointAddr,
    max_items: u16,
) -> DestinationOutcome {
    let request_ids = match next_request_ids(&mut OsEntropy) {
        Ok(request_ids) => request_ids,
        Err(error) => {
            return DestinationOutcome {
                report: MailboxPollReport::default(),
                failure: Some(AttemptFailure::RequestIds(error)),
            };
        }
    };
    match tokio::time::timeout(
        POLL_ROUND_TIMEOUT,
        poller.poll(
            destination,
            request_ids,
            unix_now_ms_saturating(),
            max_items,
        ),
    )
    .await
    {
        Ok(attempt) => DestinationOutcome {
            report: attempt.report,
            failure: attempt.error.map(AttemptFailure::Inbox),
        },
        Err(_) => DestinationOutcome {
            report: MailboxPollReport::default(),
            failure: Some(AttemptFailure::Inbox(MailboxInboxError::PollRoundTimeout)),
        },
    }
}

async fn run_runtime<P: MailboxPoller>(
    mut scheduler: PollScheduler<P>,
    endpoint: IrohEndpoint,
    mut destinations: MailboxPollDestinations,
    startup_reply: PollReply,
    mut command_rx: mpsc::Receiver<RuntimeCommand>,
) {
    let local_mailbox = scheduler.config.local_mailbox;
    let mut observed_addr = endpoint.addr();
    // Code review P1 #10: polls follow a deadline, not a ticker, so a missed one after sleep
    // fires once; rounds where every mailbox failed back off (jittered) up to
    // `POLL_FAILURE_CAP`, and the mailbox stays the backstop at that pace.
    let interval = scheduler.config.interval;
    let mut next_poll = tokio::time::Instant::now() + interval;
    let mut poll_failures = 0_u32;
    scheduler.set_destinations(poll_targets(&destinations, local_mailbox));
    let _ = scheduler.request_poll(MailboxPollTrigger::Startup, startup_reply);
    let mut receipt_retry = Some(spawn_receipt_retry(&scheduler.poller));
    loop {
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::PollNow { reply }) => {
                    if let Err(reply) = scheduler.request_poll(MailboxPollTrigger::Manual, reply) {
                        let _ = reply.send(Err(MailboxPollRuntimeError::RuntimeBusy));
                    }
                }
                Some(RuntimeCommand::ReplaceDestinations { destinations: next, reply }) => {
                    let changed = destinations != next;
                    if changed {
                        destinations = next;
                        scheduler.set_destinations(poll_targets(&destinations, local_mailbox));
                        poll_failures = 0;
                        scheduler.trigger_automatic(MailboxPollTrigger::DestinationsChanged);
                    }
                    let _ = reply.send(changed);
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    stop(&mut scheduler, &mut receipt_retry).await;
                    let _ = reply.send(());
                    return;
                }
                None => {
                    stop(&mut scheduler, &mut receipt_retry).await;
                    return;
                },
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else {
                    stop(&mut scheduler, &mut receipt_retry).await;
                    return;
                };
                observed_addr = changed;
                poll_failures = 0;
                scheduler.trigger_automatic(MailboxPollTrigger::EndpointAddressChanged);
            },
            () = tokio::time::sleep_until(next_poll) => {
                next_poll = tokio::time::Instant::now() + interval;
                if receipt_retry.is_none() {
                    receipt_retry = Some(spawn_receipt_retry(&scheduler.poller));
                }
                scheduler.trigger_automatic(MailboxPollTrigger::Interval);
            },
            (index, result) = scheduler.next_completion(), if scheduler.has_active() => {
                scheduler.complete(index, result);
                if !scheduler.has_active() {
                    match scheduler.all_failed() {
                        Some(true) => {
                            poll_failures = poll_failures.saturating_add(1);
                            next_poll = tokio::time::Instant::now()
                                + crate::account_network_runtime::jittered_retry_delay(
                                    poll_failures,
                                    interval,
                                    POLL_FAILURE_CAP.max(interval),
                                );
                        }
                        Some(false) if poll_failures > 0 => {
                            poll_failures = 0;
                            next_poll = tokio::time::Instant::now() + interval;
                        }
                        _ => {}
                    }
                }
                if receipt_retry.is_none() {
                    receipt_retry = Some(spawn_receipt_retry(&scheduler.poller));
                }
            },
            _ = async {
                receipt_retry
                    .as_mut()
                    .expect("receipt retry task is guarded")
                    .await
            }, if receipt_retry.is_some() => {
                receipt_retry = None;
            },
        }
    }
}

async fn stop<P: MailboxPoller>(
    scheduler: &mut PollScheduler<P>,
    receipt_retry: &mut Option<JoinHandle<()>>,
) {
    scheduler.abort_all();
    if let Some(retry) = receipt_retry.take() {
        retry.abort();
        let _ = retry.await;
    }
}

fn spawn_receipt_retry<P: MailboxPoller>(poller: &Arc<P>) -> JoinHandle<()> {
    let poller = Arc::clone(poller);
    tokio::spawn(async move { poller.retry_receipts().await })
}

const fn automatic_trigger_priority(trigger: MailboxPollTrigger) -> u8 {
    match trigger {
        MailboxPollTrigger::DestinationsChanged => 3,
        MailboxPollTrigger::EndpointAddressChanged => 2,
        MailboxPollTrigger::Interval => 1,
        MailboxPollTrigger::Startup
        | MailboxPollTrigger::Manual
        | MailboxPollTrigger::Continuation => 0,
    }
}

fn should_continue_quantum(
    outcome: &DestinationOutcome,
    max_items: u16,
    completed_round: u8,
) -> bool {
    completed_round < MAX_CONTINUATION_ROUNDS
        && outcome.failure.is_none()
        && outcome.report.fetched >= max_items
        && outcome.report.lease_items_acknowledged > 0
}

fn merge_report(combined: &mut MailboxPollReport, report: MailboxPollReport) {
    combined.fetched = combined.fetched.saturating_add(report.fetched);
    combined.packets_admitted = combined
        .packets_admitted
        .saturating_add(report.packets_admitted);
    combined.receipts_applied = combined
        .receipts_applied
        .saturating_add(report.receipts_applied);
    combined.receipt_returns_acknowledged = combined
        .receipt_returns_acknowledged
        .saturating_add(report.receipt_returns_acknowledged);
    combined.receipt_returns_failed = combined
        .receipt_returns_failed
        .saturating_add(report.receipt_returns_failed);
    combined.rejected = combined.rejected.saturating_add(report.rejected);
    combined.lease_items_acknowledged = combined
        .lease_items_acknowledged
        .saturating_add(report.lease_items_acknowledged);
    combined.sibling_copies_admitted = combined
        .sibling_copies_admitted
        .saturating_add(report.sibling_copies_admitted);
}

#[derive(Debug, thiserror::Error)]
#[error("all mailbox poll destinations failed: {source}")]
pub struct MailboxPollBatchError {
    pub report: MailboxPollReport,
    #[source]
    pub source: Box<MailboxInboxError>,
}

fn next_request_ids(
    entropy: &mut impl EntropySource,
) -> Result<MailboxPollRequestIds, MailboxPollRuntimeError> {
    let mut bytes = [0_u8; 32];
    entropy.fill(&mut bytes)?;
    let mut fetch = [0_u8; 16];
    let mut lease_ack = [0_u8; 16];
    fetch.copy_from_slice(&bytes[..16]);
    lease_ack.copy_from_slice(&bytes[16..]);
    if fetch == lease_ack {
        return Err(MailboxPollRuntimeError::EntropyCollision);
    }
    Ok(MailboxPollRequestIds {
        fetch: MailboxRequestId::from_bytes(fetch),
        lease_ack: MailboxRequestId::from_bytes(lease_ack),
    })
}

#[derive(Debug, thiserror::Error)]
pub enum MailboxPollRuntimeError {
    #[error("mailbox poll runtime configuration is invalid")]
    InvalidConfig,
    #[error("mailbox poll destinations must contain one or two distinct EndpointIds")]
    InvalidDestinations,
    #[error("mailbox poll runtime request ids collided")]
    EntropyCollision,
    #[error("mailbox poll runtime is closed")]
    RuntimeClosed,
    #[error("mailbox poll runtime is already polling")]
    RuntimeBusy,
    #[error("mailbox startup poll result was already observed")]
    StartupAlreadyObserved,
    #[error("mailbox poll runtime task failed")]
    RuntimeJoin,
    #[error("mailbox poll task failed")]
    PollTask,
    #[error("mailbox poll failed: {0}")]
    Poll(Box<MailboxPollBatchError>),
    #[error("mailbox poll destinations were replaced before the poll reached them")]
    DestinationsReplaced,
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use super::{
        AttemptFailure, DestinationOutcome, MAX_CONTINUATION_ROUNDS, MailboxPollDestinations,
        MailboxPollRuntime, MailboxPollRuntimeConfig, MailboxPollRuntimeError,
        MailboxPollRuntimeOutcome, MailboxPollTrigger, MailboxPoller, PollScheduler, PollWaiter,
        automatic_trigger_priority, next_request_ids, poll_targets, should_continue_quantum,
    };
    use crate::{
        MailboxInboxError, MailboxPollReport, MailboxPollRequestIds,
        mailbox_inbox::MailboxPollAttempt,
    };
    use hub_crypto::{EntropyError, EntropySource};
    use hub_net::{EndpointConfig, EndpointMode, IrohEndpointAddr, IrohEndpointId};
    use iroh::{EndpointAddr, SecretKey};
    use tokio::sync::{broadcast, mpsc, oneshot, watch};

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            Ok(())
        }
    }

    struct SequenceEntropy(u8);

    impl EntropySource for SequenceEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            let midpoint = destination.len() / 2;
            destination[..midpoint].fill(self.0);
            destination[midpoint..].fill(self.0.wrapping_add(1));
            self.0 = self.0.wrapping_add(2);
            Ok(())
        }
    }

    /// Records every destination it polls; the `stuck` one never answers.
    struct FakePoller {
        calls: mpsc::UnboundedSender<IrohEndpointId>,
        stuck: Option<IrohEndpointId>,
        failing: bool,
    }

    impl MailboxPoller for FakePoller {
        fn poll(
            &self,
            destination: IrohEndpointAddr,
            _request_ids: MailboxPollRequestIds,
            _now_ms: u64,
            _max_items: u16,
        ) -> impl Future<Output = MailboxPollAttempt> + Send {
            let _ = self.calls.send(destination.id);
            let stuck = self.stuck == Some(destination.id);
            let failing = self.failing;
            async move {
                if stuck {
                    std::future::pending::<()>().await;
                }
                MailboxPollAttempt {
                    report: MailboxPollReport::default(),
                    error: failing.then_some(MailboxInboxError::PollRoundTimeout),
                }
            }
        }

        fn retry_receipts(&self) -> impl Future<Output = ()> + Send {
            async {}
        }
    }

    fn addr(marker: u8) -> EndpointAddr {
        EndpointAddr::new(SecretKey::from_bytes(&[marker; 32]).public())
    }

    fn spawn_fake(
        stuck: Option<IrohEndpointId>,
        endpoint: hub_net::IrohEndpoint,
        destinations: Vec<EndpointAddr>,
        config: MailboxPollRuntimeConfig,
    ) -> (MailboxPollRuntime, mpsc::UnboundedReceiver<IrohEndpointId>) {
        let (calls, received) = mpsc::unbounded_channel();
        let runtime = MailboxPollRuntime::spawn_with(
            Arc::new(FakePoller {
                calls,
                stuck,
                failing: false,
            }),
            endpoint,
            MailboxPollDestinations::new(destinations).unwrap(),
            config,
        )
        .unwrap();
        (runtime, received)
    }

    async fn local_endpoint(marker: u8) -> hub_net::IrohEndpoint {
        EndpointConfig::new(
            SecretKey::from_bytes(&[marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap()
    }

    fn drain(received: &mut mpsc::UnboundedReceiver<IrohEndpointId>) -> Vec<IrohEndpointId> {
        let mut calls = Vec::new();
        while let Ok(call) = received.try_recv() {
            calls.push(call);
        }
        calls
    }

    #[test]
    fn config_and_request_ids_are_bounded() {
        assert!(MailboxPollRuntimeConfig::new(Duration::ZERO, 1).is_err());
        assert!(MailboxPollRuntimeConfig::new(Duration::from_secs(1), 0).is_err());
        assert!(matches!(
            next_request_ids(&mut FixedEntropy(7)),
            Err(MailboxPollRuntimeError::EntropyCollision)
        ));
    }

    #[test]
    fn destination_set_requires_one_or_two_distinct_endpoint_ids() {
        let first = addr(1);
        let second = addr(2);
        let third = addr(3);
        assert!(MailboxPollDestinations::new(Vec::new()).is_err());
        assert!(MailboxPollDestinations::new(vec![first.clone(), first.clone()]).is_err());
        assert!(MailboxPollDestinations::new(vec![first, second]).is_ok());
        assert!(MailboxPollDestinations::new(vec![addr(1), addr(2), third]).is_err());
    }

    #[test]
    fn poll_targets_drop_only_a_grace_route_to_the_local_mailbox() {
        let current = addr(1);
        let local = addr(2);
        let grace = MailboxPollDestinations::new(vec![current.clone(), local.clone()]).unwrap();
        assert_eq!(poll_targets(&grace, Some(local.id)), vec![current.clone()]);
        assert_eq!(poll_targets(&grace, None).len(), 2);
        // An account whose card names the embedded mailbox has no other route.
        let embedded = MailboxPollDestinations::new(vec![local.clone(), current.clone()]).unwrap();
        assert_eq!(
            poll_targets(&embedded, Some(local.id)),
            vec![local, current]
        );
    }

    #[test]
    fn request_ids_and_partial_attempt_reports_remain_distinct() {
        let mut entropy = SequenceEntropy(10);
        let first_ids = next_request_ids(&mut entropy).unwrap();
        let second_ids = next_request_ids(&mut entropy).unwrap();
        assert_ne!(first_ids.fetch, second_ids.fetch);
        assert_ne!(first_ids.lease_ack, second_ids.lease_ack);

        let (calls, _received) = mpsc::unbounded_channel();
        let (summary_snapshots, _) = watch::channel(None);
        let (completions, _) = broadcast::channel(4);
        let mut scheduler = PollScheduler {
            poller: Arc::new(FakePoller {
                calls,
                stuck: None,
                failing: false,
            }),
            config: MailboxPollRuntimeConfig::default(),
            destinations: Vec::new(),
            waiters: Vec::new(),
            next_waiter: 0,
            summary_snapshots,
            completions,
        };
        let (reply, mut response) = oneshot::channel();
        scheduler.waiters.push(PollWaiter {
            id: 7,
            trigger: MailboxPollTrigger::Manual,
            remaining: 2,
            report: MailboxPollReport::default(),
            failure: None,
            reply,
        });
        scheduler.settle_waiter(
            7,
            Some(DestinationOutcome {
                report: MailboxPollReport {
                    fetched: 2,
                    packets_admitted: 1,
                    ..MailboxPollReport::default()
                },
                failure: Some(AttemptFailure::Inbox(MailboxInboxError::InvalidFetchResult)),
            }),
        );
        assert!(response.try_recv().is_err());
        scheduler.settle_waiter(
            7,
            Some(DestinationOutcome {
                report: MailboxPollReport {
                    fetched: 1,
                    receipts_applied: 1,
                    ..MailboxPollReport::default()
                },
                failure: None,
            }),
        );
        let combined = response.try_recv().unwrap().unwrap();
        assert_eq!(combined.destinations_attempted, 2);
        assert_eq!(combined.destinations_succeeded, 1);
        assert_eq!(combined.destinations_failed, 1);
        assert_eq!(combined.fetched, 3);
        assert_eq!(combined.packets_admitted, 1);
        assert_eq!(combined.receipts_applied, 1);

        let (reply, mut response) = oneshot::channel();
        scheduler.waiters.push(PollWaiter {
            id: 8,
            trigger: MailboxPollTrigger::Manual,
            remaining: 1,
            report: MailboxPollReport::default(),
            failure: None,
            reply,
        });
        scheduler.settle_waiter(
            8,
            Some(DestinationOutcome {
                report: MailboxPollReport {
                    fetched: 1,
                    rejected: 1,
                    ..MailboxPollReport::default()
                },
                failure: Some(AttemptFailure::Inbox(MailboxInboxError::InvalidFetchResult)),
            }),
        );
        let Err(MailboxPollRuntimeError::Poll(failed)) = response.try_recv().unwrap() else {
            panic!("an all-failed poll answers its batch error");
        };
        assert_eq!(failed.report.destinations_attempted, 1);
        assert_eq!(failed.report.destinations_failed, 1);
        assert_eq!(failed.report.fetched, 1);
        assert_eq!(failed.report.rejected, 1);
    }

    #[test]
    fn continuation_requires_full_acknowledged_page_and_stops_at_round_cap() {
        let outcome = |report| DestinationOutcome {
            report,
            failure: None,
        };
        let progressing = outcome(MailboxPollReport {
            fetched: 16,
            lease_items_acknowledged: 1,
            ..MailboxPollReport::default()
        });
        assert!(should_continue_quantum(&progressing, 16, 1));
        assert!(!should_continue_quantum(
            &progressing,
            16,
            MAX_CONTINUATION_ROUNDS,
        ));
        assert!(!should_continue_quantum(
            &outcome(MailboxPollReport {
                fetched: 16,
                lease_items_acknowledged: 0,
                ..MailboxPollReport::default()
            }),
            16,
            1,
        ));
        assert!(!should_continue_quantum(
            &outcome(MailboxPollReport {
                fetched: 15,
                lease_items_acknowledged: 15,
                ..MailboxPollReport::default()
            }),
            16,
            1,
        ));
    }

    #[test]
    fn automatic_triggers_rank_by_what_changed() {
        assert!(
            automatic_trigger_priority(MailboxPollTrigger::DestinationsChanged)
                > automatic_trigger_priority(MailboxPollTrigger::EndpointAddressChanged)
        );
        assert!(
            automatic_trigger_priority(MailboxPollTrigger::EndpointAddressChanged)
                > automatic_trigger_priority(MailboxPollTrigger::Interval)
        );
    }

    #[tokio::test]
    async fn a_grace_route_to_the_local_mailbox_is_never_polled() {
        let endpoint = local_endpoint(40).await;
        let current = addr(41);
        let local = addr(42);
        let config = MailboxPollRuntimeConfig::new(Duration::from_secs(3_600), 16)
            .unwrap()
            .with_local_mailbox(local.id);
        let (mut runtime, mut received) =
            spawn_fake(None, endpoint.clone(), vec![current.clone(), local], config);
        assert_eq!(
            runtime.wait_startup().await.unwrap().destinations_attempted,
            1
        );
        assert_eq!(runtime.poll_now().await.unwrap().destinations_attempted, 1);
        runtime.shutdown().await.unwrap();
        endpoint.close().await;
        assert_eq!(drain(&mut received), vec![current.id, current.id]);
    }

    #[tokio::test]
    async fn a_hung_destination_never_delays_another() {
        let endpoint = local_endpoint(43).await;
        let healthy = addr(44);
        let stuck = addr(45);
        let config = MailboxPollRuntimeConfig::new(Duration::from_millis(10), 16).unwrap();
        let (runtime, mut received) = spawn_fake(
            Some(stuck.id),
            endpoint.clone(),
            vec![healthy.clone(), stuck.clone()],
            config,
        );
        let mut completions = runtime.subscribe_completions();
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut completed = 0;
            while completed < 3 {
                let Ok(snapshot) = completions.recv().await else {
                    continue;
                };
                if snapshot.trigger == MailboxPollTrigger::Interval
                    && matches!(snapshot.outcome, MailboxPollRuntimeOutcome::Completed(_))
                {
                    completed += 1;
                }
            }
        })
        .await
        .expect("the healthy destination keeps its rounds");
        runtime.shutdown().await.unwrap();
        endpoint.close().await;
        let calls = drain(&mut received);
        assert_eq!(calls.iter().filter(|id| **id == stuck.id).count(), 1);
        assert!(calls.iter().filter(|id| **id == healthy.id).count() >= 4);
    }

    /// Code review P1 #10: a mailbox that keeps failing is polled at a growing interval,
    /// not at every tick.
    #[tokio::test]
    async fn a_failing_mailbox_is_polled_with_a_growing_backoff() {
        let endpoint = local_endpoint(43).await;
        let (calls, mut received) = mpsc::unbounded_channel();
        let config = MailboxPollRuntimeConfig::new(Duration::from_millis(20), 16).unwrap();
        let mut runtime = MailboxPollRuntime::spawn_with(
            Arc::new(FakePoller {
                calls,
                stuck: None,
                failing: true,
            }),
            endpoint.clone(),
            MailboxPollDestinations::new(vec![addr(44)]).unwrap(),
            config,
        )
        .unwrap();
        assert!(runtime.wait_startup().await.is_err());
        tokio::time::sleep(Duration::from_secs(2)).await;
        let polls = drain(&mut received).len();
        assert!(
            (2..20).contains(&polls),
            "a failing mailbox was polled {polls} times in 2 s at a 20 ms interval"
        );
        runtime.shutdown().await.unwrap();
        endpoint.close().await;
    }
}
