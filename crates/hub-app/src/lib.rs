//! Product use-case and application-state orchestration boundary.

mod delivery;
mod rebuild;
pub mod sync;

use std::path::Path;

pub use delivery::{ApplyReceiptError, DeliveryUseCases};
use hub_store::{ManifestPutOutcome, ManifestStoreError, Store, StoreResult};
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
}

impl HubApp {
    pub fn open(data_dir: Option<&Path>) -> StoreResult<Self> {
        Store::open(data_dir).map(|store| Self { store })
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
    ) -> Result<PersistedAccountRebuild, AccountRebuildError> {
        rebuild_account_from_store(
            &self.store,
            account_id,
            document_descriptors,
            external_contacts,
        )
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
pub enum PersistValidatedManifestError {
    #[error("manifest is not present in the validated manifest catalog")]
    NotValidated,
    #[error(transparent)]
    Store(#[from] ManifestStoreError),
}
