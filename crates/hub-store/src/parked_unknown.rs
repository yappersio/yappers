//! P-FORWARD-COMPAT D9: what this build received but could not apply, kept
//! as received until a build that understands it runs it again.
//!
//! A DM of a content type this build does not know is receipted and its
//! packet parked here in the receipt's own commit
//! (`crate::InboxRepository::receive_unknown_content_with_prepared_authority`):
//! the envelope as received, whose payload only this device's key slot opens,
//! so nothing parked is plaintext at rest. Each row names the
//! [`hub_core::FORMAT_LEVEL`] it was parked at. Once a build with a higher
//! level starts, it reads the rows parked below its level once
//! ([`Store::parked_unknown_below`]), applies the ones it knows now and
//! raises the rest to its level ([`Store::settle_parked_unknown`]); a marker
//! row remembers the level the table was last settled at, so every later
//! start reads one row.
//!
//! Each peer keeps at most [`MAX_PARKED_UNKNOWN_PER_PEER`] rows; parking one
//! more drops that peer's oldest.

use hub_core::ids::AccountId;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, StoreResult, schema};

/// The most rows one peer keeps parked; over it, its oldest go.
pub const MAX_PARKED_UNKNOWN_PER_PEER: usize = 1_000;

const MAX_PARKED_PREPARED_ATTEMPTS: usize = 8;

/// The key of the row that holds the level the table was last settled at.
const MARKER_KEY: [u8; 1] = [0];

/// `category ++ peer ++ parked_at_ms (big-endian) ++ item`.
const KEY_BYTES: usize = 1 + 32 + 8 + 32;
/// A peer's rows share `category ++ peer`.
const PREFIX_BYTES: usize = 1 + 32;

/// What a parked row holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParkedUnknownCategory {
    /// A DM packet whose content type or schema version this build does not
    /// know: its envelope as received.
    DirectMessageContent,
    /// Device-sealed exact sibling DM-history entry.
    DirectMessageHistory,
}

impl ParkedUnknownCategory {
    const fn code(self) -> u8 {
        match self {
            Self::DirectMessageContent => 1,
            Self::DirectMessageHistory => 2,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::DirectMessageContent),
            2 => Some(Self::DirectMessageHistory),
            _ => None,
        }
    }
}

/// Where a parked row sits: its category, the peer it came from, when it was
/// parked and the item it is (a DM's packet id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParkedUnknownKey {
    pub category: ParkedUnknownCategory,
    pub peer: AccountId,
    pub parked_at_ms: u64,
    pub item: [u8; 32],
}

impl ParkedUnknownKey {
    pub(crate) fn encode(&self) -> [u8; KEY_BYTES] {
        let mut key = [0_u8; KEY_BYTES];
        key[..PREFIX_BYTES].copy_from_slice(&prefix(self.category, self.peer));
        key[PREFIX_BYTES..PREFIX_BYTES + 8].copy_from_slice(&self.parked_at_ms.to_be_bytes());
        key[PREFIX_BYTES + 8..].copy_from_slice(&self.item);
        key
    }

    fn decode(bytes: &[u8]) -> StoreResult<Self> {
        let corrupt = || StoreError::Corrupt("parked unknown key is malformed");
        if bytes.len() != KEY_BYTES {
            return Err(corrupt());
        }
        let category = ParkedUnknownCategory::from_code(bytes[0]).ok_or_else(corrupt)?;
        let peer: [u8; 32] = bytes[1..PREFIX_BYTES].try_into().map_err(|_| corrupt())?;
        let parked_at: [u8; 8] = bytes[PREFIX_BYTES..PREFIX_BYTES + 8]
            .try_into()
            .map_err(|_| corrupt())?;
        let item: [u8; 32] = bytes[PREFIX_BYTES + 8..]
            .try_into()
            .map_err(|_| corrupt())?;
        Ok(Self {
            category,
            peer: AccountId::from_bytes(peer),
            parked_at_ms: u64::from_be_bytes(parked_at),
            item,
        })
    }
}

/// One parked row: where it sits, the format level it was parked at, and
/// its bytes as received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParkedUnknown {
    pub key: ParkedUnknownKey,
    pub format_level: u32,
    pub bytes: Vec<u8>,
}

