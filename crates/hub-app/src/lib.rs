//! Product use-case and application-state orchestration boundary.

mod delivery;

use std::path::Path;

pub use delivery::{ApplyReceiptError, DeliveryUseCases};
use hub_store::{Store, StoreResult};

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

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }
}
