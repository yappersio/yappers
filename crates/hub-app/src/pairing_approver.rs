//! Root-device pairing approval and catch-up service lifetime.

use std::{fmt, sync::Arc};

use hub_core::pairing::PairingQrPayload;
use hub_crypto::{CryptoError, OsEntropy};
use hub_net::{
    DeviceCatalogHandler, EndpointMode, HubProtocol, HubRouter, HubRouterBuildError,
    HubRouterBuilder, PairingClient, PairingClientError, PeerGovernanceHandler, RelayChoice,
};

use crate::{
    AuthorizedPairingDevice, DeviceCatalogError, DeviceCatalogIngress, HubApp,
    LocalAccountActivationError, LocalDeviceBindError, LocalDeviceUnlockError,
    LocalRootUnlockError, PairingApprovalError, PairingBootstrapReport, PairingRuntimeError,
    PeerGovernanceError, PeerGovernanceIngress,
    sync::{DeviceSyncHandler, DeviceSyncRuntimeConfig},
};

pub struct PairingApproverServer {
    router: HubRouter,
    report: PairingBootstrapReport,
}

impl PairingApproverServer {
    pub async fn approve(
        app: Arc<HubApp>,
        qr: &PairingQrPayload,
        mode: EndpointMode,
        relays: &RelayChoice,
        gate: &dyn crate::PairingComparisonGate,
    ) -> Result<Self, PairingApproverError> {
        let node = app
            .unlock_local_device_platform_user()
            .await?
            // Attended, with no fallback task: the default relays stand beside custom ones.
            .bind_with_local_port(mode, &relays.with_default_relays(), None)
            .await?;
        if app
            .pairing_approval()
            .offer_was_approved(node.identity().account_id(), &qr.offer)?
        {
            node.shutdown().await;
            return Err(PairingApprovalError::CodeAlreadyUsed.into());
        }
        // #12: every failure from the bind on shuts the node down; it has no Drop that would.
        let mut entropy = OsEntropy;
        let authorizing = async {
            if hub_net::wait_until_reachable_or_last_resort(
                node.endpoint(),
                mode,
                crate::pairing_joiner::pairing_relay_wait(mode),
                &hub_net::last_resort_relay_map(),
            )
            .await
            .is_err()
            {
                return Err(PairingApproverError::NetworkNotReady);
            }
            let now_ms = wall_time_ms()?;
            let preparing_app = Arc::clone(&app);
            let preparing_identity = node.identity();
            let preparing_endpoint = node.endpoint().clone();
            let preparing_device = node.shared_signing_device();
            let preparing_qr = PairingQrPayload {
                ext: Default::default(),
                version: qr.version,
                offer: qr.offer.clone(),
                session_secret: hub_core::pairing::PairingSessionSecret::from_bytes(
                    *qr.session_secret.as_bytes(),
                ),
            };
            let prepared = tokio::task::spawn_blocking(move || {
                let mut entropy = OsEntropy;
                preparing_app.prepare_pairing_transcript_for_active_device(
                    preparing_identity,
                    &preparing_endpoint,
                    &preparing_device,
                    &preparing_qr,
                    now_ms,
                    &mut entropy,
                )
            })
            .await
            .map_err(|_| PairingApproverError::BlockingTask)??;
            let transcript = prepared.transcript().clone();
            #[cfg(test)]
            let session_id = transcript.offer.session_id;
            let destination = prepared.destination();

            PairingClient::new()
                .confirm_with_authority_pages(
                    node.endpoint(),
                    destination.clone(),
                    &transcript,
                    prepared.authority_pages(),
                    &qr.session_secret,
                    node.signing_device().encryption_key(),
                    &mut entropy,
                )
                .await?;
            let comparison = crate::pairing_comparison::compare_and_confirm(
                Arc::clone(&app),
                node.endpoint(),
                destination.clone(),
                &transcript,
                node.shared_signing_device(),
                wall_time_ms()?,
                gate,
            )
            .await?;
            let received = match app
                .pairing_approval()
                .request_authorization(
                    comparison,
                    node.endpoint(),
                    destination.clone(),
                    transcript.clone(),
                )
                .await
            {
                Ok(received) => received,
                Err(error) => {
                    crate::account_pairing_approval::end_joiner_comparison(
                        node.endpoint(),
                        destination.clone(),
                        &transcript,
                    )
                    .await;
                    return Err(error.into());
                }
            };
            let prepared_authorization = match app
                .pairing_approval()
                .prepare_root_authorization(received)
            {
                Ok(prepared) => prepared,
                Err(error) => {
                    if matches!(
                        error,
                        PairingApprovalError::Authorization(
                            crate::pairing_authorization::PairingRootAuthorizationError::DeviceLimitReached { .. }
                        )
                    ) {
                        // P-DEVICE-CAP: the joiner learns the refusal instead of waiting.
                        let _ = PairingClient::new()
                            .refuse_for_device_limit(
                                node.endpoint(),
                                destination.clone(),
                                &transcript,
                            )
                            .await;
                    } else {
                        crate::account_pairing_approval::end_joiner_comparison(
                            node.endpoint(),
                            destination.clone(),
                            &transcript,
                        )
                        .await;
                    }
                    return Err(error.into());
                }
            };
            #[cfg(test)]
            crate::pairing_comparison::record_root_unlock_for_test(session_id);
            let root = match app.unlock_local_root_platform_user().await {
                Ok(root) => root,
                Err(error) => {
                    crate::account_pairing_approval::end_joiner_comparison(
                        node.endpoint(),
                        destination.clone(),
                        &transcript,
                    )
                    .await;
                    return Err(error.into());
                }
            };
            let authorizing_app = Arc::clone(&app);
            let (authorized, root) = tokio::task::spawn_blocking(move || {
                let approval = authorizing_app.pairing_approval();
                let (authorized, root) =
                    approval.authorize_with_root(root, prepared_authorization)?;
                authorizing_app
                    .activate_local_account()?
                    .ok_or(PairingApproverError::AccountNotInitialized)?;
                Ok::<_, PairingApproverError>((authorized, root))
            })
            .await
            .map_err(|_| PairingApproverError::BlockingTask)??;
            Ok::<_, PairingApproverError>((destination, authorized, root))
        };
        let (destination, authorized, root) = match authorizing.await {
            Ok(authorized) => authorized,
            Err(error) => {
                node.shutdown().await;
                return Err(error);
            }
        };

        let approver_device = node.shared_signing_device();
        let prepared_bootstrap = match app
            .pairing_approval()
            .prepare_bootstrap(approver_device, &authorized)
        {
            Ok(prepared) => prepared,
            Err(error) => {
                let error =
                    withdraw_after_pairing_error(&app, root, &authorized, error.into()).await;
                node.shutdown().await;
                return Err(error);
            }
        };

        let authorized_manifest = authorized.manifest().clone();
        let (_, device, endpoint) = node.into_runtime_parts();
        let closing = endpoint.clone();
        let router = (|| {
            let catalog = DeviceCatalogIngress::new_with_manifest(
                Arc::clone(&app),
                Arc::clone(&device),
                authorized_manifest.clone(),
            )
            .map_err(|error| PairingApproverError::DeviceCatalog(Box::new(error)))?;
            let peer_governance = PeerGovernanceIngress::new_with_manifest(
                Arc::clone(&app),
                Arc::clone(&device),
                authorized_manifest,
            )?;
            let router = HubRouterBuilder::new(endpoint)
                .accept_handler(
                    HubProtocol::DeviceCatalog,
                    DeviceCatalogHandler::new(catalog),
                )?
                .accept_handler(
                    HubProtocol::DeviceSync,
                    DeviceSyncHandler::new(
                        Arc::clone(&app),
                        device,
                        DeviceSyncRuntimeConfig::production(),
                    )
                    .with_local_diagnostics(authorized.account_id()),
                )?
                .accept_handler(
                    HubProtocol::PeerGovernance,
                    PeerGovernanceHandler::new(peer_governance),
                )?
                .spawn()?;
            Ok::<_, PairingApproverError>(router)
        })();
        let router = match router {
            Ok(router) => router,
            Err(error) => {
                closing.close().await;
                return Err(error);
            }
        };
        let report_result = app
            .pairing_approval()
            .send_bootstrap_retrying(
                router.endpoint(),
                destination.clone(),
                &qr.session_secret,
                &prepared_bootstrap,
                &mut entropy,
            )
            .await
            .map_err(|error| {
                if crate::pairing_approval::retryable_bootstrap_error(&error) {
                    PairingApproverError::BootstrapRetriesExhausted(Box::new(error))
                } else {
                    error.into()
                }
            });
        let report = match report_result {
            Ok(report) => report,
            Err(error) => {
                let error = withdraw_after_pairing_error(&app, root, &authorized, error).await;
                let _ = router.shutdown().await;
                return Err(error);
            }
        };
        root.lock();
        Ok(Self { router, report })
    }

