//! Schema 118: the exact reverse index of physical blob owners, keyed by owner
//! locator then blob, with empty values. It is derived from OWNERS and is never
//! custody or authority. Every owner insert, removal and budget eviction keeps
//! it in the same writer. A store that predates it fills it in bounded,
//! resumable chunks after the open ([`Store::run_deferred_audits`]); until that
//! build ends, a uniqueness check also scans the owner rows it has not reached.
use super::{OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobStoreError, codec::*};
use crate::{Store, StoreError, StoreResult, StoreTableState, schema};
use redb::{ReadableTable, ReadableTableMetadata};
use std::{
    ops::Bound,
    sync::atomic::{AtomicBool, Ordering},
};

/// The progress row. Index keys are 65 bytes and start with an owner kind of 1
/// to 4, so no index key equals it.
const CONTROL: &[u8] = &[0];
/// Every index row's value: the key alone says which blob holds which owner.
const PRESENT: &[u8] = &[];
const LOCATOR_BYTES: usize = 33;
const INDEX_KEY_BYTES: usize = LOCATOR_BYTES + 32;
const CHUNK: usize = 256;
const CONTROL_CONTEXT: &str = "hub.physical-owner-locator-index.v2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerLocatorIndexPhase {
    /// Adding the index row of every owner row, in owner key order.
    Building,
    /// Every owner row has its index row; dropping index rows without one.
    Sweeping,
    Ready,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerLocatorIndexProgress {
    pub phase: OwnerLocatorIndexPhase,
    pub visited_rows: usize,
}
struct State {
    phase: OwnerLocatorIndexPhase,
    /// The last owner row (Building) or index row (Sweeping) visited.
    after: Option<Vec<u8>>,
}
impl State {
    fn restart() -> Self {
        Self {
            phase: OwnerLocatorIndexPhase::Building,
            after: None,
        }
    }
}
type IndexTable<'txn> = redb::Table<'txn, &'static [u8], &'static [u8]>;

#[cfg(test)]
thread_local! {
    static FALLBACK_VISITED_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
fn reset_fallback_visited_rows() {
    FALLBACK_VISITED_ROWS.with(|rows| rows.set(0));
}
#[cfg(test)]
fn fallback_visited_rows() -> usize {
    FALLBACK_VISITED_ROWS.with(std::cell::Cell::get)
}

/// A fresh store, or the schema 118 step: no owner row means nothing to build.
pub(crate) fn initialize_in_write(write: &redb::WriteTransaction) -> StoreResult<()> {
    let empty = write.open_table(OWNERS)?.is_empty()?;
    let state = if empty {
        State {
            phase: OwnerLocatorIndexPhase::Ready,
            after: None,
        }
    } else {
        State::restart()
    };
    write
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)?
        .insert(CONTROL, encode_state(&state).as_slice())?;
    Ok(())
}

