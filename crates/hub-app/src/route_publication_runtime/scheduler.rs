use std::{future::pending, sync::Arc, time::Duration};

use hub_core::{ids::DeviceRouteEnvelopeDigest, manifest::derive_device_route_envelope_digest};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{IrohEndpoint, wait_for_endpoint_addr_change};
use hub_store::LocalIdentity;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::{DefaultMailboxRoute, HubApp, backoff::capped_doubling};

use super::{
    MAX_ROUTE_PUBLICATION_ATTEMPTS, PreparedPublication, ROUTE_PUBLICATION_DEBOUNCE,
    ROUTE_PUBLICATION_REFRESH_HORIZON_MS, RoutePublicationReport, RoutePublicationRuntimeError,
    RoutePublicationSnapshot, RoutePublicationTrigger, RuntimeCommand,
};

struct RuntimeInputs {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    mailbox: DefaultMailboxRoute,
}

struct PublishCompletion {
    digest: DeviceRouteEnvelopeDigest,
    trigger: RoutePublicationTrigger,
    result: Result<RoutePublicationReport, RoutePublicationRuntimeError>,
}

/// The failed publications of one route, by its digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FailedAttempts {
    pub(super) digest: DeviceRouteEnvelopeDigest,
    pub(super) count: u8,
}

pub(super) struct StartupReplyGate {
    reply: Option<oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>>,
}

impl StartupReplyGate {
    pub(super) const fn new(
        reply: oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>,
    ) -> Self {
        Self { reply: Some(reply) }
    }

