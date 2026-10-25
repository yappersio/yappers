//! Rebuild existing relay monitors only after a changed effective Space choice.
//!
//! R7-4: in privacy mode the plan also keeps hub-net's trusted relays current: the
//! relay choice it rebuilds (`hub_net::trust_relay_choice`), and the relays the account's
//! own other devices name in their signed routes ([`own_device_relays`],
//! `hub_net::trust_own_device_relays`), read at the start and again whenever the
//! account's routes change or its signed governance moves (a device added or revoked).
//! The governance check reads only the persisted frontier row, so the account projection
//! invalidations it rides on cost one row each.
use super::*;
use tokio_util::sync::CancellationToken;

/// R7-4: the relays the account's other active devices name in their own signed routes:
/// the account's signed manifest says which devices are its own, and only the routes
/// admitted under it and signed by those devices count, never a peer's claim. A device
/// without a fresh route names none.
pub(super) fn own_device_relays(app: &HubApp) -> BTreeSet<iroh::RelayUrl> {
    let mut relays = BTreeSet::new();
    let Ok(Some(identity)) = app.store().local_identity() else {
        return relays;
    };
    let Ok(authority) = app.current_manifest_authority(identity.account_id()) else {
        return relays;
    };
    let (Ok(snapshot), Ok(now)) = (authority.governance().authority_snapshot(), now_ms()) else {
        return relays;
    };
    for entry in authority.manifest().id_body.active_devices.as_slice() {
        if entry.device_id == identity.device_id()
            && entry.device_generation == identity.device_generation()
        {
            continue;
        }
        let selector = hub_store::DeviceRouteSelector {
            account_id: identity.account_id(),
            device_id: entry.device_id,
            device_generation: entry.device_generation,
        };
        if let Ok(selected) = app
            .store()
            .device_routes()
            .selected_for_dial(&snapshot, selector, now)
        {
            relays.extend(
                selected
                    .route()
                    .unsigned
                    .relay_urls
                    .as_slice()
                    .iter()
                    .filter_map(|url| url.as_str().parse::<iroh::RelayUrl>().ok()),
            );
        }
    }
    relays
}

/// Hands a privacy endpoint the relays of the account's own other devices.
fn trust_own_devices(app: &HubApp, endpoint: &IrohEndpoint, mode: EndpointMode) {
    if mode == EndpointMode::RelayOnly {
        hub_net::trust_own_device_relays(endpoint.id(), own_device_relays(app));
    }
}

/// The account's persisted governance frontier: a cheap token that moves with every
/// change of its signed manifest, never authority by itself.
fn own_governance_token(app: &HubApp) -> Option<Vec<hub_core::ids::GovernanceOpId>> {
    let identity = app.store().local_identity().ok()??;
    app.store()
        .governance()
        .persisted_frontier_token(identity.account_id())
        .ok()
}

pub(super) struct RelayRouteTasks {
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<Result<(), tokio::task::JoinError>>>,
}

impl RelayRouteTasks {
    pub(super) fn start(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        mode: EndpointMode,
        mut config: AccountNetworkRuntimeConfig,
    ) -> Option<Self> {
        config
            .relay_status
            .get_or_insert_with(RelayStatusPublisher::default);
        let monitors = start_relay_monitors(&endpoint, mode, &config)?;
        // Before any background dials a sibling.
        trust_own_devices(&app, &endpoint, mode);
        let wakes = crate::scoped_room::space_relay_wakes(&app);
        let invalidations = app.subscribe_state_invalidations();
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run(
            app,
            endpoint,
            mode,
            config,
            monitors,
            wakes,
            invalidations,
            cancel.clone(),
        ));
        Some(Self {
            cancel,
            task: Some(task),
        })
    }

    pub(super) async fn shutdown(mut self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        match self.task.take() {
            Some(task) => task.await?,
            None => Ok(()),
        }
    }
}

