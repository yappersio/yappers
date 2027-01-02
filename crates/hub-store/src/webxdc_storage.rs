//! Device-local encrypted storage for mini apps (note 33, S2): one sealed row
//! per `(account, instance)`, holding that instance's whole `localStorage` map.
//! The row is opaque here; the host seals and opens it with
//! `hub_crypto::WebxdcStorageKey`, and the row is removed when the instance is
//! deleted.

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

pub use hub_crypto::MAX_WEBXDC_INSTANCE_BYTES;
/// The largest row this store accepts; the crypto layer's ceiling plus room for
/// the version byte.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_WEBXDC_STORAGE_ROW_BYTES: usize = hub_crypto::MAX_SEALED_WEBXDC_STORAGE_BYTES + 8;
const ROW_VERSION: u8 = 1;
/// The most rows set aside one instance keeps; the oldest goes first.
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
const ASIDE_PER_INSTANCE: usize = 2;
/// The most rows set aside one account keeps; the oldest goes first.
///
/// bound: live -- a ring: the oldest row goes when a new one comes.
const ASIDE_PER_ACCOUNT: usize = 8;

/// The value is `version || sealed bytes`; the sealed bytes carry their own
/// nonce and authentication tag.
fn encode_row(sealed: &[u8]) -> Result<Vec<u8>, WebxdcStorageStoreError> {
    if sealed.len() > hub_crypto::MAX_SEALED_WEBXDC_STORAGE_BYTES {
        return Err(WebxdcStorageStoreError::RowTooLarge);
    }
    let mut row = Vec::with_capacity(1 + sealed.len());
    row.push(ROW_VERSION);
    row.extend_from_slice(sealed);
    Ok(row)
}

fn decode_row(row: &[u8]) -> Result<&[u8], WebxdcStorageStoreError> {
    match row.split_first() {
        Some((&ROW_VERSION, sealed)) if !sealed.is_empty() => Ok(sealed),
        _ => Err(WebxdcStorageStoreError::Corrupt(
            "row version is unsupported",
        )),
    }
}

fn validate_instance(instance: &str) -> Result<(), WebxdcStorageStoreError> {
    if instance.is_empty() || instance.len() > MAX_WEBXDC_INSTANCE_BYTES {
        return Err(WebxdcStorageStoreError::InvalidInstance);
    }
    Ok(())
}

pub(crate) fn row_key(account: AccountId, instance: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + instance.len());
    key.extend_from_slice(account.as_bytes());
    key.extend_from_slice(instance.as_bytes());
    key
}

/// Removes every row set aside for `instance`, in the write that removes its data. Returns their
/// bytes.
pub(crate) fn forget_aside_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &str,
) -> Result<u64, StoreError> {
    let prefix = row_key(account, instance);
    let mut table = write.open_table(schema::WEBXDC_STORAGE_ASIDE)?;
    let mut keys = Vec::new();
    for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
        let (key, _) = entry?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        keys.push(key.value().to_vec());
    }
    let mut freed = 0_u64;
    for key in keys {
        if let Some(row) = table.remove(key.as_slice())? {
            freed = freed.saturating_add(row.value().len() as u64);
        }
    }
    Ok(freed)
}

fn decode_key(key: &[u8]) -> Result<(AccountId, String), WebxdcStorageStoreError> {
    if key.len() <= AccountId::BYTE_LEN {
        return Err(WebxdcStorageStoreError::Corrupt("row key is too short"));
    }
    let account = AccountId::from_bytes(
        key[..AccountId::BYTE_LEN]
            .try_into()
            .map_err(|_| WebxdcStorageStoreError::Corrupt("row key account is invalid"))?,
    );
    let instance = std::str::from_utf8(&key[AccountId::BYTE_LEN..])
        .map_err(|_| WebxdcStorageStoreError::Corrupt("row key instance is not UTF-8"))?;
    validate_instance(instance)
        .map_err(|_| WebxdcStorageStoreError::Corrupt("row key instance is invalid"))?;
    Ok((account, instance.to_owned()))
}

/// The encrypted storage one mini app instance owns.
pub struct WebxdcStorageRepository<'store> {
    store: &'store Store,
}

