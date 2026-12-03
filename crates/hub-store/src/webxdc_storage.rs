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