/// Refuses `owner` when an owner row of another blob holds it. The caller has
/// already answered an exact forward duplicate. O(log n) once the build is
/// done; before, the owner rows past the build cursor are scanned as well.
pub(crate) fn require_unique_in_write(
    write: &redb::WriteTransaction,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let locator = owner_locator(owner)?;
    let mut index = write
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
        .map_err(StoreError::from)?;
    let mut state = load_state(&index)?;
    if state.phase == OwnerLocatorIndexPhase::Ready && !counts_match(&index, owners)? {
        // An index row was lost or added outside this module: build again,
        // and scan until that build ends.
        state = State::restart();
        store_state(&mut index, &state)?;
    }
    if held_elsewhere(&mut index, owners, &locator, owner)? {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    if state.phase != OwnerLocatorIndexPhase::Building {
        return Ok(());
    }
    drop(index);
    let start = state
        .after
        .as_deref()
        .map_or(Bound::Unbounded, Bound::Excluded);
    for row in owners
        .range::<&[u8]>((start, Bound::Unbounded))
        .map_err(StoreError::from)?
    {
        #[cfg(test)]
        FALLBACK_VISITED_ROWS.with(|rows| rows.set(rows.get().saturating_add(1)));
        let (existing_key, value) = row.map_err(StoreError::from)?;
        let (existing_blob, existing_locator) = decode_owner_key(existing_key.value())?;
        let existing = decode_owner(existing_blob, value.value())?;
        if owner_key(existing_blob, &existing)? != existing_key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        if existing_locator == locator {
            return Err(PhysicalBlobStoreError::OwnerConflict);
        }
    }
    Ok(())
}

/// Called with the forward insert, in the same writer.
pub(crate) fn inserted_in_write(
    write: &redb::WriteTransaction,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let key = index_key(&owner_locator(owner)?, blob);
    write
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
        .map_err(StoreError::from)?
        .insert(key.as_slice(), PRESENT)
        .map_err(StoreError::from)?;
    Ok(())
}

/// Called with the forward removal (normal removal and budget eviction), in
/// the same writer.
pub(crate) fn removed_in_write(
    write: &redb::WriteTransaction,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let key = index_key(&owner_locator(owner)?, blob);
    write
        .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
        .map_err(StoreError::from)?
        .remove(key.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

impl Store {
    /// One bounded chunk of the index build in its own durable writer: at most
    /// `limit` rows (capped at 256) are visited. Background work, never the open
    /// or an admission.
    pub fn backfill_owner_locator_index(
        &self,
        limit: usize,
    ) -> Result<OwnerLocatorIndexProgress, PhysicalBlobStoreError> {
        let limit = limit.clamp(1, CHUNK);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let progress = {
            let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
            let mut index = write
                .open_table(schema::PHYSICAL_BLOB_OWNER_LOCATORS)
                .map_err(StoreError::from)?;
            let mut state = load_state(&index)?;
            let visited_rows = match state.phase {
                OwnerLocatorIndexPhase::Ready => {
                    if counts_match(&index, &owners)? {
                        return Ok(OwnerLocatorIndexProgress {
                            phase: OwnerLocatorIndexPhase::Ready,
                            visited_rows: 0,
                        });
                    }
                    state = State::restart();
                    0
                }
                OwnerLocatorIndexPhase::Building => {
                    build_chunk(&owners, &mut index, &mut state, limit)?
                }
                OwnerLocatorIndexPhase::Sweeping => {
                    sweep_chunk(&owners, &mut index, &mut state, limit)?
                }
            };
            store_state(&mut index, &state)?;
            OwnerLocatorIndexProgress {
                phase: state.phase,
                visited_rows,
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(progress)
    }

    /// Runs the build to its end, chunk by chunk, checking `cancel` between
    /// two. False when cancelled. A failed chunk, or a build that has to start
    /// over twice, is a finding; the build then waits for the next open and the
    /// uniqueness checks keep their scan.
    pub(crate) fn complete_owner_locator_index(&self, cancel: &AtomicBool) -> bool {
        let mut last = None;
        let mut restarts = 0;
        loop {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            let phase = match self.backfill_owner_locator_index(CHUNK) {
                Ok(progress) => progress.phase,
                Err(error) => {
                    self.note_table_health(
                        "physical_blob_owner_locators",
                        StoreTableState::Degraded,
                        format!("owner locator index build: {error}"),
                    );
                    return true;
                }
            };
            match phase {
                OwnerLocatorIndexPhase::Ready => return true,
                OwnerLocatorIndexPhase::Building
                    if last.is_some_and(|last| last != OwnerLocatorIndexPhase::Building) =>
                {
                    restarts += 1;
                    if restarts > 1 {
                        self.note_table_health(
                            "physical_blob_owner_locators",
                            StoreTableState::Degraded,
                            "owner locator index build did not settle".to_owned(),
                        );
                        return true;
                    }
                }
                _ => {}
            }
            last = Some(phase);
        }
    }
}

fn build_chunk(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    index: &mut IndexTable<'_>,
    state: &mut State,
    limit: usize,
) -> Result<usize, PhysicalBlobStoreError> {
    let start = state
        .after
        .as_deref()
        .map_or(Bound::Unbounded, Bound::Excluded);
    let mut rows = Vec::new();
    let mut more = false;
    for row in owners
        .range::<&[u8]>((start, Bound::Unbounded))
        .map_err(StoreError::from)?
    {
        let (key, value) = row.map_err(StoreError::from)?;
        if rows.len() == limit {
            more = true;
            break;
        }
        let (blob, locator) = decode_owner_key(key.value())?;
        let owner = decode_owner(blob, value.value())?;
        if owner_key(blob, &owner)? != key.value() {
            return Err(PhysicalBlobStoreError::InvalidRecord);
        }
        rows.push((key.value().to_vec(), index_key(&locator, blob)));
    }
    for (_, key) in &rows {
        index
            .insert(key.as_slice(), PRESENT)
            .map_err(StoreError::from)?;
    }
    let visited = rows.len();
    *state = if more {
        State {
            phase: OwnerLocatorIndexPhase::Building,
            after: rows.pop().map(|(key, _)| key),
        }
    } else {
        State {
            phase: OwnerLocatorIndexPhase::Sweeping,
            after: None,
        }
    };
    Ok(visited)
}

fn sweep_chunk(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    index: &mut IndexTable<'_>,
    state: &mut State,
    limit: usize,
) -> Result<usize, PhysicalBlobStoreError> {
    let start = state
        .after
        .as_deref()
        .map_or(Bound::Unbounded, Bound::Excluded);
    let mut keys = Vec::new();
    let mut more = false;
    for row in index
        .range::<&[u8]>((start, Bound::Unbounded))
        .map_err(StoreError::from)?
    {
        let (key, _) = row.map_err(StoreError::from)?;
        if key.value() == CONTROL {
            continue;
        }
        if keys.len() == limit {
            more = true;
            break;
        }
        keys.push(key.value().to_vec());
    }
    for key in &keys {
        if !names_owner_row(owners, key)? {
            index.remove(key.as_slice()).map_err(StoreError::from)?;
        }
    }
    let visited = keys.len();
    *state = if more {
        State {
            phase: OwnerLocatorIndexPhase::Sweeping,
            after: keys.pop(),
        }
    } else if counts_match(&*index, owners)? {
        State {
            phase: OwnerLocatorIndexPhase::Ready,
            after: None,
        }
    } else {
        State::restart()
    };
    Ok(visited)
}

/// Whether a valid owner row of another blob holds `owner`, by its index rows.
/// An index row whose owner row is gone is dropped, never trusted.
fn held_elsewhere(
    index: &mut IndexTable<'_>,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    locator: &[u8],
    owner: &PhysicalBlobOwner,
) -> Result<bool, PhysicalBlobStoreError> {
    let start = [locator, [0_u8; 32].as_slice()].concat();
    let end = [locator, [u8::MAX; 32].as_slice()].concat();
    let keys = index
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
        .map(|row| row.map(|(key, _)| key.value().to_vec()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(StoreError::from)?;
    let mut held = false;
    for key in keys {
        let source = match decode_record_key(&key[LOCATOR_BYTES..]) {
            Ok(blob) => owners
                .get(owner_key(blob, owner)?.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_owner(blob, value.value()))
                .transpose()?,
            Err(_) => None,
        };
        if source.as_ref() == Some(owner) {
            held = true;
        } else {
            index.remove(key.as_slice()).map_err(StoreError::from)?;
        }
    }
    Ok(held)
}

fn names_owner_row(
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<bool, PhysicalBlobStoreError> {
    if key.len() != INDEX_KEY_BYTES || !matches!(key[0], 1..=4) {
        return Ok(false);
    }
    let (locator, blob) = key.split_at(LOCATOR_BYTES);
    let source = [blob, locator].concat();
    Ok(owners
        .get(source.as_slice())
        .map_err(StoreError::from)?
        .is_some())
}

fn counts_match(
    index: &impl ReadableTableMetadata,
    owners: &impl ReadableTableMetadata,
) -> Result<bool, PhysicalBlobStoreError> {
    Ok(index.len().map_err(StoreError::from)?
        == owners.len().map_err(StoreError::from)?.saturating_add(1))
}

fn index_key(locator: &[u8], blob: PhysicalBlobKey) -> Vec<u8> {
    [locator, blob.as_bytes().as_slice()].concat()
}

/// A missing or unreadable progress row restarts the build: the scan covers
/// every owner row meanwhile, so nothing is lost.
fn load_state(index: &IndexTable<'_>) -> Result<State, PhysicalBlobStoreError> {
    Ok(index
        .get(CONTROL)
        .map_err(StoreError::from)?
        .and_then(|row| decode_state(row.value()))
        .unwrap_or_else(State::restart))
}
fn store_state(index: &mut IndexTable<'_>, state: &State) -> Result<(), PhysicalBlobStoreError> {
    index
        .insert(CONTROL, encode_state(state).as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}
fn encode_state(state: &State) -> Vec<u8> {
    let mut bytes = vec![
        1,
        match state.phase {
            OwnerLocatorIndexPhase::Building => 1,
            OwnerLocatorIndexPhase::Sweeping => 2,
            OwnerLocatorIndexPhase::Ready => 3,
        },
    ];
    let cursor = state.after.as_deref().unwrap_or_default();
    bytes.push(cursor.len() as u8);
    bytes.extend_from_slice(cursor);
    let digest = blake3::derive_key(CONTROL_CONTEXT, &bytes);
    bytes.extend_from_slice(&digest);
    bytes
}
fn decode_state(raw: &[u8]) -> Option<State> {
    if raw.len() < 3 + 32 {
        return None;
    }
    let (body, digest) = raw.split_at(raw.len() - 32);
    if blake3::derive_key(CONTROL_CONTEXT, body).as_slice() != digest || body[0] != 1 {
        return None;
    }
    let phase = match body[1] {
        1 => OwnerLocatorIndexPhase::Building,
        2 => OwnerLocatorIndexPhase::Sweeping,
        3 => OwnerLocatorIndexPhase::Ready,
        _ => return None,
    };
    let cursor = &body[3..];
    let valid = cursor.len() == usize::from(body[2])
        && match phase {
            OwnerLocatorIndexPhase::Ready => cursor.is_empty(),
            _ => cursor.is_empty() || cursor.len() == INDEX_KEY_BYTES,
        };
    valid.then(|| State {
        phase,
        after: (!cursor.is_empty()).then(|| cursor.to_vec()),
    })
}

#[cfg(test)]
mod tests;
