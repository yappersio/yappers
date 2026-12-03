//! Delivery watermarks for the scoped protocol's double tick (ADR 0055 plan
//! slice M07e1, owner decision 57): per chain of one of the local account's
//! devices in one of its writer lanes -- (room, writer scope, author device,
//! device generation) -- the highest `author_seq` a device of another
//! account is known to hold together with every seq below it. A chain's
//! operations follow one another by `author_seq` and admission requires
//! every dependency, so a peer holding seq N of a chain holds it from its
//! floor up to N; `hub-app` raises a watermark only as far as no floor of a
//! partial-history peer can leave a seq below it out. One number per chain
//! says which of the chain's messages were delivered.
//!
//! `hub-app`'s `scoped_room` derives the evidence from its authenticated
//! sessions and is the only writer here; this table enforces only what it
//! can check on its own -- a watermark never goes down (see
//! [`Store::raise_room_scoped_delivery_watermarks`]). Like the read markers
//! beside it, a row is local to this device and never travels anywhere.
//!
//! A raise is held in memory ([`DeliveryBuffer`]) and every read of the table
//! sees it at once; the relayed flusher writes what was raised meanwhile, each
//! chain's highest sequence once, in its durable commit about once a second
//! (`Store::flush_relayed_admissions`), as the store closing cleanly does.
//! Evidence batches come with every session round, so they cost no
//! transaction of their own, where one each would copy the table's pages to
//! the file every round. A crash that loses the last second of raises only
//! shows the messages they covered as sent again until the next session with
//! a peer of another account names them once more.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use hub_core::ids::{DeviceId, RoomId, RoomScopeId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize =
    RoomId::BYTE_LEN + RoomScopeId::BYTE_LEN + DeviceId::BYTE_LEN + size_of::<u32>();
const VALUE_VERSION: u16 = 1;
/// Version, sequence, and the local time (ms) the chain's watermark last rose: the eviction order.
const VALUE_BYTES: usize = size_of::<u16>() + size_of::<u64>() + size_of::<u64>();

/// Per-store size of the delivery-chain cache. One chain is one device generation of the local
/// account in one of its writer lanes -- one lane per channel it writes in and membership
/// incarnation. The table is a lossy hint kept as a cache: a new chain past this size evicts the
/// chains whose watermark rose longest ago (archived channels, retired device generations and
/// other chains nothing raises any more), so a new chain's delivered tick always works.
///
/// bound: live -- a cache of chains raised recently; a new chain evicts the least recently
/// raised (SP-16/ST-09).
pub const MAX_ROOM_SCOPED_DELIVERY_WATERMARKS: usize = 65_536;

/// Bound on the distinct chains one read or raise names.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL: usize = 1_024;

/// The most chains a [`DeliveryBuffer`] holds: a raise that would hold more
/// writes what is held first, in a commit that does not wait for the disk.
///
/// bound: live -- bounded by live state; old copies or chains are dropped.
const MAX_PENDING_DELIVERY_CHAINS: usize = 4 * MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL;

/// The watermark raises a store holds in memory until the relayed flusher
/// writes them (see the module doc). Its lock is taken before a write
/// transaction of the table begins and held until that write ended, never
/// while another write is open, so the rows and what is held agree for every
/// reader.
#[derive(Default)]
pub(crate) struct DeliveryBuffer {
    pending: Mutex<PendingRaises>,
}

impl DeliveryBuffer {
    pub(crate) fn lock(&self) -> MutexGuard<'_, PendingRaises> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether raises may be held, never waiting: a buffer another thread
    /// holds -- raising, or writing what it holds -- may.
    pub(crate) fn may_hold_raises(&self) -> bool {
        match self.pending.try_lock() {
            Ok(pending) => pending.since.is_some(),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                poisoned.into_inner().since.is_some()
            }
            Err(std::sync::TryLockError::WouldBlock) => true,
        }
    }
}

