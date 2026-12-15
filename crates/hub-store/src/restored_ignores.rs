//! BKP-03: the ignores a restored backup carried, by ignored account: device-local policy,
//! never relationship authority. The old request did not come back with the backup, so the
//! ignore stays in force from here: the friend list lists the account ignored, and a new
//! request from it inside the ignore's cooldown is filed with it. A row ends when this device
//! holds a request of its own from that account.
use std::collections::BTreeMap;

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

fn key(owner: AccountId, peer: AccountId) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(owner.as_bytes());
    key[32..].copy_from_slice(peer.as_bytes());
    key
}

/// One row: the ignored account and the ignore's time; `None` for a malformed row, which reads
/// as absent. An explicit keep or forget can replace it, a backup import cannot.
pub(crate) fn decode(key: &[u8], value: &[u8]) -> Option<(AccountId, u64)> {
    let peer = <[u8; 64]>::try_from(key)
        .ok()
        .and_then(|key| <[u8; 32]>::try_from(&key[32..]).ok())
        .map(AccountId::from_bytes)?;
    let at = <[u8; 8]>::try_from(value).ok().map(u64::from_be_bytes)?;
    Some((peer, at))
}

impl Store {
    /// The owner's restored ignores: ignored account -> the signed time of its ignore.
    pub fn restored_ignores(
        &self,
        owner: AccountId,
    ) -> Result<BTreeMap<AccountId, u64>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORED_IGNORES)?;
        let (lower, upper) = (
            key(owner, AccountId::from_bytes([0; 32])),
            key(owner, AccountId::from_bytes([255; 32])),
        );
        let mut ignores = BTreeMap::new();
        for row in table
            .range::<&[u8]>(lower.as_slice()..=upper.as_slice())?
            .take(hub_core::limits::MAX_RELATIONSHIP_PEERS)
        {
            let (key, value) = row?;
            if let Some((peer, at)) = decode(key.value(), value.value()) {
                ignores.insert(peer, at);
            }
        }
        Ok(ignores)
    }

    /// Keeps `ignores` in one write; a later time of an account already held stands. The owner
    /// itself writes nothing.
    pub fn keep_restored_ignores(
        &self,
        owner: AccountId,
        ignores: &BTreeMap<AccountId, u64>,
    ) -> Result<(), StoreError> {
        self.write_restored_ignores(owner, ignores, true)
            .map(|_| ())
    }

    /// Preserve unreadable local rows during import. Return how many incoming
    /// ignores were skipped so the importer can retain their source for repair.
    pub fn merge_backup_ignores(
        &self,
        owner: AccountId,
        ignores: &BTreeMap<AccountId, u64>,
    ) -> Result<u32, StoreError> {
        self.write_restored_ignores(owner, ignores, false)
    }

    fn write_restored_ignores(
        &self,
        owner: AccountId,
        ignores: &BTreeMap<AccountId, u64>,
        repair_unreadable: bool,
    ) -> Result<u32, StoreError> {
        if ignores.is_empty() {
            return Ok(0);
        }
        let mut skipped = 0;
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::RESTORED_IGNORES)?;
            for (peer, at) in ignores
                .iter()
                .filter(|(peer, _)| **peer != owner)
                .take(hub_core::limits::MAX_RELATIONSHIP_PEERS)
            {
                let key = key(owner, *peer);
                if let Some(row) = table.get(key.as_slice())? {
                    match decode(&key, row.value()) {
                        Some((_, held)) if held >= *at => continue,
                        None if !repair_unreadable => {
                            skipped += 1;
                            continue;
                        }
                        _ => {}
                    }
                }
                table.insert(key.as_slice(), at.to_be_bytes().as_slice())?;
            }
        }
        write.commit()?;
        Ok(skipped)
    }

    /// Ends the restored ignore of `peer`, once this device holds a request of its own from it.
    pub fn forget_restored_ignore(
        &self,
        owner: AccountId,
        peer: AccountId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::RESTORED_IGNORES)?
            .remove(key(owner, peer).as_slice())?;
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(byte: u8) -> AccountId {
        AccountId::from_bytes([byte; 32])
    }

    #[test]
    fn restored_ignores_keep_the_later_time_per_owner_until_forgotten() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (owner, other) = (account(1), account(2));
        store
            .keep_restored_ignores(owner, &BTreeMap::from([(account(3), 20), (owner, 5)]))
            .unwrap();
        store
            .keep_restored_ignores(owner, &BTreeMap::from([(account(3), 10), (account(4), 7)]))
            .unwrap();
        store
            .keep_restored_ignores(other, &BTreeMap::from([(account(3), 1)]))
            .unwrap();
        assert_eq!(
            store.restored_ignores(owner).unwrap(),
            BTreeMap::from([(account(3), 20), (account(4), 7)])
        );
        store.forget_restored_ignore(owner, account(3)).unwrap();
        assert_eq!(
            store.restored_ignores(owner).unwrap(),
            BTreeMap::from([(account(4), 7)])
        );
        assert_eq!(store.restored_ignores(other).unwrap().len(), 1);
    }

    /// A malformed row reads as absent, never failing the friend list or a backup; keeping
    /// that account again overwrites it.
    #[test]
    fn an_unreadable_row_reads_as_absent() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let owner = account(1);
        store
            .keep_restored_ignores(owner, &BTreeMap::from([(account(3), 9)]))
            .unwrap();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::RESTORED_IGNORES)
            .unwrap()
            .insert(key(owner, account(4)).as_slice(), [1_u8, 2, 3].as_slice())
            .unwrap();
        write.commit().unwrap();
        assert_eq!(
            store.restored_ignores(owner).unwrap(),
            BTreeMap::from([(account(3), 9)])
        );
        store
            .keep_restored_ignores(owner, &BTreeMap::from([(account(4), 5)]))
            .unwrap();
        assert_eq!(store.restored_ignores(owner).unwrap().len(), 2);
    }
}
