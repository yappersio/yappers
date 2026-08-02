use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    device_catalog::CatalogEntry,
    ids::{AccountId, CatalogId, DeviceId, DocumentId, ManifestId},
    wire::DocumentKind,
};
use hub_crypto::EntropySource;
use hub_net::{IrohEndpointAddr, endpoint_addr_from_hints};
use hub_store::{PeerSyncKey, RelationshipDocumentDescriptor, TransportBindingSelector};
use hub_viewbase::ExternalContactEvidenceCatalog;

use crate::{
    DeviceCatalogError, HubAccountRebuildError, HubApp, LocalAccountActivationError,
    LocalDeviceNode, ManifestRefreshNetworkError, PairingRootAuthorizationError,
    PairingRuntimeError, PeerGovernanceError, RebuildAccountViewError,
    device_catalog::FetchedDeviceCatalog,
    pairing_authorization::load_current_governance,
    sync::{
        AccountDocumentDescriptor, DeviceSyncClient, DeviceSyncNetworkError, DeviceSyncReport,
        DeviceSyncRuntimeConfig, DeviceSyncTarget,
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerAccountSyncStatus {
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub recorded_documents: u32,
    pub total_documents: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSyncStatus {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub local_device_id: DeviceId,
    pub local_device_generation: u32,
    pub total_documents: u32,
    pub peers: Vec<PeerAccountSyncStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountDocumentSyncReport {
    pub document_id: DocumentId,
    pub sync: DeviceSyncReport,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSyncReport {
    pub account_id: AccountId,
    pub manifest_id: ManifestId,
    pub peer_device_id: DeviceId,
    pub peer_device_generation: u32,
    pub catalog_id: CatalogId,
    pub refreshed_peer_governance: u32,
    pub manifest_refreshed: bool,
    pub documents: Vec<AccountDocumentSyncReport>,
    pub disposition: AccountSyncDisposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSyncDisposition {
    Converged,
    DeferredToPeer,
    GovernanceAdvanced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackgroundSyncPlan {
    Full,
    DeferToPeer,
    GovernanceOnly,
}

pub struct AccountSyncUseCases {
    app: Arc<HubApp>,
    client: DeviceSyncClient,
}

impl AccountSyncUseCases {
    pub(crate) fn new(app: Arc<HubApp>) -> Self {
        Self {
            app,
            client: DeviceSyncClient::new(DeviceSyncRuntimeConfig::production()),
        }
    }

    pub fn status(&self) -> Result<AccountSyncStatus, AccountSyncError> {
        let identity = self
            .app
            .activate_local_account()?
            .ok_or(AccountSyncError::AccountNotInitialized)?;
        let governance = load_current_governance(self.app.store(), identity.account_id())?;
        let complete = hub_viewbase::validate_complete_governance(
            identity.account_id(),
            governance.operations(),
        )?;
        let manifest = complete.authority_snapshot()?.manifest().clone();
        let documents = self
            .app
            .store()
            .documents()
            .catalog_entries(identity.account_id())?;
        let total_documents =
            u32::try_from(documents.len()).map_err(|_| AccountSyncError::ReportOverflow)?;
        let mut peers = Vec::new();
        for peer in manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|peer| {
                peer.device_id != identity.device_id()
                    || peer.device_generation != identity.device_generation()
            })
        {
            let mut recorded_documents = 0_u32;
            for document in &documents {
                let key = PeerSyncKey::new(
                    identity.account_id(),
                    document.document_id,
                    peer.device_id,
                    peer.device_generation,
                )?;
                if self.app.store().documents().peer_sync_state(key)?.is_some() {
                    recorded_documents = recorded_documents
                        .checked_add(1)
                        .ok_or(AccountSyncError::ReportOverflow)?;
                }
            }
            peers.push(PeerAccountSyncStatus {
                device_id: peer.device_id,
                device_generation: peer.device_generation,
                recorded_documents,
                total_documents,
            });
        }
        Ok(AccountSyncStatus {
            account_id: identity.account_id(),
            manifest_id: manifest.manifest_id,
            local_device_id: identity.device_id(),
            local_device_generation: identity.device_generation(),
            total_documents,
            peers,
        })
    }

    pub fn destination(
        &self,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
    ) -> Result<IrohEndpointAddr, AccountSyncError> {
        let identity = self
            .app
            .activate_local_account()?
            .ok_or(AccountSyncError::AccountNotInitialized)?;
        let governance = load_current_governance(self.app.store(), identity.account_id())?;
        let manifest = hub_viewbase::validate_complete_governance(
            identity.account_id(),
            governance.operations(),
        )?
        .authority_snapshot()?
        .manifest()
        .clone();
        if !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|peer| {
                peer.device_id == peer_device_id
                    && peer.device_generation == peer_device_generation
                    && (peer.device_id != identity.device_id()
                        || peer.device_generation != identity.device_generation())
            })
        {
            return Err(AccountSyncError::PeerNotActive);
        }
        let binding = self
            .app
            .store()
            .transport_bindings()
            .get(TransportBindingSelector {
                account_id: identity.account_id(),
                device_id: peer_device_id,
                device_generation: peer_device_generation,
            })?
            .ok_or(AccountSyncError::PeerBindingUnavailable)?;
        endpoint_addr_from_hints(
            binding.unsigned.iroh_endpoint_id,
            &binding.unsigned.direct_addresses,
            &binding.unsigned.relay_urls,
        )
        .map_err(AccountSyncError::from)
    }

    pub async fn sync_peer<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        entropy: &mut E,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        self.sync_peer_inner(
            node,
            destination,
            peer_device_id,
            peer_device_generation,
            entropy,
            false,
        )
        .await
    }

    pub(crate) async fn sync_peer_background<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        entropy: &mut E,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        self.sync_peer_inner(
            node,
            destination,
            peer_device_id,
            peer_device_generation,
            entropy,
            true,
        )
        .await
    }

    async fn sync_peer_inner<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        entropy: &mut E,
        coordinate_background: bool,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        let identity = node.identity();
        if self.app.store().local_identity()? != Some(identity) {
            return Err(AccountSyncError::LocalIdentityMismatch);
        }
        let mut authority = self.app.current_manifest_authority(identity.account_id())?;
        let initial = self
            .fetch_catalog(
                node,
                destination.clone(),
                &authority,
                peer_device_id,
                peer_device_generation,
                entropy,
            )
            .await;
        // A rejected/closed catalog stream can be a transient overlap with the
        // reciprocal background preflight. Retry the authority-neutral read once
        // before escalating to a manifest mutation protocol.
        let initial = match initial {
            Err(error) if error.permits_manifest_refresh_fallback() => {
                tokio::task::yield_now().await;
                self.fetch_catalog(
                    node,
                    destination.clone(),
                    &authority,
                    peer_device_id,
                    peer_device_generation,
                    entropy,
                )
                .await
            }
            result => result,
        };
        let (fetched, manifest_refreshed) = match initial {
            Ok(fetched) => (fetched, false),
            Err(error) if error.permits_manifest_refresh_fallback() => {
                self.app
                    .manifest_refresh()
                    .refresh_same_account(
                        node.endpoint(),
                        destination.clone(),
                        identity.account_id(),
                        node.signing_device(),
                        peer_device_id,
                        peer_device_generation,
                        entropy,
                    )
                    .await?;
                authority = self.app.current_manifest_authority(identity.account_id())?;
                (
                    self.fetch_catalog(
                        node,
                        destination.clone(),
                        &authority,
                        peer_device_id,
                        peer_device_generation,
                        entropy,
                    )
                    .await?,
                    true,
                )
            }
            Err(error) => return Err(error),
        };
        let relationships_aligned = if coordinate_background {
            let remote = fetched
                .entries()
                .iter()
                .filter(|entry| entry.descriptor.relationship.is_some())
                .map(|entry| entry.document_id)
                .collect::<std::collections::BTreeSet<_>>();
            let local = self
                .app
                .store()
                .documents()
                .catalog_entries(identity.account_id())?
                .into_iter()
                .filter(|entry| entry.descriptor.relationship.is_some())
                .map(|entry| entry.document_id)
                .collect::<std::collections::BTreeSet<_>>();
            local == remote
        } else {
            true
        };
        let background_plan = coordinate_background.then(|| {
            background_sync_plan(
                identity.device_id(),
                identity.device_generation(),
                peer_device_id,
                peer_device_generation,
                fetched
                    .refresh_requirements()
                    .iter()
                    .any(|item| item.remote.is_none()),
                fetched
                    .refresh_requirements()
                    .iter()
                    .any(|item| item.remote.is_some()),
            )
        });
        let refreshed_peer_governance = if background_plan == Some(BackgroundSyncPlan::DeferToPeer)
        {
            0
        } else {
            self.refresh_peer_governance(
                node,
                destination.clone(),
                &authority,
                &fetched,
                entropy,
                background_plan == Some(BackgroundSyncPlan::GovernanceOnly),
            )
            .await?
        };
        let mut entries = self.union_entries(identity.account_id(), &fetched)?;
        let target = DeviceSyncTarget::new(peer_device_id, peer_device_generation, destination)?;
        let mut reports = Vec::with_capacity(entries.len());
        let core = account_core_entry(entries.values())?.clone();
        let sync = self
            .sync_entry(node, target.clone(), identity.account_id(), &core)
            .await?;
        reports.push(AccountDocumentSyncReport {
            document_id: core.document_id,
            sync,
        });
        self.app.rebuild_account_view(identity.account_id())?;
        let ready = self
            .app
            .store()
            .activity_retention()
            .ready(identity.account_id())?
            .ok_or(AccountSyncError::ActivityRetentionUnavailable)?;
        self.app.store().documents().gc_retired_activity(&ready)?;
        entries = self.union_entries(identity.account_id(), &fetched)?;
        entries.retain(|_, entry| entry_is_retained(entry, &ready));

        for entry in entries
            .values()
            .filter(|entry| entry.descriptor.account.is_some() && !is_account_core(entry))
        {
            let sync = self
                .sync_entry(node, target.clone(), identity.account_id(), entry)
                .await?;
            reports.push(AccountDocumentSyncReport {
                document_id: entry.document_id,
                sync,
            });
        }
        let account_documents = entries
            .values()
            .filter_map(|entry| entry.descriptor.account.clone())
            .collect::<Vec<_>>();
        self.app.rebuild_account(
            identity.account_id(),
            &account_documents,
            &ExternalContactEvidenceCatalog::empty(),
        )?;
        self.app.rebuild_account_view(identity.account_id())?;

        let deferred_disposition = match background_plan {
            Some(BackgroundSyncPlan::DeferToPeer) => Some(AccountSyncDisposition::DeferredToPeer),
            Some(BackgroundSyncPlan::GovernanceOnly) => {
                Some(AccountSyncDisposition::GovernanceAdvanced)
            }
            _ if !relationships_aligned => Some(AccountSyncDisposition::DeferredToPeer),
            _ => None,
        };
        if let Some(disposition) = deferred_disposition {
            // A relationship document may be accepted only after this device has
            // durably adopted its descriptor from signed catalog evidence. Normal
            // account sync does not own that persistence boundary. Direction and
            // governance coordination serialize only that authority-sensitive phase;
            // account documents remain live in every background plan.
            return self.finish_report(
                identity.account_id(),
                peer_device_id,
                peer_device_generation,
                &fetched,
                manifest_refreshed,
                refreshed_peer_governance,
                reports,
                disposition,
            );
        }

        for entry in entries
            .values()
            .filter(|entry| entry.descriptor.relationship.is_some())
        {
            let sync = self
                .sync_entry(node, target.clone(), identity.account_id(), entry)
                .await?;
            reports.push(AccountDocumentSyncReport {
                document_id: entry.document_id,
                sync,
            });
        }
        if entries.values().any(|entry| {
            entry.descriptor.account.is_none() && entry.descriptor.relationship.is_none()
        }) {
            return Err(AccountSyncError::InvalidCatalogEntry);
        }
        self.app.rebuild_account_view(identity.account_id())?;
        let final_ready = self
            .app
            .store()
            .activity_retention()
            .ready(identity.account_id())?
            .ok_or(AccountSyncError::ActivityRetentionUnavailable)?;
        self.app
            .store()
            .documents()
            .gc_retired_activity(&final_ready)?;
        let manifest_id = self.status()?.manifest_id;
        Ok(AccountSyncReport {
            account_id: identity.account_id(),
            manifest_id,
            peer_device_id,
            peer_device_generation,
            catalog_id: fetched.catalog_id(),
            refreshed_peer_governance,
            manifest_refreshed,
            documents: reports,
            disposition: AccountSyncDisposition::Converged,
        })
    }

    fn finish_report(
        &self,
        account_id: AccountId,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        fetched: &FetchedDeviceCatalog,
        manifest_refreshed: bool,
        refreshed_peer_governance: u32,
        documents: Vec<AccountDocumentSyncReport>,
        disposition: AccountSyncDisposition,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        Ok(AccountSyncReport {
            account_id,
            manifest_id: self.status()?.manifest_id,
            peer_device_id,
            peer_device_generation,
            catalog_id: fetched.catalog_id(),
            refreshed_peer_governance,
            manifest_refreshed,
            documents,
            disposition,
        })
    }

    async fn fetch_catalog<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        authority: &crate::CurrentManifestAuthority,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        entropy: &mut E,
    ) -> Result<FetchedDeviceCatalog, AccountSyncError> {
        Ok(self
            .app
            .device_catalog()
            .fetch_with_authority(
                node.endpoint(),
                destination,
                node.signing_device(),
                authority,
                peer_device_id,
                peer_device_generation,
                entropy,
            )
            .await?)
    }

    fn union_entries(
        &self,
        account_id: AccountId,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<BTreeMap<DocumentId, CatalogEntry>, AccountSyncError> {
        let mut entries = fetched
            .entries()
            .iter()
            .cloned()
            .map(|entry| (entry.document_id, entry))
            .collect::<BTreeMap<_, _>>();
        for local in self.app.store().documents().catalog_entries(account_id)? {
            if let Some(remote) = entries.get(&local.document_id) {
                if remote.descriptor != local.descriptor {
                    return Err(AccountSyncError::CatalogDescriptorConflict);
                }
                continue;
            }
            entries.insert(
                local.document_id,
                CatalogEntry {
                    version: hub_core::wire::WireVersion::new(),
                    document_id: local.document_id,
                    descriptor: local.descriptor,
                    heads: hub_core::device_sync::SyncHeads::new(local.heads)?,
                },
            );
        }
        Ok(entries)
    }

    async fn refresh_peer_governance<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        authority: &crate::CurrentManifestAuthority,
        fetched: &FetchedDeviceCatalog,
        entropy: &mut E,
        allow_missing_remote: bool,
    ) -> Result<u32, AccountSyncError> {
        let mut refreshed = 0_u32;
        for requirement in fetched.refresh_requirements() {
            let Some(remote) = requirement.remote.as_ref() else {
                if allow_missing_remote {
                    continue;
                }
                return Err(AccountSyncError::PeerGovernanceTargetUnavailable);
            };
            let target_manifest_id = remote
                .target_manifest_id
                .ok_or(AccountSyncError::PeerGovernanceTargetUnavailable)?;
            let result = self
                .app
                .peer_governance()
                .refresh_with_authority(
                    node.endpoint(),
                    destination.clone(),
                    node.signing_device(),
                    authority,
                    fetched.responder_device_id(),
                    fetched.responder_device_generation(),
                    requirement.peer_account,
                    target_manifest_id,
                    remote.target_governance_op_ids.as_slice().to_vec(),
                    entropy,
                )
                .await?;
            if result.manifest_id != target_manifest_id
                || result.frontier.local_account != fetched.account_id()
                || result.frontier.peer_account != remote.peer_account
                || result.frontier.evidence_set_hash != remote.evidence_set_hash
                || result.frontier.record_count != remote.record_count
                || result.frontier.canonical_bytes != remote.canonical_bytes
                || result.frontier.refresh_required
            {
                return Err(AccountSyncError::PeerGovernanceTargetMismatch);
            }
            refreshed = refreshed
                .checked_add(1)
                .ok_or(AccountSyncError::ReportOverflow)?;
        }
        Ok(refreshed)
    }

    async fn sync_entry(
        &self,
        node: &LocalDeviceNode,
        target: DeviceSyncTarget,
        account_id: AccountId,
        entry: &CatalogEntry,
    ) -> Result<DeviceSyncReport, AccountSyncError> {
        if let Some(body) = entry.descriptor.account.clone() {
            let descriptor = AccountDocumentDescriptor::new(account_id, body)
                .map_err(|_| AccountSyncError::InvalidCatalogEntry)?;
            if descriptor.document_id != entry.document_id {
                return Err(AccountSyncError::InvalidCatalogEntry);
            }
            return Ok(self
                .client
                .sync_document(
                    &self.app,
                    node.endpoint(),
                    target,
                    node.signing_device(),
                    descriptor,
                )
                .await?);
        }
        if let Some(body) = entry.descriptor.relationship.clone() {
            let descriptor = RelationshipDocumentDescriptor::new(body)
                .map_err(|_| AccountSyncError::InvalidCatalogEntry)?;
            if descriptor.account_id() != account_id || descriptor.document_id != entry.document_id
            {
                return Err(AccountSyncError::InvalidCatalogEntry);
            }
            return Ok(self
                .client
                .sync_relationship_document(
                    &self.app,
                    node.endpoint(),
                    target,
                    node.signing_device(),
                    descriptor,
                )
                .await?);
        }
        Err(AccountSyncError::InvalidCatalogEntry)
    }
}

fn background_sync_plan(
    local_device_id: DeviceId,
    local_device_generation: u32,
    peer_device_id: DeviceId,
    peer_device_generation: u32,
    remote_missing_local_governance: bool,
    remote_governance_available: bool,
) -> BackgroundSyncPlan {
    let local_is_canonical =
        (local_device_id, local_device_generation) < (peer_device_id, peer_device_generation);
    match (remote_missing_local_governance, remote_governance_available) {
        (true, false) => BackgroundSyncPlan::DeferToPeer,
        (true, true) if local_is_canonical => BackgroundSyncPlan::GovernanceOnly,
        (true, true) => BackgroundSyncPlan::DeferToPeer,
        (false, true) => BackgroundSyncPlan::Full,
        (false, false) if local_is_canonical => BackgroundSyncPlan::Full,
        (false, false) => BackgroundSyncPlan::DeferToPeer,
    }
}

#[cfg(test)]
mod background_tests {
    use hub_core::ids::DeviceId;

    use super::{BackgroundSyncPlan, background_sync_plan};

    fn plan(
        local: u8,
        peer: u8,
        missing_governance: bool,
        governance_available: bool,
    ) -> BackgroundSyncPlan {
        background_sync_plan(
            DeviceId::from_bytes([local; 32]),
            1,
            DeviceId::from_bytes([peer; 32]),
            1,
            missing_governance,
            governance_available,
        )
    }

    #[test]
    fn background_plan_selects_stale_pull_and_serializes_equal_or_divergent_peers() {
        assert_eq!(plan(1, 2, false, true), BackgroundSyncPlan::Full);
        assert_eq!(plan(2, 1, true, false), BackgroundSyncPlan::DeferToPeer);
        assert_eq!(plan(1, 2, false, false), BackgroundSyncPlan::Full);
        assert_eq!(plan(2, 1, false, false), BackgroundSyncPlan::DeferToPeer);
        assert_eq!(plan(1, 2, true, true), BackgroundSyncPlan::GovernanceOnly);
        assert_eq!(plan(2, 1, true, true), BackgroundSyncPlan::DeferToPeer);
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
) -> Result<&'entry CatalogEntry, AccountSyncError> {
    let mut core = entries.filter(|entry| is_account_core(entry));
    let selected = core.next().ok_or(AccountSyncError::AccountCoreMissing)?;
    if core.next().is_some() {
        return Err(AccountSyncError::CatalogDescriptorConflict);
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

#[derive(Debug, thiserror::Error)]
pub enum AccountSyncError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("bound node does not match durable local identity")]
    LocalIdentityMismatch,
    #[error("device catalogs disagree on a document descriptor")]
    CatalogDescriptorConflict,
    #[error("device catalog contains an invalid document entry")]
    InvalidCatalogEntry,
    #[error("peer-governance refresh target is unavailable")]
    PeerGovernanceTargetUnavailable,
    #[error("peer-governance refresh did not reach the advertised target")]
    PeerGovernanceTargetMismatch,
    #[error("target device is not an active remote account device")]
    PeerNotActive,
    #[error("target device transport binding is unavailable")]
    PeerBindingUnavailable,
    #[error("account sync report overflowed")]
    ReportOverflow,
    #[error("account sync catalog is missing the canonical account-core document")]
    AccountCoreMissing,
    #[error("validated activity-retention state is unavailable")]
    ActivityRetentionUnavailable,
    #[error(transparent)]
    Activation(#[from] LocalAccountActivationError),
    #[error(transparent)]
    GovernanceSnapshot(#[from] PairingRootAuthorizationError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Document(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    TransportBinding(#[from] hub_store::TransportBindingStoreError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    EndpointHint(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    PeerGovernance(Box<PeerGovernanceError>),
    #[error(transparent)]
    DeviceSync(Box<DeviceSyncNetworkError>),
    #[error(transparent)]
    Rebuild(#[from] HubAccountRebuildError),
    #[error(transparent)]
    RebuildView(#[from] RebuildAccountViewError),
    #[error(transparent)]
    ActivityRetention(#[from] hub_store::ActivityRetentionStoreError),
    #[error(transparent)]
    ManifestRefresh(Box<ManifestRefreshNetworkError>),
}

impl From<DeviceCatalogError> for AccountSyncError {
    fn from(error: DeviceCatalogError) -> Self {
        Self::Catalog(Box::new(error))
    }
}

impl From<PeerGovernanceError> for AccountSyncError {
    fn from(error: PeerGovernanceError) -> Self {
        Self::PeerGovernance(Box::new(error))
    }
}

impl From<DeviceSyncNetworkError> for AccountSyncError {
    fn from(error: DeviceSyncNetworkError) -> Self {
        Self::DeviceSync(Box::new(error))
    }
}

impl From<ManifestRefreshNetworkError> for AccountSyncError {
    fn from(error: ManifestRefreshNetworkError) -> Self {
        Self::ManifestRefresh(Box::new(error))
    }
}

impl AccountSyncError {
    fn permits_manifest_refresh_fallback(&self) -> bool {
        matches!(
            self,
            Self::Catalog(error)
                if matches!(
                    error.as_ref(),
                    DeviceCatalogError::Network(
                        hub_net::DeviceCatalogClientError::Stream(_)
                            | hub_net::DeviceCatalogClientError::Frame(_)
                    )
                )
        )
    }
}

#[cfg(test)]
mod manifest_fallback_tests {
    use super::*;

    #[test]
    fn only_remote_catalog_exchange_failures_escalate_to_manifest_refresh() {
        let rejected = AccountSyncError::Catalog(Box::new(DeviceCatalogError::Network(
            hub_net::DeviceCatalogClientError::Stream(hub_net::HubStreamError::PeerStoppedResponse),
        )));
        let unavailable = AccountSyncError::Catalog(Box::new(DeviceCatalogError::Network(
            hub_net::DeviceCatalogClientError::Timeout,
        )));

        assert!(rejected.permits_manifest_refresh_fallback());
        assert!(!unavailable.permits_manifest_refresh_fallback());
    }
}