    /// Answers the startup wait once the startup trigger enqueued its
    /// publication to the account's resolver.
    pub(super) fn observe_enqueued(
        &mut self,
        trigger: RoutePublicationTrigger,
        route_generation: u64,
    ) {
        if trigger != RoutePublicationTrigger::Startup {
            return;
        }
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(Ok(RoutePublicationReport {
                route_generation,
                attempts: 1,
                ..RoutePublicationReport::default()
            }));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    mailbox: DefaultMailboxRoute,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<RoutePublicationSnapshot>>,
    startup_reply: oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>,
) -> JoinHandle<()> {
    tokio::spawn(run(
        RuntimeInputs {
            app,
            endpoint,
            identity,
            device,
            mailbox,
        },
        command_rx,
        snapshots,
        startup_reply,
    ))
}

async fn run(
    inputs: RuntimeInputs,
    mut commands: mpsc::Receiver<RuntimeCommand>,
    snapshots: watch::Sender<Option<RoutePublicationSnapshot>>,
    startup_reply: oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>,
) {
    let startup = match prepare_publication(&inputs).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = startup_reply.send(Err(error));
            return;
        }
    };
    let mut startup_reply = StartupReplyGate::new(startup_reply);

    // At most one publication is in flight: the latest route's.
    let mut jobs = JoinSet::<PublishCompletion>::new();
    let mut observed_addr = inputs.endpoint.addr();
    // Code review P1 #14: the route is signed again once, at its expiry minus the horizon,
    // not re-prepared on a ticker.
    let mut horizon_deadline = None;
    let mut debounce_deadline = None;
    let mut prepare_retry_deadline = None;
    let mut publish_retry_deadline = None;
    let mut pending_trigger = Some(RoutePublicationTrigger::Startup);
    let mut prepared_pending = Some(startup);
    let mut prepare_failures = 0_u8;
    let mut published = None::<DeviceRouteEnvelopeDigest>;
    let mut in_flight = None::<DeviceRouteEnvelopeDigest>;
    let mut failed = None::<FailedAttempts>;

    loop {
        if let Some(trigger) = pending_trigger.take() {
            let prepared = match prepared_pending.take() {
                Some(prepared) => Ok(prepared),
                None => prepare_publication(&inputs).await,
            };
            match prepared {
                Ok(publication) => {
                    prepare_failures = 0;
                    prepare_retry_deadline = None;
                    horizon_deadline =
                        Some(refresh_deadline(publication.route.unsigned.expires_at_ms));
                    let digest = publication.digest;
                    let route_generation = publication.route.unsigned.route_generation;
                    if in_flight.is_some_and(|current| current != digest) {
                        jobs.abort_all();
                        in_flight = None;
                    }
                    if failed.is_some_and(|failed| failed.digest != digest) {
                        failed = None;
                        publish_retry_deadline = None;
                    }
                    if published == Some(digest) {
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger,
                            report: RoutePublicationReport {
                                route_generation,
                                already_current: true,
                                ..RoutePublicationReport::default()
                            },
                            degraded: false,
                        }));
                    } else if publication_due(
                        in_flight,
                        failed,
                        publish_retry_deadline,
                        Instant::now(),
                    ) {
                        publish_retry_deadline = None;
                        in_flight = Some(digest);
                        let attempt = failed.map_or(0, |failed| failed.count).saturating_add(1);
                        spawn_publication(&mut jobs, &inputs, publication, trigger, attempt);
                        startup_reply.observe_enqueued(trigger, route_generation);
                    }
                }
                Err(_) => {
                    let retryable = record_prepare_failure(&mut prepare_failures);
                    snapshots.send_replace(Some(RoutePublicationSnapshot {
                        trigger,
                        report: RoutePublicationReport {
                            attempts: prepare_failures,
                            ..RoutePublicationReport::default()
                        },
                        degraded: true,
                    }));
                    if retryable {
                        prepare_retry_deadline = Some(
                            Instant::now()
                                + std::time::Duration::from_millis(retry_delay_ms(
                                    prepare_failures,
                                )),
                        );
                    }
                }
            }
        }

        tokio::select! {
            command = commands.recv() => match command {
                Some(RuntimeCommand::Wake) => {
                    pending_trigger = Some(RoutePublicationTrigger::AuthorityWake);
                }
                Some(RuntimeCommand::Shutdown { reply }) => {
                    jobs.abort_all();
                    while jobs.join_next().await.is_some() {}
                    let _ = reply.send(());
                    return;
                }
                None => return,
            },
            changed = wait_for_endpoint_addr_change(&inputs.endpoint, observed_addr.clone()) => {
                let Some(changed) = changed else { return; };
                observed_addr = changed;
                debounce_deadline = Some(Instant::now() + ROUTE_PUBLICATION_DEBOUNCE);
            }
            _ = optional_deadline(debounce_deadline) => {
                debounce_deadline = None;
                prepare_failures = 0;
                pending_trigger = Some(RoutePublicationTrigger::EndpointAddressChanged);
            }
            _ = optional_deadline(horizon_deadline) => {
                horizon_deadline = None;
                pending_trigger = Some(RoutePublicationTrigger::Horizon);
            }
            _ = optional_deadline(earliest_deadline(
                prepare_retry_deadline,
                publish_retry_deadline,
            )) => {
                let now = Instant::now();
                // A due publish retry is consumed by this trigger too: left in
                // the past, it would fire again at once whenever the prepare
                // fails, spinning without a sleep. `None` still lets the next
                // successful prepare publish (`publication_due`).
                consume_due(&mut prepare_retry_deadline, now);
                consume_due(&mut publish_retry_deadline, now);
                pending_trigger = Some(RoutePublicationTrigger::Retry);
            }
            completed = jobs.join_next(), if !jobs.is_empty() => {
                // An aborted publication of a superseded route ends here.
                let Some(Ok(completed)) = completed else { continue; };
                if in_flight != Some(completed.digest) {
                    continue;
                }
                in_flight = None;
                match completed.result {
                    Ok(report) => {
                        published = Some(completed.digest);
                        failed = None;
                        publish_retry_deadline = None;
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report,
                            degraded: false,
                        }));
                    }
                    Err(_) => {
                        let count = failed.map_or(0, |failed| failed.count).saturating_add(1);
                        failed = Some(FailedAttempts {
                            digest: completed.digest,
                            count,
                        });
                        publish_retry_deadline = (count < MAX_ROUTE_PUBLICATION_ATTEMPTS)
                            .then(|| {
                                Instant::now()
                                    + std::time::Duration::from_millis(retry_delay_ms(count))
                            });
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report: RoutePublicationReport {
                                attempts: count,
                                ..RoutePublicationReport::default()
                            },
                            degraded: true,
                        }));
                    }
                }
            }
        }
    }
}

async fn optional_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => pending::<()>().await,
    }
}

/// Clears `deadline` once it is due, so a fired deadline never fires again.
pub(super) fn consume_due(deadline: &mut Option<Instant>, now: Instant) {
    if deadline.is_some_and(|due| due <= now) {
        *deadline = None;
    }
}

pub(super) fn earliest_deadline(
    prepare: Option<Instant>,
    publish: Option<Instant>,
) -> Option<Instant> {
    prepare.into_iter().chain(publish).min()
}

/// Whether the current, not yet published route is to be sent now: nothing
/// is in flight, its failures left attempts, and its retry is due.
pub(super) fn publication_due(
    in_flight: Option<DeviceRouteEnvelopeDigest>,
    failed: Option<FailedAttempts>,
    retry_deadline: Option<Instant>,
    now: Instant,
) -> bool {
    in_flight.is_none()
        && failed.is_none_or(|failed| failed.count < MAX_ROUTE_PUBLICATION_ATTEMPTS)
        && retry_deadline.is_none_or(|due| due <= now)
}

