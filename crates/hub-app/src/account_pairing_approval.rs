//! Pairing approval through the account network's existing endpoint.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hub_core::pairing::PairingQrPayload;
use hub_crypto::{CryptoError, OsEntropy};
use hub_net::{PairingClient, PairingClientError};

use crate::{
    AccountNetworkRefresh, AccountNetworkSupervisor, AccountNetworkSupervisorError,
    LocalAccountActivationError, LocalHubCardError, LocalRootUnlockError, PairingApprovalError,
    PairingBootstrapReport, PairingRuntimeError,
};

const MAX_BOOTSTRAP_ATTEMPTS: usize = 3;
const BOOTSTRAP_RETRY_DELAY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountPairingApprovalReport {
    pub bootstrap: PairingBootstrapReport,
    pub network_refresh: AccountNetworkRefresh,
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
        let mut entropy = OsEntropy;
        let now_ms = wall_time_ms()?;
        app.prepare_local_hub_card_for_active_device(
            identity,
            &endpoint,
            &device,
            &mailbox,
            now_ms,
            &mut entropy,
        )?;
        let prepared = app.prepare_pairing_transcript_for_active_device(
            identity,
            &endpoint,
            &device,
            qr,
            now_ms,
            &mut entropy,
        )?;
        let transcript = prepared.transcript().clone();
        let destination = prepared.destination();

        PairingClient::new()
            .confirm_with_authority_pages(
                &endpoint,
                destination.clone(),
                &transcript,
                prepared.authority_pages(),
                &qr.session_secret,
                device.encryption_key(),
                &mut entropy,
            )
            .await?;
        let approval = app.pairing_approval();
        let received = approval
            .request_authorization(&endpoint, destination.clone(), transcript)
            .await?;
        let prepared_authorization = approval.prepare_root_authorization(received)?;
        let root = app.unlock_local_root_platform_user().await?;
        let authorized = match approval.authorize_with_root(root, prepared_authorization) {
            Ok(authorized) => authorized,
            Err(error) => {
                if let Err(refresh) = self.refresh_after_mutation().await {
                    return Err(AccountPairingApprovalError::AuthorizationRefreshFailed {
                        authorization: Box::new(error),
                        refresh: Box::new(refresh),
                    });
                }
                return Err(error.into());
            }
        };
        match app.activate_local_account() {
            Ok(Some(_)) => {}
            Ok(None) => {
                if let Err(refresh) = self.refresh_after_mutation().await {
                    return Err(AccountPairingApprovalError::AccountStateRefreshFailed(
                        Box::new(refresh),
                    ));
                }
                return Err(AccountPairingApprovalError::AccountNotInitialized);
            }
            Err(error) => {
                if let Err(refresh) = self.refresh_after_mutation().await {
                    return Err(AccountPairingApprovalError::ActivationRefreshFailed {
                        activation: Box::new(error),
                        refresh: Box::new(refresh),
                    });
                }
                return Err(error.into());
            }
        }

        drop(endpoint);
        let network_refresh = self.refresh_after_mutation().await?;
        let (endpoint, device) = {
            let runtime = self.active_runtime()?;
            (runtime.endpoint().clone(), runtime.signing_device())
        };
        let prepared_bootstrap = approval.prepare_bootstrap(device, &authorized)?;
        let mut attempt = 1;
        let bootstrap = loop {
            match approval
                .send_bootstrap(
                    &endpoint,
                    destination.clone(),
                    &qr.session_secret,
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
        Ok(AccountPairingApprovalReport {
            bootstrap,
            network_refresh,
        })
    }
}

fn retryable_bootstrap_error(error: &PairingApprovalError) -> bool {
    matches!(
        error,
        PairingApprovalError::Network(
            PairingClientError::Connect(_)
                | PairingClientError::Stream(_)
                | PairingClientError::Frame(_)
                | PairingClientError::Timeout
        )
    )
}

fn wall_time_ms() -> Result<u64, AccountPairingApprovalError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AccountPairingApprovalError::ClockUnavailable)?
        .as_millis();
    u64::try_from(millis).map_err(|_| AccountPairingApprovalError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountPairingApprovalError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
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
    Approval(#[from] PairingApprovalError),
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
