//! M17: the join key seals this device owes as a join's issuer. A join is two commits: the
//! joiner's acceptance, then the keys sealed to it. The acceptance's own write records the debt
//! (`Store::commit_room_scoped_join_acceptance`) and the seals' commit clears it, so a crash
//! between them leaves a row the next start, or the joiner's next try, pays.
//!
//! Only a definitive failure counts toward the drop: the local account can no longer seal for the
//! room, or the joiner is not a member. A governance read or store error may pass by itself and
//! never counts (S5). Retries are spaced by exponential backoff, from
//! [`OWED_JOIN_SEAL_FIRST_RETRY_MS`] up to [`OWED_JOIN_SEAL_RETRY_CAP_MS`], so a debt is not
//! retried every pass. A row is dropped after [`MAX_OWED_JOIN_SEAL_FAILURES`] definitive failures
//! or once it is [`OWED_JOIN_SEAL_MAX_AGE_MS`] old. Local bookkeeping only: nothing here is signed
//! or synced. One row per (room, joiner): at most a room's members.

use hub_core::ids::{AccountId, RoomId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

/// S5: how many definitive failed attempts a debt survives before it is dropped.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_OWED_JOIN_SEAL_FAILURES: u32 = 10;
/// S5: how long a debt lives even when every failure is transient.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const OWED_JOIN_SEAL_MAX_AGE_MS: u64 = 14 * 24 * 60 * 60 * 1_000;
/// S5: the wait after the first failed attempt; each later one doubles.
const OWED_JOIN_SEAL_FIRST_RETRY_MS: u64 = 60 * 1_000;
/// S5: the longest wait between attempts.
const OWED_JOIN_SEAL_RETRY_CAP_MS: u64 = 24 * 60 * 60 * 1_000;

fn key(room_id: RoomId, joiner: AccountId) -> Vec<u8> {
    [room_id.as_bytes().as_slice(), joiner.as_bytes().as_slice()].concat()
}

/// One owed seal row: when the debt first appeared, how many tries it has had, how many of those
/// were definitive, and when it may be tried again (S5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OwedSeal {
    first_seen_ms: u64,
    attempts: u32,
    definitive: u32,
    next_attempt_ms: u64,
}

impl OwedSeal {
    const BYTES: usize = 8 + 4 + 4 + 8;

    const fn new(now_ms: u64) -> Self {
        Self {
            first_seen_ms: now_ms,
            attempts: 0,
            definitive: 0,
            next_attempt_ms: now_ms,
        }
    }

    fn encode(self) -> [u8; Self::BYTES] {
        let mut out = [0; Self::BYTES];
        out[..8].copy_from_slice(&self.first_seen_ms.to_be_bytes());
        out[8..12].copy_from_slice(&self.attempts.to_be_bytes());
        out[12..16].copy_from_slice(&self.definitive.to_be_bytes());
        out[16..].copy_from_slice(&self.next_attempt_ms.to_be_bytes());
        out
    }

    fn decode(value: &[u8]) -> Option<Self> {
        let value: &[u8; Self::BYTES] = value.try_into().ok()?;
        Some(Self {
            first_seen_ms: u64::from_be_bytes(value[..8].try_into().ok()?),
            attempts: u32::from_be_bytes(value[8..12].try_into().ok()?),
            definitive: u32::from_be_bytes(value[12..16].try_into().ok()?),
            next_attempt_ms: u64::from_be_bytes(value[16..].try_into().ok()?),
        })
    }

    /// The wait after `attempts` failed tries: one minute, doubling, capped at a day.
    fn retry_delay_ms(attempts: u32) -> u64 {
        let shift = attempts.saturating_sub(1).min(20);
        OWED_JOIN_SEAL_FIRST_RETRY_MS
            .saturating_mul(1_u64 << shift)
            .min(OWED_JOIN_SEAL_RETRY_CAP_MS)
    }

    fn is_due(self, now_ms: u64) -> bool {
        self.next_attempt_ms <= now_ms
    }
}

/// Records, inside the acceptance's own write, that `joiner` is owed its join seals in `room_id`.
pub(crate) fn owe_in_write(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    joiner: AccountId,
) -> Result<(), StoreError> {
    let owed = OwedSeal::new(hub_core::time::unix_now_ms_saturating());
    write
        .open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?
        .insert(key(room_id, joiner).as_slice(), owed.encode().as_slice())?;
    Ok(())
}