    #[must_use]
    pub const fn report(&self) -> PairingBootstrapReport {
        self.report
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> hub_net::IrohEndpointAddr {
        self.router.endpoint().addr()
    }

    pub async fn shutdown(self) -> Result<(), PairingApproverError> {
        self.router
            .shutdown()
            .await
            .map_err(|_| PairingApproverError::RouterShutdown)
    }
}

impl fmt::Debug for PairingApproverServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairingApproverServer")
            .field("report", &self.report)
            .field("endpoint_id", &self.router.endpoint().id())
            .finish()
    }
}

async fn withdraw_after_pairing_error(
    app: &HubApp,
    root: hub_crypto::RootVaultSession,
    authorized: &AuthorizedPairingDevice,
    pairing: PairingApproverError,
) -> PairingApproverError {
    match app
        .pairing_approval()
        .withdraw_abandoned_pairing(root, authorized)
        .await
    {
        Ok(()) => pairing,
        Err(withdrawal) => PairingApproverError::PairingAndWithdrawal {
            pairing: Box::new(pairing),
            withdrawal: Box::new(withdrawal),
        },
    }
}

fn wall_time_ms() -> Result<u64, PairingApproverError> {
    crate::pairing_approval::wall_time_ms_or(
        PairingApproverError::ClockUnavailable,
        PairingApproverError::ClockOverflow,
    )
}

