use hub_core::ids::{AccountId, DeviceId, DocumentId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{SourceSelector, Store, StoreError, schema};

const KEY_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4 + DocumentId::BYTE_LEN;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocumentRecoveryCursor {
    pub selector: SourceSelector,
    pub document_id: DocumentId,
}

pub struct DocumentRecoveryRepository<'store> {
    store: &'store Store,
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::DOCUMENT_RECOVERY)
        .map_err(StoreError::from)?;
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, watermark) = entry.map_err(StoreError::from)?;
        let key = key.value();
        if key.len() != KEY_BYTES {
            return Err(StoreError::Corrupt(
                "document recovery cursor key is invalid",
            ));
        }
        let generation_offset = AccountId::BYTE_LEN + DeviceId::BYTE_LEN;
        let generation = u32::from_be_bytes(
            key[generation_offset..generation_offset + 4]
                .try_into()
                .expect("validated recovery cursor key length"),
        );
        if generation == 0 {
            return Err(StoreError::Corrupt(
                "document recovery cursor generation is invalid",
            ));
        }
        if watermark.value() == 0 {
            return Err(StoreError::Corrupt(
                "document recovery watermark is invalid",
            ));
        }
    }
    Ok(())
}

impl<'store> DocumentRecoveryRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn watermark(
        &self,
        cursor: DocumentRecoveryCursor,
    ) -> Result<Option<u64>, DocumentRecoveryStoreError> {
        validate_cursor(cursor)?;
        let key = cursor_key(cursor);
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::DOCUMENT_RECOVERY)
            .map_err(StoreError::from)?;
        Ok(table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value()))
    }

    pub fn advance(
        &self,
        cursor: DocumentRecoveryCursor,
        through_source_seq: u64,
    ) -> Result<u64, DocumentRecoveryStoreError> {
        validate_cursor(cursor)?;
        if through_source_seq == 0 {
            return Err(DocumentRecoveryStoreError::InvalidWatermark);
        }
        let key = cursor_key(cursor);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let selected = {
            let mut table = write
                .open_table(schema::DOCUMENT_RECOVERY)
                .map_err(StoreError::from)?;
            let current = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value())
                .unwrap_or(0);
            let selected = current.max(through_source_seq);
            if selected != current {
                table
                    .insert(key.as_slice(), selected)
                    .map_err(StoreError::from)?;
            }
            selected
        };
        write.commit().map_err(StoreError::from)?;
        Ok(selected)
    }
}

fn validate_cursor(cursor: DocumentRecoveryCursor) -> Result<(), DocumentRecoveryStoreError> {
    if cursor.selector.device_generation == 0 {
        return Err(DocumentRecoveryStoreError::InvalidCursor);
    }
    Ok(())
}

fn cursor_key(cursor: DocumentRecoveryCursor) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    let mut offset = 0;
    key[offset..offset + AccountId::BYTE_LEN]
        .copy_from_slice(cursor.selector.account_id.as_bytes());
    offset += AccountId::BYTE_LEN;
    key[offset..offset + DeviceId::BYTE_LEN].copy_from_slice(cursor.selector.device_id.as_bytes());
    offset += DeviceId::BYTE_LEN;
    key[offset..offset + 4].copy_from_slice(&cursor.selector.device_generation.to_be_bytes());
    offset += 4;
    key[offset..].copy_from_slice(cursor.document_id.as_bytes());
    key
}

#[derive(Debug, thiserror::Error)]
pub enum DocumentRecoveryStoreError {
    #[error("document recovery cursor is invalid")]
    InvalidCursor,
    #[error("document recovery watermark must be nonzero")]
    InvalidWatermark,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor() -> DocumentRecoveryCursor {
        DocumentRecoveryCursor {
            selector: SourceSelector {
                account_id: AccountId::from_bytes([1; 32]),
                device_id: DeviceId::from_bytes([2; 32]),
                device_generation: 1,
            },
            document_id: DocumentId::from_bytes([3; 32]),
        }
    }

    #[test]
    fn watermark_advances_monotonically_and_survives_restart() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(store.document_recovery().watermark(cursor()).unwrap(), None);
        assert_eq!(store.document_recovery().advance(cursor(), 8).unwrap(), 8);
        assert_eq!(store.document_recovery().advance(cursor(), 3).unwrap(), 8);
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened.document_recovery().watermark(cursor()).unwrap(),
            Some(8)
        );
    }

    #[test]
    fn zero_watermark_is_rejected_on_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::DOCUMENT_RECOVERY)
            .unwrap()
            .insert(cursor_key(cursor()).as_slice(), 0)
            .unwrap();
        write.commit().unwrap();
        drop(store);

        assert!(
            Store::open(Some(directory.path()))
                .unwrap()
                .run_deferred_audits()
                .iter()
                .any(|finding| finding.state == crate::StoreTableState::Degraded)
        );
    }
}
