//! The exact reverse index of physical blob owners, keyed by owner locator then
//! blob, with empty values. It is derived from OWNERS and is never custody or
//! authority. Every owner insert, removal and budget eviction keeps it in the
//! same writer, so a current store always holds the exact index of its owner
//! rows.
use super::{PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobStoreError, codec::*};
use crate::schema;
use redb::ReadableTable;

/// Every index row's value: the key alone says which blob holds which owner.
const PRESENT: &[u8] = &[];
const LOCATOR_BYTES: usize = 33;

type IndexTable<'txn> = redb::Table<'txn, &'static [u8], &'static [u8]>;

/// Refuses `owner` when an owner row of another blob holds it. The caller has
/// already answered an exact forward duplicate. An index row whose owner row is
/// gone is dropped, never trusted.
pub(crate) fn require_unique_in_write(
    write: &redb::WriteTransaction,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let locator = owner_locator(owner)?;
    let mut index = write.open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)?;
    held_elsewhere(&mut index, owners, &locator, owner)?;
    Ok(())
}

/// Called with the forward insert, in the same writer.
pub(crate) fn inserted_in_write(
    write: &redb::WriteTransaction,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let key = index_key(&owner_locator(owner)?, blob);
    write
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)?
        .insert(key.as_slice(), PRESENT)?;
    crate::pins::reconciliation::note_scoped_owner(
        write,
        hub_core::ids::CiphertextBlobHash::from_bytes(*blob.as_bytes()),
        owner,
        true,
    )?;
    Ok(())
}

/// Called with the forward removal (normal removal and budget eviction), in
/// the same writer.
pub(crate) fn removed_in_write(
    write: &redb::WriteTransaction,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let key = index_key(&owner_locator(owner)?, blob);
    write
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)?
        .remove(key.as_slice())?;
    crate::pins::reconciliation::note_scoped_owner(
        write,
        hub_core::ids::CiphertextBlobHash::from_bytes(*blob.as_bytes()),
        owner,
        false,
    )?;
    Ok(())
}

/// Whether a valid owner row of another blob holds `owner`, by its index rows.
/// An index row whose owner row is gone is dropped, never trusted.
fn held_elsewhere(
    index: &mut IndexTable<'_>,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    locator: &[u8],
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let start = [locator, [0_u8; 32].as_slice()].concat();
    let end = [locator, [u8::MAX; 32].as_slice()].concat();
    let keys = index
        .range(start.as_slice()..=end.as_slice())?
        .map(|row| row.map(|(key, _)| key.value().to_vec()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut held = false;
    for key in keys {
        let source = match key.get(LOCATOR_BYTES..).map(decode_record_key) {
            Some(Ok(blob)) => owners
                .get(owner_key(blob, owner)?.as_slice())?
                .map(|value| decode_owner(blob, value.value()))
                .transpose()?,
            _ => None,
        };
        if source.as_ref() == Some(owner) {
            held = true;
        } else {
            index.remove(key.as_slice())?;
        }
    }
    if held {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    Ok(())
}

fn index_key(locator: &[u8], blob: PhysicalBlobKey) -> Vec<u8> {
    [locator, blob.as_bytes().as_slice()].concat()
}

#[cfg(test)]
mod tests;
