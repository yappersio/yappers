//! Pairing approval through the account network's existing endpoint.

use std::sync::Arc;

use hub_core::pairing::{
    PairingPreAuthorizationTranscript, PairingQrPayload, PairingSessionSecret,
};
use hub_crypto::{CryptoError, OsEntropy};
use hub_net::{
    AttemptRelayTrust, IrohEndpoint, IrohEndpointAddr, PairingClient, PairingClientError,
};
use hub_store::LocalIdentity;

use crate::{
    AccountNetworkRefresh, AccountNetworkSupervisor, AccountNetworkSupervisorError,
    AuthorizedPairingDevice, HubApp, LocalAccountActivationError, LocalHubCardError,
    LocalRootUnlockError, PairingApprovalError, PairingBootstrapReport, PairingComparisonDecision,
    PairingInvitationEnd, PairingInvitationHandle, PairingOrigin, PairingRootAuthorizationError,
    PairingRuntimeError,
};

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

/// An approval that reached the comparison words and waits for its person. It owns every
/// handle the second half needs and holds no lock.
pub struct BegunAccountPairingApproval {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: PairingPreAuthorizationTranscript,
    session_secret: PairingSessionSecret,
    qr: PairingQrPayload,
    comparison: crate::pairing_comparison::BegunPairingComparison,
    _code_relays: Option<AttemptRelayTrust>,
    invitation: Option<PairingInvitationHandle>,
}

impl BegunAccountPairingApproval {
    /// What the approving person reads.
    #[must_use]
    pub const fn prompt(&self) -> &crate::PairingComparisonPrompt {
        self.comparison.prompt()
    }

    /// The fixed 120 second deadline of the words.
    #[must_use]
    pub const fn deadline(&self) -> tokio::time::Instant {
        self.comparison.deadline()
    }

    /// Ends the comparison on the joiner when the host cannot continue this approval.
    pub async fn abandon(self) {
        if let Some(handle) = &self.invitation {
            handle.reject();
        }
        self.comparison.end().await;
    }

    /// The lock-free second half: takes the person's answer, ends the joiner with close code 3
    /// on a mismatch or timeout, re-checks the code and authority, and polls X2 until the joiner
    /// confirms. The caller holds no lock here.
    pub async fn finish_comparison(
        self,
        decision: Option<PairingComparisonDecision>,
    ) -> Result<ConfirmedAccountPairingApproval, AccountPairingApprovalError> {
        let invitation = self.invitation.clone();
        let result = self.finish_comparison_inner(decision).await;
        if result.is_err()
            && let Some(handle) = &invitation
        {
            handle.reject();
        }
        result
    }

    async fn finish_comparison_inner(
        self,
        decision: Option<PairingComparisonDecision>,
    ) -> Result<ConfirmedAccountPairingApproval, AccountPairingApprovalError> {
        let Self {
            app,
            identity,
            endpoint,
            destination,
            transcript,
            session_secret,
            qr,
            comparison,
            _code_relays,
            invitation,
        } = self;
        let finishing = crate::pairing_comparison::finish_comparison(comparison, decision);
        let comparison = match &invitation {
            Some(handle) => tokio::select! {
                biased;
                end = handle.ended() => {
                    end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
                    return Err(AccountPairingApprovalError::Invitation(end));
                }
                result = finishing => result?,
            },
            None => finishing.await?,
        };
        Ok(ConfirmedAccountPairingApproval {
            app,
            identity,
            endpoint,
            destination,
            transcript,
            session_secret,
            qr,
            comparison,
            _code_relays,
            invitation,
        })
    }
}

/// A confirmed comparison whose approval has not started its locked half. The joiner's tag
/// verified and the code and authority were re-checked; it holds no lock.
pub struct ConfirmedAccountPairingApproval {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    endpoint: IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: PairingPreAuthorizationTranscript,
    session_secret: PairingSessionSecret,
    qr: PairingQrPayload,
    comparison: crate::ConfirmedPairingComparison,
    _code_relays: Option<AttemptRelayTrust>,
    invitation: Option<PairingInvitationHandle>,
}

impl ConfirmedAccountPairingApproval {
    /// Ends the comparison on the joiner when the host cannot continue this approval.
    pub async fn abandon(self) {
        if let Some(handle) = &self.invitation {
            handle.reject();
        }
        end_joiner_comparison(&self.endpoint, self.destination, &self.transcript).await;
    }
}

impl AccountNetworkSupervisor {
    /// Test-only approval whose gate answers Match.
    #[cfg(all(test, windows))]
    pub(crate) async fn approve_pairing_for_test(
        &mut self,
        qr: &PairingQrPayload,
    ) -> Result<AccountPairingApprovalReport, AccountPairingApprovalError> {
        let gate = crate::pairing_comparison::testing::RecordingGate::new(vec![
            crate::PairingComparisonDecision::Match,
        ]);
        self.approve_pairing(qr, &gate).await
    }

    /// The first half: prepares the transcript, completes C1, and shows the words. It releases
    /// nothing itself; the caller drops its locks after it returns and waits for the person.
    pub async fn begin_pairing_approval(
        &mut self,
        qr: &PairingQrPayload,
        origin: PairingOrigin,
    ) -> Result<BegunAccountPairingApproval, AccountPairingApprovalError> {
        let invitation = origin.invitation().cloned();
        let result = self.begin_pairing_approval_inner(qr, origin).await;
        if result.is_err()
            && let Some(handle) = &invitation
        {
            // A failed start leaves nothing for the holder to repeat: the code ends here.
            handle.reject();
        }
        result
    }

