use std::{
    collections::{BTreeMap, BTreeSet},
    future::pending,
    sync::Arc,
    time::SystemTime,
};

use hub_core::{manifest::derive_device_route_envelope_digest, wire::ContactState};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{IrohEndpoint, wait_for_endpoint_addr_change};
use hub_store::LocalIdentity;
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::{Instant, MissedTickBehavior},
};

use crate::{
    DefaultMailboxRoute, HubApp, room_live_delivery_runtime::current_room_ids,
    room_live_session_runtime::RoomLiveSessionHandle,
};

use super::{
    CarrierKind, LogicalWorkKey, MAX_ROUTE_PUBLICATION_ATTEMPTS, MAX_ROUTE_PUBLICATION_CONCURRENCY,
    MAX_ROUTE_PUBLICATION_TARGETS_PER_SWEEP, PreparedPublication, RoutePublicationReport,
    RoutePublicationRuntimeConfig, RoutePublicationRuntimeError, RoutePublicationSnapshot,
    RoutePublicationTrigger, RuntimeCommand, StableTargetSelector, TargetScope,
};

struct RuntimeInputs {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    mailbox: DefaultMailboxRoute,
    sessions: RoomLiveSessionHandle,
    config: RoutePublicationRuntimeConfig,
}

struct PreparedCycle {
    publication: PreparedPublication,
    work: Vec<LogicalWorkKey>,
}

struct CarrierCompletion {
    epoch: u64,
    digest: hub_core::ids::DeviceRouteEnvelopeDigest,
    trigger: RoutePublicationTrigger,
    keys: Vec<LogicalWorkKey>,
    result: Result<RoutePublicationReport, RoutePublicationRuntimeError>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_runtime(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    mailbox: DefaultMailboxRoute,
    sessions: RoomLiveSessionHandle,
    config: RoutePublicationRuntimeConfig,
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
            sessions,
            config,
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
    let startup = match prepare_cycle(&inputs).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = startup_reply.send(Err(error));
            return;
        }
    };
    let _ = startup_reply.send(Ok(RoutePublicationReport {
        route_generation: startup.publication.route.unsigned.route_generation,
        attempts: 1,
        ..RoutePublicationReport::default()
    }));

    let mut jobs = JoinSet::<CarrierCompletion>::new();
    let mut observed_addr = inputs.endpoint.addr();
    let mut interval = tokio::time::interval_at(
        Instant::now() + inputs.config.interval,
        inputs.config.interval,
    );
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut debounce_deadline = None;
    let mut retry_deadline = None;
    let mut pending_trigger = Some(RoutePublicationTrigger::Startup);
    let mut prepared_pending = Some(startup);
    let mut terminal = BTreeSet::<LogicalWorkKey>::new();
    let mut in_flight = BTreeSet::<LogicalWorkKey>::new();
    let mut attempts = BTreeMap::<LogicalWorkKey, u8>::new();
    let mut prepare_failures = 0_u8;
    let mut cursor = 0_usize;
    let mut current_digest = None;
    let mut epoch = 0_u64;
    let mut latest_work = Vec::<LogicalWorkKey>::new();

    loop {
        if let Some(trigger) = pending_trigger.take() {
            let cycle = match prepared_pending.take() {
                Some(cycle) => Ok(cycle),
                None => prepare_cycle(&inputs).await,
            };
            match cycle {
                Ok(cycle) => {
                    prepare_failures = 0;
                    retry_deadline = None;
                    let digest = cycle.publication.digest;
                    if current_digest != Some(digest) {
                        epoch = epoch.wrapping_add(1);
                        current_digest = Some(digest);
                        jobs.abort_all();
                        in_flight.clear();
                        terminal.retain(|key| key.inner_route_digest == digest);
                        attempts.retain(|key, _| key.inner_route_digest == digest);
                    }
                    let current_keys = cycle.work.iter().copied().collect::<BTreeSet<_>>();
                    terminal.retain(|key| current_keys.contains(key));
                    attempts.retain(|key, _| current_keys.contains(key));
                    latest_work = cycle.work;
                    let selected = select_due_work(
                        &latest_work,
                        &terminal,
                        &in_flight,
                        &attempts,
                        &mut cursor,
                    );
                    if selected.is_empty() {
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger,
                            report: RoutePublicationReport {
                                route_generation: cycle.publication.route.unsigned.route_generation,
                                already_current: true,
                                ..RoutePublicationReport::default()
                            },
                            degraded: false,
                        }));
                    } else if jobs.len() < MAX_ROUTE_PUBLICATION_CONCURRENCY {
                        in_flight.extend(selected.iter().copied());
                        spawn_carriers(
                            &mut jobs,
                            &inputs,
                            cycle.publication,
                            trigger,
                            epoch,
                            selected,
                            &attempts,
                        );
                    } else {
                        pending_trigger = Some(trigger);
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
                        retry_deadline = Some(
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
                debounce_deadline = Some(Instant::now() + inputs.config.debounce);
            }
            _ = optional_deadline(debounce_deadline) => {
                debounce_deadline = None;
                prepare_failures = 0;
                pending_trigger = Some(RoutePublicationTrigger::EndpointAddressChanged);
            }
            _ = interval.tick() => {
                pending_trigger = Some(RoutePublicationTrigger::Horizon);
            }
            _ = optional_deadline(retry_deadline) => {
                retry_deadline = None;
                pending_trigger = Some(RoutePublicationTrigger::Retry);
            }
            completed = jobs.join_next(), if !jobs.is_empty() => {
                let Some(completed) = completed else { continue; };
                let Ok(completed) = completed else { continue; };
                for key in &completed.keys {
                    in_flight.remove(key);
                }
                if completed.epoch != epoch || current_digest != Some(completed.digest) {
                    continue;
                }
                match completed.result {
                    Ok(report) => {
                        for key in completed.keys {
                            terminal.insert(key);
                            attempts.remove(&key);
                        }
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report,
                            degraded: false,
                        }));
                        if has_due_work(&latest_work, &terminal, &in_flight, &attempts) {
                            pending_trigger = Some(RoutePublicationTrigger::AuthorityWake);
                        }
                    }
                    Err(_) => {
                        let mut retryable = false;
                        for key in completed.keys {
                            let count = attempts.entry(key).or_default();
                            *count = count.saturating_add(1);
                            retryable |= *count < MAX_ROUTE_PUBLICATION_ATTEMPTS;
                        }
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report: RoutePublicationReport {
                                attempts: attempts.values().copied().max().unwrap_or_default(),
                                ..RoutePublicationReport::default()
                            },
                            degraded: true,
                        }));
                        if retryable {
                            let attempt = attempts.values().copied().min().unwrap_or(1);
                            retry_deadline = Some(
                                Instant::now()
                                    + std::time::Duration::from_millis(retry_delay_ms(attempt)),
                            );
                        }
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

