//! P-NO-CAPS D2: the block index, one row per account a local account blocks, naming the block
//! that stands. Blocks are account-core records; an account blocked with no relationship
//! between the two takes no relationship reservation and no contact entry, so this index is
//! where ingress, DMs, voice and the Space surfaces find every block, in one lookup.
//!
//! The rows are derived from the account view: every write of an account's view checkpoint
//! replaces the account's rows with the view's blocks in the same transaction
//! ([`replace_in_write`]), so the index never disagrees with a stored checkpoint. A checkpoint
//! that goes stale and is dropped leaves the rows as they were -- a stale view never lifts a
//! block -- until the rebuilt view replaces them.
//!
//! # Block intervals
//!
//! A message a peer wrote while the local account blocked it is never shown, not even after
//! the unblock, as on Discord (swarm finding, 2026-10-11): a DM the blocked peer queued in a
//! mailbox, or kept retrying directly, arrived once the two were friends again. The index above
//! holds only the blocks that stand, so beside it `account_block_intervals` keeps each block's
//! signed span -- from the block's signed time to the signed time of the unblock that lifted
//! it, or still open -- as the account view's policies give it
//! (`hub_viewbase::BlockInterval`), recorded in the transaction of every view checkpoint write
//! ([`record_intervals_in_write`]). The rows outlive the policies, which the account log may
//! prune: an interval is never dropped while it is among the [`MAX_BLOCK_INTERVALS_PER_PEER`]
//! newest of its peer, and a lifted one stays lifted at the end first recorded. Ingress asks
//! [`Store::sent_while_blocked`] whether a packet's signed authored time falls in one exactly:
//! from the block's time, included, to the unblock's, excluded. No clock skew widens either
//! end: honest clients' clocks are close enough, a dishonest sender can sign any time it likes
//! anyway, and a widened end would drop genuine messages written right after the unblock.
//! The rule covers everything the peer writes on the DM side -- a DM, an edit, a reaction, a
//! delete for everyone -- however it arrives: straight from the peer, from a mailbox, or
//! copied from a sibling's DM history ([`sent_while_blocked_in_write`], PM-16).
//!
//! The signed times live in the policies; each account's view publication fills its intervals.

use std::collections::BTreeMap;

use hub_core::ids::{AccountId, OperationId};
use hub_viewbase::BlockInterval;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = AccountId::BYTE_LEN * 2;

/// The most block intervals kept per blocked peer: past it, the oldest go.
///
/// bound: live -- per blocked peer; the oldest interval is dropped.
pub(crate) const MAX_BLOCK_INTERVALS_PER_PEER: usize = 16;

/// An interval row's key: the account, the peer, the block's operation.
const INTERVAL_KEY_BYTES: usize = AccountId::BYTE_LEN * 2 + OperationId::BYTE_LEN;
/// An interval row's body: the block's signed time, then the unblock's, [`OPEN`] while none. The
/// row value frames it (`crate::canonical_value`, version [`INTERVAL_ROW_VERSION`]).
const INTERVAL_VALUE_BYTES: usize = 16;
/// The row frame version of an interval row.
const INTERVAL_ROW_VERSION: u16 = 1;
/// The end of an interval no unblock lifted yet.
const OPEN: u64 = u64::MAX;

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

    /// Every block interval of `peer_account` that `account_id` keeps, in block order: one
    /// prefix scan of at most [`MAX_BLOCK_INTERVALS_PER_PEER`] rows.
    pub fn account_block_intervals(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
    ) -> Result<Vec<BlockInterval>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?;
        let mut intervals: Vec<BlockInterval> =
            read_peer_intervals(&table, account_id, peer_account)?
                .into_values()
                .collect();
        intervals.sort_by_key(|interval| (interval.blocked_at_ms, interval.block_operation_id));
        Ok(intervals)
    }

    /// Whether `peer_account` wrote, at the signed time `authored_at_ms`, while `account_id`
    /// blocked it: inside one of its block intervals, `[blocked_at_ms, unblocked_at_ms)` (see
    /// the module doc's "Block intervals"). What it wrote then is never shown.
    pub fn sent_while_blocked(
        &self,
        account_id: AccountId,
        peer_account: AccountId,
        authored_at_ms: u64,
    ) -> Result<bool, StoreError> {
        Ok(self
            .account_block_intervals(account_id, peer_account)?
            .iter()
            .any(|interval| interval_covers(interval, authored_at_ms)))
    }
}

/// [`Store::sent_while_blocked`] read inside `write`, for a write that applies what
/// `peer_account` wrote (PM-16): a copy a sibling's DM history brings is judged as the packet
/// ingress judges the original.
pub(crate) fn sent_while_blocked_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
    authored_at_ms: u64,
) -> Result<bool, StoreError> {
    let table = write.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?;
    sent_while_blocked_in(&table, account_id, peer_account, authored_at_ms)
}

