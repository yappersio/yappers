//! Device-local "stop resharing" choices: per exact file or per chat.
//!
//! The rows grant nothing. They only stop this device serving content it would
//! otherwise serve under the contribution policy. Own devices still read their
//! own account's files; a DM peer or Space member loses this device as a
//! source. Removing an unshare row restores serving without touching custody.

use hub_core::ids::{AccountId, ContentId, RoomId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const CONTENT: u8 = 1;
const DM: u8 = 2;
const SPACE: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StorageUnshareTarget {
    Content(ContentId),
    DirectMessage(AccountId),
    Space(RoomId),
}

impl StorageUnshareTarget {
    fn key(self) -> [u8; 33] {
        let mut key = [0_u8; 33];
        match self {
            Self::Content(content_id) => {
                key[0] = CONTENT;
                key[1..].copy_from_slice(content_id.as_bytes());
            }
            Self::DirectMessage(account_id) => {
                key[0] = DM;
                key[1..].copy_from_slice(account_id.as_bytes());
            }
            Self::Space(room_id) => {
                key[0] = SPACE;
                key[1..].copy_from_slice(room_id.as_bytes());
            }
        }
        key
    }

    fn decode(key: &[u8]) -> Result<Self, StorageUnshareStoreError> {
        if key.len() != 33 {
            return Err(StorageUnshareStoreError::InvalidRecord);
        }
        let bytes: [u8; 32] = key[1..]
            .try_into()
            .map_err(|_| StorageUnshareStoreError::InvalidRecord)?;
        match key[0] {
            CONTENT => Ok(Self::Content(ContentId::from_bytes(bytes))),
            DM => Ok(Self::DirectMessage(AccountId::from_bytes(bytes))),
            SPACE => Ok(Self::Space(RoomId::from_bytes(bytes))),
            _ => Err(StorageUnshareStoreError::InvalidRecord),
        }
    }
}

pub struct StorageUnshareRepository<'store> {
    store: &'store Store,
}

impl<'store> StorageUnshareRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn set(
        &self,
        target: StorageUnshareTarget,
        unshared: bool,
    ) -> Result<(), StorageUnshareStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mut table = write.open_table(schema::STORAGE_UNSHARE)?;
        if unshared {
            table.insert(target.key().as_slice(), b"".as_slice())?;
        } else {
            table.remove(target.key().as_slice())?;
        }
        drop(table);
        write.commit()?;
        Ok(())
    }

    pub fn is_content(&self, content_id: ContentId) -> Result<bool, StorageUnshareStoreError> {
        self.contains(StorageUnshareTarget::Content(content_id))
    }

    pub fn is_direct_message(
        &self,
        peer_account_id: AccountId,
    ) -> Result<bool, StorageUnshareStoreError> {
        self.contains(StorageUnshareTarget::DirectMessage(peer_account_id))
    }

    pub fn is_space(&self, room_id: RoomId) -> Result<bool, StorageUnshareStoreError> {
        self.contains(StorageUnshareTarget::Space(room_id))
    }

    /// Whether a transfer of `content_id` in `scope` is unshared. A missing
    /// row is `false`; a corrupt row fails closed for that transfer.
    pub fn blocks(
        &self,
        content_id: ContentId,
        scope: Option<StorageUnshareTarget>,
    ) -> Result<bool, StorageUnshareStoreError> {
        Ok(self.is_content(content_id)?
            || match scope {
                Some(StorageUnshareTarget::DirectMessage(peer)) => self.is_direct_message(peer)?,
                Some(StorageUnshareTarget::Space(room)) => self.is_space(room)?,
                Some(StorageUnshareTarget::Content(content)) => self.is_content(content)?,
                None => false,
            })
    }

    pub fn list(&self) -> Result<Vec<StorageUnshareTarget>, StorageUnshareStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::STORAGE_UNSHARE)?;
        let mut rows = Vec::new();
        for entry in table.iter()? {
            let (key, _) = entry?;
            rows.push(StorageUnshareTarget::decode(key.value())?);
        }
        Ok(rows)
    }

    fn contains(&self, target: StorageUnshareTarget) -> Result<bool, StorageUnshareStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::STORAGE_UNSHARE)?;
        Ok(table.get(target.key().as_slice())?.is_some())
    }
}

impl Store {
    #[must_use]
    pub fn storage_unshare(&self) -> StorageUnshareRepository<'_> {
        StorageUnshareRepository::new(self)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StorageUnshareStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("storage unshare row is invalid")]
    InvalidRecord,
}

store_error_from_redb!(StorageUnshareStoreError);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_chat_and_space_unshares_are_independent_and_persist() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let content = ContentId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let room = RoomId::from_bytes([3; 32]);
        let unshare = store.storage_unshare();
        assert!(!unshare.is_content(content).unwrap());
        unshare
            .set(StorageUnshareTarget::Content(content), true)
            .unwrap();
        unshare
            .set(StorageUnshareTarget::DirectMessage(peer), true)
            .unwrap();
        unshare
            .set(StorageUnshareTarget::Space(room), true)
            .unwrap();
        assert!(unshare.is_content(content).unwrap());
        assert!(unshare.is_direct_message(peer).unwrap());
        assert!(unshare.is_space(room).unwrap());
        assert_eq!(unshare.list().unwrap().len(), 3);
        unshare
            .set(StorageUnshareTarget::Content(content), false)
            .unwrap();
        assert!(!unshare.is_content(content).unwrap());
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert!(store.storage_unshare().is_space(room).unwrap());
    }

    #[test]
    fn a_chat_or_file_unshare_blocks_exactly_its_own_scope() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let content = ContentId::from_bytes([1; 32]);
        let other = ContentId::from_bytes([9; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let unshare = store.storage_unshare();
        unshare
            .set(StorageUnshareTarget::DirectMessage(peer), true)
            .unwrap();
        assert!(
            unshare
                .blocks(content, Some(StorageUnshareTarget::DirectMessage(peer)))
                .unwrap()
        );
        assert!(
            !unshare
                .blocks(
                    other,
                    Some(StorageUnshareTarget::DirectMessage(AccountId::from_bytes(
                        [4; 32]
                    )))
                )
                .unwrap()
        );
    }
}
