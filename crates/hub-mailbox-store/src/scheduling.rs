//! Read-only namespace hints for bounded service scheduling. Hints grant no rights;
//! each eventual operation rechecks current authority inside its transaction (I07).

use hub_core::mailbox::{
    grants::GrantKind,
    ids::{AllocationId, GrantId},
    storage_types::control_rows::StoredGrant,
};

use crate::{Result, Store, StoreError, schema, tables};

mod maintenance;
pub use maintenance::{MaintenanceCursor, MaintenanceOutcome};

impl Store {
    /// Whether charged current/candidate/retired records reached the 75% pressure gate.
    /// The service uses this hint to enable bounded signup work, not to reserve bytes.
    pub fn record_pressure(&self) -> Result<bool> {
        self.read(|tx| {
            Ok(crate::counters::global(tx)?.record_bytes
                >= self.config.record_bytes - self.config.record_bytes / 4)
        })
    }

    /// Looks up the stored namespace for a write/read grant without authorizing it.
    /// Revoked entries may still have hints; no caller may treat a hint as a grant.
    pub fn scheduling_allocation(
        &self,
        kind: GrantKind,
        id: GrantId,
    ) -> Result<Option<AllocationId>> {
        self.read(|tx| {
            let row: Option<StoredGrant> =
                tables::get(tx, schema::GRANTS, &schema::grant_key(kind, id))?;
            row.map(|row| {
                let (update, _) = row.update.decode_preserving_unknown()?;
                if update.kind != kind || update.id != id {
                    return Err(StoreError::Integrity);
                }
                Ok(row.allocation)
            })
            .transpose()
        })
    }

    /// Looks up a public request entry's namespace solely for queue fairness.
    /// Request admission separately checks the current enabled policy and epoch.
    pub fn request_allocation(&self, entry: [u8; 16]) -> Result<Option<AllocationId>> {
        self.read(|tx| {
            tables::raw_get(tx, schema::REQUEST_INDEX, &entry)?
                .map(|bytes| {
                    bytes
                        .as_slice()
                        .try_into()
                        .map(AllocationId::from_bytes)
                        .map_err(|_| StoreError::Integrity)
                })
                .transpose()
        })
    }
}
