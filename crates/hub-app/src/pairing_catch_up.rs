use crate::{
    DeviceCatalogError, FetchedDeviceCatalog, HubAccountRebuildError, HubApp, PeerGovernanceError,
    RebuildAccountViewError,
    account_view_publication::prepare_rebuilt_account_view_with_authority,
    device_catalog::manifest_and_summaries_from_prepared,
    friend_ingress::validate_manifest_proof,
    sync::{
        AccountDocumentDescriptor, DeviceSyncClient, DeviceSyncNetworkError, DeviceSyncReport,
        DeviceSyncRuntimeConfig, DeviceSyncTarget,
    },
};
use hub_core::{
    device_catalog::CatalogEntry,
    ids::{CatalogId, DocumentId, IrohEndpointId},
    manifest::ManifestProofBytes,
    wire::DocumentKind,
};
use hub_crypto::{DeviceKeyBundle, EntropySource};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_store::{
    PairingBootstrapStoreError, PairingReadyState, PairingWriterAuthority,
    RelationshipDocumentDescriptor,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairingDocumentSyncReport {
    pub document_id: DocumentId,
    pub sync: DeviceSyncReport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingCatchUpReport {
    pub catalog_id: CatalogId,
    pub ready: PairingReadyState,
    pub refreshed_peer_governance: u32,
    pub restored_peer_routes: u32,
    pub documents: Vec<PairingDocumentSyncReport>,
    pub already_ready: bool,
}

pub struct PairingCatchUpUseCases<'app> {
    app: &'app HubApp,
    sync_client: DeviceSyncClient,
}

impl<'app> PairingCatchUpUseCases<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            sync_client: DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()),
        }
    }

    // Pairing keeps session, authenticated destination, local proof and fetched catalog explicit.
    #[allow(clippy::too_many_arguments)]
    pub async fn complete<E: EntropySource>(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_manifest_proof: &ManifestProofBytes,
        fetched: &FetchedDeviceCatalog,
        entropy: &mut E,
    ) -> Result<PairingCatchUpReport, PairingCatchUpError> {
        let validated =
            validate_manifest_proof(local_manifest_proof).map_err(DeviceCatalogError::from)?;
        let authority = crate::CurrentManifestAuthority::from_manifest_and_operations(
            validated.manifest,
            validated.proof.governance_operations.into_inner(),
        )?;
        let account_id = fetched.account_id();
        let result = self
            .complete_once(
                session_id,
                endpoint,
                destination,
                local_device,
                &authority,
                fetched,
                entropy,
            )
            .await;
        if result
            .as_ref()
            .is_err_and(|error| error.history_is_unavailable())
        {
            self.app
                .store()
                .pairing_bootstraps()
                .mark_history_unavailable(session_id, account_id)?;
        }
        result
    }

    // The authority-based entry preserves the same independent session and catalog bindings.
    #[allow(clippy::too_many_arguments)]
    pub async fn complete_with_authority<E: EntropySource>(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_authority: &crate::CurrentManifestAuthority,
        fetched: &FetchedDeviceCatalog,
        entropy: &mut E,
    ) -> Result<PairingCatchUpReport, PairingCatchUpError> {
        let account_id = fetched.account_id();
        let result = self
            .complete_once(
                session_id,
                endpoint,
                destination,
                local_device,
                local_authority,
                fetched,
                entropy,
            )
            .await;
        if result
            .as_ref()
            .is_err_and(|error| error.history_is_unavailable())
        {
            self.app
                .store()
                .pairing_bootstraps()
                .mark_history_unavailable(session_id, account_id)?;
        }
        result
    }

    // Keep the validated pairing context visible at the single-attempt boundary.
    #[allow(clippy::too_many_arguments)]
    async fn complete_once<E: EntropySource>(
        &self,
        session_id: hub_core::ids::PairingSessionId,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_authority: &crate::CurrentManifestAuthority,
        fetched: &FetchedDeviceCatalog,
        entropy: &mut E,
    ) -> Result<PairingCatchUpReport, PairingCatchUpError> {
        let attempt = self
            .app
            .store()
            .current_pairing_attempt()
            .map_err(PairingBootstrapStoreError::from)?;
        if attempt.is_none_or(|attempt| {
            attempt.session_id != session_id || attempt.discarding || !attempt.authorization_bound
        }) {
            return Err(PairingBootstrapStoreError::from(
                hub_store::StoreError::IdentityInitConflict,
            )
            .into());
        }
        if let Some(ready) = self.existing_ready(fetched)? {
            let PairingWriterAuthority::Enabled(writer_manifest_id) = ready.writer_authority else {
                return Err(PairingCatchUpError::RequesterAuthorityMismatch);
            };
            validate_source(
                endpoint,
                &destination,
                local_device,
                local_authority,
                writer_manifest_id,
                fetched,
            )?;
            return Ok(PairingCatchUpReport {
                catalog_id: fetched.catalog_id(),
                ready,
                refreshed_peer_governance: 0,
                restored_peer_routes: 0,
                documents: Vec::new(),
                already_ready: true,
            });
        }

        validate_source(
            endpoint,
            &destination,
            local_device,
            local_authority,
            fetched.requester_manifest_id(),
            fetched,
        )?;
        self.app
            .device_catalog()
            .record_pairing_catch_up(session_id, fetched, local_authority)?;
        self.app
            .store()
            .pairing_bootstraps()
            .mark_catching_up(session_id, fetched.account_id())?;
        self.install_sync_authority(local_authority)?;

        let mut refreshed_peer_governance = 0_u32;
        for requirement in fetched.refresh_requirements() {
            let remote = requirement
                .remote
                .as_ref()
                .ok_or(PairingCatchUpError::PeerGovernanceTargetUnavailable)?;
            let target_manifest_id = remote
                .target_manifest_id
                .ok_or(PairingCatchUpError::PeerGovernanceTargetUnavailable)?;
            let result = self
                .app
                .peer_governance()
                .refresh_with_authority(
                    endpoint,
                    destination.clone(),
                    local_device,
                    local_authority,
                    fetched.responder_device_id(),
                    fetched.responder_device_generation(),
                    requirement.peer_account,
                    target_manifest_id,
                    remote.target_governance_op_ids.as_slice().to_vec(),
                    entropy,
                )
                .await
                .map_err(PairingCatchUpError::peer_governance)?;
            if result.manifest_id != target_manifest_id
                || result.frontier.local_account != fetched.account_id()
                || result.frontier.peer_account != remote.peer_account
                || result.frontier.evidence_set_hash != remote.evidence_set_hash
                || result.frontier.record_count != remote.record_count
                || result.frontier.canonical_bytes != remote.canonical_bytes
                || result.frontier.refresh_required
            {
                return Err(PairingCatchUpError::PeerGovernanceTargetMismatch);
            }
            refreshed_peer_governance = refreshed_peer_governance
                .checked_add(1)
                .ok_or(PairingCatchUpError::ReportOverflow)?;
        }
        self.app
            .device_catalog()
            .install_historical_manifests(fetched, local_authority)?;

        let mut documents = Vec::with_capacity(fetched.entries().len());
        let core = account_core_entry(fetched.entries().iter())?;
        let sync = self
            .sync_entry(endpoint, destination.clone(), local_device, fetched, core)
            .await?;
        documents.push(PairingDocumentSyncReport {
            document_id: core.document_id,
            sync,
        });
        let prepared_after_core = self
            .prepare_final_account_view(fetched.account_id())
            .await?;
        self.publish_rebuilt_account_view(&prepared_after_core)?;
        if prepared_after_core.evidence.activity_withheld() {
            // That publication wrote activity-retention Ready, which admits the
            // activity documents its evidence withheld.
            let current = self
                .prepare_final_account_view(fetched.account_id())
                .await?;
            self.publish_rebuilt_account_view(&current)?;
        }
        let ready = self
            .app
            .store()
            .activity_retention()
            .ready(fetched.account_id())?
            .ok_or(PairingCatchUpError::ActivityRetentionUnavailable)?;
        self.app.store().documents().gc_retired_activity(&ready)?;
        for entry in fetched
            .entries()
            .iter()
            .filter(|entry| !is_account_core(entry) && entry_is_retained(entry, &ready))
        {
            let sync = self
                .sync_entry(endpoint, destination.clone(), local_device, fetched, entry)
                .await?;
            documents.push(PairingDocumentSyncReport {
                document_id: entry.document_id,
                sync,
            });
        }

        let prepared = self
            .prepare_final_account_view(fetched.account_id())
            .await?;
        self.verify_exact_targets(fetched, &prepared)?;
        self.app
            .complete_prepared_pairing_catch_up(session_id, prepared)
            .map_err(PairingCatchUpError::account_view)?;
        let restored_peer_routes = u32::try_from(fetched.hub_cards().len())
            .map_err(|_| PairingCatchUpError::ReportOverflow)?;
        let ready = self
            .app
            .store()
            .pairing_bootstraps()
            .get(fetched.account_id())?
            .and_then(|snapshot| snapshot.ready)
            .ok_or(PairingCatchUpError::ReadyStateMissing)?;
        if !ready_matches_catalog(ready, fetched) {
            return Err(PairingCatchUpError::ReadyProofMismatch);
        }
        Ok(PairingCatchUpReport {
            catalog_id: fetched.catalog_id(),
            ready,
            refreshed_peer_governance,
            restored_peer_routes,
            documents,
            already_ready: false,
        })
    }

    fn existing_ready(
        &self,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<Option<PairingReadyState>, PairingCatchUpError> {
        let snapshot = self
            .app
            .store()
            .pairing_bootstraps()
            .get(fetched.account_id())?
            .ok_or(PairingCatchUpError::BootstrapMissing)?;
        if snapshot.stage.is_catching_up() {
            return Ok(None);
        }
        let ready = snapshot
            .ready
            .ok_or(PairingCatchUpError::ReadyStateMissing)?;
        if !ready_matches_catalog(ready, fetched) {
            return Err(PairingCatchUpError::ReadyProofMismatch);
        }
        Ok(Some(ready))
    }

    fn install_sync_authority(
        &self,
        authority: &crate::CurrentManifestAuthority,
    ) -> Result<(), PairingCatchUpError> {
        self.app.install_current_authority(authority)?;
        Ok(())
    }

    async fn prepare_final_account_view(
        &self,
        account_id: hub_core::ids::AccountId,
    ) -> Result<crate::account_view_publication::PreparedAccountViewPublication, PairingCatchUpError>
    {
        let authority = self
            .app
            .cached_current_authority(account_id)
            .map_err(RebuildAccountViewError::from)
            .map_err(PairingCatchUpError::account_view)?;
        let store = self.app.shared_store();
        tokio::task::spawn_blocking(move || {
            prepare_rebuilt_account_view_with_authority(&store, account_id, authority.as_deref())
        })
        .await
        .map_err(|_| PairingCatchUpError::ValidationTaskFailed)?
        .map_err(RebuildAccountViewError::from)
        .map_err(PairingCatchUpError::account_view)
    }

    fn publish_rebuilt_account_view(
        &self,
        prepared: &crate::account_view_publication::PreparedAccountViewPublication,
    ) -> Result<(), PairingCatchUpError> {
        self.app
            .store()
            .account_views()
            .publish_rebuilt_checkpoint(&prepared.evidence, &prepared.checkpoint)
            .map_err(RebuildAccountViewError::from)
            .map_err(PairingCatchUpError::account_view)
    }

    async fn sync_entry(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        fetched: &FetchedDeviceCatalog,
        entry: &CatalogEntry,
    ) -> Result<DeviceSyncReport, PairingCatchUpError> {
        let target = DeviceSyncTarget::new(
            fetched.responder_device_id(),
            fetched.responder_device_generation(),
            destination,
        )
        .map_err(PairingCatchUpError::device_sync)?;
        if let Some(body) = entry.descriptor.account.clone() {
            let descriptor = AccountDocumentDescriptor::new(fetched.account_id(), body)
                .map_err(|_| PairingCatchUpError::InvalidCatalogEntry)?;
            if descriptor.document_id != entry.document_id {
                return Err(PairingCatchUpError::InvalidCatalogEntry);
            }
            self.sync_client
                .sync_document(self.app, endpoint, target, local_device, descriptor)
                .await
                .map_err(PairingCatchUpError::device_sync)
        } else if let Some(body) = entry.descriptor.relationship.clone() {
            let descriptor = RelationshipDocumentDescriptor::new(body)
                .map_err(|_| PairingCatchUpError::InvalidCatalogEntry)?;
            if descriptor.account_id() != fetched.account_id()
                || descriptor.document_id != entry.document_id
            {
                return Err(PairingCatchUpError::InvalidCatalogEntry);
            }
            self.sync_client
                .sync_relationship_document(self.app, endpoint, target, local_device, descriptor)
                .await
                .map_err(PairingCatchUpError::device_sync)
        } else {
            Err(PairingCatchUpError::InvalidCatalogEntry)
        }
    }

    fn verify_exact_targets(
        &self,
        fetched: &FetchedDeviceCatalog,
        prepared: &crate::account_view_publication::PreparedAccountViewPublication,
    ) -> Result<(), PairingCatchUpError> {
        let local = self
            .app
            .store()
            .documents()
            .catalog_entries(fetched.account_id())?;
        let exact_catalog = local.len() == fetched.entries().len()
            && local.iter().zip(fetched.entries()).all(|(local, remote)| {
                local.document_id == remote.document_id
                    && local.descriptor == remote.descriptor
                    && local.heads.as_slice() == remote.heads.as_slice()
            });
        if !exact_catalog {
            return Err(PairingCatchUpError::CatalogTargetMismatch);
        }
        let (manifest, summaries) = manifest_and_summaries_from_prepared(self.app, prepared)?;
        if manifest.manifest_id != fetched.requester_manifest_id() {
            return Err(PairingCatchUpError::AuthorityChanged);
        }
        if summaries.as_slice() != fetched.peer_governance_summaries() {
            return Err(PairingCatchUpError::PeerGovernanceTargetMismatch);
        }
        Ok(())
    }
}

