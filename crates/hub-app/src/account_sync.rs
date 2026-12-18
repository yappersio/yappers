use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_core::{
    device_catalog::CatalogEntry,
    ids::{AccountId, CatalogId, DeviceId, DocumentId, ManifestId},
};
use hub_crypto::EntropySource;
use hub_net::{IrohEndpointAddr, endpoint_addr_from_device_route};
use hub_store::{
    DeviceRouteSelector, DeviceRouteStoreError, PeerSyncKey, RelationshipDocumentDescriptor,
};
use tokio::time::Instant;

mod relationship_failures;
pub(crate) use relationship_failures::RelationshipSyncFailures;

use crate::{
    AcceptedContactHubCardAdoptionError, DeviceCatalogError, HubAccountRebuildError, HubApp,
    LocalAccountActivationError, LocalDeviceNode, ManifestRefreshNetworkError,
    PairingRootAuthorizationError, PairingRuntimeError, PeerGovernanceError,
    RebuildAccountViewError,
    device_catalog::{
        FetchedDeviceCatalog, core_entries_newest_first, is_account_core, local_holds_peer_target,
        synced_core_entries,
    },
    hub_card_bootstrap_import::CatalogContactAdoption,
    pairing_authorization::load_current_governance,
    sync::{
        AccountDocumentDescriptor, DeviceSyncClient, DeviceSyncNetworkError, DeviceSyncReport,
        DeviceSyncRuntimeConfig, DeviceSyncTarget,
    },
};

/// Ticks whenever a pass finishes a unit of work, so a slow pass is told from a stuck one.
#[derive(Clone, Default)]
pub(crate) struct PassProgress {
    ticks: Arc<AtomicU64>,
    notify: Arc<tokio::sync::Notify>,
}

impl PassProgress {
    /// Records one finished unit of work.
    pub(crate) fn tick(&self) {
        self.ticks.fetch_add(1, Ordering::AcqRel);
        self.notify.notify_one();
    }

    /// How many units of work finished since this pass started.
    pub(crate) fn count(&self) -> u64 {
        self.ticks.load(Ordering::Acquire)
    }

