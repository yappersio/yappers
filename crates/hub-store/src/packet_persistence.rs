use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const SNAPSHOT_CONTEXT: &str = "hub.packet-persistence-snapshot.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketPersistenceSnapshot {
    pub inbox_records: u64,
    pub inbox_receipts: u64,
    pub outbox_deliveries: u64,
    pub outbox_revisions: u64,
    pub outbox_receipts: u64,
    pub digest: [u8; 32],
}

impl Store {
    /// Hashes every packet payload and receipt row. Live data-plane protocols
    /// use this to prove they did not mutate durable packet state.
    pub fn packet_persistence_snapshot(&self) -> Result<PacketPersistenceSnapshot, StoreError> {
        let read = self.database().begin_read()?;
        let inbox = read.open_table(schema::INBOX)?;
        let inbox_receipts = read.open_table(schema::INBOX_RECEIPTS)?;
        let outbox = read.open_table(schema::OUTBOX)?;
        let outbox_revisions = read.open_table(schema::OUTBOX_REVISIONS)?;
        let outbox_receipts = read.open_table(schema::OUTBOX_RECEIPTS)?;
        let outbox_attempts = read.open_table(schema::OUTBOX_ATTEMPTS)?;
        let outbox_usage = read.open_table(schema::OUTBOX_USAGE)?;
        let packet_allocators = read.open_table(schema::PACKET_ALLOCATORS)?;
        let packet_nonces = read.open_table(schema::PACKET_NONCES)?;
        let packet_sequences = read.open_table(schema::PACKET_SEQUENCES)?;
        let packet_evidence_usage = read.open_table(schema::PACKET_EVIDENCE_USAGE)?;
        let replay = read.open_table(schema::REPLAY)?;
        let replay_bindings = read.open_table(schema::REPLAY_BINDINGS)?;
        let receipt_allocators = read.open_table(schema::RECEIPT_ALLOCATORS)?;
        let mut hasher = blake3::Hasher::new_derive_key(SNAPSHOT_CONTEXT);
        hash_table(&mut hasher, b"inbox", &inbox)?;
        hash_table(&mut hasher, b"inbox-receipts", &inbox_receipts)?;
        hash_table(&mut hasher, b"outbox", &outbox)?;
        hash_table(&mut hasher, b"outbox-revisions", &outbox_revisions)?;
        hash_table(&mut hasher, b"outbox-receipts", &outbox_receipts)?;
        hash_table(&mut hasher, b"outbox-attempts", &outbox_attempts)?;
        hash_str_table(&mut hasher, b"outbox-usage", &outbox_usage)?;
        hash_table(&mut hasher, b"packet-allocators", &packet_allocators)?;
        hash_table(&mut hasher, b"packet-nonces", &packet_nonces)?;
        hash_table(&mut hasher, b"packet-sequences", &packet_sequences)?;
        hash_str_table(
            &mut hasher,
            b"packet-evidence-usage",
            &packet_evidence_usage,
        )?;
        hash_table(&mut hasher, b"replay", &replay)?;
        hash_table(&mut hasher, b"replay-bindings", &replay_bindings)?;
        hash_table(&mut hasher, b"receipt-allocators", &receipt_allocators)?;
        Ok(PacketPersistenceSnapshot {
            inbox_records: inbox.len()?,
            inbox_receipts: inbox_receipts.len()?,
            outbox_deliveries: outbox.len()?,
            outbox_revisions: outbox_revisions.len()?,
            outbox_receipts: outbox_receipts.len()?,
            digest: *hasher.finalize().as_bytes(),
        })
    }
}

fn hash_table(
    hasher: &mut blake3::Hasher,
    tag: &[u8],
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<(), StoreError> {
    hasher.update(&(tag.len() as u64).to_le_bytes());
    hasher.update(tag);
    for entry in table.iter()? {
        let (key, value) = entry?;
        let key = key.value();
        let value = value.value();
        hasher.update(&(key.len() as u64).to_le_bytes());
        hasher.update(key);
        hasher.update(&(value.len() as u64).to_le_bytes());
        hasher.update(value);
    }
    Ok(())
}

fn hash_str_table(
    hasher: &mut blake3::Hasher,
    tag: &[u8],
    table: &impl ReadableTable<&'static str, &'static [u8]>,
) -> Result<(), StoreError> {
    hasher.update(&(tag.len() as u64).to_le_bytes());
    hasher.update(tag);
    for entry in table.iter()? {
        let (key, value) = entry?;
        let key = key.value().as_bytes();
        let value = value.value();
        hasher.update(&(key.len() as u64).to_le_bytes());
        hasher.update(key);
        hasher.update(&(value.len() as u64).to_le_bytes());
        hasher.update(value);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_detects_same_row_count_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let empty = store.packet_persistence_snapshot().unwrap();
        assert_eq!(empty.inbox_records, 0);

        let write = store.database().begin_write().unwrap();
        {
            let mut inbox = write.open_table(schema::INBOX).unwrap();
            inbox.insert([1].as_slice(), [2].as_slice()).unwrap();
        }
        write.commit().unwrap();
        let inserted = store.packet_persistence_snapshot().unwrap();
        assert_eq!(inserted.inbox_records, 1);
        assert_ne!(inserted.digest, empty.digest);

        let write = store.database().begin_write().unwrap();
        {
            let mut inbox = write.open_table(schema::INBOX).unwrap();
            inbox.insert([1].as_slice(), [3].as_slice()).unwrap();
        }
        write.commit().unwrap();
        let replaced = store.packet_persistence_snapshot().unwrap();
        assert_eq!(replaced.inbox_records, inserted.inbox_records);
        assert_ne!(replaced.digest, inserted.digest);
    }
}