fn prefix(category: ParkedUnknownCategory, peer: AccountId) -> [u8; PREFIX_BYTES] {
    let mut prefix = [0_u8; PREFIX_BYTES];
    prefix[0] = category.code();
    prefix[1..].copy_from_slice(peer.as_bytes());
    prefix
}

/// `prefix`'s first and last possible keys.
fn prefix_range(prefix: [u8; PREFIX_BYTES]) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    let mut start = [0_u8; KEY_BYTES];
    let mut end = [u8::MAX; KEY_BYTES];
    start[..PREFIX_BYTES].copy_from_slice(&prefix);
    end[..PREFIX_BYTES].copy_from_slice(&prefix);
    (start, end)
}

pub(crate) fn encode_value(format_level: u32, bytes: &[u8]) -> Vec<u8> {
    let mut value = Vec::with_capacity(4 + bytes.len());
    value.extend_from_slice(&format_level.to_be_bytes());
    value.extend_from_slice(bytes);
    value
}

/// A row's level and bytes; `None` for a value too short to hold a level,
/// which [`Store::settle_parked_unknown`] drops.
fn decode_value(value: &[u8]) -> Option<(u32, Vec<u8>)> {
    let level: [u8; 4] = value.get(..4)?.try_into().ok()?;
    Some((u32::from_be_bytes(level), value[4..].to_vec()))
}