/// What a [`DeliveryBuffer`] holds.
#[derive(Default)]
pub(crate) struct PendingRaises {
    /// Each chain's highest sequence raised and not written yet.
    raises: BTreeMap<RoomScopedDeliveryChain, PendingRaise>,
    /// When the oldest raise held came.
    since: Option<Instant>,
}

struct PendingRaise {
    seq: u64,
}

impl PendingRaises {
    /// When the oldest raise held came, `None` while none is held.
    pub(crate) fn since(&self) -> Option<Instant> {
        self.since
    }

    /// Writes every raise held into `write`, a watermark never going down
    /// against a row written meanwhile; [`Self::clear`] follows once `write`
    /// committed. New rows past the table's size evict the rows raised longest
    /// ago (never one written here), as a cache does.
    pub(crate) fn write_in(&self, write: &redb::WriteTransaction) -> Result<(), StoreError> {
        if self.raises.is_empty() {
            return Ok(());
        }
        let stamp = now_ms();
        let mut table = write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
        let mut written = std::collections::BTreeSet::new();
        for (chain, raise) in &self.raises {
            let key = encode_key(chain);
            let current = table
                .get(key.as_slice())?
                .and_then(|value| decode_value(value.value()));
            if current.is_some_and(|current| current >= raise.seq) {
                continue;
            }
            table.insert(key.as_slice(), encode_value(raise.seq, stamp).as_slice())?;
            written.insert(key);
        }
        let maximum = u64::try_from(MAX_ROOM_SCOPED_DELIVERY_WATERMARKS)
            .expect("room-scoped delivery watermark bound fits u64");
        let excess = table.len()?.saturating_sub(maximum);
        if excess != 0 {
            evict_oldest(&mut table, excess, &written)?;
        }
        Ok(())
    }

    /// Forgets every raise held, once a commit holds them.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// One chain of operations: `author_device_id` at `author_device_generation`
/// writing in the writer lane `scope_id` of `room_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomScopedDeliveryChain {
    pub room_id: RoomId,
    pub scope_id: RoomScopeId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
}

