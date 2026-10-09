//! Schema110 derived locator reverse index. It is NOT custody or authority.
//! Startup initializes only empty control metadata. Bounded explicit chunks
//! clear/rebuild from authoritative OWNERS; incomplete/invalid index uses the
//! original global uniqueness path. No Mirror producer is activated here.
use super::{OWNERS, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobStoreError, codec::*};
use crate::{Store, StoreError, schema};
use redb::{ReadableTable, ReadableTableMetadata};
use std::ops::Bound;

const CONTROL: &[u8] = b"control";
const FILTER_PAGES: u8 = 16;
const FILTER_PAGE_BYTES: usize = 512;
const MAX_ROW: usize = FILTER_PAGE_BYTES + 33;
const CHUNK: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerLocatorIndexPhase {
    Clearing,
    Building,
    Ready,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerLocatorIndexProgress {
    pub phase: OwnerLocatorIndexPhase,
    pub visited_rows: usize,
}
struct State {
    phase: OwnerLocatorIndexPhase,
    after: Option<Vec<u8>>,
}
struct Entry {
    blob: PhysicalBlobKey,
    owner_digest: [u8; 32],
}

pub(crate) fn initialize_in_write(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let mut index = write.open_table(schema::PHYSICAL_OWNER_LOCATORS)?;
    if index.len()? != 0 {
        return Err(StoreError::Corrupt(
            "owner locator migration requires empty index",
        ));
    }
    index.insert(
        CONTROL,
        encode_state(State {
            phase: OwnerLocatorIndexPhase::Building,
            after: None,
        })
        .as_slice(),
    )?;
    reset_filter(&mut index)
        .map_err(|_| StoreError::Corrupt("owner locator filter initialization failed"))?;
    Ok(())
}

/// None means FALLBACK, never vacant. Ready requires matching cardinality.
/// Positive mappings are checked against exact authoritative owner bytes.
pub(crate) fn check_unique_in_write(
    write: &redb::WriteTransaction,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<bool, PhysicalBlobStoreError> {
    let mut index = write
        .open_table(schema::PHYSICAL_OWNER_LOCATORS)
        .map_err(StoreError::from)?;
    if !ready(&index, owners)? {
        return Ok(false);
    }
    let locator = owner_locator(owner)?;
    let found = index
        .get(locator.as_slice())
        .map_err(StoreError::from)?
        .map(|row| decode_entry(&locator, row.value()));
    let Some(entry) = found else {
        // A possibly-present member whose mapping vanished is NOT vacant.
        // This guards equal-cardinality reverse-key relocation/corruption.
        return match filter_maybe_contains(&index, &locator)? {
            Some(false) => Ok(true),
            Some(true) => Ok(false),
            None => {
                invalidate(&mut index)?;
                Ok(false)
            }
        };
    };
    let Some(entry) = entry.ok() else {
        invalidate(&mut index)?;
        return Ok(false);
    };
    let key = owner_key(entry.blob, owner)?;
    let source = owners.get(key.as_slice()).map_err(StoreError::from)?;
    let valid = source.as_ref().is_some_and(|value| {
        decode_owner(entry.blob, value.value()).is_ok_and(|known| known == *owner)
            && *blake3::hash(value.value()).as_bytes() == entry.owner_digest
    });
    if !valid {
        invalidate(&mut index)?;
        return Ok(false);
    }
    if entry.blob != blob {
        return Err(PhysicalBlobStoreError::OwnerConflict);
    }
    // Caller checked exact forward duplicate before this path; an indexed exact
    // duplicate here indicates conflicting evidence, not a new owner.
    Err(PhysicalBlobStoreError::OwnerConflict)
}

/// Called AFTER forward insertion in the SAME transaction, including duplicate
/// refreshes. This does not upgrade readiness or bypass legacy uniqueness.
pub(crate) fn inserted_in_write(
    write: &redb::WriteTransaction,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
    let key = owner_key(blob, owner)?;
    let value = owners
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(PhysicalBlobStoreError::InvalidRecord)?;
    let encoded = encode_entry(
        &owner_locator(owner)?,
        Entry {
            blob,
            owner_digest: *blake3::hash(value.value()).as_bytes(),
        },
    );
    let mut index = write
        .open_table(schema::PHYSICAL_OWNER_LOCATORS)
        .map_err(StoreError::from)?;
    ensure_state(&mut index)?;
    let locator = owner_locator(owner)?;
    set_filter_bits(&mut index, &locator)?;
    index
        .insert(locator.as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

/// Budget eviction and normal removal call this in their forward writer.
pub(crate) fn removed_in_write(
    write: &redb::WriteTransaction,
    blob: PhysicalBlobKey,
    owner: &PhysicalBlobOwner,
) -> Result<(), PhysicalBlobStoreError> {
    let locator = owner_locator(owner)?;
    let mut index = write
        .open_table(schema::PHYSICAL_OWNER_LOCATORS)
        .map_err(StoreError::from)?;
    ensure_state(&mut index)?;
    let existing = index
        .get(locator.as_slice())
        .map_err(StoreError::from)?
        .map(|row| decode_entry(&locator, row.value()));
    if existing.is_some_and(|entry| entry.is_err() || entry.is_ok_and(|entry| entry.blob != blob)) {
        invalidate(&mut index)?;
    }
    index.remove(locator.as_slice()).map_err(StoreError::from)?;
    Ok(())
}

impl Store {
    /// Explicit background work, never startup/admission. No unbounded cleanup:
    /// at most256 rows are processed, plus one lookahead and17 fixed metadata rows.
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
        let (phase, visited) = {
            let owners = write.open_table(OWNERS).map_err(StoreError::from)?;
            let mut index = write
                .open_table(schema::PHYSICAL_OWNER_LOCATORS)
                .map_err(StoreError::from)?;
            let mut state = ensure_state(&mut index)?;
            if state.phase != OwnerLocatorIndexPhase::Clearing {
                let mut pages_valid = true;
                for page in 0..FILTER_PAGES {
                    pages_valid &= filter_page(&index, page)?.is_some();
                }
                if !pages_valid {
                    invalidate(&mut index)?;
                    state = State {
                        phase: OwnerLocatorIndexPhase::Clearing,
                        after: None,
                    };
                }
            }
            if state.phase == OwnerLocatorIndexPhase::Ready {
                if ready(&index, &owners)? {
                    return Ok(OwnerLocatorIndexProgress {
                        phase: state.phase,
                        visited_rows: 0,
                    });
                }
                invalidate(&mut index)?;
                state = State {
                    phase: OwnerLocatorIndexPhase::Clearing,
                    after: None,
                };
            }
            let mut visited = 0;
            match state.phase {
                OwnerLocatorIndexPhase::Clearing => {
                    let start = state
                        .after
                        .as_deref()
                        .map_or(Bound::Unbounded, Bound::Excluded);
                    let mut keys = Vec::new();
                    let mut more = false;
                    for entry in index
                        .range::<&[u8]>((start, Bound::<&[u8]>::Unbounded))
                        .map_err(StoreError::from)?
                    {
                        let (key, _) = entry.map_err(StoreError::from)?;
                        if key.value() == CONTROL || is_filter_key(key.value()) {
                            continue;
                        }
                        if keys.len() == limit {
                            more = true;
                            break;
                        }
                        if key.value().len() > 65 {
                            return Err(PhysicalBlobStoreError::InvalidRecord);
                        }
                        keys.push(key.value().to_vec());
                    }
                    visited = keys.len();
                    for key in keys {
                        state.after = Some(key.clone());
                        index.remove(key.as_slice()).map_err(StoreError::from)?;
                    }
                    if !more {
                        reset_filter(&mut index)?;
                        state = State {
                            phase: OwnerLocatorIndexPhase::Building,
                            after: None,
                        };
                    }
                }
                OwnerLocatorIndexPhase::Building => {
                    let start = state
                        .after
                        .as_deref()
                        .map_or(Bound::Unbounded, Bound::Excluded);
                    let mut more = false;
                    for entry in owners
                        .range::<&[u8]>((start, Bound::<&[u8]>::Unbounded))
                        .map_err(StoreError::from)?
                    {
                        let (key, value) = entry.map_err(StoreError::from)?;
                        if visited == limit {
                            more = true;
                            break;
                        }
                        let (blob, locator) = decode_owner_key(key.value())?;
                        let owner = decode_owner(blob, value.value())?;
                        if owner_key(blob, &owner)? != key.value() {
                            return Err(PhysicalBlobStoreError::InvalidRecord);
                        }
                        if let Some(raw) =
                            index.get(locator.as_slice()).map_err(StoreError::from)?
                        {
                            let old = decode_entry(&locator, raw.value())?;
                            if old.blob != blob {
                                return Err(PhysicalBlobStoreError::OwnerConflict);
                            }
                        }
                        set_filter_bits(&mut index, &locator)?;
                        index
                            .insert(
                                locator.as_slice(),
                                encode_entry(
                                    &locator,
                                    Entry {
                                        blob,
                                        owner_digest: *blake3::hash(value.value()).as_bytes(),
                                    },
                                )
                                .as_slice(),
                            )
                            .map_err(StoreError::from)?;
                        state.after = Some(key.value().to_vec());
                        visited += 1;
                    }
                    if !more {
                        if index.len().map_err(StoreError::from)?
                            != owners
                                .len()
                                .map_err(StoreError::from)?
                                .saturating_add(1 + u64::from(FILTER_PAGES))
                        {
                            invalidate(&mut index)?;
                            state = State {
                                phase: OwnerLocatorIndexPhase::Clearing,
                                after: None,
                            };
                        } else {
                            state = State {
                                phase: OwnerLocatorIndexPhase::Ready,
                                after: None,
                            };
                        }
                    }
                }
                OwnerLocatorIndexPhase::Ready => unreachable!(),
            }
            let phase = state.phase;
            index
                .insert(CONTROL, encode_state(state).as_slice())
                .map_err(StoreError::from)?;
            (phase, visited)
        };
        write.commit().map_err(StoreError::from)?;
        Ok(OwnerLocatorIndexProgress {
            phase,
            visited_rows: visited,
        })
    }
}

fn ready(
    index: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owners: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<bool, PhysicalBlobStoreError> {
    let state = index
        .get(CONTROL)
        .map_err(StoreError::from)?
        .and_then(|row| decode_state(row.value()).ok());
    Ok(
        state.is_some_and(|state| state.phase == OwnerLocatorIndexPhase::Ready)
            && index.len().map_err(StoreError::from)?
                == owners
                    .len()
                    .map_err(StoreError::from)?
                    .saturating_add(1 + u64::from(FILTER_PAGES)),
    )
}
fn ensure_state(
    index: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<State, PhysicalBlobStoreError> {
    let state = index
        .get(CONTROL)
        .map_err(StoreError::from)?
        .and_then(|row| decode_state(row.value()).ok());
    if let Some(state) = state {
        return Ok(state);
    }
    invalidate(index)?;
    Ok(State {
        phase: OwnerLocatorIndexPhase::Clearing,
        after: None,
    })
}
fn invalidate(
    index: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<(), PhysicalBlobStoreError> {
    index
        .insert(
            CONTROL,
            encode_state(State {
                phase: OwnerLocatorIndexPhase::Clearing,
                after: None,
            })
            .as_slice(),
        )
        .map_err(StoreError::from)?;
    Ok(())
}
// Fixed512-byte pages. Adds touch at most four pages; removals never clear.
// False positives (including saturation) mean extra fallback, never false absence.
fn filter_key(page: u8) -> [u8; 8] {
    let mut key = *b"filter-0";
    key[7] = page;
    key
}
fn is_filter_key(key: &[u8]) -> bool {
    key.len() == 8 && &key[..7] == b"filter-" && key[7] < FILTER_PAGES
}
fn filter_positions(locator: &[u8]) -> [(u8, usize, u8); 4] {
    let digest = blake3::derive_key("hub.physical-owner-locator-membership.v1", locator);
    std::array::from_fn(|n| {
        let bit = usize::from(u16::from_be_bytes([digest[n * 2], digest[n * 2 + 1]]));
        (
            (bit / (FILTER_PAGE_BYTES * 8)) as u8,
            (bit / 8) % FILTER_PAGE_BYTES,
            1u8 << (bit % 8),
        )
    })
}
fn filter_page(
    index: &impl ReadableTable<&'static [u8], &'static [u8]>,
    page: u8,
) -> Result<Option<[u8; FILTER_PAGE_BYTES]>, PhysicalBlobStoreError> {
    let key = filter_key(page);
    let raw = index.get(key.as_slice()).map_err(StoreError::from)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let Ok(b) = body(&key, raw.value()) else {
        return Ok(None);
    };
    if b.len() != FILTER_PAGE_BYTES + 1 || b[0] != 1 {
        return Ok(None);
    }
    Ok(b[1..].try_into().ok())
}
fn store_page(
    index: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    page: u8,
    bits: &[u8; FILTER_PAGE_BYTES],
) -> Result<(), PhysicalBlobStoreError> {
    let key = filter_key(page);
    let mut bytes = vec![1];
    bytes.extend_from_slice(bits);
    index
        .insert(key.as_slice(), seal(&key, bytes).as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}
fn reset_filter(
    index: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
) -> Result<(), PhysicalBlobStoreError> {
    for page in 0..FILTER_PAGES {
        store_page(index, page, &[0; FILTER_PAGE_BYTES])?;
    }
    Ok(())
}
fn set_filter_bits(
    index: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    locator: &[u8],
) -> Result<(), PhysicalBlobStoreError> {
    let mut pages = std::collections::BTreeMap::<u8, [u8; FILTER_PAGE_BYTES]>::new();
    for (page, byte, mask) in filter_positions(locator) {
        if !pages.contains_key(&page) {
            let bits = match filter_page(index, page)? {
                Some(bits) => bits,
                None => {
                    invalidate(index)?;
                    [0; FILTER_PAGE_BYTES]
                }
            };
            pages.insert(page, bits);
        }
        pages.get_mut(&page).expect("page inserted")[byte] |= mask;
    }
    for (page, bits) in pages {
        store_page(index, page, &bits)?;
    }
    Ok(())
}
fn filter_maybe_contains(
    index: &impl ReadableTable<&'static [u8], &'static [u8]>,
    locator: &[u8],
) -> Result<Option<bool>, PhysicalBlobStoreError> {
    let mut possible = true;
    // Validate ALL required pages before returning even one definite negative.
    for (page, byte, mask) in filter_positions(locator) {
        let Some(bits) = filter_page(index, page)? else {
            return Ok(None);
        };
        possible &= bits[byte] & mask != 0;
    }
    Ok(Some(possible))
}

fn checksum(key: &[u8], body: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new_derive_key("hub.physical-owner-locator-index.v1");
    hash.update(key);
    hash.update(body);
    *hash.finalize().as_bytes()
}
fn seal(key: &[u8], mut body: Vec<u8>) -> Vec<u8> {
    body.extend_from_slice(&checksum(key, &body));
    body
}
fn body<'a>(key: &[u8], raw: &'a [u8]) -> Result<&'a [u8], PhysicalBlobStoreError> {
    if !(33..=MAX_ROW).contains(&raw.len()) {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let (body, digest) = raw.split_at(raw.len() - 32);
    if checksum(key, body).as_slice() != digest {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(body)
}
fn encode_state(state: State) -> Vec<u8> {
    let mut bytes = vec![
        1,
        match state.phase {
            OwnerLocatorIndexPhase::Clearing => 1,
            OwnerLocatorIndexPhase::Building => 2,
            OwnerLocatorIndexPhase::Ready => 3,
        },
    ];
    match state.after {
        None => bytes.push(0),
        Some(cursor) => {
            bytes.push(cursor.len() as u8);
            bytes.extend(cursor);
        }
    }
    seal(CONTROL, bytes)
}
fn decode_state(raw: &[u8]) -> Result<State, PhysicalBlobStoreError> {
    let b = body(CONTROL, raw)?;
    if b.len() < 3 || b[0] != 1 || b[2] > 65 || b.len() != 3 + usize::from(b[2]) {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let phase = match b[1] {
        1 => OwnerLocatorIndexPhase::Clearing,
        2 => OwnerLocatorIndexPhase::Building,
        3 => OwnerLocatorIndexPhase::Ready,
        _ => return Err(PhysicalBlobStoreError::InvalidRecord),
    };
    if phase == OwnerLocatorIndexPhase::Ready && b[2] != 0 {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    Ok(State {
        phase,
        after: (b[2] != 0).then(|| b[3..].to_vec()),
    })
}
fn encode_entry(locator: &[u8], entry: Entry) -> Vec<u8> {
    let mut b = vec![1];
    b.extend_from_slice(entry.blob.as_bytes());
    b.extend_from_slice(&entry.owner_digest);
    seal(locator, b)
}
fn decode_entry(locator: &[u8], raw: &[u8]) -> Result<Entry, PhysicalBlobStoreError> {
    let b = body(locator, raw)?;
    if locator.len() != 33 || !matches!(locator[0], 1..=4) || b.len() != 65 || b[0] != 1 {
        return Err(PhysicalBlobStoreError::InvalidRecord);
    }
    let blob = decode_record_key(&b[1..33])?;
    Ok(Entry {
        blob,
        owner_digest: b[33..]
            .try_into()
            .map_err(|_| PhysicalBlobStoreError::InvalidRecord)?,
    })
}
#[cfg(test)]
mod tests;