fn is_account_core(entry: &CatalogEntry) -> bool {
    entry
        .descriptor
        .account
        .as_ref()
        .is_some_and(|body| body.document_kind == DocumentKind::ACCOUNT_CORE)
}

fn account_core_entry<'entry>(
    entries: impl Iterator<Item = &'entry CatalogEntry>,
) -> Result<&'entry CatalogEntry, PairingCatchUpError> {
    let mut core = entries.filter(|entry| is_account_core(entry));
    let selected = core.next().ok_or(PairingCatchUpError::AccountCoreMissing)?;
    if core.next().is_some() {
        return Err(PairingCatchUpError::InvalidCatalogEntry);
    }
    Ok(selected)
}

fn entry_is_retained(entry: &CatalogEntry, ready: &hub_store::ActivityRetentionReady) -> bool {
    let Some(body) = entry.descriptor.account.as_ref() else {
        return true;
    };
    if body.document_kind != DocumentKind::ACTIVITY {
        return true;
    }
    ready.selected.as_ref().is_none_or(|floor| {
        (body.partition, body.generation) >= (floor.minimum_partition, floor.minimum_generation)
    })
}

fn validate_source(
    endpoint: &IrohEndpoint,
    destination: &IrohEndpointAddr,
    local_device: &DeviceKeyBundle,
    local_authority: &crate::CurrentManifestAuthority,
    expected_manifest_id: hub_core::ids::ManifestId,
    fetched: &FetchedDeviceCatalog,
) -> Result<(), PairingCatchUpError> {
    let initiator_endpoint_id = IrohEndpointId::from_bytes(*endpoint.id().as_bytes());
    let responder_endpoint_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
    let requester = local_authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == fetched.requester_device_id()
                && entry.device_generation == fetched.requester_device_generation()
        });
    if initiator_endpoint_id != fetched.requester_endpoint_id()
        || responder_endpoint_id != fetched.responder_endpoint_id()
    {
        return Err(PairingCatchUpError::TargetEndpointMismatch);
    }
    if local_authority.manifest().id_body.account_id != fetched.account_id()
        || local_authority.manifest().manifest_id != expected_manifest_id
        || local_device.device_id() != fetched.requester_device_id()
        || local_device.generation() != fetched.requester_device_generation()
        || requester.is_none_or(|entry| {
            entry.signing_public_key != local_device.signing_key().public_key()
                || entry.encryption_public_key != local_device.encryption_key().public_key()
                || entry.iroh_endpoint_id != initiator_endpoint_id
        })
    {
        return Err(PairingCatchUpError::RequesterAuthorityMismatch);
    }
    Ok(())
}