/// [`Store::sent_while_blocked`] over `table`, the block intervals as an open transaction
/// reads them.
pub(crate) fn sent_while_blocked_in(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
    peer_account: AccountId,
    authored_at_ms: u64,
) -> Result<bool, StoreError> {
    Ok(read_peer_intervals(table, account_id, peer_account)?
        .values()
        .any(|interval| interval_covers(interval, authored_at_ms)))
}

/// Whether `interval` holds `authored_at_ms`: from the block's time, included, to the
/// unblock's, excluded, or on while no unblock lifted it.
#[must_use]
pub(crate) fn interval_covers(interval: &BlockInterval, authored_at_ms: u64) -> bool {
    authored_at_ms >= interval.blocked_at_ms
        && interval
            .unblocked_at_ms
            .is_none_or(|unblocked_at_ms| authored_at_ms < unblocked_at_ms)
}

/// Records `intervals`, the block intervals of `account_id`'s view by peer, writing only what
/// changed: a new interval, or the end of one recorded open. A lifted interval keeps the end
/// first recorded, and none recorded is dropped by an absence from `intervals` -- the policies
/// behind them may be pruned. Per peer only the [`MAX_BLOCK_INTERVALS_PER_PEER`] newest stay;
/// an interval older than all of them is not written at all.
pub(crate) fn record_intervals_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    intervals: &BTreeMap<AccountId, Vec<BlockInterval>>,
) -> Result<(), StoreError> {
    if intervals.is_empty() {
        return Ok(());
    }
    for (peer_account, offered) in intervals {
        let mut table = write.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?;
        let held = read_peer_intervals(&table, account_id, *peer_account)?;
        let mut merged = held.clone();
        for interval in offered {
            match merged.get_mut(&interval.block_operation_id) {
                Some(kept) => {
                    if kept.unblocked_at_ms.is_none() && interval.unblocked_at_ms.is_some() {
                        kept.unblocked_at_ms = interval.unblocked_at_ms;
                    }
                }
                None => {
                    merged.insert(interval.block_operation_id, *interval);
                }
            }
        }
        let mut order: Vec<(u64, OperationId)> = merged
            .values()
            .map(|interval| (interval.blocked_at_ms, interval.block_operation_id))
            .collect();
        order.sort_unstable();
        let excess = order.len().saturating_sub(MAX_BLOCK_INTERVALS_PER_PEER);
        for (_, block) in &order[..excess] {
            merged.remove(block);
        }
        for block in held.keys().filter(|block| !merged.contains_key(block)) {
            table.remove(encode_interval_key(account_id, *peer_account, *block).as_slice())?;
        }
        let mut changed = false;
        for (block, interval) in &merged {
            if held.get(block) != Some(interval) {
                changed = true;
                table.insert(
                    encode_interval_key(account_id, *peer_account, *block).as_slice(),
                    encode_interval_value(interval)?.as_slice(),
                )?;
            }
        }
        drop(table);
        if changed {
            crate::message_archive::remove_blocked_items_in_write(
                write,
                account_id,
                *peer_account,
                &merged.into_values().collect::<Vec<_>>(),
            )?;
        }
    }
    Ok(())
}

/// Hashes `intervals` into a prepared write's digest, after its block index.
pub(crate) fn hash_intervals(
    hasher: &mut blake3::Hasher,
    intervals: &BTreeMap<AccountId, Vec<BlockInterval>>,
) {
    hasher.update(&(intervals.len() as u64).to_be_bytes());
    for (peer_account, list) in intervals {
        hasher.update(peer_account.as_bytes());
        hasher.update(&(list.len() as u64).to_be_bytes());
        for interval in list {
            hasher.update(interval.block_operation_id.as_bytes());
            hasher.update(&interval_body(interval));
        }
    }
}

fn read_peer_intervals(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
    peer_account: AccountId,
) -> Result<BTreeMap<OperationId, BlockInterval>, StoreError> {
    let start = encode_interval_key(account_id, peer_account, OperationId::from_bytes([0; 32]));
    let end = encode_interval_key(
        account_id,
        peer_account,
        OperationId::from_bytes([u8::MAX; 32]),
    );
    let mut intervals = BTreeMap::new();
    for row in table.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = row?;
        let interval = decode_interval(key.value(), value.value())?;
        intervals.insert(interval.block_operation_id, interval);
    }
    Ok(intervals)
}

fn encode_interval_key(
    account_id: AccountId,
    peer_account: AccountId,
    block: OperationId,
) -> [u8; INTERVAL_KEY_BYTES] {
    let mut key = [0; INTERVAL_KEY_BYTES];
    key[..KEY_BYTES].copy_from_slice(&encode_key(account_id, peer_account));
    key[KEY_BYTES..].copy_from_slice(block.as_bytes());
    key
}

