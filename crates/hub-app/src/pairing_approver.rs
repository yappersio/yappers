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
            .bind_with_local_port(
                mode,
                &relays.with_default_relays(),
                None,
                Some(app.coarse_address_timestamps_handle()),
            )
            .await?;
        let already_approved = match app
            .pairing_approval()
            .offer_was_approved(node.identity().account_id(), &qr.offer)
        {
            Ok(approved) => approved,
            Err(error) => {
                node.shutdown().await;
                return Err(error.into());
            }
        };
        if already_approved {
            node.shutdown().await;
            return Err(PairingApprovalError::CodeAlreadyUsed.into());
        }
        if let Err(error) = app.finish_pairing_withdrawals().await {
            tracing::warn!(?error, "pairing: older pending approval cleanup deferred");
        }
        // #12: every failure from the bind on shuts the node down; it has no Drop that would.
        let mut entropy = OsEntropy;
        let authorizing = async {
            if hub_net::wait_until_reachable_or_last_resort(
                node.endpoint(),
                mode,
                crate::pairing_address::pairing_relay_wait(mode),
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
            #[cfg(test)]
            let test_session_id = transcript.offer.session_id;
            let joined = tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if peek_authorization_failure_for_test(test_session_id)
                    == Some(ApproverAuthorizationFailure::Authorize)
                {
                    let _ = take_authorization_failure_for_test(test_session_id);
                    return Err((
                        PairingApproverError::Approval(Box::new(PairingApprovalError::Expired)),
                        None,
                    ));
                }
                let approval = authorizing_app.pairing_approval();
                let (authorized, root) = approval
                    .authorize_with_root(root, prepared_authorization)
                    .map_err(|error| (error.into(), None))?;
                // M21: from here a stop leaves a pending device; the record lets the next
                // start withdraw it if this approval cannot.
                authorizing_app.record_pairing_withdrawal(&authorized);
                #[cfg(test)]
                match take_authorization_failure_for_test(test_session_id) {
                    #[cfg(windows)]
                    Some(ApproverAuthorizationFailure::Activation) => {
                        return Err((
                            PairingApproverError::AccountNotInitialized,
                            Some((authorized, root)),
                        ));
                    }
                    #[cfg(windows)]
                    Some(ApproverAuthorizationFailure::Panic) => {
                        panic!("pairing approval blocking task panic after authorization");
                    }
                    Some(ApproverAuthorizationFailure::Authorize) | None => {}
                }
                match authorizing_app.activate_local_account() {
                    Ok(Some(_)) => Ok((authorized, root)),
                    Ok(None) => Err((
                        PairingApproverError::AccountNotInitialized,
                        Some((authorized, root)),
                    )),
                    Err(error) => Err((error.into(), Some((authorized, root)))),
                }
            })
            .await;
            // The comparison is over even when this approval cannot go on: close code 3 ends
            // the joiner instead of leaving it to wait out its bootstrap window.
            let (authorized, root) = match joined {
                Ok(Ok(value)) => value,
                Ok(Err((error, authorized))) => {
                    // M21: a failure after the authorization withdraws the device it added.
                    let error = match authorized {
                        None => error,
                        Some((authorized, root)) => {
                            withdraw_after_failed_activation(&app, root, &authorized, error).await
                        }
                    };
                    crate::account_pairing_approval::end_joiner_comparison(
                        node.endpoint(),
                        destination.clone(),
                        &transcript,
                    )
                    .await;
                    return Err(error);
                }
                // M21: a panic may have happened after the authorization committed, and the
                // authorization went with it. The record it left lets the next start withdraw
                // the device; the joiner is not ended, so pairing recovery may still finish it
                // (as the account's own approval does, SW-17).
                Err(_) => return Err(PairingApproverError::BlockingTask),
            };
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
                return match withdraw_after_pairing_error(&app, root, &authorized, error.into())
                    .await
                {
                    Ok(report) => {
                        let authorized_manifest = authorized.manifest().clone();
                        let (_, device, endpoint) = node.into_runtime_parts();
                        let router = build_pairing_approver_router(
                            &app,
                            device,
                            endpoint,
                            authorized_manifest,
                            authorized.account_id(),
                        )
                        .await?;
                        Ok(Self { router, report })
                    }
                    Err(error) => {
                        node.shutdown().await;
                        Err(error)
                    }
                };
            }
        };

        let authorized_manifest = authorized.manifest().clone();
        let (_, device, endpoint) = node.into_runtime_parts();
        let router = build_pairing_approver_router(
            &app,
            device,
            endpoint,
            authorized_manifest,
            authorized.account_id(),
        )
        .await?;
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
            Err(error @ PairingApproverError::BootstrapRetriesExhausted(_)) => {
                root.lock();
                let _ = router.shutdown().await;
                return Err(error);
            }
            Err(error) => {
                return match withdraw_after_pairing_error(&app, root, &authorized, error).await {
                    Ok(report) => Ok(Self { router, report }),
                    Err(error) => {
                        let _ = router.shutdown().await;
                        Err(error)
                    }
                };
            }
        };
        root.lock();
        app.clear_pairing_withdrawal(&authorized);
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

