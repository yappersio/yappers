use std::{future::Future, sync::Arc};

use hub_core::{
    ids::{AccountId, IrohEndpointId},
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    pairing_recovery::PairingRecoveryDeviceSelector,
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, OsEntropy, VaultRecordKind,
    prepare_pairing_recovery_request, verify_account_governance_pages_for_bootstrap,
    verify_transport_binding,
};
use hub_net::{
    EndpointBindError, EndpointHintError, EndpointMode, IrohEndpoint, PairingRecoveryClient,
    PairingRecoveryClientError, endpoint_addr_from_hints,
};
use hub_store::{
    PairingBootstrapInstallOutcome, PairingBootstrapStage, PairingBootstrapStoreError, StoreError,
    TransportBindingSelector, TransportBindingStoreError, VaultAccessError, VaultKey,
};

use super::{DevicePairingProgress, DevicePairingReport};
use crate::{
    DeviceCatalogError, HubApp, PairingApproverAdmissionError, PairingCatchUpError,
    PairingRuntimeError, local_device::iroh_secret,
    pairing_admission::verified_staged_recovery_sources,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingRecoveryStatus {
    pub account_id: AccountId,
    pub stage: Option<PairingBootstrapStage>,
}

pub struct PendingPairingRecovery {
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    endpoint: IrohEndpoint,
    transcript: PairingPreAuthorizationTranscript,
    proposal: PairingAuthorizationProposal,
    verified_approver_manifest: Option<hub_core::manifest::DeviceManifest>,
}

impl PendingPairingRecovery {
    pub async fn start(app: Arc<HubApp>, mode: EndpointMode) -> Result<Self, PairingRecoveryError> {
        let paired = app
            .store()
            .pending_paired_identity()?
            .ok_or(PairingRecoveryError::Unavailable)?;
        let account_id = paired.account_id();
        let bootstrap = app.store().pairing_bootstraps().get(account_id)?;
        if bootstrap
            .as_ref()
            .is_some_and(|bootstrap| bootstrap.ready.is_some())
        {
            app.store().finalize_paired_identity()?;
            return Err(PairingRecoveryError::AlreadyReady);
        }
        let vault = app
            .store()
            .vault()
            .unlock_device_platform_user(VaultKey::new(account_id, VaultRecordKind::Device))
            .await?;
        let staged_binding = paired.transport_binding();
        if staged_binding.unsigned.account_id != account_id
            || staged_binding.unsigned.device_id != paired.device_id()
            || staged_binding.unsigned.device_generation != paired.device_generation()
            || staged_binding.unsigned.iroh_endpoint_id != paired.iroh_endpoint_id()
            || verify_transport_binding(paired.signing_public_key(), staged_binding).is_err()
            || vault.device().device_id() != paired.device_id()
            || vault.device().generation() != paired.device_generation()
            || vault.device().signing_key().public_key() != paired.signing_public_key()
            || vault.device().encryption_key().public_key() != paired.encryption_public_key()
        {
            vault.lock();
            return Err(PairingRecoveryError::IdentityMismatch);
        }
        let (device, endpoint_secret) = vault.into_parts();
        let endpoint = hub_net::EndpointConfig::new(iroh_secret(&endpoint_secret), mode)
            .bind()
            .await?;
        let endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
        if endpoint_id != paired.iroh_endpoint_id() {
            endpoint.close().await;
            return Err(PairingRecoveryError::IdentityMismatch);
        }
        Ok(Self {
            app,
            account_id,
            device: Arc::new(device),
            endpoint,
            transcript: paired.transcript().clone(),
            proposal: paired.proposal().clone(),
            verified_approver_manifest: paired.verified_approver_manifest().cloned(),
        })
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
        let result = tokio::select! {
            biased;
            result = self.complete_inner(&mut on_progress) => result,
            () = &mut cancel => Err(PairingRecoveryError::Cancelled),
        };
        self.endpoint.close().await;
        result
    }

    async fn complete_inner<F>(
        &self,
        on_progress: &mut F,
    ) -> Result<DevicePairingReport, PairingRecoveryError>
    where
        F: FnMut(DevicePairingProgress),
    {
        if self
            .app
            .store()
            .pairing_bootstraps()
            .get(self.account_id)?
            .is_none()
        {
            self.recover_bootstrap().await?;
        }
        let bootstrap = self
            .app
            .store()
            .pairing_bootstraps()
            .get(self.account_id)?
            .ok_or(PairingRecoveryError::BootstrapMissing)?;
        let local_authority = self.app.current_manifest_authority(self.account_id)?;
        let mut entropy = OsEntropy;
        let mut unavailable = None;
        on_progress(DevicePairingProgress::CatchingUp);

        let mut sources = bootstrap
            .bundle
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|source| {
                source.device_id != self.device.device_id()
                    || source.device_generation != self.device.generation()
            })
            .collect::<Vec<_>>();
        sources.sort_by_key(|source| {
            source.device_id != bootstrap.bundle.source_transport_binding.unsigned.device_id
                || source.device_generation
                    != bootstrap
                        .bundle
                        .source_transport_binding
                        .unsigned
                        .device_generation
        });

        for source in sources {
            let selector = TransportBindingSelector {
                account_id: self.account_id,
                device_id: source.device_id,
                device_generation: source.device_generation,
            };
            let latest = self.app.store().transport_bindings().get(selector)?;
            let mut binding = source.transport_binding.clone();
            if bootstrap.bundle.source_transport_binding.unsigned.device_id == source.device_id
                && bootstrap
                    .bundle
                    .source_transport_binding
                    .unsigned
                    .device_generation
                    == source.device_generation
                && bootstrap
                    .bundle
                    .source_transport_binding
                    .unsigned
                    .addressing_generation
                    >= binding.unsigned.addressing_generation
            {
                binding = bootstrap.bundle.source_transport_binding.clone();
            }
            if let Some(latest) = latest
                && latest.unsigned.iroh_endpoint_id == binding.unsigned.iroh_endpoint_id
                && latest.unsigned.addressing_generation >= binding.unsigned.addressing_generation
            {
                binding = latest;
            }
            let destination = endpoint_addr_from_hints(
                binding.unsigned.iroh_endpoint_id,
                &binding.unsigned.direct_addresses,
                &binding.unsigned.relay_urls,
            )?;
            let fetched = match self
                .app
                .device_catalog()
                .fetch_with_authority(
                    &self.endpoint,
                    destination.clone(),
                    &self.device,
                    &local_authority,
                    source.device_id,
                    source.device_generation,
                    &mut entropy,
                )
                .await
            {
                Ok(fetched) => fetched,
                Err(error) if error.source_is_unavailable() => {
                    unavailable = Some(PairingRecoverySourceError::Catalog(Box::new(error)));
                    continue;
                }
                Err(error) => return Err(PairingRecoveryError::DeviceCatalog(Box::new(error))),
            };
            match self
                .app
                .pairing_catch_up()
                .complete_with_authority(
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
                    let identity = self.app.store().finalize_paired_identity()?;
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

    async fn recover_bootstrap(&self) -> Result<(), PairingRecoveryError> {
        let sources = verified_staged_recovery_sources(
            &self.transcript,
            self.verified_approver_manifest.as_ref(),
            self.device.device_id(),
            self.device.generation(),
        )?;
        if sources.is_empty() {
            return Err(PairingRecoveryError::NoSource);
        }

        let client = PairingRecoveryClient::new();
        let mut unavailable = None;
        for source in sources {
            let binding = &source.transport_binding.unsigned;
            let destination = match endpoint_addr_from_hints(
                binding.iroh_endpoint_id,
                &binding.direct_addresses,
                &binding.relay_urls,
            ) {
                Ok(destination) => destination,
                Err(error) => {
                    unavailable = Some(PairingRecoverySourceError::EndpointHint(error));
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
                binding.iroh_endpoint_id,
                &mut entropy,
            )?;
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
                Err(PairingRecoveryClientError::Entropy(error)) => return Err(error.into()),
                Err(error) => {
                    unavailable = Some(PairingRecoverySourceError::Recovery(Box::new(error)));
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
                    unavailable = Some(PairingRecoverySourceError::Governance(error));
                    continue;
                }
            };
            let governance = verified.into_assembled().envelopes;
            let outcome = self
                .app
                .store()
                .pairing_bootstraps()
                .install_opened_recovery_for_pending_identity_platform_user(
                    session.opened(),
                    &governance,
                )
                .await?;
            match outcome {
                PairingBootstrapInstallOutcome::Installed
                | PairingBootstrapInstallOutcome::AlreadyInstalled => {
                    let _ = session.acknowledge(&self.device).await;
                    return Ok(());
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
        let Some(paired) = self.store().pending_paired_identity()? else {
            return Ok(None);
        };
        let account_id = paired.account_id();
        let bootstrap = self.store().pairing_bootstraps().get(account_id)?;
        Ok(Some(PairingRecoveryStatus {
            account_id,
            stage: bootstrap.map(|bootstrap| bootstrap.stage),
        }))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRecoveryError {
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
    #[error("no authorized catch-up source exists")]
    NoSource,
    #[error("authorized catch-up sources are unavailable")]
    SourceUnavailable(#[source] Box<PairingRecoverySourceError>),
    #[error("pairing recovery was cancelled")]
    Cancelled,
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
    Binding(#[from] TransportBindingStoreError),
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
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    CatchUp(Box<PairingCatchUpError>),
}
