//! Root-device pairing approval and catch-up service lifetime.

use std::{fmt, sync::Arc, time::Duration};

use hub_core::pairing::PairingQrPayload;
use hub_crypto::{CryptoError, OsEntropy};
use hub_net::{
    DeviceCatalogHandler, EndpointMode, HubProtocol, HubRouter, HubRouterBuildError,
    HubRouterBuilder, PairingClient, PairingClientError, PeerGovernanceHandler, RelayChoice,
};

use crate::{
    DeviceCatalogError, DeviceCatalogIngress, HubApp, LocalAccountActivationError,
    LocalDeviceBindError, LocalDeviceUnlockError, LocalRootUnlockError, PairingApprovalError,
    PairingBootstrapReport, PairingRuntimeError, PeerGovernanceError, PeerGovernanceIngress,
    sync::{DeviceSyncHandler, DeviceSyncRuntimeConfig},
};

const MAX_BOOTSTRAP_ATTEMPTS: usize = 3;
const BOOTSTRAP_RETRY_DELAY: Duration = Duration::from_millis(200);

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
    ) -> Result<Self, PairingApproverError> {
        let node = app
            .unlock_local_device_platform_user()
            .await?
            // Attended, with no fallback task: the default relays stand beside custom ones.
            .bind_with_local_port(mode, &relays.with_default_relays(), None)
            .await?;
        // #12: every failure from the bind on shuts the node down; it has no Drop that would.
        let mut entropy = OsEntropy;
        let authorizing = async {
            if hub_net::wait_until_reachable(
                node.endpoint(),
                mode,
                crate::pairing_joiner::pairing_relay_wait(mode),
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
            let received = app
                .pairing_approval()
                .request_authorization(node.endpoint(), destination.clone(), transcript)
                .await?;
            let prepared_authorization = app
                .pairing_approval()
                .prepare_root_authorization(received)?;
            let root = app.unlock_local_root_platform_user().await?;
            let authorizing_app = Arc::clone(&app);
            let approver_device = node.shared_signing_device();
            let (authorized, prepared_bootstrap) = tokio::task::spawn_blocking(move || {
                let approval = authorizing_app.pairing_approval();
                let authorized = approval.authorize_with_root(root, prepared_authorization)?;
                authorizing_app
                    .activate_local_account()?
                    .ok_or(PairingApproverError::AccountNotInitialized)?;
                let prepared_bootstrap =
                    approval.prepare_bootstrap(approver_device, &authorized)?;
                Ok::<_, PairingApproverError>((authorized, prepared_bootstrap))
            })
            .await
            .map_err(|_| PairingApproverError::BlockingTask)??;
            Ok::<_, PairingApproverError>((destination, authorized, prepared_bootstrap))
        };
        let (destination, authorized, prepared_bootstrap) = match authorizing.await {
            Ok(authorized) => authorized,
            Err(error) => {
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
        let approval = app.pairing_approval();
        let mut attempt = 1;
        let report_result = loop {
            match approval
                .send_bootstrap(
                    router.endpoint(),
                    destination.clone(),
                    &qr.session_secret,
                    &prepared_bootstrap,
                    &mut entropy,
                )
                .await
            {
                Ok(report) => break Ok(report),
                Err(error)
                    if attempt < MAX_BOOTSTRAP_ATTEMPTS && retryable_bootstrap_error(&error) =>
                {
                    attempt += 1;
                    tokio::time::sleep(BOOTSTRAP_RETRY_DELAY).await;
                }
                Err(error) if retryable_bootstrap_error(&error) => {
                    break Err(PairingApproverError::BootstrapRetriesExhausted(Box::new(
                        error,
                    )));
                }
                Err(error) => break Err(error.into()),
            }
        };
        let report = match report_result {
            Ok(report) => report,
            Err(error) => {
                let _ = router.shutdown().await;
                return Err(error);
            }
        };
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

fn wall_time_ms() -> Result<u64, PairingApproverError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| match error {
        ClockError::BeforeEpoch => PairingApproverError::ClockUnavailable,
        ClockError::Overflow => PairingApproverError::ClockOverflow,
    })
}

fn retryable_bootstrap_error(error: &PairingApprovalError) -> bool {
    match error {
        // D7: a confirmed refusal is answered the same until its block ends.
        PairingApprovalError::Network(PairingClientError::Connect(error)) => error
            .peer_lacks_protocol()
            .is_none_or(|refusal| refusal.retry_after().is_none()),
        PairingApprovalError::Network(
            PairingClientError::Stream(_)
            | PairingClientError::Frame(_)
            | PairingClientError::Timeout,
        ) => true,
        _ => false,
    }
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
    Activation(#[from] LocalAccountActivationError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    PairingClient(#[from] PairingClientError),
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
}

impl From<PairingApprovalError> for PairingApproverError {
    fn from(error: PairingApprovalError) -> Self {
        Self::Approval(Box::new(error))
    }
}