#[derive(Debug, thiserror::Error)]
pub enum PairingApproverError {
    #[error("the network is not ready for pairing approval yet")]
    NetworkNotReady,
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error("pairing service failed to shut down")]
    RouterShutdown,
    #[error("pairing bootstrap retries exhausted: {0}")]
    BootstrapRetriesExhausted(Box<PairingApprovalError>),
    #[error("pairing authorization worker failed")]
    BlockingTask,
    #[error(transparent)]
    DeviceUnlock(#[from] LocalDeviceUnlockError),
    #[error(transparent)]
    DeviceBind(#[from] LocalDeviceBindError),
    #[error(transparent)]
    RootUnlock(#[from] LocalRootUnlockError),
    #[error(transparent)]
    Comparison(#[from] crate::PairingComparisonError),
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    PairingClient(PairingClientError),
    #[error(transparent)]
    Approval(Box<PairingApprovalError>),
    #[error(transparent)]
    DeviceCatalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceError),
    #[error(transparent)]
    RouterBuild(#[from] HubRouterBuildError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(
        "pairing failed ({pairing}) and its abandoned device could not be withdrawn ({withdrawal})"
    )]
    PairingAndWithdrawal {
        pairing: Box<PairingApproverError>,
        withdrawal: Box<PairingApprovalError>,
    },
}

impl From<PairingApprovalError> for PairingApproverError {
    fn from(error: PairingApprovalError) -> Self {
        Self::Approval(Box::new(error))
    }
}

impl From<PairingClientError> for PairingApproverError {
    fn from(error: PairingClientError) -> Self {
        match error {
            PairingClientError::SessionFinished => {
                Self::Approval(Box::new(PairingApprovalError::CodeAlreadyUsed))
            }
            error => Self::PairingClient(error),
        }
    }
}
