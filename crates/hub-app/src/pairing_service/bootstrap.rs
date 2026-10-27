use std::fmt;

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernanceRequest, AccountGovernanceRequestUnsigned,
    },
    pairing::PairingPreAuthorizationTranscript,
    pairing_bootstrap::{
        PairingBootstrapConfirmation, PairingBootstrapEnvelope, derive_pairing_bootstrap_hash,
    },
    wire::{AccountGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{
    EntropySource, OpenedPairingBootstrap, PairingExporterSecret, open_pairing_bootstrap,
    seal_pairing_bootstrap_confirmation, verify_account_governance_pages,
};
use hub_net::{
    AuthenticatedTransportPeer, PairingBootstrapDelivery, PairingBootstrapService,
    PairingServiceError, PreparedPairingBootstrap,
};
use hub_viewbase::validate_complete_governance;

use super::{
    AuthenticatedPairingHandoff, PairingBootstrapInstalled, PairingClock,
    PairingConfirmationService, PairingConfirmationServiceError, prune_authenticated,
};

pub struct PendingPairingBootstrap {
    handoff: Option<AuthenticatedPairingHandoff>,
    transcript: PairingPreAuthorizationTranscript,
    exporter_secret: PairingExporterSecret,
    request: AccountGovernanceRequest,
    opened: Option<OpenedPairingBootstrap>,
    authority: Option<crate::CurrentManifestAuthority>,
    handoff_stage: BootstrapHandoffStage,
    installed: bool,
    activation: Option<hub_core::governance::GovernanceEnvelope>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BootstrapHandoffStage {
    AwaitingInstall,
    Installed,
}

impl fmt::Debug for PendingPairingBootstrap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingPairingBootstrap")
            .field("session_id", &self.transcript.offer.session_id)
            .field("installed", &self.installed)
            .field("state", &"[REDACTED]")
            .finish()
    }
}

struct BootstrapHandoffGuard<'a, E: EntropySource, C: PairingClock> {
    service: &'a PairingConfirmationService<E, C>,
    handoff: Option<AuthenticatedPairingHandoff>,
    stage: BootstrapHandoffStage,
}

impl<'a, E, C> BootstrapHandoffGuard<'a, E, C>
where
    E: EntropySource,
    C: PairingClock,
{
    fn new(
        service: &'a PairingConfirmationService<E, C>,
        handoff: AuthenticatedPairingHandoff,
        stage: BootstrapHandoffStage,
    ) -> Self {
        Self {
            service,
            handoff: Some(handoff),
            stage,
        }
    }

    fn take(&mut self) -> AuthenticatedPairingHandoff {
        self.handoff
            .take()
            .expect("bootstrap handoff guard is consumed once")
    }
}

impl<E, C> Drop for BootstrapHandoffGuard<'_, E, C>
where
    E: EntropySource,
    C: PairingClock,
{
    fn drop(&mut self) {
        if let Some(handoff) = self.handoff.take() {
            self.service
                .finish_bootstrap_handoff(handoff, Some(self.stage));
        }
    }
}

