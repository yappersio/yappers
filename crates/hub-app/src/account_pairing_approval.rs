//! Pairing approval through the account network's existing endpoint.

use std::{sync::Arc, time::Duration};

use hub_core::pairing::{PairingQrPayload, PairingSessionSecret};
use hub_crypto::{CryptoError, OsEntropy};
use hub_net::{PairingClient, PairingClientError};

use crate::{
    AccountNetworkRefresh, AccountNetworkSupervisor, AccountNetworkSupervisorError,
    LocalAccountActivationError, LocalHubCardError, LocalRootUnlockError, PairingApprovalError,
    PairingBootstrapReport, PairingRootAuthorizationError, PairingRuntimeError,
    pairing_authorization::approved_offer,
};

const MAX_BOOTSTRAP_ATTEMPTS: usize = 3;
const BOOTSTRAP_RETRY_DELAY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountPairingApprovalReport {
    pub bootstrap: PairingBootstrapReport,
    pub network_refresh: AccountNetworkRefresh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingBlockingStage {
    Preparation,
    RootAuthorizationPreparation,
    AuthorizationActivation,
    BootstrapPreparation,
    ReadyPublication,
}

impl AccountNetworkSupervisor {
    pub async fn approve_pairing(
        &mut self,
        qr: &PairingQrPayload,
    ) -> Result<AccountPairingApprovalReport, AccountPairingApprovalError> {
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        let now_ms = wall_time_ms()?;
        let preparing_app = Arc::clone(&app);
        let preparing_endpoint = endpoint.clone();
        let preparing_device = device.clone();
        let preparing_qr = clone_pairing_qr(qr);
        let session_secret = clone_pairing_session_secret(qr);
        let prepared = match tokio::task::spawn_blocking(move || {
            // SW-17: a code whose device this account already holds, with the same keys, is
            // an approval that already happened -- one that crashed after its commit. It is
            // answered as approved, never refused as a reuse; the joiner finishes through
            // pairing recovery.
            preparing_qr
                .validate_shape()
                .map_err(PairingRuntimeError::from)?;
            if let Some((manifest_id, authorization_operation_id)) = approved_offer(
                preparing_app.store(),
                identity.account_id(),
                &preparing_qr.offer,
            )
            .map_err(PairingApprovalError::from)?
            {
                return Ok(PreparedApproval::Approved(PairingBootstrapReport {
                    account_id: identity.account_id(),
                    manifest_id,
                    device_id: preparing_qr.offer.initiator_device_id,
                    device_generation: preparing_qr.offer.proposed_device_generation,
                    authorization_operation_id,
                }));
            }
            let mut entropy = OsEntropy;
            preparing_app.prepare_local_hub_card_for_active_device(
                identity,
                &preparing_endpoint,
                &preparing_device,
                &mailbox,
                now_ms,
                &mut entropy,
            )?;
            let prepared = preparing_app.prepare_pairing_transcript_for_active_device(
                identity,
                &preparing_endpoint,
                &preparing_device,
                &preparing_qr,
                now_ms,
                &mut entropy,
            )?;
            Ok::<_, AccountPairingApprovalError>(PreparedApproval::Transcript(Box::new(prepared)))
        })
        .await
        {
            Ok(prepared) => prepared?,
            Err(task) => {
                return Err(self
                    .reconcile_pairing_blocking_task(PairingBlockingStage::Preparation, task)
                    .await);
            }
        };
        let prepared = match prepared {
            PreparedApproval::Approved(bootstrap) => {
                let network_refresh = self.refresh_pairing_publication().await?;
                return Ok(AccountPairingApprovalReport {
                    bootstrap,
                    network_refresh,
                });
            }
            PreparedApproval::Transcript(prepared) => prepared,
        };
        let transcript = prepared.transcript().clone();
        let destination = prepared.destination();
        let mut entropy = OsEntropy;

        PairingClient::new()
            .confirm_with_authority_pages(
                &endpoint,
                destination.clone(),
                &transcript,
                prepared.authority_pages(),
                &session_secret,
                device.encryption_key(),
                &mut entropy,
            )
            .await?;
        let approval = app.pairing_approval();
        let received = approval
            .request_authorization(&endpoint, destination.clone(), transcript.clone())
            .await?;
        let preparing_authorization_app = Arc::clone(&app);
        let prepared_authorization = match tokio::task::spawn_blocking(move || {
            preparing_authorization_app
                .pairing_approval()
                .prepare_root_authorization(received)
        })
        .await
        .map_err(|task| AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::RootAuthorizationPreparation,
            task,
            reconciled: false,
        })? {
            Ok(prepared) => prepared,
            Err(error) => {
                if matches!(
                    error,
                    PairingApprovalError::Authorization(
                        PairingRootAuthorizationError::DeviceLimitReached { .. }
                    )
                ) {
                    // P-DEVICE-CAP: the joiner learns why instead of waiting out its session.
                    let _ = PairingClient::new()
                        .refuse_for_device_limit(&endpoint, destination.clone(), &transcript)
                        .await;
                }
                return Err(error.into());
            }
        };
        let root = app.unlock_local_root_platform_user().await?;
        let authorizing_app = Arc::clone(&app);
        let authorized = match tokio::task::spawn_blocking(move || {
            let authorized = authorizing_app
                .pairing_approval()
                .authorize_with_root(root, prepared_authorization)
                .map_err(|error| PairingAuthorizationStageError::Authorization(Box::new(error)))?;
            authorizing_app
                .activate_local_account()
                .map_err(|error| PairingAuthorizationStageError::Activation(Box::new(error)))?
                .ok_or(PairingAuthorizationStageError::AccountNotInitialized)?;
            Ok::<_, PairingAuthorizationStageError>(authorized)
        })
        .await
        {
            Ok(authorized) => authorized,
            Err(task) => {
                return Err(self
                    .reconcile_pairing_blocking_task(
                        PairingBlockingStage::AuthorizationActivation,
                        task,
                    )
                    .await);
            }
        };
        let authorized = match authorized {
            Ok(authorized) => authorized,
            Err(PairingAuthorizationStageError::Authorization(error)) => {
                if let Err(refresh) = self.refresh_pairing_routes().await {
                    return Err(AccountPairingApprovalError::AuthorizationRefreshFailed {
                        authorization: error,
                        refresh: Box::new(refresh),
                    });
                }
                return Err((*error).into());
            }
            Err(PairingAuthorizationStageError::AccountNotInitialized) => {
                if let Err(refresh) = self.refresh_pairing_routes().await {
                    return Err(AccountPairingApprovalError::AccountStateRefreshFailed(
                        Box::new(refresh),
                    ));
                }
                return Err(AccountPairingApprovalError::AccountNotInitialized);
            }
            Err(PairingAuthorizationStageError::Activation(error)) => {
                if let Err(refresh) = self.refresh_pairing_routes().await {
                    return Err(AccountPairingApprovalError::ActivationRefreshFailed {
                        activation: error,
                        refresh: Box::new(refresh),
                    });
                }
                return Err((*error).into());
            }
        };

        drop(endpoint);
        self.refresh_pairing_routes().await?;
        let (endpoint, device) = {
            let runtime = self.active_runtime()?;
            (runtime.endpoint().clone(), runtime.signing_device())
        };
        let preparing_bootstrap_app = Arc::clone(&app);
        let prepared_bootstrap = tokio::task::spawn_blocking(move || {
            preparing_bootstrap_app
                .pairing_approval()
                .prepare_bootstrap(device, &authorized)
        })
        .await
        .map_err(|task| AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::BootstrapPreparation,
            task,
            reconciled: false,
        })??;
        let local_device = (identity.device_id(), identity.device_generation());
        let mut attempt = 1;
        let bootstrap = loop {
            match approval
                .send_bootstrap(
                    &endpoint,
                    destination.clone(),
                    &session_secret,
                    &prepared_bootstrap,
                    &mut entropy,
                )
                .await
            {
                Ok(report) => break report,
                Err(error)
                    if attempt < MAX_BOOTSTRAP_ATTEMPTS && retryable_bootstrap_error(&error) =>
                {
                    attempt += 1;
                    tokio::time::sleep(BOOTSTRAP_RETRY_DELAY).await;
                }
                Err(error) => return Err(error.into()),
            }
        };
        // SW-17: the joiner acknowledged its installed bootstrap: it holds its credentials.
        app.note_sibling_contact(
            bootstrap.account_id,
            local_device,
            (bootstrap.device_id, bootstrap.device_generation),
        );
        // ACT advances authority after the pending-era delivery runtime was refreshed.
        // Prepare its exact successor card before a caller projects the account; waking
        // background publication alone does not make that local publication complete.
        drop(endpoint);
        let network_refresh = self.refresh_pairing_publication().await?;
        Ok(AccountPairingApprovalReport {
            bootstrap,
            network_refresh,
        })
    }

    async fn refresh_pairing_publication(
        &mut self,
    ) -> Result<AccountNetworkRefresh, AccountPairingApprovalError> {
        let app = self.shared_app();
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        // A successor keeps the verified installed card's chosen mailbox even
        // while strict current-card readers reject its previous manifest.
        let mailbox = match app
            .store()
            .hub_cards()
            .local_route_for_authority_refresh(identity.account_id())
        {
            Ok(Some(card)) => crate::DefaultMailboxRoute::from_hub_card(&card)?,
            Ok(None) => self.mailbox_route()?,
            Err(error) => return Err(LocalHubCardError::from(error).into()),
        };
        match tokio::task::spawn_blocking(move || {
            app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                &mailbox,
                wall_time_ms()?,
                &mut OsEntropy,
            )
            .map_err(AccountPairingApprovalError::from)
        })
        .await
        {
            Ok(prepared) => {
                prepared?;
            }
            Err(task) => {
                return Err(self
                    .reconcile_pairing_blocking_task(PairingBlockingStage::ReadyPublication, task)
                    .await);
            }
        }
        self.refresh_pairing_routes().await.map_err(Into::into)
    }

    async fn reconcile_pairing_blocking_task(
        &mut self,
        stage: PairingBlockingStage,
        task: tokio::task::JoinError,
    ) -> AccountPairingApprovalError {
        if task.is_cancelled() {
            return AccountPairingApprovalError::BlockingTask {
                stage,
                task,
                reconciled: false,
            };
        }
        match self.refresh_pairing_routes().await {
            Ok(_) => AccountPairingApprovalError::BlockingTask {
                stage,
                task,
                reconciled: true,
            },
            Err(refresh) => AccountPairingApprovalError::BlockingTaskRefreshFailed {
                stage,
                task,
                refresh: Box::new(refresh),
            },
        }
    }

    async fn refresh_pairing_routes(
        &mut self,
    ) -> Result<AccountNetworkRefresh, AccountNetworkSupervisorError> {
        match self.refresh_after_mutation().await? {
            AccountNetworkRefresh::Deferred { failure } => {
                Err(AccountNetworkSupervisorError::RefreshDeferred { failure })
            }
            refresh => Ok(refresh),
        }
    }
}

