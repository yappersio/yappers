//! A tolerant account body from the seed rows alone: the signed own operations and the block
//! index, one row at a time. It is the fallback when the existing export builder cannot read the
//! old derived view; adoption still verifies every carried operation.

use std::path::Path;

use hub_core::{
    account_state_export::ExportBlock, bounded::BoundedVec, governance::SignedOp, ids::AccountId,
};
use redb::{ReadableDatabase, ReadableTable};

use super::{
    decoder::{SeedContext, verify},
    seeds::SeedDecoder,
};
use crate::schema;

/// The account records a fallback body carries.
pub struct SalvagedAccountRows {
    pub owner: AccountId,
    pub carry: Vec<SignedOp>,
    pub blocks: Vec<ExportBlock>,
}

/// Reads the own account log and block index from an already repaired copy. Pages and damaged
/// rows are bounded and dropped; a file that does not open answers `None`.
pub fn read_account_rows(database_path: &Path) -> Option<SalvagedAccountRows> {
    let database = match crate::database_handle::open_database_file(database_path, true) {
        Ok(database) => database,
        Err(_) => return None,
    };
    let read = database.begin_read().ok()?;
    let meta = read.open_table(schema::META).ok()?;
    if meta
        .get(schema::SCHEMA_VERSION_KEY)
        .ok()?
        .map(|value| value.value())?
        != crate::schema_init::CURRENT_SCHEMA_VERSION
    {
        return None;
    }
    drop(meta);
    let context = SeedContext::load(&database);
    let mut owner = None;
    let mut carry = Vec::new();
    if let Ok(log) = read.open_table(schema::LOCAL_SOURCE_LOG) {
        for row in log.iter().ok()?.flatten().take(65_536) {
            let (key, value) = row;
            if !verify(
                SeedDecoder::SourceOperation,
                &context,
                key.value(),
                value.value(),
            ) {
                continue;
            }
            let Ok(operation) = crate::source_log::decode_value(value.value()) else {
                continue;
            };
            owner.get_or_insert(operation.unsigned.id_body.account_id);
            carry.push(operation);
        }
    }
    let mut blocks = Vec::new();
    if let Ok(table) = read.open_table(schema::ACCOUNT_BLOCKS) {
        for row in table.iter().ok()?.flatten().take(65_536) {
            let (key, value) = row;
            let key = key.value();
            if key.len() != 64 {
                continue;
            }
            let Ok(operation_id) = crate::account_blocks::decode_value(value.value()) else {
                continue;
            };
            let local = AccountId::from_bytes(key[..32].try_into().ok()?);
            owner.get_or_insert(local);
            blocks.push(ExportBlock {
                account_id: AccountId::from_bytes(key[32..].try_into().ok()?),
                operation_id,
            });
        }
    }
    let owner = owner?;
    carry.retain(|operation| operation.unsigned.id_body.account_id == owner);
    blocks.sort_by_key(|block| block.account_id);
    blocks.dedup_by_key(|block| block.account_id);
    Some(SalvagedAccountRows {
        owner,
        carry,
        blocks,
    })
}

/// The bounded carry and blocks, or empty vectors when the rows exceed their bounds.
#[must_use]
pub fn bounded_rows(
    rows: SalvagedAccountRows,
) -> Option<(
    BoundedVec<SignedOp, 65_536>,
    BoundedVec<ExportBlock, 65_536>,
)> {
    Some((
        BoundedVec::new(rows.carry).ok()?,
        BoundedVec::new(rows.blocks).ok()?,
    ))
}