impl<'store> WebxdcStorageRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// The sealed row for `instance`, if it has one.
    pub fn load(
        &self,
        account: AccountId,
        instance: &str,
    ) -> Result<Option<Vec<u8>>, WebxdcStorageStoreError> {
        validate_instance(instance)?;
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_STORAGE)?;
        table
            .get(row_key(account, instance).as_slice())?
            .map(|value| decode_row(value.value()).map(Vec::from))
            .transpose()
    }

    /// Replace `instance`'s row.
    pub fn save(
        &self,
        account: AccountId,
        instance: &str,
        sealed: &[u8],
    ) -> Result<(), WebxdcStorageStoreError> {
        validate_instance(instance)?;
        let row = encode_row(sealed)?;
        let mut write = self.store.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::WEBXDC_STORAGE)?;
            table.insert(row_key(account, instance).as_slice(), row.as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Sets `instance`'s row aside, as it is, at `now_ms`: this build cannot read it, and its
    /// Yapp starts with fresh storage. Nothing is destroyed but the oldest rows set aside past
    /// the bounds. Returns whether there was a row.
    pub fn set_aside(
        &self,
        account: AccountId,
        instance: &str,
        now_ms: u64,
    ) -> Result<bool, WebxdcStorageStoreError> {
        validate_instance(instance)?;
        let key = row_key(account, instance);
        let write = crate::durable_write(&self.store.database())?;
        {
            let Some(row) = write
                .open_table(schema::WEBXDC_STORAGE)?
                .remove(key.as_slice())?
                .map(|row| row.value().to_vec())
            else {
                return Ok(false);
            };
            let mut table = write.open_table(schema::WEBXDC_STORAGE_ASIDE)?;
            let mut aside = Vec::new();
            for entry in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
                let (held, _) = entry?;
                if !held.value().starts_with(account.as_bytes()) {
                    break;
                }
                aside.push(held.value().to_vec());
            }
            // The time is the key's last eight bytes.
            aside.sort_by_key(|held| held[held.len().saturating_sub(8)..].to_vec());
            let mut of_instance = aside.iter().filter(|held| held.starts_with(&key)).count();
            let mut of_account = aside.len();
            for held in aside {
                let same = held.starts_with(&key);
                if of_account >= ASIDE_PER_ACCOUNT || (same && of_instance >= ASIDE_PER_INSTANCE) {
                    table.remove(held.as_slice())?;
                    of_account -= 1;
                    of_instance -= usize::from(same);
                }
            }
            let mut aside_key = key;
            aside_key.extend_from_slice(&now_ms.to_be_bytes());
            table.insert(aside_key.as_slice(), row.as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }

    /// Remove `instance`'s row: whether there was one.
    pub fn delete(
        &self,
        account: AccountId,
        instance: &str,
    ) -> Result<bool, WebxdcStorageStoreError> {
        validate_instance(instance)?;
        let mut write = self.store.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let removed = {
            let mut table = write.open_table(schema::WEBXDC_STORAGE)?;
            table
                .remove(row_key(account, instance).as_slice())?
                .is_some()
        };
        write.commit()?;
        Ok(removed)
    }

    /// Every instance this account keeps storage for, ascending by instance.
    pub fn instances(&self, account: AccountId) -> Result<Vec<String>, WebxdcStorageStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_STORAGE)?;
        let start = account.as_bytes();
        let mut instances = Vec::new();
        for entry in table.iter()? {
            let (key, _) = entry?;
            if key.value().starts_with(start) && key.value().len() > AccountId::BYTE_LEN {
                instances.push(decode_key(key.value())?.1);
            }
        }
        Ok(instances)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WebxdcStorageStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("mini app instance name is invalid")]
    InvalidInstance,
    #[error("mini app storage row exceeds its byte limit")]
    RowTooLarge,
    #[error("mini app storage row is corrupt: {0}")]
    Corrupt(&'static str),
}

