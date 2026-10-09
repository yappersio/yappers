//! Final same-writer Mirror custody guards; no producer or read authority.
//!
//! Capture before ACL/origin/local-byte validation, then prove against exactly
//! these captured inputs outside the writer. Recapture equality detects races
//! during proof construction. The final writer compares the sealed snapshot
//! again. ALL account-authority inputs used by the ACL proof must be declared;
//! this API does not discover them or turn raw rows into an accepted proof.
//! Current local device/membership/history/ref/origin checks remain App-owned.
//! Known-room index writes advance that room's fence; unknown or mixed writers
//! advance a global unknown fence. Both are captured. This remains an inactive
//! foundation: actor/store proof parity is required before producer activation.
//! No network GET or new byte ownership occurs here: promotion requires an
//! existing exact Copy/Mirror/own-upload ledger owner and physical revision.
use super::*;
use crate::{
    PhysicalBlobOwner, PhysicalBlobOwnerKind, attachment_refs_key, content_key,
    message_payload_refs_key, messages_key,
};
use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::WireVersion,
};
use redb::{ReadTransaction, TableDefinition};

pub(super) const INDEX_FENCE: &[u8] = b"scoped-index-fence";
const POISON: &[u8] = b"invalid-mirror-fence";
const ROOM_FORMAT: &[u8] = b"room-fence-format";
const ROOM_PREFIX: &[u8] = b"room-index/";
const INPUT_BYTES: usize = MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MirrorSourceTarget {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub local_account_id: AccountId,
    pub create_operation_id: RoomOperationId,
    pub origin_operation_id: RoomOperationId,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputTable {
    LocalFrontier,
    PeerFrontier,
    ManifestState,
    Content,
    Messages,
    PayloadRefs,
    AttachmentRefs,
}
impl InputTable {
    fn definition(self) -> TableDefinition<'static, &'static [u8], &'static [u8]> {
        match self {
            Self::LocalFrontier => schema::GOVERNANCE_FRONTIER,
            Self::PeerFrontier => schema::PEER_GOVERNANCE_FRONTIER,
            Self::ManifestState => schema::MANIFEST_STATE,
            Self::Content => schema::ROOM_SCOPED_CONTENT,
            Self::Messages => schema::ROOM_SCOPED_MESSAGES,
            Self::PayloadRefs => schema::ROOM_SCOPED_MESSAGE_PAYLOAD_REFS,
            Self::AttachmentRefs => schema::ROOM_SCOPED_ATTACHMENT_REFS,
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
struct InputRow {
    table: InputTable,
    key: Vec<u8>,
    value: Option<Vec<u8>>,
}

/// Sealed CHANGE snapshot only. It neither claims ACL validity nor permits GET.
/// Raw evidence never appears in Debug/status output.
#[derive(Clone, PartialEq, Eq)]
pub struct MirrorCustodySourceSnapshot {
    target: MirrorSourceTarget,
    binding: MirrorContentBinding,
    room_revision: u64,
    index_fence: u64,
    room_index_fence: u64,
    governance_stamp: MirrorGovernanceStamp,
    rows: Vec<InputRow>,
}
impl MirrorCustodySourceSnapshot {
    pub fn governance_stamp(&self) -> MirrorGovernanceStamp {
        self.governance_stamp
    }

    /// Room-wide change parity for one completed cached pass. Not ACL.
    pub fn same_room_context(&self, other: &Self) -> bool {
        self.target.room_id == other.target.room_id
            && self.target.local_account_id == other.target.local_account_id
            && self.room_revision == other.room_revision
            && self.index_fence == other.index_fence
            && self.room_index_fence == other.room_index_fence
            && self.governance_stamp == other.governance_stamp
            && self
                .rows
                .iter()
                .filter(|row| row.table == InputTable::LocalFrontier)
                .eq(other
                    .rows
                    .iter()
                    .filter(|row| row.table == InputTable::LocalFrontier))
    }
    pub fn target(&self) -> MirrorSourceTarget {
        self.target
    }
    pub fn binding(&self) -> MirrorContentBinding {
        self.binding
    }

    pub(super) fn check_in_write(
        &self,
        write: &redb::WriteTransaction,
    ) -> Result<(), MirrorBookkeepingError> {
        self.governance_stamp.check_in_write(write)?;
        let table = write
            .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
            .map_err(StoreError::from)?;
        let revision = table
            .get(self.target.room_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|row| row.value())
            .unwrap_or(0);
        if revision != self.room_revision {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let state = write
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .map_err(StoreError::from)?;
        if read_fence(&state)? != self.index_fence
            || read_room_fence(&state, self.target.room_id)? != self.room_index_fence
        {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        for expected in &self.rows {
            let table = write
                .open_table(expected.table.definition())
                .map_err(StoreError::from)?;
            let actual = table
                .get(expected.key.as_slice())
                .map_err(StoreError::from)?;
            if actual.as_ref().map(|row| row.value()) != expected.value.as_deref() {
                return Err(MirrorBookkeepingError::SourceChanged);
            }
        }
        Ok(())
    }

    /// Equality of existing scoped/local inputs while peer declarations expand.
    /// Change parity only, never ACL or an accepted grant.
    pub fn same_scoped_inputs(&self, other: &Self) -> bool {
        let scoped = |row: &&InputRow| {
            !matches!(
                row.table,
                InputTable::PeerFrontier | InputTable::ManifestState
            )
        };
        self.target == other.target
            && self.binding == other.binding
            && self.room_revision == other.room_revision
            && self.index_fence == other.index_fence
            && self.room_index_fence == other.room_index_fence
            && self.governance_stamp == other.governance_stamp
            && self
                .rows
                .iter()
                .filter(scoped)
                .eq(other.rows.iter().filter(scoped))
    }
    pub fn evidence_bytes(&self) -> usize {
        self.rows
            .iter()
            .map(|row| row.key.len() + row.value.as_ref().map_or(0, Vec::len))
            .sum()
    }

    pub(super) fn check_in_read(
        &self,
        read: &ReadTransaction,
    ) -> Result<(), MirrorBookkeepingError> {
        let revisions = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
            .map_err(StoreError::from)?;
        let revision = revisions
            .get(self.target.room_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|row| row.value())
            .unwrap_or(0);
        let states = read
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .map_err(StoreError::from)?;
        if revision != self.room_revision
            || read_fence(&states)? != self.index_fence
            || read_room_fence(&states, self.target.room_id)? != self.room_index_fence
            || governance_fence::capture_in_read(read, self.target.room_id)?
                != self.governance_stamp
        {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        for expected in &self.rows {
            let table = read
                .open_table(expected.table.definition())
                .map_err(StoreError::from)?;
            let actual = table
                .get(expected.key.as_slice())
                .map_err(StoreError::from)?;
            if actual.as_ref().map(|row| row.value()) != expected.value.as_deref() {
                return Err(MirrorBookkeepingError::SourceChanged);
            }
        }
        Ok(())
    }

    fn has_reference(&self) -> bool {
        self.rows
            .iter()
            .filter(|row| {
                matches!(
                    row.table,
                    InputTable::Content
                        | InputTable::Messages
                        | InputTable::PayloadRefs
                        | InputTable::AttachmentRefs
                )
            })
            .all(|row| row.value.is_some())
            && self
                .rows
                .iter()
                .filter(|row| row.table == InputTable::AttachmentRefs)
                .all(|row| row.value.as_deref() == Some(&[][..]))
    }
}

impl Store {
    pub fn capture_mirror_custody_source(
        &self,
        target: MirrorSourceTarget,
        binding: MirrorContentBinding,
        authority_accounts: &[AccountId],
    ) -> Result<MirrorCustodySourceSnapshot, MirrorBookkeepingError> {
        self.capture_mirror_custody_source_bounded(target, binding, authority_accounts, INPUT_BYTES)
    }

    pub fn capture_mirror_custody_source_bounded(
        &self,
        target: MirrorSourceTarget,
        binding: MirrorContentBinding,
        authority_accounts: &[AccountId],
        byte_budget: usize,
    ) -> Result<MirrorCustodySourceSnapshot, MirrorBookkeepingError> {
        let cap = byte_budget.min(INPUT_BYTES);
        if authority_accounts
            .len()
            .checked_mul(AccountId::BYTE_LEN)
            .is_none_or(|bytes| bytes > cap)
        {
            return Err(MirrorBookkeepingError::EvidenceLimit);
        }
        let scope = RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::CHANNEL_AUTHORITY,
            room_id: target.room_id,
            channel_id: Some(target.channel_id),
            subject_account_id: None,
            authority_grant_id: None,
        };
        let topic = derive_room_scope_id(&scope).map_err(|_| MirrorBookkeepingError::Conflict)?;
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let revision = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
            .map_err(StoreError::from)?
            .get(target.room_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|row| row.value())
            .unwrap_or(0);
        let states = read
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .map_err(StoreError::from)?;
        let index_fence = read_fence(&states)?;
        let room_index_fence = read_room_fence(&states, target.room_id)?;
        let governance_stamp = governance_fence::capture_in_read(&read, target.room_id)?;
        let mut rows = Vec::new();
        let mut bytes = 0usize;
        capture_row(
            &read,
            InputTable::LocalFrontier,
            target.local_account_id.as_bytes(),
            &mut rows,
            &mut bytes,
            cap,
        )?;
        let mut accounts = authority_accounts.to_vec();
        accounts.sort_unstable();
        accounts.dedup();
        for account in accounts
            .into_iter()
            .filter(|account| *account != target.local_account_id)
        {
            capture_row(
                &read,
                InputTable::PeerFrontier,
                &crate::peer_governance::frontier_key(target.local_account_id, account),
                &mut rows,
                &mut bytes,
                cap,
            )?;
            capture_row(
                &read,
                InputTable::ManifestState,
                account.as_bytes(),
                &mut rows,
                &mut bytes,
                cap,
            )?;
        }
        for (table, key) in [
            (
                InputTable::Content,
                content_key(target.create_operation_id).to_vec(),
            ),
            (
                InputTable::Content,
                content_key(target.origin_operation_id).to_vec(),
            ),
            (
                InputTable::Messages,
                messages_key(target.create_operation_id).to_vec(),
            ),
            (
                InputTable::PayloadRefs,
                message_payload_refs_key(target.create_operation_id).to_vec(),
            ),
            (
                InputTable::AttachmentRefs,
                attachment_refs_key(
                    topic,
                    target.origin_operation_id,
                    target.create_operation_id,
                )
                .to_vec(),
            ),
        ] {
            capture_row(&read, table, &key, &mut rows, &mut bytes, cap)?;
        }
        Ok(MirrorCustodySourceSnapshot {
            target,
            binding,
            room_revision: revision,
            index_fence,
            room_index_fence,
            governance_stamp,
            rows,
        })
    }

    /// App has validated ACL, reference/origin binding and complete local bytes
    /// against source; this is only final epoch/source/physical CAS.
    pub fn promote_cached_mirror_interest_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        source: &MirrorCustodySourceSnapshot,
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        if room != source.target.room_id || !source.has_reference() {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let binding = source.binding;
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        source.check_in_write(&write)?;
        self.put_mirror_interest_with_provenance_in_write(
            &write,
            room,
            epoch,
            expected,
            binding,
            Some(MirrorInterestProvenance {
                account_id: source.target.local_account_id,
                channel_id: source.target.channel_id,
                create_operation_id: source.target.create_operation_id,
                origin_operation_id: source.target.origin_operation_id,
            }),
        )?;
        require_existing_custody(&write, binding, physical_revision, now_ms)?;
        let own = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::ScopedAttachment(binding.content_id),
        };
        let mirror = PhysicalBlobOwner {
            kind: PhysicalBlobOwnerKind::ScopedAttachmentMirror(binding.content_id),
        };
        if !crate::physical_blobs::transaction::has_exact_owner_in_write(
            &write,
            binding.blob,
            &mirror,
        )? {
            let copy = PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachmentCopy(binding.content_id),
            };
            if crate::physical_blobs::transaction::has_exact_owner_in_write(
                &write,
                binding.blob,
                &copy,
            )? {
                // Transfer only Copy; an overlapping Own owner is preserved.
                crate::physical_blobs::transaction::swap_scoped_attachment_mirror_in_write(
                    &write,
                    binding.blob,
                    binding.exact_bytes,
                    binding.content_id,
                    physical_revision,
                    true,
                    now_ms,
                    self.content_lease_now_ms(),
                )?;
            } else if crate::physical_blobs::transaction::has_exact_owner_in_write(
                &write,
                binding.blob,
                &own,
            )? {
                // Own is independently releasable. The standing mirror interest
                // needs its own retention owner even while Own currently protects it.
                crate::physical_blobs::transaction::add_owner_in_write(
                    &write,
                    binding.blob,
                    binding.exact_bytes,
                    mirror,
                    now_ms,
                )?;
            } else {
                return Err(PhysicalBlobStoreError::OwnerConflict.into());
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// Same snapshot fence also prevents completing a scan after an earlier
    /// reference changed below its cursor. No completeness assertion is inferred.
    pub fn finish_mirror_reconcile_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        source: &MirrorCustodySourceSnapshot,
    ) -> Result<(), MirrorBookkeepingError> {
        if room != source.target.room_id {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        source.check_in_write(&write)?;
        self.finish_mirror_reconcile_in_write(&write, room, epoch, expected)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// Last-interest/epoch/current-source/physical CAS is ONE writer. Off cleanup
    /// can use an absent reference snapshot after separately proving its full scan.
    pub fn downgrade_uninterested_mirror_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        source: &MirrorCustodySourceSnapshot,
        physical_revision: u64,
        now_ms: u64,
    ) -> Result<(), MirrorBookkeepingError> {
        if room != source.target.room_id {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let binding = source.binding;
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        source.check_in_write(&write)?;
        let states = write
            .open_table(schema::MIRROR_ROOM_PROGRESS)
            .map_err(StoreError::from)?;
        require_epoch(&states, room, epoch)?;
        if pending(&states)? != 0 {
            return Err(MirrorBookkeepingError::Retained);
        }
        drop(states);
        let contents = write
            .open_table(schema::MIRROR_CONTENT_INTERESTS)
            .map_err(StoreError::from)?;
        let (start, end) = bounds(binding.content_id.as_bytes());
        if let Some(row) = contents
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
            .next()
        {
            row.map_err(StoreError::from)?;
            return Err(MirrorBookkeepingError::Retained);
        }
        drop(contents);
        crate::physical_blobs::transaction::swap_scoped_attachment_mirror_in_write(
            &write,
            binding.blob,
            binding.exact_bytes,
            binding.content_id,
            physical_revision,
            false,
            now_ms,
            self.content_lease_now_ms(),
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

fn capture_row(
    read: &ReadTransaction,
    kind: InputTable,
    key: &[u8],
    rows: &mut Vec<InputRow>,
    bytes: &mut usize,
    cap: usize,
) -> Result<(), MirrorBookkeepingError> {
    let table = read
        .open_table(kind.definition())
        .map_err(StoreError::from)?;
    let value = table.get(key).map_err(StoreError::from)?;
    *bytes = bytes
        .checked_add(key.len())
        .and_then(|total| total.checked_add(value.as_ref().map_or(0, |row| row.value().len())))
        .filter(|total| *total <= cap)
        .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
    rows.push(InputRow {
        table: kind,
        key: key.to_vec(),
        value: value.map(|row| row.value().to_vec()),
    });
    Ok(())
}
fn read_fence(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<u64, MirrorBookkeepingError> {
    get::<u64>(table, INDEX_FENCE)?.ok_or(MirrorBookkeepingError::SourceChanged)
}
fn require_existing_custody(
    write: &redb::WriteTransaction,
    binding: MirrorContentBinding,
    revision: u64,
    now_ms: u64,
) -> Result<(), MirrorBookkeepingError> {
    let records = write
        .open_table(crate::physical_blobs::RECORDS)
        .map_err(StoreError::from)?;
    let record = crate::physical_blobs::transaction::read_record(&records, binding.blob)?
        .ok_or(PhysicalBlobStoreError::RecordMissing)?;
    if record.exact_bytes != binding.exact_bytes
        || record.revision != revision
        || now_ms == 0
        || now_ms < record.last_used_at_ms
    {
        return Err(MirrorBookkeepingError::Conflict);
    }
    Ok(())
}

/// Schema109 only: old108 had no guarded producer, so an absent fence may
/// initialize once. Existing valid counters are preserved byte-for-byte.
/// Malformed/exhausted existing bytes are never reset to zero; malformed bytes
/// become sticky poison without stopping ordinary Store open.
pub(crate) fn initialize_fence_upgrade_in_write(
    write: &redb::WriteTransaction,
) -> Result<(), StoreError> {
    enum Action {
        Initialize,
        Preserve,
        Poison,
    }
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    let action = {
        let existing = table.get(INDEX_FENCE)?;
        match existing {
            None => Action::Initialize,
            Some(bytes) if decode::<u64>(INDEX_FENCE, bytes.value()).is_ok() => Action::Preserve,
            Some(_) => Action::Poison,
        }
    };
    match action {
        Action::Initialize => {
            let zero = encode(INDEX_FENCE, &0u64)
                .map_err(|_| StoreError::Corrupt("mirror fence initialization failed"))?;
            table.insert(INDEX_FENCE, zero.as_slice())?;
        }
        Action::Preserve => {}
        Action::Poison => {
            table.insert(INDEX_FENCE, POISON)?;
        }
    }
    Ok(())
}

fn room_fence_key(room: RoomId) -> Vec<u8> {
    let mut key = ROOM_PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key
}
fn read_room_fence(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<u64, MirrorBookkeepingError> {
    if get::<u64>(table, ROOM_FORMAT)? != Some(1) {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    get::<u64>(table, &room_fence_key(room))?.ok_or(MirrorBookkeepingError::SourceChanged)
}
fn bump_fence(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
) -> Result<(), StoreError> {
    let next = get::<u64>(table, key)
        .ok()
        .flatten()
        .and_then(|value| value.checked_add(1));
    let bytes = match next {
        Some(next) => {
            encode(key, &next).map_err(|_| StoreError::Corrupt("mirror fence encoding failed"))?
        }
        None => POISON.to_vec(),
    };
    table.insert(key, bytes.as_slice())?;
    Ok(())
}

/// Schema112 marker only: no legacy room scan or counter repair.
pub(crate) fn initialize_room_fence_format_in_write(
    write: &redb::WriteTransaction,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    if table.get(ROOM_FORMAT)?.is_none() {
        let bytes = encode(ROOM_FORMAT, &1u64)
            .map_err(|_| StoreError::Corrupt("mirror room fence format failed"))?;
        table.insert(ROOM_FORMAT, bytes.as_slice())?;
    }
    Ok(())
}

/// Called only for a new room epoch or explicit exact-progress bootstrap.
/// Missing is initialized with a simultaneous unknown-fence invalidation.
/// Existing malformed bytes are sticky: ordinary writes never seed a counter.
pub(super) fn bootstrap_room_fence(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<bool, MirrorBookkeepingError> {
    if get::<u64>(table, ROOM_FORMAT)? != Some(1) {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    let key = room_fence_key(room);
    match get::<u64>(table, &key)? {
        Some(_) => Ok(false),
        None => {
            bump_fence(table, INDEX_FENCE)?;
            let bytes = encode(&key, &0u64)?;
            table
                .insert(key.as_slice(), bytes.as_slice())
                .map_err(StoreError::from)?;
            Ok(true)
        }
    }
}

impl Store {
    /// Bounded legacy bootstrap with exact observed epoch/progress CAS.
    /// Preserves cursor, interests, pending count and physical owners.
    pub fn bootstrap_mirror_room_fence(
        &self,
        room: RoomId,
        expected: &MirrorRoomProgress,
    ) -> Result<(), MirrorBookkeepingError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        durable(&mut write)?;
        {
            let mut states = write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .map_err(StoreError::from)?;
            if expected.epoch == 0 || state(&states, room)? != *expected {
                return Err(MirrorBookkeepingError::Conflict);
            }
            bootstrap_room_fence(&mut states, room)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

/// O(1) update in every existing index writer. Unknown, mixed, absent and
/// malformed room context falls back to the global unknown fence. Ordinary
/// admission never fails because auxiliary Mirror metadata is corrupt.
pub(crate) fn note_index_write_in_write(
    write: &redb::WriteTransaction,
    room: Option<RoomId>,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    let key = room
        .filter(|room| read_room_fence(&table, *room).is_ok())
        .map(room_fence_key)
        .unwrap_or_else(|| INDEX_FENCE.to_vec());
    bump_fence(&mut table, &key)
}

#[cfg(test)]
mod tests;