fn clone_pairing_session_secret(qr: &PairingQrPayload) -> PairingSessionSecret {
    PairingSessionSecret::from_bytes(*qr.session_secret.as_bytes())
}

fn clone_pairing_qr(qr: &PairingQrPayload) -> PairingQrPayload {
    PairingQrPayload {
        version: qr.version,
        offer: qr.offer.clone(),
        session_secret: clone_pairing_session_secret(qr),
    }
}

enum PreparedApproval {
    /// SW-17: the offered device is already this account's.
    Approved(PairingBootstrapReport),
    Transcript(Box<crate::PreparedPairingTranscript>),
}

#[derive(Debug)]
enum PairingAuthorizationStageError {
    Authorization(Box<PairingApprovalError>),
    Activation(Box<LocalAccountActivationError>),
    AccountNotInitialized,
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

fn wall_time_ms() -> Result<u64, AccountPairingApprovalError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| match error {
        ClockError::BeforeEpoch => AccountPairingApprovalError::ClockUnavailable,
        ClockError::Overflow => AccountPairingApprovalError::ClockOverflow,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum AccountPairingApprovalError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error("pairing {stage:?} blocking task failed: {task}")]
    BlockingTask {
        stage: PairingBlockingStage,
        #[source]
        task: tokio::task::JoinError,
        reconciled: bool,
    },
    #[error(
        "pairing {stage:?} blocking task failed ({task}) and network authority refresh also failed ({refresh})"
    )]
    BlockingTaskRefreshFailed {
        stage: PairingBlockingStage,
        task: tokio::task::JoinError,
        refresh: Box<AccountNetworkSupervisorError>,
    },
    #[error(transparent)]
    RootUnlock(#[from] LocalRootUnlockError),
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    PairingClient(#[from] PairingClientError),
    #[error(transparent)]
    Approval(Box<PairingApprovalError>),
    #[error(transparent)]
    Network(#[from] AccountNetworkSupervisorError),
    #[error(
        "pairing authorization failed ({authorization}) and network authority refresh also failed ({refresh})"
    )]
    AuthorizationRefreshFailed {
        authorization: Box<PairingApprovalError>,
        refresh: Box<AccountNetworkSupervisorError>,
    },
    #[error("local account state disappeared and network authority refresh failed: {0}")]
    AccountStateRefreshFailed(Box<AccountNetworkSupervisorError>),
    #[error(
        "local account activation failed ({activation}) and network authority refresh also failed ({refresh})"
    )]
    ActivationRefreshFailed {
        activation: Box<LocalAccountActivationError>,
        refresh: Box<AccountNetworkSupervisorError>,
    },
    #[error(transparent)]
    Crypto(#[from] CryptoError),
}