impl<E, C> PairingBootstrapService for PairingConfirmationService<E, C>
where
    E: EntropySource + Send + 'static,
    C: PairingClock,
{
    type BootstrapPending = PendingPairingBootstrap;

    async fn bootstrap_transcript(
        &self,
        peer: AuthenticatedTransportPeer,
        session_id: hub_core::ids::PairingSessionId,
    ) -> Result<PairingPreAuthorizationTranscript, PairingServiceError> {
        self.bootstrap_transcript_for_peer(peer, session_id)
            .map_err(super::rejected("bootstrap transcript"))
    }

    async fn prepare_bootstrap(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        envelope: PairingBootstrapEnvelope,
    ) -> Result<PreparedPairingBootstrap<Self::BootstrapPending>, PairingServiceError> {
        self.prepare_bootstrap_for_peer(peer, transcript, exporter_secret, envelope)
            .map_err(super::rejected("prepare bootstrap"))
    }

    async fn verify_bootstrap_pages(
        &self,
        pending: &mut Self::BootstrapPending,
        pages: Vec<AccountGovernancePage>,
    ) -> Result<(), PairingServiceError> {
        self.verify_bootstrap_pages_for_install(pending, pages)
            .await
            .map_err(super::rejected("verify bootstrap pages"))
    }

    async fn install_bootstrap(
        &self,
        pending: &mut Self::BootstrapPending,
    ) -> Result<(), PairingServiceError> {
        self.install_verified_bootstrap(pending)
            .await
            .map_err(super::rejected("install bootstrap"))
    }

    async fn prepare_bootstrap_confirmation(
        &self,
        pending: &mut Self::BootstrapPending,
    ) -> Result<PairingBootstrapConfirmation, PairingServiceError> {
        self.seal_installed_bootstrap_confirmation(pending)
            .map_err(super::rejected("bootstrap confirmation"))
    }

    fn finalize_bootstrap(
        &self,
        mut pending: Self::BootstrapPending,
        delivery: PairingBootstrapDelivery,
    ) {
        let install_event = matches!(&delivery, PairingBootstrapDelivery::Acknowledged)
            .then(|| {
                pending
                    .handoff
                    .as_mut()
                    .filter(|handoff| pending.installed && handoff.bootstrap_install_event_pending)
                    .map(|handoff| {
                        handoff.bootstrap_install_event_pending = false;
                        PairingBootstrapInstalled {
                            account_id: pending
                                .opened
                                .as_ref()
                                .expect("installed bootstrap retains opened bundle")
                                .bundle()
                                .manifest
                                .id_body
                                .account_id,
                            transcript: pending.transcript.clone(),
                            authority: pending
                                .authority
                                .as_ref()
                                .expect("installed bootstrap retains validated authority")
                                .clone(),
                        }
                    })
            })
            .flatten();
        let restore = match delivery {
            PairingBootstrapDelivery::FailedBeforeInstall if !pending.installed => {
                Some(pending.handoff_stage)
            }
            PairingBootstrapDelivery::FailedAfterInstall if pending.installed => {
                Some(BootstrapHandoffStage::Installed)
            }
            PairingBootstrapDelivery::Acknowledged if pending.installed => None,
            _ => None,
        };
        if let Some(handoff) = pending.handoff.take() {
            self.finish_bootstrap_handoff(handoff, restore);
        }
        if let Some(event) = install_event {
            let _ = self.bootstrap_installs.send(event);
        }
    }
}

