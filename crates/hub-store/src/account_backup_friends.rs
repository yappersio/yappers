//! Device-local recovery intent. These rows never enter relationship reduction.
use crate::{Store, StoreError, schema};
use hub_core::{
    account_state_export::ExportContact, bounded::BoundedVec, friend_recovery::RecoveryReadRequest,
    ids::AccountId,
};
use redb::ReadableDatabase;
use serde::{Deserialize, Serialize};
use std::ops::Bound::{Excluded, Included};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingBackupFriend {
    pub contact: ExportContact,
    pub requests: BoundedVec<RecoveryReadRequest, 2>,
    pub retry_at_ms: u64,
}

fn key(owner: AccountId, peer: AccountId) -> [u8; 64] {
    let mut key = [0; 64];
    key[..32].copy_from_slice(owner.as_bytes());
    key[32..].copy_from_slice(peer.as_bytes());
    key
}

pub(crate) fn decode(
    owner: AccountId,
    bound: &[u8],
    bytes: &[u8],
) -> Result<PendingBackupFriend, StoreError> {
    if bytes.len() > 16_384 {
        return Err(StoreError::Corrupt("pending backup friend bound"));
    }
    let row: PendingBackupFriend =
        postcard::from_bytes(bytes).map_err(|_| StoreError::Corrupt("pending backup friend"))?;
    if bound != key(owner, row.contact.peer_account)
        || row
            .requests
            .as_slice()
            .iter()
            .any(|request| request.unsigned.account_id != owner)
    {
        return Err(StoreError::Corrupt("pending backup friend binding"));
    }
    Ok(row)
}

impl Store {
    pub fn pending_backup_friend(
        &self,
        owner: AccountId,
        peer: AccountId,
    ) -> Result<Option<PendingBackupFriend>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BACKUP_FRIENDS)?;
        let key = key(owner, peer);
        table
            .get(key.as_slice())?
            .map(|value| decode(owner, &key, value.value()))
            .transpose()
    }

    pub fn pending_backup_friends(
        &self,
        owner: AccountId,
        after: Option<AccountId>,
        limit: usize,
    ) -> Result<Vec<PendingBackupFriend>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BACKUP_FRIENDS)?;
        let lower = key(owner, after.unwrap_or(AccountId::from_bytes([0; 32])));
        let upper = key(owner, AccountId::from_bytes([255; 32]));
        let range = (
            if after.is_some() {
                Excluded(lower.as_slice())
            } else {
                Included(lower.as_slice())
            },
            Included(upper.as_slice()),
        );
        let mut found = Vec::new();
        for row in table
            .range::<&[u8]>(range)?
            .take(limit.min(hub_core::limits::MAX_RELATIONSHIP_PEERS))
        {
            let (key, value) = row?;
            let row = decode(owner, key.value(), value.value())?;
            found.push(row);
        }
        Ok(found)
    }

    pub fn put_pending_backup_friend(
        &self,
        owner: AccountId,
        row: &PendingBackupFriend,
    ) -> Result<(), StoreError> {
        if row.contact.peer_account == owner
            || row
                .requests
                .as_slice()
                .iter()
                .any(|request| request.unsigned.account_id != owner)
        {
            return Err(StoreError::Corrupt("pending backup friend owner"));
        }
        let bytes =
            postcard::to_allocvec(row).map_err(|_| StoreError::Corrupt("pending backup friend"))?;
        if bytes.len() > 16_384 {
            return Err(StoreError::Corrupt("pending backup friend bound"));
        }
        let write = crate::durable_write(&self.database())?;
        write.open_table(schema::ACCOUNT_BACKUP_FRIENDS)?.insert(
            key(owner, row.contact.peer_account).as_slice(),
            bytes.as_slice(),
        )?;
        write.commit()?;
        Ok(())
    }

    pub fn remove_pending_backup_friend(
        &self,
        owner: AccountId,
        peer: AccountId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::ACCOUNT_BACKUP_FRIENDS)?
            .remove(key(owner, peer).as_slice())?;
        write.commit()?;
        Ok(())
    }
}