impl From<PairingApprovalError> for AccountPairingApprovalError {
    fn from(error: PairingApprovalError) -> Self {
        Self::Approval(Box::new(error))
    }
}

#[cfg(all(test, windows))]
mod approver_crash_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn approve_pairing_survives_transient_activation_candidate_changed() {
        use hub_core::pairing_code::decode_pairing_qr;
        use hub_net::{EndpointConfig, EndpointMode};
        use iroh::SecretKey;

        use crate::{DefaultMailboxRoute, HubApp, InitialVaultProtector, PendingDevicePairing};

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let approver_directory = tempfile::tempdir().unwrap();
            let joiner_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap();
            let account_id = approver
                .store()
                .local_identity()
                .unwrap()
                .unwrap()
                .account_id();
            let mailbox =
                EndpointConfig::new(SecretKey::from_bytes(&[0x9c; 32]), EndpointMode::LocalOnly)
                    .bind()
                    .await
                    .unwrap();
            let mailbox_route = DefaultMailboxRoute::from_endpoint_addr(mailbox.addr()).unwrap();
            let mut supervisor = AccountNetworkSupervisor::start(
                Arc::clone(&approver),
                EndpointMode::LocalOnly,
                mailbox_route,
            )
            .await
            .unwrap();

            let initial_card = approver
                .prepared_local_hub_card(wall_time_ms().unwrap())
                .unwrap()
                .unwrap()
                .card()
                .clone();
            let initial_endpoint_id = supervisor.active_runtime().unwrap().endpoint().id();
            let initial_restart_count = supervisor.restart_count();
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = decode_pairing_qr(pending.pairing_code()).unwrap();
            let joiner_task = tokio::spawn(pending.complete());

