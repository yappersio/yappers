use std::{future::pending, sync::Arc};

use hub_core::manifest::derive_device_route_envelope_digest;
use hub_crypto::DeviceKeyBundle;
use hub_net::{IrohEndpoint, wait_for_endpoint_addr_change};
use hub_store::LocalIdentity;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::Instant,
};

use crate::HubApp;

use super::{
    MAX_ROUTE_PUBLICATION_ATTEMPTS, PreparedPublication, PublicationSource,
    ROUTE_PUBLICATION_DEBOUNCE, ROUTE_PUBLICATION_REFRESH_HORIZON_MS, RoutePublicationReport,
    RoutePublicationRuntimeError, RoutePublicationSnapshot, RoutePublicationTrigger,
    RuntimeCommand,
};

struct RuntimeInputs {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
}

struct PublishCompletion {
    source: PublicationSource,
    trigger: RoutePublicationTrigger,
    result: Result<RoutePublicationReport, RoutePublicationRuntimeError>,
}

/// A forced authority re-read asked for while a publication is in flight, or while its retry
/// still waits. It is taken only when a publication can start now, so the request survives the
/// current attempt and runs one more turn after it.
#[derive(Default)]
pub(super) struct RereadRequest {
    pending: bool,
}

impl RereadRequest {
    pub(super) fn request(&mut self) {
        self.pending = true;
    }

    pub(super) fn is_pending(&self) -> bool {
        self.pending
    }

    pub(super) fn take_ready(&mut self, can_publish: bool) -> bool {
        if self.pending && can_publish {
            self.pending = false;
            true
        } else {
            false
        }
    }
}

mod policy;
pub(super) use policy::{
    FailedAttempts, StartupReplyGate, consume_due, earliest_deadline, publication_due,
    publication_progressed, record_prepare_failure, refresh_deadline, retry_delay_ms,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    authority_wakes: watch::Receiver<u64>,
    snapshots: watch::Sender<Option<RoutePublicationSnapshot>>,
    startup_reply: oneshot::Sender<Result<RoutePublicationReport, RoutePublicationRuntimeError>>,
) -> JoinHandle<()> {
    tokio::spawn(run(
        RuntimeInputs {
            app,
            endpoint,
            identity,
            device,
        },
        command_rx,
        authority_wakes,
        snapshots,
        startup_reply,
    ))
}

async fn run(
    inputs: RuntimeInputs,
    mut commands: mpsc::Receiver<RuntimeCommand>,
    mut authority_wakes: watch::Receiver<u64>,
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
    let mut authority_wakes_open = true;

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
    let mut published = None::<PublicationSource>;
    // The source whose publication last announced an account change. A forced re-read of an
    // unchanged source still publishes, but it announces nothing.
    let mut announced = None::<PublicationSource>;
    // A forced authority re-read asked for while a publication was in flight or its retry still
    // waited: one more publication runs after that attempt, so the request is not lost.
    let mut reread = RereadRequest::default();
    let mut in_flight = None::<PublicationSource>;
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
                    let source = publication.source;
                    let route_generation = publication.route.unsigned.route_generation;
                    // Control/evidence revisions also advance while publication and sibling
                    // reconciliation make progress. Let that bounded turn finish;
                    // canceling it on every wake can starve publication forever.
                    // Completion still rechecks all three source witnesses, and
                    // the next attempt prepares the latest control image.
                    if in_flight.is_some_and(|current| current.0 != source.0) {
                        jobs.abort_all();
                        in_flight = None;
                    }
                    if failed.is_some_and(|failed| failed.source != source) {
                        failed = None;
                        publish_retry_deadline = None;
                    }
                    let due =
                        publication_due(in_flight, failed, publish_retry_deadline, Instant::now());
                    let forced_reread = reread.take_ready(due);
                    if published == Some(source) && !forced_reread {
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger,
                            report: RoutePublicationReport {
                                route_generation,
                                already_current: true,
                                ..RoutePublicationReport::default()
                            },
                            degraded: false,
                        }));
                    } else if due {
                        publish_retry_deadline = None;
                        in_flight = Some(source);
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
            changed = authority_wakes.changed(), if authority_wakes_open => match changed {
                Ok(()) => {
                    // A sibling put newer authority in the account record: read it even when this
                    // device's own route, control and evidence are unchanged. A publication
                    // already in flight keeps the request for one more turn.
                    reread.request();
                    pending_trigger = Some(RoutePublicationTrigger::AuthorityWake);
                }
                Err(_) => authority_wakes_open = false,
            },
            command = commands.recv() => match command {
                Some(RuntimeCommand::Wake) => {
                    pending_trigger = Some(RoutePublicationTrigger::RouteReconcile);
                }
                Some(RuntimeCommand::RereadAuthority) => {
                    reread.request();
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
                if in_flight != Some(completed.source) {
                    continue;
                }
                in_flight = None;
                match completed.result {
                    Ok(report) if report.authority_published => {
                        // A forced re-read of an unchanged source confirms the same authority
                        // again; nothing about the account changed, so it wakes no sync route.
                        if announces_account_change(
                            announced,
                            completed.source,
                            report.authority_changed,
                        ) {
                            inputs
                                .app
                                .notify_account_state_changed(inputs.identity.account_id());
                            announced = Some(completed.source);
                        }
                        published = Some(completed.source);
                        failed = None;
                        publish_retry_deadline = None;
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report,
                            degraded: false,
                        }));
                    }
                    Ok(report) if report.progressed => {
                        // A merged sibling authority changes the account even though this
                        // device's own source is the same; pages and grant replay alone do not.
                        if report.authority_changed && announced != Some(completed.source) {
                            inputs
                                .app
                                .notify_account_state_changed(inputs.identity.account_id());
                            announced = Some(completed.source);
                        }
                        published = None;
                        failed = None;
                        publish_retry_deadline = Some(Instant::now()
                            + std::time::Duration::from_millis(retry_delay_ms(1)));
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger, report, degraded: true,
                        }));
                    }
                    result @ (Ok(_) | Err(_)) => {
                        if let Err(error) = &result {
                            tracing::debug!(?error, "authority publication pass failed");
                        }
                        let count = failed.map_or(0, |failed| failed.count).saturating_add(1);
                        failed = Some(FailedAttempts {
                            source: completed.source,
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
                if reread.is_pending() {
                    pending_trigger = Some(RoutePublicationTrigger::AuthorityWake);
                }
            }
        }
    }
}

