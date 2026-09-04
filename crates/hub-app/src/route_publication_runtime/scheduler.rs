use std::{
    collections::{BTreeMap, BTreeSet},
    future::pending,
    sync::Arc,
    time::SystemTime,
};

use hub_core::{
    ids::AccountId,
    manifest::{DeviceRouteEnvelope, derive_device_route_envelope_digest},
    wire::ContactState,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::{
    IrohEndpoint, endpoint_addr_from_device_route, endpoint_addr_from_hints,
    wait_for_endpoint_addr_change,
};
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
    RoutePublicationStartupTargets, RoutePublicationTrigger, RuntimeCommand, StableTargetSelector,
    TargetScope,
};

struct RuntimeInputs {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    mailbox: DefaultMailboxRoute,
    sessions: RoomLiveSessionHandle,
    startup_targets: RoutePublicationStartupTargets,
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
    result: Result<CarrierRunResult, RoutePublicationRuntimeError>,
}

struct CarrierRunResult {
    report: RoutePublicationReport,
    resolver_terminal: Option<AcceptedContactResolverTerminal>,
}

struct AcceptedContactResolverTerminal {
    proof: hub_store::PreparedAcceptedContactRouteAuthority,
    outcome: hub_store::AcceptedContactExactRouteOutcome,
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

    pub(super) fn observe_enqueued(
        &mut self,
        trigger: RoutePublicationTrigger,
        selected: &[LogicalWorkKey],
        route_generation: u64,
    ) {
        if !startup_enqueued_local_resolver(trigger, selected) {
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
    sessions: RoomLiveSessionHandle,
    startup_targets: RoutePublicationStartupTargets,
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
            startup_targets,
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
    let startup = match prepare_cycle(&inputs, Some(&inputs.startup_targets)).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = startup_reply.send(Err(error));
            return;
        }
    };
    let mut startup_reply = StartupReplyGate::new(startup_reply);

    let mut jobs = JoinSet::<CarrierCompletion>::new();
    let mut observed_addr = inputs.endpoint.addr();
    let mut interval = tokio::time::interval_at(
        Instant::now() + inputs.config.interval,
        inputs.config.interval,
    );
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut debounce_deadline = None;
    let mut prepare_retry_deadline = None;
    let mut pending_trigger = Some(RoutePublicationTrigger::Startup);
    let mut prepared_pending = Some(startup);
    let mut terminal = BTreeSet::<LogicalWorkKey>::new();
    let mut resolver_terminals = BTreeMap::<LogicalWorkKey, AcceptedContactResolverTerminal>::new();
    let mut in_flight = BTreeSet::<LogicalWorkKey>::new();
    let mut attempts = BTreeMap::<LogicalWorkKey, u8>::new();
    let mut retry_after = BTreeMap::<LogicalWorkKey, Instant>::new();
    let mut prepare_failures = 0_u8;
    let mut cursor = 0_usize;
    let mut current_digest = None;
    let mut epoch = 0_u64;
    let mut latest_work = Vec::<LogicalWorkKey>::new();