            // Force exactly one transient CAS conflict during activation's
            // account-view rebuild -- the same shape a concurrent account-view
            // writer produces racing `activate_local_account()` inside
            // `approve_pairing`'s blocking task. Before the bounded retry in
            // `rebuild_account_view_with_candidate_retry`, this surfaced as a
            // fatal `PairingAuthorizationStageError::Activation`, which
            // `approve_pairing` then wrapped in
            // `AccountPairingApprovalError::ActivationRefreshFailed` once the
            // recovery restart also completed.
            let _forced =
                crate::account_initialization::force_activation_candidate_changed(account_id, 1);

            let approved = supervisor.approve_pairing(&qr).await.unwrap();
            assert!(matches!(
                approved.network_refresh,
                AccountNetworkRefresh::AuthorityApplied { .. }
            ));

            let authority = approver.current_manifest_authority(account_id).unwrap();
            let generation = authority
                .governance()
                .reduction()
                .devices
                .iter()
                .find(|device| device.device_id == qr.offer.initiator_device_id)
                .unwrap()
                .generations
                .last()
                .unwrap();
            assert!(generation.active);
            assert!(!generation.pending);
            assert!(generation.activation_id.is_some());
            assert_eq!(
                generation.selected_authorization_id,
                Some(approved.bootstrap.authorization_operation_id)
            );
            let published = approver
                .prepared_local_hub_card(wall_time_ms().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(
                published.card().unsigned.manifest_id,
                authority.manifest().manifest_id
            );
            assert_eq!(
                supervisor.authority_manifest_id(),
                Some(authority.manifest().manifest_id)
            );
            assert_eq!(
                supervisor.active_runtime().unwrap().endpoint().id(),
                initial_endpoint_id
            );
            assert_eq!(supervisor.restart_count(), initial_restart_count);
            assert_eq!(
                published.card().unsigned.friend_submission_secret,
                initial_card.unsigned.friend_submission_secret
            );
            assert_eq!(
                published.card().unsigned.rotation_epoch,
                initial_card.unsigned.rotation_epoch
            );
            assert_eq!(
                published.card().unsigned.mailbox_service_endpoint_id,
                initial_card.unsigned.mailbox_service_endpoint_id
            );
            let projection = approver
                .project_ready_account(account_id, wall_time_ms().unwrap())
                .unwrap();
            assert_eq!(
                projection.account.manifest_id,
                Some(authority.manifest().manifest_id)
            );
            assert_eq!(
                projection.account.friend_code,
                Some(published.friend_code().encode())
            );

            let joined = joiner_task.await.unwrap().unwrap();
            assert_eq!(joined.identity.account_id(), account_id);

            supervisor.shutdown().await.unwrap();
            mailbox.close().await;
        })
        .await
        .expect("pairing approval with a transient activation CAS conflict must not hang");
    }

    #[test]
    fn bootstrap_retries_only_transport_failures() {
        assert!(retryable_bootstrap_error(&PairingApprovalError::Network(
            PairingClientError::Timeout
        )));
        assert!(!retryable_bootstrap_error(&PairingApprovalError::Network(
            PairingClientError::EndpointMismatch
        )));
        assert!(!retryable_bootstrap_error(&PairingApprovalError::Expired));
    }

    #[tokio::test]
    async fn blocking_task_preserves_panic_join_error() {
        let join = tokio::spawn(async { panic!("pairing blocking task test panic") })
            .await
            .expect_err("task must panic");
        let error = AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::Preparation,
            task: join,
            reconciled: false,
        };

        assert!(matches!(
            error,
            AccountPairingApprovalError::BlockingTask { ref task, .. } if task.is_panic()
        ));
    }

    #[tokio::test]
    async fn blocking_task_preserves_cancelled_join_error() {
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        let join = task.await.expect_err("task must be cancelled");
        let error = AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::Preparation,
            task: join,
            reconciled: false,
        };

        assert!(matches!(
            error,
            AccountPairingApprovalError::BlockingTask { ref task, .. } if task.is_cancelled()
        ));
    }
}