    /// Resolves at the next finished unit of work.
    pub(crate) async fn ticked(&self) {
        self.notify.notified().await;
    }
}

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
    /// The core identity remains explicit when unchanged documents are skipped.
    pub account_core_document_id: Option<DocumentId>,
    /// Whole-pass evidence or document progress, including deferred adoption
    /// and source changes committed by checkpoint maintenance.
    pub changed: bool,
    pub disposition: AccountSyncDisposition,
    /// Contacts whose sibling catalog artifacts were skipped with a warning this pass.
    pub skipped_contacts: u32,
    /// Contacts for which this device already held a newer artifact than the sibling's.
    pub superseded_contacts: u32,
    /// The last per-contact skip or supersession detail.
    pub last_contact_skip: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountSyncDisposition {
    Converged,
    DeferredToPeer,
    /// Every document applied but the relationship documents this pass skipped.
    PartiallyConverged,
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
        // A4: before any signed route of the sibling is known, a words-only restore dials the
        // sibling its locator named at the relay it named.
        if route.is_none()
            && let Some(hinted) = self.app.sibling_dial_hint(
                peer.device_id,
                peer.device_generation,
                peer.iroh_endpoint_id,
            )
        {
            return Ok(hinted);
        }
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
        let progress = PassProgress::default();
        self.sync_peer_inner(
            node,
            destination,
            peer_device_id,
            peer_device_generation,
            entropy,
            false,
            &progress,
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
        progress: &PassProgress,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        self.sync_peer_inner(
            node,
            destination,
            peer_device_id,
            peer_device_generation,
            entropy,
            true,
            progress,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn sync_peer_inner<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        entropy: &mut E,
        coordinate_background: bool,
        progress: &PassProgress,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        // A restore or another sibling can change the account between
        // preparation and commit. Reopen the whole pass against fresh heads.
        // Keep each entropy reborrow inside its own attempt, with no lending
        // async closure between this future and the scheduler's spawn.
        let mut retries = 0;
        let mut committed_core_changes = 0_u32;
        let account_id = node.identity().account_id();
        let report = loop {
            let result = Box::pin(self.sync_peer_attempt(
                node,
                destination.clone(),
                peer_device_id,
                peer_device_generation,
                &mut *entropy,
                coordinate_background,
                progress,
                &mut committed_core_changes,
            ))
            .await;
            let delay = match result {
                Ok(report) => break report,
                Err(error) => match error.retry_delay(retries) {
                    Some(delay) => delay,
                    None => {
                        if committed_core_changes > 0
                            || self.app.own_devices_refresh_needed(account_id)
                        {
                            self.app.refresh_own_devices(account_id);
                        }
                        return Err(error);
                    }
                },
            };
            retries += 1;
            tokio::time::sleep(delay).await;
        };
        // A sibling's newest device declaration can arrive on any sync path, including the
        // deferred or unchanged-catalog path that skips checkpoint maintenance. Refresh the
        // label cache before the Devices page re-reads the governance-backed device list.
        if own_devices_need_refresh(
            retries,
            report.manifest_refreshed,
            committed_core_changes,
        ) || self.app.own_devices_refresh_needed(report.account_id)
        {
            self.app.refresh_own_devices(report.account_id);
        }
        if node.identity().kind() == hub_store::LocalIdentityKind::Restored {
            crate::run_store_work(|| self.app.note_restored_sibling_sync(&report));
        }
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    async fn sync_peer_attempt<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        entropy: &mut E,
        coordinate_background: bool,
        progress: &PassProgress,
        committed_core_changes: &mut u32,
    ) -> Result<AccountSyncReport, AccountSyncError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = crate::scoped_room::metrics::Timer::start(
            crate::scoped_room::metrics::Phase::AccountSyncPass,
        );
        let identity = node.identity();
        if self.app.store().local_identity()? != Some(identity) {
            return Err(AccountSyncError::LocalIdentityMismatch);
        }
        let initial_revision = self
            .app
            .store()
            .account_views()
            .evidence_revision(identity.account_id())?;
        let initial_view = self
            .app
            .store()
            .account_views()
            .current_view(identity.account_id())?;
        let local_id = crate::run_store_work(|| {
            crate::device_catalog::local_catalog_id(&self.app, identity.account_id())
        })?;
        let memo_key = (
            identity.account_id(),
            peer_device_id,
            peer_device_generation,
        );
        let memo = self
            .app
            .catalog_memos
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&memo_key);
        let known = memo
            .filter(|(_, local)| *local == local_id)
            .map(|(remote, _)| remote);
        let (fetched, manifest_refreshed, authority) = self
            .fetch_sibling_catalog(
                node,
                &destination,
                peer_device_id,
                peer_device_generation,
                known,
                entropy,
            )
            .await?;
        progress.tick();
        // Root-signed buddy state is catalog metadata, even on an otherwise unchanged pass.
        let backup_changed = crate::run_store_work(|| {
            crate::device_catalog::adopt_catalog_backup_trust(&self.app, &fetched, &authority)
        })?;
        // P-1: the sibling answered with this device's last known catalog id. Only the newest
        // core session runs, for mailbox state; no catalog data is adopted or synced.
        if fetched.unchanged() {
            self.adopt_profile_cards(identity.account_id(), &fetched)?;
            let (documents, core_document_id) = self
                .sync_newest_core(
                    node,
                    destination.clone(),
                    peer_device_id,
                    peer_device_generation,
                    progress,
                    committed_core_changes,
                )
                .await?;
            // The memo stays only while the core session applied nothing.
            if documents
                .iter()
                .all(|document| document.sync.applied_changes == 0)
            {
                self.remember_catalog(memo_key, fetched.catalog_id(), local_id)?;
            }
            return Ok(AccountSyncReport {
                account_id: identity.account_id(),
                manifest_id: authority.manifest().manifest_id,
                peer_device_id,
                peer_device_generation,
                catalog_id: fetched.catalog_id(),
                manifest_refreshed,
                refreshed_peer_governance: 0,
                changed: backup_changed || !documents.is_empty(),
                documents,
                account_core_document_id: Some(core_document_id),
                disposition: AccountSyncDisposition::DeferredToPeer,
                skipped_contacts: 0,
                superseded_contacts: 0,
                last_contact_skip: None,
            });
        }
        let background_plan = if coordinate_background {
            self.classify_background_sync(&fetched)?
        } else {
            BackgroundSyncPlan::Full
        };
        if background_plan == BackgroundSyncPlan::DeferToPeer {
            let adoption = self.adopt_catalog_once(
                identity.account_id(),
                peer_device_id,
                peer_device_generation,
                &fetched,
            )?;
            // Contact cards are catalog data, not a document delta: a deferred pass adopts them.
            self.adopt_profile_cards(identity.account_id(), &fetched)?;
            // Mailbox state can change without changing any document heads.
            let (documents, core_document_id, skipped_documents, refused_pushes) = self
                .sync_documents(
                    node,
                    destination,
                    peer_device_id,
                    peer_device_generation,
                    &authority,
                    &fetched,
                    self.app
                        .account_core_target_generation(identity.account_id())?,
                    progress,
                    committed_core_changes,
                )
                .await?;
            let mut scopes = adoption.invalidation_scopes();
            // Each adopted peer was notified precisely at its durable commit.
            // Keep projection publication without manufacturing an unknown route audit.
            if !manifest_refreshed {
                scopes.retain(|scope| *scope != crate::StateInvalidationScope::NetworkRoutes);
            }
            if !scopes.is_empty() {
                let _ = self
                    .app
                    .publish_state_invalidation(identity.account_id(), scopes);
            }
            if skipped_documents == 0 && refused_pushes == 0 && adoption.skipped_contacts == 0 {
                self.remember_catalog(memo_key, fetched.catalog_id(), local_id)?;
            }
            return Ok(AccountSyncReport {
                account_id: identity.account_id(),
                manifest_id: authority.manifest().manifest_id,
                peer_device_id,
                peer_device_generation,
                catalog_id: fetched.catalog_id(),
                manifest_refreshed,
                refreshed_peer_governance: 0,
                changed: pass_changed(
                    initial_revision,
                    self.app
                        .store()
                        .account_views()
                        .evidence_revision(identity.account_id())?,
                    manifest_refreshed,
                    0,
                    &adoption,
                    &documents,
                ) || backup_changed,
                documents,
                account_core_document_id: Some(core_document_id),
                disposition: AccountSyncDisposition::DeferredToPeer,
                skipped_contacts: adoption.skipped_contacts,
                superseded_contacts: adoption.superseded_contacts,
                last_contact_skip: adoption.last_contact_skip,
            });
        }
        // R-SYNC-6: the sibling's relationships are reserved here first, as at pairing, so
        // refreshing those peers draws on the relationship budget, never the room one, and their
        // documents commit into the reservation. A relationship past a local limit stays
        // unreserved and is skipped like any other peer.
        let growth_evidence = crate::run_store_work(|| {
            self.app
                .store()
                .account_views()
                .load_checkpoint_candidate(identity.account_id())
        })
        .map_err(|error| {
            RebuildAccountViewError::Prepare(Box::new(
                crate::account_view_publication::AccountViewPublicationError::Store(error),
            ))
        })?;
        let reservations = self.app.store().relationships();
        let reserved = crate::run_store_work(|| {
            reservations
                .prepare_catalog_growth_admission(&growth_evidence, fetched.entries())
                .and_then(|proof| {
                    reservations.reserve_sibling_catalog_with_growth_admission(
                        identity.account_id(),
                        fetched.entries(),
                        &proof,
                    )
                })
        });
        match reserved {
            Ok(()) => {}
            Err(hub_store::RelationshipStoreError::Store(error)) => return Err(error.into()),
            Err(
                error @ (hub_store::RelationshipStoreError::RetirementCasConflict
                | hub_store::RelationshipStoreError::PublicationCasConflict),
            ) => {
                return Err(AccountSyncError::DeviceSync(Box::new(
                    DeviceSyncNetworkError::RelationshipRegistry(Box::new(error.into())),
                )));
            }
            Err(error) => tracing::warn!(
                ?error,
                "account sync: a sibling's relationships could not all be reserved"
            ),
        }
        let (refreshed_peer_governance, peer_refresh_failure) = self
            .refresh_peer_governance(
                node,
                destination.clone(),
                &authority,
                &fetched,
                entropy,
                progress,
            )
            .await?;
        let core_target_generation = self
            .app
            .account_core_target_generation(identity.account_id())?;
        let (reports, core_document_id, skipped_documents, refused_pushes) = self
            .sync_documents(
                node,
                destination,
                peer_device_id,
                peer_device_generation,
                &authority,
                &fetched,
                core_target_generation,
                progress,
                committed_core_changes,
            )
            .await?;
        // Code review app-sync-dm #6: a pass that changed nothing keeps the current view.
        let unchanged = reports.is_empty()
            && !manifest_refreshed
            && refreshed_peer_governance == 0
            && self
                .app
                .store()
                .account_views()
                .evidence_revision(identity.account_id())?
                == initial_revision;
        let current = if unchanged {
            self.app
                .store()
                .account_views()
                .current_view(identity.account_id())?
        } else {
            None
        };
        let final_view = match current {
            Some(view) => view,
            None => crate::run_store_work(|| -> Result<_, AccountSyncError> {
                let rebuilt = self.app.current_view(identity.account_id())?;
                let current = self
                    .app
                    .store()
                    .account_views()
                    .current_view(identity.account_id())?
                    .ok_or(AccountSyncError::FinalCheckpointNonCurrent { phase: "rebuild" })?;
                if current.state().view_root != rebuilt.state().view_root {
                    return Err(AccountSyncError::FinalCheckpointNonCurrent { phase: "rebuild" });
                }
                Ok(current)
            })?,
        };
        let adoption = self.adopt_catalog_once(
            identity.account_id(),
            peer_device_id,
            peer_device_generation,
            &fetched,
        )?;
        self.adopt_profile_cards(identity.account_id(), &fetched)?;
        let mut scopes = aggregate_sync_invalidation_scopes(
            initial_view.as_ref(),
            &final_view,
            manifest_refreshed,
            refreshed_peer_governance,
            adoption.governance_changed,
            adoption.routes_changed(),
        );
        if !manifest_refreshed && reports.is_empty() {
            scopes.retain(|scope| *scope != crate::StateInvalidationScope::NetworkRoutes);
        }
        if !scopes.is_empty() {
            let _ = self
                .app
                .publish_state_invalidation(identity.account_id(), scopes);
        }
        // P-ACCOUNT-LOG AL5: a sibling may have brought activity to cover, or the checkpoint
        // that lets this store prune its own; a failure leaves it for the next pass.
        if let Err(error) = self
            .app
            .account_checkpoints()
            .maintain(node.signing_device(), observed_now_ms()?)
        {
            tracing::warn!(
                ?error,
                "account sync: account checkpoint maintenance failed"
            );
        }
        let manifest_id = authority.manifest().manifest_id;
        if let Some(detail) = peer_refresh_failure {
            return Err(AccountSyncError::PeerGovernanceRefreshFailed { detail });
        }
        if skipped_documents == 0
            && refused_pushes == 0
            && adoption.skipped_contacts == 0
            && peer_refresh_failure.is_none()
        {
            self.remember_catalog(memo_key, fetched.catalog_id(), local_id)?;
        }
        let changed = pass_changed(
            initial_revision,
            self.app
                .store()
                .account_views()
                .evidence_revision(identity.account_id())?,
            manifest_refreshed,
            refreshed_peer_governance,
            &adoption,
            &reports,
        ) || backup_changed;
        Ok(AccountSyncReport {
            account_id: identity.account_id(),
            manifest_id,
            peer_device_id,
            peer_device_generation,
            catalog_id: fetched.catalog_id(),
            refreshed_peer_governance,
            manifest_refreshed,
            documents: reports,
            account_core_document_id: Some(core_document_id),
            changed,
            disposition: if skipped_documents == 0 {
                AccountSyncDisposition::Converged
            } else {
                AccountSyncDisposition::PartiallyConverged
            },
            skipped_contacts: adoption.skipped_contacts,
            superseded_contacts: adoption.superseded_contacts,
            last_contact_skip: adoption.last_contact_skip,
        })
    }

    /// Catalog phase: the sibling's catalog under this device's current authority; a stream
    /// the sibling closed is read once more, then the own manifest is refreshed from the
    /// sibling and the catalog read again (whether it was is the second value).
    #[allow(clippy::too_many_arguments)]
    async fn fetch_sibling_catalog<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: &IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        known: Option<hub_core::ids::CatalogId>,
        entropy: &mut E,
    ) -> Result<(FetchedDeviceCatalog, bool, crate::CurrentManifestAuthority), AccountSyncError>
    {
        let identity = node.identity();
        let mut authority = self.app.current_manifest_authority(identity.account_id())?;
        let initial = self
            .fetch_catalog(
                node,
                destination.clone(),
                &authority,
                peer_device_id,
                peer_device_generation,
                known,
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
                    known,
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
                        known,
                        entropy,
                    )
                    .await?,
                    true,
                )
            }
            Err(error) => return Err(error),
        };
        Ok((fetched, manifest_refreshed, authority))
    }

    /// Documents phase: the account cores newest first, then the other account documents and
    /// the relationships the catalogs disagree on. One account document or relationship that
    /// cannot apply is skipped with its backoff (the third value counts them); a core fails the
    /// pass.
    #[allow(clippy::too_many_arguments)]
    async fn sync_documents(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        authority: &crate::CurrentManifestAuthority,
        fetched: &FetchedDeviceCatalog,
        core_target_generation: u32,
        progress: &PassProgress,
        committed_core_changes: &mut u32,
    ) -> Result<(Vec<AccountDocumentSyncReport>, DocumentId, u32, u32), AccountSyncError> {
        let identity = node.identity();
        let local_entries = self.local_catalog_entries(identity.account_id())?;
        let mut entries = self.union_entries(&local_entries, fetched)?;
        let target = DeviceSyncTarget::new(peer_device_id, peer_device_generation, destination)?;
        let mut pass = self.client.open_pass(target.clone());
        let mut reports = Vec::with_capacity(entries.len());
        let remote_entries: BTreeMap<_, _> = fetched
            .entries()
            .iter()
            .map(|entry| (entry.document_id, entry))
            .collect();
        // P-ACCOUNT-LOG AL6, newest first: the newest two account-core generations, the one this
        // device writes to, and any other the peer offers (its own target) that this store still
        // holds. A generation this store detached is never fetched back.
        let cores = core_sync_candidates(
            &entries,
            &local_entries,
            &remote_entries,
            core_target_generation,
        );
        let core_document_id = cores
            .first()
            .ok_or(AccountSyncError::AccountCoreMissing)?
            .document_id;
        for core in &cores {
            let document_changed = document_needs_sync(
                local_entries.get(&core.document_id),
                remote_entries.get(&core.document_id).copied(),
            )?;
            // Private mailbox pages share the newest core session, independently of document heads.
            if !document_changed && core.document_id != core_document_id {
                continue;
            }
            let sync = self
                .sync_entry(node, target.clone(), identity.account_id(), core, &mut pass)
                .await?;
            *committed_core_changes =
                committed_core_changes.saturating_add(sync.applied_changes);
            progress.tick();
            if document_changed || sync.applied_changes > 0 || sync.mailbox_changed {
                reports.push(AccountDocumentSyncReport {
                    document_id: core.document_id,
                    sync,
                });
            }
        }
        // The core and peer authority may have committed since the catalog
        // fetch. Use fresh stored local heads, never the remote-preferred union.
        let local_entries = self.local_catalog_entries(identity.account_id())?;
        entries = self.union_entries(&local_entries, fetched)?;

        let failures = &self.app.relationship_sync_failures;
        let mut skipped_documents = 0_u32;
        let mut refused_pushes = 0_u32;
        for entry in entries
            .values()
            .filter(|entry| entry.descriptor.account.is_some() && !is_account_core(entry))
        {
            if !document_needs_sync(
                local_entries.get(&entry.document_id),
                remote_entries.get(&entry.document_id).copied(),
            )? {
                continue;
            }
            let body = entry
                .descriptor
                .account
                .clone()
                .ok_or(AccountSyncError::InvalidCatalogEntry)?;
            let descriptor = AccountDocumentDescriptor::new(identity.account_id(), body)
                .map_err(|_| AccountSyncError::InvalidCatalogEntry)?;
            if descriptor.document_id != entry.document_id {
                return Err(AccountSyncError::InvalidCatalogEntry);
            }
            // Code review app-sync-dm #2: one account document this pass cannot apply is
            // skipped with the relationships' keyed backoff; the other documents still apply.
            let key = (
                identity.account_id(),
                peer_device_id,
                peer_device_generation,
                entry.document_id,
            );
            let fingerprint = relationship_failures::fingerprint(
                local_entries.get(&entry.document_id),
                remote_entries.get(&entry.document_id).copied(),
                authority.manifest().manifest_id,
                None,
                self.app.store().relationship_repair_epoch(),
            );
            if !failures.should_attempt(key, fingerprint, Instant::now()) {
                skipped_documents = skipped_documents.saturating_add(1);
                progress.tick();
                continue;
            }
            progress.tick();
            let sync = match self
                .client
                .sync_managed_document(
                    &self.app,
                    node.endpoint(),
                    target.clone(),
                    node.signing_device(),
                    descriptor,
                    &mut pass,
                )
                .await
            {
                Ok(sync) => {
                    failures.succeeded(key);
                    sync
                }
                Err(error) if error.is_transport_failure() => return Err(error.into()),
                Err(error) if relationship_failures::is_local_failure(&error) => {
                    return Err(error.into());
                }
                Err(error) => {
                    skipped_documents = skipped_documents.saturating_add(1);
                    if failures.reject(key, fingerprint, Instant::now()) {
                        tracing::warn!(
                            ?error,
                            "account sync: an account document was skipped; the rest apply"
                        );
                    }
                    continue;
                }
            };
            reports.push(AccountDocumentSyncReport {
                document_id: entry.document_id,
                sync,
            });
        }
        for entry in entries
            .values()
            .filter(|entry| entry.descriptor.relationship.is_some())
        {
            if !document_needs_sync(
                local_entries.get(&entry.document_id),
                remote_entries.get(&entry.document_id).copied(),
            )? {
                continue;
            }
            let descriptor = RelationshipDocumentDescriptor::new(
                entry
                    .descriptor
                    .relationship
                    .clone()
                    .ok_or(AccountSyncError::InvalidCatalogEntry)?,
            )?;
            // Test round #32/#43: one document this pass cannot apply is skipped, with one
            // warning per change, and retried with backoff or once anything about it changes;
            // the other documents still apply.
            let key = (
                identity.account_id(),
                peer_device_id,
                peer_device_generation,
                entry.document_id,
            );
            let fingerprint = relationship_failures::fingerprint(
                local_entries.get(&entry.document_id),
                remote_entries.get(&entry.document_id).copied(),
                authority.manifest().manifest_id,
                self.app
                    .store()
                    .peer_governance()
                    .persisted_frontier_token(
                        identity.account_id(),
                        descriptor.id_body.peer_account,
                    )
                    .ok()
                    .flatten()
                    .as_ref(),
                self.app.store().relationship_repair_epoch(),
            );
            if !failures.should_attempt(key, fingerprint, Instant::now()) {
                skipped_documents = skipped_documents.saturating_add(1);
                progress.tick();
                continue;
            }
            progress.tick();
            let sync = match self
                .client
                .sync_managed_relationship_document(
                    &self.app,
                    node.endpoint(),
                    target.clone(),
                    node.signing_device(),
                    descriptor,
                    &mut pass,
                )
                .await
            {
                Ok(sync) => {
                    failures.succeeded(key);
                    sync
                }
                // A new contact's lane: the sibling holds no authority for that contact yet,
                // so it refused the push and pulls the document itself, refreshing the
                // authority first (P-SIBLING-SYNC). This pass goes on with the rest.
                Err(error) if error.sibling_pulls_refused_relationship() => {
                    refused_pushes = refused_pushes.saturating_add(1);
                    tracing::debug!(
                        document = ?entry.document_id,
                        "account sync: the sibling pulls a pushed relationship itself"
                    );
                    continue;
                }
                Err(error) if error.is_transport_failure() => return Err(error.into()),
                Err(error) if relationship_failures::is_local_failure(&error) => {
                    return Err(error.into());
                }
                Err(error) => {
                    skipped_documents = skipped_documents.saturating_add(1);
                    if failures.reject(key, fingerprint, Instant::now()) {
                        tracing::warn!(
                            ?error,
                            "account sync: a relationship document was skipped; the rest apply"
                        );
                    }
                    continue;
                }
            };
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
        Ok((reports, core_document_id, skipped_documents, refused_pushes))
    }

    /// The newest account-core session alone: mailbox state rides it even when no document
    /// changed.
    async fn sync_newest_core(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        progress: &PassProgress,
        committed_core_changes: &mut u32,
    ) -> Result<(Vec<AccountDocumentSyncReport>, DocumentId), AccountSyncError> {
        let account = node.identity().account_id();
        let local_entries = self.local_catalog_entries(account)?;
        let core = core_entries_newest_first(local_entries.values())
            .into_iter()
            .next()
            .map(|(_, entry)| entry.clone())
            .ok_or(AccountSyncError::AccountCoreMissing)?;
        let target = DeviceSyncTarget::new(peer_device_id, peer_device_generation, destination)?;
        let mut pass = self.client.open_pass(target.clone());
        let sync = self
            .sync_entry(node, target, account, &core, &mut pass)
            .await?;
        *committed_core_changes = committed_core_changes.saturating_add(sync.applied_changes);
        progress.tick();
        let documents = if sync.applied_changes > 0 || sync.mailbox_changed {
            vec![AccountDocumentSyncReport {
                document_id: core.document_id,
                sync,
            }]
        } else {
            Vec::new()
        };
        Ok((documents, core.document_id))
    }

    fn classify_background_sync(
        &self,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<BackgroundSyncPlan, AccountSyncError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = crate::scoped_room::metrics::Timer::start(
            crate::scoped_room::metrics::Phase::AccountSync,
        );
        let Some(view) = self
            .app
            .store()
            .account_views()
            .current_view(fetched.account_id())?
        else {
            return Ok(BackgroundSyncPlan::Full);
        };
        let (_, local_governance) =
            crate::device_catalog::manifest_and_summaries_from_view(&self.app, &view)?;
        let governance_delta = local_governance.as_slice() != fetched.peer_governance_summaries();
        let live_documents: Vec<_> = view
            .header()
            .documents
            .as_slice()
            .iter()
            .chain(
                view.peers()
                    .values()
                    .filter_map(|row| row.document.as_ref()),
            )
            .cloned()
            .collect();
        let document_delta = catalog_document_delta(&live_documents, fetched.entries())?;
        let plan = if governance_delta || document_delta {
            BackgroundSyncPlan::Full
        } else {
            BackgroundSyncPlan::DeferToPeer
        };
        if plan == BackgroundSyncPlan::DeferToPeer
            && self
                .app
                .store()
                .account_views()
                .current_view(fetched.account_id())?
                .map(|current| current.state().view_root)
                != Some(view.state().view_root)
        {
            return Ok(BackgroundSyncPlan::Full);
        }
        Ok(plan)
    }

    /// Test round #13: the contacts' profile cards the sibling sent, so names show at once. The
    /// projection is invalidated only when a card was new or newer.
    fn adopt_profile_cards(
        &self,
        local_account: AccountId,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<(), AccountSyncError> {
        if crate::device_catalog::adopt_catalog_profile_cards(
            &self.app,
            local_account,
            fetched.profile_cards(),
            observed_now_ms()?,
        ) > 0
        {
            self.app.notify_contact_profiles_changed(local_account);
        }
        Ok(())
    }

    /// [`Self::adopt_catalog_accepted_artifacts`], unless this route's last clean adoption was
    /// of the same catalog under the same local evidence (code review app-sync-dm #6).
    fn adopt_catalog_once(
        &self,
        local_account: AccountId,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<CatalogAdoptionOutcome, AccountSyncError> {
        #[cfg(any(test, feature = "swarm-hooks"))]
        let _timer = crate::scoped_room::metrics::Timer::start(
            crate::scoped_room::metrics::Phase::AccountSync,
        );
        let key = (local_account, peer_device_id, peer_device_generation);
        let revision = self
            .app
            .store()
            .account_views()
            .evidence_revision(local_account)?;
        let adopted = self
            .app
            .catalog_adoptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            == Some(&(fetched.catalog_id(), revision));
        if adopted {
            return Ok(CatalogAdoptionOutcome::default());
        }
        let outcome = self.adopt_catalog_accepted_artifacts(local_account, fetched)?;
        let mut memo = self
            .app
            .catalog_adoptions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if outcome.skipped_contacts == 0 && !outcome.governance_changed {
            let revision = self
                .app
                .store()
                .account_views()
                .evidence_revision(local_account)?;
            if memo.len() >= hub_core::limits::ACTIVE_DEVICES && !memo.contains_key(&key) {
                memo.clear();
            }
            memo.insert(key, (fetched.catalog_id(), revision));
        } else {
            memo.remove(&key);
        }
        Ok(outcome)
    }

    /// Adopts eligible accepted/inbound-pending cards one contact at a time. A contact's
    /// problem never aborts the pass: a newer local artifact is kept quietly, anything else
    /// is skipped with one warning and its manifest refresh is re-armed through the route
    /// invalidation. Only local store failures fail the pass.
    fn adopt_catalog_accepted_artifacts(
        &self,
        local_account: AccountId,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<CatalogAdoptionOutcome, AccountSyncError> {
        let mut view = self.app.current_view(local_account)?;
        let summaries = fetched
            .peer_governance_summaries()
            .iter()
            .map(|summary| (summary.peer_account, summary))
            .collect::<BTreeMap<_, _>>();
        let observed_now_ms = observed_now_ms()?;
        let mut outcome = CatalogAdoptionOutcome::default();
        for card in fetched.hub_cards() {
            let peer_account = card.unsigned.account_id;
            let eligible = view.contact(peer_account).filter(|contact| {
                contact.state == hub_core::wire::ContactState::ACCEPTED
                    || contact.is_pending_inbound()
            });
            let adopted = if eligible.is_none() {
                ContactAdoption::Skipped("catalog_adoption_contact_not_eligible")
            } else if let Some(summary) = summaries.get(&peer_account).copied() {
                self.adopt_catalog_contact(
                    local_account,
                    card,
                    summary,
                    observed_now_ms,
                    eligible.is_some_and(|contact| contact.is_pending_inbound()),
                )?
            } else {
                ContactAdoption::Skipped("catalog_adoption_summary_missing")
            };
            match adopted {
                ContactAdoption::Adopted { route_changed } => {
                    outcome.route_changed |= route_changed;
                }
                ContactAdoption::Superseded(detail) => {
                    tracing::debug!(
                        peer = ?peer_account,
                        detail,
                        "account sync: keeping this device's newer contact artifact"
                    );
                    outcome.superseded_contacts = outcome.superseded_contacts.saturating_add(1);
                    outcome.last_contact_skip = Some(detail);
                }
                ContactAdoption::GovernanceChanged => {
                    // This very card invalidated the checkpoint. The next
                    // card must recheck eligibility against the rebuilt view.
                    view = self.app.current_view(local_account)?;
                    outcome.governance_changed = true;
                }
                ContactAdoption::Skipped(detail) => {
                    if CONTACT_SKIP_WARNINGS.admit((peer_account, detail), Instant::now()) {
                        tracing::warn!(
                            peer = ?peer_account,
                            detail,
                            "account sync: skipped a contact's sibling catalog artifact"
                        );
                    }
                    outcome.skipped_contacts = outcome.skipped_contacts.saturating_add(1);
                    outcome.last_contact_skip = Some(detail);
                }
            }
        }
        Ok(outcome)
    }

    fn adopt_catalog_contact(
        &self,
        local_account: AccountId,
        card: &hub_core::hub_card::HubCard,
        summary: &hub_core::device_catalog::PeerGovernanceSummary,
        observed_now_ms: u64,
        pending: bool,
    ) -> Result<ContactAdoption, AccountSyncError> {
        let adopted = match self.app.adopt_catalog_contact_hub_card(
            local_account,
            card,
            summary,
            observed_now_ms,
            pending,
        ) {
            Ok(CatalogContactAdoption::Adopted(adopted)) => adopted,
            Ok(CatalogContactAdoption::LocalSupersedes(detail)) => {
                return Ok(ContactAdoption::Superseded(detail));
            }
            Err(error) if is_local_adoption_failure(&error) => return Err(error.into()),
            Err(error) if is_route_not_current(&error) => {
                return Ok(ContactAdoption::Superseded(
                    "catalog_adoption_route_expired",
                ));
            }
            Err(error) => {
                tracing::debug!(
                    peer = ?card.unsigned.account_id,
                    ?error,
                    "account sync: contact catalog adoption failed"
                );
                return Ok(ContactAdoption::Skipped(catalog_adoption_detail(&error)));
            }
        };
        if adopted.governance_changed || adopted.route_changed || adopted.hub_card_changed {
            self.app
                .notify_peer_account_state_changed(local_account, card.unsigned.account_id);
        }
        if adopted.governance_changed {
            // Refresh before considering the next card.
            return Ok(ContactAdoption::GovernanceChanged);
        }
        if pending || card.unsigned.route.is_none() {
            return Ok(ContactAdoption::Adopted {
                route_changed: adopted.route_changed || adopted.hub_card_changed,
            });
        }
        if adopted.embedded_selector.is_some() && adopted.exact_selector_current {
            return Ok(ContactAdoption::Adopted {
                route_changed: adopted.route_changed || adopted.hub_card_changed,
            });
        }
        if matches!(
            adopted.route_disposition,
            crate::hub_card_bootstrap_import::CatalogExactRouteDisposition::RetainedHigher { .. }
        ) {
            return Ok(ContactAdoption::Superseded(
                "catalog_adoption_route_generation_retained",
            ));
        }
        // The card's embedded route is expired or conflicted: the contact is offline or moved,
        // which is normal. The card and its authority were adopted; the route resolves later.
        Ok(ContactAdoption::Superseded(
            "catalog_adoption_route_unresolved",
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_catalog<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        authority: &crate::CurrentManifestAuthority,
        peer_device_id: DeviceId,
        peer_device_generation: u32,
        known_catalog_id: Option<hub_core::ids::CatalogId>,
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
                known_catalog_id,
                entropy,
            )
            .await?)
    }

    fn union_entries(
        &self,
        local_entries: &BTreeMap<DocumentId, CatalogEntry>,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<BTreeMap<DocumentId, CatalogEntry>, AccountSyncError> {
        let mut entries = fetched
            .entries()
            .iter()
            .cloned()
            .map(|entry| (entry.document_id, entry))
            .collect::<BTreeMap<_, _>>();
        for local in local_entries.values() {
            if let Some(remote) = entries.get(&local.document_id) {
                if remote.descriptor != local.descriptor {
                    return Err(AccountSyncError::CatalogDescriptorConflict);
                }
                continue;
            }
            entries.insert(local.document_id, local.clone());
        }
        Ok(entries)
    }

    /// Keeps the route's catalog memo only when the pass left this device's catalog as it found
    /// it: then the sibling's catalog `remote` and this device's `start` were compared in full
    /// with nothing left to exchange (P-1).
    fn remember_catalog(
        &self,
        key: (AccountId, DeviceId, u32),
        remote: hub_core::ids::CatalogId,
        start: hub_core::ids::CatalogId,
    ) -> Result<(), AccountSyncError> {
        let current =
            crate::run_store_work(|| crate::device_catalog::local_catalog_id(&self.app, key.0))?;
        if current != start {
            return Ok(());
        }
        let mut memos = self
            .app
            .catalog_memos
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if memos.len() >= hub_core::limits::ACTIVE_DEVICES && !memos.contains_key(&key) {
            memos.clear();
        }
        memos.insert(key, (remote, start));
        Ok(())
    }

    fn local_catalog_entries(
        &self,
        account_id: AccountId,
    ) -> Result<BTreeMap<DocumentId, CatalogEntry>, AccountSyncError> {
        crate::device_catalog::live_catalog_entries(&self.app, account_id)?
            .into_iter()
            .map(|local| {
                Ok((
                    local.document_id,
                    CatalogEntry {
                        version: hub_core::wire::WireVersion::new(),
                        document_id: local.document_id,
                        descriptor: local.descriptor,
                        heads: hub_core::device_sync::SyncHeads::new(local.heads)?,
                    },
                ))
            })
            .collect()
    }

    async fn refresh_peer_governance<E: EntropySource>(
        &self,
        node: &LocalDeviceNode,
        destination: IrohEndpointAddr,
        authority: &crate::CurrentManifestAuthority,
        fetched: &FetchedDeviceCatalog,
        entropy: &mut E,
        progress: &PassProgress,
    ) -> Result<(u32, Option<&'static str>), AccountSyncError> {
        let mut refreshed = 0_u32;
        let mut failure = None;
        for requirement in fetched.refresh_requirements() {
            let Some(remote) = requirement.remote.as_ref() else {
                continue;
            };
            let Some(target_manifest_id) = remote.target_manifest_id else {
                continue;
            };
            let targets = remote.target_governance_op_ids.as_slice();
            // Another pass may have settled this peer since the catalog was planned.
            if local_holds_peer_target(
                &self.app,
                fetched.account_id(),
                requirement.peer_account,
                targets,
            )
            .map_err(PeerGovernanceError::from)?
            {
                continue;
            }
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
                    targets.to_vec(),
                    entropy,
                )
                .await;
            let (detail, error) = match result {
                Ok(result) => {
                    // The completion installs the union with the stored closure, so the
                    // result holds the target rather than equals it.
                    if result.frontier.local_account == fetched.account_id()
                        && result.frontier.peer_account == remote.peer_account
                        && !result.frontier.refresh_required
                        && local_holds_peer_target(
                            &self.app,
                            fetched.account_id(),
                            requirement.peer_account,
                            targets,
                        )
                        .map_err(PeerGovernanceError::from)?
                    {
                        refreshed = refreshed
                            .checked_add(1)
                            .ok_or(AccountSyncError::ReportOverflow)?;
                        self.app.notify_peer_account_state_changed(
                            fetched.account_id(),
                            requirement.peer_account,
                        );
                        progress.tick();
                        continue;
                    }
                    ("target_mismatch", None)
                }
                Err(error) if is_remote_peer_governance_failure(&error) => {
                    (peer_governance_failure_detail(&error), Some(error))
                }
                // R-SYNC-6: a local quota skips this peer, retried on a later pass; the rest of
                // the pass, the account core first, goes on and converges.
                Err(error) if is_peer_governance_quota_failure(&error) => {
                    if CONTACT_SKIP_WARNINGS
                        .admit((requirement.peer_account, "local_quota"), Instant::now())
                    {
                        tracing::warn!(
                            peer = ?requirement.peer_account,
                            ?error,
                            "account sync: peer authority exceeds a local quota, skipped"
                        );
                    }
                    progress.tick();
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            progress.tick();
            if CONTACT_SKIP_WARNINGS.admit((requirement.peer_account, detail), Instant::now()) {
                tracing::warn!(
                    peer = ?requirement.peer_account,
                    detail,
                    ?error,
                    "account sync: peer authority refresh failed"
                );
            }
            failure = Some(detail);
            let _ = self.app.publish_state_invalidation(
                fetched.account_id(),
                [crate::StateInvalidationScope::NetworkRoutes],
            );
            // D7: every requirement dials this same device on the same protocol, which it
            // refused; the rest of the pass would only be refused the same. The pass fails
            // and backs off as usual.
            if detail == "refresh_peer_lacks_protocol" {
                break;
            }
        }
        Ok((refreshed, failure))
    }
    async fn sync_entry(
        &self,
        node: &LocalDeviceNode,
        target: DeviceSyncTarget,
        account_id: AccountId,
        entry: &CatalogEntry,
        pass: &mut crate::sync::DeviceSyncPass,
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
                    pass,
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
                    pass,
                )
                .await?);
        }
        Err(AccountSyncError::InvalidCatalogEntry)
    }
}

/// Per-contact outcome of adopting one sibling catalog card.
enum ContactAdoption {
    Adopted {
        route_changed: bool,
    },
    /// The adoption changed the contact's peer governance, so the current view is stale.
    GovernanceChanged,
    Superseded(&'static str),
    Skipped(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CatalogAdoptionOutcome {
    governance_changed: bool,
    route_changed: bool,
    skipped_contacts: u32,
    superseded_contacts: u32,
    last_contact_skip: Option<&'static str>,
}

impl CatalogAdoptionOutcome {
    /// Only a stored change re-reads the routes. A skip repeats on every pass while its cause
    /// lasts, and publishing routes for it would re-run the sibling sync in a loop: the
    /// reconcile it triggers re-queues the pass. A skipped contact's refresh is the contact
    /// refresh runtime's job.
    const fn routes_changed(&self) -> bool {
        self.route_changed || self.governance_changed
    }

    /// The scopes the adoption alone invalidates, for a pass that synced no documents.
    fn invalidation_scopes(&self) -> Vec<crate::StateInvalidationScope> {
        let mut scopes = Vec::with_capacity(2);
        if self.governance_changed {
            scopes.push(crate::StateInvalidationScope::AccountProjection);
        }
        if self.routes_changed() {
            scopes.push(crate::StateInvalidationScope::NetworkRoutes);
        }
        scopes
    }
}

/// How long one repeated account-sync warning stays quiet once logged.
const WARN_REPEAT_WINDOW: Duration = Duration::from_secs(10 * 60);
const WARN_REPEAT_KEYS: usize = 1024;

/// Admits one WARN per key per [`WARN_REPEAT_WINDOW`], so a problem that repeats on every
/// pass cannot flood the bounded log file.
pub(crate) struct WarnRateLimit<K> {
    admitted: Mutex<BTreeMap<K, Instant>>,
}

impl<K: Ord> WarnRateLimit<K> {
    pub(crate) const fn new() -> Self {
        Self {
            admitted: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn clear(&self) {
        self.admitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    pub(crate) fn admit(&self, key: K, now: Instant) -> bool {
        let mut admitted = self.admitted.lock().unwrap_or_else(PoisonError::into_inner);
        if admitted
            .get(&key)
            .is_some_and(|last| now.saturating_duration_since(*last) < WARN_REPEAT_WINDOW)
        {
            return false;
        }
        if admitted.len() >= WARN_REPEAT_KEYS {
            admitted.retain(|_, last| now.saturating_duration_since(*last) < WARN_REPEAT_WINDOW);
            if admitted.len() >= WARN_REPEAT_KEYS {
                admitted.clear();
            }
        }
        admitted.insert(key, now);
        true
    }
}

static CONTACT_SKIP_WARNINGS: WarnRateLimit<(AccountId, &'static str)> = WarnRateLimit::new();

/// Forgets the account-keyed warning history an account switch leaves behind.
pub(crate) fn forget_process_state() {
    CONTACT_SKIP_WARNINGS.clear();
}

#[cfg(test)]
pub(crate) fn contact_skip_warning_admitted(account: AccountId, detail: &'static str) -> bool {
    CONTACT_SKIP_WARNINGS.admit((account, detail), Instant::now())
}

/// Local store failures (I/O, corruption, an unreadable local view) still fail the pass;
/// every other adoption problem belongs to that one contact.
fn is_local_adoption_failure(error: &AcceptedContactHubCardAdoptionError) -> bool {
    use AcceptedContactHubCardAdoptionError as Adoption;
    use hub_store::AcceptedContactManifestAdoptionError as Store;

    match error {
        Adoption::Bootstrap(crate::HubCardBootstrapImportError::Store(_))
        | Adoption::CompleteGovernance(_)
        | Adoption::Manifest(_) => true,
        Adoption::Adoption(error) => match error.as_ref() {
            Store::Store(_)
            | Store::AccountViewUnavailable
            | Store::PreparedStateChanged
            | Store::InjectedWriteFault => true,
            Store::Manifest(error) => is_local_manifest_failure(error),
            Store::DeviceRoute(error) => is_local_route_failure(error),
            Store::PeerGovernance(error) => is_local_peer_governance_failure(error),
            Store::HubCard(error) => is_local_hub_card_failure(error),
            _ => false,
        },
        Adoption::RouteAuthority(error) => match error.as_ref() {
            hub_store::AcceptedContactRouteAuthorityError::Store(_) => true,
            hub_store::AcceptedContactRouteAuthorityError::DeviceRoute(error) => {
                is_local_route_failure(error)
            }
            hub_store::AcceptedContactRouteAuthorityError::HubCard(error) => {
                is_local_hub_card_failure(error)
            }
            hub_store::AcceptedContactRouteAuthorityError::PeerGovernance(error) => {
                is_local_peer_governance_failure(error)
            }
            _ => false,
        },
        Adoption::PeerGovernance(error) => is_local_peer_governance_failure(error),
        Adoption::DeviceRoute(error) => is_local_route_failure(error),
        Adoption::Bootstrap(_)
        | Adoption::AuthorityMismatch
        | Adoption::DurableAuthorityUnavailable => false,
    }
}

fn is_local_manifest_failure(error: &hub_store::ManifestStoreError) -> bool {
    matches!(
        error,
        hub_store::ManifestStoreError::Store(_)
            | hub_store::ManifestStoreError::Corrupt(_)
            | hub_store::ManifestStoreError::PreparedStateChanged
    )
}

/// An offline or moved contact's card carries a route that is expired or superseded: normal,
/// and no reason to warn or to re-read the routes.
fn is_route_not_current(error: &AcceptedContactHubCardAdoptionError) -> bool {
    let route_error = match error {
        AcceptedContactHubCardAdoptionError::RouteAuthority(error) => match error.as_ref() {
            hub_store::AcceptedContactRouteAuthorityError::DeviceRoute(error) => error,
            _ => return false,
        },
        AcceptedContactHubCardAdoptionError::DeviceRoute(error) => error.as_ref(),
        _ => return false,
    };
    matches!(
        route_error,
        DeviceRouteStoreError::RouteExpired { .. }
            | DeviceRouteStoreError::RouteGenerationConflicted { .. }
    )
}

fn is_local_route_failure(error: &DeviceRouteStoreError) -> bool {
    matches!(
        error,
        DeviceRouteStoreError::Store(_) | DeviceRouteStoreError::Corrupt(_)
    )
}

fn is_local_peer_governance_failure(error: &hub_store::PeerGovernanceStoreError) -> bool {
    match error {
        hub_store::PeerGovernanceStoreError::Store(_)
        | hub_store::PeerGovernanceStoreError::Corrupt => true,
        hub_store::PeerGovernanceStoreError::Manifest(error) => is_local_manifest_failure(error),
        _ => false,
    }
}

fn is_local_hub_card_failure(error: &hub_store::HubCardStoreError) -> bool {
    use hub_store::HubCardStoreError as Card;

    match error {
        Card::Store(_) | Card::Corrupt(_) | Card::InjectedWriteFault => true,
        Card::PeerGovernance(error) => is_local_peer_governance_failure(error),
        Card::DeviceRoute(error) => is_local_route_failure(error),
        Card::Manifest(error) => is_local_manifest_failure(error),
        Card::Governance(error) => matches!(
            error,
            hub_store::GovernanceStoreError::Store(_) | hub_store::GovernanceStoreError::Corrupt(_)
        ),
        _ => false,
    }
}

/// Names one catalog-adoption failure for diagnostics.
fn catalog_adoption_detail(error: &AcceptedContactHubCardAdoptionError) -> &'static str {
    use AcceptedContactHubCardAdoptionError as Adoption;

    match error {
        Adoption::Bootstrap(_) => "catalog_adoption_bootstrap",
        Adoption::Adoption(error) => adoption_store_detail(error),
        Adoption::RouteAuthority(_) => "catalog_adoption_route_authority",
        Adoption::AuthorityMismatch => "catalog_adoption_authority_mismatch",
        Adoption::DurableAuthorityUnavailable => "catalog_adoption_authority_unavailable",
        Adoption::PeerGovernance(_) => "catalog_adoption_peer_governance_store",
        Adoption::CompleteGovernance(_) => "catalog_adoption_local_governance_invalid",
        Adoption::Manifest(_) => "catalog_adoption_local_manifest_invalid",
        Adoption::DeviceRoute(_) => "catalog_adoption_device_route_store",
    }
}

fn adoption_store_detail(error: &hub_store::AcceptedContactManifestAdoptionError) -> &'static str {
    use hub_store::AcceptedContactManifestAdoptionError as Store;

    match error {
        Store::Store(_) => "catalog_adoption_store",
        Store::DeviceRoute(_) => "catalog_adoption_device_route",
        Store::PeerGovernance(_) => "catalog_adoption_peer_governance",
        Store::HubCard(error) => hub_card_detail(error),
        Store::Manifest(_) => "catalog_adoption_manifest_store",
        Store::AccountViewUnavailable => "catalog_adoption_account_view_unavailable",
        Store::ContactNotAccepted => "catalog_adoption_contact_not_accepted",
        Store::InvalidGovernance => "catalog_adoption_invalid_governance",
        Store::AuthorityMismatch => "catalog_adoption_authority_mismatch",
        Store::PreparedStateChanged => "catalog_adoption_prepared_state_changed",
        Store::InvalidPrepared => "catalog_adoption_invalid_prepared",
        Store::InjectedWriteFault => "catalog_adoption_injected_write_fault",
    }
}

fn hub_card_detail(error: &hub_store::HubCardStoreError) -> &'static str {
    use hub_store::HubCardStoreError as Card;

    match error {
        Card::Store(_) => "catalog_adoption_hub_card_store",
        Card::PeerGovernance(_) => "catalog_adoption_hub_card_peer_governance",
        Card::Crypto(_) => "catalog_adoption_hub_card_crypto",
        Card::Canonical(_) => "catalog_adoption_hub_card_canonical",
        Card::AuthorityMismatch => "catalog_adoption_hub_card_authority_mismatch",
        Card::DetachedAuthorityConflicted => "catalog_adoption_hub_card_detached_authority",
        Card::PreparedStateChanged => "catalog_adoption_hub_card_prepared_state_changed",
        Card::InvalidCard => "catalog_adoption_hub_card_invalid_card",
        Card::ManifestLineageRollback => "catalog_adoption_hub_card_manifest_lineage_rollback",
        Card::ManifestLineageConflicted => "catalog_adoption_hub_card_manifest_lineage_conflicted",
        Card::RotationEpochRollback { .. } => "catalog_adoption_hub_card_rotation_epoch_rollback",
        Card::RouteGenerationRollback { .. } => {
            "catalog_adoption_hub_card_route_generation_rollback"
        }
        Card::RouteGenerationConflicted { .. } => {
            "catalog_adoption_hub_card_route_generation_conflicted"
        }
        Card::EndpointIdConflicted => "catalog_adoption_hub_card_endpoint_id_conflicted",
        Card::DivergentHighWater => "catalog_adoption_hub_card_divergent_high_water",
        Card::AccountCardQuotaExceeded
        | Card::GlobalCardQuotaExceeded
        | Card::AccountByteQuotaExceeded
        | Card::GlobalByteQuotaExceeded
        | Card::CurrentDescriptorByteQuotaExceeded => "catalog_adoption_hub_card_quota",
        Card::LocalRouteQuotaExceeded | Card::LocalRouteByteQuotaExceeded => {
            "catalog_adoption_hub_card_live_card"
        }
        Card::Manifest(_) => "catalog_adoption_hub_card_manifest_store",
        Card::Governance(_) => "catalog_adoption_hub_card_governance_store",
        Card::DeviceRoute(_) => "catalog_adoption_hub_card_device_route",
        Card::InjectedWriteFault => "catalog_adoption_hub_card_injected_write_fault",
        Card::Corrupt(_) => "catalog_adoption_hub_card_corrupt",
    }
}

/// Names one peer-governance refresh failure for diagnostics.
fn peer_governance_failure_detail(error: &PeerGovernanceError) -> &'static str {
    use hub_store::PeerGovernanceRefreshStoreError as Refresh;

    match error {
        PeerGovernanceError::ManifestAuthority(_) => "refresh_manifest_authority",
        PeerGovernanceError::FriendIngress(_) => "refresh_friend_ingress",
        PeerGovernanceError::Crypto(_) => "refresh_crypto",
        PeerGovernanceError::Limit(_) => "refresh_limit",
        PeerGovernanceError::Shape(_) => "refresh_shape",
        PeerGovernanceError::PeerShape(_) => "refresh_peer_shape",
        PeerGovernanceError::Canonical(_) => "refresh_canonical",
        PeerGovernanceError::Store(_) => "refresh_peer_governance_store",
        PeerGovernanceError::GovernanceStore(_) => "refresh_governance_store",
        PeerGovernanceError::RefreshStore(error) => match error {
            Refresh::InvalidPage => "refresh_invalid_page",
            Refresh::PageContinuity => "refresh_page_continuity",
            Refresh::InvalidClosure => "refresh_store_invalid_closure",
            Refresh::MissingTarget => "refresh_missing_target",
            Refresh::TargetManifestMismatch => "refresh_target_manifest_mismatch",
            Refresh::InvalidEvidence => "refresh_invalid_evidence",
            Refresh::NeedsNewerApp => "refresh_needs_newer_app",
            Refresh::ConflictingEvidence => "refresh_conflicting_evidence",
            Refresh::PageIndexExhausted => "refresh_page_index_exhausted",
            Refresh::ManifestCatalog(_) => "refresh_manifest_catalog",
            Refresh::QuotaExceeded => "refresh_quota",
            Refresh::RefreshNotFound => "refresh_not_found",
            Refresh::LocalAuthorityChanged { .. } => "refresh_local_authority_changed",
            Refresh::Store(_)
            | Refresh::PeerGovernance(_)
            | Refresh::ManifestStore(_)
            | Refresh::Governance(_)
            | Refresh::InvalidRequest
            | Refresh::Canonical
            | Refresh::Corrupt => "refresh_store",
        },
        PeerGovernanceError::Network(hub_net::PeerGovernanceClientError::Connect(error))
            if error.peer_lacks_protocol().is_some() =>
        {
            "refresh_peer_lacks_protocol"
        }
        PeerGovernanceError::Network(_) => "refresh_network",
        PeerGovernanceError::Entropy(_) => "refresh_entropy",
        PeerGovernanceError::CompleteGovernance(_) => "refresh_complete_governance",
        PeerGovernanceError::Manifest(_) => "refresh_manifest",
        PeerGovernanceError::Unauthorized => "refresh_unauthorized",
        PeerGovernanceError::Unavailable => "refresh_unavailable",
        PeerGovernanceError::InvalidClosure => "refresh_invalid_closure",
        PeerGovernanceError::InvalidPagination => "refresh_invalid_pagination",
        PeerGovernanceError::AuthorityChanged => "refresh_authority_changed",
    }
}

fn observed_now_ms() -> Result<u64, AccountSyncError> {
    hub_core::time::unix_now_ms().map_err(|_| AccountSyncError::ClockUnavailable)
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
    initial: Option<&hub_store::CurrentAccountView>,
    final_view: &hub_store::CurrentAccountView,
    manifest_refreshed: bool,
    refreshed_peer_governance: u32,
    catalog_governance_changed: bool,
    catalog_route_changed: bool,
) -> Vec<crate::StateInvalidationScope> {
    let projection_changed = initial.map(|view| view.state().view_root)
        != Some(final_view.state().view_root)
        || manifest_refreshed
        || refreshed_peer_governance != 0
        || catalog_governance_changed;
    if !projection_changed && !catalog_route_changed {
        return Vec::new();
    }
    let mut scopes = Vec::with_capacity(2);
    if projection_changed {
        scopes.push(crate::StateInvalidationScope::AccountProjection);
    }
    let contacts_changed =
        initial.is_none_or(|initial| initial.contacts().ne(final_view.contacts()));
    if catalog_route_changed
        || route_authority_changed(
            contacts_changed,
            manifest_refreshed,
            refreshed_peer_governance,
        )
    {
        scopes.push(crate::StateInvalidationScope::NetworkRoutes);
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

fn core_sync_candidates(
    entries: &BTreeMap<DocumentId, CatalogEntry>,
    local_entries: &BTreeMap<DocumentId, CatalogEntry>,
    remote_entries: &BTreeMap<DocumentId, &CatalogEntry>,
    write_target: u32,
) -> Vec<CatalogEntry> {
    let synced = synced_core_entries(entries.values(), write_target)
        .into_iter()
        .map(|entry| entry.document_id)
        .collect::<BTreeSet<_>>();
    core_entries_newest_first(entries.values())
        .into_iter()
        .map(|(_, entry)| entry)
        .filter(|entry| {
            synced.contains(&entry.document_id)
                || (local_entries.contains_key(&entry.document_id)
                    && remote_entries.contains_key(&entry.document_id))
        })
        .cloned()
        .collect::<Vec<_>>()
}

#[cfg(test)]
mod background_tests {
    use hub_core::{
        account_view::AccountDocumentFrontier,
        device_catalog::CatalogEntry,
        device_sync::SyncHeads,
        document::SyncDocumentDescriptor,
        governance::{DocumentIdBody, ScopeIdBody, derive_scope_id},
        ids::AccountId,
        wire::{DocumentKind, WireVersion},
    };

    use super::{catalog_document_delta, route_authority_changed};

    #[test]
    fn core_sync_offers_newest_two_and_write_target_without_refetching_detached_history() {
        use std::collections::BTreeMap;
        let account = AccountId::from_bytes([7; 32]);
        let cores: Vec<_> = (1..=5)
            .map(|generation| {
                let descriptor = SyncDocumentDescriptor::account(DocumentIdBody {
                    version: WireVersion::new(),
                    scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
                    document_kind: DocumentKind::ACCOUNT_CORE,
                    partition: 0,
                    generation,
                });
                CatalogEntry {
                    version: WireVersion::new(),
                    document_id: descriptor.derive_document_id().unwrap(),
                    descriptor,
                    heads: SyncHeads::new(vec![]).unwrap(),
                }
            })
            .collect();
        let generations = |entries: Vec<&CatalogEntry>| {
            entries
                .into_iter()
                .map(|entry| entry.descriptor.account.as_ref().unwrap().generation)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            generations(crate::device_catalog::synced_core_entries(&cores, 1)),
            vec![5, 4, 1]
        );
        assert_eq!(
            generations(crate::device_catalog::synced_core_entries(&cores, 5)),
            vec![5, 4]
        );
        // The remote still advertises detached generation 2. Generation 3 is an older
        // remote write target still held locally, and therefore remains eligible.
        let local: BTreeMap<_, _> = cores
            .iter()
            .filter(|entry| entry.descriptor.account.as_ref().unwrap().generation != 2)
            .cloned()
            .map(|entry| (entry.document_id, entry))
            .collect();
        let remote: BTreeMap<_, _> = cores
            .iter()
            .map(|entry| (entry.document_id, entry))
            .collect();
        let union: BTreeMap<_, _> = cores
            .iter()
            .cloned()
            .map(|entry| (entry.document_id, entry))
            .collect();
        let selected = super::core_sync_candidates(&union, &local, &remote, 1);
        assert_eq!(generations(selected.iter().collect()), vec![5, 4, 3, 1]);
        assert!(
            !selected
                .iter()
                .any(|entry| entry.document_id == cores[1].document_id)
        );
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

#[cfg(test)]
mod offline_sibling_tests {
    use super::*;

    #[test]
    fn sibling_document_revision_races_reopen_the_pass_but_expired_sessions_do_not() {
        use crate::sync::DocumentSyncSessionError;
        let raced = AccountSyncError::from(DeviceSyncNetworkError::from(
            DocumentSyncSessionError::PeerStateChanged {
                expected: Some(5),
                actual: Some(6),
            },
        ));
        assert_eq!(raced.retry_delay(0), Some(Duration::from_millis(20)));
        assert_eq!(raced.retry_delay(3), None);
        assert!(raced.concurrent_write());
        let expired = AccountSyncError::from(DeviceSyncNetworkError::from(
            DocumentSyncSessionError::SessionExpired,
        ));
        assert!(!expired.concurrent_write());
    }

    #[test]
    fn restore_reservation_conflicts_get_three_retries_but_inactive_peers_get_none() {
        for conflict in [
            hub_store::RelationshipStoreError::RetirementCasConflict,
            hub_store::RelationshipStoreError::PublicationCasConflict,
        ] {
            let error = AccountSyncError::from(DeviceSyncNetworkError::RelationshipRegistry(
                Box::new(conflict.into()),
            ));
            assert_eq!(
                [0, 1, 2, 3].map(|attempt| error.retry_delay(attempt)),
                [Some(20), Some(80), Some(240), None].map(|ms| ms.map(Duration::from_millis)),
            );
        }
        assert_eq!(AccountSyncError::PeerNotActive.retry_delay(0), None);
    }

    #[test]
    fn a_missing_account_view_retries_but_corruption_does_not() {
        let missing =
            store_adoption(hub_store::AcceptedContactManifestAdoptionError::AccountViewUnavailable);
        assert_eq!(
            AccountSyncError::from(missing).retry_delay(0),
            Some(Duration::from_millis(20))
        );
        let corrupt = store_adoption(hub_store::AcceptedContactManifestAdoptionError::Store(
            hub_store::StoreError::Corrupt("fixture"),
        ));
        assert_eq!(AccountSyncError::from(corrupt).retry_delay(0), None);
    }

    fn store_adoption(
        error: hub_store::AcceptedContactManifestAdoptionError,
    ) -> AcceptedContactHubCardAdoptionError {
        AcceptedContactHubCardAdoptionError::Adoption(Box::new(error))
    }

    #[test]
    fn offline_sibling_contact_problems_skip_and_local_store_failures_fail_the_pass() {
        let conflicted = store_adoption(hub_store::AcceptedContactManifestAdoptionError::HubCard(
            hub_store::HubCardStoreError::ManifestLineageConflicted,
        ));
        let endpoint_reuse =
            store_adoption(hub_store::AcceptedContactManifestAdoptionError::HubCard(
                hub_store::HubCardStoreError::EndpointIdConflicted,
            ));
        let corrupt = store_adoption(hub_store::AcceptedContactManifestAdoptionError::Store(
            hub_store::StoreError::Corrupt("fixture"),
        ));
        let corrupt_card =
            store_adoption(hub_store::AcceptedContactManifestAdoptionError::HubCard(
                hub_store::HubCardStoreError::Corrupt("fixture"),
            ));

        for skipped in [
            &AcceptedContactHubCardAdoptionError::AuthorityMismatch,
            &AcceptedContactHubCardAdoptionError::DurableAuthorityUnavailable,
            &conflicted,
            &endpoint_reuse,
        ] {
            assert!(!is_local_adoption_failure(skipped), "{skipped:?}");
        }
        assert!(is_local_adoption_failure(&corrupt));
        assert!(is_local_adoption_failure(&corrupt_card));
        assert_eq!(
            catalog_adoption_detail(&AcceptedContactHubCardAdoptionError::AuthorityMismatch),
            "catalog_adoption_authority_mismatch"
        );
        assert_eq!(
            catalog_adoption_detail(&conflicted),
            "catalog_adoption_hub_card_manifest_lineage_conflicted"
        );
        assert_eq!(
            catalog_adoption_detail(&endpoint_reuse),
            "catalog_adoption_hub_card_endpoint_id_conflicted"
        );
        assert_eq!(
            peer_governance_failure_detail(&PeerGovernanceError::RefreshStore(
                hub_store::PeerGovernanceRefreshStoreError::InvalidEvidence,
            )),
            "refresh_invalid_evidence"
        );
    }

    #[test]
    fn offline_sibling_only_a_stored_change_republishes_routes() {
        assert!(!CatalogAdoptionOutcome::default().routes_changed());
        assert!(
            !CatalogAdoptionOutcome {
                skipped_contacts: 1,
                ..CatalogAdoptionOutcome::default()
            }
            .routes_changed(),
            "a skip repeats every pass while its cause lasts; republishing it loops the sync"
        );
        assert!(
            !CatalogAdoptionOutcome {
                superseded_contacts: 1,
                ..CatalogAdoptionOutcome::default()
            }
            .routes_changed(),
            "a newer local artifact needs no refresh"
        );
        assert!(
            CatalogAdoptionOutcome {
                route_changed: true,
                ..CatalogAdoptionOutcome::default()
            }
            .routes_changed()
        );
    }

    #[test]
    fn offline_sibling_an_expired_embedded_route_is_not_a_skip() {
        let expired = AcceptedContactHubCardAdoptionError::DeviceRoute(Box::new(
            DeviceRouteStoreError::RouteExpired { generation: 1 },
        ));
        assert!(is_route_not_current(&expired));
        assert!(!is_route_not_current(
            &AcceptedContactHubCardAdoptionError::AuthorityMismatch
        ));
    }

    #[test]
    fn offline_sibling_catalog_governance_change_republishes_projection_and_routes() {
        let changed = CatalogAdoptionOutcome {
            governance_changed: true,
            skipped_contacts: 1,
            last_contact_skip: Some("catalog_adoption_governance_changed"),
            ..CatalogAdoptionOutcome::default()
        };
        assert_eq!(
            changed.invalidation_scopes(),
            vec![
                crate::StateInvalidationScope::AccountProjection,
                crate::StateInvalidationScope::NetworkRoutes,
            ]
        );
        assert!(
            CatalogAdoptionOutcome::default()
                .invalidation_scopes()
                .is_empty()
        );
    }

    #[test]
    fn offline_sibling_repeated_warnings_are_rate_limited_per_key() {
        let limit = WarnRateLimit::new();
        let start = Instant::now();
        assert!(limit.admit(("peer_governance", "refresh_network"), start));
        assert!(!limit.admit(
            ("peer_governance", "refresh_network"),
            start + Duration::from_secs(1),
        ));
        assert!(limit.admit(
            ("peer_governance", "target_mismatch"),
            start + Duration::from_secs(1),
        ));
        assert!(limit.admit(
            ("peer_governance", "refresh_network"),
            start + WARN_REPEAT_WINDOW,
        ));
    }
}

fn document_needs_sync(
    local: Option<&CatalogEntry>,
    remote: Option<&CatalogEntry>,
) -> Result<bool, AccountSyncError> {
    match (local, remote) {
        (Some(local), Some(remote)) => {
            if local.descriptor != remote.descriptor {
                return Err(AccountSyncError::CatalogDescriptorConflict);
            }
            Ok(local.heads != remote.heads)
        }
        (Some(_), None) | (None, Some(_)) => Ok(true),
        (None, None) => Err(AccountSyncError::InvalidCatalogEntry),
    }
}

fn pass_changed(
    before_revision: u64,
    after_revision: u64,
    manifest_refreshed: bool,
    refreshed_peers: u32,
    adoption: &CatalogAdoptionOutcome,
    documents: &[AccountDocumentSyncReport],
) -> bool {
    before_revision != after_revision
        || manifest_refreshed
        || refreshed_peers != 0
        || adoption.routes_changed()
        || !documents.is_empty()
}

/// Whether a sync pass may have brought a sibling's newer device declaration.
fn own_devices_need_refresh(
    retries: usize,
    manifest_refreshed: bool,
    account_core_applied_changes: u32,
) -> bool {
    retries > 0 || manifest_refreshed || account_core_applied_changes > 0
}

#[cfg(test)]
mod sibling_delta_tests {
    use super::*;
    use crate::{
        InitialVaultProtector,
        sync::{DocumentActor, DocumentLimits, SignedOpDocument},
    };
    use hub_core::{
        bounded::BoundedBytes,
        domain::{AccountOperationBody, AccountOperationPayload, OperationCausalParents},
        governance::{OperationIdBody, SignedOpUnsigned, derive_operation_id},
        wire::{AccountOperationKind, DeviceOperationKind, WireVersion},
    };
    use hub_crypto::VaultPassword;

    fn source_operation(
        app: &HubApp,
        device: &hub_crypto::DeviceKeyBundle,
        descriptor: &AccountDocumentDescriptor,
        kind: u16,
        sequence: u64,
        previous: Option<hub_core::ids::OperationId>,
    ) -> hub_core::governance::SignedOp {
        let kind: AccountOperationKind =
            postcard::from_bytes(&postcard::to_allocvec(&kind).unwrap()).unwrap();
        let payload = AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: kind,
            causal_parents: OperationCausalParents::new(vec![]).unwrap(),
            operation_body: AccountOperationBody::new(vec![]).unwrap(),
        };
        let body = OperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: descriptor.account_id,
            scope_id: descriptor.body.scope_id,
            document_id: descriptor.document_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: app
                .current_manifest_authority(descriptor.account_id)
                .unwrap()
                .manifest()
                .manifest_id,
            source_seq: sequence,
            previous_operation_id: previous,
            created_at_ms: observed_now_ms().unwrap(),
            carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
            schema_version: 1,
            payload: BoundedBytes::new(postcard::to_allocvec(&payload).unwrap()).unwrap(),
        };
        device
            .sign_operation(SignedOpUnsigned {
                version: WireVersion::new(),
                operation_id: derive_operation_id(&body).unwrap(),
                id_body: body,
            })
            .unwrap()
    }

    #[test]
    fn fresh_real_document_heads_skip_unchanged_and_select_only_the_changed_document() {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = VaultPassword::new("sibling-delta-heads");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let device = unlocked.signing_device();
        let account = app.store().local_identity().unwrap().unwrap().account_id();
        let actor = DocumentActor::new(device.device_id(), device.generation()).unwrap();
        let mut docs = Vec::new();
        for partition in 1..=3 {
            let descriptor = AccountDocumentDescriptor::note(account, partition, 1).unwrap();
            let mut document = SignedOpDocument::create(
                descriptor.clone(),
                actor.clone(),
                DocumentLimits::production(),
            )
            .unwrap();
            let bytes = document.save().unwrap();
            let stored = hub_store::DocumentDescriptor {
                account_id: account,
                id_body: descriptor.body.clone(),
                document_id: descriptor.document_id,
            };
            app.store()
                .documents()
                .compare_and_replace(&stored, None, &[], &bytes)
                .unwrap();
            docs.push((descriptor, stored, document));
        }
        let usecases = AccountSyncUseCases::new(Arc::clone(&app));
        let remote = usecases.local_catalog_entries(account).unwrap();
        assert!(
            remote
                .values()
                .all(|entry| !document_needs_sync(Some(entry), Some(entry)).unwrap())
        );
        let first_document_id = docs[0].0.document_id;
        let (descriptor, stored, document) = &mut docs[1];
        let operation = source_operation(&app, device, descriptor, 99, 1, None);
        document.append(&operation).unwrap();
        let heads = document
            .heads()
            .into_iter()
            .map(|head| head.0)
            .collect::<Vec<_>>();
        let bytes = document.save().unwrap();
        app.store()
            .documents()
            .compare_and_replace(stored, Some(1), &heads, &bytes)
            .unwrap();
        let fresh = usecases.local_catalog_entries(account).unwrap();
        let changed: Vec<_> = remote
            .iter()
            .filter_map(|(id, remote)| {
                document_needs_sync(fresh.get(id), Some(remote))
                    .unwrap()
                    .then_some(*id)
            })
            .collect();
        assert_eq!(
            changed,
            vec![descriptor.document_id],
            "remote-preferred union heads must not hide a changed stored document"
        );
        assert!(document_needs_sync(fresh.get(&descriptor.document_id), None).unwrap());
        assert!(document_needs_sync(None, remote.get(&descriptor.document_id)).unwrap());
        let mut conflict = remote[&descriptor.document_id].clone();
        conflict.descriptor = remote[&first_document_id].descriptor.clone();
        assert!(matches!(
            document_needs_sync(fresh.get(&descriptor.document_id), Some(&conflict)),
            Err(AccountSyncError::CatalogDescriptorConflict)
        ));
    }

    #[test]
    fn deferred_artifact_changes_and_checkpoint_maintenance_are_not_idle() {
        let unchanged = CatalogAdoptionOutcome::default();
        assert!(!pass_changed(7, 7, false, 0, &unchanged, &[]));
        assert!(pass_changed(
            7,
            7,
            false,
            0,
            &CatalogAdoptionOutcome {
                route_changed: true,
                ..Default::default()
            },
            &[]
        ));
        assert!(pass_changed(
            7,
            7,
            false,
            0,
            &CatalogAdoptionOutcome {
                governance_changed: true,
                ..Default::default()
            },
            &[]
        ));
        let dir = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(dir.path())).unwrap();
        let password = VaultPassword::new("sibling-maintenance-revision");
        app.create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
        let device = unlocked.signing_device();
        let account = app.store().local_identity().unwrap().unwrap().account_id();
        let now = observed_now_ms().unwrap();
        app.account_checkpoints()
            .declare_device(device, now)
            .unwrap();
        for name in ["two", "three"] {
            app.profile_authoring()
                .set(
                    device,
                    crate::ProfileUpdate {
                        display_name: hub_core::bounded::BoundedString::new(name.to_owned())
                            .unwrap(),
                        about: None,
                        status: None,
                        avatar: crate::ProfileAvatarUpdate::Keep,
                        banner: crate::ProfileBannerUpdate::Keep,
                        automated: None,
                    },
                    now,
                )
                .unwrap();
        }
        let before = app
            .store()
            .account_views()
            .evidence_revision(account)
            .unwrap();
        // One superseded profile edit is enough for this rotation policy.
        let eager = crate::account_checkpoint::RotationPolicy {
            superseded_operations: 1,
            superseded_bytes: u64::MAX,
            core_bytes: u64::MAX,
            core_bytes_step: 0,
            trails: true,
        };
        let report = app
            .account_checkpoints()
            .maintain_with(device, observed_now_ms().unwrap(), eager)
            .unwrap();
        assert!(
            report.rotated.is_some() || report.pruned_rows > 0 || report.detached_documents > 0,
            "the fixture must exercise a real maintenance commit"
        );
        let after = app
            .store()
            .account_views()
            .evidence_revision(account)
            .unwrap();
        assert!(after > before);
        assert!(
            pass_changed(before, after, false, 0, &unchanged, &[]),
            "maintenance-only source progress must reset idle backoff"
        );
    }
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
    #[error("peer-governance refresh failed for a contact: {detail}")]
    PeerGovernanceRefreshFailed { detail: &'static str },
    #[error("target device is not an active remote account device")]
    PeerNotActive,
    #[error("account sync report overflowed")]
    ReportOverflow,
    #[error("account sync catalog is missing the canonical account-core document")]
    AccountCoreMissing,
    #[error("final account-view checkpoint is not current {phase}")]
    FinalCheckpointNonCurrent { phase: &'static str },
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

fn is_peer_governance_quota_failure(error: &PeerGovernanceError) -> bool {
    matches!(
        error,
        PeerGovernanceError::Store(hub_store::PeerGovernanceStoreError::QuotaExceeded)
            | PeerGovernanceError::RefreshStore(
                hub_store::PeerGovernanceRefreshStoreError::QuotaExceeded
            )
    )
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
    fn retry_delay(&self, retries: usize) -> Option<Duration> {
        if !self.concurrent_write() {
            return None;
        }
        [20, 80, 240]
            .get(retries)
            .copied()
            .map(Duration::from_millis)
    }

    pub(crate) fn concurrent_write(&self) -> bool {
        match self {
            Self::DeviceSync(error) => relationship_failures::is_conflict(error),
            Self::AcceptedCatalogAdoption(AcceptedContactHubCardAdoptionError::Adoption(error)) => {
                matches!(
                    error.as_ref(),
                    hub_store::AcceptedContactManifestAdoptionError::AccountViewUnavailable
                        | hub_store::AcceptedContactManifestAdoptionError::PreparedStateChanged
                        | hub_store::AcceptedContactManifestAdoptionError::Manifest(
                            hub_store::ManifestStoreError::PreparedStateChanged
                        )
                )
            }
            Self::ManifestRefresh(error) => error.concurrent_write(),
            Self::FinalCheckpointNonCurrent { .. } => true,
            Self::RebuildView(error) => {
                crate::account_view_publication::lost_view_publication(error)
            }
            _ => false,
        }
    }

    /// The exact variant's diagnostics code, where it says more than its failure class.
    pub(crate) fn as_code(&self) -> Option<&'static str> {
        Some(match self {
            Self::AccountNotInitialized => "account_not_initialized",
            Self::LocalIdentityMismatch => "local_identity_mismatch",
            Self::ReportOverflow => "report_overflow",
            Self::ClockUnavailable => "clock_unavailable",
            Self::FinalCheckpointNonCurrent { phase } => phase,
            Self::Activation(_) => "activation",
            Self::GovernanceSnapshot(_) => "governance_snapshot",
            Self::Governance(_) => "governance",
            Self::Manifest(_) => "manifest",
            Self::Store(_) => "store",
            Self::Document(_) => "document",
            Self::AccountViewCheckpoint(_) => "account_view_checkpoint",
            Self::Limit(_) => "limit",
            Self::PairingRuntime(_) => "pairing_runtime",
            Self::ManifestAuthority(_) => "manifest_authority",
            Self::Rebuild(_) => "account_rebuild",
            Self::RebuildView(_) => "account_view_rebuild",
            Self::AcceptedCatalogAdoption(error) => catalog_adoption_detail(error),
            Self::PeerGovernanceRefreshFailed { detail } => detail,
            Self::PeerGovernance(error) => peer_governance_failure_detail(error),
            Self::Catalog(catalog) => catalog.as_code(),
            Self::CatalogDescriptorConflict => "catalog_descriptor_conflict",
            Self::InvalidCatalogEntry => "invalid_catalog_entry",
            Self::AccountCoreMissing => "account_core_missing",
            Self::PeerNotActive
            | Self::EndpointHint(_)
            | Self::DeviceRoute(_)
            | Self::DeviceSync(_)
            | Self::ManifestRefresh(_) => return None,
        })
    }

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

#[cfg(test)]
mod own_device_refresh_tests {
    use super::*;

    #[test]
    fn a_synced_account_core_change_refreshes_own_device_labels_for_any_device() {
        assert!(own_devices_need_refresh(0, false, 1));
        assert!(own_devices_need_refresh(1, false, 0));
        assert!(own_devices_need_refresh(0, true, 0));
        assert!(!own_devices_need_refresh(0, false, 0));
    }
}

#[cfg(test)]
mod catalog_memo_tests {
    use super::*;

    #[test]
    fn a_local_change_during_a_pass_keeps_no_memo() {
        let fixture = crate::friend_private_decision::lifecycle_tests::AcceptedFixture::new();
        let app = fixture.app.clone();
        let account = fixture.local.account_id();
        let current = crate::device_catalog::local_catalog_id(&app, account).unwrap();
        let key = (account, DeviceId::from_bytes([1; 32]), 1);
        app.account_sync()
            .remember_catalog(
                key,
                CatalogId::from_bytes([0xAA; 32]),
                CatalogId::from_bytes([0xBB; 32]),
            )
            .unwrap();
        assert!(
            !app.catalog_memos
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&key)
        );
        app.account_sync()
            .remember_catalog(key, CatalogId::from_bytes([0xAA; 32]), current)
            .unwrap();
        assert!(
            app.catalog_memos
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&key)
        );
    }
}
