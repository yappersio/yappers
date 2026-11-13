//! Where a scope's history is held from (P-SPACE-CHECKPOINTS SC4b): an
//! operation a closure walk meets missing is either a corrupted store or one
//! absent by design, which the walk then treats as a present leaf and does
//! not continue past. Today that is a governance record pruned below a final
//! checkpoint, whose stub stands in for it (`GOV_STUBS`); and (P-RANGED-HISTORY
//! part 1) an operation a writer lane references below a floor this device
//! holds one of the lane's chains from (`crate::room_scoped_lane_floor`).
//! Admission stores a lane operation only when its previous operation is held
//! or lies below its own chain's floor, so a missing previous in a floored
//! lane is one of those. A writer-lane causal parent other than the previous
//! one never blocks admission on any device (M3); the walks treat it as
//! optional themselves (`room_scoped_durable::optional_dependencies`).

use redb::ReadTransaction;

use hub_core::ids::{RoomOperationId, RoomScopeId};

use crate::{
    StoreError,
    room_scoped_index::{GOV_STUBS, gov_stubs_key},
    room_scoped_lane_floor,
};

/// Whether `operation_id` of `scope_id`, missing from the durable operations,
/// is absent by design: pruned, with a stub standing in for it, or referenced
/// in a writer lane this device holds a chain of from a floor.
pub(crate) fn absent_by_design(
    read: &ReadTransaction,
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
) -> Result<bool, StoreError> {
    let stubs = read.open_table(GOV_STUBS)?;
    if stubs
        .get(gov_stubs_key(scope_id, operation_id).as_slice())?
        .is_some()
    {
        return Ok(true);
    }
    room_scoped_lane_floor::lane_floored(read, scope_id)
}
