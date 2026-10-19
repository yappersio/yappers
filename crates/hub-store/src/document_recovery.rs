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
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::DOCUMENT_RECOVERY)?;
        Ok(table.get(key.as_slice())?.map(|value| value.value()))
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
        let mut write = self.store.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let selected = {
            let mut table = write.open_table(schema::DOCUMENT_RECOVERY)?;
            let current = table
                .get(key.as_slice())?
                .map(|value| value.value())
                .unwrap_or(0);
            let selected = current.max(through_source_seq);
            if selected != current {
                table.insert(key.as_slice(), selected)?;
            }
            selected
        };
        write.commit()?;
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

store_error_from_redb!(DocumentRecoveryStoreError);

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
}