impl<E, C> PairingConfirmationService<E, C>
where
    E: EntropySource,
    C: PairingClock,
{
    fn bootstrap_transcript_for_peer(
        &self,
        peer: AuthenticatedTransportPeer,
        session_id: hub_core::ids::PairingSessionId,
    ) -> Result<PairingPreAuthorizationTranscript, PairingConfirmationServiceError> {
        if self.bootstrap_store.is_none() {
            return Err(PairingConfirmationServiceError::BootstrapDisabled);
        }
        let now = self.clock.now();
        let mut state = self.lock_state()?;
        prune_authenticated(&mut state.authenticated, now.monotonic_ms());
        prune_authenticated(&mut state.installed_bootstraps, now.monotonic_ms());
        let handoff = state
            .authenticated
            .get(&session_id)
            .or_else(|| state.installed_bootstraps.get(&session_id))
            .ok_or(PairingConfirmationServiceError::MissingAuthenticatedHandoff)?;
        validate_handoff(peer, &handoff.claim, handoff.claim.transcript())?;
        Ok(handoff.claim.transcript().clone())
    }

    fn prepare_bootstrap_for_peer(
        &self,
        peer: AuthenticatedTransportPeer,
        transcript: PairingPreAuthorizationTranscript,
        exporter_secret: PairingExporterSecret,
        envelope: PairingBootstrapEnvelope,
    ) -> Result<PreparedPairingBootstrap<PendingPairingBootstrap>, PairingConfirmationServiceError>
    {
        if self.bootstrap_store.is_none() {
            return Err(PairingConfirmationServiceError::BootstrapDisabled);
        }
        let now = self.clock.now();
        let (handoff, handoff_stage, nonce) = {
            let mut state = self.lock_state()?;
            prune_authenticated(&mut state.authenticated, now.monotonic_ms());
            prune_authenticated(&mut state.installed_bootstraps, now.monotonic_ms());
            let session_id = transcript.offer.session_id;
            let (handoff, handoff_stage) = state
                .authenticated
                .get(&session_id)
                .map(|handoff| (handoff, BootstrapHandoffStage::AwaitingInstall))
                .or_else(|| {
                    state
                        .installed_bootstraps
                        .get(&session_id)
                        .map(|handoff| (handoff, BootstrapHandoffStage::Installed))
                })
                .ok_or(PairingConfirmationServiceError::MissingAuthenticatedHandoff)?;
            validate_handoff(peer, &handoff.claim, &transcript)?;
            let mut nonce = [0_u8; 32];
            state
                .entropy
                .fill(&mut nonce)
                .map_err(hub_crypto::CryptoError::from)?;
            let handoff = match handoff_stage {
                BootstrapHandoffStage::AwaitingInstall => state.authenticated.remove(&session_id),
                BootstrapHandoffStage::Installed => state.installed_bootstraps.remove(&session_id),
            }
            .expect("validated bootstrap handoff remains present");
            let inserted = state.bootstrapping.insert(session_id);
            debug_assert!(inserted);
            (handoff, handoff_stage, nonce)
        };
        let mut guard = BootstrapHandoffGuard::new(self, handoff, handoff_stage);
        let opened = open_pairing_bootstrap(
            self.initiator.encryption_key(),
            &guard
                .handoff
                .as_ref()
                .expect("bootstrap handoff remains guarded")
                .session_secret,
            &exporter_secret,
            &transcript,
            &envelope,
        )?;
        let bundle = opened.bundle().clone();
        let bootstrap_hash = derive_pairing_bootstrap_hash(&bundle)
            .map_err(|_| PairingConfirmationServiceError::InvalidBootstrap)?;
        let request =
            self.initiator
                .sign_account_governance_request(AccountGovernanceRequestUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: bundle.manifest.id_body.account_id,
                    target_manifest_id: bundle.manifest.manifest_id,
                    target_heads: bundle.catch_up.governance_heads.clone(),
                    bootstrap_hash,
                    requester_device_id: self.initiator.device_id(),
                    requester_device_generation: self.initiator.generation(),
                    requester_manifest_id: bundle.manifest.manifest_id,
                    initiator_endpoint_id: transcript.offer.initiator_endpoint_id,
                    responder_endpoint_id: peer.endpoint_id(),
                    request_nonce: AccountGovernanceRequestNonce::from_bytes(nonce),
                    limit: bundle.catch_up.governance_page_records,
                })?;
        let pending = PendingPairingBootstrap {
            handoff: Some(guard.take()),
            transcript,
            exporter_secret,
            request: request.clone(),
            opened: Some(opened),
            authority: None,
            handoff_stage,
            installed: false,
            activation: None,
        };
        Ok(PreparedPairingBootstrap::new(request, bundle, pending))
    }

    async fn verify_bootstrap_pages_for_install(
        &self,
        pending: &mut PendingPairingBootstrap,
        pages: Vec<AccountGovernancePage>,
    ) -> Result<(), PairingConfirmationServiceError>
    where
        E: Send + 'static,
    {
        if pending.authority.is_some() {
            return Err(PairingConfirmationServiceError::InvalidBootstrapState);
        }
        let opened = pending
            .opened
            .take()
            .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?;
        let request = pending.request.clone();
        let (opened, authority) = tokio::task::spawn_blocking(move || {
            verify_bootstrap_governance(opened, &request, &pages)
        })
        .await
        .map_err(|error| {
            tracing::debug!(?error, "pairing: the bootstrap verification task failed");
            PairingConfirmationServiceError::InvalidBootstrap
        })??;
        pending.opened = Some(opened);
        pending.authority = Some(authority);

        Ok(())
    }

    fn seal_installed_bootstrap_confirmation(
        &self,
        pending: &PendingPairingBootstrap,
    ) -> Result<PairingBootstrapConfirmation, PairingConfirmationServiceError> {
        if !pending.installed {
            return Err(PairingConfirmationServiceError::InvalidBootstrapState);
        }
        let mut state = self.lock_state()?;
        let handoff = pending
            .handoff
            .as_ref()
            .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?;
        seal_pairing_bootstrap_confirmation(
            &handoff.session_secret,
            &pending.exporter_secret,
            &pending.transcript,
            pending
                .opened
                .as_ref()
                .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?,
            pending
                .activation
                .as_ref()
                .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?,
            &mut state.entropy,
        )
        .map_err(PairingConfirmationServiceError::Crypto)
    }

    async fn install_verified_bootstrap(
        &self,
        pending: &mut PendingPairingBootstrap,
    ) -> Result<(), PairingConfirmationServiceError> {
        if pending.installed {
            return Err(PairingConfirmationServiceError::InvalidBootstrapState);
        }
        let store = self
            .bootstrap_store
            .as_ref()
            .ok_or(PairingConfirmationServiceError::BootstrapDisabled)?;
        let opened = pending
            .opened
            .as_ref()
            .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?;
        let authority = pending
            .authority
            .as_ref()
            .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?;
        match store
            .pairing_bootstraps()
            .install_opened_for_pending_identity_platform_user(opened, authority.operations())
            .await
        {
            Err(hub_store::PairingBootstrapStoreError::InstallConflict)
                if holds_same_authorization(store, opened.bundle())? =>
            {
                // SW-17: another bundle for this very authorization is installed already --
                // through pairing recovery, while this approver was slow. This device holds the
                // device the bundle authorizes, so the delivery is confirmed, not failed. A
                // recovery install sends no install event and its acknowledgement may not reach
                // this approver, so the event goes out with this confirmation: the running
                // attempt then catches up from the approver.
                hub_store::PairingBootstrapInstallOutcome::AlreadyInstalled
            }
            outcome => outcome?,
        };
        let (activation, active_authority) =
            crate::pairing_activation::activate_installed_pairing_with_pins(
                store,
                opened.manifest().id_body.account_id,
                &self.initiator,
                |store| self.mailbox_catalog.pin(store).map(|pin| pin.service_key()),
            )
            .map_err(|_| PairingConfirmationServiceError::InvalidBootstrap)?;
        pending.activation = Some(activation);
        pending.authority = Some(active_authority);
        pending.installed = true;
        pending
            .handoff
            .as_mut()
            .ok_or(PairingConfirmationServiceError::InvalidBootstrapState)?
            .bootstrap_install_event_pending = true;
        Ok(())
    }

    fn finish_bootstrap_handoff(
        &self,
        handoff: AuthenticatedPairingHandoff,
        restore: Option<BootstrapHandoffStage>,
    ) {
        let now = self.clock.now();
        if let Ok(mut state) = self.lock_state() {
            let session_id = handoff.claim.transcript().offer.session_id;
            let removed = state.bootstrapping.remove(&session_id);
            debug_assert!(removed);
            prune_authenticated(&mut state.authenticated, now.monotonic_ms());
            prune_authenticated(&mut state.installed_bootstraps, now.monotonic_ms());
            if handoff.claim.is_expired(now.monotonic_ms()) {
                return;
            }
            match restore {
                Some(BootstrapHandoffStage::AwaitingInstall) => {
                    let replaced = state.authenticated.insert(session_id, handoff);
                    debug_assert!(replaced.is_none());
                }
                Some(BootstrapHandoffStage::Installed) => {
                    let replaced = state.installed_bootstraps.insert(session_id, handoff);
                    debug_assert!(replaced.is_none());
                }
                None => {}
            }
        }
    }
}