/// Parks `row` in `write`, dropping its peer's oldest rows over
/// [`MAX_PARKED_UNKNOWN_PER_PEER`]. Parking a row again replaces it.
pub(crate) fn park_in_write(
    write: &redb::WriteTransaction,
    row: &ParkedUnknown,
) -> StoreResult<()> {
    let mut table = write.open_table(schema::PARKED_UNKNOWN)?;
    table.insert(
        row.key.encode().as_slice(),
        encode_value(row.format_level, &row.bytes).as_slice(),
    )?;
    let (start, end) = prefix_range(prefix(row.key.category, row.key.peer));
    let mut held = Vec::new();
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = entry?;
        held.push(key.value().to_vec());
    }
    let over = held.len().saturating_sub(MAX_PARKED_UNKNOWN_PER_PEER);
    for key in held.into_iter().take(over) {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

impl Store {
    /// Every row `peer` has parked under `category`, oldest first: at most
    /// [`MAX_PARKED_UNKNOWN_PER_PEER`].
    pub fn parked_unknown(
        &self,
        category: ParkedUnknownCategory,
        peer: AccountId,
    ) -> StoreResult<Vec<ParkedUnknown>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PARKED_UNKNOWN)?;
        let (start, end) = prefix_range(prefix(category, peer));
        let mut rows = Vec::new();
        for entry in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            let key = ParkedUnknownKey::decode(key.value())?;
            if let Some((format_level, bytes)) = decode_value(value.value()) {
                rows.push(ParkedUnknown {
                    key,
                    format_level,
                    bytes,
                });
            }
        }
        Ok(rows)
    }

    /// Every row parked below `format_level`, for a build of that level to
    /// run again once and then [`Self::settle_parked_unknown`] (see the
    /// module doc); `None`, reading one row, when the table was settled at
    /// that level or above.
    pub fn parked_unknown_below(
        &self,
        format_level: u32,
    ) -> StoreResult<Option<Vec<ParkedUnknown>>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PARKED_UNKNOWN)?;
        let settled = table
            .get(MARKER_KEY.as_slice())?
            .and_then(|value| decode_value(value.value()))
            .map(|(level, _)| level);
        if settled.is_some_and(|level| level >= format_level) {
            return Ok(None);
        }
        let mut rows = Vec::new();
        for entry in table.iter()? {
            let (key, value) = entry?;
            if key.value() == MARKER_KEY.as_slice() {
                continue;
            }
            let Ok(key) = ParkedUnknownKey::decode(key.value()) else {
                continue;
            };
            if key.category == ParkedUnknownCategory::DirectMessageContent
                && let Some((level, bytes)) = decode_value(value.value())
                && level < format_level
            {
                rows.push(ParkedUnknown {
                    key,
                    format_level: level,
                    bytes,
                });
            }
        }
        Ok(Some(rows))
    }

    /// Ends a run of [`Self::parked_unknown_below`]'s rows at `format_level`:
    /// the rows it applied are gone, every row still below the level is
    /// raised to it, a row that does not decode goes, and the table is
    /// marked settled at the level, in one commit.
    pub fn settle_parked_unknown(&self, format_level: u32) -> StoreResult<()> {
        let write = self.database().begin_write()?;
        {
            let mut table = write.open_table(schema::PARKED_UNKNOWN)?;
            let mut raise = Vec::new();
            let mut undecodable = Vec::new();
            for entry in table.iter()? {
                let (key, value) = entry?;
                if key.value() == MARKER_KEY.as_slice() {
                    continue;
                }
                if key.value().first() == Some(&2) {
                    continue;
                }
                let decoded = ParkedUnknownKey::decode(key.value())
                    .ok()
                    .and(decode_value(value.value()));
                match decoded {
                    Some((level, bytes)) if level < format_level => {
                        raise.push((key.value().to_vec(), bytes));
                    }
                    Some(_) => {}
                    None => undecodable.push(key.value().to_vec()),
                }
            }
            for (key, bytes) in raise {
                table.insert(
                    key.as_slice(),
                    encode_value(format_level, &bytes).as_slice(),
                )?;
            }
            for key in undecodable {
                table.remove(key.as_slice())?;
            }
            table.insert(MARKER_KEY.as_slice(), format_level.to_be_bytes().as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Removes the parked row at `key`: this build applied it, or it has no
    /// effect to apply any more.
    pub fn remove_parked_unknown(&self, key: &ParkedUnknownKey) -> StoreResult<()> {
        let write = self.database().begin_write()?;
        write
            .open_table(schema::PARKED_UNKNOWN)?
            .remove(key.encode().as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// Archives `plaintext`, the opened payload of the parked DM `envelope`
    /// whose content this build archives, as an incoming message admitted at
    /// `admitted_at_ms` -- or applies it as the edit or delete of one -- and
    /// removes its parked row at `key`, in one commit.
    pub fn archive_parked_message(
        &self,
        key: &ParkedUnknownKey,
        device: &hub_crypto::DeviceKeyBundle,
        envelope: &hub_core::packet::PacketEnvelope,
        plaintext: &[u8],
        admitted_at_ms: u64,
        entropy: &mut impl hub_crypto::EntropySource,
    ) -> Result<(), crate::MessageArchiveStoreError> {
        for attempt in 0..MAX_PARKED_PREPARED_ATTEMPTS {
            let prepared = crate::message_archive::prepare_direct_message(
                self,
                device,
                envelope.to_account,
                hub_crypto::LocalMessageDirection::Incoming,
                envelope,
                plaintext,
                admitted_at_ms,
                entropy,
            )?;
            #[cfg(test)]
            run_parked_prepare_hook(self);
            let write = self.database().begin_write().map_err(StoreError::from)?;
            match crate::message_archive::apply_prepared_direct_message_in_write(&write, &prepared)
            {
                Err(crate::MessageArchiveStoreError::PreparedStateChanged)
                    if attempt + 1 < MAX_PARKED_PREPARED_ATTEMPTS =>
                {
                    drop(write);
                    continue;
                }
                result => {
                    result?;
                }
            }
            write
                .open_table(schema::PARKED_UNKNOWN)
                .map_err(StoreError::from)?
                .remove(key.encode().as_slice())
                .map_err(StoreError::from)?;
            write.commit().map_err(StoreError::from)?;
            return Ok(());
        }
        Err(crate::MessageArchiveStoreError::PreparedStateChanged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(peer: u8, parked_at_ms: u64, item: u8, level: u32) -> ParkedUnknown {
        ParkedUnknown {
            key: ParkedUnknownKey {
                category: ParkedUnknownCategory::DirectMessageContent,
                peer: AccountId::from_bytes([peer; 32]),
                parked_at_ms,
                item: [item; 32],
            },
            format_level: level,
            bytes: vec![item; 3],
        }
    }

    fn park(store: &Store, row: &ParkedUnknown) {
        let write = store.database().begin_write().unwrap();
        park_in_write(&write, row).unwrap();
        write.commit().unwrap();
    }

    #[test]
    fn a_peer_keeps_its_newest_parked_rows_up_to_the_cap() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let cap = u64::try_from(MAX_PARKED_UNKNOWN_PER_PEER).unwrap();
        let write = store.database().begin_write().unwrap();
        for at in 1..=cap + 2 {
            let mut parked = row(1, at, 0, 1);
            parked.key.item[..8].copy_from_slice(&at.to_be_bytes());
            park_in_write(&write, &parked).unwrap();
        }
        write.commit().unwrap();
        park(&store, &row(2, 5, 9, 1));

        let rows = store
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                AccountId::from_bytes([1; 32]),
            )
            .unwrap();
        assert_eq!(rows.len(), MAX_PARKED_UNKNOWN_PER_PEER);
        assert_eq!(rows[0].key.parked_at_ms, 3, "the two oldest went");
        assert_eq!(rows.last().unwrap().key.parked_at_ms, cap + 2);
        let other = store
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                AccountId::from_bytes([2; 32]),
            )
            .unwrap();
        assert_eq!(other, vec![row(2, 5, 9, 1)], "another peer's rows stay");
    }

    /// D9: rows parked below a level run again once at that level; the
    /// marker makes every later start read nothing.
    #[test]
    fn a_parked_row_runs_again_once_when_the_format_level_rises() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let applied = row(1, 10, 1, 1);
        let kept = row(1, 20, 2, 1);
        let current = row(1, 30, 3, 2);
        for parked in [&applied, &kept, &current] {
            park(&store, parked);
        }

        assert_eq!(store.parked_unknown_below(1).unwrap(), Some(Vec::new()));
        let due = store.parked_unknown_below(2).unwrap();
        assert_eq!(due, Some(vec![applied.clone(), kept.clone()]));
        store.remove_parked_unknown(&applied.key).unwrap();
        store.settle_parked_unknown(2).unwrap();

        assert_eq!(store.parked_unknown_below(2).unwrap(), None, "once");
        let rows = store
            .parked_unknown(
                ParkedUnknownCategory::DirectMessageContent,
                AccountId::from_bytes([1; 32]),
            )
            .unwrap();
        let raised = ParkedUnknown {
            format_level: 2,
            ..kept
        };
        assert_eq!(rows, vec![raised, current]);
        assert_eq!(
            store.parked_unknown_below(3).unwrap().map(|due| due.len()),
            Some(2)
        );
    }

    /// Schema 92 adds the table empty and keeps every other row.
    #[test]
    fn schema_91_store_gains_an_empty_parked_table() {
        let temp = tempfile::tempdir().unwrap();
        let other_key = [7_u8; 8];
        {
            Store::open(Some(temp.path())).unwrap();
        }
        let database = redb::Database::open(temp.path().join("hub.redb")).unwrap();
        let write = database.begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 91);
        write
            .open_table(schema::ROOM_SCOPED_READ_MARKERS)
            .unwrap()
            .insert(other_key.as_slice(), [3_u8; 4].as_slice())
            .unwrap();
        write.commit().unwrap();
        drop(database);

        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            crate::CURRENT_SCHEMA_VERSION
        );
        assert_eq!(store.parked_unknown_below(1).unwrap(), Some(Vec::new()));
        let read = store.database().begin_read().unwrap();
        assert!(
            read.open_table(schema::ROOM_SCOPED_READ_MARKERS)
                .unwrap()
                .get(other_key.as_slice())
                .unwrap()
                .is_some()
        );
    }
}

#[cfg(test)]
thread_local! {
    static PARKED_PREPARE_HOOK:std::cell::RefCell<Option<Box<dyn FnMut(&Store)>>> = std::cell::RefCell::new(None);
}
#[cfg(test)]
pub(crate) struct ParkedPrepareHookGuard;
#[cfg(test)]
impl Drop for ParkedPrepareHookGuard {
    fn drop(&mut self) {
        PARKED_PREPARE_HOOK.with(|hook| hook.borrow_mut().take());
    }
}
#[cfg(test)]
pub(crate) fn set_parked_prepare_hook(hook: Box<dyn FnMut(&Store)>) -> ParkedPrepareHookGuard {
    PARKED_PREPARE_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    ParkedPrepareHookGuard
}
#[cfg(test)]
fn run_parked_prepare_hook(store: &Store) {
    PARKED_PREPARE_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(store);
        }
    });
}