async fn prepare_publication(
    inputs: &RuntimeInputs,
) -> Result<PreparedPublication, RoutePublicationRuntimeError> {
    let now_ms = system_now_ms()?;
    let minimum_selection_expires_at_ms = now_ms
        .checked_add(ROUTE_PUBLICATION_REFRESH_HORIZON_MS)
        .ok_or(RoutePublicationRuntimeError::ClockOverflow)?;
    let app = Arc::clone(&inputs.app);
    let endpoint = inputs.endpoint.clone();
    let identity = inputs.identity;
    let device = Arc::clone(&inputs.device);
    let mailbox = inputs.mailbox.clone();
    tokio::task::spawn_blocking(move || {
        let prepared = app.prepare_local_hub_card_for_active_device_through(
            identity,
            &endpoint,
            &device,
            &mailbox,
            now_ms,
            minimum_selection_expires_at_ms,
            &mut OsEntropy,
        )?;
        let route = prepared
            .card()
            .unsigned
            .route
            .clone()
            .ok_or(crate::LocalHubCardError::LocalRouteUnavailable)?;
        let digest = derive_device_route_envelope_digest(&route)?;
        Ok(PreparedPublication {
            prepared,
            route,
            digest,
        })
    })
    .await
    .map_err(|_| RoutePublicationRuntimeError::BlockingTask)?
}

fn spawn_publication(
    jobs: &mut JoinSet<PublishCompletion>,
    inputs: &RuntimeInputs,
    prepared: PreparedPublication,
    trigger: RoutePublicationTrigger,
    attempt: u8,
) {
    let app = Arc::clone(&inputs.app);
    let endpoint = inputs.endpoint.clone();
    let identity = inputs.identity;
    let device = Arc::clone(&inputs.device);
    let mailbox = inputs.mailbox.clone();
    jobs.spawn(async move {
        let result = publish_to_resolver(
            &app, &endpoint, identity, &device, &mailbox, &prepared, attempt,
        )
        .await;
        PublishCompletion {
            digest: prepared.digest,
            trigger,
            result,
        }
    });
}

async fn publish_to_resolver(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    mailbox: &DefaultMailboxRoute,
    prepared: &PreparedPublication,
    attempt: u8,
) -> Result<RoutePublicationReport, RoutePublicationRuntimeError> {
    app.publish_local_hub_card_for_active_device(
        identity,
        endpoint,
        device,
        mailbox,
        &prepared.prepared,
        system_now_ms()?,
    )
    .await?;
    require_current_digest(app, identity, prepared.digest)?;
    Ok(RoutePublicationReport {
        route_generation: prepared.route.unsigned.route_generation,
        resolver_accepted: true,
        attempts: attempt,
        ..RoutePublicationReport::default()
    })
}

fn require_current_digest(
    app: &HubApp,
    identity: LocalIdentity,
    expected: DeviceRouteEnvelopeDigest,
) -> Result<(), RoutePublicationRuntimeError> {
    let authority = app.current_manifest_authority(identity.account_id())?;
    let authority = authority.governance().authority_snapshot()?;
    let selected = app.store().device_routes().selected_for_dial(
        &authority,
        hub_store::DeviceRouteSelector {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        },
        system_now_ms()?,
    )?;
    if derive_device_route_envelope_digest(selected.route())? != expected {
        return Err(RoutePublicationRuntimeError::Superseded);
    }
    Ok(())
}

pub(super) fn retry_delay_ms(attempts: u8) -> u64 {
    let nominal = capped_doubling(
        u32::from(attempts),
        Duration::from_secs(1),
        8,
        Duration::from_secs(300),
    );
    let nominal_ms = u64::try_from(nominal.as_millis()).unwrap_or(u64::MAX);
    let spread = nominal_ms / 5;
    // OsEntropy, so devices that failed together do not retry in step.
    let mut bytes = [0_u8; 8];
    let jitter = if hub_crypto::EntropySource::fill(&mut OsEntropy, &mut bytes).is_ok() {
        u64::from_le_bytes(bytes) % (spread + 1)
    } else {
        spread / 2
    };
    nominal_ms.saturating_sub(spread).saturating_add(jitter)
}

/// When a route that expires at `expires_at_ms` is signed again: the horizon before it,
/// at least a second from now.
pub(super) fn refresh_deadline(expires_at_ms: u64) -> Instant {
    let now_ms = hub_core::time::unix_now_ms_saturating();
    let wait_ms = expires_at_ms
        .saturating_sub(ROUTE_PUBLICATION_REFRESH_HORIZON_MS)
        .saturating_sub(now_ms)
        .max(1_000);
    Instant::now() + Duration::from_millis(wait_ms)
}

pub(super) fn record_prepare_failure(attempts: &mut u8) -> bool {
    *attempts = attempts.saturating_add(1);
    *attempts < MAX_ROUTE_PUBLICATION_ATTEMPTS
}

fn system_now_ms() -> Result<u64, RoutePublicationRuntimeError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| match error {
        ClockError::BeforeEpoch => RoutePublicationRuntimeError::ClockUnavailable,
        ClockError::Overflow => RoutePublicationRuntimeError::ClockOverflow,
    })
}