fn interval_body(interval: &BlockInterval) -> [u8; INTERVAL_VALUE_BYTES] {
    let mut value = [0; INTERVAL_VALUE_BYTES];
    value[..8].copy_from_slice(&interval.blocked_at_ms.to_be_bytes());
    value[8..].copy_from_slice(&interval.unblocked_at_ms.unwrap_or(OPEN).to_be_bytes());
    value
}

fn encode_interval_value(interval: &BlockInterval) -> Result<Vec<u8>, StoreError> {
    crate::canonical_value::frame(
        INTERVAL_ROW_VERSION,
        &interval_body(interval),
        INTERVAL_VALUE_BYTES,
    )
    .map_err(|_| StoreError::Corrupt("block interval value is invalid"))
}

pub(crate) fn decode_interval(key: &[u8], value: &[u8]) -> Result<BlockInterval, StoreError> {
    let block = <[u8; OperationId::BYTE_LEN]>::try_from(key.get(KEY_BYTES..).unwrap_or_default())
        .ok()
        .filter(|_| key.len() == INTERVAL_KEY_BYTES)
        .ok_or(StoreError::Corrupt("block interval key is invalid"))?;
    let value = crate::canonical_value::body(value, INTERVAL_ROW_VERSION, INTERVAL_VALUE_BYTES)
        .ok()
        .and_then(|body| <[u8; INTERVAL_VALUE_BYTES]>::try_from(body).ok())
        .ok_or(StoreError::Corrupt("block interval value is invalid"))?;
    let (blocked_at, unblocked_at) = value.split_at(8);
    let read = |bytes: &[u8]| {
        <[u8; 8]>::try_from(bytes)
            .map(u64::from_be_bytes)
            .map_err(|_| StoreError::Corrupt("block interval value is invalid"))
    };
    let unblocked_at_ms = read(unblocked_at)?;
    Ok(BlockInterval {
        block_operation_id: OperationId::from_bytes(block),
        blocked_at_ms: read(blocked_at)?,
        unblocked_at_ms: (unblocked_at_ms != OPEN).then_some(unblocked_at_ms),
    })
}

/// The store-health audit of the intervals: every row decodes. Not repaired: dropping one would
/// show what its peer wrote during that block.
pub(crate) fn audit_intervals(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    for row in read.open_table(schema::ACCOUNT_BLOCK_INTERVALS)?.iter()? {
        let (key, value) = row?;
        decode_interval(key.value(), value.value())?;
    }
    Ok(())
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

/// Replaces one peer's block row in `account_id`'s index: `Some` sets the standing block,
/// `None` lifts it.
pub(crate) fn replace_peer_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account: AccountId,
    block: Option<OperationId>,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::ACCOUNT_BLOCKS)?;
    match block {
        Some(block) => {
            table.insert(
                encode_key(account_id, peer_account).as_slice(),
                block.as_bytes().as_slice(),
            )?;
        }
        None => {
            table.remove(encode_key(account_id, peer_account).as_slice())?;
        }
    }
    Ok(())
}

/// Replaces the block rows of accounts with no relationship (`reserved`): the account part
/// writes them without touching any peer row (P-2).
pub(crate) fn replace_unrelated_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    reserved: &std::collections::BTreeSet<AccountId>,
    blocks: &BTreeMap<AccountId, OperationId>,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::ACCOUNT_BLOCKS)?;
    let current = read_account(&table, account_id)?;
    for (peer_account, block) in &current {
        if !reserved.contains(peer_account) && blocks.get(peer_account) != Some(block) {
            table.remove(encode_key(account_id, *peer_account).as_slice())?;
        }
    }
    for (peer_account, block) in blocks {
        if !reserved.contains(peer_account) && current.get(peer_account) != Some(block) {
            table.insert(
                encode_key(account_id, *peer_account).as_slice(),
                block.as_bytes().as_slice(),
            )?;
        }
    }
    Ok(())
}