async fn prepare_cycle(
    inputs: &RuntimeInputs,
) -> Result<PreparedCycle, RoutePublicationRuntimeError> {
    let now_ms = system_now_ms()?;
    let minimum_selection_expires_at_ms = now_ms
        .checked_add(inputs.config.refresh_horizon_ms)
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
        let publication = PreparedPublication {
            prepared,
            route,
            digest,
        };
        let work = derive_work(&app, identity, digest)?;
        Ok(PreparedCycle { publication, work })
    })
    .await
    .map_err(|_| RoutePublicationRuntimeError::BlockingTask)?
}

fn derive_work(
    app: &HubApp,
    identity: LocalIdentity,
    digest: hub_core::ids::DeviceRouteEnvelopeDigest,
) -> Result<Vec<LogicalWorkKey>, RoutePublicationRuntimeError> {
    let local_selector = StableTargetSelector {
        account_id: identity.account_id(),
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
    };
    let mut work = BTreeSet::from([LogicalWorkKey {
        inner_route_digest: digest,
        carrier_kind: CarrierKind::MailboxResolver,
        target_scope: TargetScope::Local(identity.account_id()),
        stable_target_selector: local_selector,
    }]);
    let authority = app.current_manifest_authority(identity.account_id())?;
    for device in authority.manifest().id_body.active_devices.as_slice() {
        if device.device_id == identity.device_id()
            && device.device_generation == identity.device_generation()
        {
            continue;
        }
        work.insert(LogicalWorkKey {
            inner_route_digest: digest,
            carrier_kind: CarrierKind::SameAccountManifestRefresh,
            target_scope: TargetScope::SameAccount(identity.account_id()),
            stable_target_selector: StableTargetSelector {
                account_id: identity.account_id(),
                device_id: device.device_id,
                device_generation: device.device_generation,
            },
        });
    }
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(identity.account_id())
        .map_err(|_| RoutePublicationRuntimeError::TargetDerivation)?
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)?;
    for contact in checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == ContactState::ACCEPTED)
    {
        let Some(peer) = app
            .store()
            .hub_cards()
            .current(contact.peer_account)
            .map_err(|_| RoutePublicationRuntimeError::TargetDerivation)?
        else {
            continue;
        };
        for device in peer.manifest().id_body.active_devices.as_slice() {
            work.insert(LogicalWorkKey {
                inner_route_digest: digest,
                carrier_kind: CarrierKind::AcceptedContactResolver,
                target_scope: TargetScope::Contact(contact.peer_account),
                stable_target_selector: StableTargetSelector {
                    account_id: contact.peer_account,
                    device_id: device.device_id,
                    device_generation: device.device_generation,
                },
            });
        }
    }
    for room_id in current_room_ids(app, identity) {
        work.insert(LogicalWorkKey {
            inner_route_digest: digest,
            carrier_kind: CarrierKind::RoomProviderHint,
            target_scope: TargetScope::Room(room_id),
            stable_target_selector: local_selector,
        });
    }
    Ok(work.into_iter().collect())
}

