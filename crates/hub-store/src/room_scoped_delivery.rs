//! Delivery watermarks for the scoped protocol's double tick (ADR 0055 plan
//! slice M07e1, owner decision 57): per chain of one of the local account's
//! devices in one of its writer lanes -- (room, writer scope, author device,
//! device generation) -- the highest `author_seq` a device of another
//! account is known to hold. A chain's operations follow one another by
//! `author_seq` and admission requires every dependency, so a peer holding
//! seq N of a chain holds seqs 1 to N of it: one number per chain says which
//! of the chain's messages were delivered.
//!
//! `hub-app`'s `scoped_room` derives the evidence from its authenticated
//! sessions and is the only writer here; this table enforces only what it
//! can check on its own -- a watermark never goes down (see
//! [`Store::raise_room_scoped_delivery_watermarks`]). Like the read markers
//! beside it, a row is local to this device and never travels anywhere.
//!
//! A raise is committed without waiting for the disk (redb's
//! `Durability::None`), riding the next immediately durable commit to this
//! store the way a relayed admission does: a crash that loses one only shows
//! the messages it covered as sent again until the next session with a peer
//! of another account names them once more, while an fsync per evidence
//! batch would cost every session round a disk flush.

use std::collections::BTreeMap;

use hub_core::ids::{DeviceId, RoomId, RoomScopeId};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize =
    RoomId::BYTE_LEN + RoomScopeId::BYTE_LEN + DeviceId::BYTE_LEN + size_of::<u32>();
const VALUE_VERSION: u16 = 1;
const VALUE_BYTES: usize = size_of::<u16>() + size_of::<u64>();

/// Per-store cap on distinct delivery chains. One chain is one device
/// generation of the local account in one of its writer lanes -- one lane per
/// channel it writes in and membership incarnation -- so a real device stays
/// far below this; a hard ceiling keeps a runaway caller from growing the
/// table without bound.
pub const MAX_ROOM_SCOPED_DELIVERY_WATERMARKS: usize = 65_536;

/// Bound on the distinct chains one read or raise names.
pub const MAX_ROOM_SCOPED_DELIVERY_CHAINS_PER_CALL: usize = 1_024;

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
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        if crate::account_evidence::revision_in_write(&write, account)? != evidence_revision {
            write.abort()?;
            return Ok(false);
        }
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
        if removed == 0 {
            write.abort()?;
        } else {
            write.commit()?;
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
        let write = self.database().begin_write()?;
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
                table.insert(encode_key(&chain).as_slice(), encode_value(1).as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }
    /// Deterministic fault fixture: discard this store's lossy delivery hints after
    /// their commit. Models permitted `Durability::None` loss, not OS power-loss timing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn lose_room_scoped_delivery_watermarks_for_test(&self) -> Result<(), StoreError> {
        let write = self.database().begin_write()?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
            table.retain(|_, _| false)?;
        }
        write.commit()?;
        Ok(())
    }
    /// The delivery watermark of every chain in `chains` that has one, read
    /// in one transaction. A chain without a watermark is absent from the
    /// result: nothing of it is known delivered.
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
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
            .map_err(StoreError::from)?;
        for chain in chains {
            let key = encode_key(chain);
            if let Some(value) = table.get(key.as_slice()).map_err(StoreError::from)? {
                watermarks.insert(*chain, decode_value(value.value())?);
            }
        }
        Ok(watermarks)
    }

    /// Raises each chain's watermark in `raises` to its sequence, in one
    /// write transaction, and returns the chains whose watermark actually
    /// rose, ascending and each once. A chain named more than once is raised
    /// to its highest sequence; a sequence at or below the chain's current
    /// watermark leaves it unchanged, so a watermark never goes down and
    /// repeating evidence is idempotent. Commits nothing when nothing rose,
    /// and without waiting for the disk otherwise (see the module doc).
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
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        let mut rose = Vec::new();
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
                .map_err(StoreError::from)?;
            let mut count = table.len().map_err(StoreError::from)?;
            for (chain, seq) in highest {
                let key = encode_key(&chain);
                let current = table
                    .get(key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| decode_value(value.value()))
                    .transpose()?;
                if current.is_some_and(|current| current >= seq) {
                    continue;
                }
                if current.is_none() {
                    ensure_capacity(count)?;
                    count += 1;
                }
                table
                    .insert(key.as_slice(), encode_value(seq).as_slice())
                    .map_err(StoreError::from)?;
                rose.push(chain);
            }
        }
        if rose.is_empty() {
            write.abort().map_err(StoreError::from)?;
        } else {
            write.commit().map_err(StoreError::from)?;
        }
        Ok(rose)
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

