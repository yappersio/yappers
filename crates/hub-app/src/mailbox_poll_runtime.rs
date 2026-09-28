use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{ids::MailboxRequestId, mailbox::MAX_MAILBOX_FETCH_ITEMS};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, wait_for_endpoint_addr_change};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{MailboxInbox, MailboxInboxError, MailboxPollReport, MailboxPollRequestIds};

const COMMAND_CAPACITY: usize = 32;
const COMPLETION_EVENT_CAPACITY: usize = 32;
const MAX_CONTINUATION_ROUNDS: u8 = 10;
const POLL_ROUND_TIMEOUT: Duration = Duration::from_secs(75);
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
        })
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
        MailboxPollRuntimeConfig::new(config.interval, config.max_items)?;
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let (completions, _) = broadcast::channel(COMPLETION_EVENT_CAPACITY);
        let (startup_reply, startup) = oneshot::channel();
        let join = tokio::spawn(run_runtime(
            inbox,
            endpoint,
            destinations,
            config,
            startup_reply,
            command_rx,
            snapshot_tx,
            completions.clone(),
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

struct ActivePoll {
    trigger: MailboxPollTrigger,
    round: u8,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    join: JoinHandle<Result<MailboxPollReport, MailboxPollBatchError>>,
}

struct PendingPoll {
    trigger: MailboxPollTrigger,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
}

#[allow(clippy::too_many_arguments)]
async fn run_runtime(
    inbox: Arc<MailboxInbox>,
    endpoint: IrohEndpoint,
    mut destinations: MailboxPollDestinations,
    config: MailboxPollRuntimeConfig,
    startup_reply: oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>,
    mut command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
    completions: broadcast::Sender<MailboxPollRuntimeSnapshot>,
) {
    let mut active = None;
    let mut pending = None;
    let mut entropy = OsEntropy;
    let mut observed_addr = endpoint.addr();
    let mut interval = tokio::time::interval_at(
        tokio::time::Instant::now() + config.interval,
        config.interval,
    );
    start_poll(
        &mut active,
        &mut entropy,
        Arc::clone(&inbox),
        endpoint.clone(),
        destinations.clone(),
        config.max_items,
        MailboxPollTrigger::Startup,
        1,
        Some(startup_reply),
        &snapshots,
        &completions,
    );
    let mut receipt_retry = Some(spawn_receipt_retry(Arc::clone(&inbox), endpoint.clone()));
    loop {
        tokio::select! {
            command = command_rx.recv() => match command {
                Some(RuntimeCommand::PollNow { reply }) => {
                    if active.is_none() {
                        start_poll(
                            &mut active,
                            &mut entropy,
                            Arc::clone(&inbox),
                            endpoint.clone(),
                            destinations.clone(),
                            config.max_items,
                            MailboxPollTrigger::Manual,
                            1,
                            Some(reply),
                            &snapshots,
                            &completions,
                        );
                    } else {
                        if let Err(reply) = queue_manual_poll(&mut pending, reply) {
                            let _ = reply.send(Err(MailboxPollRuntimeError::RuntimeBusy));
                        }
                    }
                }
                Some(RuntimeCommand::ReplaceDestinations { destinations: next, reply }) => {
                    let changed = destinations != next;
                    if changed {
                        destinations = next;
                        start_automatic_poll(
                            &mut active,
                            &mut pending,
                            &mut entropy,
                            Arc::clone(&inbox),
                            endpoint.clone(),
                            destinations.clone(),
                            config.max_items,
                            MailboxPollTrigger::DestinationsChanged,
                            &snapshots,
                            &completions,
                        );
                    }
                    let _ = reply.send(changed);
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    if let Some(active) = active.take() {
                        active.join.abort();
                    }
                    if let Some(retry) = receipt_retry.take() {
                        retry.abort();
                        let _ = retry.await;
                    }
                    let _ = reply.send(());
                    return;
                }
                None => {
                    if let Some(active) = active.take() {
                        active.join.abort();
                    }
                    if let Some(retry) = receipt_retry.take() {
                        retry.abort();
                        let _ = retry.await;
                    }
                    return;
                },
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else {
                    if let Some(active) = active.take() {
                        active.join.abort();
                    }
                    if let Some(retry) = receipt_retry.take() {
                        retry.abort();
                        let _ = retry.await;
                    }
                    return;
                };
                observed_addr = changed;
                start_automatic_poll(
                    &mut active,
                    &mut pending,
                    &mut entropy,
                    Arc::clone(&inbox),
                    endpoint.clone(),
                    destinations.clone(),
                    config.max_items,
                    MailboxPollTrigger::EndpointAddressChanged,
                    &snapshots,
                    &completions,
                );
            },
            _ = interval.tick() => {
                if receipt_retry.is_none() {
                    receipt_retry = Some(spawn_receipt_retry(Arc::clone(&inbox), endpoint.clone()));
                }
                start_automatic_poll(
                    &mut active,
                    &mut pending,
                    &mut entropy,
                    Arc::clone(&inbox),
                    endpoint.clone(),
                    destinations.clone(),
                    config.max_items,
                    MailboxPollTrigger::Interval,
                    &snapshots,
                    &completions,
                );
            },
            result = async {
                (&mut active
                    .as_mut()
                    .expect("active poll is guarded")
                    .join)
                    .await
            }, if active.is_some() => {
                let completed = active.take().expect("completed poll was active");
                let continue_quantum = pending.is_none()
                    && should_continue_quantum(&result, config.max_items, completed.round);
                finish_poll(
                    completed.trigger,
                    result,
                    completed.reply,
                    &snapshots,
                    &completions,
                );
                if let Some(queued) = pending.take() {
                    start_poll(
                        &mut active,
                        &mut entropy,
                        Arc::clone(&inbox),
                        endpoint.clone(),
                        destinations.clone(),
                        config.max_items,
                        queued.trigger,
                        1,
                        queued.reply,
                        &snapshots,
                        &completions,
                    );
                } else if continue_quantum {
                    tokio::task::yield_now().await;
                    start_poll(
                        &mut active,
                        &mut entropy,
                        Arc::clone(&inbox),
                        endpoint.clone(),
                        destinations.clone(),
                        config.max_items,
                        MailboxPollTrigger::Continuation,
                        completed.round + 1,
                        None,
                        &snapshots,
                        &completions,
                    );
                }
                if receipt_retry.is_none() {
                    receipt_retry = Some(spawn_receipt_retry(Arc::clone(&inbox), endpoint.clone()));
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

fn spawn_receipt_retry(inbox: Arc<MailboxInbox>, endpoint: IrohEndpoint) -> JoinHandle<()> {
    tokio::spawn(async move {
        inbox
            .retry_receipt_obligations(&endpoint, unix_time_ms())
            .await;
    })
}

#[allow(clippy::too_many_arguments)]
fn start_automatic_poll(
    active: &mut Option<ActivePoll>,
    pending: &mut Option<PendingPoll>,
    entropy: &mut OsEntropy,
    inbox: Arc<MailboxInbox>,
    endpoint: IrohEndpoint,
    destinations: MailboxPollDestinations,
    max_items: u16,
    trigger: MailboxPollTrigger,
    snapshots: &watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
    completions: &broadcast::Sender<MailboxPollRuntimeSnapshot>,
) {
    if active.is_none() {
        start_poll(
            active,
            entropy,
            inbox,
            endpoint,
            destinations,
            max_items,
            trigger,
            1,
            None,
            snapshots,
            completions,
        );
    } else {
        match pending {
            None => {
                *pending = Some(PendingPoll {
                    trigger,
                    reply: None,
                });
            }
            Some(queued) if queued.reply.is_none() => {
                if automatic_trigger_priority(trigger) > automatic_trigger_priority(queued.trigger)
                {
                    queued.trigger = trigger;
                }
            }
            Some(_) => {}
        }
    }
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

fn queue_manual_poll(
    pending: &mut Option<PendingPoll>,
    reply: oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>,
) -> Result<(), oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>> {
    match pending {
        None => {
            *pending = Some(PendingPoll {
                trigger: MailboxPollTrigger::Manual,
                reply: Some(reply),
            });
            Ok(())
        }
        Some(queued) if queued.reply.is_none() => {
            queued.trigger = MailboxPollTrigger::Manual;
            queued.reply = Some(reply);
            Ok(())
        }
        Some(_) => Err(reply),
    }
}

#[allow(clippy::too_many_arguments)]
fn start_poll(
    active: &mut Option<ActivePoll>,
    entropy: &mut OsEntropy,
    inbox: Arc<MailboxInbox>,
    endpoint: IrohEndpoint,
    destinations: MailboxPollDestinations,
    max_items: u16,
    trigger: MailboxPollTrigger,
    round: u8,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    snapshots: &watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
    completions: &broadcast::Sender<MailboxPollRuntimeSnapshot>,
) {
    let request_ids = match destinations
        .as_slice()
        .iter()
        .map(|_| next_request_ids(entropy))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(request_ids) => request_ids,
        Err(error) => {
            let snapshot = MailboxPollRuntimeSnapshot {
                trigger,
                outcome: MailboxPollRuntimeOutcome::Failed(MailboxPollReport::default()),
            };
            snapshots.send_replace(Some(snapshot));
            let _ = completions.send(snapshot);
            if let Some(reply) = reply {
                let _ = reply.send(Err(error));
            }
            return;
        }
    };
    snapshots.send_replace(Some(MailboxPollRuntimeSnapshot {
        trigger,
        outcome: MailboxPollRuntimeOutcome::Running,
    }));
    let join = tokio::spawn(async move {
        match tokio::time::timeout(
            POLL_ROUND_TIMEOUT,
            poll_destinations(
                inbox,
                endpoint,
                &destinations,
                request_ids,
                unix_time_ms(),
                max_items,
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(MailboxPollBatchError {
                report: MailboxPollReport::default(),
                source: Box::new(MailboxInboxError::PollRoundTimeout),
            }),
        }
    });
    *active = Some(ActivePoll {
        trigger,
        round,
        reply,
        join,
    });
}

fn should_continue_quantum(
    result: &Result<Result<MailboxPollReport, MailboxPollBatchError>, tokio::task::JoinError>,
    max_items: u16,
    completed_round: u8,
) -> bool {
    completed_round < MAX_CONTINUATION_ROUNDS
        && matches!(
            result,
            Ok(Ok(report))
                if report.fetched >= max_items && report.lease_items_acknowledged > 0
        )
}

async fn poll_destinations(
    inbox: Arc<MailboxInbox>,
    endpoint: IrohEndpoint,
    destinations: &MailboxPollDestinations,
    request_ids: Vec<MailboxPollRequestIds>,
    now_ms: u64,
    max_items: u16,
) -> Result<MailboxPollReport, MailboxPollBatchError> {
    let first = inbox.poll_attempt(
        &endpoint,
        destinations.as_slice()[0].clone(),
        request_ids[0],
        now_ms,
        max_items,
    );
    let attempts = if destinations.as_slice().len() == 1 {
        vec![first.await]
    } else {
        let second = inbox.poll_attempt(
            &endpoint,
            destinations.as_slice()[1].clone(),
            request_ids[1],
            now_ms,
            max_items,
        );
        let (first, second) = tokio::join!(first, second);
        vec![first, second]
    };

    combine_attempts(destinations.as_slice().len(), attempts)
}

fn combine_attempts(
    destination_count: usize,
    attempts: Vec<crate::mailbox_inbox::MailboxPollAttempt>,
) -> Result<MailboxPollReport, MailboxPollBatchError> {
    let mut combined = MailboxPollReport {
        destinations_attempted: u8::try_from(destination_count).unwrap_or(u8::MAX),
        ..MailboxPollReport::default()
    };
    let mut first_error = None;
    for attempt in attempts {
        merge_report(&mut combined, attempt.report);
        match attempt.error {
            None => {
                combined.destinations_succeeded = combined.destinations_succeeded.saturating_add(1);
            }
            Some(error) => {
                combined.destinations_failed = combined.destinations_failed.saturating_add(1);
                first_error.get_or_insert(error);
            }
        }
    }
    if combined.destinations_succeeded == 0 {
        return Err(MailboxPollBatchError {
            report: combined,
            source: Box::new(first_error.expect("non-empty destination set produced an error")),
        });
    }
    Ok(combined)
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
    combined.space_entries_staged = combined
        .space_entries_staged
        .saturating_add(report.space_entries_staged);
    combined.space_operations_admitted = combined
        .space_operations_admitted
        .saturating_add(report.space_operations_admitted);
}

fn finish_poll(
    trigger: MailboxPollTrigger,
    result: Result<Result<MailboxPollReport, MailboxPollBatchError>, tokio::task::JoinError>,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    snapshots: &watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
    completions: &broadcast::Sender<MailboxPollRuntimeSnapshot>,
) {
    let outcome = match &result {
        Ok(Ok(report)) => MailboxPollRuntimeOutcome::Completed(*report),
        Ok(Err(error)) => MailboxPollRuntimeOutcome::Failed(error.report),
        Err(_) => MailboxPollRuntimeOutcome::Failed(MailboxPollReport::default()),
    };
    let snapshot = MailboxPollRuntimeSnapshot { trigger, outcome };
    snapshots.send_replace(Some(snapshot));
    let _ = completions.send(snapshot);
    if let Some(reply) = reply {
        let result = match result {
            Ok(result) => result.map_err(|error| MailboxPollRuntimeError::Poll(Box::new(error))),
            Err(_) => Err(MailboxPollRuntimeError::PollTask),
        };
        let _ = reply.send(result);
    }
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

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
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
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_CONTINUATION_ROUNDS, MailboxPollBatchError, MailboxPollDestinations,
        MailboxPollRuntimeConfig, MailboxPollRuntimeError, MailboxPollTrigger, PendingPoll,
        automatic_trigger_priority, combine_attempts, next_request_ids, queue_manual_poll,
        should_continue_quantum,
    };
    use crate::{MailboxInboxError, MailboxPollReport, mailbox_inbox::MailboxPollAttempt};
    use hub_crypto::{EntropyError, EntropySource};
    use iroh::{EndpointAddr, SecretKey};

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

    #[test]
    fn config_and_request_ids_are_bounded() {
        assert!(MailboxPollRuntimeConfig::new(std::time::Duration::ZERO, 1).is_err());
        assert!(MailboxPollRuntimeConfig::new(std::time::Duration::from_secs(1), 0).is_err());
        assert!(matches!(
            next_request_ids(&mut FixedEntropy(7)),
            Err(MailboxPollRuntimeError::EntropyCollision)
        ));
    }

    #[test]
    fn destination_set_requires_one_or_two_distinct_endpoint_ids() {
        let first = EndpointAddr::new(SecretKey::from_bytes(&[1; 32]).public());
        let second = EndpointAddr::new(SecretKey::from_bytes(&[2; 32]).public());
        let third = EndpointAddr::new(SecretKey::from_bytes(&[3; 32]).public());
        assert!(MailboxPollDestinations::new(Vec::new()).is_err());
        assert!(MailboxPollDestinations::new(vec![first.clone(), first.clone()]).is_err());
        assert!(MailboxPollDestinations::new(vec![first, second]).is_ok());
        assert!(
            MailboxPollDestinations::new(vec![
                EndpointAddr::new(SecretKey::from_bytes(&[1; 32]).public()),
                EndpointAddr::new(SecretKey::from_bytes(&[2; 32]).public()),
                third,
            ])
            .is_err()
        );
    }

    #[test]
    fn request_ids_and_partial_attempt_reports_remain_distinct() {
        let mut entropy = SequenceEntropy(10);
        let first_ids = next_request_ids(&mut entropy).unwrap();
        let second_ids = next_request_ids(&mut entropy).unwrap();
        assert_ne!(first_ids.fetch, second_ids.fetch);
        assert_ne!(first_ids.lease_ack, second_ids.lease_ack);

        let combined = combine_attempts(
            2,
            vec![
                MailboxPollAttempt {
                    report: MailboxPollReport {
                        fetched: 2,
                        packets_admitted: 1,
                        ..MailboxPollReport::default()
                    },
                    error: Some(MailboxInboxError::InvalidFetchResult),
                },
                MailboxPollAttempt {
                    report: MailboxPollReport {
                        fetched: 1,
                        receipts_applied: 1,
                        ..MailboxPollReport::default()
                    },
                    error: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(combined.destinations_attempted, 2);
        assert_eq!(combined.destinations_succeeded, 1);
        assert_eq!(combined.destinations_failed, 1);
        assert_eq!(combined.fetched, 3);
        assert_eq!(combined.packets_admitted, 1);
        assert_eq!(combined.receipts_applied, 1);

        let failed = combine_attempts(
            1,
            vec![MailboxPollAttempt {
                report: MailboxPollReport {
                    fetched: 1,
                    rejected: 1,
                    ..MailboxPollReport::default()
                },
                error: Some(MailboxInboxError::InvalidFetchResult),
            }],
        )
        .unwrap_err();
        assert_eq!(failed.report.destinations_attempted, 1);
        assert_eq!(failed.report.destinations_failed, 1);
        assert_eq!(failed.report.fetched, 1);
        assert_eq!(failed.report.rejected, 1);
    }

    #[test]
    fn continuation_requires_full_acknowledged_page_and_stops_at_round_cap() {
        let result =
            |report| Ok::<_, tokio::task::JoinError>(Ok::<_, MailboxPollBatchError>(report));
        let progressing = result(MailboxPollReport {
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
            &result(MailboxPollReport {
                fetched: 16,
                lease_items_acknowledged: 0,
                ..MailboxPollReport::default()
            }),
            16,
            1,
        ));
        assert!(!should_continue_quantum(
            &result(MailboxPollReport {
                fetched: 15,
                lease_items_acknowledged: 15,
                ..MailboxPollReport::default()
            }),
            16,
            1,
        ));
    }

    #[test]
    fn pending_triggers_coalesce_and_one_manual_waiter_upgrades_them() {
        assert!(
            automatic_trigger_priority(MailboxPollTrigger::DestinationsChanged)
                > automatic_trigger_priority(MailboxPollTrigger::EndpointAddressChanged)
        );
        assert!(
            automatic_trigger_priority(MailboxPollTrigger::EndpointAddressChanged)
                > automatic_trigger_priority(MailboxPollTrigger::Interval)
        );
        let mut pending = Some(PendingPoll {
            trigger: MailboxPollTrigger::Interval,
            reply: None,
        });
        let (first_reply, _first_response) = tokio::sync::oneshot::channel();
        queue_manual_poll(&mut pending, first_reply).unwrap();
        assert_eq!(
            pending.as_ref().unwrap().trigger,
            MailboxPollTrigger::Manual
        );
        assert!(pending.as_ref().unwrap().reply.is_some());

        let (second_reply, _second_response) = tokio::sync::oneshot::channel();
        assert!(queue_manual_poll(&mut pending, second_reply).is_err());
    }
}