/// Whether a completed publication has account news for the UI and account sync: its source
/// differs from the last announced one, or a sibling's authority was merged into this account.
pub(super) fn announces_account_change(
    announced: Option<PublicationSource>,
    source: PublicationSource,
    authority_changed: bool,
) -> bool {
    authority_changed || announced != Some(source)
}

async fn optional_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => pending::<()>().await,
    }
}

async fn prepare_publication(
    inputs: &RuntimeInputs,
) -> Result<PreparedPublication, RoutePublicationRuntimeError> {
    #[cfg(test)]
    if crate::route_publication_runtime::test_hooks::take_failure(inputs.identity.account_id()) {
        return Err(RoutePublicationRuntimeError::LocalHubCard(
            crate::LocalHubCardError::LocalRouteUnavailable,
        ));
    }
    let now_ms = system_now_ms()?;
    let minimum_selection_expires_at_ms = now_ms
        .checked_add(ROUTE_PUBLICATION_REFRESH_HORIZON_MS)
        .ok_or(RoutePublicationRuntimeError::ClockOverflow)?;
    let app = Arc::clone(&inputs.app);
    let endpoint = inputs.endpoint.clone();
    let identity = inputs.identity;
    let device = Arc::clone(&inputs.device);
    tokio::task::spawn_blocking(move || {
        let prepared = app.prepare_local_hub_card_for_active_device_through(
            identity,
            &endpoint,
            &device,
            now_ms,
            minimum_selection_expires_at_ms,
        )?;
        let route = prepared
            .card()
            .unsigned
            .route
            .clone()
            .ok_or(crate::LocalHubCardError::LocalRouteUnavailable)?;
        let digest = derive_device_route_envelope_digest(&route)?;
        let revision = app
            .store()
            .mailbox()
            .own_control_revision(identity.account_id())
            .map_err(|error| crate::LocalHubCardError::Publication(Box::new(error.into())))?;
        Ok(PreparedPublication {
            prepared,
            route,
            source: (
                digest,
                revision,
                app.store()
                    .account_views()
                    .evidence_revision(identity.account_id())
                    .map_err(crate::LocalHubCardError::from)?,
            ),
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
    jobs.spawn(async move {
        let result =
            publish_authority(&app, &endpoint, identity, &device, &prepared, attempt).await;
        PublishCompletion {
            source: prepared.source,
            trigger,
            result,
        }
    });
}

async fn publish_authority(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    prepared: &PreparedPublication,
    attempt: u8,
) -> Result<RoutePublicationReport, RoutePublicationRuntimeError> {
    let report = app
        .publish_prepared_authority(
            identity,
            endpoint,
            device,
            &prepared.prepared,
            system_now_ms()?,
        )
        .await?;
    if !report.complete() {
        // Without this a pass that only waits (for a store, a sibling's control state) is silent.
        tracing::debug!(
            attempt,
            stores = report.stores,
            published = report.published,
            recovered = report.recovered,
            pages = report.pages,
            control_progress = report.control_progress,
            authority_changed = report.authority_changed,
            owner_sync_needed = report.owner_sync_needed,
            union_pending = report.union_pending,
            stopped = report.stopped.len(),
            "authority publication pass is incomplete"
        );
    }
    if report.authority_changed {
        return Ok(RoutePublicationReport {
            route_generation: prepared.route.unsigned.route_generation,
            authority_changed: true,
            progressed: true,
            attempts: attempt,
            ..Default::default()
        });
    }
    require_current_digest(app, identity, prepared.source)?;
    Ok(RoutePublicationReport {
        route_generation: prepared.route.unsigned.route_generation,
        authority_published: report.complete(),
        progressed: publication_progressed(&report),
        attempts: attempt,
        ..RoutePublicationReport::default()
    })
}

fn require_current_digest(
    app: &HubApp,
    identity: LocalIdentity,
    expected: PublicationSource,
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
    let revision = app
        .store()
        .mailbox()
        .own_control_revision(identity.account_id())
        .map_err(|error| crate::LocalHubCardError::Publication(Box::new(error.into())))?;
    if derive_device_route_envelope_digest(selected.route())? != expected.0
        || revision != expected.1
        || app
            .store()
            .account_views()
            .evidence_revision(identity.account_id())
            .map_err(crate::LocalHubCardError::from)?
            != expected.2
    {
        return Err(RoutePublicationRuntimeError::Superseded);
    }
    Ok(())
}

fn system_now_ms() -> Result<u64, RoutePublicationRuntimeError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|ClockError::Overflow| RoutePublicationRuntimeError::ClockOverflow)
}
