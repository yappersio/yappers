//! Rebuild existing relay monitors only after a changed effective Space choice.
use super::*;
use tokio_util::sync::CancellationToken;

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
                Ok(event) => event.scopes.as_slice().contains(&crate::StateInvalidationScope::SpaceList)
                    && directory_changed(&app, &keys),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
        };
    }
    match monitors {
        Some(monitors) => monitors.shutdown().await,
        None => Ok(()),
    }
}
