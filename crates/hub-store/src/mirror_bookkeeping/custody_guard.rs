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
    PhysicalBlobOwner, PhysicalBlobOwnerKind, RoomScopedIndexTable, attachment_refs_key,
    content_key, message_payload_refs_key, messages_key, room_scoped_index::PhysicalTable,
};
use hub_core::{
    ids::{AccountId, RoomChannelId, RoomOperationId},
    peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES,
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    wire::WireVersion,
};
use redb::ReadTransaction;

pub(super) const INDEX_FENCE: &[u8] = b"scoped-index-fence";
const POISON: &[u8] = b"invalid-mirror-fence";
const ROOM_FORMAT: &[u8] = b"room-fence-format";
const ROOM_PREFIX: &[u8] = b"room-index/";
/// Prefix of a room's custody fence: bumped by the room's index writes that touch a table a
/// custody proof or skip rests on beyond governance (see [`touches_custody`]).
const CUSTODY_PREFIX: &[u8] = b"room-custody/";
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
    /// Where the input's rows are stored: index inputs where their index
    /// table keeps them (`RoomScopedIndexTable::physical`).
    fn physical(self) -> PhysicalTable {
        match self {
            Self::LocalFrontier => PhysicalTable::alone(schema::GOVERNANCE_FRONTIER),
            Self::PeerFrontier => PhysicalTable::alone(schema::PEER_GOVERNANCE_FRONTIER),
            Self::ManifestState => PhysicalTable::alone(schema::MANIFEST_STATE),
            Self::Content => RoomScopedIndexTable::Content.physical(),
            Self::Messages => RoomScopedIndexTable::Messages.physical(),
            Self::PayloadRefs => RoomScopedIndexTable::MessagePayloadRefs.physical(),
            Self::AttachmentRefs => RoomScopedIndexTable::AttachmentRefs.physical(),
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
    custody_fence: u64,
    governance_stamp: MirrorGovernanceStamp,
    rows: Vec<InputRow>,
}

/// What a cached pass's progress is proven under: the room's governance counters, the unknown
/// index fence, the room's custody fence and the local account's frontier row. The admission
/// revision and the room index fence are left out, so a plain message or reaction leaves it
/// unchanged; a write that adds or removes a reference, or changes a key, a seal, governance
/// or the local account's authority, changes it. Change parity only, never ACL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CustodyStamp {
    governance_room: u64,
    governance_unknown: u64,
    index_fence: u64,
    custody_fence: u64,
    local_frontier: Option<[u8; 32]>,
}

