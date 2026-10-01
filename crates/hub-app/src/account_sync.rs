use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    device_catalog::CatalogEntry,
    ids::{AccountId, CatalogId, DeviceId, DocumentId, ManifestId},
    wire::DocumentKind,
};
use hub_crypto::EntropySource;
use hub_net::{IrohEndpointAddr, endpoint_addr_from_device_route};
use hub_store::{
    DeviceRouteSelector, DeviceRouteStoreError, PeerSyncKey, RelationshipDocumentDescriptor,
};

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackgroundSyncPlan {
    Full,
    DeferToPeer,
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
        let authority = hub_viewbase::validate_complete_governance(
            identity.account_id(),
            governance.operations(),
        )?
        .authority_snapshot()?;
        let peer = authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|peer| {
                peer.device_id == peer_device_id
                    && peer.device_generation == peer_device_generation
                    && (peer.device_id != identity.device_id()
                        || peer.device_generation != identity.device_generation())
            })
            .ok_or(AccountSyncError::PeerNotActive)?;
        let route = match self.app.store().device_routes().selected_for_dial(
            &authority,
            DeviceRouteSelector {
                account_id: identity.account_id(),
                device_id: peer.device_id,
                device_generation: peer.device_generation,
            },
            observed_now_ms()?,
        ) {
            Ok(selected) => Some(selected.route().clone()),
            Err(
                DeviceRouteStoreError::RouteUnavailable
                | DeviceRouteStoreError::RouteExpired { .. }
                | DeviceRouteStoreError::RouteGenerationConflicted { .. },
            ) => None,
            Err(error) => return Err(error.into()),
        };
        endpoint_addr_from_device_route(peer.iroh_endpoint_id, route.as_ref())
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
        let initial_checkpoint = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(identity.account_id())?;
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
        let background_plan = if coordinate_background {
            self.classify_background_sync(
                identity.device_id(),
                identity.device_generation(),
                peer_device_id,
                peer_device_generation,
                &fetched,
            )?
        } else {
            BackgroundSyncPlan::Full
        };
        if background_plan == BackgroundSyncPlan::DeferToPeer {
            let route_changed =
                self.adopt_catalog_accepted_artifacts(identity.account_id(), &fetched)?;
            if route_changed {
                let _ = self.app.publish_state_invalidation(
                    identity.account_id(),
                    [crate::StateInvalidationScope::NetworkRoutes],
                );
                self.app
                    .notify_legacy_account_state_changed(identity.account_id());
            }
            return Ok(AccountSyncReport {
                account_id: identity.account_id(),
                manifest_id: authority.manifest().manifest_id,
                peer_device_id,
                peer_device_generation,
                catalog_id: fetched.catalog_id(),
                manifest_refreshed,
                refreshed_peer_governance: 0,
                documents: Vec::new(),
                disposition: AccountSyncDisposition::DeferredToPeer,
            });
        }
        let (refreshed_peer_governance, peer_refresh_failed) = self
            .refresh_peer_governance(node, destination.clone(), &authority, &fetched, entropy)
            .await?;
        let mut entries = self.union_entries(identity.account_id(), &fetched)?;
        let target = DeviceSyncTarget::new(peer_device_id, peer_device_generation, destination)?;
        let mut reports = Vec::with_capacity(entries.len());
        let core = account_core_entry(entries.values())?.clone();
        let sync = self
            .sync_entry(node, target.clone(), identity.account_id(), &core, None)
            .await?;
        reports.push(AccountDocumentSyncReport {
            document_id: core.document_id,
            sync,
        });
        let activity_admission = self
            .app
            .prepare_activity_retention_admission(identity.account_id())?;
        entries = self.union_entries(identity.account_id(), &fetched)?;
        entries.retain(|_, entry| entry_is_retained_by_floor(entry, activity_admission.selected()));

        for entry in entries
            .values()
            .filter(|entry| entry.descriptor.account.is_some() && !is_account_core(entry))
        {
            let sync = self
                .sync_entry(
                    node,
                    target.clone(),
                    identity.account_id(),
                    entry,
                    Some(&activity_admission),
                )
                .await?;
            reports.push(AccountDocumentSyncReport {
                document_id: entry.document_id,
                sync,
            });
        }
        for entry in entries
            .values()
            .filter(|entry| entry.descriptor.relationship.is_some())
        {
            let descriptor = RelationshipDocumentDescriptor::new(
                entry
                    .descriptor
                    .relationship
                    .clone()
                    .ok_or(AccountSyncError::InvalidCatalogEntry)?,
            )?;
            let sync = self
                .client
                .sync_managed_relationship_document(
                    &self.app,
                    node.endpoint(),
                    target.clone(),
                    node.signing_device(),
                    descriptor,
                )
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
        let _ = self
            .app
            .rebuild_account_reduction_with_activity_admission(&activity_admission)?;
        let final_checkpoint = self
            .app
            .rebuild_account_view_with_activity_admission(&activity_admission)?;
        if self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(identity.account_id())?
            != Some(final_checkpoint.clone())
        {
            return Err(AccountSyncError::FinalCheckpointNonCurrent { phase: "before_gc" });
        }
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
        if self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(identity.account_id())?
            != Some(final_checkpoint.clone())
        {
            return Err(AccountSyncError::FinalCheckpointNonCurrent { phase: "after_gc" });
        }
        let catalog_route_changed =
            self.adopt_catalog_accepted_artifacts(identity.account_id(), &fetched)?;
        let scopes = aggregate_sync_invalidation_scopes(
            initial_checkpoint.as_ref(),
            &final_checkpoint,
            manifest_refreshed,
            refreshed_peer_governance,
            catalog_route_changed,
        );
        if !scopes.is_empty() {
            let _ = self
                .app
                .publish_state_invalidation(identity.account_id(), scopes);
            self.app
                .notify_legacy_account_state_changed(identity.account_id());
        }
        let manifest_id = authority.manifest().manifest_id;
        if peer_refresh_failed {
            return Err(AccountSyncError::PeerGovernanceTargetUnavailable);
        }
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

    fn classify_background_sync(
        &self,
        local_device_id: DeviceId,
        local_device_generation: u32,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<BackgroundSyncPlan, AccountSyncError> {
        let Some(checkpoint) = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(fetched.account_id())?
        else {
            return Ok(BackgroundSyncPlan::Full);
        };
        let (_, local_governance) =
            crate::device_catalog::manifest_and_summaries_from_checkpoint(&self.app, &checkpoint)?;
        let governance_delta = local_governance.as_slice() != fetched.peer_governance_summaries();
        let document_delta =
            catalog_document_delta(checkpoint.frontier.documents.as_slice(), fetched.entries())?;
        let plan = background_sync_plan(
            local_device_id,
            local_device_generation,
            peer_device_id,
            peer_device_generation,
            governance_delta,
            document_delta,
            true,
        );
        if plan == BackgroundSyncPlan::DeferToPeer
            && self
                .app
                .store()
                .account_views()
                .load_current_checkpoint(fetched.account_id())?
                != Some(checkpoint.clone())
        {
            return Ok(BackgroundSyncPlan::Full);
        }
        if plan == BackgroundSyncPlan::DeferToPeer {
            let Some(ready) = self
                .app
                .store()
                .activity_retention()
                .ready(fetched.account_id())?
            else {
                return Ok(BackgroundSyncPlan::Full);
            };
            self.app.store().documents().gc_retired_activity(&ready)?;
            if self
                .app
                .store()
                .account_views()
                .load_current_checkpoint(fetched.account_id())?
                != Some(checkpoint)
            {
                return Ok(BackgroundSyncPlan::Full);
            }
        }
        Ok(plan)
    }

    fn adopt_catalog_accepted_artifacts(
        &self,
        local_account: AccountId,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<bool, AccountSyncError> {
        let checkpoint = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(local_account)?
            .ok_or(AccountSyncError::FinalCheckpointNonCurrent {
                phase: "catalog_artifacts",
            })?;
        let accepted = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect::<BTreeSet<_>>();
        let summaries = fetched
            .peer_governance_summaries()
            .iter()
            .map(|summary| (summary.peer_account, summary))
            .collect::<BTreeMap<_, _>>();
        let observed_now_ms = observed_now_ms()?;
        let mut route_changed = false;
        for card in fetched.hub_cards() {
            let peer_account = card.unsigned.account_id;
            if !accepted.contains(&peer_account) {
                return Err(AccountSyncError::AcceptedCatalogArtifactUnavailable);
            }
            let summary = summaries
                .get(&peer_account)
                .copied()
                .ok_or(AccountSyncError::AcceptedCatalogArtifactUnavailable)?;
            let outcome = self.app.adopt_catalog_accepted_contact_hub_card(
                local_account,
                card,
                summary,
                observed_now_ms,
            )?;
            if outcome.governance_changed {
                return Err(AccountSyncError::FinalCheckpointNonCurrent {
                    phase: "catalog_governance",
                });
            }
            let _artifact_changed = outcome.hub_card_changed || outcome.route_changed;
            let _route_disposition = outcome.route_disposition;
            if card.unsigned.route.is_some()
                && (outcome.embedded_selector.is_none() || !outcome.exact_selector_current)
            {
                if outcome.route_changed {
                    let _ = self.app.publish_state_invalidation(
                        local_account,
                        [crate::StateInvalidationScope::NetworkRoutes],
                    );
                    self.app.notify_legacy_account_state_changed(local_account);
                }
                return Err(AccountSyncError::AcceptedCatalogRouteUnavailable);
            }
            route_changed |= outcome.route_changed && outcome.exact_selector_current;
        }
        Ok(route_changed)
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
    ) -> Result<(u32, bool), AccountSyncError> {
        let mut refreshed = 0_u32;
        let mut failed = false;
        for requirement in fetched.refresh_requirements() {
            let Some(remote) = requirement.remote.as_ref() else {
                continue;
            };
            let Some(target_manifest_id) = remote.target_manifest_id else {
                continue;
            };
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
                .await;
            let result = match result {
                Ok(result) => result,
                Err(error) if is_remote_peer_governance_failure(&error) => {
                    failed = true;
                    tracing::warn!(
                        peer = ?requirement.peer_account,
                        ?error,
                        "account sync: peer authority refresh failed"
                    );
                    let _ = self.app.publish_state_invalidation(
                        fetched.account_id(),
                        [crate::StateInvalidationScope::NetworkRoutes],
                    );
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if result.manifest_id != target_manifest_id
                || result.frontier.local_account != fetched.account_id()
                || result.frontier.peer_account != remote.peer_account
                || result.frontier.refresh_required
            {
                return Err(AccountSyncError::PeerGovernanceTargetMismatch);
            }
            refreshed = refreshed
                .checked_add(1)
                .ok_or(AccountSyncError::ReportOverflow)?;
        }
        Ok((refreshed, failed))
    }

    async fn sync_entry(
        &self,
        node: &LocalDeviceNode,
        target: DeviceSyncTarget,
        account_id: AccountId,
        entry: &CatalogEntry,
        activity_admission: Option<&hub_store::PreparedActivityRetentionAdmission>,
    ) -> Result<DeviceSyncReport, AccountSyncError> {
        if let Some(body) = entry.descriptor.account.clone() {
            let descriptor = AccountDocumentDescriptor::new(account_id, body)
                .map_err(|_| AccountSyncError::InvalidCatalogEntry)?;
            if descriptor.document_id != entry.document_id {
                return Err(AccountSyncError::InvalidCatalogEntry);
            }
            return Ok(self
                .client
                .sync_managed_document(
                    &self.app,
                    node.endpoint(),
                    target,
                    node.signing_device(),
                    descriptor,
                    activity_admission.cloned(),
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
                .sync_managed_relationship_document(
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

fn observed_now_ms() -> Result<u64, AccountSyncError> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AccountSyncError::ClockUnavailable)?
            .as_millis(),
    )
    .map_err(|_| AccountSyncError::ClockUnavailable)
}

fn background_sync_plan(
    _local_device_id: DeviceId,
    _local_device_generation: u32,
    _peer_device_id: DeviceId,
    _peer_device_generation: u32,
    governance_delta: bool,
    document_delta: bool,
    checkpoint_current: bool,
) -> BackgroundSyncPlan {
    if governance_delta || document_delta || !checkpoint_current {
        BackgroundSyncPlan::Full
    } else {
        BackgroundSyncPlan::DeferToPeer
    }
}

fn catalog_document_delta(
    local: &[hub_core::account_view::AccountDocumentFrontier],
    remote: &[CatalogEntry],
) -> Result<bool, AccountSyncError> {
    let local = local
        .iter()
        .map(|entry| (entry.document_id, (&entry.descriptor, &entry.heads)))
        .collect::<BTreeMap<_, _>>();
    let remote = remote
        .iter()
        .map(|entry| (entry.document_id, (&entry.descriptor, &entry.heads)))
        .collect::<BTreeMap<_, _>>();
    for document_id in local
        .keys()
        .filter(|document_id| remote.contains_key(document_id))
    {
        if local[document_id].0 != remote[document_id].0 {
            return Err(AccountSyncError::CatalogDescriptorConflict);
        }
    }
    Ok(local != remote)
}

fn aggregate_sync_invalidation_scopes(
    initial: Option<&hub_core::account_view::AccountViewCheckpoint>,
    final_checkpoint: &hub_core::account_view::AccountViewCheckpoint,
    manifest_refreshed: bool,
    refreshed_peer_governance: u32,
    catalog_route_changed: bool,
) -> Vec<crate::StateInvalidationScope> {
    let projection_changed =
        initial != Some(final_checkpoint) || manifest_refreshed || refreshed_peer_governance != 0;
    if !projection_changed && !catalog_route_changed {
        return Vec::new();
    }
    let mut scopes = Vec::with_capacity(3);
    if projection_changed {
        scopes.push(crate::StateInvalidationScope::AccountProjection);
    }
    let contacts_changed = initial.is_none_or(|initial| {
        initial.snapshot.id_body.contacts != final_checkpoint.snapshot.id_body.contacts
    });
    if catalog_route_changed
        || route_authority_changed(
            contacts_changed,
            manifest_refreshed,
            refreshed_peer_governance,
        )
    {
        scopes.push(crate::StateInvalidationScope::NetworkRoutes);
    }
    let activity_changed = initial.is_none_or(|initial| {
        initial.snapshot.id_body.activity_retention
            != final_checkpoint.snapshot.id_body.activity_retention
            || initial.snapshot.id_body.activity != final_checkpoint.snapshot.id_body.activity
    });
    if activity_changed {
        scopes.push(crate::StateInvalidationScope::Activity);
    }
    scopes
}

const fn route_authority_changed(
    contacts_changed: bool,
    manifest_refreshed: bool,
    refreshed_peer_governance: u32,
) -> bool {
    contacts_changed || manifest_refreshed || refreshed_peer_governance != 0
}

#[cfg(test)]
mod background_tests {
    use hub_core::{
        account_view::AccountDocumentFrontier,
        device_catalog::CatalogEntry,
        device_sync::SyncHeads,
        document::SyncDocumentDescriptor,
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        ids::{AccountId, DeviceId},
        wire::{DocumentKind, WireVersion},
    };

    use super::{
        BackgroundSyncPlan, background_sync_plan, catalog_document_delta, route_authority_changed,
    };

    fn plan(
        local: u8,
        peer: u8,
        governance_delta: bool,
        document_delta: bool,
        checkpoint_current: bool,
    ) -> BackgroundSyncPlan {
        background_sync_plan(
            DeviceId::from_bytes([local; 32]),
            1,
            DeviceId::from_bytes([peer; 32]),
            1,
            governance_delta,
            document_delta,
            checkpoint_current,
        )
    }

    #[test]
    fn background_plan_is_full_for_any_delta_or_noncurrent_checkpoint_in_both_orders() {
        for local_first in [true, false] {
            let (local, peer) = if local_first { (1, 2) } else { (2, 1) };
            for governance_delta in [false, true] {
                for document_delta in [false, true] {
                    for checkpoint_current in [false, true] {
                        let expected = if governance_delta || document_delta || !checkpoint_current
                        {
                            BackgroundSyncPlan::Full
                        } else {
                            BackgroundSyncPlan::DeferToPeer
                        };
                        assert_eq!(
                            plan(
                                local,
                                peer,
                                governance_delta,
                                document_delta,
                                checkpoint_current,
                            ),
                            expected,
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn authority_only_refresh_invalidates_network_routes() {
        assert!(!route_authority_changed(false, false, 0));
        assert!(route_authority_changed(true, false, 0));
        assert!(route_authority_changed(false, true, 0));
        assert!(route_authority_changed(false, false, 1));
    }

    #[test]
    fn catalog_document_delta_is_two_way_exact_and_rejects_descriptor_conflict() {
        let account = AccountId::from_bytes([7; 32]);
        let body = DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        };
        let descriptor = SyncDocumentDescriptor::account(body.clone());
        let document_id = descriptor.derive_document_id().unwrap();
        let heads = SyncHeads::new(vec![[8; 32]]).unwrap();
        let local = vec![AccountDocumentFrontier {
            document_id,
            descriptor: descriptor.clone(),
            revision: 9,
            heads: heads.clone(),
        }];
        let remote = vec![CatalogEntry {
            version: WireVersion::new(),
            document_id,
            descriptor: descriptor.clone(),
            heads: heads.clone(),
        }];
        assert!(!catalog_document_delta(&local, &remote).unwrap());
        assert!(catalog_document_delta(&local, &[]).unwrap());
        assert!(catalog_document_delta(&[], &remote).unwrap());
        let mut different_heads = remote.clone();
        different_heads[0].heads = SyncHeads::new(vec![[9; 32]]).unwrap();
        assert!(catalog_document_delta(&local, &different_heads).unwrap());
        let mut conflict = remote;
        conflict[0].descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
            document_kind: DocumentKind::NOTE,
            partition: 1,
            ..body
        });
        assert!(catalog_document_delta(&local, &conflict).is_err());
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

fn entry_is_retained_by_floor(
    entry: &CatalogEntry,
    floor: Option<&hub_core::view::ActivityRetentionView>,
) -> bool {
    let Some(body) = entry.descriptor.account.as_ref() else {
        return true;
    };
    if body.document_kind != DocumentKind::ACTIVITY {
        return true;
    }
    floor.is_none_or(|floor| {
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
    #[error("account sync report overflowed")]
    ReportOverflow,
    #[error("account sync catalog is missing the canonical account-core document")]
    AccountCoreMissing,
    #[error("validated activity-retention state is unavailable")]
    ActivityRetentionUnavailable,
    #[error("final account-view checkpoint is not current {phase}")]
    FinalCheckpointNonCurrent { phase: &'static str },
    #[error("accepted catalog artifact is unavailable")]
    AcceptedCatalogArtifactUnavailable,
    #[error("accepted catalog embedded route is unavailable")]
    AcceptedCatalogRouteUnavailable,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error(transparent)]
    AcceptedCatalogAdoption(#[from] crate::AcceptedContactHubCardAdoptionError),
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
    AccountViewCheckpoint(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    EndpointHint(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    DeviceRoute(#[from] DeviceRouteStoreError),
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

fn is_remote_peer_governance_failure(error: &PeerGovernanceError) -> bool {
    matches!(
        error,
        PeerGovernanceError::Network(_)
            | PeerGovernanceError::InvalidClosure
            | PeerGovernanceError::InvalidPagination
            | PeerGovernanceError::Shape(_)
            | PeerGovernanceError::Canonical(_)
            | PeerGovernanceError::PeerShape(_)
            | PeerGovernanceError::Crypto(hub_crypto::CryptoError::InvalidSignature)
            | PeerGovernanceError::RefreshStore(
                hub_store::PeerGovernanceRefreshStoreError::InvalidPage
                    | hub_store::PeerGovernanceRefreshStoreError::PageContinuity
                    | hub_store::PeerGovernanceRefreshStoreError::InvalidClosure
                    | hub_store::PeerGovernanceRefreshStoreError::MissingTarget
                    | hub_store::PeerGovernanceRefreshStoreError::TargetManifestMismatch
                    | hub_store::PeerGovernanceRefreshStoreError::InvalidEvidence
                    | hub_store::PeerGovernanceRefreshStoreError::ConflictingEvidence
                    | hub_store::PeerGovernanceRefreshStoreError::PageIndexExhausted
                    | hub_store::PeerGovernanceRefreshStoreError::ManifestCatalog(_)
            )
    )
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

    #[test]
    fn individual_peer_refresh_failures_do_not_hide_local_authority_errors() {
        assert!(is_remote_peer_governance_failure(
            &PeerGovernanceError::Network(hub_net::PeerGovernanceClientError::Timeout,)
        ));
        assert!(is_remote_peer_governance_failure(
            &PeerGovernanceError::InvalidClosure
        ));
        assert!(is_remote_peer_governance_failure(
            &PeerGovernanceError::RefreshStore(
                hub_store::PeerGovernanceRefreshStoreError::TargetManifestMismatch,
            )
        ));
        assert!(!is_remote_peer_governance_failure(
            &PeerGovernanceError::Store(hub_store::PeerGovernanceStoreError::Corrupt,)
        ));
        assert!(!is_remote_peer_governance_failure(
            &PeerGovernanceError::AuthorityChanged
        ));
        assert!(!is_remote_peer_governance_failure(
            &PeerGovernanceError::Unauthorized
        ));
        assert!(!is_remote_peer_governance_failure(
            &PeerGovernanceError::Unavailable
        ));
        assert!(!is_remote_peer_governance_failure(
            &PeerGovernanceError::RefreshStore(hub_store::PeerGovernanceRefreshStoreError::Corrupt)
        ));
        assert!(!is_remote_peer_governance_failure(
            &PeerGovernanceError::RefreshStore(
                hub_store::PeerGovernanceRefreshStoreError::QuotaExceeded,
            )
        ));
    }
}
