use std::sync::Arc;

use hub_core::ids::ManifestId;
use hub_net::{EndpointMode, IrohEndpointAddr};
use hub_store::LocalIdentity;

use crate::{
    AccountContentRuntimeConfig, AccountNetworkReconcileReport, AccountNetworkRouteReport,
    AccountNetworkRuntime, AccountNetworkRuntimeConfig, AccountNetworkRuntimeError,
    AccountSyncRuntimeSnapshot, DefaultMailboxRoute, HubApp, IncomingAudioSessions,
    LocalHubCardError,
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
    mailbox_fallback: DefaultMailboxRoute,
    config: AccountNetworkRuntimeConfig,
    content: Option<AccountContentRuntimeConfig>,
    runtime: Option<AccountNetworkRuntime>,
    restart_count: u64,
    last_refresh_failure: Option<&'static str>,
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
            mailbox_fallback: mailbox,
            config,
            content,
            runtime: None,
            restart_count: 0,
            last_refresh_failure: None,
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
    pub fn account_sync_snapshot(&self) -> Option<AccountSyncRuntimeSnapshot> {
        self.runtime
            .as_ref()
            .and_then(AccountNetworkRuntime::account_sync_snapshot)
    }

    #[must_use]
    pub fn delivery_retry_snapshot(&self) -> Option<crate::DeliveryRetryRuntimeSnapshot> {
        self.runtime
            .as_ref()
            .and_then(AccountNetworkRuntime::delivery_retry_snapshot)
    }

    #[must_use]
    pub const fn restart_count(&self) -> u64 {
        self.restart_count
    }

    #[must_use]
    pub const fn last_refresh_failure(&self) -> Option<&'static str> {
        self.last_refresh_failure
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

    pub(crate) fn mailbox_route(
        &self,
    ) -> Result<DefaultMailboxRoute, AccountNetworkSupervisorError> {
        self.app
            .preferred_local_mailbox_route(&self.mailbox_fallback)
            .map_err(AccountNetworkSupervisorError::MailboxRoute)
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
            Ok(report) => {
                self.last_refresh_failure = None;
                Ok(AccountNetworkRefresh::Reconciled(report))
            }
            Err(AccountNetworkRuntimeError::AuthorityRestartRequired {
                started_manifest_id,
                current_manifest_id,
            }) => {
                self.restart_for_authority_change(started_manifest_id, current_manifest_id)
                    .await
            }
            Err(error) => {
                self.last_refresh_failure = Some(classify_refresh_failure(&error));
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
        self.last_refresh_failure = None;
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
        self.last_refresh_failure = None;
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
            let mailbox = self.mailbox_route()?;
            let started = match &self.content {
                Some(content) => {
                    AccountNetworkRuntime::start_with_content(
                        Arc::clone(&self.app),
                        self.mode,
                        &mailbox,
                        self.config,
                        content.clone(),
                    )
                    .await
                }
                None => {
                    AccountNetworkRuntime::start_with_config(
                        Arc::clone(&self.app),
                        self.mode,
                        &mailbox,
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
        Ok(self
            .app
            .current_manifest_authority(account_id)?
            .manifest()
            .manifest_id)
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

fn classify_refresh_failure(error: &AccountNetworkRuntimeError) -> &'static str {
    match error {
        AccountNetworkRuntimeError::AccountNotInitialized => "account_not_initialized",
        AccountNetworkRuntimeError::ClockUnavailable => "clock_unavailable",
        AccountNetworkRuntimeError::ClockOverflow => "clock_overflow",
        AccountNetworkRuntimeError::Shutdown => "child_shutdown",
        AccountNetworkRuntimeError::RelationshipPublicationStartupFatal { .. } => {
            "relationship_publication_startup_fatal"
        }
        AccountNetworkRuntimeError::StartupCleanup { .. } => "startup_cleanup",
        AccountNetworkRuntimeError::AuthorityRestartRequired { .. } => "authority_restart_required",
        AccountNetworkRuntimeError::Protocol(_) => "protocol",
        AccountNetworkRuntimeError::RebuildAccountView(error) => classify_rebuild_failure(error),
        AccountNetworkRuntimeError::ManifestAuthority(_) => "manifest_authority",
        AccountNetworkRuntimeError::HubCard(_) => "hub_card",
        AccountNetworkRuntimeError::TransportBinding(_) => "transport_binding",
        AccountNetworkRuntimeError::EndpointHints(_) => "endpoint_hints",
        AccountNetworkRuntimeError::DeliveryRetry(_) => "delivery_retry",
        AccountNetworkRuntimeError::RoomJoinBootstrap(_) => "room_join_bootstrap",
        AccountNetworkRuntimeError::MailboxInbox(_) => "mailbox_inbox",
        AccountNetworkRuntimeError::LocalMailboxRoute(_) => "local_mailbox_route",
        AccountNetworkRuntimeError::MailboxPoll(_) => "mailbox_poll",
        AccountNetworkRuntimeError::ManifestRefresh(_) => "manifest_refresh",
        AccountNetworkRuntimeError::AccountSync(_) => "account_sync",
        AccountNetworkRuntimeError::JoinedSpaceLifecycle(
            crate::JoinedSpaceLifecycleRuntimeError::RuntimeClosed,
        ) => "joined_space_lifecycle_runtime_closed",
        AccountNetworkRuntimeError::JoinedSpaceLifecycle(_) => "joined_space_lifecycle",
        AccountNetworkRuntimeError::RoomDurabilityRepair(_) => "room_durability_repair",
        AccountNetworkRuntimeError::AccountRecoveryDiscovery(_) => "account_recovery_discovery",
        AccountNetworkRuntimeError::RelationshipPublication(_) => "relationship_publication",
        AccountNetworkRuntimeError::RoomTerminalGovernanceRetry(_) => {
            "room_terminal_governance_retry"
        }
        AccountNetworkRuntimeError::ContentProviderLifecycle(_) => "content_provider_lifecycle",
        AccountNetworkRuntimeError::RoomLive(_) => "room_live",
        AccountNetworkRuntimeError::PairingRuntime(_) => "pairing_runtime",
        AccountNetworkRuntimeError::LocalAccountActivation(_) => "local_account_activation",
    }
}

fn classify_rebuild_failure(error: &crate::RebuildAccountViewError) -> &'static str {
    match error {
        crate::RebuildAccountViewError::Prepare(error) => match error.as_ref() {
            crate::AccountViewPublicationError::SyncedRelationshipReservationMissing => {
                "rebuild_synced_relationship_reservation_missing"
            }
            crate::AccountViewPublicationError::SyncedRelationshipDescriptorMismatch => {
                "rebuild_synced_relationship_descriptor_mismatch"
            }
            crate::AccountViewPublicationError::SyncedRelationshipGovernanceMismatch => {
                "rebuild_synced_relationship_governance_mismatch"
            }
            crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing => {
                "rebuild_synced_relationship_peer_authority_missing"
            }
            _ => "rebuild_prepare",
        },
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateChanged,
        ) => "rebuild_candidate_changed",
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateMismatch,
        ) => "rebuild_candidate_mismatch",
        crate::RebuildAccountViewError::Store(_) => "rebuild_store",
        crate::RebuildAccountViewError::Authority(_) => "rebuild_authority",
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
    #[error("preferred local mailbox route is unavailable: {0}")]
    MailboxRoute(LocalHubCardError),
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