    loop {
        if let Some(trigger) = pending_trigger.take() {
            let cycle = match prepared_pending.take() {
                Some(cycle) => Ok(cycle),
                None => prepare_cycle(&inputs, None).await,
            };
            match cycle {
                Ok(cycle) => {
                    prepare_failures = 0;
                    prepare_retry_deadline = None;
                    let digest = cycle.publication.digest;
                    if current_digest != Some(digest) {
                        epoch = epoch.wrapping_add(1);
                        current_digest = Some(digest);
                        jobs.abort_all();
                        in_flight.clear();
                        terminal.retain(|key| key.inner_route_digest == digest);
                        resolver_terminals.retain(|key, _| key.inner_route_digest == digest);
                        attempts.retain(|key, _| key.inner_route_digest == digest);
                        retry_after.retain(|key, _| key.inner_route_digest == digest);
                    }
                    let current_keys = cycle.work.iter().copied().collect::<BTreeSet<_>>();
                    terminal.retain(|key| current_keys.contains(key));
                    resolver_terminals.retain(|key, _| current_keys.contains(key));
                    attempts.retain(|key, _| current_keys.contains(key));
                    retry_after.retain(|key, _| current_keys.contains(key));
                    latest_work = cycle.work;
                    let resolver_now_ms = system_now_ms().ok();
                    prune_stale_resolver_terminal_entries(
                        &mut terminal,
                        &mut resolver_terminals,
                        |proof| {
                            resolver_now_ms.is_some_and(|now_ms| {
                                resolver_terminal_is_current(&inputs.app, proof, now_ms)
                            })
                        },
                    );
                    let now = Instant::now();
                    let eligible_work = latest_work
                        .iter()
                        .copied()
                        .filter(|key| retry_after.get(key).is_none_or(|due| *due <= now))
                        .collect::<Vec<_>>();
                    let mut selected = select_due_work(
                        &eligible_work,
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
                        selected.truncate(MAX_ROUTE_PUBLICATION_CONCURRENCY - jobs.len());
                        let route_generation = cycle.publication.route.unsigned.route_generation;
                        for key in &selected {
                            retry_after.remove(key);
                        }
                        in_flight.extend(selected.iter().copied());
                        let enqueued = selected.clone();
                        spawn_carriers(
                            &mut jobs,
                            &inputs,
                            cycle.publication,
                            trigger,
                            epoch,
                            selected,
                            &attempts,
                        );
                        startup_reply.observe_enqueued(trigger, &enqueued, route_generation);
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
            _ = optional_deadline(earliest_retry_deadline(prepare_retry_deadline, &retry_after)) => {
                if prepare_retry_deadline.is_some_and(|deadline| deadline <= Instant::now()) {
                    prepare_retry_deadline = None;
                }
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
                    Ok(run) => {
                        let terminal_current = match run.resolver_terminal.as_ref() {
                            Some(proof) => system_now_ms().is_ok_and(|now_ms| {
                                resolver_terminal_is_current(&inputs.app, proof, now_ms)
                            }),
                            None => true,
                        };
                        if !terminal_current {
                            for key in completed.keys {
                                let count = attempts.entry(key).or_default();
                                *count = count.saturating_add(1);
                                if *count < MAX_ROUTE_PUBLICATION_ATTEMPTS {
                                    retry_after.insert(
                                        key,
                                        Instant::now()
                                            + std::time::Duration::from_millis(retry_delay_ms(*count)),
                                    );
                                }
                            }
                            snapshots.send_replace(Some(RoutePublicationSnapshot {
                                trigger: completed.trigger,
                                report: RoutePublicationReport {
                                    attempts: attempts.values().copied().max().unwrap_or_default(),
                                    ..RoutePublicationReport::default()
                                },
                                degraded: true,
                            }));
                            continue;
                        }
                        for key in completed.keys {
                            if let Some(proof) = run.resolver_terminal.as_ref() {
                                resolver_terminals.insert(key, AcceptedContactResolverTerminal {
                                    proof: proof.proof.clone(),
                                    outcome: proof.outcome.clone(),
                                });
                            }
                            terminal.insert(key);
                            attempts.remove(&key);
                            retry_after.remove(&key);
                        }
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report: run.report,
                            degraded: false,
                        }));
                        if has_due_work_now(
                            &latest_work,
                            &terminal,
                            &in_flight,
                            &attempts,
                            &retry_after,
                            Instant::now(),
                        ) {
                            pending_trigger = Some(RoutePublicationTrigger::AuthorityWake);
                        }
                    }
                    Err(_) => {
                        for key in completed.keys {
                            let count = attempts.entry(key).or_default();
                            *count = count.saturating_add(1);
                            if *count < MAX_ROUTE_PUBLICATION_ATTEMPTS {
                                retry_after.insert(
                                    key,
                                    Instant::now()
                                        + std::time::Duration::from_millis(retry_delay_ms(*count)),
                                );
                            } else {
                                retry_after.remove(&key);
                            }
                        }
                        snapshots.send_replace(Some(RoutePublicationSnapshot {
                            trigger: completed.trigger,
                            report: RoutePublicationReport {
                                attempts: attempts.values().copied().max().unwrap_or_default(),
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

pub(super) fn earliest_retry_deadline(
    prepare: Option<Instant>,
    retry_after: &BTreeMap<LogicalWorkKey, Instant>,
) -> Option<Instant> {
    prepare
        .into_iter()
        .chain(retry_after.values().copied())
        .min()
}

async fn prepare_cycle(
    inputs: &RuntimeInputs,
    startup_targets: Option<&RoutePublicationStartupTargets>,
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
    let startup_targets = startup_targets.cloned();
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
        let work = derive_work(&app, identity, digest, startup_targets.as_ref())?;
        Ok(PreparedCycle { publication, work })
    })
    .await
    .map_err(|_| RoutePublicationRuntimeError::BlockingTask)?
}

pub(super) fn startup_enqueued_local_resolver(
    trigger: RoutePublicationTrigger,
    selected: &[LogicalWorkKey],
) -> bool {
    trigger == RoutePublicationTrigger::Startup
        && selected.iter().any(|key| {
            key.carrier_kind == CarrierKind::MailboxResolver
                && matches!(key.target_scope, TargetScope::Local(_))
        })
}

pub(super) fn derive_work(
    app: &HubApp,
    identity: LocalIdentity,
    digest: hub_core::ids::DeviceRouteEnvelopeDigest,
    startup_targets: Option<&RoutePublicationStartupTargets>,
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
    let accepted_accounts = accepted_accounts_for_work(app, identity, startup_targets)?;
    for peer_account in accepted_accounts {
        let Some(peer) = app
            .store()
            .hub_cards()
            .current(peer_account)
            .map_err(|_| RoutePublicationRuntimeError::TargetPeerCardLoad)?
        else {
            continue;
        };
        for device in peer.manifest().id_body.active_devices.as_slice() {
            let selector = StableTargetSelector {
                account_id: peer_account,
                device_id: device.device_id,
                device_generation: device.device_generation,
            };
            let carrier_kind = accepted_contact_carrier(peer.device_routes(), selector);
            work.insert(LogicalWorkKey {
                inner_route_digest: digest,
                carrier_kind,
                target_scope: TargetScope::Contact(peer_account),
                stable_target_selector: selector,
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

pub(super) fn accepted_accounts_for_work(
    app: &HubApp,
    identity: LocalIdentity,
    startup_targets: Option<&RoutePublicationStartupTargets>,
) -> Result<Vec<AccountId>, RoutePublicationRuntimeError> {
    match startup_targets {
        Some(targets) if targets.local_account_id() == identity.account_id() => {
            Ok(targets.accepted_accounts().to_vec())
        }
        Some(_) => return Err(RoutePublicationRuntimeError::TargetDerivation),
        None => Ok(app
            .rebuild_account_view(identity.account_id())
            .map_err(|error| RoutePublicationRuntimeError::target_checkpoint_rebuild(&error))?
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()),
    }
}

pub(super) fn accepted_contact_carrier(
    routes: &[DeviceRouteEnvelope],
    selector: StableTargetSelector,
) -> CarrierKind {
    if routes.iter().any(|route| {
        route.unsigned.account_id == selector.account_id
            && route.unsigned.device_id == selector.device_id
            && route.unsigned.device_generation == selector.device_generation
    }) {
        CarrierKind::AcceptedContactManifestRefresh
    } else {
        CarrierKind::AcceptedContactResolver
    }
}

fn resolver_terminal_is_current(
    app: &HubApp,
    terminal: &AcceptedContactResolverTerminal,
    observed_now_ms: u64,
) -> bool {
    let Ok(selected) = app
        .store()
        .revalidate_accepted_contact_route_authority(&terminal.proof, observed_now_ms)
    else {
        return false;
    };
    resolver_terminal_relation_is_current(
        &terminal.outcome,
        terminal.proof.route().unsigned.route_generation,
        selected.unsigned.route_generation,
        selected == *terminal.proof.route(),
    )
}

pub(super) fn resolver_terminal_relation_is_current(
    outcome: &hub_store::AcceptedContactExactRouteOutcome,
    proof_route_generation: u64,
    selected_route_generation: u64,
    selected_matches_proof: bool,
) -> bool {
    match outcome {
        hub_store::AcceptedContactExactRouteOutcome::Applied(
            hub_store::DeviceRouteInstallOutcome::Inserted
            | hub_store::DeviceRouteInstallOutcome::Updated
            | hub_store::DeviceRouteInstallOutcome::AlreadyCurrent,
        ) => selected_matches_proof && selected_route_generation == proof_route_generation,
        hub_store::AcceptedContactExactRouteOutcome::RetainedHigher {
            response_generation,
            retained_generation,
        } => {
            *retained_generation > *response_generation
                && selected_route_generation == *retained_generation
                && proof_route_generation == *retained_generation
                && selected_matches_proof
        }
        hub_store::AcceptedContactExactRouteOutcome::Applied(
            hub_store::DeviceRouteInstallOutcome::Expired
            | hub_store::DeviceRouteInstallOutcome::Conflicted,
        ) => false,
    }
}

pub(super) fn prune_stale_resolver_terminal_entries<T>(
    terminal: &mut BTreeSet<LogicalWorkKey>,
    resolver_terminals: &mut BTreeMap<LogicalWorkKey, T>,
    mut is_current: impl FnMut(&T) -> bool,
) {
    let stale = resolver_terminals
        .iter()
        .filter_map(|(key, proof)| (!is_current(proof)).then_some(*key))
        .collect::<Vec<_>>();
    for key in stale {
        resolver_terminals.remove(&key);
        terminal.remove(&key);
    }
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

pub(super) fn has_due_work_now(
    work: &[LogicalWorkKey],
    terminal: &BTreeSet<LogicalWorkKey>,
    in_flight: &BTreeSet<LogicalWorkKey>,
    attempts: &BTreeMap<LogicalWorkKey, u8>,
    retry_after: &BTreeMap<LogicalWorkKey, Instant>,
    now: Instant,
) -> bool {
    work.iter().any(|key| {
        retry_after.get(key).is_none_or(|due| *due <= now)
            && !terminal.contains(key)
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
    for key in keys {
        let app = Arc::clone(&inputs.app);
        let endpoint = inputs.endpoint.clone();
        let identity = inputs.identity;
        let device = Arc::clone(&inputs.device);
        let mailbox = inputs.mailbox.clone();
        let sessions = inputs.sessions.clone();
        let prepared = prepared.clone();
        let attempt = attempts
            .get(&key)
            .copied()
            .unwrap_or_default()
            .saturating_add(1);
        jobs.spawn(async move {
            let digest = prepared.digest;
            let result = run_carrier(
                &app, &endpoint, identity, &device, &mailbox, &sessions, &prepared, key, attempt,
            )
            .await;
            CarrierCompletion {
                epoch,
                digest,
                trigger,
                keys: vec![key],
                result,
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_carrier(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    mailbox: &DefaultMailboxRoute,
    sessions: &RoomLiveSessionHandle,
    prepared: &PreparedPublication,
    key: LogicalWorkKey,
    attempt: u8,
) -> Result<CarrierRunResult, RoutePublicationRuntimeError> {
    let mut report = RoutePublicationReport {
        route_generation: prepared.route.unsigned.route_generation,
        attempts: attempt,
        ..RoutePublicationReport::default()
    };
    let mut resolver_terminal = None;
    match key.carrier_kind {
        CarrierKind::MailboxResolver => {
            app.publish_local_hub_card_for_active_device(
                identity,
                endpoint,
                device,
                mailbox,
                &prepared.prepared,
                system_now_ms()?,
            )
            .await?;
            report.resolver_accepted = true;
        }
        CarrierKind::AcceptedContactManifestRefresh => {
            refresh_accepted_contact_target(app, endpoint, identity, device, key).await?;
        }
        CarrierKind::AcceptedContactResolver => {
            resolver_terminal =
                Some(refresh_accepted_contact_resolver(app, endpoint, identity, key).await?);
            report.resolver_accepted = true;
        }
        CarrierKind::RoomProviderHint => {
            let TargetScope::Room(room_id) = key.target_scope else {
                return Err(RoutePublicationRuntimeError::TargetDerivation);
            };
            sessions
                .renew_provider_hints_for_room(room_id)
                .await
                .map_err(|_| RoutePublicationRuntimeError::RoomLive)?;
            report.provider_hint_wake_accepted = true;
        }
    }
    require_current_digest(app, identity, prepared.digest)?;
    Ok(CarrierRunResult {
        report,
        resolver_terminal,
    })
}

async fn refresh_accepted_contact_target(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: &DeviceKeyBundle,
    key: LogicalWorkKey,
) -> Result<(), RoutePublicationRuntimeError> {
    let peer_account = contact_account(key)?;
    require_accepted_contact(app, identity.account_id(), peer_account)?;
    let peer = app
        .store()
        .hub_cards()
        .current(peer_account)
        .map_err(|_| RoutePublicationRuntimeError::TargetDerivation)?
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)?;
    let entry = peer
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == key.stable_target_selector.device_id
                && entry.device_generation == key.stable_target_selector.device_generation
        })
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)?;
    let route = peer.device_routes().iter().find(|route| {
        route.unsigned.account_id == peer_account
            && route.unsigned.device_id == entry.device_id
            && route.unsigned.device_generation == entry.device_generation
    });
    let destination = endpoint_addr_from_device_route(entry.iroh_endpoint_id, route)?;
    let mut entropy = OsEntropy;
    app.manifest_refresh()
        .refresh_accepted_contact_for_publication(
            endpoint,
            destination,
            identity.account_id(),
            device,
            peer_account,
            entry.device_id,
            entry.device_generation,
            key.inner_route_digest,
            &mut entropy,
        )
        .await?;
    Ok(())
}

async fn refresh_accepted_contact_resolver(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    key: LogicalWorkKey,
) -> Result<AcceptedContactResolverTerminal, RoutePublicationRuntimeError> {
    let peer_account = contact_account(key)?;
    require_accepted_contact(app, identity.account_id(), peer_account)?;
    let peer = app
        .store()
        .hub_cards()
        .current(peer_account)
        .map_err(|_| RoutePublicationRuntimeError::TargetDerivation)?
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)?;
    let card = peer
        .cards()
        .iter()
        .find(|card| {
            card.unsigned.signer_device_id == key.stable_target_selector.device_id
                && card.unsigned.signer_device_generation
                    == key.stable_target_selector.device_generation
        })
        .or_else(|| peer.cards().first())
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)?;
    let destination = endpoint_addr_from_hints(
        card.unsigned.mailbox_service_endpoint_id,
        &card.unsigned.mailbox_service_direct_addresses,
        &card.unsigned.mailbox_service_relay_urls,
    )?;
    let observed_now_ms = system_now_ms()?;
    let local_authority = app
        .current_manifest_authority(identity.account_id())?
        .governance()
        .authority_snapshot()?;
    let (local_route, local_route_token) = app.store().device_routes().selected_with_token(
        &local_authority,
        hub_store::DeviceRouteSelector {
            account_id: identity.account_id(),
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
        },
        identity.iroh_endpoint_id(),
        observed_now_ms,
    )?;
    if derive_device_route_envelope_digest(&local_route)? != key.inner_route_digest {
        return Err(RoutePublicationRuntimeError::Superseded);
    }
    let resolved = crate::friend_code_resolution::refresh_accepted_contact_from_resolver(
        app,
        endpoint,
        destination,
        identity.account_id(),
        peer_account,
        card.unsigned.friend_submission_secret,
        key.stable_target_selector.device_id,
        key.stable_target_selector.device_generation,
        observed_now_ms,
        &local_authority,
        &local_route_token,
        identity.iroh_endpoint_id(),
    )
    .await
    .map_err(|_| RoutePublicationRuntimeError::AcceptedContactResolver)?;
    let (adopted, proof, exact_selector_current) = resolved.into_parts();
    if !exact_selector_current || adopted.adoption().peer_account() != peer_account {
        return Err(RoutePublicationRuntimeError::AcceptedContactResolver);
    }
    Ok(AcceptedContactResolverTerminal {
        proof: proof.ok_or(RoutePublicationRuntimeError::AcceptedContactResolver)?,
        outcome: adopted.exact_route_outcome().clone(),
    })
}

fn contact_account(
    key: LogicalWorkKey,
) -> Result<hub_core::ids::AccountId, RoutePublicationRuntimeError> {
    let TargetScope::Contact(peer_account) = key.target_scope else {
        return Err(RoutePublicationRuntimeError::TargetDerivation);
    };
    if peer_account != key.stable_target_selector.account_id {
        return Err(RoutePublicationRuntimeError::TargetDerivation);
    }
    Ok(peer_account)
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    peer_account: hub_core::ids::AccountId,
) -> Result<(), RoutePublicationRuntimeError> {
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)
        .map_err(|_| RoutePublicationRuntimeError::TargetDerivation)?
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)?;
    checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .filter(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[*index].state == ContactState::ACCEPTED
        })
        .map(|_| ())
        .ok_or(RoutePublicationRuntimeError::TargetDerivation)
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