store_error_from_redb!(WebxdcStorageStoreError);

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);
    const OTHER: AccountId = AccountId::from_bytes([8; 32]);

    #[test]
    fn a_row_round_trips_and_is_isolated_by_account_and_instance() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let storage = store.webxdc_storage();
        assert_eq!(storage.load(ACCOUNT, "one").unwrap(), None);
        storage.save(ACCOUNT, "one", b"sealed-one").unwrap();
        storage.save(ACCOUNT, "two", b"sealed-two").unwrap();
        storage.save(OTHER, "one", b"sealed-other").unwrap();
        assert_eq!(
            storage.load(ACCOUNT, "one").unwrap().as_deref(),
            Some(&b"sealed-one"[..])
        );
        assert_eq!(
            storage.load(ACCOUNT, "two").unwrap().as_deref(),
            Some(&b"sealed-two"[..])
        );
        assert_eq!(
            storage.load(OTHER, "one").unwrap().as_deref(),
            Some(&b"sealed-other"[..])
        );
        assert_eq!(storage.load(OTHER, "two").unwrap(), None);
        assert_eq!(storage.instances(ACCOUNT).unwrap(), ["one", "two"]);
    }

    #[test]
    fn saving_replaces_and_delete_removes_the_row() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let storage = store.webxdc_storage();
        storage.save(ACCOUNT, "one", b"first").unwrap();
        storage.save(ACCOUNT, "one", b"second").unwrap();
        assert_eq!(
            storage.load(ACCOUNT, "one").unwrap().as_deref(),
            Some(&b"second"[..])
        );
        assert!(storage.delete(ACCOUNT, "one").unwrap());
        assert!(!storage.delete(ACCOUNT, "one").unwrap());
        assert_eq!(storage.load(ACCOUNT, "one").unwrap(), None);
    }

    #[test]
    fn invalid_instance_names_and_oversized_rows_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let storage = store.webxdc_storage();
        assert!(matches!(
            storage.save(ACCOUNT, "", b"x"),
            Err(WebxdcStorageStoreError::InvalidInstance)
        ));
        let long = "a".repeat(MAX_WEBXDC_INSTANCE_BYTES + 1);
        assert!(matches!(
            storage.load(ACCOUNT, &long),
            Err(WebxdcStorageStoreError::InvalidInstance)
        ));
        let oversized = vec![0_u8; hub_crypto::MAX_SEALED_WEBXDC_STORAGE_BYTES + 1];
        assert!(matches!(
            storage.save(ACCOUNT, "one", &oversized),
            Err(WebxdcStorageStoreError::RowTooLarge)
        ));
    }

    fn aside(store: &Store) -> Vec<Vec<u8>> {
        let read = store.database().begin_read().unwrap();
        read.open_table(schema::WEBXDC_STORAGE_ASIDE)
            .unwrap()
            .iter()
            .unwrap()
            .map(|entry| entry.unwrap().1.value().to_vec())
            .collect()
    }

    /// A row this build cannot read is kept byte for byte, within its bounds, and goes only
    /// with its instance's data.
    #[test]
    fn an_unreadable_row_is_set_aside_within_bounds() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let storage = store.webxdc_storage();
        assert!(!storage.set_aside(ACCOUNT, "one", 1).unwrap());
        for round in 1..=3_u64 {
            storage
                .save(ACCOUNT, "one", format!("sealed-{round}").as_bytes())
                .unwrap();
            assert!(storage.set_aside(ACCOUNT, "one", round).unwrap());
            assert_eq!(storage.load(ACCOUNT, "one").unwrap(), None);
        }
        assert_eq!(
            aside(&store),
            [b"\x01sealed-2".to_vec(), b"\x01sealed-3".to_vec()],
            "the newest two of an instance stay, as they were stored"
        );
        for other in 0..10_u64 {
            let name = format!("other-{other}");
            storage.save(ACCOUNT, &name, b"sealed").unwrap();
            storage.set_aside(ACCOUNT, &name, 10 + other).unwrap();
        }
        assert_eq!(aside(&store).len(), ASIDE_PER_ACCOUNT);
        let write = store.database().begin_write().unwrap();
        assert!(forget_aside_in_write(&write, ACCOUNT, "other-9").unwrap() > 0);
        write.commit().unwrap();
        assert_eq!(aside(&store).len(), ASIDE_PER_ACCOUNT - 1);
    }

    #[test]
    fn a_corrupt_row_is_refused_instead_of_returned() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let storage = store.webxdc_storage();
        storage.save(ACCOUNT, "one", b"sealed").unwrap();
        let database = store.database();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(schema::WEBXDC_STORAGE).unwrap();
            table
                .insert(row_key(ACCOUNT, "one").as_slice(), &[9_u8][..])
                .unwrap();
        }
        write.commit().unwrap();
        assert!(matches!(
            storage.load(ACCOUNT, "one"),
            Err(WebxdcStorageStoreError::Corrupt(_))
        ));
    }
}