/// Every block of `account_id` in a caller's read snapshot.
pub(crate) fn account_blocks_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<BTreeMap<AccountId, OperationId>, StoreError> {
    let table = read.open_table(schema::ACCOUNT_BLOCKS)?;
    read_account(&table, account_id)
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

pub(crate) fn decode_value(value: &[u8]) -> Result<OperationId, StoreError> {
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
    use hub_viewbase::BlockInterval;

    use super::{
        MAX_BLOCK_INTERVALS_PER_PEER, decode_interval, encode_interval_key, encode_interval_value,
        record_intervals_in_write, replace_in_write,
    };
    use crate::Store;

    /// An interval row value, byte for byte: the frame (version 1, body length 16), the block's
    /// signed time, then the unblock's, all ones while the block stands.
    #[test]
    fn interval_row_golden_vectors() {
        let hex =
            |bytes: &[u8]| -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() };
        let lifted = interval(7, 0x0102, Some(0x0304));
        let open = interval(7, 0x0102, None);
        let lifted_bytes = encode_interval_value(&lifted).unwrap();
        let open_bytes = encode_interval_value(&open).unwrap();
        assert_eq!(
            hex(&lifted_bytes),
            "00010000001000000000000001020000000000000304"
        );
        assert_eq!(
            hex(&open_bytes),
            "0001000000100000000000000102ffffffffffffffff"
        );
        let key = encode_interval_key(
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            OperationId::from_bytes([7; 32]),
        );
        assert_eq!(decode_interval(&key, &lifted_bytes).unwrap(), lifted);
        assert_eq!(decode_interval(&key, &open_bytes).unwrap(), open);
        assert!(decode_interval(&key, &lifted_bytes[6..]).is_err());
    }

    fn interval(marker: u8, blocked_at_ms: u64, unblocked_at_ms: Option<u64>) -> BlockInterval {
        BlockInterval {
            block_operation_id: OperationId::from_bytes([marker; 32]),
            blocked_at_ms,
            unblocked_at_ms,
        }
    }

    /// Swarm finding (2026-10-11): a block's span outlives the block. Each view write records
    /// what its policies hold; a lifted block keeps the end first recorded and a policy the
    /// view no longer holds keeps its interval; the newest few per peer stay; and a packet
    /// counts as written during the block exactly when its signed time falls in
    /// `[blocked_at_ms, unblocked_at_ms)`, no clock skew widening either end.
    #[test]
    fn block_intervals_outlive_the_block_and_hold_exactly_the_blocked_span() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let (local, peer, other) = (
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([3; 32]),
        );
        let record = |intervals: &[(AccountId, BlockInterval)]| {
            let mut by_peer: BTreeMap<AccountId, Vec<BlockInterval>> = BTreeMap::new();
            for (peer, interval) in intervals {
                by_peer.entry(*peer).or_default().push(*interval);
            }
            let write = store.database().begin_write().unwrap();
            record_intervals_in_write(&write, local, &by_peer).unwrap();
            write.commit().unwrap();
        };

        // The block stands: open.
        record(&[(peer, interval(9, 1_000_000, None))]);
        assert_eq!(
            store.account_block_intervals(local, peer).unwrap(),
            vec![interval(9, 1_000_000, None)]
        );
        assert!(store.sent_while_blocked(local, peer, 1_000_000).unwrap());
        assert!(!store.sent_while_blocked(local, peer, 999_999).unwrap());
        assert!(store.sent_while_blocked(local, peer, u64::MAX).unwrap());

        // The unblock lifts it; a later view still holding it open, or no longer holding it
        // at all, leaves the end first recorded.
        record(&[(peer, interval(9, 1_000_000, Some(1_600_000)))]);
        record(&[(peer, interval(9, 1_000_000, None))]);
        record(&[(other, interval(8, 5, Some(6)))]);
        assert_eq!(
            store.account_block_intervals(local, peer).unwrap(),
            vec![interval(9, 1_000_000, Some(1_600_000))]
        );
        assert!(store.sent_while_blocked(local, peer, 1_300_000).unwrap());
        assert!(
            store.sent_while_blocked(local, peer, 1_599_000).unwrap(),
            "written 1 s before the unblock"
        );
        assert!(
            !store.sent_while_blocked(local, peer, 1_600_000).unwrap(),
            "the unblock's own time is after the block"
        );
        assert!(
            !store.sent_while_blocked(local, peer, 1_601_000).unwrap(),
            "written 1 s after the unblock"
        );
        assert!(
            !store.sent_while_blocked(other, peer, 1_300_000).unwrap(),
            "another account's blocks are its own"
        );

        // Past the bound the oldest go, and an interval older than every kept one is never
        // written.
        let many: Vec<(AccountId, BlockInterval)> = (0..u8::try_from(MAX_BLOCK_INTERVALS_PER_PEER)
            .unwrap())
            .map(|index| {
                let at = 2_000_000 + u64::from(index) * 10;
                (peer, interval(20 + index, at, Some(at + 5)))
            })
            .collect();
        record(&many);
        let kept = store.account_block_intervals(local, peer).unwrap();
        assert_eq!(kept.len(), MAX_BLOCK_INTERVALS_PER_PEER);
        assert!(
            kept.iter()
                .all(|interval| interval.blocked_at_ms >= 2_000_000)
        );
        record(&[(peer, interval(9, 1_000_000, Some(1_600_000)))]);
        assert_eq!(store.account_block_intervals(local, peer).unwrap(), kept);
        super::audit_intervals(&store.database()).unwrap();
    }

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
        super::audit(&store.database()).unwrap();
    }
}
