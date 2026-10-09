//! Bounded CHANGE-stamped raw grant inputs, never ACL or key authority.
use super::*;
use hub_core::ids::{ChannelKeyEpochId, DeviceId, RoomOperationId, RoomScopeId};
use hub_core::room_scoped_operation::SignedRoomScopedOperation;
use redb::ReadTransaction;
use std::ops::Bound;
const PAGE: usize = 64;
const KEY_BYTES: usize = crate::KEY_GRANTS_KEY_BYTES;
const VALUE_BYTES: usize = 32 * 3 + 4 + 1;
const CAP: usize = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MirrorKeyGrantRow {
    key: [u8; KEY_BYTES],
    value: [u8; VALUE_BYTES],
}
impl MirrorKeyGrantRow {
    pub fn key(&self) -> &[u8; KEY_BYTES] {
        &self.key
    }
    pub fn value(&self) -> &[u8; VALUE_BYTES] {
        &self.value
    }
}
/// Opaque in-process cursor, tied to the exact source, epoch, device and setting.
/// Not serialized, not a proof that the prefix was completely enumerated.
#[derive(Clone, PartialEq, Eq)]
pub struct MirrorKeyGrantCursor {
    source: MirrorCustodySourceSnapshot,
    setting_epoch: u64,
    epoch: ChannelKeyEpochId,
    device: DeviceId,
    last: [u8; KEY_BYTES],
}
pub struct MirrorKeyGrantPage {
    pub rows: Vec<MirrorKeyGrantRow>,
    pub after: Option<MirrorKeyGrantCursor>,
    pub has_more: bool,
}
impl MirrorKeyGrantPage {
    pub fn evidence_bytes(&self) -> usize {
        self.rows.len() * (KEY_BYTES + VALUE_BYTES)
    }
}
fn prefix_successor(prefix: &[u8; 64]) -> Option<[u8; 64]> {
    let mut next = *prefix;
    for index in (0..64).rev() {
        if next[index] != u8::MAX {
            next[index] += 1;
            next[index + 1..].fill(0);
            return Some(next);
        }
    }
    None
}
pub(crate) fn check(
    read: &ReadTransaction,
    source: &MirrorCustodySourceSnapshot,
    setting_epoch: u64,
) -> Result<(), MirrorBookkeepingError> {
    source.check_in_read(read)?;
    let table = read
        .open_table(schema::MIRROR_ROOM_PROGRESS)
        .map_err(StoreError::from)?;
    let progress = state(&table, source.target().room_id)?;
    if progress.epoch != setting_epoch || !progress.enabled || progress.complete {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    Ok(())
}
impl Store {
    /// Bounded metadata lookup for the off-owner proof reader.
    pub fn mirror_index_get_bounded(
        &self,
        source: &MirrorCustodySourceSnapshot,
        setting: u64,
        table: crate::RoomScopedIndexTable,
        key: &[u8],
        budget: usize,
    ) -> Result<Option<Vec<u8>>, MirrorBookkeepingError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        check(&read, source, setting)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        let Some(raw) = rows.get(key).map_err(StoreError::from)? else {
            return Ok(None);
        };
        if key.len().saturating_add(raw.value().len()) > budget.min(CAP) {
            return Err(MirrorBookkeepingError::EvidenceLimit);
        }
        Ok(Some(raw.value().to_vec()))
    }
    pub fn mirror_index_range_bounded(
        &self,
        source: &MirrorCustodySourceSnapshot,
        setting: u64,
        table: crate::RoomScopedIndexTable,
        start: &[u8],
        end: &[u8],
        limit: usize,
        budget: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>, MirrorBookkeepingError> {
        if limit == 0 || start > end {
            return Ok(Vec::new());
        }
        let read = self.database().begin_read().map_err(StoreError::from)?;
        check(&read, source, setting)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        let mut result = Vec::new();
        let mut used = 0usize;
        for item in rows
            .range::<&[u8]>(start..=end)
            .map_err(StoreError::from)?
            .take(limit)
        {
            let (key, value) = item.map_err(StoreError::from)?;
            used = used
                .checked_add(key.value().len())
                .and_then(|n| n.checked_add(value.value().len()))
                .filter(|n| *n <= budget.min(CAP))
                .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
            result.push((key.value().to_vec(), value.value().to_vec()));
        }
        Ok(result)
    }
    /// At most64 fixed-width rows +one lookahead; validates before copying.
    /// Width/cursor/budget failures never masquerade as an exhausted prefix.
    pub fn mirror_key_grant_page(
        &self,
        source: &MirrorCustodySourceSnapshot,
        setting_epoch: u64,
        epoch: ChannelKeyEpochId,
        device: DeviceId,
        after: Option<&MirrorKeyGrantCursor>,
        byte_budget: usize,
    ) -> Result<MirrorKeyGrantPage, MirrorBookkeepingError> {
        if after.is_some_and(|cursor| {
            cursor.source != *source
                || cursor.setting_epoch != setting_epoch
                || cursor.epoch != epoch
                || cursor.device != device
        }) {
            return Err(MirrorBookkeepingError::Conflict);
        }
        let mut prefix = [0; 64];
        prefix[..32].copy_from_slice(epoch.as_bytes());
        prefix[32..].copy_from_slice(device.as_bytes());
        let upper = prefix_successor(&prefix);
        let lower = after.map_or(Bound::Included(prefix.as_slice()), |cursor| {
            Bound::Excluded(cursor.last.as_slice())
        });
        let upper_bound = upper
            .as_ref()
            .map_or(Bound::Unbounded, |next| Bound::Excluded(next.as_slice()));
        let read = self.database().begin_read().map_err(StoreError::from)?;
        check(&read, source, setting_epoch)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_KEY_GRANTS)
            .map_err(StoreError::from)?;
        let mut rows = Vec::new();
        let mut has_more = false;
        let cap = byte_budget.min(CAP);
        for item in table
            .range::<&[u8]>((lower, upper_bound))
            .map_err(StoreError::from)?
            .take(PAGE + 1)
        {
            let (key, value) = item.map_err(StoreError::from)?;
            #[cfg(test)]
            VISITS.with(|visits| visits.set(visits.get() + 1));
            if key.value().len() != KEY_BYTES
                || value.value().len() != VALUE_BYTES
                || key.value()[..64] != prefix[..]
            {
                return Err(MirrorBookkeepingError::Corrupt);
            }
            if rows.len() == PAGE {
                has_more = true;
                break;
            }
            if (rows.len() + 1) * (KEY_BYTES + VALUE_BYTES) > cap {
                return Err(MirrorBookkeepingError::EvidenceLimit);
            }
            #[cfg(test)]
            COPIED.with(|copied| copied.set(copied.get() + 1));
            rows.push(MirrorKeyGrantRow {
                key: key
                    .value()
                    .try_into()
                    .map_err(|_| MirrorBookkeepingError::Corrupt)?,
                value: value
                    .value()
                    .try_into()
                    .map_err(|_| MirrorBookkeepingError::Corrupt)?,
            });
        }
        let after = rows.last().map(|last| MirrorKeyGrantCursor {
            source: source.clone(),
            setting_epoch,
            epoch,
            device,
            last: last.key,
        });
        Ok(MirrorKeyGrantPage {
            rows,
            after,
            has_more,
        })
    }

    /// Exact original canonical seal point read, capped BEFORE decoding/copying.
    /// Immutable signed rows retain Store's existing insertion trust contract.
    pub fn mirror_key_grant_source_operation(
        &self,
        source: &MirrorCustodySourceSnapshot,
        setting_epoch: u64,
        scope: RoomScopeId,
        operation: RoomOperationId,
        byte_budget: usize,
    ) -> Result<Option<(SignedRoomScopedOperation, usize)>, MirrorBookkeepingError> {
        let mut key = [0; 64];
        key[..32].copy_from_slice(scope.as_bytes());
        key[32..].copy_from_slice(operation.as_bytes());
        let read = self.database().begin_read().map_err(StoreError::from)?;
        check(&read, source, setting_epoch)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(None);
        };
        let bytes = raw.value().len();
        if bytes > byte_budget.min(CAP) {
            return Err(MirrorBookkeepingError::EvidenceLimit);
        }
        let operation =
            crate::room_scoped_durable::decode_operation_row(raw.value(), scope, operation)?;
        if operation.unsigned.id_body.scope.room_id != source.target().room_id {
            return Err(MirrorBookkeepingError::Corrupt);
        }
        Ok(Some((operation, bytes)))
    }
    pub fn mirror_grant_source_is_current(
        &self,
        source: &MirrorCustodySourceSnapshot,
        setting_epoch: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        check(&read, source, setting_epoch)
    }
}
#[cfg(test)]
thread_local! { static VISITS:std::cell::Cell<usize>=const { std::cell::Cell::new(0) };
static COPIED:std::cell::Cell<usize>=const { std::cell::Cell::new(0) }; }
#[cfg(test)]
fn take_visits() -> usize {
    VISITS.with(|visits| visits.replace(0))
}
#[cfg(test)]
fn take_copied() -> usize {
    COPIED.with(|copied| copied.replace(0))
}
#[cfg(test)]
mod tests;