async fn build_pairing_approver_router(
    app: &Arc<HubApp>,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    endpoint: hub_net::IrohEndpoint,
    authorized_manifest: hub_core::manifest::DeviceManifest,
    account_id: hub_core::ids::AccountId,
) -> Result<HubRouter, PairingApproverError> {
    let closing = endpoint.clone();
    let router = (|| {
        let catalog = DeviceCatalogIngress::new_with_manifest(
            Arc::clone(app),
            Arc::clone(&device),
            authorized_manifest.clone(),
        )
        .map_err(|error| PairingApproverError::DeviceCatalog(Box::new(error)))?;
        let peer_governance = PeerGovernanceIngress::new_with_manifest(
            Arc::clone(app),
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
                    Arc::clone(app),
                    device,
                    DeviceSyncRuntimeConfig::production(),
                )
                .with_local_diagnostics(account_id),
            )?
            .accept_handler(
                HubProtocol::PeerGovernance,
                PeerGovernanceHandler::new(peer_governance),
            )?
            .spawn()?;
        Ok::<_, PairingApproverError>(router)
    })();
    match router {
        Ok(router) => Ok(router),
        Err(error) => {
            closing.close().await;
            Err(error)
        }
    }
}

/// M21: the account could not be activated after the authorization: the device it added is
/// withdrawn, and the error the approval reports says whether that worked too.
async fn withdraw_after_failed_activation(
    app: &HubApp,
    root: hub_crypto::RootVaultSession,
    authorized: &AuthorizedPairingDevice,
    activation: PairingApproverError,
) -> PairingApproverError {
    match app
        .pairing_approval()
        .withdraw_abandoned_pairing(root, authorized)
        .await
    {
        Ok(_) => {
            app.clear_pairing_withdrawal(authorized);
            activation
        }
        Err(withdrawal) => PairingApproverError::PairingAndWithdrawal {
            pairing: Box::new(activation),
            withdrawal: Box::new(withdrawal),
        },
    }
}

async fn withdraw_after_pairing_error(
    app: &HubApp,
    root: hub_crypto::RootVaultSession,
    authorized: &AuthorizedPairingDevice,
    pairing: PairingApproverError,
) -> Result<PairingBootstrapReport, PairingApproverError> {
    match app
        .pairing_approval()
        .withdraw_abandoned_pairing(root, authorized)
        .await
    {
        Ok(crate::pairing_approval::AbandonedPairingWithdrawal::Activated) => {
            app.clear_pairing_withdrawal(authorized);
            Ok(authorized.bootstrap_report())
        }
        Ok(
            crate::pairing_approval::AbandonedPairingWithdrawal::Withdrawn
            | crate::pairing_approval::AbandonedPairingWithdrawal::AlreadyRevoked,
        ) => {
            app.clear_pairing_withdrawal(authorized);
            Err(pairing)
        }
        Err(withdrawal) => Err(PairingApproverError::PairingAndWithdrawal {
            pairing: Box::new(pairing),
            withdrawal: Box::new(withdrawal),
        }),
    }
}

fn wall_time_ms() -> Result<u64, PairingApproverError> {
    crate::pairing_approval::wall_time_ms_or(PairingApproverError::ClockOverflow)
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
            PairingClientError::JoinerKeystoreUnavailable => {
                Self::Approval(Box::new(PairingApprovalError::JoinerKeystoreUnavailable))
            }
            error => Self::PairingClient(error),
        }
    }
}

/// Test-only failure injected into the standalone approver's locked authorization task.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApproverAuthorizationFailure {
    Authorize,
    #[cfg(windows)]
    Activation,
    #[cfg(windows)]
    Panic,
}

#[cfg(all(test, windows))]
pub(crate) fn fail_approver_authorization_for_test(
    session_id: hub_core::ids::PairingSessionId,
    failure: ApproverAuthorizationFailure,
) {
    failed_approver_authorizations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(session_id, failure);
}

#[cfg(test)]
fn take_authorization_failure_for_test(
    session_id: hub_core::ids::PairingSessionId,
) -> Option<ApproverAuthorizationFailure> {
    failed_approver_authorizations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&session_id)
}

#[cfg(test)]
fn peek_authorization_failure_for_test(
    session_id: hub_core::ids::PairingSessionId,
) -> Option<ApproverAuthorizationFailure> {
    failed_approver_authorizations()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&session_id)
        .copied()
}

