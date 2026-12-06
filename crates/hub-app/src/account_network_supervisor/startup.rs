//! Account network startup preserves current service trust and bounded authority races.
//! Live cards never choose mailbox destinations, fallback services or route grace.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;

impl AccountNetworkSupervisor {
    /// Starts the existing account network using its configured trusted services.
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Box::pin(Self::start_inner(
            app,
            mode,
            AccountNetworkRuntimeConfig::default(),
            None,
        ))
        .await
    }

    /// Starts with the supplied runtime policy and shared mailbox resources.
    pub async fn start_with_config(
        app: Arc<HubApp>,
        mode: EndpointMode,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Box::pin(Self::start_inner(app, mode, config, None)).await
    }

    /// Starts the same account network with existing optional content storage.
    pub async fn start_with_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        config: AccountNetworkRuntimeConfig,
        content: AccountContentRuntimeConfig,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Box::pin(Self::start_inner(app, mode, config, Some(content))).await
    }

    /// Starts with optional content storage using explicit local configuration.
    /// Signed live cards never select a mailbox, fallback service or route grace.
    pub async fn start_with_optional_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Box::pin(Self::start_inner(app, mode, config, content)).await
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        let mut supervisor = Self {
            app,
            // The mode the runtime's endpoint binds as, which its readiness checks.
            mode: mode.bound(),
            config,
            content,
            runtime: None,
            restart_count: 0,
            last_refresh_failure: None,
            refresh_failures: 0,
            refresh_retry: None,
            short_codes: None,
            pending_cleanup: None,
        };
        let runtime = supervisor.start_stable_runtime().await?;
        supervisor.runtime = Some(runtime);
        // M21: a pairing approval a previous run could not finish withdraws the device it
        // added, if that device never activated.
        if let Err(error) = supervisor.app.finish_pairing_withdrawals().await {
            tracing::warn!(
                ?error,
                "account network: an unfinished pairing was not withdrawn"
            );
        }
        supervisor.start_pending_cleanup();
        supervisor.schedule_refresh_retry();
        // Plan slice FF1: codes kept from an earlier run are republished,
        // and on a public network the short friend code is readied before
        // anyone asks for it (the republisher's first pass). R-NET-4:
        // optional; the network runs without them.
        let readies_friend_code = supervisor.mode != EndpointMode::LocalOnly;
        if (readies_friend_code || supervisor.app.short_codes().has_codes().unwrap_or(false))
            && let Err(error) = supervisor.short_code_registry()
        {
            tracing::warn!(?error, "account network: short codes are not republished");
        }
        Ok(supervisor)
    }

    /// Retries bounded local authority races without selecting a fallback service.
    pub(super) async fn start_stable_runtime(
        &mut self,
    ) -> Result<AccountNetworkRuntime, AccountNetworkSupervisorError> {
        let mut concurrent_change = None;
        for attempt in 0..MAX_AUTHORITY_RESTART_ATTEMPTS {
            if concurrent_change.is_some() {
                // Another writer is busy with the route rows: a short pause
                // before reading them again, growing with each try.
                tokio::time::sleep(CONCURRENT_CHANGE_PAUSE * u32::try_from(attempt).unwrap_or(1))
                    .await;
            }
            let started = self.start_runtime().await;
            let runtime = match started {
                Ok(runtime) => runtime,
                Err(
                    AccountNetworkRuntimeError::AuthorityChanged { .. }
                    | AccountNetworkRuntimeError::AuthorityRestartRequired { .. },
                ) => {
                    tracing::info!(
                        reason = AccountNetworkFailureClass::AuthorityRestartRequired.as_code(),
                        "account network: starting the runtime again; the manifest changed as \
                         it started"
                    );
                    concurrent_change = None;
                    continue;
                }
                // Swarm spam run 3: another writer's commit -- the mailbox
                // bringing peers' routes in as the runtime starts -- changed
                // what preparing this device's HubCard read. Starting again
                // reads the current rows.
                Err(error) if start_met_concurrent_change(&error) => {
                    tracing::info!(
                        ?error,
                        "account network: starting the runtime again; the store changed as it \
                         started"
                    );
                    concurrent_change = Some(error);
                    continue;
                }
                Err(error) => {
                    tracing::warn!(?error, "account network: the runtime did not start");
                    return Err(AccountNetworkSupervisorError::Restart(Box::new(error)));
                }
            };
            let captured = runtime.authority_manifest_id();
            let durable = match self.current_manifest_id(runtime.identity().account_id()) {
                Ok(manifest_id) => manifest_id,
                Err(error) => {
                    return match runtime.shutdown().await {
                        Ok(()) => Err(AccountNetworkSupervisorError::RestartValidation(Box::new(
                            error,
                        ))),
                        Err(shutdown) => {
                            Err(AccountNetworkSupervisorError::RestartValidationStopFailed {
                                validation: Box::new(error),
                                shutdown: Box::new(shutdown),
                            })
                        }
                    };
                }
            };
            if captured == durable {
                // Test round 1, T33: the friend code follows the card this
                // runtime prepared.
                if let Some(short_codes) = &self.short_codes {
                    short_codes.device.send_replace(runtime.signing_device());
                }
                return Ok(runtime);
            }
            tracing::info!(
                reason = AccountNetworkFailureClass::AuthorityRestartRequired.as_code(),
                ?captured,
                ?durable,
                "account network: starting the runtime again; it started with a stale manifest"
            );
            runtime
                .shutdown()
                .await
                .map_err(|error| AccountNetworkSupervisorError::Shutdown(Box::new(error)))?;
            concurrent_change = None;
        }
        Err(match concurrent_change {
            // Still transient: the host starts it again after a backoff.
            Some(error) => AccountNetworkSupervisorError::Restart(Box::new(error)),
            None => AccountNetworkSupervisorError::AuthorityUnstable,
        })
    }

    async fn start_runtime(&self) -> Result<AccountNetworkRuntime, AccountNetworkRuntimeError> {
        match &self.content {
            Some(content) => {
                AccountNetworkRuntime::start_with_content(
                    Arc::clone(&self.app),
                    self.mode,
                    self.config.clone(),
                    content.clone(),
                )
                .await
            }
            None => {
                AccountNetworkRuntime::start_with_config(
                    Arc::clone(&self.app),
                    self.mode,
                    self.config.clone(),
                )
                .await
            }
        }
    }
}
