//! Product use-case and application-state orchestration boundary.

mod delivery;
mod rebuild;
pub mod sync;

use std::{collections::BTreeMap, path::Path, sync::Mutex};

pub use delivery::{ApplyReceiptError, DeliveryUseCases};
use hub_store::{GovernanceStoreError, ManifestPutOutcome, ManifestStoreError, Store, StoreResult};
pub use rebuild::{
    AccountRebuildError, DeferredPersistedSource, DeferredPersistedSourceReason,
    PersistedAccountRebuild, RejectedPersistedManifest, rebuild_account_from_store,
    rebuild_account_from_store_with_evidence,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendStatus {
    pub durable_storage: bool,
    pub network_transport: bool,
    pub ui_bridge: bool,
}

#[must_use]
pub const fn backend_status() -> BackendStatus {
    BackendStatus {
        durable_storage: true,
        network_transport: false,
        ui_bridge: false,
    }
}

pub const BASELINE_PHASE: u8 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaselineStatus {
    pub baseline_phase: u8,
    pub planned_mvp_alpns: usize,
    pub backend_implemented: bool,
}

#[must_use]
pub fn baseline_status() -> BaselineStatus {
    BaselineStatus {
        baseline_phase: BASELINE_PHASE,
        planned_mvp_alpns: hub_net::hub_alpns().len(),
        backend_implemented: false,
    }
}

pub struct HubApp {
    store: Store,
    account_authority: Mutex<BTreeMap<hub_core::ids::AccountId, sync::AccountAuthorityOwner>>,
    document_owners: sync::DocumentOwners,
}

impl HubApp {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        Store::open(data_dir).map(|store| Self {
            store,
            account_authority: Mutex::new(BTreeMap::new()),
            document_owners: sync::DocumentOwners::default(),
        })
    }

    pub fn open_document_sync_session(
        &self,
        context: sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpenV1,
        descriptor: sync::AccountDocumentDescriptor,
        actor: sync::DocumentActor,
        limits: sync::DocumentLimits,
        local_budget: hub_core::device_sync::SyncBudgetV1,
    ) -> Result<sync::DocumentSyncSession<'_>, sync::DocumentSyncSessionError> {
        sync::DocumentSyncSession::open(
            self,
            context,
            open,
            descriptor,
            actor,
            limits,
            local_budget,
        )
    }

    #[must_use]
    pub const fn local_documents(&self) -> sync::LocalDocumentUseCases<'_> {
        sync::LocalDocumentUseCases::new(self)
    }

    fn install_rebuilt_account(
        &self,
        rebuilt: &PersistedAccountRebuild,
        durable_frontier: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        let account_id = rebuilt.account.snapshot().id_body.account_id;
        if durable_frontier != rebuilt.durable_governance_frontier {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        let mut owners = self
            .account_authority
            .lock()
            .map_err(|_| SyncAuthorityStateError::Unavailable)?;
        match owners.get_mut(&account_id) {
            Some(owner) => owner.install_full_rebuild(rebuilt)?,
            None => {
                owners.insert(account_id, sync::AccountAuthorityOwner::new(rebuilt));
            }
        }
        Ok(())
    }

    pub fn authorize_sync_peer(
        &self,
        account_id: hub_core::ids::AccountId,
        peer_device_id: hub_core::ids::DeviceId,
        peer_device_generation: u32,
        authenticated_endpoint_id: hub_core::ids::IrohEndpointId,
    ) -> Result<sync::AuthorizedPeerContext, SyncAuthorityStateError> {
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)
            .map_err(SyncAuthorityStateError::from)?;
        let context = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let owner = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            owner.ensure_durable_frontier(&before)?;
            owner.authorize_peer(
                peer_device_id,
                peer_device_generation,
                authenticated_endpoint_id,
            )
        }?;
        self.ensure_governance_stable(account_id, &before)?;
        Ok(context)
    }

    pub fn validate_sync_open(
        &self,
        context: &sync::AuthorizedPeerContext,
        open: &hub_core::device_sync::SyncOpenV1,
        descriptor: &sync::AccountDocumentDescriptor,
        local_budget: hub_core::device_sync::SyncBudgetV1,
    ) -> Result<sync::NegotiatedSyncBudget, SyncAuthorityStateError> {
        let account_id = context.account_id();
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)?;
        let budget = {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let owner = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            owner.ensure_durable_frontier(&before)?;
            owner.validate_open(context, open, descriptor, local_budget)
        }?;
        self.ensure_governance_stable(account_id, &before)?;
        Ok(budget)
    }

    pub fn revalidate_sync_peer(
        &self,
        context: &sync::AuthorizedPeerContext,
    ) -> Result<(), SyncAuthorityStateError> {
        self.validated_sync_frontier(context).map(drop)
    }

    pub(crate) fn validated_sync_frontier(
        &self,
        context: &sync::AuthorizedPeerContext,
    ) -> Result<Vec<hub_core::ids::GovernanceOpId>, SyncAuthorityStateError> {
        let account_id = context.account_id();
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)?;
        {
            let owners = self
                .account_authority
                .lock()
                .map_err(|_| SyncAuthorityStateError::Unavailable)?;
            let owner = owners
                .get(&account_id)
                .ok_or(SyncAuthorityStateError::AccountNotInstalled)?;
            owner.ensure_durable_frontier(&before)?;
            owner.revalidate(context)?;
        }
        self.ensure_governance_stable(account_id, &before)?;
        Ok(before)
    }

    #[must_use]
    pub fn data_dir(&self) -> &Path {
        self.store.data_dir()
    }

    #[must_use]
    pub fn deliveries(&self) -> DeliveryUseCases<'_> {
        DeliveryUseCases::new(&self.store)
    }

    pub fn rebuild_account(
        &self,
        account_id: hub_core::ids::AccountId,
        document_descriptors: &[hub_core::governance::DocumentIdBodyV1],
        external_contacts: &hub_viewbase::ExternalContactEvidenceCatalog,
    ) -> Result<PersistedAccountRebuild, HubAccountRebuildError> {
        let rebuilt = rebuild_account_from_store(
            &self.store,
            account_id,
            document_descriptors,
            external_contacts,
        )?;
        let before = self
            .store
            .governance()
            .persisted_frontier_token(account_id)
            .map_err(SyncAuthorityStateError::from)?;
        self.install_rebuilt_account(&rebuilt, &before)?;
        self.ensure_governance_stable(account_id, &before)?;
        Ok(rebuilt)
    }

    fn ensure_governance_stable(
        &self,
        account_id: hub_core::ids::AccountId,
        before: &[hub_core::ids::GovernanceOpId],
    ) -> Result<(), SyncAuthorityStateError> {
        if self
            .store
            .governance()
            .persisted_frontier_token(account_id)?
            != before
        {
            return Err(sync::AuthorizedPeerError::DurableGovernanceChanged.into());
        }
        Ok(())
    }

    pub fn persist_validated_manifest(
        &self,
        catalog: &hub_viewbase::ManifestCatalog,
        manifest_id: hub_core::ids::ManifestId,
    ) -> Result<ManifestPutOutcome, PersistValidatedManifestError> {
        let manifest = catalog
            .validated_manifest(manifest_id)
            .ok_or(PersistValidatedManifestError::NotValidated)?;
        self.store
            .manifests()
            .promote_candidate(&manifest)
            .map_err(PersistValidatedManifestError::Store)
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncAuthorityStateError {
    #[error("account sync authority owner is not installed")]
    AccountNotInstalled,
    #[error("account sync authority owner lock is unavailable")]
    Unavailable,
    #[error(transparent)]
    Governance(#[from] GovernanceStoreError),
    #[error(transparent)]
    Authorization(#[from] sync::AuthorizedPeerError),
}

#[derive(Debug, thiserror::Error)]
pub enum HubAccountRebuildError {
    #[error(transparent)]
    Rebuild(#[from] AccountRebuildError),
    #[error(transparent)]
    Authority(#[from] SyncAuthorityStateError),
}

#[derive(Debug, thiserror::Error)]
pub enum PersistValidatedManifestError {
    #[error("manifest is not present in the validated manifest catalog")]
    NotValidated,
    #[error(transparent)]
    Store(#[from] ManifestStoreError),
}