#[cfg(test)]
fn failed_approver_authorizations() -> &'static std::sync::Mutex<
    std::collections::BTreeMap<hub_core::ids::PairingSessionId, ApproverAuthorizationFailure>,
> {
    static FAILED: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::BTreeMap<
                hub_core::ids::PairingSessionId,
                ApproverAuthorizationFailure,
            >,
        >,
    > = std::sync::OnceLock::new();
    FAILED.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{
        DevicePairingError, HubApp, InitialVaultProtector, PairingComparisonDecision,
        PendingDevicePairing,
    };

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
        abandon abandon abandon about";

    /// An approver and a joiner whose approval fails at `failure`: the approver, the joiner's
    /// task and the approval's result.
    async fn approve_failing(
        failure: ApproverAuthorizationFailure,
    ) -> (
        Arc<HubApp>,
        tokio::task::JoinHandle<Result<crate::DevicePairingReport, DevicePairingError>>,
        Result<PairingApproverServer, PairingApproverError>,
        [tempfile::TempDir; 2],
    ) {
        let approver_directory = tempfile::tempdir().unwrap();
        let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
        approver
            .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
            .unwrap();
        let joiner_directory = tempfile::tempdir().unwrap();
        let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
        let pending = PendingDevicePairing::start(
            Arc::clone(&joiner),
            EndpointMode::LocalOnly,
            &RelayChoice::Default,
        )
        .await
        .unwrap();
        let qr = hub_core::pairing_code::decode_pairing_qr(
            pending.pairing_code().expect("forward pairing code"),
        )
        .unwrap();
        fail_approver_authorization_for_test(qr.offer.session_id, failure);
        let joiner_task = tokio::spawn(pending.complete_with_match_for_test());
        let gate = crate::pairing_comparison::testing::RecordingGate::new(vec![
            PairingComparisonDecision::Match,
        ]);
        let approved = PairingApproverServer::approve(
            Arc::clone(&approver),
            &qr,
            EndpointMode::LocalOnly,
            &RelayChoice::Default,
            &gate,
        )
        .await;
        (
            approver,
            joiner_task,
            approved,
            [approver_directory, joiner_directory],
        )
    }

    /// Whether `app` lists a device still pending its activation.
    fn has_pending_device(app: &HubApp) -> bool {
        app.devices()
            .list()
            .unwrap()
            .devices
            .iter()
            .any(|device| device.status == crate::DeviceAuthorityStatus::Pending)
    }

    /// The standalone approver must close with code 3 on each failure after the comparison:
    /// the joiner ends instead of waiting out its bootstrap window. A failure after the
    /// authorization withdraws the device it added (M21).
    async fn failed_approval_closes_the_joiner(failure: ApproverAuthorizationFailure) {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let (approver, joiner_task, approved, _directories) = approve_failing(failure).await;
            assert!(
                approved.is_err(),
                "the injected failure must fail the approval"
            );
            let joined = tokio::time::timeout(std::time::Duration::from_secs(10), joiner_task)
                .await
                .expect("the joiner must not wait out its bootstrap window")
                .unwrap();
            assert!(
                matches!(joined, Err(DevicePairingError::ComparisonRejected)),
                "the joiner must learn the comparison ended: {joined:?}"
            );
            assert!(
                !has_pending_device(&approver),
                "a failed approval leaves no pending device behind"
            );
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn authorize_failure_sends_the_comparison_ended_close() {
        failed_approval_closes_the_joiner(ApproverAuthorizationFailure::Authorize).await;
    }

    #[tokio::test]
    async fn activation_failure_sends_the_comparison_ended_close() {
        failed_approval_closes_the_joiner(ApproverAuthorizationFailure::Activation).await;
    }

    /// M21: a panic after the authorization committed loses the authorization, so the
    /// approval leaves a durable record instead of ending the joiner (which could still finish
    /// through pairing recovery); only an expired, still-pending authorization can be withdrawn.
    #[tokio::test]
    async fn a_panic_after_authorization_preserves_recovery_until_expiry() {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let (approver, joiner_task, approved, _directories) =
                approve_failing(ApproverAuthorizationFailure::Panic).await;
            assert!(matches!(approved, Err(PairingApproverError::BlockingTask)));
            joiner_task.abort();
            let _ = joiner_task.await;
            assert!(approver.pairing_withdrawal_pending());
            assert!(has_pending_device(&approver));
            assert!(!approver.finish_pairing_withdrawals().await.unwrap());
            assert!(has_pending_device(&approver));
            approver.expire_pairing_withdrawals_for_test();
            assert!(approver.finish_pairing_withdrawals().await.unwrap());
            assert!(!approver.pairing_withdrawal_pending());
            assert!(!has_pending_device(&approver));
        })
        .await
        .unwrap();
    }
}
