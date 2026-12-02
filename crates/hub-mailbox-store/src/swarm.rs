//! Run-owned-store inspection used only by the swarm probes. It exposes copy
//! identities and their allocations, never bodies, accounts or grants.
use crate::{Result, Store, schema};
use hub_core::{codec::decode_canonical_body, mailbox::storage_types::data_rows::CopyMetaRow};
use redb::{ReadableDatabase, ReadableTable};

/// One stored copy as `(copy id, grant id, allocation id, resident)`.
pub type SwarmCopy = ([u8; 32], [u8; 16], Vec<u8>, bool);

impl Store {
    /// Every resident or terminal copy as `(copy id, grant id, allocation
    /// id, resident)`. This is compiled only for swarm-hooks builds and is
    /// meant for stores this run owns, never an operator mailbox.
    pub fn swarm_copies(&self) -> Result<Vec<SwarmCopy>> {
        let read = self.db.begin_read()?;
        let table = read.open_table(schema::COPY_META)?;
        let mut copies = Vec::new();
        for entry in table.iter()? {
            let (key, value) = entry?;
            let row: CopyMetaRow = decode_canonical_body(value.value())?;
            let header = row.header.decode()?;
            if key.value() != header.copy_id.as_bytes().as_slice() {
                return Err(crate::StoreError::Integrity);
            }
            copies.push((
                *header.copy_id.as_bytes(),
                *header.grant_id.as_bytes(),
                row.allocation.as_bytes().to_vec(),
                true,
            ));
        }
        let tombs = read.open_table(schema::TOMBSTONES)?;
        for entry in tombs.iter()? {
            let (key, _) = entry?;
            let key = key.value();
            if key.len() != 64 {
                return Err(crate::StoreError::Integrity);
            }
            let copy: [u8; 32] = key
                .get(..32)
                .ok_or(crate::StoreError::Integrity)?
                .try_into()
                .map_err(|_| crate::StoreError::Integrity)?;
            if !copies.iter().any(|(existing, _, _, _)| *existing == copy) {
                copies.push((copy, [0; 16], Vec::new(), false));
            }
        }
        Ok(copies)
    }
}