impl Store {
    /// At most `limit` owed (room, joiner, definitive failures) rows due at `now_ms`, ascending.
    /// A row that is waiting out its backoff is passed over.
    pub fn room_scoped_owed_join_seals(
        &self,
        now_ms: u64,
        limit: usize,
    ) -> Result<Vec<(RoomId, AccountId, u32)>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?;
        let mut owed = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let Some((room, joiner)) = key.value().split_at_checked(32) else {
                continue;
            };
            let (Ok(room), Ok(joiner)) = (<[u8; 32]>::try_from(room), <[u8; 32]>::try_from(joiner))
            else {
                continue;
            };
            let stored = OwedSeal::decode(value.value());
            if stored.is_some_and(|stored| !stored.is_due(now_ms)) {
                continue;
            }
            owed.push((
                RoomId::from_bytes(room),
                AccountId::from_bytes(joiner),
                stored.map_or(0, |stored| stored.definitive),
            ));
            if owed.len() == limit {
                break;
            }
        }
        Ok(owed)
    }

    /// Whether `joiner`'s debt in `room_id` is due to be tried at `now_ms`.
    pub fn room_scoped_owed_join_seal_due(
        &self,
        room_id: RoomId,
        joiner: AccountId,
        now_ms: u64,
    ) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?;
        Ok(match table.get(key(room_id, joiner).as_slice())? {
            Some(value) => {
                OwedSeal::decode(value.value()).is_none_or(|stored| stored.is_due(now_ms))
            }
            None => false,
        })
    }

    /// Records one failed attempt to pay a debt. `definitive` marks the failure as one the local
    /// account can no longer avoid (it can no longer seal for the room, or the joiner is not a
    /// member); only those count toward [`MAX_OWED_JOIN_SEAL_FAILURES`]. The next attempt waits
    /// out the backoff. A row past that many definitive failures, or
    /// [`OWED_JOIN_SEAL_MAX_AGE_MS`] old, is dropped. Answers whether the row was dropped.
    pub fn record_room_scoped_owed_join_seal_failure(
        &self,
        room_id: RoomId,
        joiner: AccountId,
        definitive: bool,
        now_ms: u64,
    ) -> Result<bool, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let mut table = write.open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?;
        let key = key(room_id, joiner);
        let mut owed = table
            .get(key.as_slice())?
            .as_ref()
            .and_then(|value| OwedSeal::decode(value.value()))
            .unwrap_or_else(|| OwedSeal::new(now_ms));
        owed.attempts = owed.attempts.saturating_add(1);
        if definitive {
            owed.definitive = owed.definitive.saturating_add(1);
        }
        owed.next_attempt_ms = now_ms.saturating_add(OwedSeal::retry_delay_ms(owed.attempts));
        let expired = now_ms.saturating_sub(owed.first_seen_ms) >= OWED_JOIN_SEAL_MAX_AGE_MS;
        if owed.definitive >= MAX_OWED_JOIN_SEAL_FAILURES || expired {
            table.remove(key.as_slice())?;
            drop(table);
            write.commit()?;
            return Ok(true);
        }
        table.insert(key.as_slice(), owed.encode().as_slice())?;
        drop(table);
        write.commit()?;
        Ok(false)
    }

    /// Whether `joiner` is owed its join seals in `room_id`.
    pub fn room_scoped_owes_join_seals(
        &self,
        room_id: RoomId,
        joiner: AccountId,
    ) -> Result<bool, StoreError> {
        let read = self.database().begin_read()?;
        Ok(read
            .open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?
            .get(key(room_id, joiner).as_slice())?
            .is_some())
    }

    /// Clears the debt once the seals committed, or once nothing is owed any more.
    pub fn clear_room_scoped_owed_join_seals(
        &self,
        room_id: RoomId,
        joiner: AccountId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        write
            .open_table(schema::ROOM_SCOPED_OWED_JOIN_SEALS)?
            .remove(key(room_id, joiner).as_slice())?;
        write.commit()?;
        Ok(())
    }
}