    async fn begin_pairing_approval_inner(
        &mut self,
        qr: &PairingQrPayload,
        origin: PairingOrigin,
    ) -> Result<BegunAccountPairingApproval, AccountPairingApprovalError> {
        qr.validate_for_mode(origin.expected_mode())
            .map_err(|_| PairingRuntimeError::InvalidPairingMode)?;
        if let Some(handle) = origin.invitation()
            && qr.offer.session_id != handle.session_id()
        {
            return Err(PairingRuntimeError::InvitationSessionMismatch.into());
        }
        let invitation = origin.invitation().cloned();
        // The account runtime already owns relay fallback. Await its readiness
        // events before freezing the route in a transcript, within the QR's life.
        let remaining = qr.offer.expires_at_ms.saturating_sub(
            wall_time_ms()?.saturating_sub(hub_core::limits::ALLOWED_CLOCK_SKEW_MS),
        );
        if remaining > 0 {
            self.wait_transport_ready(std::time::Duration::from_millis(remaining.min(40_000)))
                .await?;
        }
        let app = self.shared_app();
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        // A repeated code asks the joiner to resume. It must never cause
        // the pending approval it names to be withdrawn, even after expiry.
        let check = Arc::clone(&app);
        let offer = qr.offer.clone();
        let used = tokio::task::spawn_blocking(move || {
            check
                .pairing_approval()
                .offer_was_approved(identity.account_id(), &offer)
        })
        .await
        .map_err(|task| AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::Preparation,
            task,
            reconciled: false,
        })??;
        if used {
            return Err(PairingApprovalError::CodeAlreadyUsed.into());
        }
        if let Err(error) = app.finish_pairing_withdrawals().await {
            tracing::warn!(?error, "pairing: older pending approval cleanup deferred");
        }
        // Finish a reachable creation signup before authorizing another device. Otherwise
        // creation would need that device's enrollment proof after it has gone offline.
        if let Err(error) = crate::mailbox::enrollment::resume_foreground(
            &app,
            &endpoint,
            identity.account_id(),
            &device,
        )
        .await
        {
            tracing::debug!(%error, "pairing continues with mailbox setup pending");
        }
        // R7-4: the user entered or scanned this code from another device of theirs, so the
        // relay it names is the user's own choice: trusted in privacy mode for this attempt
        // only, until it returns. An invitation code came over the network from its holder, so
        // its privacy-mode check is the registry's, not this process-wide trust.
        let code_relays = matches!(origin, PairingOrigin::ScannedOffer)
            .then(|| trust_pairing_code_relays(endpoint.id(), qr))
            .flatten();
        let now_ms = wall_time_ms()?;
        let preparing_app = Arc::clone(&app);
        let preparing_endpoint = endpoint.clone();
        let preparing_device = device.clone();
        let preparing_qr = clone_pairing_qr(qr);
        let session_secret = clone_pairing_session_secret(qr);
        let prepared = match tokio::task::spawn_blocking(move || {
            preparing_qr
                .validate_offer_shape()
                .map_err(PairingRuntimeError::from)?;
            let mut entropy = OsEntropy;
            preparing_app.prepare_local_hub_card_for_active_device(
                identity,
                &preparing_endpoint,
                &preparing_device,
                now_ms,
            )?;
            let prepared = preparing_app.prepare_pairing_transcript_for_active_device(
                identity,
                &preparing_endpoint,
                &preparing_device,
                &preparing_qr,
                now_ms,
                &mut entropy,
            )?;
            Ok::<_, AccountPairingApprovalError>(Box::new(prepared))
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
        let transcript = prepared.transcript().clone();
        let destination = prepared.destination();
        let mut entropy = OsEntropy;

        let client = PairingClient::new();
        let confirming = client.confirm_with_authority_pages(
            &endpoint,
            destination.clone(),
            &transcript,
            prepared.authority_pages(),
            &session_secret,
            device.encryption_key(),
            &mut entropy,
        );
        match &invitation {
            Some(handle) => {
                tokio::select! {
                    biased;
                    end = handle.ended() => {
                        end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
                        return Err(AccountPairingApprovalError::Invitation(end));
                    }
                    result = confirming => result.map_err(PairingApprovalError::from)?,
                }
            }
            None => confirming.await.map_err(PairingApprovalError::from)?,
        }
        let beginning = crate::pairing_comparison::begin_comparison(
            Arc::clone(&app),
            endpoint.clone(),
            destination.clone(),
            transcript.clone(),
            Arc::clone(&device),
            wall_time_ms()?,
        );
        let comparison = match &invitation {
            Some(handle) => {
                tokio::select! {
                    biased;
                    end = handle.ended() => {
                        end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
                        return Err(AccountPairingApprovalError::Invitation(end));
                    }
                    result = beginning => result?,
                }
            }
            None => beginning.await?,
        };
        Ok(BegunAccountPairingApproval {
            app,
            identity,
            endpoint,
            destination,
            transcript,
            session_secret,
            qr: clone_pairing_qr(qr),
            comparison,
            _code_relays: code_relays,
            invitation,
        })
    }

    /// The locked second half: everything from `request_authorization` to the finished bootstrap.
    /// The caller holds the network locks, so no other network command interleaves with the
    /// commit.
    pub async fn finish_pairing_approval(
        &mut self,
        confirmed: ConfirmedAccountPairingApproval,
    ) -> Result<AccountPairingApprovalReport, AccountPairingApprovalError> {
        // A finished approval is terminal on the approver whatever its outcome. A failure
        // before `mark_confirmed` already ended the code as rejected.
        let invitation = confirmed.invitation.clone();
        let result = self.finish_pairing_approval_inner(confirmed).await;
        if let Some(handle) = &invitation {
            handle.finish();
        }
        result
    }

    async fn finish_pairing_approval_inner(
        &mut self,
        confirmed: ConfirmedAccountPairingApproval,
    ) -> Result<AccountPairingApprovalReport, AccountPairingApprovalError> {
        let ConfirmedAccountPairingApproval {
            app,
            identity,
            endpoint,
            destination,
            transcript,
            session_secret,
            qr,
            comparison,
            _code_relays,
            invitation,
        } = confirmed;
        // The locked half waits for nothing. Its first statement is the one check whether the
        // code was still Claimed; an end in the gap stops the joiner with close code 3.
        if let Some(handle) = &invitation
            && !handle.mark_confirmed()
        {
            let end = handle
                .end_reason()
                .unwrap_or(PairingInvitationEnd::Rejected);
            end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
            return Err(AccountPairingApprovalError::Invitation(end));
        }
        let approval = app.pairing_approval();
        let received = match approval
            .request_authorization(
                comparison,
                &endpoint,
                destination.clone(),
                transcript.clone(),
            )
            .await
        {
            Ok(received) => received,
            Err(error) => {
                end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
                return Err(error.into());
            }
        };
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
                } else {
                    end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
                }
                return Err(error.into());
            }
        };
        #[cfg(test)]
        crate::pairing_comparison::record_root_unlock_for_test(transcript.offer.session_id);
        let root = match app.unlock_local_root_platform_user().await {
            Ok(root) => root,
            Err(error) => {
                end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
                return Err(error.into());
            }
        };
        let authorizing_app = Arc::clone(&app);
        // The checkpoint written before the authorization carries this device's checkpoint seen.
        let approver = self.active_runtime()?.signing_device();
        let authorized = match tokio::task::spawn_blocking(move || {
            let mut prepared_authorization = prepared_authorization;
            authorizing_app
                .pairing_approval()
                .checkpoint_before_authorization(&root, &approver, &mut prepared_authorization);
            let (authorized, root) = authorizing_app
                .pairing_approval()
                .authorize_with_root(root, prepared_authorization)
                .map_err(|error| PairingAuthorizationStageError::Authorization(Box::new(error)))?;
            // Keep the same crash fence as the standalone approver. A failure
            // during activation or route refresh must leave a recoverable record.
            authorizing_app.record_pairing_withdrawal(&authorized);
            #[cfg(test)]
            if crate::pairing_approval::take_failed_activation_for_test(
                authorized.device_session_id(),
            ) {
                panic!("pairing activation panic after authorization");
            }
            authorizing_app
                .activate_local_account()
                .map_err(|error| PairingAuthorizationStageError::Activation(Box::new(error)))?
                .ok_or(PairingAuthorizationStageError::AccountNotInitialized)?;
            Ok::<_, PairingAuthorizationStageError>((authorized, root))
        })
        .await
        {
            Ok(authorized) => authorized,
            Err(task) => {
                // A panic may have happened after the authorization committed. Ending the
                // joiner here would make it discard a device the account keeps; SW-17 recovery
                // finishes that session instead.
                return Err(self
                    .reconcile_pairing_blocking_task(
                        PairingBlockingStage::AuthorizationActivation,
                        task,
                    )
                    .await);
            }
        };
        let (authorized, root) = match authorized {
            Ok(authorized) => authorized,
            Err(PairingAuthorizationStageError::Authorization(error)) => {
                end_joiner_comparison(&endpoint, destination.clone(), &transcript).await;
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
        // The device is authorized: a refresh put off for a passing reason retries by itself and
        // must not report the pairing as failed while the new device joins.
        match self.refresh_pairing_routes().await {
            Err(AccountNetworkSupervisorError::RefreshDeferred { failure }) => tracing::warn!(
                ?failure,
                "device pairing: authorized; the route refresh is deferred and retried"
            ),
            refresh => {
                refresh?;
            }
        }
        let (endpoint, device) = {
            let runtime = self.active_runtime()?;
            (runtime.endpoint().clone(), runtime.signing_device())
        };
        // The refresh may have bound the runtime again: the attempt goes on there.
        let _refreshed_code_relays = trust_pairing_code_relays(endpoint.id(), &qr);
        let preparing_bootstrap_app = Arc::clone(&app);
        let preparing_authorized = authorized.clone();
        let prepared_bootstrap = match tokio::task::spawn_blocking(move || {
            preparing_bootstrap_app
                .pairing_approval()
                .prepare_bootstrap(device, &preparing_authorized)
        })
        .await
        .map_err(|task| AccountPairingApprovalError::BlockingTask {
            stage: PairingBlockingStage::BootstrapPreparation,
            task,
            reconciled: false,
        })? {
            Ok(prepared) => prepared,
            Err(error) => {
                let error = AccountPairingApprovalError::from(error);
                return match withdraw_after_pairing_error(&app, root, &authorized, error).await {
                    Ok(report) => {
                        self.finish_activated_pairing(identity, endpoint, report)
                            .await
                    }
                    Err(error) => Err(error),
                };
            }
        };
        let local_device = (identity.device_id(), identity.device_generation());
        let mut entropy = OsEntropy;
        let bootstrap = match approval
            .send_bootstrap_retrying(
                &endpoint,
                destination.clone(),
                &session_secret,
                &prepared_bootstrap,
                &mut entropy,
            )
            .await
        {
            Ok(bootstrap) => bootstrap,
            // A lost delivery or acknowledgement does not establish abandonment.
            Err(error) if crate::pairing_approval::retryable_bootstrap_error(&error) => {
                root.lock();
                return Err(error.into());
            }
            Err(error) => {
                let error = AccountPairingApprovalError::from(error);
                return match withdraw_after_pairing_error(&app, root, &authorized, error).await {
                    Ok(report) => {
                        self.finish_activated_pairing(identity, endpoint, report)
                            .await
                    }
                    Err(error) => Err(error),
                };
            }
        };
        // The joiner acknowledged its installed bootstrap: nothing is left to withdraw, so the
        // approval's root does not outlive this call.
        root.lock();
        app.clear_pairing_withdrawal(&authorized);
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

    /// A complete approval for callers that hold no lock across the human wait.
    pub async fn approve_pairing(
        &mut self,
        qr: &PairingQrPayload,
        gate: &dyn crate::PairingComparisonGate,
    ) -> Result<AccountPairingApprovalReport, AccountPairingApprovalError> {
        let begun = self
            .begin_pairing_approval(qr, PairingOrigin::ScannedOffer)
            .await?;
        let deadline = begun.deadline();
        let decision = tokio::time::timeout_at(deadline, gate.decide(begun.prompt().clone()))
            .await
            .ok();
        let confirmed = begun.finish_comparison(decision).await?;
        self.finish_pairing_approval(confirmed).await
    }

    /// Finishes an approval whose joiner activated through pairing recovery before the
    /// bootstrap error: the device is in the account, so this is the normal success report.
    async fn finish_activated_pairing(
        &mut self,
        identity: LocalIdentity,
        endpoint: IrohEndpoint,
        report: PairingBootstrapReport,
    ) -> Result<AccountPairingApprovalReport, AccountPairingApprovalError> {
        self.shared_app().note_sibling_contact(
            report.account_id,
            (identity.device_id(), identity.device_generation()),
            (report.device_id, report.device_generation),
        );
        drop(endpoint);
        let network_refresh = self.refresh_pairing_publication().await?;
        Ok(AccountPairingApprovalReport {
            bootstrap: report,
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
        match tokio::task::spawn_blocking(move || {
            app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                wall_time_ms()?,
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
        // The new device is approved and its successor card prepared: a route refresh deferred
        // by a transient store state (a publication in flight) is retried by the supervisor,
        // and never reports the finished approval as failed (0.0.1 test #80).
        match Box::pin(self.refresh_after_mutation()).await? {
            AccountNetworkRefresh::Deferred { failure } => {
                tracing::info!(
                    ?failure,
                    "device pairing: approved; the route refresh is deferred and retried"
                );
                Ok(AccountNetworkRefresh::Deferred { failure })
            }
            refresh => Ok(refresh),
        }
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
        // Boxed: the approval awaits this from many places, each holding the refresh inline.
        match Box::pin(self.refresh_after_mutation()).await? {
            AccountNetworkRefresh::Deferred { failure } => {
                Err(AccountNetworkSupervisorError::RefreshDeferred { failure })
            }
            refresh => Ok(refresh),
        }
    }
}

/// R7-4: trusts the relays `qr`, a pairing code the user entered or scanned, names on the
/// endpoint `local`, toward the joiner the code names alone, while the guard lives
/// (`hub_net::trust_relays_for_attempt`). A code whose joiner id is no endpoint id trusts
/// nothing.
fn trust_pairing_code_relays(
    local: iroh::EndpointId,
    qr: &PairingQrPayload,
) -> Option<hub_net::AttemptRelayTrust> {
    let joiner = iroh::EndpointId::from_bytes(qr.offer.initiator_endpoint_id.as_bytes()).ok()?;
    Some(hub_net::trust_relays_for_attempt(
        local,
        joiner,
        qr.offer
            .relay_urls
            .as_slice()
            .iter()
            .filter_map(|url| url.as_str().parse::<iroh::RelayUrl>().ok()),
    ))
}

fn clone_pairing_session_secret(qr: &PairingQrPayload) -> PairingSessionSecret {
    PairingSessionSecret::from_bytes(*qr.session_secret.as_bytes())
}

fn clone_pairing_qr(qr: &PairingQrPayload) -> PairingQrPayload {
    PairingQrPayload {
        ext: Default::default(),
        version: qr.version,
        offer: qr.offer.clone(),
        session_secret: clone_pairing_session_secret(qr),
    }
}

/// Tells the joiner this comparison is over, so it does not wait out its session control
/// window after it latched Confirmed.
pub(crate) async fn end_joiner_comparison(
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    transcript: &PairingPreAuthorizationTranscript,
) {
    let _ = PairingClient::new()
        .end_comparison(endpoint, destination, transcript)
        .await;
}

/// The original pairing error, with a withdrawal failure beside it when the abandoned
/// approval's pending device could not be removed. `Ok` means the joiner's activation won and
/// the approval is a success with the report this authorization would have produced.
async fn withdraw_after_pairing_error(
    app: &HubApp,
    root: hub_crypto::RootVaultSession,
    authorized: &AuthorizedPairingDevice,
    pairing: AccountPairingApprovalError,
) -> Result<PairingBootstrapReport, AccountPairingApprovalError> {
    let outcome = app
        .pairing_approval()
        .withdraw_abandoned_pairing(root, authorized)
        .await;
    if outcome.is_ok() {
        app.clear_pairing_withdrawal(authorized);
    }
    match outcome {
        Ok(crate::pairing_approval::AbandonedPairingWithdrawal::Activated) => {
            Ok(authorized.bootstrap_report())
        }
        Ok(
            crate::pairing_approval::AbandonedPairingWithdrawal::Withdrawn
            | crate::pairing_approval::AbandonedPairingWithdrawal::AlreadyRevoked,
        ) => Err(pairing),
        Err(withdrawal) => Err(AccountPairingApprovalError::PairingAndWithdrawal {
            pairing: Box::new(pairing),
            withdrawal: Box::new(withdrawal.into()),
        }),
    }
}

#[derive(Debug)]
enum PairingAuthorizationStageError {
    Authorization(Box<PairingApprovalError>),
    Activation(Box<LocalAccountActivationError>),
    AccountNotInitialized,
}

fn wall_time_ms() -> Result<u64, AccountPairingApprovalError> {
    crate::pairing_approval::wall_time_ms_or(AccountPairingApprovalError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountPairingApprovalError {
    #[error("pairing transport is not ready: {0}")]
    NetworkNotReady(#[from] crate::AccountNetworkTransportReadinessError),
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
    Comparison(#[from] crate::PairingComparisonError),
    #[error("the shown pairing code ended: {0:?}")]
    Invitation(PairingInvitationEnd),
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
    #[error(
        "pairing failed ({pairing}) and its abandoned device could not be withdrawn ({withdrawal})"
    )]
    PairingAndWithdrawal {
        pairing: Box<AccountPairingApprovalError>,
        withdrawal: Box<AccountPairingApprovalError>,
    },
}

impl From<PairingApprovalError> for AccountPairingApprovalError {
    fn from(error: PairingApprovalError) -> Self {
        Self::Approval(Box::new(error))
    }
}

#[cfg(all(test, windows))]
mod approver_crash_tests;
#[cfg(all(test, windows))]
mod comparison_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// R7-4: in privacy mode the approver trusts the relay a pairing code names, which the
    /// user entered or scanned from another device of theirs, while the attempt runs, and
    /// not once it ended, whatever the outcome.
    #[tokio::test]
    async fn a_pairing_code_relay_is_trusted_for_the_attempt_only() {
        use hub_core::{bounded::BoundedString, ids::PairingSessionId, pairing::*, wire::*};
        use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret};
        let unserved = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        // A fresh key: the relay policy is process-wide per endpoint id and any bind of that id
        // resets it, so no other test may bind this one's.
        let key = IrohEndpointSecret::generate(&mut OsEntropy).unwrap();
        let endpoint = hub_net::EndpointConfig::new(
            iroh::SecretKey::from_bytes(&key.to_bytes()),
            hub_net::EndpointMode::RelayOnly,
        )
        .relays(hub_net::RelayChoice::Custom(
            hub_net::CustomRelays::parse(&[format!("https://127.0.0.1:{unserved}")]).unwrap(),
        ))
        .test_pkarr_relays(Vec::new())
        .bind()
        .await
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let secret = IrohEndpointSecret::from_bytes([0x9e; 32]);
        let joiner_relay = "https://joiner-relay.example.org/";
        let qr = PairingQrPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            offer: PairingSessionOffer {
                version: WireVersion::new(),
                mode: PairingMode::QR,
                session_id: PairingSessionId::from_bytes([0x9f; 16]),
                expires_at_ms: wall_time_ms().unwrap() + 300_000,
                initiator_endpoint_id: secret.endpoint_id(),
                initiator_device_id: device.device_id(),
                proposed_device_generation: 1,
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                direct_addresses: PairingDirectAddresses::new(vec![]).unwrap(),
                relay_urls: PairingRelayUrls::new(vec![
                    BoundedString::new(joiner_relay.to_owned()).unwrap(),
                ])
                .unwrap(),
                initiator_nonce: PairingNonce::from_bytes([0xa0; 32]),
            },
            session_secret: PairingSessionSecret::from_bytes([0xa1; 32]),
        };
        let joiner = iroh::EndpointId::from_bytes(secret.endpoint_id().as_bytes()).unwrap();
        let code = iroh::EndpointAddr::new(joiner).with_relay_url(joiner_relay.parse().unwrap());
        let stranger = iroh::EndpointAddr::new(iroh::SecretKey::from_bytes(&[0xa2; 32]).public())
            .with_relay_url(joiner_relay.parse().unwrap());
        assert!(hub_net::names_only_untrusted_relays(endpoint.id(), &code));
        let attempt = trust_pairing_code_relays(endpoint.id(), &qr);
        assert!(attempt.is_some());
        assert!(!hub_net::names_only_untrusted_relays(endpoint.id(), &code));
        assert!(
            hub_net::names_only_untrusted_relays(endpoint.id(), &stranger),
            "only the joiner the code names may use its relay"
        );
        drop(attempt);
        assert!(hub_net::names_only_untrusted_relays(endpoint.id(), &code));
        endpoint.close().await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pairing_approval_waits_for_a_late_joiner_without_harness_retry() {
        use crate::{
            HubApp, InitialVaultProtector, PairingConfirmationService, SystemPairingClock,
        };
        use hub_core::{bounded::BoundedString, ids::PairingSessionId, pairing::*, wire::*};
        use hub_crypto::{DeviceKeyBundle, IrohEndpointSecret};
        use hub_net::{
            EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, PairingHandler,
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let owner_dir = tempfile::tempdir().unwrap();
            let joiner_dir = tempfile::tempdir().unwrap();
            let owner = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
            owner.create_seeded_account_fixture(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                InitialVaultProtector::WindowsUser,
            ).unwrap();
            let mailbox = EndpointConfig::new(iroh::SecretKey::from_bytes(&[91; 32]), EndpointMode::LocalOnly).bind().await.unwrap();
            let mut supervisor = AccountNetworkSupervisor::start(Arc::clone(&owner), EndpointMode::LocalOnly).await.unwrap();
            let joiner = Arc::new(HubApp::open(Some(joiner_dir.path())).unwrap());
            let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
            let secret = IrohEndpointSecret::from_bytes([92; 32]);
            // Reserve the advertised UDP address but do not serve QUIC yet.
            let reservation = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let address = reservation.local_addr().unwrap();
            let payload = PairingQrPayload { ext: Default::default(),
                version: WireVersion::new(),
                offer: PairingSessionOffer {
                    version: WireVersion::new(), mode: PairingMode::QR,
                    session_id: PairingSessionId::from_bytes([93; 16]),
                    expires_at_ms: wall_time_ms().unwrap() + 300_000,
                    initiator_endpoint_id: secret.endpoint_id(), initiator_device_id: device.device_id(),
                    proposed_device_generation: 1, signing_public_key: device.signing_key().public_key(),
                    encryption_public_key: device.encryption_key().public_key(),
                    direct_addresses: PairingDirectAddresses::new(vec![BoundedString::new(address.to_string()).unwrap()]).unwrap(),
                    relay_urls: PairingRelayUrls::new(vec![]).unwrap(), initiator_nonce: PairingNonce::from_bytes([94; 32]),
                },
                session_secret: PairingSessionSecret::from_bytes([95; 32]),
            };
            let qr = clone_pairing_qr(&payload);
            let service = PairingConfirmationService::with_bootstrap_store(Arc::clone(&device), secret,
                OsEntropy, SystemPairingClock::new(), joiner.shared_store());
            service.auto_match_comparisons_for_test();
            service.create_local(payload).unwrap();
            let mut approval = Box::pin(supervisor.approve_pairing_for_test(&qr));
            tokio::select! {
                result = &mut approval => panic!("approval ended before the joiner was reachable: {result:?}"),
                () = tokio::time::sleep(std::time::Duration::from_millis(200)) => {}
            }
            drop(reservation);
            let endpoint = EndpointConfig::new(iroh::SecretKey::from_bytes(&[92; 32]), EndpointMode::LocalOnly)
                .local_port(std::num::NonZeroU16::new(address.port()).unwrap()).bind().await.unwrap();
            let router = HubRouterBuilder::new(endpoint).accept_handler(HubProtocol::Pairing, PairingHandler::new(service)).unwrap().spawn().unwrap();
            let approved = approval.await.unwrap();
            assert_eq!(approved.bootstrap.device_id, device.device_id());
            assert!(joiner.store().pending_paired_identity().unwrap().is_some());
            // A closed local transport has a distinct end state, not a generic approval error.
            supervisor.active_runtime().unwrap().endpoint().close().await;
            assert!(matches!(supervisor.approve_pairing_for_test(&qr).await, Err(AccountPairingApprovalError::NetworkNotReady(_))));
            // Closing the live endpoint deliberately faults its mailbox child.
            assert_eq!(supervisor.shutdown().await.unwrap_err().failure_class(), crate::AccountNetworkFailureClass::ChildShutdown);
            router.shutdown().await.unwrap();
            mailbox.close().await;
        }).await.unwrap();
    }

    /// DEV-03: a bootstrap the joiner never acknowledges leaves no device on the approver,
    /// and the consumed code is refused on its second use.
    #[cfg(windows)]
    #[tokio::test]
    async fn an_abandoned_approval_leaves_no_device_and_consumes_the_code() {
        use crate::{DeviceAuthorityStatus, HubApp, InitialVaultProtector, PendingDevicePairing};

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let approver_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap();
            let mailbox = hub_net::EndpointConfig::new(
                iroh::SecretKey::from_bytes(&[0x7b; 32]),
                hub_net::EndpointMode::LocalOnly,
            )
            .bind()
            .await
            .unwrap();
            let mut supervisor = AccountNetworkSupervisor::start(
                Arc::clone(&approver),
                hub_net::EndpointMode::LocalOnly,
            )
            .await
            .unwrap();
            let joiner_directory = tempfile::tempdir().unwrap();
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                hub_net::EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = hub_core::pairing_code::decode_pairing_qr(
                pending.pairing_code().expect("forward pairing code"),
            )
            .unwrap();
            let joined_device = qr.offer.initiator_device_id;
            let session_id = pending.session_id();
            let joiner_task = tokio::spawn(pending.complete_with_match_for_test());

            crate::pairing_approval::fail_bootstrap_for_test(session_id);
            assert!(matches!(
                supervisor.approve_pairing_for_test(&qr).await,
                Err(AccountPairingApprovalError::Approval(error))
                    if matches!(*error, PairingApprovalError::Network(_))
            ));
            let devices = approver.devices().list().unwrap();
            assert!(
                devices.devices.iter().all(|device| {
                    device.device_id != joined_device
                        || !matches!(
                            device.status,
                            DeviceAuthorityStatus::Active | DeviceAuthorityStatus::Pending
                        )
                }),
                "an abandoned approval left a device: {:?}",
                devices.devices
            );
            assert!(
                joiner.store().local_identity().unwrap().is_none(),
                "the joiner installed an identity it never confirmed"
            );
            assert!(matches!(
                supervisor.approve_pairing_for_test(&qr).await,
                Err(AccountPairingApprovalError::Approval(error))
                    if matches!(*error, PairingApprovalError::CodeAlreadyUsed)
            ));
            joiner_task.abort();
            let _ = joiner_task.await;
            supervisor.shutdown().await.unwrap();
            mailbox.close().await;
        })
        .await
        .unwrap();
    }

    /// DEV-03: an app-password account's root is not sealed to the platform user, so the
    /// withdrawal must use the root the approval already unlocked. The stored app-password
    /// session is closed between authorization and the failed bootstrap to prove it.
    #[cfg(windows)]
    #[tokio::test]
    async fn an_abandoned_approval_of_an_app_password_account_leaves_no_device() {
        use crate::{DeviceAuthorityStatus, HubApp, PendingDevicePairing};
        use hub_crypto::VaultPassword;

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let password = VaultPassword::new("pairing-abandoned-app-password");
            let approver_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver.create_seeded_password_account_fixture(MNEMONIC, &password);
            let mailbox = hub_net::EndpointConfig::new(
                iroh::SecretKey::from_bytes(&[0x6c; 32]),
                hub_net::EndpointMode::LocalOnly,
            )
            .bind()
            .await
            .unwrap();
            let mut supervisor = AccountNetworkSupervisor::start(
                Arc::clone(&approver),
                hub_net::EndpointMode::LocalOnly,
            )
            .await
            .unwrap();
            let joiner_directory = tempfile::tempdir().unwrap();
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                hub_net::EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = hub_core::pairing_code::decode_pairing_qr(
                pending.pairing_code().expect("forward pairing code"),
            )
            .unwrap();
            let joined_device = qr.offer.initiator_device_id;
            let session_id = pending.session_id();
            let joiner_task = tokio::spawn(pending.complete_with_match_for_test());

            // The approval starts with the app-password root open (as account creation leaves
            // it); the failpoint closes it after authorization, before the bootstrap fails.
            let closed_approver = Arc::clone(&approver);
            crate::pairing_approval::fail_bootstrap_after_for_test(session_id, move || {
                closed_approver.close_app_password_root();
            });
            assert!(matches!(
                supervisor.approve_pairing_for_test(&qr).await,
                Err(AccountPairingApprovalError::Approval(error))
                    if matches!(*error, PairingApprovalError::Network(_))
            ));
            assert!(
                approver.unlock_local_root_platform_user().await.is_err(),
                "the test must leave no platform-user root to withdraw with"
            );
            let devices = approver.devices().list().unwrap();
            assert!(
                devices.devices.iter().all(|device| {
                    device.device_id != joined_device
                        || !matches!(
                            device.status,
                            DeviceAuthorityStatus::Active | DeviceAuthorityStatus::Pending
                        )
                }),
                "an abandoned app-password approval left a device: {:?}",
                devices.devices
            );
            assert!(
                joiner.store().local_identity().unwrap().is_none(),
                "the joiner installed an identity it never confirmed"
            );
            assert!(matches!(
                supervisor.approve_pairing_for_test(&qr).await,
                Err(AccountPairingApprovalError::Approval(error))
                    if matches!(*error, PairingApprovalError::CodeAlreadyUsed)
            ));
            joiner_task.abort();
            let _ = joiner_task.await;
            supervisor.shutdown().await.unwrap();
            mailbox.close().await;
        })
        .await
        .unwrap();
    }

    /// SEC-2: with the app password set and the root closed at start, the
    /// approval needs that password; with it, the approval succeeds.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_pairing_approval_with_a_closed_password_root_succeeds_with_the_password() {
        use crate::{HubApp, PendingDevicePairing};
        use hub_crypto::VaultPassword;

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let password = VaultPassword::new("pairing-closed-root");
            let approver_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver.create_seeded_password_account_fixture(MNEMONIC, &password);
            approver.close_app_password_root();
            let mut supervisor = AccountNetworkSupervisor::start(
                Arc::clone(&approver),
                hub_net::EndpointMode::LocalOnly,
            )
            .await
            .unwrap();
            assert!(matches!(
                approver.unlock_local_root_platform_user().await,
                Err(crate::LocalRootUnlockError::AppPasswordRequired)
            ));
            let root = approver
                .unlock_local_root_with_password(password, hub_core::time::unix_now_ms_saturating())
                .await
                .unwrap();
            approver.replace_app_password_open_root(Some(root));

            let joiner_directory = tempfile::tempdir().unwrap();
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                hub_net::EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = hub_core::pairing_code::decode_pairing_qr(
                pending.pairing_code().expect("forward pairing code"),
            )
            .unwrap();
            let joiner_task = tokio::spawn(pending.complete_with_match_for_test());
            supervisor.approve_pairing_for_test(&qr).await.unwrap();
            approver.close_app_password_root();
            joiner_task.abort();
            let _ = joiner_task.await;
            supervisor.shutdown().await.unwrap();
        })
        .await
        .unwrap();
    }

    #[cfg(windows)]
    async fn wait_for_device_status(
        app: &HubApp,
        device_id: hub_core::ids::DeviceId,
        status: crate::DeviceAuthorityStatus,
    ) {
        for _ in 0..4_000 {
            if app.devices().list().is_ok_and(|devices| {
                devices
                    .devices
                    .iter()
                    .any(|device| device.device_id == device_id && device.status == status)
            }) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("device {device_id:?} never reached {status:?}");
    }

    /// DEV-03: the joiner can activate through pairing recovery before the approver's own
    /// bootstrap delivery fails; the approval is then a success, not an error beside a new
    /// active device.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_bootstrap_failure_after_the_joiner_activated_through_recovery_is_a_success() {
        use crate::{DeviceAuthorityStatus, HubApp, InitialVaultProtector, PendingDevicePairing};

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(60), async {
            let approver_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap();
            let mailbox = hub_net::EndpointConfig::new(
                iroh::SecretKey::from_bytes(&[0x4d; 32]),
                hub_net::EndpointMode::LocalOnly,
            )
            .bind()
            .await
            .unwrap();
            let mut supervisor = AccountNetworkSupervisor::start(
                Arc::clone(&approver),
                hub_net::EndpointMode::LocalOnly,
            )
            .await
            .unwrap();
            let joiner_directory = tempfile::tempdir().unwrap();
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                hub_net::EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = hub_core::pairing_code::decode_pairing_qr(
                pending.pairing_code().expect("forward pairing code"),
            )
            .unwrap();
            let joined_device = qr.offer.initiator_device_id;
            let session_id = pending.session_id();
            crate::pairing_joiner::shorten_recovery_first_ask_for_test(
                session_id,
                std::time::Duration::from_millis(500),
            );
            let release = crate::pairing_approval::hold_bootstrap_for_test(session_id);
            crate::pairing_approval::fail_bootstrap_for_test(session_id);
            let joiner_task = tokio::spawn(pending.complete_with_match_for_test());
            let approval = tokio::spawn(async move {
                let result = supervisor.approve_pairing_for_test(&qr).await;
                (result, supervisor)
            });
            wait_for_device_status(&approver, joined_device, DeviceAuthorityStatus::Active).await;
            let _ = release.send(());
            let (result, supervisor) = approval.await.unwrap();
            let report = result.expect("the activation that won makes the approval a success");
            assert_eq!(report.bootstrap.device_id, joined_device);
            let joined = joiner_task.await.unwrap().unwrap();
            assert_eq!(joined.identity.device_id(), joined_device);
            assert_eq!(joined.identity.account_id(), report.bootstrap.account_id);
            assert!(
                approver
                    .devices()
                    .list()
                    .unwrap()
                    .devices
                    .iter()
                    .any(|device| {
                        device.device_id == joined_device
                            && device.status == DeviceAuthorityStatus::Active
                    })
            );
            supervisor.shutdown().await.unwrap();
            mailbox.close().await;
        })
        .await
        .unwrap();
    }

    /// r4d review (a): a panic in the authorization blocking task may happen after the
    /// authorization committed. The joiner must not be ended there; recovery finishes it.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_blocking_task_panic_after_authorization_leaves_the_device_for_recovery() {
        use crate::{DeviceAuthorityStatus, HubApp, InitialVaultProtector, PendingDevicePairing};

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(60), async {
            let approver_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap();
            let mailbox = hub_net::EndpointConfig::new(
                iroh::SecretKey::from_bytes(&[0x4e; 32]),
                hub_net::EndpointMode::LocalOnly,
            )
            .bind()
            .await
            .unwrap();
            let mut supervisor = AccountNetworkSupervisor::start(
                Arc::clone(&approver),
                hub_net::EndpointMode::LocalOnly,
            )
            .await
            .unwrap();
            let joiner_directory = tempfile::tempdir().unwrap();
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                hub_net::EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = hub_core::pairing_code::decode_pairing_qr(
                pending.pairing_code().expect("forward pairing code"),
            )
            .unwrap();
            let joined_device = qr.offer.initiator_device_id;
            let session_id = pending.session_id();
            crate::pairing_joiner::shorten_recovery_first_ask_for_test(
                session_id,
                std::time::Duration::from_millis(500),
            );
            crate::pairing_approval::fail_activation_after_authorization_for_test(session_id);
            let joiner_task = tokio::spawn(pending.complete_with_match_for_test());
            let approval = tokio::spawn(async move {
                let result = supervisor.approve_pairing_for_test(&qr).await;
                (result, supervisor)
            });
            let (result, supervisor) = approval.await.unwrap();
            assert!(matches!(
                result,
                Err(AccountPairingApprovalError::BlockingTask {
                    stage: PairingBlockingStage::AuthorizationActivation,
                    ..
                })
            ));
            assert!(approver.pairing_withdrawal_pending());
            let joined = joiner_task.await.unwrap().unwrap();
            assert_eq!(joined.identity.device_id(), joined_device);
            wait_for_device_status(&approver, joined_device, DeviceAuthorityStatus::Active).await;
            assert!(approver.finish_pairing_withdrawals().await.unwrap());
            assert!(!approver.pairing_withdrawal_pending());
            wait_for_device_status(&approver, joined_device, DeviceAuthorityStatus::Active).await;
            supervisor.shutdown().await.unwrap();
            mailbox.close().await;
        })
        .await
        .unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn approve_pairing_survives_transient_activation_candidate_changed() {
        use hub_net::{EndpointConfig, EndpointMode};
        use iroh::SecretKey;

        use crate::{HubApp, InitialVaultProtector, PendingDevicePairing};

        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
            abandon abandon abandon about";

        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let approver_directory = tempfile::tempdir().unwrap();
            let joiner_directory = tempfile::tempdir().unwrap();
            let approver = Arc::new(HubApp::open(Some(approver_directory.path())).unwrap());
            approver
                .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::WindowsUser)
                .unwrap();
            crate::friend_test_support::install_windows(&approver);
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
            let mut supervisor =
                AccountNetworkSupervisor::start(Arc::clone(&approver), EndpointMode::LocalOnly)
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
            let initial_code = approver
                .short_codes()
                .current_permanent_friend_code()
                .unwrap()
                .map(|code| code.encode());
            let joiner = Arc::new(HubApp::open(Some(joiner_directory.path())).unwrap());
            let pending = PendingDevicePairing::start(
                Arc::clone(&joiner),
                hub_net::EndpointMode::LocalOnly,
                &hub_net::RelayChoice::Default,
            )
            .await
            .unwrap();
            let qr = hub_core::pairing_code::decode_pairing_qr(
                pending.pairing_code().expect("forward pairing code"),
            )
            .unwrap();
            let joiner_task = tokio::spawn(pending.complete_with_match_for_test());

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

            let approved = supervisor.approve_pairing_for_test(&qr).await.unwrap();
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
                published.card().unsigned.rotation_epoch,
                initial_card.unsigned.rotation_epoch
            );

            let projection = approver
                .project_ready_account(account_id, wall_time_ms().unwrap())
                .unwrap();
            assert_eq!(
                projection.account.manifest_id,
                Some(authority.manifest().manifest_id)
            );
            assert_eq!(projection.account.friend_code, initial_code);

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
        use crate::pairing_approval::retryable_bootstrap_error;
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
