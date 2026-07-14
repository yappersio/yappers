use std::{future::Future, sync::Arc};

use hub_core::ids::{AccountId, IrohEndpointId};
use hub_crypto::{DeviceKeyBundle, OsEntropy, VaultRecordKind};
use hub_net::{
    EndpointBindError, EndpointHintError, EndpointMode, IrohEndpoint, endpoint_addr_from_hints,
};
use hub_store::{
    PairingBootstrapStage, PairingBootstrapStoreError, StoreError, TransportBindingSelector,
    TransportBindingStoreError, VaultAccessError, VaultKey,
};

use super::{DevicePairingProgress, DevicePairingReport};
use crate::{
    DeviceCatalogError, HubApp, PairingCatchUpError, PairingRuntimeError, local_device::iroh_secret,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingRecoveryStatus {
    pub account_id: AccountId,
    pub stage: PairingBootstrapStage,
}

pub struct PendingPairingRecovery {
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    endpoint: IrohEndpoint,
}

impl PendingPairingRecovery {
    pub async fn start(app: Arc<HubApp>, mode: EndpointMode) -> Result<Self, PairingRecoveryError> {
        let paired = app
            .store()
            .pending_paired_identity()?
            .ok_or(PairingRecoveryError::Unavailable)?;
        let account_id = paired.account_id();
        let bootstrap = app
            .store()
            .pairing_bootstraps()
            .get(account_id)?
            .ok_or(PairingRecoveryError::BootstrapMissing)?;
        if bootstrap.ready.is_some() {
            app.store().finalize_paired_identity()?;
            return Err(PairingRecoveryError::AlreadyReady);
        }
        let vault = app
            .store()
            .vault()
            .unlock_device_windows(VaultKey::new(account_id, VaultRecordKind::Device))?;
        if vault.device().device_id() != paired.device_id()
            || vault.device().generation() != paired.device_generation()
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
        let bootstrap = self
            .app
            .store()
            .pairing_bootstraps()
            .get(self.account_id)?
            .ok_or(PairingRecoveryError::BootstrapMissing)?;
        let local_proof = self.app.current_manifest_proof(self.account_id)?;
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
                .fetch(
                    &self.endpoint,
                    destination.clone(),
                    &self.device,
                    &local_proof,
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
                .complete(
                    &self.endpoint,
                    destination,
                    &self.device,
                    &local_proof,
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
}

impl HubApp {
    pub fn pairing_recovery_status(
        &self,
    ) -> Result<Option<PairingRecoveryStatus>, PairingRecoveryError> {
        let Some(paired) = self.store().pending_paired_identity()? else {
            return Ok(None);
        };
        let account_id = paired.account_id();
        let bootstrap = self
            .store()
            .pairing_bootstraps()
            .get(account_id)?
            .ok_or(PairingRecoveryError::BootstrapMissing)?;
        Ok(Some(PairingRecoveryStatus {
            account_id,
            stage: bootstrap.stage,
        }))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PairingRecoveryError {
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
    #[error(transparent)]
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    CatchUp(Box<PairingCatchUpError>),
}