pub(super) fn select_due_work(
    work: &[LogicalWorkKey],
    terminal: &BTreeSet<LogicalWorkKey>,
    in_flight: &BTreeSet<LogicalWorkKey>,
    attempts: &BTreeMap<LogicalWorkKey, u8>,
    cursor: &mut usize,
) -> Vec<LogicalWorkKey> {
    let due = work
        .iter()
        .copied()
        .filter(|key| {
            !terminal.contains(key)
                && !in_flight.contains(key)
                && attempts.get(key).copied().unwrap_or_default() < MAX_ROUTE_PUBLICATION_ATTEMPTS
        })
        .collect::<Vec<_>>();
    let indexes = round_robin_indices(due.len(), cursor, MAX_ROUTE_PUBLICATION_TARGETS_PER_SWEEP);
    indexes.into_iter().map(|index| due[index]).collect()
}

fn has_due_work(
    work: &[LogicalWorkKey],
    terminal: &BTreeSet<LogicalWorkKey>,
    in_flight: &BTreeSet<LogicalWorkKey>,
    attempts: &BTreeMap<LogicalWorkKey, u8>,
) -> bool {
    work.iter().any(|key| {
        !terminal.contains(key)
            && !in_flight.contains(key)
            && attempts.get(key).copied().unwrap_or_default() < MAX_ROUTE_PUBLICATION_ATTEMPTS
    })
}

fn spawn_carriers(
    jobs: &mut JoinSet<CarrierCompletion>,
    inputs: &RuntimeInputs,
    prepared: PreparedPublication,
    trigger: RoutePublicationTrigger,
    epoch: u64,
    keys: Vec<LogicalWorkKey>,
    attempts: &BTreeMap<LogicalWorkKey, u8>,
) {
    let app = Arc::clone(&inputs.app);
    let endpoint = inputs.endpoint.clone();
    let identity = inputs.identity;
    let device = Arc::clone(&inputs.device);
    let mailbox = inputs.mailbox.clone();
    let sessions = inputs.sessions.clone();
    let attempt = keys
        .iter()
        .filter_map(|key| attempts.get(key).copied())
        .max()
        .unwrap_or_default()
        .saturating_add(1);
    jobs.spawn(async move {
        let digest = prepared.digest;
        let route_generation = prepared.route.unsigned.route_generation;
        let resolver_needed = keys
            .iter()
            .any(|key| key.carrier_kind != CarrierKind::RoomProviderHint);
        let room_needed = keys
            .iter()
            .any(|key| key.carrier_kind == CarrierKind::RoomProviderHint);
        let result = async {
            if resolver_needed {
                app.publish_local_hub_card_for_active_device(
                    identity,
                    &endpoint,
                    &device,
                    &mailbox,
                    &prepared.prepared,
                    system_now_ms()?,
                )
                .await?;
                require_current_digest(&app, identity, digest)?;
            }
            if room_needed {
                sessions
                    .renew_provider_hints()
                    .await
                    .map_err(|_| RoutePublicationRuntimeError::RoomLive)?;
                require_current_digest(&app, identity, digest)?;
            }
            Ok(RoutePublicationReport {
                route_generation,
                resolver_accepted: resolver_needed,
                provider_hint_wake_accepted: room_needed,
                already_current: false,
                attempts: attempt,
            })
        }
        .await;
        CarrierCompletion {
            epoch,
            digest,
            trigger,
            keys,
            result,
        }
    });
}

fn require_current_digest(
    app: &HubApp,
    identity: LocalIdentity,
    expected: hub_core::ids::DeviceRouteEnvelopeDigest,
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
    let shift = u32::from(attempts.saturating_sub(1)).min(8);
    let nominal_ms = 1_000_u64.saturating_mul(1_u64 << shift).min(300_000);
    let spread = nominal_ms / 5;
    let jitter = u64::from(attempts).wrapping_mul(1_103_515_245) % (spread + 1);
    nominal_ms.saturating_sub(spread).saturating_add(jitter)
}

pub(super) fn record_prepare_failure(attempts: &mut u8) -> bool {
    *attempts = attempts.saturating_add(1);
    *attempts < MAX_ROUTE_PUBLICATION_ATTEMPTS
}

pub(super) fn round_robin_indices(total: usize, cursor: &mut usize, limit: usize) -> Vec<usize> {
    if total == 0 || limit == 0 {
        *cursor = 0;
        return Vec::new();
    }
    let start = *cursor % total;
    let count = total.min(limit);
    let selected = (0..count).map(|offset| (start + offset) % total).collect();
    *cursor = (start + count) % total;
    selected
}

#[cfg(test)]
pub(super) fn trusted_completion_is_current(
    current_digest: hub_core::ids::DeviceRouteEnvelopeDigest,
    completion_digest: hub_core::ids::DeviceRouteEnvelopeDigest,
    now_ms: u64,
    selection_expires_at_ms: u64,
    authorized: bool,
) -> bool {
    authorized && now_ms < selection_expires_at_ms && current_digest == completion_digest
}

fn system_now_ms() -> Result<u64, RoutePublicationRuntimeError> {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|_| RoutePublicationRuntimeError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| RoutePublicationRuntimeError::ClockOverflow)
}