impl Store {
    /// Reclaims only this device's account's hints for rooms proven LEFT-only by
    /// the caller's verified directory fold. The evidence revision is checked
    /// inside the same write, so a concurrent account rejoin invalidates cleanup.
    /// Neither signed history, ciphertext, pins nor other accounts' markers are touched.
    pub fn reclaim_departed_room_hints(
        &self,
        account: hub_core::ids::AccountId,
        evidence_revision: u64,
        rooms: &std::collections::BTreeSet<RoomId>,
    ) -> Result<bool, StoreError> {
        if self
            .local_identity()?
            .is_none_or(|identity| identity.account_id() != account)
        {
            return Ok(false);
        }
        if rooms.is_empty() {
            return Ok(true);
        }
        let mut pending = self.room_scoped_delivery_buffer.lock();
        let write = self.begin_durable_write()?;
        if crate::account_evidence::revision_in_write(&write, account)? != evidence_revision {
            return Ok(false);
        }
        // What is held goes in first, so the rows reclaimed below are all there are.
        let flushing = pending.since().is_some();
        pending.write_in(&write)?;
        let mut removed =
            crate::room_scoped_read_marker::reclaim_departed_in_write(&write, account, rooms)?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
            let scopes = write.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
            for room in rooms {
                let mut start = [0; KEY_BYTES];
                start[..RoomId::BYTE_LEN].copy_from_slice(room.as_bytes());
                let mut end = start;
                end[RoomId::BYTE_LEN..].fill(u8::MAX);
                let mut owned = BTreeMap::new();
                let mut keys = Vec::new();
                for row in table.range(start.as_slice()..=end.as_slice())? {
                    let (key, _) = row?;
                    let key = key.value();
                    if key.len() != KEY_BYTES {
                        continue;
                    }
                    let registry_key: [u8; 64] =
                        key[..64].try_into().expect("room and scope prefix");
                    let is_own = if let Some(held) = owned.get(&registry_key) {
                        *held
                    } else {
                        let own = match scopes.get(registry_key.as_slice())? {
                            None => false,
                            Some(row) => {
                                let scope: hub_core::room_scope::RoomScopeIdBody =
                                    hub_core::codec::decode_canonical_body(row.value()).map_err(
                                        |_| StoreError::Corrupt("hint scope registry is invalid"),
                                    )?;
                                scope.room_id == *room
                                    && scope.kind
                                        == hub_core::room_scope::RoomScopeKind::WRITER_LANE
                                    && scope.subject_account_id == Some(account)
                            }
                        };
                        owned.insert(registry_key, own);
                        own
                    };
                    if is_own {
                        keys.push(key.to_vec());
                    }
                }
                for key in keys {
                    table.remove(key.as_slice())?;
                    removed += 1;
                }
            }
        }
        if removed != 0 || flushing {
            self.commit_durable(write)?;
            pending.clear();
        }
        Ok(true)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fill_room_delivery_capacity_for_test(
        &self,
        room: RoomId,
        scope: RoomScopeId,
        device: DeviceId,
    ) -> Result<(), StoreError> {
        let mut pending = self.room_scoped_delivery_buffer.lock();
        let write = self.database().begin_write()?;
        pending.write_in(&write)?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
            let held = table.len()? as usize;
            for index in held..MAX_ROOM_SCOPED_DELIVERY_WATERMARKS {
                let chain = RoomScopedDeliveryChain {
                    room_id: room,
                    scope_id: scope,
                    author_device_id: device,
                    author_device_generation: u32::try_from(index + 100).unwrap(),
                };
                table.insert(encode_key(&chain).as_slice(), encode_value(1, 0).as_slice())?;
            }
        }
        write.commit()?;
        pending.clear();
        Ok(())
    }
    /// Deterministic fault fixture: discard this store's lossy delivery hints after
    /// their commit. Models permitted `Durability::None` loss, not OS power-loss timing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn lose_room_scoped_delivery_watermarks_for_test(&self) -> Result<(), StoreError> {
        let mut pending = self.room_scoped_delivery_buffer.lock();
        let write = self.database().begin_write()?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
            table.retain(|_, _| false)?;
        }
        write.commit()?;
        pending.clear();
        Ok(())
    }
    /// The delivery watermark of every chain in `chains` that has one, read
    /// in one transaction together with the raises held in memory. A chain
    /// without a watermark is absent from the result: nothing of it is known
    /// delivered.
    pub fn room_scoped_delivery_watermarks(
        &self,
        chains: &[RoomScopedDeliveryChain],
    ) -> Result<BTreeMap<RoomScopedDeliveryChain, u64>, RoomScopedDeliveryError> {
        let mut watermarks = BTreeMap::new();
        if chains.is_empty() {
            return Ok(watermarks);
        }
        if chains.len() > MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL {
            return Err(RoomScopedDeliveryError::TooManyChains);
        }
        let pending = self.room_scoped_delivery_buffer.lock();
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
        for chain in chains {
            let stored = table
                .get(encode_key(chain).as_slice())?
                .and_then(|value| decode_value(value.value()));
            let held = pending.raises.get(chain).map(|raise| raise.seq);
            if let Some(seq) = stored.max(held) {
                watermarks.insert(*chain, seq);
            }
        }
        Ok(watermarks)
    }

    /// Raises each chain's watermark in `raises` to its sequence, all or none,
    /// and returns the chains whose watermark actually rose, ascending and
    /// each once. A chain named more than once is raised to its highest
    /// sequence; a sequence at or below the chain's current watermark leaves
    /// it unchanged, so a watermark never goes down and repeating evidence is
    /// idempotent. What rose is held in memory, which every read sees at
    /// once, until the relayed flusher writes it (see the module doc).
    pub fn raise_room_scoped_delivery_watermarks(
        &self,
        raises: &[(RoomScopedDeliveryChain, u64)],
    ) -> Result<Vec<RoomScopedDeliveryChain>, RoomScopedDeliveryError> {
        let mut highest: BTreeMap<RoomScopedDeliveryChain, u64> = BTreeMap::new();
        for (chain, seq) in raises {
            validate_raise(chain, *seq)?;
            let entry = highest.entry(*chain).or_insert(*seq);
            *entry = (*entry).max(*seq);
        }
        if highest.is_empty() {
            return Ok(Vec::new());
        }
        if highest.len() > MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL {
            return Err(RoomScopedDeliveryError::TooManyChains);
        }
        let mut pending = self.room_scoped_delivery_buffer.lock();
        if pending.raises.len() + highest.len() > MAX_PENDING_DELIVERY_CHAINS {
            let write = self.database().begin_write()?;
            pending.write_in(&write)?;
            self.commit_deferred(write)?;
            pending.clear();
        }
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
        let mut rose = Vec::new();
        for (chain, seq) in highest {
            let stored = table
                .get(encode_key(&chain).as_slice())?
                .and_then(|value| decode_value(value.value()));
            let held = pending.raises.get(&chain).map(|raise| raise.seq);
            if stored.max(held).is_some_and(|current| current >= seq) {
                continue;
            }
            rose.push((chain, seq));
        }
        if rose.is_empty() {
            return Ok(Vec::new());
        }
        let held = &mut *pending;
        held.since.get_or_insert_with(Instant::now);
        let mut chains = Vec::with_capacity(rose.len());
        for (chain, seq) in rose {
            held.raises.insert(chain, PendingRaise { seq });
            chains.push(chain);
        }
        Ok(chains)
    }
}

