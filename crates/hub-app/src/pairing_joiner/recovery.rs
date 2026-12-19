use std::{future::Future, sync::Arc};

use hub_core::{
    ids::{AccountId, IrohEndpointId, PairingSessionId},
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    pairing_recovery::PairingRecoveryDeviceSelector,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, OsEntropy, VaultRecordKind,
    prepare_pairing_recovery_request, verify_account_governance_pages_for_bootstrap,
};
use hub_net::{
    EndpointBindError, EndpointHintError, EndpointMode, IrohEndpoint, PairingRecoveryClient,
    PairingRecoveryClientError, RelayChoice, endpoint_addr_from_device_route,
};
use hub_store::{
    PairingBootstrapInstallOutcome, PairingBootstrapStage, PairingBootstrapStoreError, StoreError,
    VaultAccessError, VaultKey,
};

use super::{DevicePairingProgress, DevicePairingReport};
use crate::{
    DeviceCatalogError, HubApp, PairingApproverAdmissionError, PairingCatchUpError,
    PairingRuntimeError, local_device::iroh_secret,
    pairing_admission::verified_staged_recovery_sources,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingRecoveryStatus {
    pub session_id: PairingSessionId,
    pub account_id: Option<AccountId>,
    pub stage: Option<PairingBootstrapStage>,
    pub kind: PairingRecoveryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingRecoveryKind {
    Resumable,
    DiscardRequired,
    Discarding,
}

pub struct PendingPairingRecovery {
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    endpoint: IrohEndpoint,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    verified_approver_manifest: Option<hub_core::manifest::DeviceManifest>,
    // Volatile evidence of this running attempt's successful recovery ACK.
    // Reopened attempts must still deliver their durable ACT to an active source.
    activation_acknowledged: bool,
}

impl PendingPairingRecovery {
    #[must_use]
    pub const fn session_id(&self) -> PairingSessionId {
        self.transcript.offer.session_id
    }

    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
        expected_session_id: PairingSessionId,
        relays: &RelayChoice,
    ) -> Result<Self, PairingRecoveryError> {
        let status = app
            .pairing_recovery_status()?
            .ok_or(PairingRecoveryError::Unavailable)?;
        if status.session_id != expected_session_id || status.kind != PairingRecoveryKind::Resumable
        {
            return Err(PairingRecoveryError::Unavailable);
        }
        let session_id = status.session_id;
        let paired = app
            .store()
            .bound_pairing_identity(session_id)?
            .ok_or(PairingRecoveryError::Unavailable)?;
        if paired.transcript().offer.session_id != session_id
            || Some(paired.account_id()) != status.account_id
        {
            return Err(PairingRecoveryError::IdentityMismatch);
        }
        let account_id = paired.account_id();
        let bootstrap = app.store().pairing_bootstraps().get(account_id)?;
        if bootstrap
            .as_ref()
            .is_some_and(|bootstrap| bootstrap.ready.is_some())
        {
            require_resumable_attempt(&app, session_id)?;
            let authority = app.current_manifest_authority(account_id)?;
            let observed_now_ms = super::wall_time_ms()
                .map_err(|error| PairingRecoveryError::RouteAdmission(Box::new(error)))?;
            super::admit_pending_pairing_routes(
                &app,
                &authority,
                paired.transcript(),
                observed_now_ms,
            )
            .map_err(|error| PairingRecoveryError::RouteAdmission(Box::new(error)))?;
            app.store()
                .finalize_paired_identity(paired.transcript().offer.session_id)?;
            return Err(PairingRecoveryError::AlreadyReady);
        }
        let vault = app
            .store()
            .vault()
            .unlock_exact_device_platform_user(
                VaultKey::new(account_id, VaultRecordKind::Device),
                paired.device_vault(),
            )
            .await?
            .ok_or(PairingRecoveryError::IdentityMismatch)?;
        if let Err(error) = require_resumable_attempt(&app, session_id) {
            vault.lock();
            return Err(error);
        }
        if vault.device().device_id() != paired.device_id()
            || vault.device().generation() != paired.device_generation()
            || vault.device().signing_key().public_key() != paired.signing_public_key()
            || vault.device().encryption_key().public_key() != paired.encryption_public_key()
        {
            vault.lock();
            return Err(PairingRecoveryError::IdentityMismatch);
        }
        let (device, endpoint_secret) = vault.into_parts();
        // Attended, with no fallback task: the default relays stand beside custom ones.
        let endpoint = hub_net::EndpointConfig::new(iroh_secret(&endpoint_secret), mode)
            .relays(relays.with_default_relays())
            .bind()
            .await?;
        let endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        if endpoint_id != paired.iroh_endpoint_id() {
            endpoint.close().await;
            return Err(PairingRecoveryError::IdentityMismatch);
        }
        if hub_net::wait_until_reachable_or_last_resort(
            &endpoint,
            mode,
            super::pairing_relay_wait(mode),
            &hub_net::last_resort_relay_map(),
        )
        .await
        .is_err()
        {
            endpoint.close().await;
            return Err(PairingRecoveryError::NetworkNotReady);
        }
        if let Err(error) = require_resumable_attempt(&app, session_id) {
            endpoint.close().await;
            return Err(error);
        }
        Ok(Self {
            app,
            account_id,
            device: Arc::new(device),
            endpoint,
            transcript: paired.transcript().clone(),
            proposal: paired.proposal().clone(),
            verified_approver_manifest: paired.verified_approver_manifest().cloned(),
            activation_acknowledged: false,
        })
    }

    /// SW-17: recovery for the attempt this process still runs, through its own pairing
    /// endpoint: the approver may have crashed after it authorized this device and before it
    /// sent the bootstrap, and serves the bootstrap again from its governance once back.
    pub(super) fn for_running_attempt(
        app: Arc<HubApp>,
        device: Arc<DeviceKeyBundle>,
        endpoint: IrohEndpoint,
        session_id: PairingSessionId,
    ) -> Result<Self, PairingRecoveryError> {
        let paired = app
            .store()
            .bound_pairing_identity(session_id)?
            .ok_or(PairingRecoveryError::Unavailable)?;
        let endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        if paired.transcript().offer.session_id != session_id
            || device.device_id() != paired.device_id()
            || device.generation() != paired.device_generation()
            || device.signing_key().public_key() != paired.signing_public_key()
            || device.encryption_key().public_key() != paired.encryption_public_key()
            || endpoint_id != paired.iroh_endpoint_id()
        {
            return Err(PairingRecoveryError::IdentityMismatch);
        }
        Ok(Self {
            app,
            account_id: paired.account_id(),
            device,
            endpoint,
            transcript: paired.transcript().clone(),
            proposal: paired.proposal().clone(),
            verified_approver_manifest: paired.verified_approver_manifest().cloned(),
            activation_acknowledged: false,
        })
    }

    pub(super) fn has_installed_bootstrap(&self) -> bool {
        self.app
            .store()
            .pairing_bootstraps()
            .get(self.account_id)
            .is_ok_and(|installed| {
                installed.is_some_and(|entry| entry.bundle.session_id == self.session_id())
            })
    }

    pub(super) fn note_recovery_acknowledged(&mut self) {
        self.activation_acknowledged = true;
    }

    pub async fn complete_until<C, F>(
        self,
        cancel: C,
        mut on_progress: F,
    ) -> Result<DevicePairingReport, PairingRecoveryError>
    where
        C: Future<Output = ()> + Send,
        F: FnMut(DevicePairingProgress) + Send,
    {
        tokio::pin!(cancel);
        // Cancelling an active sync or shutting down only stops the transport.
        // Discard of an unconfirmed attempt is an explicit, separate action.
        let result = tokio::select! {
            biased;
            result = self.complete_inner(&mut on_progress) => result,
            () = &mut cancel => Err(PairingRecoveryError::Cancelled),
        };
        self.app.mailbox_resources.close_from(self.endpoint.id());
        self.endpoint.close().await;
        result
    }

    pub(super) async fn complete_inner<F>(
        &self,
        on_progress: &mut F,
    ) -> Result<DevicePairingReport, PairingRecoveryError>
    where
        F: FnMut(DevicePairingProgress),
    {
        if !self.activation_acknowledged {
            // Re-send a possibly lost activation. A source may already have
            // accepted it and declined another recovery. Only a durable local
            // install can continue, and it still needs an exact signed catalog.
            match self.recover_bootstrap().await {
                Ok(()) => {}
                Err(PairingRecoveryError::SourceUnavailable(source))
                    if matches!(*source, PairingRecoverySourceError::Recovery(_))
                        && self.has_installed_bootstrap() =>
                {
                    tracing::info!("pairing: checking installed device admission with the catalog");
                }
                Err(error) => return Err(error),
            }
        }
        let bootstrap = self
            .app
            .store()
            .pairing_bootstraps()
            .get(self.account_id)?
            .ok_or(PairingRecoveryError::BootstrapMissing)?;
        let mut local_authority = self.app.current_manifest_authority(self.account_id)?;
        let mut entropy = OsEntropy;
        let mut unavailable = None;
        on_progress(DevicePairingProgress::CatchingUp);

        // Prefer the device that supplied the installation. Include only
        // current sources, even if the original bundle names a removed one.
        let devices = local_authority.manifest().id_body.active_devices.clone();
        let is_source = |device: &hub_core::manifest::ActiveDeviceEntry| {
            device.device_id == bootstrap.bundle.source_device_id
                && device.device_generation == bootstrap.bundle.source_device_generation
        };
        let active = devices.as_slice().iter();
        let mut refreshed = false;
        let sources = active
            .clone()
            .filter(|device| is_source(device))
            .chain(active.filter(|d| !is_source(d)));
        'sources: for source in sources {
            if source.device_id == self.device.device_id()
                && source.device_generation == self.device.generation()
            {
                continue;
            }
            let approver = &self.transcript.challenge;
            let source_route = if is_source(source) && bootstrap.bundle.source_route.is_some() {
                bootstrap.bundle.source_route.as_ref()
            } else if source.device_id == approver.approver_device_id
                && source.device_generation == approver.approver_device_generation
                && source.iroh_endpoint_id == approver.approver_endpoint_id
            {
                approver.approver_route.as_ref()
            } else {
                None
            };
            let destination =
                match endpoint_addr_from_device_route(source.iroh_endpoint_id, source_route) {
                    Ok(destination) => destination,
                    Err(error) => {
                        unavailable = Some(PairingRecoverySourceError::EndpointHint(error));
                        continue;
                    }
                };
            let fetched = loop {
                let result = self
                    .app
                    .device_catalog()
                    .fetch_with_authority(
                        &self.endpoint,
                        destination.clone(),
                        &self.device,
                        &local_authority,
                        source.device_id,
                        source.device_generation,
                        None,
                        &mut entropy,
                    )
                    .await;
                match result {
                    Ok(fetched) => break fetched,
                    Err(error) if !refreshed && error.source_declined() => {
                        unavailable = Some(PairingRecoverySourceError::Catalog(Box::new(error)));
                        let outcome = self
                            .refresh_installed_authority(destination.clone(), source)
                            .await;
                        let Some(authority) = refresh_for_catalog(outcome, &mut unavailable)?
                        else {
                            continue 'sources;
                        };
                        local_authority = authority;
                        refreshed = true;
                    }
                    Err(error) if error.source_is_unavailable() || error.source_declined() => {
                        unavailable = Some(PairingRecoverySourceError::Catalog(Box::new(error)));
                        continue 'sources;
                    }
                    Err(error) => return Err(PairingRecoveryError::DeviceCatalog(Box::new(error))),
                }
            };
            match self
                .app
                .pairing_catch_up()
                .complete_with_authority(
                    self.transcript.offer.session_id,
                    &self.endpoint,
                    destination,
                    &self.device,
                    &local_authority,
                    &fetched,
                    &mut entropy,
                )
                .await
            {
                Ok(catch_up) => {
                    on_progress(DevicePairingProgress::Installing);
                    let observed_now_ms = super::wall_time_ms()
                        .map_err(|error| PairingRecoveryError::RouteAdmission(Box::new(error)))?;
                    super::admit_pending_pairing_routes(
                        &self.app,
                        &local_authority,
                        &self.transcript,
                        observed_now_ms,
                    )
                    .map_err(|error| PairingRecoveryError::RouteAdmission(Box::new(error)))?;
                    let identity = self
                        .app
                        .store()
                        .finalize_paired_identity(self.transcript.offer.session_id)?;
                    return Ok(DevicePairingReport { identity, catch_up });
                }
                Err(error) if error.history_is_unavailable() => {
                    unavailable = Some(PairingRecoverySourceError::CatchUp(Box::new(error)));
                }
                Err(error) => return Err(PairingRecoveryError::CatchUp(Box::new(error))),
            }
        }

        if let Some(error) = unavailable {
            Err(PairingRecoveryError::SourceUnavailable(Box::new(error)))
        } else {
            Err(PairingRecoveryError::NoSource)
        }
    }

    /// Fetch verified governance without opening the normal Ready writer.
    /// The pairing merge checks the activation against the original install.
    async fn refresh_installed_authority(
        &self,
        destination: hub_net::IrohEndpointAddr,
        source: &hub_core::manifest::ActiveDeviceEntry,
    ) -> Result<Option<crate::CurrentManifestAuthority>, PairingRecoveryError> {
        let Ok((connection, request, pages)) = self
            .app
            .manifest_refresh()
            .fetch_same_account(
                &self.endpoint,
                destination,
                self.account_id,
                &self.device,
                source.device_id,
                source.device_generation,
                &mut OsEntropy,
            )
            .await
        else {
            return Ok(None);
        };
        let Ok(verified) = self
            .app
            .verify_same_account_manifest_refresh(connection, &request, &pages)
        else {
            return Ok(None);
        };
        let authority = crate::pairing_activation::adopt_recovered_governance(
            self.app.store(),
            self.account_id,
            &self.device,
            verified.envelopes.as_slice(),
        )
        .map_err(|error| {
            PairingRecoveryError::SourceUnavailable(Box::new(PairingRecoverySourceError::Adoption(
                Box::new(error),
            )))
        })?;
        if let Some(authority) = &authority {
            self.app
                .install_current_authority(authority)
                .map_err(|_| PairingRecoveryError::BootstrapMissing)?;
        }
        Ok(authority)
    }

    pub(super) async fn recover_bootstrap(&self) -> Result<(), PairingRecoveryError> {
        let catalog = self
            .app
            .mailbox_catalog()
            .map_err(|error| PairingRecoveryError::Mailbox(Box::new(error)))?;
        let mut already_installed = self
            .app
            .store()
            .pairing_bootstraps()
            .get(self.account_id)?
            .is_some();
        let mut activation = if already_installed {
            let (activation, authority) =
                crate::pairing_activation::activate_installed_pairing_with_pins(
                    self.app.store(),
                    self.account_id,
                    &self.device,
                    |store| catalog.pin(store).map(|pin| pin.service_key()),
                )
                .map_err(|_| PairingRecoveryError::BootstrapMissing)?;
            self.app
                .install_current_authority(&authority)
                .map_err(|_| PairingRecoveryError::BootstrapMissing)?;
            Some(activation)
        } else {
            None
        };
        let manifest = self
            .verified_approver_manifest
            .as_ref()
            .ok_or(PairingRecoveryError::VerifiedManifestMissing)?;
        let sources = verified_staged_recovery_sources(
            &self.transcript,
            manifest,
            self.device.device_id(),
            self.device.generation(),
        )?;
        if sources.is_empty() {
            return Err(PairingRecoveryError::NoSource);
        }

        let client = PairingRecoveryClient::new();
        let mut unavailable = None;
        for source in sources {
            let source_route = (source.device_id == self.transcript.challenge.approver_device_id
                && source.device_generation
                    == self.transcript.challenge.approver_device_generation)
                .then_some(self.transcript.challenge.approver_route.as_ref())
                .flatten();
            let destination =
                match endpoint_addr_from_device_route(source.iroh_endpoint_id, source_route) {
                    Ok(destination) => destination,
                    Err(error) => {
                        note_failure(
                            &mut unavailable,
                            PairingRecoverySourceError::EndpointHint(error),
                        );
                        continue;
                    }
                };
            let source_selector = PairingRecoveryDeviceSelector {
                account_id: self.account_id,
                device_id: source.device_id,
                device_generation: source.device_generation,
            };
            let mut entropy = OsEntropy;
            let prepared = prepare_pairing_recovery_request(
                &self.device,
                &self.transcript,
                &self.proposal,
                source_selector,
                source.iroh_endpoint_id,
                &mut entropy,
            )?
            .with_activation(activation.clone());
            let session = match client
                .begin(
                    &self.endpoint,
                    destination,
                    &self.device,
                    prepared,
                    source.signing_public_key,
                    &mut entropy,
                )
                .await
            {
                Ok(session) => session,
                Err(PairingRecoveryClientError::Withdrawn) => {
                    return Err(PairingRecoveryError::Withdrawn);
                }
                Err(PairingRecoveryClientError::Entropy(error)) => return Err(error.into()),
                Err(error) => {
                    note_failure(
                        &mut unavailable,
                        PairingRecoverySourceError::Recovery(Box::new(error)),
                    );
                    continue;
                }
            };
            let verified = match verify_account_governance_pages_for_bootstrap(
                session.opened().bundle(),
                session.opened().metadata().bootstrap_hash,
                session.governance_request(),
                session.governance_pages(),
            ) {
                Ok(verified) => verified,
                Err(error) => {
                    note_failure(
                        &mut unavailable,
                        PairingRecoverySourceError::Governance(error),
                    );
                    continue;
                }
            };
            let governance = verified.into_assembled().envelopes;
            let outcome = if already_installed {
                // The installed device keeps its install, and adopts the source's verified
                // governance: the source may hold newer operations, and catch-up asks under
                // the exact manifest the source holds.
                if let Err(error) = crate::pairing_activation::adopt_recovered_governance(
                    self.app.store(),
                    self.account_id,
                    &self.device,
                    governance.as_slice(),
                ) {
                    note_failure(
                        &mut unavailable,
                        PairingRecoverySourceError::Adoption(Box::new(error)),
                    );
                    continue;
                }
                PairingBootstrapInstallOutcome::AlreadyInstalled
            } else {
                self.app
                    .store()
                    .pairing_bootstraps()
                    .install_opened_recovery_for_pending_identity_platform_user(
                        session.opened(),
                        governance.as_slice(),
                    )
                    .await?
            };
            match outcome {
                PairingBootstrapInstallOutcome::Installed
                | PairingBootstrapInstallOutcome::AlreadyInstalled => {
                    let (installed_activation, authority) =
                        crate::pairing_activation::activate_installed_pairing_with_pins(
                            self.app.store(),
                            self.account_id,
                            &self.device,
                            |store| catalog.pin(store).map(|pin| pin.service_key()),
                        )
                        .map_err(|_| PairingRecoveryError::BootstrapMissing)?;
                    self.app
                        .install_current_authority(&authority)
                        .map_err(|_| PairingRecoveryError::BootstrapMissing)?;
                    already_installed = true;
                    activation = Some(installed_activation);
                    let accepted_activation = activation
                        .as_ref()
                        .ok_or(PairingRecoveryError::BootstrapMissing)?;
                    match session.acknowledge(&self.device, accepted_activation).await {
                        Ok(_) => return Ok(()),
                        Err(error) => {
                            note_failure(
                                &mut unavailable,
                                PairingRecoverySourceError::Recovery(Box::new(error)),
                            );
                            continue;
                        }
                    }
                }
            }
        }

        Err(PairingRecoveryError::SourceUnavailable(Box::new(
            unavailable.unwrap_or(PairingRecoverySourceError::Unavailable),
        )))
    }
}