fn validate_handoff(
    peer: AuthenticatedTransportPeer,
    claim: &crate::AuthenticatedPairingClaim,
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<(), PairingConfirmationServiceError> {
    if claim.transcript() != transcript
        || transcript.offer.session_id != claim.transcript().offer.session_id
        || peer.endpoint_id() != transcript.challenge.approver_endpoint_id
    {
        return Err(PairingConfirmationServiceError::AuthenticatedPeerMismatch);
    }
    Ok(())
}

fn verify_bootstrap_governance(
    opened: OpenedPairingBootstrap,
    request: &AccountGovernanceRequest,
    pages: &[AccountGovernancePage],
) -> Result<
    (OpenedPairingBootstrap, crate::CurrentManifestAuthority),
    PairingConfirmationServiceError,
> {
    let verified = verify_account_governance_pages(&opened, request, pages)?;
    let assembled = verified.into_assembled();
    let bundle = opened.bundle();
    let complete = validate_complete_governance(
        bundle.manifest.id_body.account_id,
        assembled.envelopes.as_slice(),
    )
    .map_err(|_| PairingConfirmationServiceError::InvalidBootstrap)?;
    if !complete.reduction().rejected.is_empty()
        || complete.reduction().accepted.len() != assembled.envelopes.len()
        || complete
            .authority_snapshot()
            .map_err(|_| PairingConfirmationServiceError::InvalidBootstrap)?
            .manifest()
            != &bundle.manifest
        || !assembled.envelopes.iter().any(|operation| {
            operation.unsigned.governance_op_id == bundle.authorization_operation_id
                && operation == &bundle.authorization_operation
        })
    {
        return Err(PairingConfirmationServiceError::InvalidBootstrap);
    }
    let authority = crate::CurrentManifestAuthority::from_validated(
        bundle.manifest.clone(),
        assembled.envelopes,
        complete,
    )
    .map_err(|_| PairingConfirmationServiceError::InvalidBootstrap)?;
    Ok((opened, authority))
}

/// Whether the installed bootstrap of `bundle`'s account is for the same pairing session,
/// transcript and authorization: the same device, admitted by the same root operation.
fn holds_same_authorization(
    store: &hub_store::Store,
    bundle: &hub_core::pairing_bootstrap::PairingBootstrapBundle,
) -> Result<bool, PairingConfirmationServiceError> {
    let manifest = bundle
        .manifest
        .decode()
        .map_err(|_| PairingConfirmationServiceError::InvalidBootstrap)?;
    Ok(store
        .pairing_bootstraps()
        .get(manifest.id_body.account_id)?
        .is_some_and(|installed| {
            installed.bundle.session_id == bundle.session_id
                && installed.bundle.transcript_digest == bundle.transcript_digest
                && installed.bundle.authorization_operation_id == bundle.authorization_operation_id
                && installed.bundle.authorization_operation == bundle.authorization_operation
        }))
}
