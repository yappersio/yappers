//! The local "safety words verified" mark for one friend.
//!
//! This is a single device-local row per (local account, friend account). It is never backed up,
//! paired, exported or synced, and a Start fresh removes it with the rest of the data directory.
//! The words themselves are derived from the two account ids (see `hub_crypto::friend_safety`);
//! only the person's answer is kept here.

use hub_core::ids::AccountId;
use redb::ReadableDatabase;

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = AccountId::BYTE_LEN * 2;

/// The friend safety verification rows of one device.
pub struct FriendSafetyRepository<'store> {
    store: &'store Store,
}

impl Store {
    #[must_use]
    pub fn friend_safety(&self) -> FriendSafetyRepository<'_> {
        FriendSafetyRepository { store: self }
    }
}

impl FriendSafetyRepository<'_> {
    /// When `account_id` marked `peer_account_id` verified, or `None` when it did not. An
    /// unreadable table reads as no mark, so a profile still opens.
    pub fn verified_at(&self, account_id: AccountId, peer_account_id: AccountId) -> Option<u64> {
        self.try_verified_at(account_id, peer_account_id)
            .ok()
            .flatten()
    }

    /// [`Self::verified_at`], with an unreadable table reported instead of read as no mark.
    pub fn try_verified_at(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<Option<u64>, StoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::FRIEND_SAFETY_VERIFICATIONS)?;
        Ok(table
            .get(key(account_id, peer_account_id).as_slice())?
            .map(|value| value.value()))
    }

    /// Marks the friend verified at `verified_at_ms`, replacing an earlier time.
    pub fn mark_verified(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
        verified_at_ms: u64,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::FRIEND_SAFETY_VERIFICATIONS)?;
            table.insert(key(account_id, peer_account_id).as_slice(), verified_at_ms)?;
        }
        write.commit()?;
        Ok(())
    }

    /// Removes the mark; a pair that was not marked is a no-op.
    pub fn clear_verified(
        &self,
        account_id: AccountId,
        peer_account_id: AccountId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::FRIEND_SAFETY_VERIFICATIONS)?;
            table.remove(key(account_id, peer_account_id).as_slice())?;
        }
        write.commit()?;
        Ok(())
    }
}

fn key(account_id: AccountId, peer_account_id: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(peer_account_id.as_bytes());
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        (directory, store)
    }

    fn account(last: u8) -> AccountId {
        AccountId::from_bytes([last; 32])
    }

    /// The mark belongs to one local account and one friend, and clearing removes only that pair.
    #[test]
    fn marks_round_trip_by_account_and_friend() {
        let (_directory, store) = store();
        let me = account(1);
        let friend = account(2);
        let other_friend = account(3);
        store.friend_safety().mark_verified(me, friend, 10).unwrap();
        store
            .friend_safety()
            .mark_verified(me, other_friend, 20)
            .unwrap();

        assert_eq!(store.friend_safety().verified_at(me, friend), Some(10));
        assert_eq!(
            store.friend_safety().verified_at(me, other_friend),
            Some(20)
        );
        assert_eq!(store.friend_safety().verified_at(account(9), friend), None);

        store.friend_safety().clear_verified(me, friend).unwrap();
        assert_eq!(store.friend_safety().verified_at(me, friend), None);
        assert_eq!(
            store.friend_safety().verified_at(me, other_friend),
            Some(20)
        );
    }

    /// A mark survives the store closing and opening again.
    #[test]
    fn mark_survives_a_restart() {
        let (directory, store) = store();
        let me = account(1);
        let friend = account(2);
        store.friend_safety().mark_verified(me, friend, 10).unwrap();
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(reopened.friend_safety().verified_at(me, friend), Some(10));
    }

    /// Start fresh removes the whole data directory, so the mark goes with it.
    #[test]
    fn start_fresh_has_no_marks() {
        let (directory, store) = store();
        let me = account(1);
        let friend = account(2);
        store.friend_safety().mark_verified(me, friend, 10).unwrap();
        drop(store);

        std::fs::remove_dir_all(directory.path()).unwrap();
        std::fs::create_dir(directory.path()).unwrap();
        let fresh = Store::open(Some(directory.path())).unwrap();
        assert_eq!(fresh.friend_safety().verified_at(me, friend), None);
    }

    /// An unreadable table reads as no mark; a caller that must not report a false verified mark
    /// sees the error.
    #[test]
    fn unreadable_table_reads_as_unverified() {
        let (_directory, store) = store();
        let me = account(1);
        let friend = account(2);
        store.friend_safety().mark_verified(me, friend, 10).unwrap();

        let write = store.database().begin_write().unwrap();
        write
            .delete_table(schema::FRIEND_SAFETY_VERIFICATIONS)
            .unwrap();
        write.commit().unwrap();

        assert_eq!(store.friend_safety().verified_at(me, friend), None);
        assert!(store.friend_safety().try_verified_at(me, friend).is_err());
    }
}
