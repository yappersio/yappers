//! P-NO-CAPS D2: the block index, one row per account a local account blocks, naming the block
//! that stands. Blocks are account-core records; an account blocked with no relationship
//! between the two takes no relationship reservation and no contact entry, so this index is
//! where ingress, DMs, voice and the Space surfaces find every block, in one lookup.
//!
//! The rows are derived from the account view: every write of an account's view checkpoint
//! replaces the account's rows with the view's blocks in the same transaction
//! ([`replace_in_write`]), so the index never disagrees with a stored checkpoint. A checkpoint
//! that goes stale and is dropped leaves the rows as they were -- a stale view never lifts a
//! block -- until the rebuilt view replaces them. Schema 95 filled the index once from the
//! blocked contacts of the checkpoints stored then.

use std::collections::BTreeMap;

use hub_core::{
    account_view::AccountViewCheckpoint,
    codec::decode_canonical_body,
    ids::{AccountId, OperationId},
    wire::ContactState,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = AccountId::BYTE_LEN * 2;

impl Store {
    /// Every account `account_id` blocks, with the block that stands, in account order: one
    /// prefix scan.
    pub fn account_blocks(
        &self,
        account_id: AccountId,
    ) -> Result<BTreeMap<AccountId, OperationId>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BLOCKS)?;
        read_account(&table, account_id)
    }

    /// The block of `peer_account` that stands for `account_id`, if any: one lookup.
    pub fn account_block(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Option<OperationId>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BLOCKS)?;
        let row = table.get(encode_key(account_id, peer_account).as_slice())?;
        row.map(|value| decode_value(value.value())).transpose()
    }
}

/// Whether `account_id` blocks `peer_account`, read inside `write`.
pub(crate) fn is_blocked_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<bool, StoreError> {
    let table = write.open_table(schema::ACCOUNT_BLOCKS)?;
    Ok(table
        .get(encode_key(account_id, peer_account).as_slice())?
        .is_some())
}

/// Replaces `account_id`'s rows with `blocks`, writing only what changed: the companion of
/// every account view checkpoint write.
pub(crate) fn replace_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    blocks: &BTreeMap<AccountId, OperationId>,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::ACCOUNT_BLOCKS)?;
    let current = read_account(&table, account_id)?;
    for peer_account in current.keys().filter(|peer| !blocks.contains_key(peer)) {
        table.remove(encode_key(account_id, *peer_account).as_slice())?;
    }
    for (peer_account, block) in blocks {
        if current.get(peer_account) != Some(block) {
            table.insert(
                encode_key(account_id, *peer_account).as_slice(),
                block.as_bytes().as_slice(),
            )?;
        }
    }
    Ok(())
}

/// Schema 95: the index as the stored checkpoints have it, every blocked contact with its
/// block. A checkpoint row that does not decode is skipped; its rebuilt view fills its rows.
pub(crate) fn fill_from_checkpoints_in_write(
    write: &redb::WriteTransaction,
) -> Result<(), StoreError> {
    let mut filled = Vec::new();
    for row in write.open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)?.iter()? {
        let (_, value) = row?;
        let Ok(checkpoint) = decode_canonical_body::<AccountViewCheckpoint>(value.value()) else {
            continue;
        };
        for contact in checkpoint.snapshot.id_body.contacts.as_slice() {
            if contact.state == ContactState::BLOCKED
                && let Some(block) = contact.private_policy_operation_id
            {
                filled.push((
                    encode_key(checkpoint.account_id, contact.peer_account),
                    block,
                ));
            }
        }
    }
    let mut table = write.open_table(schema::ACCOUNT_BLOCKS)?;
    for (key, block) in filled {
        table.insert(key.as_slice(), block.as_bytes().as_slice())?;
    }
    Ok(())
}

fn read_account(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
) -> Result<BTreeMap<AccountId, OperationId>, StoreError> {
    let start = encode_key(account_id, AccountId::from_bytes([0; 32]));
    let end = encode_key(account_id, AccountId::from_bytes([u8::MAX; 32]));
    let mut blocks = BTreeMap::new();
    for row in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = row?;
        let peer = <[u8; AccountId::BYTE_LEN]>::try_from(&key.value()[AccountId::BYTE_LEN..])
            .map_err(|_| StoreError::Corrupt("block index key is invalid"))?;
        blocks.insert(AccountId::from_bytes(peer), decode_value(value.value())?);
    }
    Ok(blocks)
}

fn encode_key(account_id: AccountId, peer_account: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0; KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account_id.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(peer_account.as_bytes());
    key
}

fn decode_value(value: &[u8]) -> Result<OperationId, StoreError> {
    <[u8; 32]>::try_from(value)
        .map(OperationId::from_bytes)
        .map_err(|_| StoreError::Corrupt("block index value is invalid"))
}

/// The store-health audit of the index: every key names two accounts and every value one
/// operation. Not repaired: dropping a row would lift a block.
pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    for row in read.open_table(schema::ACCOUNT_BLOCKS)?.iter()? {
        let (key, value) = row?;
        if key.value().len() != KEY_BYTES {
            return Err(StoreError::Corrupt("block index key is invalid"));
        }
        decode_value(value.value())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hub_core::ids::{AccountId, OperationId};

    use super::replace_in_write;
    use crate::Store;

    #[test]
    fn block_index_answers_in_one_lookup_and_follows_each_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (local, other) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let (stranger, friend) = (
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        );
        let replace = |account_id, blocks: &[(AccountId, OperationId)]| {
            let write = store.database().begin_write().unwrap();
            replace_in_write(&write, account_id, &blocks.iter().copied().collect()).unwrap();
            write.commit().unwrap();
        };
        replace(
            local,
            &[
                (stranger, OperationId::from_bytes([5; 32])),
                (friend, OperationId::from_bytes([6; 32])),
            ],
        );
        replace(other, &[(stranger, OperationId::from_bytes([7; 32]))]);
        assert_eq!(
            store.account_block(local, stranger).unwrap(),
            Some(OperationId::from_bytes([5; 32]))
        );

        // An unblock drops the row, a new block replaces it; the other account keeps its own.
        replace(local, &[(friend, OperationId::from_bytes([8; 32]))]);
        assert_eq!(store.account_block(local, stranger).unwrap(), None);
        assert_eq!(
            store.account_blocks(local).unwrap(),
            BTreeMap::from([(friend, OperationId::from_bytes([8; 32]))])
        );
        assert_eq!(
            store.account_block(other, stranger).unwrap(),
            Some(OperationId::from_bytes([7; 32]))
        );
        super::audit(store.database()).unwrap();
    }
}