fn ready_matches_catalog(ready: PairingReadyState, fetched: &FetchedDeviceCatalog) -> bool {
    ready.catalog_id == fetched.catalog_id()
        && ready.ready_manifest_id == fetched.requester_manifest_id()
        && ready.writer_device_id == fetched.requester_device_id()
        && ready.writer_device_generation == fetched.requester_device_generation()
        && ready.responder_device_id == fetched.responder_device_id()
        && ready.responder_device_generation == fetched.responder_device_generation()
}

#[derive(Debug, thiserror::Error)]
pub enum PairingCatchUpError {
    #[error("pairing bootstrap is missing")]
    BootstrapMissing,
    #[error("pairing catch-up target endpoint does not match the signed catalog")]
    TargetEndpointMismatch,
    #[error("pairing catch-up requester authority does not match the signed catalog")]
    RequesterAuthorityMismatch,
    #[error("pairing catalog entry is invalid")]
    InvalidCatalogEntry,
    #[error("peer-governance catch-up target is unavailable")]
    PeerGovernanceTargetUnavailable,
    #[error("peer-governance catch-up did not reach the signed target")]
    PeerGovernanceTargetMismatch,
    #[error("document catch-up did not reach the signed catalog target")]
    CatalogTargetMismatch,
    #[error("pairing ready state is missing")]
    ReadyStateMissing,
    #[error("pairing ready proof does not match the signed catalog exchange")]
    ReadyProofMismatch,
    #[error("pairing catch-up report counter overflowed")]
    ReportOverflow,
    #[error("pairing catalog is missing the canonical account-core document")]
    AccountCoreMissing,
    #[error("pairing account authority changed during catch-up")]
    AuthorityChanged,
    #[error("validated activity-retention state is unavailable")]
    ActivityRetentionUnavailable,
    #[error("pairing catch-up validation task failed")]
    ValidationTaskFailed,
    #[error(transparent)]
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    Bootstrap(#[from] PairingBootstrapStoreError),
    #[error(transparent)]
    Rebuild(#[from] HubAccountRebuildError),
    #[error(transparent)]
    SyncAuthority(#[from] crate::SyncAuthorityStateError),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    ActivityRetention(#[from] hub_store::ActivityRetentionStoreError),
    #[error(transparent)]
    DeviceSync(Box<DeviceSyncNetworkError>),
    #[error(transparent)]
    PeerGovernance(Box<PeerGovernanceError>),
    #[error(transparent)]
    AccountView(Box<RebuildAccountViewError>),
}

impl PairingCatchUpError {
    fn device_sync(error: DeviceSyncNetworkError) -> Self {
        Self::DeviceSync(Box::new(error))
    }

    fn peer_governance(error: PeerGovernanceError) -> Self {
        Self::PeerGovernance(Box::new(error))
    }

    fn account_view(error: RebuildAccountViewError) -> Self {
        Self::AccountView(Box::new(error))
    }

    pub fn history_is_unavailable(&self) -> bool {
        match self {
            Self::PeerGovernanceTargetUnavailable
            | Self::CatalogTargetMismatch
            | Self::AccountCoreMissing => true,
            Self::DeviceSync(error) => matches!(
                error.as_ref(),
                DeviceSyncNetworkError::Connect(_) | DeviceSyncNetworkError::ConnectionTimeout
            ),
            Self::PeerGovernance(error) => matches!(
                error.as_ref(),
                PeerGovernanceError::Network(
                    hub_net::PeerGovernanceClientError::Connect(_)
                        | hub_net::PeerGovernanceClientError::Timeout
                ) | PeerGovernanceError::Unavailable
            ),
            _ => false,
        }
    }
}

impl From<DeviceCatalogError> for PairingCatchUpError {
    fn from(error: DeviceCatalogError) -> Self {
        Self::Catalog(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::PairingCatchUpError;

    #[test]
    fn missing_account_core_is_unavailable_pairing_history() {
        assert!(PairingCatchUpError::AccountCoreMissing.history_is_unavailable());
    }
}