fn ensure_capacity(count: u64) -> Result<(), RoomScopedDeliveryError> {
    let maximum = u64::try_from(MAX_ROOM_SCOPED_DELIVERY_WATERMARKS)
        .expect("room-scoped delivery watermark bound fits u64");
    if count > maximum {
        return Err(RoomScopedDeliveryError::Corrupt);
    }
    if count == maximum {
        return Err(RoomScopedDeliveryError::QuotaExceeded);
    }
    Ok(())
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

fn encode_value(seq: u64) -> [u8; VALUE_BYTES] {
    let mut value = [0_u8; VALUE_BYTES];
    value[..2].copy_from_slice(&VALUE_VERSION.to_be_bytes());
    value[2..].copy_from_slice(&seq.to_be_bytes());
    value
}

fn decode_value(encoded: &[u8]) -> Result<u64, RoomScopedDeliveryError> {
    let encoded: &[u8; VALUE_BYTES] = encoded
        .try_into()
        .map_err(|_| RoomScopedDeliveryError::Corrupt)?;
    let mut version = [0_u8; 2];
    version.copy_from_slice(&encoded[..2]);
    if u16::from_be_bytes(version) != VALUE_VERSION {
        return Err(RoomScopedDeliveryError::Corrupt);
    }
    let mut seq = [0_u8; 8];
    seq.copy_from_slice(&encoded[2..]);
    match u64::from_be_bytes(seq) {
        0 => Err(RoomScopedDeliveryError::Corrupt),
        seq => Ok(seq),
    }
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)?;
    if table.len()? > MAX_ROOM_SCOPED_DELIVERY_WATERMARKS as u64 {
        return Err(StoreError::Corrupt(
            "room-scoped delivery watermark table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        if key.value().len() != KEY_BYTES {
            return Err(StoreError::Corrupt(
                "room-scoped delivery watermark key is invalid",
            ));
        }
        decode_value(value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped delivery watermark value is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedDeliveryError {
    #[error("room-scoped delivery watermark needs a nonzero sequence and device generation")]
    InvalidWatermark,
    #[error("room-scoped delivery watermark call names too many chains")]
    TooManyChains,
    #[error("room-scoped delivery watermark table is full")]
    QuotaExceeded,
    #[error("room-scoped delivery watermark table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_watermark_table_refuses_batch_atomically_but_existing_chains_advance() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let indexed = |index: usize| RoomScopedDeliveryChain {
            author_device_generation: u32::try_from(index + 1).unwrap(),
            ..chain(1, 2, 3)
        };
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_DELIVERY_WATERMARKS)
                .unwrap();
            for index in 0..MAX_ROOM_SCOPED_DELIVERY_WATERMARKS {
                table
                    .insert(
                        encode_key(&indexed(index)).as_slice(),
                        encode_value(1).as_slice(),
                    )
                    .unwrap();
            }
        }
        write.commit().unwrap();
        let held = indexed(0);
        let fresh = indexed(MAX_ROOM_SCOPED_DELIVERY_WATERMARKS);
        assert!(matches!(
            store.raise_room_scoped_delivery_watermarks(&[(held, 2), (fresh, 1)]),
            Err(RoomScopedDeliveryError::QuotaExceeded)
        ));
        assert_eq!(
            store
                .room_scoped_delivery_watermarks(&[held, fresh])
                .unwrap(),
            BTreeMap::from([(held, 1)])
        );
        assert_eq!(
            store
                .raise_room_scoped_delivery_watermarks(&[(held, 2)])
                .unwrap(),
            vec![held]
        );
        drop(store);
        let store = Store::open(Some(directory.path())).unwrap();
        assert!(
            matches!(
                store.raise_room_scoped_delivery_watermarks(&[(fresh, 1)]),
                Err(RoomScopedDeliveryError::QuotaExceeded)
            ),
            "restart does not reclaim watermark capacity"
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
}
