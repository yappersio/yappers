use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{ids::MailboxRequestId, mailbox::MAX_MAILBOX_FETCH_ITEMS};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    HubConnectionEvent, HubConnectionEvents, IrohEndpoint, IrohEndpointAddr,
    wait_for_endpoint_addr_change,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{MailboxInboxError, MailboxInboxV1, MailboxPollReport, MailboxPollRequestIds};

const COMMAND_CAPACITY: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRuntimeConfig {
    pub interval: Duration,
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
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(30),
            max_items: MAX_MAILBOX_FETCH_ITEMS as u16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPollTrigger {
    Startup,
    Interval,
    EndpointAddressChanged,
    ConnectionEstablished,
    ConnectionEventsLagged,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxPollRuntimeOutcome {
    Running,
    Completed(MailboxPollReport),
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxPollRuntimeSnapshot {
    pub trigger: MailboxPollTrigger,
    pub outcome: MailboxPollRuntimeOutcome,
}

pub struct MailboxPollRuntime {
    commands: mpsc::Sender<RuntimeCommand>,
    connection_events: HubConnectionEvents,
    snapshots: watch::Receiver<Option<MailboxPollRuntimeSnapshot>>,
    join: Option<JoinHandle<()>>,
}

impl MailboxPollRuntime {
    pub fn spawn(
        inbox: Arc<MailboxInboxV1>,
        endpoint: IrohEndpoint,
        destination: IrohEndpointAddr,
        config: MailboxPollRuntimeConfig,
    ) -> Result<Self, MailboxPollRuntimeError> {
        MailboxPollRuntimeConfig::new(config.interval, config.max_items)?;
        let connection_events = HubConnectionEvents::new();
        let connection_rx = connection_events.subscribe();
        let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (snapshot_tx, snapshots) = watch::channel(None);
        let join = tokio::spawn(run_runtime(
            inbox,
            endpoint,
            destination,
            config,
            connection_rx,
            command_rx,
            snapshot_tx,
        ));
        Ok(Self {
            commands,
            connection_events,
            snapshots,
            join: Some(join),
        })
    }

    #[must_use]
    pub fn connection_events(&self) -> HubConnectionEvents {
        self.connection_events.clone()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Option<MailboxPollRuntimeSnapshot>> {
        self.snapshots.clone()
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
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

struct ActivePoll {
    trigger: MailboxPollTrigger,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    join: JoinHandle<Result<MailboxPollReport, MailboxInboxError>>,
}

#[allow(clippy::too_many_arguments)]
async fn run_runtime(
    inbox: Arc<MailboxInboxV1>,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    config: MailboxPollRuntimeConfig,
    mut connection_rx: tokio::sync::broadcast::Receiver<HubConnectionEvent>,
    mut command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
) {
    let mut active = None;
    let mut pending_trigger = None;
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
        destination.clone(),
        config.max_items,
        MailboxPollTrigger::Startup,
        None,
        &snapshots,
    );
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
                            destination.clone(),
                            config.max_items,
                            MailboxPollTrigger::Manual,
                            Some(reply),
                            &snapshots,
                        );
                    } else {
                        let _ = reply.send(Err(MailboxPollRuntimeError::RuntimeBusy));
                    }
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    if let Some(active) = active.take() {
                        active.join.abort();
                    }
                    let _ = reply.send(());
                    return;
                }
                None => return,
            },
            event = connection_rx.recv() => match event {
                Ok(HubConnectionEvent::ConnectionEstablished { .. }) => {
                    start_automatic_poll(
                        &mut active,
                        &mut pending_trigger,
                        &mut entropy,
                        Arc::clone(&inbox),
                        endpoint.clone(),
                        destination.clone(),
                        config.max_items,
                        MailboxPollTrigger::ConnectionEstablished,
                        &snapshots,
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    start_automatic_poll(
                        &mut active,
                        &mut pending_trigger,
                        &mut entropy,
                        Arc::clone(&inbox),
                        endpoint.clone(),
                        destination.clone(),
                        config.max_items,
                        MailboxPollTrigger::ConnectionEventsLagged,
                        &snapshots,
                    );
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            changed = wait_for_endpoint_addr_change(&endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else { return; };
                observed_addr = changed;
                start_automatic_poll(
                    &mut active,
                    &mut pending_trigger,
                    &mut entropy,
                    Arc::clone(&inbox),
                    endpoint.clone(),
                    destination.clone(),
                    config.max_items,
                    MailboxPollTrigger::EndpointAddressChanged,
                    &snapshots,
                );
            },
            _ = interval.tick() => {
                start_automatic_poll(
                    &mut active,
                    &mut pending_trigger,
                    &mut entropy,
                    Arc::clone(&inbox),
                    endpoint.clone(),
                    destination.clone(),
                    config.max_items,
                    MailboxPollTrigger::Interval,
                    &snapshots,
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
                finish_poll(completed.trigger, result, completed.reply, &snapshots);
                if let Some(trigger) = pending_trigger.take() {
                    start_poll(
                        &mut active,
                        &mut entropy,
                        Arc::clone(&inbox),
                        endpoint.clone(),
                        destination.clone(),
                        config.max_items,
                        trigger,
                        None,
                        &snapshots,
                    );
                }
            },
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn start_automatic_poll(
    active: &mut Option<ActivePoll>,
    pending_trigger: &mut Option<MailboxPollTrigger>,
    entropy: &mut OsEntropy,
    inbox: Arc<MailboxInboxV1>,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    max_items: u16,
    trigger: MailboxPollTrigger,
    snapshots: &watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
) {
    if active.is_none() {
        start_poll(
            active,
            entropy,
            inbox,
            endpoint,
            destination,
            max_items,
            trigger,
            None,
            snapshots,
        );
    } else if pending_trigger.is_none() {
        *pending_trigger = Some(trigger);
    }
}

#[allow(clippy::too_many_arguments)]
fn start_poll(
    active: &mut Option<ActivePoll>,
    entropy: &mut OsEntropy,
    inbox: Arc<MailboxInboxV1>,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    max_items: u16,
    trigger: MailboxPollTrigger,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    snapshots: &watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
) {
    let request_ids = match next_request_ids(entropy) {
        Ok(request_ids) => request_ids,
        Err(error) => {
            snapshots.send_replace(Some(MailboxPollRuntimeSnapshot {
                trigger,
                outcome: MailboxPollRuntimeOutcome::Failed,
            }));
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
        inbox
            .poll(
                &endpoint,
                destination,
                request_ids,
                unix_time_ms(),
                max_items,
            )
            .await
    });
    *active = Some(ActivePoll {
        trigger,
        reply,
        join,
    });
}

fn finish_poll(
    trigger: MailboxPollTrigger,
    result: Result<Result<MailboxPollReport, MailboxInboxError>, tokio::task::JoinError>,
    reply: Option<oneshot::Sender<Result<MailboxPollReport, MailboxPollRuntimeError>>>,
    snapshots: &watch::Sender<Option<MailboxPollRuntimeSnapshot>>,
) {
    let outcome = match &result {
        Ok(Ok(report)) => MailboxPollRuntimeOutcome::Completed(*report),
        Ok(Err(_)) | Err(_) => MailboxPollRuntimeOutcome::Failed,
    };
    snapshots.send_replace(Some(MailboxPollRuntimeSnapshot { trigger, outcome }));
    if let Some(reply) = reply {
        let result = match result {
            Ok(result) => result.map_err(|error| MailboxPollRuntimeError::Poll(Box::new(error))),
            Err(_) => Err(MailboxPollRuntimeError::PollTask),
        };
        let _ = reply.send(result);
    }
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
    #[error("mailbox poll runtime request ids collided")]
    EntropyCollision,
    #[error("mailbox poll runtime is closed")]
    RuntimeClosed,
    #[error("mailbox poll runtime is already polling")]
    RuntimeBusy,
    #[error("mailbox poll runtime task failed")]
    RuntimeJoin,
    #[error("mailbox poll task failed")]
    PollTask,
    #[error("mailbox poll failed: {0}")]
    Poll(Box<MailboxInboxError>),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
}

#[cfg(test)]
mod tests {
    use super::{MailboxPollRuntimeConfig, MailboxPollRuntimeError, next_request_ids};
    use hub_crypto::{EntropyError, EntropySource};

    struct FixedEntropy(u8);

    impl EntropySource for FixedEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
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
}
