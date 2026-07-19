use std::sync::Arc;

use hub_core::ids::ManifestId;
use hub_net::{EndpointMode, IrohEndpointAddr};
use hub_store::LocalIdentity;

use crate::{
    AccountContentRuntimeConfig, AccountNetworkReconcileReport, AccountNetworkRouteReport,
    AccountNetworkRuntime, AccountNetworkRuntimeConfig, AccountNetworkRuntimeError,
    DefaultMailboxRoute, HubApp, IncomingAudioSessions,
};

const MAX_AUTHORITY_RESTART_ATTEMPTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkRefresh {
    Reconciled(AccountNetworkReconcileReport),
    Restarted {
        previous_manifest_id: ManifestId,
        current_manifest_id: ManifestId,
        restart_count: u64,
        routes: AccountNetworkRouteReport,
    },
}

pub struct AccountNetworkSupervisor {
    app: Arc<HubApp>,
    mode: EndpointMode,
    mailbox: DefaultMailboxRoute,
    config: AccountNetworkRuntimeConfig,
    content: Option<AccountContentRuntimeConfig>,
    runtime: Option<AccountNetworkRuntime>,
    restart_count: u64,
}

impl AccountNetworkSupervisor {
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(
            app,
            mode,
            mailbox,
            AccountNetworkRuntimeConfig::default(),
            None,
        )
        .await
    }

    pub async fn start_with_config(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(app, mode, mailbox, config, None).await
    }

    pub async fn start_with_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
        content: AccountContentRuntimeConfig,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        Self::start_inner(
            app,
            mode,
            mailbox,
            AccountNetworkRuntimeConfig::default(),
            Some(content),
        )
        .await
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        mailbox: DefaultMailboxRoute,
        config: AccountNetworkRuntimeConfig,
        content: Option<AccountContentRuntimeConfig>,
    ) -> Result<Self, AccountNetworkSupervisorError> {
        let mut supervisor = Self {
            app,
            mode,
            mailbox,
            config,
            content,
            runtime: None,
            restart_count: 0,
        };
        let runtime = supervisor.start_stable_runtime().await?;
        supervisor.runtime = Some(runtime);
        Ok(supervisor)
    }

    #[must_use]
    pub fn identity(&self) -> Option<LocalIdentity> {
        self.runtime.as_ref().map(AccountNetworkRuntime::identity)
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> Option<IrohEndpointAddr> {
        self.runtime
            .as_ref()
            .map(AccountNetworkRuntime::endpoint_addr)
    }

    #[must_use]
    pub fn route_report(&self) -> Option<AccountNetworkRouteReport> {
        self.runtime
            .as_ref()
            .map(AccountNetworkRuntime::route_report)
    }

    #[must_use]
    pub const fn restart_count(&self) -> u64 {
        self.restart_count
    }

    #[must_use]
    pub fn authority_manifest_id(&self) -> Option<ManifestId> {
        self.runtime
            .as_ref()
            .map(AccountNetworkRuntime::authority_manifest_id)
    }

    pub(crate) fn shared_app(&self) -> Arc<HubApp> {
        Arc::clone(&self.app)
    }

    pub(crate) fn mailbox_route(&self) -> DefaultMailboxRoute {
        self.mailbox.clone()
    }

    pub(crate) fn active_runtime(
        &self,
    ) -> Result<&AccountNetworkRuntime, AccountNetworkSupervisorError> {
        self.runtime
            .as_ref()
            .ok_or(AccountNetworkSupervisorError::Stopped)
    }

    pub fn take_incoming_audio_sessions(
        &self,
    ) -> Result<Option<IncomingAudioSessions>, AccountNetworkSupervisorError> {
        self.active_runtime()?
            .take_incoming_audio_sessions()
            .map_err(|error| AccountNetworkSupervisorError::IncomingAudio(Box::new(error)))
    }

    pub async fn refresh_after_mutation(
        &mut self,
    ) -> Result<AccountNetworkRefresh, AccountNetworkSupervisorError> {
        let result = self
            .runtime
            .as_mut()
            .ok_or(AccountNetworkSupervisorError::Stopped)?
            .reconcile_routes()
            .await;
        match result {
            Ok(report) => Ok(AccountNetworkRefresh::Reconciled(report)),
            Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                started_manifest_id,
                current_manifest_id,
            }) => {
                self.restart_for_authority_change(started_manifest_id, current_manifest_id)
                    .await
            }
            Err(error) => {
                let runtime = self
                    .runtime
                    .take()
                    .ok_or(AccountNetworkSupervisorError::Stopped)?;
                match runtime.shutdown().await {
                    Ok(()) => Err(AccountNetworkSupervisorError::RefreshStopped(Box::new(
                        error,
                    ))),
                    Err(shutdown) => Err(AccountNetworkSupervisorError::RefreshStopFailed {
                        refresh: Box::new(error),
                        shutdown: Box::new(shutdown),
                    }),
                }
            }
        }
    }

    pub async fn recover(
        &mut self,
    ) -> Result<AccountNetworkRouteReport, AccountNetworkSupervisorError> {
        if let Some(runtime) = self.runtime.as_ref() {
            return Ok(runtime.route_report());
        }
        let runtime = self.start_stable_runtime().await?;
        let routes = runtime.route_report();
        self.runtime = Some(runtime);
        Ok(routes)
    }

    async fn restart_for_authority_change(
        &mut self,
        previous_manifest_id: ManifestId,
        _detected_manifest_id: ManifestId,
    ) -> Result<AccountNetworkRefresh, AccountNetworkSupervisorError> {
        let next_restart_count = self
            .restart_count
            .checked_add(1)
            .ok_or(AccountNetworkSupervisorError::RestartCounterExhausted)?;
        let runtime = self
            .runtime
            .take()
            .ok_or(AccountNetworkSupervisorError::Stopped)?;
        runtime
            .shutdown()
            .await
            .map_err(|error| AccountNetworkSupervisorError::Shutdown(Box::new(error)))?;
        let runtime = self.start_stable_runtime().await?;
        let routes = runtime.route_report();
        let captured_manifest_id = runtime.authority_manifest_id();
        self.runtime = Some(runtime);
        self.restart_count = next_restart_count;
        Ok(AccountNetworkRefresh::Restarted {
            previous_manifest_id,
            current_manifest_id: captured_manifest_id,
            restart_count: self.restart_count,
            routes,
        })
    }

    async fn start_stable_runtime(
        &self,
    ) -> Result<AccountNetworkRuntime, AccountNetworkSupervisorError> {
        for _ in 0..MAX_AUTHORITY_RESTART_ATTEMPTS {
            let started = match &self.content {
                Some(content) => {
                    AccountNetworkRuntime::start_with_content(
                        Arc::clone(&self.app),
                        self.mode,
                        &self.mailbox,
                        self.config,
                        content.clone(),
                    )
                    .await
                }
                None => {
                    AccountNetworkRuntime::start_with_config(
                        Arc::clone(&self.app),
                        self.mode,
                        &self.mailbox,
                        self.config,
                    )
                    .await
                }
            };
            let runtime = match started {
                Ok(runtime) => runtime,
                Err(AccountNetworkRuntimeError::AuthorityRestartRequired { .. }) => continue,
                Err(error) => {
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
                return Ok(runtime);
            }
            runtime
                .shutdown()
                .await
                .map_err(|error| AccountNetworkSupervisorError::Shutdown(Box::new(error)))?;
        }
        Err(AccountNetworkSupervisorError::AuthorityUnstable)
    }

    fn current_manifest_id(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<ManifestId, AccountNetworkRuntimeError> {
        let proof = self.app.current_manifest_proof(account_id)?;
        let validated = crate::friend_ingress::validate_manifest_proof(&proof)
            .map_err(|error| AccountNetworkRuntimeError::ManifestProof(Box::new(error)))?;
        Ok(validated.manifest.manifest_id)
    }

    pub async fn shutdown(mut self) -> Result<(), AccountNetworkSupervisorError> {
        let Some(runtime) = self.runtime.take() else {
            return Ok(());
        };
        runtime
            .shutdown()
            .await
            .map_err(|error| AccountNetworkSupervisorError::Shutdown(Box::new(error)))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountNetworkSupervisorError {
    #[error("account network supervisor is stopped")]
    Stopped,
    #[error("account network supervisor restart counter is exhausted")]
    RestartCounterExhausted,
    #[error("account network authority did not stabilize during bounded restart")]
    AuthorityUnstable,
    #[error("incoming live-audio session receiver is unavailable: {0}")]
    IncomingAudio(Box<AccountNetworkRuntimeError>),
    #[error("account network route refresh failed and networking was stopped: {0}")]
    RefreshStopped(Box<AccountNetworkRuntimeError>),
    #[error(
        "account network route refresh failed ({refresh}) and fail-closed shutdown also failed ({shutdown})"
    )]
    RefreshStopFailed {
        refresh: Box<AccountNetworkRuntimeError>,
        shutdown: Box<AccountNetworkRuntimeError>,
    },
    #[error("account network shutdown failed: {0}")]
    Shutdown(Box<AccountNetworkRuntimeError>),
    #[error("account network authority restart failed: {0}")]
    Restart(Box<AccountNetworkRuntimeError>),
    #[error("account network restart validation failed: {0}")]
    RestartValidation(Box<AccountNetworkRuntimeError>),
    #[error(
        "account network restart validation failed ({validation}) and shutdown also failed ({shutdown})"
    )]
    RestartValidationStopFailed {
        validation: Box<AccountNetworkRuntimeError>,
        shutdown: Box<AccountNetworkRuntimeError>,
    },
}