impl Drop for RelayRouteTasks {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

fn directory_keys(app: &HubApp) -> Option<Arc<hub_viewbase::SpaceDirectoryReduction>> {
    crate::scoped_room::local_space_directory(app).ok()
}
fn directory_changed(
    app: &HubApp,
    before: &Option<Arc<hub_viewbase::SpaceDirectoryReduction>>,
) -> bool {
    let after = directory_keys(app);
    let (Some(before), Some(after)) = (before, after) else {
        return true;
    };
    !Arc::ptr_eq(before, &after)
        && !before
            .entries()
            .iter()
            .map(|entry| {
                (
                    entry.room_id,
                    entry.membership_operation_id,
                    entry.joined_at_ms,
                )
            })
            .eq(after.entries().iter().map(|entry| {
                (
                    entry.room_id,
                    entry.membership_operation_id,
                    entry.joined_at_ms,
                )
            }))
}

#[allow(clippy::too_many_arguments)]
async fn run(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    mode: EndpointMode,
    mut config: AccountNetworkRuntimeConfig,
    initial: RelayMonitors,
    (mut pins, mut memberships): (
        tokio::sync::watch::Receiver<u64>,
        tokio::sync::watch::Receiver<u64>,
    ),
    mut invalidations: tokio::sync::broadcast::Receiver<crate::StateInvalidation>,
    cancel: CancellationToken,
) -> Result<(), tokio::task::JoinError> {
    let configured = config.relays.configured();
    let mut monitors = Some(initial);
    // A revoked sibling's relay leaves the trusted set as the manifest changes.
    let mut governance = own_governance_token(&app);
    let mut keys = None;
    let mut dirty = true;
    loop {
        if dirty {
            match crate::scoped_room::space_relay_choice(&app, &configured, mode) {
                Ok(next) => {
                    keys = directory_keys(&app);
                    if next != config.relays {
                        let managed = our_relays(&config);
                        let engaged = config
                            .relay_status
                            .as_ref()
                            .is_some_and(|status| status.current().last_resort);
                        if let Some(old) = monitors.take() {
                            old.shutdown().await?;
                        }
                        config.relays = next;
                        // R7-4: a privacy endpoint trusts the new choice's relays alone.
                        hub_net::trust_relay_choice(endpoint.id(), &config.relays);
                        config.start_on_last_resort = engaged;
                        let primary = match config.relays.configured() {
                            RelayChoice::Custom(custom) => custom.urls().to_vec(),
                            _ => config.relays.space_urls().to_vec(),
                        };
                        let incoming = if primary.is_empty() {
                            default_relay_map()
                        } else {
                            primary.into_iter().collect()
                        };
                        for relay in incoming.relays::<Vec<_>>() {
                            endpoint.insert_relay(relay.url.clone(), relay).await;
                        }
                        let last_resort = last_resort_relay_map();
                        for url in managed {
                            if !incoming.contains(&url) && !(engaged && last_resort.contains(&url))
                            {
                                endpoint.remove_relay(&url).await;
                            }
                        }
                        if matches!(config.relays, RelayChoice::Default) {
                            hub_net::avoid_dead_custom_relays(
                                endpoint.id(),
                                &[],
                                &default_relay_map(),
                            );
                        }
                        monitors = start_relay_monitors(&endpoint, mode, &config);
                    }
                }
                Err(error) => tracing::warn!(
                    ?error,
                    "Space relay selection unavailable; keeping the current choice"
                ),
            }
        }
        dirty = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            changed = pins.changed() => { if changed.is_err() { break; } true },
            changed = memberships.changed() => { if changed.is_err() { break; } true },
            event = invalidations.recv() => match event {
                Ok(event) => {
                    let scopes = event.scopes.as_slice();
                    let mut own_devices =
                        scopes.contains(&crate::StateInvalidationScope::NetworkRoutes);
                    if mode == EndpointMode::RelayOnly
                        && scopes.contains(&crate::StateInvalidationScope::AccountProjection)
                    {
                        let token = own_governance_token(&app);
                        own_devices |= token != governance;
                        governance = token;
                    }
                    if own_devices {
                        trust_own_devices(&app, &endpoint, mode);
                    }
                    scopes.contains(&crate::StateInvalidationScope::SpaceList)
                        && directory_changed(&app, &keys)
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    trust_own_devices(&app, &endpoint, mode);
                    true
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
        };
    }
    match monitors {
        Some(monitors) => monitors.shutdown().await,
        None => Ok(()),
    }
}
