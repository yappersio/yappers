use redb::{ReadableDatabase, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PacketPersistenceCounts {
    pub inbox_records: u64,
    pub inbox_receipts: u64,
    pub outbox_deliveries: u64,
    pub outbox_revisions: u64,
    pub outbox_receipts: u64,
}

impl Store {
    /// Returns row counts for packet payload and receipt tables. Live data-plane
    /// protocols use this to prove they did not enter durable packet state.
    pub fn packet_persistence_counts(&self) -> Result<PacketPersistenceCounts, StoreError> {
        let read = self.database().begin_read()?;
        Ok(PacketPersistenceCounts {
            inbox_records: read.open_table(schema::INBOX)?.len()?,
            inbox_receipts: read.open_table(schema::INBOX_RECEIPTS)?.len()?,
            outbox_deliveries: read.open_table(schema::OUTBOX)?.len()?,
            outbox_revisions: read.open_table(schema::OUTBOX_REVISIONS)?.len()?,
            outbox_receipts: read.open_table(schema::OUTBOX_RECEIPTS)?.len()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_store_has_no_packet_persistence_rows() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.packet_persistence_counts().unwrap(),
            PacketPersistenceCounts::default()
        );
    }
}