impl CustodyStamp {
    /// The custody fence it was taken at.
    pub(super) fn custody_fence(&self) -> u64 {
        self.custody_fence
    }
    /// Equal to `other` but for its custody fence: governance, the unknown index fence and
    /// the local account's frontier are the same.
    pub(super) fn same_but_custody_fence(&self, other: &Self) -> bool {
        Self {
            custody_fence: other.custody_fence,
            ..*self
        } == *other
    }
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
            && self.custody_fence == other.custody_fence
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
    /// Classified change parity for a cached pass: equal while nothing between the two
    /// captures changed a reference, key, seal, governance or the local account's authority.
    /// Plain admissions do not count. Not ACL, and never a promotion check: every promotion
    /// still checks its own exact snapshot in its writer.
    pub fn same_custody(&self, other: &Self) -> bool {
        self.target.room_id == other.target.room_id
            && self.target.local_account_id == other.target.local_account_id
            && self.custody_stamp() == other.custody_stamp()
    }
    pub(super) fn custody_stamp(&self) -> CustodyStamp {
        let (governance_room, governance_unknown) = self.governance_stamp.counters();
        CustodyStamp {
            governance_room,
            governance_unknown,
            index_fence: self.index_fence,
            custody_fence: self.custody_fence,
            local_frontier: self
                .rows
                .iter()
                .find(|row| row.table == InputTable::LocalFrontier)
                .and_then(|row| row.value.as_deref())
                .map(|value| *blake3::hash(value).as_bytes()),
        }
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
        let revision = crate::room_scoped_admission::room_revision(
            &write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            self.target.room_id,
        )?;
        if revision != self.room_revision {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let state = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        if read_fence(&state)? != self.index_fence
            || read_room_fence(&state, self.target.room_id)? != self.room_index_fence
            || read_custody_fence(&state, self.target.room_id)? != self.custody_fence
        {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        for expected in &self.rows {
            let physical = expected.table.physical();
            let table = write.open_table(physical.definition())?;
            let actual = physical.get(&table, &expected.key)?;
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
            && self.custody_fence == other.custody_fence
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
        let revision = crate::room_scoped_admission::room_revision(
            &read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            self.target.room_id,
        )?;
        let states = read.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        if revision != self.room_revision
            || read_fence(&states)? != self.index_fence
            || read_room_fence(&states, self.target.room_id)? != self.room_index_fence
            || read_custody_fence(&states, self.target.room_id)? != self.custody_fence
            || governance_fence::capture_in_read(read, self.target.room_id)?
                != self.governance_stamp
        {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        for expected in &self.rows {
            let physical = expected.table.physical();
            let table = read.open_table(physical.definition())?;
            let actual = physical.get(&table, &expected.key)?;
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
        let read = self.database().begin_read()?;
        let revision = crate::room_scoped_admission::room_revision(
            &read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            target.room_id,
        )?;
        let states = read.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        let index_fence = read_fence(&states)?;
        let room_index_fence = read_room_fence(&states, target.room_id)?;
        let custody_fence = read_custody_fence(&states, target.room_id)?;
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
            custody_fence,
            governance_stamp,
            rows,
        })
    }

    /// App has validated ACL, reference/origin binding and complete local bytes
    /// against source; this is only final epoch/source/physical CAS.
    ///
    /// `take_copy` is for bytes the mirror fetched itself: their copy owner becomes the mirror
    /// owner. A copy the device held before (a download) stays beside the new mirror owner, so
    /// freeing the mirror later leaves it.
    #[allow(clippy::too_many_arguments)]
    pub fn promote_cached_mirror_interest_guarded(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<MirrorInterestObservation>,
        source: &MirrorCustodySourceSnapshot,
        physical_revision: u64,
        now_ms: u64,
        take_copy: bool,
    ) -> Result<(), MirrorBookkeepingError> {
        if room != source.target.room_id || !source.has_reference() {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let binding = source.binding;
        let write = crate::durable_write(&self.database())?;
        source.check_in_write(&write)?;
        self.put_mirror_interest_with_provenance_in_write(
            &write,
            room,
            epoch,
            expected,
            binding,
            MirrorInterestProvenance {
                account_id: source.target.local_account_id,
                channel_id: source.target.channel_id,
                create_operation_id: source.target.create_operation_id,
                origin_operation_id: source.target.origin_operation_id,
            },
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
            let held_copy = crate::physical_blobs::transaction::has_exact_owner_in_write(
                &write,
                binding.blob,
                &copy,
            )?;
            if held_copy && take_copy {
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
            } else if held_copy
                || crate::physical_blobs::transaction::has_exact_owner_in_write(
                    &write,
                    binding.blob,
                    &own,
                )?
            {
                // Own, or a copy the device held before, is independently releasable. The
                // standing mirror interest needs its own retention owner beside it.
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
        write.commit()?;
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
        self.finish_cached_reconcile(room, epoch, expected, source, false)
    }

    /// [`Self::finish_mirror_reconcile_guarded`] for a pass that left no readable file unheld:
    /// the source's custody stamp is kept with the finished cursor, so a later epoch begun
    /// under the same stamp begins finished ([`Self::resume_mirror_epoch`]).
    pub fn finish_mirror_reconcile_proven(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        source: &MirrorCustodySourceSnapshot,
    ) -> Result<(), MirrorBookkeepingError> {
        self.finish_cached_reconcile(room, epoch, expected, source, true)
    }

    fn finish_cached_reconcile(
        &self,
        room: RoomId,
        epoch: u64,
        expected: Option<ScopedAttachmentReferenceCursor>,
        source: &MirrorCustodySourceSnapshot,
        proven: bool,
    ) -> Result<(), MirrorBookkeepingError> {
        if room != source.target.room_id {
            return Err(MirrorBookkeepingError::SourceChanged);
        }
        let write = crate::durable_write(&self.database())?;
        source.check_in_write(&write)?;
        let proof = proven.then(|| source.custody_stamp());
        self.finish_mirror_reconcile_in_write(&write, room, epoch, expected, proof)?;
        write.commit()?;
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
        let write = crate::durable_write(&self.database())?;
        source.check_in_write(&write)?;
        let states = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
        require_epoch(&states, room, epoch)?;
        if pending(&states)? != 0 {
            return Err(MirrorBookkeepingError::Retained);
        }
        drop(states);
        let contents = write.open_table(schema::MIRROR_CONTENT_INTERESTS)?;
        let (start, end) = bounds(binding.content_id.as_bytes());
        if let Some(row) = contents.range(start.as_slice()..=end.as_slice())?.next() {
            row?;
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
        write.commit()?;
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
    let physical = kind.physical();
    let table = read.open_table(physical.definition())?;
    let value = physical.get(&table, key)?;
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
    let records = write.open_table(crate::physical_blobs::RECORDS)?;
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

/// A fresh store's unknown-room fence, zero. Only the fresh-store initialization calls this,
/// on an empty progress table.
pub(crate) fn initialize_fence_in_write(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    let zero = encode(INDEX_FENCE, &0u64)
        .map_err(|_| StoreError::Corrupt("mirror fence initialization failed"))?;
    write
        .open_table(schema::MIRROR_ROOM_PROGRESS)?
        .insert(INDEX_FENCE, zero.as_slice())?;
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

/// A fresh store's room fence format marker.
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

fn custody_fence_key(room: RoomId) -> Vec<u8> {
    let mut key = CUSTODY_PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key
}
fn read_custody_fence(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<u64, MirrorBookkeepingError> {
    if get::<u64>(table, ROOM_FORMAT)? != Some(1) {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    get::<u64>(table, &custody_fence_key(room))?.ok_or(MirrorBookkeepingError::SourceChanged)
}

/// Called only for a new room epoch or explicit exact-progress bootstrap.
/// A missing room or custody fence is initialized with a simultaneous unknown-fence
/// invalidation. Existing malformed bytes are sticky: ordinary writes never seed a counter.
pub(super) fn bootstrap_room_fence(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
) -> Result<bool, MirrorBookkeepingError> {
    if get::<u64>(table, ROOM_FORMAT)? != Some(1) {
        return Err(MirrorBookkeepingError::SourceChanged);
    }
    let mut initialized = false;
    for key in [room_fence_key(room), custody_fence_key(room)] {
        if get::<u64>(table, &key)?.is_none() {
            if !initialized {
                bump_fence(table, INDEX_FENCE)?;
            }
            let bytes = encode(&key, &0u64)?;
            table.insert(key.as_slice(), bytes.as_slice())?;
            initialized = true;
        }
    }
    Ok(initialized)
}

/// Whether `delta` writes a table a cached custody proof or skip rests on beyond governance:
/// a reference row, a message's reference set, or a key grant, history grant or seal.
fn touches_custody(delta: &crate::RoomScopedIndexDelta) -> bool {
    use crate::RoomScopedIndexTable as T;
    delta.writes().any(|(table, _, _)| {
        matches!(
            table,
            T::AttachmentRefs
                | T::MessagePayloadRefs
                | T::KeyGrants
                | T::KeyHistoryGrants
                | T::SealRecipients
                | T::SealHolders
        )
    })
}

/// Whether the counter at `key` is valid (`Some(true)`), absent under a valid format marker
/// (`Some(false)`), or malformed, as is a missing or malformed marker (`None`).
fn counter_state(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    key: &[u8],
) -> Option<bool> {
    if !matches!(get::<u64>(table, ROOM_FORMAT), Ok(Some(1))) {
        return None;
    }
    match get::<u64>(table, key) {
        Ok(Some(_)) => Some(true),
        Ok(None) => Some(false),
        Err(_) => None,
    }
}

/// O(1) update in every existing index writer, after one pass over `delta`'s tables. A known
/// room's write bumps its room fence, and its custody fence too when it [`touches_custody`].
/// A known room without such a fence was never mirrored: no capture of it can exist, and the
/// bootstrap that first creates the fence bumps the unknown fence itself, so nothing moves and
/// a busy Space never disturbs a mirrored one. Unknown or mixed context, and malformed
/// metadata, fall back to the global unknown fence. Ordinary admission never fails because
/// auxiliary Mirror metadata is corrupt.
pub(crate) fn note_index_write_in_write(
    write: &redb::WriteTransaction,
    delta: &crate::RoomScopedIndexDelta,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::MIRROR_ROOM_PROGRESS)?;
    let Some(room) = delta.room_context() else {
        return bump_fence(&mut table, INDEX_FENCE);
    };
    match counter_state(&table, &room_fence_key(room)) {
        Some(true) => bump_fence(&mut table, &room_fence_key(room))?,
        Some(false) => return Ok(()),
        None => return bump_fence(&mut table, INDEX_FENCE),
    }
    if !touches_custody(delta) {
        return Ok(());
    }
    match counter_state(&table, &custody_fence_key(room)) {
        Some(true) => {
            bump_fence(&mut table, &custody_fence_key(room))?;
            // Auxiliary: a log that cannot be kept only costs the next pass its proven prefix.
            if note_reference_adds(&mut table, room, delta).is_err() {
                let _ = table.remove(ref_log_key(room).as_slice());
            }
            Ok(())
        }
        Some(false) => Ok(()),
        None => bump_fence(&mut table, INDEX_FENCE),
    }
}

/// Prefix of a room's reference-add log header ([`RefLog`]).
const REF_LOG_PREFIX: &[u8] = b"room-ref-log/";
/// Prefix of a room's logged reference adds: row `n` of the room holds its `n`th add.
const REF_ADD_PREFIX: &[u8] = b"room-ref-add/";
/// The most reference adds one log keeps; past it the log starts over and the next pass walks
/// from the first reference, as it would without a log.
///
/// bound: live -- a ring of recent adds; past it the log starts over.
pub(super) const REF_LOG_CAP: u16 = 64;
/// One `AttachmentRefs` key: (topic, origin, create).
const REF_KEY_BYTES: usize = 96;

/// Security claim M10: what the custody fence bumps of a room in `(from_fence, to_fence]`
/// changed, when each of them changed references alone (a message's reference rows, never a
/// key, history grant or seal): the `count` reference rows they added are logged beside it.
/// A pass proven under `from_fence` or later then keeps its cursor and judges only those adds
/// ([`super::Store::resume_mirror_epoch`]); a removed reference needs no judging, as its file
/// leaves through its P6-S4 release row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RefLog {
    pub(super) from_fence: u64,
    pub(super) to_fence: u64,
    pub(super) count: u16,
}

pub(super) fn ref_log_key(room: RoomId) -> Vec<u8> {
    let mut key = REF_LOG_PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key
}
fn ref_add_key(room: RoomId, index: u16) -> Vec<u8> {
    let mut key = REF_ADD_PREFIX.to_vec();
    key.extend_from_slice(room.as_bytes());
    key.extend_from_slice(&index.to_be_bytes());
    key
}

/// Logs what the custody fence bump `delta` just made changed (see [`RefLog`]): appends its
/// reference adds when it changed references alone and the log runs up to the bump before it,
/// else starts the log over. At most [`REF_LOG_CAP`] rows are written or removed.
fn note_reference_adds(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room: RoomId,
    delta: &crate::RoomScopedIndexDelta,
) -> Result<(), MirrorBookkeepingError> {
    use crate::RoomScopedIndexTable as T;
    let fence = read_custody_fence(table, room)?;
    let mut adds = Vec::new();
    let mut references_only = true;
    for (written, key, value) in delta.writes() {
        match written {
            T::AttachmentRefs if value.is_some() => match <[u8; REF_KEY_BYTES]>::try_from(key) {
                Ok(key) => adds.push(key),
                Err(_) => references_only = false,
            },
            T::AttachmentRefs | T::MessagePayloadRefs => {}
            T::KeyGrants | T::KeyHistoryGrants | T::SealRecipients | T::SealHolders => {
                references_only = false;
            }
            _ => {}
        }
    }
    let log_key = ref_log_key(room);
    let log = get::<RefLog>(table, &log_key).ok().flatten();
    let appended = log.filter(|log| {
        references_only
            && log.to_fence.checked_add(1) == Some(fence)
            && usize::from(log.count) + adds.len() <= usize::from(REF_LOG_CAP)
    });
    let (next, first) = match appended {
        Some(log) => (
            RefLog {
                to_fence: fence,
                count: log.count + u16::try_from(adds.len()).unwrap_or(REF_LOG_CAP),
                ..log
            },
            log.count,
        ),
        None => {
            if let Some(log) = log {
                for index in 0..log.count.min(REF_LOG_CAP) {
                    table.remove(ref_add_key(room, index).as_slice())?;
                }
            }
            // This bump is covered only when it changed references alone, all of them logged.
            let covers = references_only && adds.len() <= usize::from(REF_LOG_CAP);
            if !covers {
                adds.clear();
            }
            (
                RefLog {
                    from_fence: if covers {
                        fence.saturating_sub(1)
                    } else {
                        fence
                    },
                    to_fence: fence,
                    count: u16::try_from(adds.len()).unwrap_or(REF_LOG_CAP),
                },
                0,
            )
        }
    };
    for (offset, reference) in (first..).zip(adds) {
        let key = ref_add_key(room, offset);
        let parts = (
            <[u8; 32]>::try_from(&reference[..32]).expect("fixed width"),
            <[u8; 32]>::try_from(&reference[32..64]).expect("fixed width"),
            <[u8; 32]>::try_from(&reference[64..]).expect("fixed width"),
        );
        table.insert(key.as_slice(), encode(&key, &(fence, parts))?.as_slice())?;
    }
    table.insert(log_key.as_slice(), encode(&log_key, &next)?.as_slice())?;
    Ok(())
}

/// The reference keys `room`'s log holds that were added after `proven_fence`, when the log
/// covers every custody fence bump after `proven_fence` up to `current_fence`: `None` when a
/// pass proven at `proven_fence` must walk from the start.
pub(super) fn reference_adds_since(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room: RoomId,
    proven_fence: u64,
    current_fence: u64,
) -> Result<Option<Vec<[u8; REF_KEY_BYTES]>>, MirrorBookkeepingError> {
    let Some(log) = get::<RefLog>(table, &ref_log_key(room))? else {
        return Ok(None);
    };
    if log.from_fence > proven_fence || log.to_fence != current_fence || log.count > REF_LOG_CAP {
        return Ok(None);
    }
    let mut adds = Vec::with_capacity(usize::from(log.count));
    for index in 0..log.count {
        let key = ref_add_key(room, index);
        let (fence, (topic, origin, create)): (u64, CursorParts) =
            get(table, &key)?.ok_or(MirrorBookkeepingError::Corrupt)?;
        // An add the proof already saw needs no judging again.
        if fence <= proven_fence {
            continue;
        }
        let mut reference = [0; REF_KEY_BYTES];
        reference[..32].copy_from_slice(&topic);
        reference[32..64].copy_from_slice(&origin);
        reference[64..].copy_from_slice(&create);
        adds.push(reference);
    }
    Ok(Some(adds))
}
#[cfg(test)]
mod tests;