impl HubApp {
    pub fn pairing_recovery_status(
        &self,
    ) -> Result<Option<PairingRecoveryStatus>, PairingRecoveryError> {
        let Some(snapshot) = self.store().pairing_attempt_recovery_snapshot()? else {
            return Ok(None);
        };
        Ok(Some(PairingRecoveryStatus {
            session_id: snapshot.session_id,
            account_id: snapshot.account_id,
            stage: snapshot.stage,
            kind: if snapshot.discarding {
                PairingRecoveryKind::Discarding
            } else if snapshot.resumable {
                PairingRecoveryKind::Resumable
            } else {
                PairingRecoveryKind::DiscardRequired
            },
        }))
    }
}

fn require_resumable_attempt(
    app: &HubApp,
    session_id: PairingSessionId,
) -> Result<(), PairingRecoveryError> {
    match app.pairing_recovery_status()? {
        Some(status)
            if status.session_id == session_id && status.kind == PairingRecoveryKind::Resumable =>
        {
            Ok(())
        }
        _ => Err(PairingRecoveryError::Unavailable),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRecoveryError {
    /// The authenticated source reports a revocation of this exact proposal.
    #[error("pairing approval withdrawn")]
    Withdrawn,
    /// Explicit local service trust could not be captured for this recovery.
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    #[error("the network is not ready for pairing recovery yet")]
    NetworkNotReady,
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error("no quarantined paired identity is available")]
    Unavailable,
    #[error("pairing bootstrap is missing")]
    BootstrapMissing,
    #[error("paired identity is already ready")]
    AlreadyReady,
    #[error("paired vault identity does not match its pending journal")]
    IdentityMismatch,
    #[error("paired identity holds no verified approver manifest")]
    VerifiedManifestMissing,
    #[error("no authorized catch-up source exists")]
    NoSource,
    #[error("authorized catch-up sources are unavailable")]
    SourceUnavailable(#[source] Box<PairingRecoverySourceError>),
    #[error("pairing recovery was cancelled")]
    Cancelled,
    #[error("pairing recovery route admission failed: {0}")]
    RouteAdmission(#[source] Box<super::DevicePairingError>),
    #[error(transparent)]
    EndpointBind(#[from] EndpointBindError),
    #[error(transparent)]
    EndpointHint(#[from] EndpointHintError),
    #[error(transparent)]
    Vault(#[from] VaultAccessError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Admission(#[from] PairingApproverAdmissionError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Bootstrap(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    Runtime(#[from] PairingRuntimeError),
    #[error(transparent)]
    DeviceCatalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    CatchUp(Box<PairingCatchUpError>),
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRecoverySourceError {
    #[error("pairing recovery source is unavailable")]
    Unavailable,
    #[error(transparent)]
    EndpointHint(EndpointHintError),
    #[error(transparent)]
    Recovery(Box<PairingRecoveryClientError>),
    #[error(transparent)]
    Governance(CryptoError),
    #[error(transparent)]
    Adoption(Box<crate::PairingRootAuthorizationError>),
    #[error(transparent)]
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    CatchUp(Box<PairingCatchUpError>),
}

// Keep failures local to the source that produced them.
fn refresh_for_catalog(
    result: Result<Option<crate::CurrentManifestAuthority>, PairingRecoveryError>,
    unavailable: &mut Option<PairingRecoverySourceError>,
) -> Result<Option<crate::CurrentManifestAuthority>, PairingRecoveryError> {
    match result {
        Err(PairingRecoveryError::SourceUnavailable(reason)) => {
            *unavailable = Some(*reason);
            Ok(None)
        }
        other => other,
    }
}

fn note_failure(last: &mut Option<PairingRecoverySourceError>, error: PairingRecoverySourceError) {
    // A failed exchange lets an installed joiner ask for an exact catalog.
    // A later sibling's unrelated failure must not erase that opportunity.
    if !matches!(last, Some(PairingRecoverySourceError::Recovery(_))) {
        *last = Some(error);
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    fn invalid_governance() -> PairingRecoverySourceError {
        PairingRecoverySourceError::Adoption(Box::new(
            crate::PairingRootAuthorizationError::AuthorizationRejected,
        ))
    }

    #[test]
    fn review_unmergeable_first_sibling_leaves_the_second_available() {
        let fixture = crate::pairing_authorization::tests::Fixture::new();
        let (_dir, store) = fixture.store();
        let app = HubApp::from_shared_store(Arc::new(store));
        let next = app
            .current_manifest_authority(fixture.root().account_id())
            .unwrap();
        let choices = [
            Err(PairingRecoveryError::SourceUnavailable(Box::new(
                invalid_governance(),
            ))),
            Ok(Some(next)),
        ];
        let mut accepted = None;
        let mut unavailable = None;
        for (index, result) in choices.into_iter().enumerate() {
            if refresh_for_catalog(result, &mut unavailable)
                .expect("one declined catalog cannot end resume")
                .is_some()
            {
                accepted = Some(index);
                break;
            }
        }
        assert_eq!(accepted, Some(1));
        assert!(matches!(
            unavailable,
            Some(PairingRecoverySourceError::Adoption(_))
        ));
    }

    #[test]
    fn review_later_adoption_failure_cannot_hide_the_approvers_catalog_fallback() {
        for first in [false, true] {
            let mut unavailable = None;
            let refused = PairingRecoverySourceError::Recovery(Box::new(
                PairingRecoveryClientError::Unavailable,
            ));
            let bad = invalid_governance();
            for failure in if first {
                [refused, bad]
            } else {
                [bad, refused]
            } {
                note_failure(&mut unavailable, failure);
            }
            assert!(matches!(
                unavailable,
                Some(PairingRecoverySourceError::Recovery(_))
            ));
        }
    }
}

#[cfg(all(test, windows))]
mod activation_resume_tests;