fn validate_raise(
    chain: &RoomScopedDeliveryChain,
    seq: u64,
) -> Result<(), RoomScopedDeliveryError> {
    if seq == 0 || chain.author_device_generation == 0 {
        return Err(RoomScopedDeliveryError::InvalidWatermark);
    }
    Ok(())
}

/// Removes the `count` rows raised longest ago (an unreadable row first, then by stamp, then by
/// key), never one of `keep`. One pass over the table, only when a write left it over its size.
fn evict_oldest(
    table: &mut redb::Table<'_, &[u8], &[u8]>,
    count: u64,
    keep: &std::collections::BTreeSet<[u8; KEY_BYTES]>,
) -> Result<(), StoreError> {
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    // The `count` oldest seen so far, newest last.
    let mut oldest = std::collections::BTreeSet::<(u64, Vec<u8>)>::new();
    for row in table.iter()? {
        let (key, value) = row?;
        if keep.contains(key.value()) {
            continue;
        }
        let stamp = decode_stamp(value.value()).unwrap_or(0);
        if oldest.len() < count {
            oldest.insert((stamp, key.value().to_vec()));
        } else if oldest
            .last()
            .is_some_and(|newest| (stamp, key.value()) < (newest.0, newest.1.as_slice()))
        {
            oldest.pop_last();
            oldest.insert((stamp, key.value().to_vec()));
        }
    }
    for (_, key) in oldest {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

/// The local time in ms: only the order a full cache evicts in, never a rule.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

fn encode_key(chain: &RoomScopedDeliveryChain) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    let scope_at = RoomId::BYTE_LEN;
    let device_at = scope_at + RoomScopeId::BYTE_LEN;
    let generation_at = device_at + DeviceId::BYTE_LEN;
    key[..scope_at].copy_from_slice(chain.room_id.as_bytes());
    key[scope_at..device_at].copy_from_slice(chain.scope_id.as_bytes());
    key[device_at..generation_at].copy_from_slice(chain.author_device_id.as_bytes());
    key[generation_at..].copy_from_slice(&chain.author_device_generation.to_be_bytes());
    key
}

fn encode_value(seq: u64, stamp: u64) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    value[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    value[2..10].copy_from_slice(&seq.to_be_bytes());
    value[10..].copy_from_slice(&stamp.to_be_bytes());
    value
}

/// The sequence of a stored row, `None` when the row does not decode. Review MAJOR 1
/// (3cb908535): the table is a lossy hint, so a row that does not decode (an older layout, or
/// damage) reads as absent; the next raise of its chain overwrites it and a full table evicts it
/// first.
fn decode_value(encoded: &[u8]) -> Option<u64> {
    let encoded: &[u8; VALUE_BYTES] = encoded.try_into().ok()?;
    let mut version = [0_u8; 2];
    version.copy_from_slice(&encoded[..2]);
    if u16::from_be_bytes(version) != VALUE_VERSION {
        return None;
    }
    let mut seq = [0_u8; 8];
    seq.copy_from_slice(&encoded[2..10]);
    Some(u64::from_be_bytes(seq)).filter(|seq| *seq != 0)
}

/// The local time a stored row last rose, `None` when the row does not decode.
fn decode_stamp(encoded: &[u8]) -> Option<u64> {
    decode_value(encoded)?;
    let mut stamp = [0_u8; 8];
    stamp.copy_from_slice(&encoded[10..]);
    Some(u64::from_be_bytes(stamp))
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedDeliveryError {
    #[error("room-scoped delivery watermark needs a nonzero sequence and device generation")]
    InvalidWatermark,
    #[error("room-scoped delivery watermark call names too many chains")]
    TooManyChains,
    #[error(transparent)]
    Store(#[from] StoreError),
}

store_error_from_redb!(RoomScopedDeliveryError);

#[cfg(test)]
mod tests {
    use super::*;

    /// SP-16/ST-09 (never brick): the table is a cache, not a lifetime wall. Filled with chains
    /// nothing raises any more (archived channels, retired device generations), it still takes
    /// twice its size in new chains: each new chain's watermark is kept, the chains raised longest
    /// ago go, and the table never grows past its size, across a reopen too.
    #[test]
    fn a_full_watermark_table_takes_twice_its_size_in_new_chains() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let dormant = |index: usize| RoomScopedDeliveryChain {
            author_device_generation: u32::try_from(index + 1).unwrap(),
            ..chain(1, 2, 3)
        };
        let fresh = |index: usize| RoomScopedDeliveryChain {
            author_device_generation: u32::try_from(index + 1).unwrap(),
            ..chain(4, 5, 6)
        };
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
                .unwrap();
            for index in 0..MAX_ROOM_SCOPED_DELIVERY_WATERMARKS {
                table
                    .insert(
                        encode_key(&dormant(index)).as_slice(),
                        encode_value(1, 0).as_slice(),
                    )
                    .unwrap();
            }
        }
        write.commit().unwrap();
        let rows = |store: &Store| {
            store
                .database()
                .begin_read()
                .unwrap()
                .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
                .unwrap()
                .len()
                .unwrap()
        };
        let total = 2 * MAX_ROOM_SCOPED_DELIVERY_WATERMARKS;
        for start in (0..total).step_by(MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL) {
            let batch: Vec<_> = (start..start + MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL)
                .map(|index| (fresh(index), 2))
                .collect();
            assert_eq!(
                store
                    .raise_room_scoped_delivery_watermarks(&batch)
                    .unwrap()
                    .len(),
                batch.len()
            );
            assert!(store.flush_relayed_admissions().unwrap());
            assert!(rows(&store) <= MAX_ROOM_SCOPED_DELIVERY_WATERMARKS as u64);
            let chains: Vec<_> = batch.iter().map(|(chain, _)| *chain).collect();
            assert_eq!(
                store
                    .room_scoped_delivery_watermarks(&chains)
                    .unwrap()
                    .len(),
                chains.len(),
                "every new chain keeps its watermark"
            );
        }
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(rows(&store), MAX_ROOM_SCOPED_DELIVERY_WATERMARKS as u64);
        assert!(
            store
                .room_scoped_delivery_watermarks(&[dormant(0), fresh(0)])
                .unwrap()
                .is_empty(),
            "the dormant chains went first, then the oldest new ones"
        );
        assert_eq!(
            store
                .room_scoped_delivery_watermarks(&[fresh(total - 1)])
                .unwrap()
                .get(&fresh(total - 1)),
            Some(&2)
        );
        // A chain that keeps rising is never the one evicted.
        let held = fresh(total - 1);
        store
            .raise_room_scoped_delivery_watermarks(&[(held, 3), (dormant(1), 1)])
            .unwrap();
        assert!(store.flush_relayed_admissions().unwrap());
        assert_eq!(
            store
                .room_scoped_delivery_watermarks(&[held])
                .unwrap()
                .get(&held),
            Some(&3)
        );
    }

    fn chain(room: u8, scope: u8, device: u8) -> RoomScopedDeliveryChain {
        RoomScopedDeliveryChain {
            room_id: RoomId::from_bytes([room; 32]),
            scope_id: RoomScopeId::from_bytes([scope; 32]),
            author_device_id: DeviceId::from_bytes([device; 32]),
            author_device_generation: 1,
        }
    }

    /// Review MAJOR 1 (3cb908535): the table is a lossy hint, so a row that does not decode (the
    /// older ten-byte layout, or damage) reads as absent and the next raise overwrites it; the
    /// flush and the delivered tick never fail on it.
    #[test]
    fn an_unreadable_watermark_row_reads_as_absent_and_is_overwritten() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let old = chain(7, 8, 9);
        let mut ten_bytes = [0_u8; 10];
        ten_bytes[..2].copy_from_slice(&1_u16.to_be_bytes());
        ten_bytes[2..].copy_from_slice(&5_u64.to_be_bytes());
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
            .unwrap()
            .insert(encode_key(&old).as_slice(), ten_bytes.as_slice())
            .unwrap();
        write.commit().unwrap();
        assert!(
            store
                .room_scoped_delivery_watermarks(&[old])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .raise_room_scoped_delivery_watermarks(&[(old, 3)])
                .unwrap(),
            vec![old]
        );
        assert!(store.flush_relayed_admissions().unwrap());
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            store.room_scoped_delivery_watermarks(&[old]).unwrap()[&old],
            3
        );
    }

    #[test]
    fn raise_is_monotonic_and_reports_only_chains_that_rose() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let first = chain(1, 2, 3);
        let second = chain(1, 2, 4);

        // A chain named twice rises to its highest sequence, once.
        let rose = store
            .raise_room_scoped_delivery_watermarks(&[(first, 3), (second, 1), (first, 5)])
            .unwrap();
        assert_eq!(rose, vec![first, second]);

        // Equal or lower evidence changes nothing and reports nothing.
        let rose = store
            .raise_room_scoped_delivery_watermarks(&[(first, 5), (second, 1), (first, 2)])
            .unwrap();
        assert!(rose.is_empty());

        // Only the chain that rose is reported.
        let rose = store
            .raise_room_scoped_delivery_watermarks(&[(first, 4), (second, 7)])
            .unwrap();
        assert_eq!(rose, vec![second]);
        let watermarks = store
            .room_scoped_delivery_watermarks(&[first, second])
            .unwrap();
        assert_eq!(watermarks.get(&first), Some(&5));
        assert_eq!(watermarks.get(&second), Some(&7));

        assert!(
            store
                .raise_room_scoped_delivery_watermarks(&[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn watermarks_are_read_for_a_batch_of_chains() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let raised = chain(1, 2, 3);
        let other_generation = RoomScopedDeliveryChain {
            author_device_generation: 2,
            ..raised
        };
        let other_scope = chain(1, 9, 3);
        let other_room = chain(8, 2, 3);
        store
            .raise_room_scoped_delivery_watermarks(&[(raised, 2)])
            .unwrap();

        let watermarks = store
            .room_scoped_delivery_watermarks(&[raised, other_generation, other_scope, other_room])
            .unwrap();
        assert_eq!(watermarks.len(), 1, "{watermarks:?}");
        assert_eq!(watermarks.get(&raised), Some(&2));
        assert!(
            store
                .room_scoped_delivery_watermarks(&[])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn zero_sequence_or_generation_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let zero_generation = RoomScopedDeliveryChain {
            author_device_generation: 0,
            ..chain(1, 2, 3)
        };
        for raise in [(chain(1, 2, 3), 0), (zero_generation, 1)] {
            assert!(matches!(
                store.raise_room_scoped_delivery_watermarks(&[raise]),
                Err(RoomScopedDeliveryError::InvalidWatermark)
            ));
        }
        assert!(
            store
                .room_scoped_delivery_watermarks(&[chain(1, 2, 3)])
                .unwrap()
                .is_empty()
        );
    }

    /// The watermark rows on disk, read past the raises held in memory.
    fn stored(store: &Store) -> BTreeMap<RoomScopedDeliveryChain, u64> {
        let database = store.database();
        let read = database.begin_read().unwrap();
        let table = read
            .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
            .unwrap();
        let mut rows = BTreeMap::new();
        for chain in [chain(1, 2, 3), chain(1, 2, 4), chain(1, 2, 5)] {
            if let Some(value) = table.get(encode_key(&chain).as_slice()).unwrap() {
                rows.insert(chain, decode_value(value.value()).unwrap());
            }
        }
        rows
    }

    /// Raises are held in memory, each chain at its highest sequence, and
    /// every read sees them at once; the relayed flush writes each chain once,
    /// and its rows survive a reopen. Nothing is written before then.
    #[test]
    fn raises_are_held_at_each_chains_highest_until_the_relayed_flush() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let first = chain(1, 2, 3);
        let second = chain(1, 2, 4);
        assert_eq!(
            store
                .raise_room_scoped_delivery_watermarks(&[(first, 3), (second, 1)])
                .unwrap(),
            vec![first, second]
        );
        assert_eq!(
            store
                .raise_room_scoped_delivery_watermarks(&[(first, 5)])
                .unwrap(),
            vec![first]
        );
        assert!(
            store
                .raise_room_scoped_delivery_watermarks(&[(first, 4), (second, 1)])
                .unwrap()
                .is_empty(),
            "a lower or equal raise of a held chain changes nothing"
        );
        assert!(stored(&store).is_empty(), "nothing is written yet");
        assert_eq!(
            store
                .room_scoped_delivery_watermarks(&[first, second])
                .unwrap(),
            BTreeMap::from([(first, 5), (second, 1)])
        );
        assert!(store.relayed_flush_pending());
        assert_eq!(store.relayed_dirty_since(), None);

        assert!(store.flush_relayed_admissions().unwrap());
        assert_eq!(stored(&store), BTreeMap::from([(first, 5), (second, 1)]));
        assert!(!store.relayed_flush_pending());

        // A held raise above a written row is written over it; a reopen keeps it.
        store
            .raise_room_scoped_delivery_watermarks(&[(second, 7)])
            .unwrap();
        assert!(store.flush_relayed_admissions().unwrap());
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(stored(&store), BTreeMap::from([(first, 5), (second, 7)]));
    }

    /// The store's clean close writes what is held.
    #[test]
    fn the_close_writes_the_raises_held() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let held = chain(1, 2, 5);
        store
            .raise_room_scoped_delivery_watermarks(&[(held, 9)])
            .unwrap();
        assert!(stored(&store).is_empty());
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(stored(&store), BTreeMap::from([(held, 9)]));
    }
}
