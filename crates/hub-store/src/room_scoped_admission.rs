//! Durable scoped admission batch: one redb write transaction that inserts a
//! bounded batch of verified scope-log/writer-lane operations, updates each
//! touched scope's current head set, inserts channel objects, writes the
//! batch's content index rows, and bumps a per-room scoped revision counter
//! exactly once if an operation or object changed anything (ADR 0055, plan
//! slice S4).
//!
//! This module sits directly on top of [`crate::room_scoped_durable`]: a
//! batch carries each operation as a [`VerifiedRoomScopedOperation`] token,
//! whose signature and historical-manifest provenance its caller proved once
//! before the write lock (ADR 0055 plan slice S46d, design doc section 4.1
//! "one signature check per operation"), and every insert runs that module's
//! own `stage_operation_row_from_token` /
//! `commit_operation_row_in_transaction` pair. Heads,
//! objects and the revision counter are tables owned by this module alone;
//! the content index rows belong to [`crate::room_scoped_index`].
//!
//! Non-claims (G7): this module never builds or stores an Automerge/CRDT
//! document -- open-generation documents are synthesised later, from the
//! operation closure, by the recovery slice (S5). It also never calls the
//! scope-log staging `stage_operation` path, which revalidates a whole
//! document per append and would make live admission quadratic; heads are
//! instead maintained incrementally from each operation's own direct
//! dependencies, whatever order a batch lists its operations in: every new
//! operation joins its scope's heads, and only then does every dependency of
//! the batch leave them, so a parent listed after its child is never left a
//! head.
//!
//! A sealed channel epoch key is an ordinary writer-lane `KEYS_SEALED_V2`
//! operation (ADR 0055 plan slice S46a), admitted through the plain
//! operation path above like any other, so this module has no
//! key-grant-specific admission step -- the content index's
//! `room_scoped_key_grants` rows, which the index writer puts in the
//! batch's own delta, are where a sealed grant is read back out. Plan slice
//! S46d removed the last per-message key-grant tables along with their
//! batch field.
//!
//! ADR 0055 plan slice S28a adds [`RoomScopedClosureCache`], an in-memory
//! cache of each scope's decoded admission closure, to
//! [`Store::room_scoped_admission_operations`]. B1a's baseline profile
//! (`docs/mvp-implementation-plans/10-scoped-vertical-slice.md`, "B1a
//! baseline") found that decoding a scope's whole history back from its
//! heads -- what [`Store::room_scoped_durable_closure`] does, and what every
//! prior call to this method paid in full -- was the dominant admission and
//! read cost, called about ten times per message and growing linearly with
//! a channel's depth. Because this module never removes an admitted
//! operation (G6: genesis generation only, no pruning) and a scope's heads
//! only ever move forward, a cached closure is always a valid, growable
//! prefix of the current one: the cache only ever extends an entry with the
//! newly reachable operations a fresh head set adds, so it needs no
//! invalidation hook anywhere in this module's own commit path above. The
//! one exception is outside it: SW-16's reopen of the database in place
//! after an I/O error loses the relayed commits not on disk yet, so the
//! store empties the cache then (`RoomScopedClosureCache::reopened`).
//!
//! ADR 0055 plan slice P1 adds [`Store::commit_room_scoped_relayed_admission`]
//! for operations a device received from peers: B1 at fifty members found
//! the durable commit, one disk flush per admission, costing 12.6 ms on
//! average. A relayed commit is visible at once but reaches the disk only
//! with the next immediately durable commit to the store, since a peer holds
//! every such operation and anti-entropy fetches it again after a crash.
//! Since plan slice PB-B no relayed commit waits for the disk at all: the
//! store notes which relayed commits are not on disk yet
//! ([`Store::relayed_dirty_since`]), and hub-app's flusher puts them there
//! off the admission path ([`Store::flush_relayed_admissions`]), about once
//! a second and early after [`ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`] of
//! them. Authored and every other commit stay immediately durable, and redb
//! keeps commits in order, so a crash loses only a suffix of relayed commits
//! and nothing durable names what it lost.
//!
//! Plan slice S46h dropped P2's admission log: since plan slice S46m nothing
//! in production folds a scope's history, so nothing reads what a scope
//! gained after a revision.
//!
//! ADR 0055 plan slice P3 adds the author chain tips: every commit also
//! records, for each author chain it extends -- one device generation of one
//! account writing in one scope of one room -- the greatest `(author_seq,
//! operation id)` it inserted there, in the same transaction, so
//! [`Store::room_scoped_author_chain_tip`] tells where a device's chain ends
//! with one point read. B1 found hub-app reading a scope's whole closure on
//! every authored operation only to find its own device's highest sequence
//! in it. A tip follows only what an admission commit inserts, and a relayed
//! commit's tips share its deferred durability.
//!
//! Plan slice S46d adds the batch's [`RoomScopedIndexDelta`]: the content
//! index rows hub-app's index writer derived for the batch's operations,
//! written in the same transaction after its operations and objects, so an
//! admission and its index rows are durable together or not at all. An index
//! write alone never bumps the revision.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Bound,
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use crate::{
    Store, StoreError, room_scoped_durable, room_scoped_held_from,
    room_scoped_index::{
        RoomScopedIndexDelta, RoomScopedIndexTable, apply_index_delta_in_write,
        apply_index_delta_with_chain_rows, gov_stubs_key,
        physical::{AUTHOR_TIP_ROWS, HEAD_ROWS, REVISION_ROWS},
    },
    room_scoped_lane_floor, schema,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_object::{
        ChannelObjectCommitment, ChannelObjectShapeError, derive_channel_object_commitment_digest,
    },
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChannelObjectCommitmentDigest, DeviceId, RoomId, RoomOperationId,
        RoomScopeGenerationId, RoomScopeId,
    },
    limits::{DOCUMENT_SYNC_HEADS, ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES},
    room_scope::{RoomScopeIdBody, RoomScopeKind, derive_room_scope_id},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_room::{MAX_SCOPED_LOG_ACTIONS, VerifiedRoomScopedOperation};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

/// `scope_id(32) ++ operation_id(32)`, matching
/// `room_scoped_durable::operation_key`'s own private key shape. Duplicated
/// here rather than exposed across the module boundary: it is a trivial,
/// non-verification key-concatenation convention.
fn operation_key(scope_id: RoomScopeId, operation_id: RoomOperationId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(scope_id.as_bytes());
    key[32..].copy_from_slice(operation_id.as_bytes());
    key
}

fn heads_key(scope_id: RoomScopeId, generation_id: RoomScopeGenerationId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(scope_id.as_bytes());
    key[32..].copy_from_slice(generation_id.as_bytes());
    key
}

fn scope_registry_key(room_id: RoomId, scope_id: RoomScopeId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(room_id.as_bytes());
    key[32..].copy_from_slice(scope_id.as_bytes());
    key
}

/// One author chain tip key's length (ADR 0055 plan slice P3, schema 131):
/// scope, author account and author device, then the device generation. The
/// room is left out: the scope id is derived from its room.
const AUTHOR_CHAIN_TIP_KEY_BYTES: usize = 3 * 32 + 4;
/// One author chain tip value's length: the tip's `author_seq`, then its
/// operation id.
const AUTHOR_CHAIN_TIP_VALUE_BYTES: usize = 8 + 32;

/// `scope_id(32) ++ author_account_id(32) ++ author_device_id(32) ++
/// author_device_generation(4, big-endian)`: one [`AUTHOR_TIP_ROWS`] row (ADR
/// 0055 plan slice P3), stored beside its scope's heads.
pub(crate) fn author_chain_tip_key(
    chain: &RoomScopedAuthorChain,
) -> [u8; AUTHOR_CHAIN_TIP_KEY_BYTES] {
    let mut key = [0_u8; AUTHOR_CHAIN_TIP_KEY_BYTES];
    key[..32].copy_from_slice(chain.scope_id.as_bytes());
    key[32..64].copy_from_slice(chain.author_account_id.as_bytes());
    key[64..96].copy_from_slice(chain.author_device_id.as_bytes());
    key[96..].copy_from_slice(&chain.author_device_generation.to_be_bytes());
    key
}

/// `author_seq(8, big-endian) ++ operation_id(32)`.
fn encode_author_chain_tip(tip: RoomScopedAuthorChainTip) -> [u8; AUTHOR_CHAIN_TIP_VALUE_BYTES] {
    let mut value = [0_u8; AUTHOR_CHAIN_TIP_VALUE_BYTES];
    value[..8].copy_from_slice(&tip.author_seq.to_be_bytes());
    value[8..].copy_from_slice(tip.operation_id.as_bytes());
    value
}

fn decode_author_chain_tip(
    bytes: &[u8],
) -> Result<RoomScopedAuthorChainTip, RoomScopedAdmissionError> {
    if bytes.len() != AUTHOR_CHAIN_TIP_VALUE_BYTES {
        return Err(corrupt().into());
    }
    let author_seq: [u8; 8] = bytes[..8].try_into().map_err(|_| corrupt())?;
    let operation_id: [u8; 32] = bytes[8..].try_into().map_err(|_| corrupt())?;
    Ok(RoomScopedAuthorChainTip {
        author_seq: u64::from_be_bytes(author_seq),
        operation_id: RoomOperationId::from_bytes(operation_id),
    })
}

fn corrupt() -> StoreError {
    StoreError::Corrupt("invalid room scoped admission store")
}

/// One admission batch's operation ceiling, chosen to match
/// [`hub_room::MAX_SCOPED_LOG_ACTIONS`] (the S3 reducer's own per-call
/// operation bound): a batch this store commits can never exceed what one
/// `reduce_scoped_space` call could ever have admitted in the first place.
pub const MAX_ROOM_SCOPED_ADMISSION_OPERATIONS: usize = MAX_SCOPED_LOG_ACTIONS;
/// A channel object is produced at most once per `MESSAGE_CREATED`-kind
/// operation, so objects share the same per-batch ceiling as operations
/// instead of inventing an unrelated number.
pub const MAX_ROOM_SCOPED_ADMISSION_OBJECTS: usize = MAX_ROOM_SCOPED_ADMISSION_OPERATIONS;
/// Reuses `DOCUMENT_SYNC_HEADS`, the same bound `room_scoped_durable`'s own
/// `SCOPE_LOG` document rows already enforce on their head list, as this
/// table's per-(scope, generation) head-set ceiling.
const MAX_ROOM_SCOPED_ADMISSION_HEADS: usize = DOCUMENT_SYNC_HEADS;
/// G10 keeps channel-object ciphertext transport inline-only for the MVP.
/// Bounds the exact largest ciphertext
/// [`hub_crypto::channel_object::encrypt_channel_object`] can ever produce:
/// its own inline-plaintext cap, plus the canonical identity prefix it
/// authenticates ahead of that payload, plus the one-chunk content-container
/// framing overhead (header, encrypted manifest, and AEAD tag) that format
/// always adds. hub-core's own `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES`
/// wire ceiling is derived with this exact same formula from the same
/// underlying plaintext ceiling, so this store can never again durably hold
/// an object the wire cannot also carry; this points at that one
/// already-derived constant instead of restating the arithmetic here a
/// second time.
const MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES: usize = ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES;

/// One channel object to admit: an immutable commitment plus the exact
/// ciphertext bytes it commits to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionObject {
    pub commitment: ChannelObjectCommitment,
    pub ciphertext: Vec<u8>,
}

/// One durable scoped admission batch for exactly one room: every verified
/// operation, channel object and content index row
/// [`Store::commit_room_scoped_admission`] should insert together,
/// atomically. Each operation is a [`VerifiedRoomScopedOperation`] token its
/// caller already proved (ADR 0055 plan slice S46d), so the commit never
/// verifies a signature under the write lock. A sealed channel epoch key is
/// an ordinary operation (ADR 0055 plan slice S27b2, owner decision 26), so
/// it travels in `operations` like any other.
#[derive(Clone, Debug)]
pub struct RoomScopedAdmissionBatch {
    pub room_id: RoomId,
    pub operations: BoundedVec<VerifiedRoomScopedOperation, MAX_ROOM_SCOPED_ADMISSION_OPERATIONS>,
    pub objects: BoundedVec<RoomScopedAdmissionObject, MAX_ROOM_SCOPED_ADMISSION_OBJECTS>,
    /// Content index rows written in the same transaction (ADR 0055 plan slice S46d).
    pub index: RoomScopedIndexDelta,
    /// S6: this batch carries a purge or prune, so the room's durable deletion work is recorded
    /// in the same write as its operations.
    pub deletion_work: bool,
}

/// Per-item admission result: whether this exact item was newly written by
/// this call, or was already durably present (a byte-identical idempotent
/// re-admission).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedAdmissionItem {
    Inserted,
    AlreadyPresent,
}

/// The resulting head set for one (scope, generation) this batch touched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionScopeHeads {
    pub scope_id: RoomScopeId,
    pub generation_id: RoomScopeGenerationId,
    pub heads: Vec<RoomOperationId>,
}

/// One author chain (ADR 0055 plan slice P3): the operations
/// `author_device_id`, at `author_device_generation`, authored for
/// `author_account_id` in the scope `scope_id` of `room_id`, which follow one
/// another by `author_seq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoomScopedAuthorChain {
    pub room_id: RoomId,
    pub scope_id: RoomScopeId,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub author_device_generation: u32,
}

/// Where one [`RoomScopedAuthorChain`] ends (ADR 0055 plan slice P3): its
/// greatest admitted operation, ordered by `author_seq`, then by operation
/// id -- the field order the derived `Ord` compares in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoomScopedAuthorChainTip {
    pub author_seq: u64,
    pub operation_id: RoomOperationId,
}

/// Result of a successful [`Store::commit_room_scoped_admission`] call.
/// `operations`/`objects` are each parallel to the batch's own same-named
/// list, in the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionOutcome {
    mirror_governance_commit: Option<crate::MirrorGovernanceCommit>,
    pub revision: u64,
    pub operations: Vec<RoomScopedAdmissionItem>,
    pub objects: Vec<RoomScopedAdmissionItem>,
    pub heads: Vec<RoomScopedAdmissionScopeHeads>,
}
impl RoomScopedAdmissionOutcome {
    pub fn mirror_governance_commit(&self) -> Option<crate::MirrorGovernanceCommit> {
        self.mirror_governance_commit
    }
}

// Variant order fixes the postcard enum discriminant; this is a hub-store
// internal row shape (not a hub-core canonical body), so it is encoded with
// plain postcard under the checked row frame (`canonical_value`) and decoded
// with the module's own decode-reencode-compare discipline, mirroring
// `room_scoped_durable::StoredDurableDocument`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredChannelObject {
    commitment: ChannelObjectCommitment,
    ciphertext: BoundedBytes<MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES>,
}

/// The row frame version of a stored channel object.
const OBJECT_ROW_VERSION: u16 = 1;
/// A stored channel object's body bound: its bounded ciphertext plus a commitment, which is a
/// few hundred bytes of fixed-size ids and descriptors, far under the slack.
const MAX_OBJECT_ROW_BODY_BYTES: usize = MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES + 4 * 1024;
/// The row frame version of one scope generation's head list.
const HEADS_ROW_VERSION: u16 = 1;
/// A head list's body bound: its postcard length prefix and at most
/// [`MAX_ROOM_SCOPED_ADMISSION_HEADS`] operation ids.
const MAX_HEADS_ROW_BODY_BYTES: usize =
    10 + MAX_ROOM_SCOPED_ADMISSION_HEADS * RoomOperationId::BYTE_LEN;

/// Frames `value`'s postcard body under `version`.
fn encode_framed<T: Serialize>(
    value: &T,
    version: u16,
    maximum: usize,
) -> Result<Vec<u8>, StoreError> {
    let body = postcard::to_allocvec(value).map_err(|_| corrupt())?;
    crate::canonical_value::frame(version, &body, maximum).map_err(|_| corrupt())
}

/// Decodes one framed postcard row, refusing a tail or any non-canonical body.
fn decode_framed<T: Serialize + serde::de::DeserializeOwned>(
    bytes: &[u8],
    version: u16,
    maximum: usize,
) -> Result<T, StoreError> {
    let body = crate::canonical_value::body(bytes, version, maximum).map_err(|_| corrupt())?;
    let (value, rest): (T, _) = postcard::take_from_bytes(body).map_err(|_| corrupt())?;
    if !rest.is_empty() || postcard::to_allocvec(&value).map_err(|_| corrupt())? != body {
        return Err(corrupt());
    }
    Ok(value)
}

fn encode_object_row(row: &StoredChannelObject) -> Result<Vec<u8>, RoomScopedAdmissionError> {
    Ok(encode_framed(
        row,
        OBJECT_ROW_VERSION,
        MAX_OBJECT_ROW_BODY_BYTES,
    )?)
}

fn decode_object_row(bytes: &[u8]) -> Result<StoredChannelObject, RoomScopedAdmissionError> {
    Ok(decode_framed(
        bytes,
        OBJECT_ROW_VERSION,
        MAX_OBJECT_ROW_BODY_BYTES,
    )?)
}

fn encode_heads_row(heads: &[RoomOperationId]) -> Result<Vec<u8>, RoomScopedAdmissionError> {
    Ok(encode_framed(
        &heads,
        HEADS_ROW_VERSION,
        MAX_HEADS_ROW_BODY_BYTES,
    )?)
}

fn decode_heads_row(bytes: &[u8]) -> Result<Vec<RoomOperationId>, RoomScopedAdmissionError> {
    Ok(decode_framed(
        bytes,
        HEADS_ROW_VERSION,
        MAX_HEADS_ROW_BODY_BYTES,
    )?)
}

/// One scope generation's heads in `chain_rows`, the open
/// [`schema::ROOM_SCOPED_CHAIN_ROWS`]; empty before its first admission.
fn read_heads(
    chain_rows: &impl ReadableTable<&'static [u8], &'static [u8]>,
    scope_id: RoomScopeId,
    generation_id: RoomScopeGenerationId,
) -> Result<Vec<RoomOperationId>, RoomScopedAdmissionError> {
    let key = heads_key(scope_id, generation_id);
    let Some(raw) = HEAD_ROWS.get(chain_rows, &key)? else {
        return Ok(Vec::new());
    };
    decode_heads_row(raw.value())
}

fn write_heads_row(
    chain_rows: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    scope_id: RoomScopeId,
    generation_id: RoomScopeGenerationId,
    heads: &[RoomOperationId],
) -> Result<(), RoomScopedAdmissionError> {
    let key = heads_key(scope_id, generation_id);
    let encoded = encode_heads_row(heads)?;
    HEAD_ROWS.insert(chain_rows, &key, &encoded)?;
    Ok(())
}

/// Registers `scope` as known for `room_id`, idempotently. Returns `true`
/// iff this call newly inserted the row (used to decide whether the batch's
/// revision counter must bump).
fn register_scope_in_write(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    scope_id: RoomScopeId,
    scope: &RoomScopeIdBody,
) -> Result<bool, RoomScopedAdmissionError> {
    let key = scope_registry_key(room_id, scope_id);
    let encoded = encode_canonical_body(scope)?;
    let existing: Option<Vec<u8>> = {
        let table = write.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
        table
            .get(key.as_slice())?
            .map(|value| value.value().to_vec())
    };
    match existing {
        Some(bytes) if bytes == encoded => Ok(false),
        Some(_) => Err(RoomScopedAdmissionError::ScopeRegistryConflict { scope_id }),
        None => {
            let mut table = write.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
            table.insert(key.as_slice(), encoded.as_slice())?;
            Ok(true)
        }
    }
}

/// The room's admission revision in `chain_rows`, the open
/// [`schema::ROOM_SCOPED_CHAIN_ROWS`]; `0` before its first admission.
pub(crate) fn room_revision(
    chain_rows: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room_id: RoomId,
) -> Result<u64, StoreError> {
    let Some(raw) = REVISION_ROWS.get(chain_rows, room_id.as_bytes())? else {
        return Ok(0);
    };
    let bytes = <[u8; 8]>::try_from(raw.value()).map_err(|_| corrupt())?;
    Ok(u64::from_be_bytes(bytes))
}

/// Sets the room's admission revision in `chain_rows`, the open
/// [`schema::ROOM_SCOPED_CHAIN_ROWS`].
pub(crate) fn set_room_revision(
    chain_rows: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room_id: RoomId,
    revision: u64,
) -> Result<(), StoreError> {
    REVISION_ROWS.insert(chain_rows, room_id.as_bytes(), &revision.to_be_bytes())
}

/// How many relayed admission commits may wait for the disk before the
/// store wakes its flusher early (ADR 0055 plan slice PB-B; see
/// [`Store::set_relayed_flush_waker`]), so a crash under a burst loses at
/// most about this many of them rather than a whole flush interval's worth.
pub const ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS: u64 = 256;

/// What a store calls when a commit that did not wait for the disk finds it
/// clean, and once [`ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`] relayed commits
/// wait for the disk (ADR 0055 plan slice PB-B; B15): it must only wake the
/// flusher, never block or write, since it runs right after a commit.
pub type RelayedFlushWaker = Arc<dyn Fn() + Send + Sync>;

/// Which of a store's relayed commits are not on disk yet (ADR 0055 plan
/// slice PB-B), and who flushes them. A relayed commit is every commit that
/// does not wait for the disk: a relayed admission's, and the decrypt
/// worker's deferred index rows'. Commits are counted, so an immediately
/// durable commit clears only the relayed commits made before it began,
/// never one that landed after it.
#[derive(Default)]
pub(crate) struct RelayedDurability {
    state: Mutex<RelayedState>,
    waker: Mutex<Option<RelayedFlushWaker>>,
}

#[derive(Default)]
struct RelayedState {
    /// The database generation the counts below speak for (SW-16): see
    /// [`RelayedCommitCounts::epoch`].
    epoch: u64,
    /// Every relayed commit this store made since it opened.
    committed: u64,
    /// How many of those an immediately durable commit put on disk.
    durable: u64,
    /// When the oldest relayed commit not on disk yet was made.
    dirty_since: Option<Instant>,
    /// Every local commit that did not wait for the disk ([`Store::commit_deferred`]) this
    /// store made since it opened: counted apart from the relayed ones, so no delivery
    /// evidence waits for them (SP-4), and put on disk by the same flusher.
    local_committed: u64,
    /// How many of those an immediately durable commit put on disk.
    local_durable: u64,
    /// When the oldest local commit not on disk yet was made.
    local_dirty_since: Option<Instant>,
}

/// The commits that did not wait for the disk made before an immediately
/// durable one began: it puts them all on disk.
#[derive(Clone, Copy)]
struct Covered {
    relayed: u64,
    local: u64,
}

/// SP-4: a store's relayed commits, as [`Store::relayed_commit_counts`]
/// reads them at one instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayedCommitCounts {
    /// The database generation the counts speak for. It moves on when the
    /// store opens its database again in place after an I/O error (SW-16,
    /// `crate::database_handle`), which reads the file as the last durable
    /// commit left it: every relayed commit not on disk then is gone, so a
    /// count taken in an earlier epoch never reaches the disk, whatever
    /// `durable` says later.
    pub epoch: u64,
    /// Every relayed commit the store made since it opened.
    pub committed: u64,
    /// How many of those an immediately durable commit put on disk.
    pub durable: u64,
}

impl RelayedDurability {
    fn state(&self) -> std::sync::MutexGuard<'_, RelayedState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many relayed and local deferred commits were made so far: read
    /// while a write transaction is open, every one of them is in it (redb
    /// has one writer).
    fn committed(&self) -> Covered {
        let state = self.state();
        Covered {
            relayed: state.committed,
            local: state.local_committed,
        }
    }

    /// One local commit that did not wait for the disk landed: the store
    /// holds local rows off the disk since then, if it did not already. B15:
    /// the flusher is woken when it was clean.
    fn note_local(&self) {
        let wake = {
            let mut state = self.state();
            state.local_committed += 1;
            let clean = state.local_dirty_since.is_none() && state.dirty_since.is_none();
            state.local_dirty_since.get_or_insert_with(Instant::now);
            clean
        };
        if wake {
            self.wake();
        }
    }

    /// One relayed commit landed: the store is dirty since then, if it was
    /// not already, and the flusher is woken when it was clean (B15) and
    /// when this commit makes [`ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`]
    /// waiting.
    fn note_relayed(&self) {
        let wake = {
            let mut state = self.state();
            state.committed += 1;
            let clean = state.dirty_since.is_none() && state.local_dirty_since.is_none();
            state.dirty_since.get_or_insert_with(Instant::now);
            clean || state.committed - state.durable == ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS
        };
        if wake {
            self.wake();
        }
    }

    /// Calls the flusher's waker, if one is registered.
    fn wake(&self) {
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }

    /// SW-16: the store opened its database again as generation `epoch`,
    /// losing every relayed commit not on disk yet: the counts speak for the
    /// new epoch from now on. Returns the flusher's waker, to call once the
    /// store's own handling of the reopen is done.
    pub(crate) fn reopened(&self, epoch: u64) -> Option<RelayedFlushWaker> {
        self.state().epoch = epoch;
        self.waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// An immediately durable commit landed, carrying the `covered` relayed
    /// and local commits to disk with it.
    fn note_durable(&self, covered: Covered) {
        let mut state = self.state();
        state.durable = state.durable.max(covered.relayed);
        if state.durable == state.committed {
            state.dirty_since = None;
        }
        state.local_durable = state.local_durable.max(covered.local);
        if state.local_durable == state.local_committed {
            state.local_dirty_since = None;
        }
    }
}

#[cfg(test)]
impl Store {
    /// Test-only: how many local commits that did not wait for the disk
    /// ([`Self::commit_deferred`]) no durable commit carried yet.
    pub(crate) fn local_deferred_off_disk_for_test(&self) -> u64 {
        let state = self.relayed_durability.state();
        state.local_committed - state.local_durable
    }
}

/// Commits `write`, configured to defer durability, and records it as one
/// more relayed commit off the disk (ADR 0055 plan slice PB-B).
pub(crate) fn commit_deferred_write(
    store: &Store,
    write: redb::WriteTransaction,
) -> Result<(), RoomScopedAdmissionError> {
    write.commit()?;
    store.relayed_durability.note_relayed();
    Ok(())
}

impl Store {
    /// A write transaction on disk before its commit returns, with every commit before it
    /// (two-phase, quick repair).
    #[cfg_attr(feature = "swarm-hooks", track_caller)]
    pub(crate) fn begin_durable_write(&self) -> Result<redb::WriteTransaction, StoreError> {
        crate::durable_write(&self.database())
    }

    /// Commits a [`Self::begin_durable_write`] write and records that it put every relayed
    /// commit made before it on disk, so the relayed flusher does not fsync again.
    pub(crate) fn commit_durable(&self, write: redb::WriteTransaction) -> Result<(), StoreError> {
        let covered = self.relayed_durability.committed();
        write.commit()?;
        self.relayed_durability.note_durable(covered);
        Ok(())
    }

    /// Commits `write` without waiting for the disk (redb's `Durability::None`), as a local
    /// deferred commit: every later read sees it at once, and the relayed flusher puts it on
    /// disk within its interval ([`Self::flush_relayed_admissions`]), so a crash loses at most
    /// that much of it. For small local rows that move often and may lose their last second,
    /// which an fsync each would cost more than they are worth. It is no relayed commit: no
    /// delivery evidence waits for it (SP-4).
    pub(crate) fn commit_deferred(
        &self,
        mut write: redb::WriteTransaction,
    ) -> Result<(), StoreError> {
        write.set_durability(redb::Durability::None)?;
        write.commit()?;
        self.relayed_durability.note_local();
        Ok(())
    }
}

/// Commits `write`, configured immediately durable, and records that it put
/// every relayed commit made before it on disk (ADR 0055 plan slice PB-B).
pub(crate) fn commit_durable_write(
    store: &Store,
    write: redb::WriteTransaction,
) -> Result<(), RoomScopedAdmissionError> {
    let covered = store.relayed_durability.committed();
    write.commit()?;
    store.relayed_durability.note_durable(covered);
    Ok(())
}

/// How durable one scoped admission write transaction is made (ADR 0055 plan
/// slice P1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScopedCommitDurability {
    /// On disk before the commit returns, with every earlier commit.
    Immediate,
    /// Visible to every later read at once, but on disk only once a later
    /// commit to this store returns immediately durable -- redb's
    /// `Durability::None`, which a crash loses until then.
    Deferred,
}

#[cfg(test)]
thread_local! {
    /// Test-only: the durability of every scoped admission write transaction
    /// this thread configured, in order, since the last
    /// [`take_commit_durabilities`].
    static COMMIT_DURABILITIES: std::cell::RefCell<Vec<ScopedCommitDurability>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Test-only: what [`COMMIT_DURABILITIES`] recorded on this thread, starting
/// the record afresh.
#[cfg(test)]
fn take_commit_durabilities() -> Vec<ScopedCommitDurability> {
    COMMIT_DURABILITIES.take()
}

#[cfg(test)]
thread_local! {
    /// Test-only: how many `ROOM_SCOPED_ADMISSION_SCOPES` rows
    /// [`Store::room_scoped_known_rooms`] read on this thread since the last
    /// [`take_known_rooms_rows_read`].
    static KNOWN_ROOMS_ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Test-only: what [`KNOWN_ROOMS_ROWS_READ`] counted on this thread, starting
/// the count afresh.
#[cfg(test)]
fn take_known_rooms_rows_read() -> usize {
    KNOWN_ROOMS_ROWS_READ.take()
}

pub(crate) fn configure_durable_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), RoomScopedAdmissionError> {
    configure_write(write, ScopedCommitDurability::Immediate)
}

/// A write transaction that does not wait for the disk, as a relayed
/// admission's (see [`ScopedCommitDurability::Deferred`]).
pub(crate) fn configure_deferred_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), RoomScopedAdmissionError> {
    configure_write(write, ScopedCommitDurability::Deferred)
}

fn configure_write(
    write: &mut redb::WriteTransaction,
    durability: ScopedCommitDurability,
) -> Result<(), RoomScopedAdmissionError> {
    let redb_durability = match durability {
        ScopedCommitDurability::Immediate => redb::Durability::Immediate,
        ScopedCommitDurability::Deferred => redb::Durability::None,
    };
    write.set_durability(redb_durability)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    #[cfg(test)]
    COMMIT_DURABILITIES.with_borrow_mut(|durabilities| durabilities.push(durability));
    Ok(())
}

/// Flips the last byte of the row at `key` in `table`, if present. Used only
/// to exercise [`AdmissionFault`] from this module's own unit tests.
fn corrupt_row(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&[u8], &[u8]>,
    key: &[u8],
) -> Result<(), RoomScopedAdmissionError> {
    let mut table = write.open_table(table)?;
    let Some(mut bytes) = table.get(key)?.map(|value| value.value().to_vec()) else {
        return Ok(());
    };
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    table.insert(key, bytes.as_slice())?;
    Ok(())
}

/// Test-only fault-injection target for the stable re-read that follows each
/// newly inserted operation row. [`commit_room_scoped_admission_inner`] is
/// always called with `None` from [`Store::commit_room_scoped_admission`] --
/// no production caller can construct any other variant. The other variant
/// exists only so this module's own unit tests can corrupt an already-written
/// row, inside the same open write transaction, immediately after it is
/// written and before its stable re-read runs, proving that a failure well
/// into the batch still rolls back the whole transaction rather than only
/// ever running against an empty one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdmissionFault {
    None,
    /// Corrupts the first newly inserted operation row right after it is
    /// written.
    CorruptFirstOperation,
}

/// The memory the closure cache may hold: 48 MiB on a desktop, 16 MiB on a phone. One full
/// scope (10,000 operations of about 1 KB) takes about 11 MiB, so a phone keeps one.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const ROOM_SCOPED_CLOSURE_CACHE_BYTES: usize = 48 * 1024 * 1024;
#[cfg(any(target_os = "android", target_os = "ios"))]
const ROOM_SCOPED_CLOSURE_CACHE_BYTES: usize = 16 * 1024 * 1024;
/// What one cached operation costs beside its stored row: its map node and key.
const CACHED_OPERATION_OVERHEAD_BYTES: usize = 128;

/// One [`RoomScopedClosureCache`] entry: the exact decoded closure
/// [`Store::room_scoped_admission_operations`] would compute uncached for
/// `heads`, plus a monotonic "last touched" tick
/// [`RoomScopedClosureCache::evict_to_fit`] uses to pick a least-recently-used
/// entry when the cache is over its bound.
struct CachedRoomScopedClosure {
    /// The exact heads this closure was computed for, in the same sorted
    /// order [`Store::room_scoped_heads`] always returns (it is itself
    /// always built from a `BTreeSet`, see `commit_batch_in_transaction`) --
    /// equal to a fresh read's heads iff nothing new has been admitted for
    /// this scope since.
    heads: Vec<RoomOperationId>,
    operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    /// What the operations above cost in memory, as measured when they were decoded.
    bytes: usize,
    touched_at: u64,
}

/// [`Store`]'s in-memory cache of decoded scoped-admission closures (ADR
/// 0055, plan slice S28a): see the module doc comment for the freshness
/// argument and [`Store::room_scoped_admission_operations`] for how it is
/// used. Reachable only through [`Store`]'s own `room_scoped_closure_cache`
/// field, behind its `Mutex` -- every method here takes `&mut self` (or
/// `&self` for a pure snapshot read) and assumes exclusive access; none of
/// them ever perform redb I/O, so holding that `Mutex` across any one of
/// these calls is always safe and always brief.
pub(crate) struct RoomScopedClosureCache {
    entries: BTreeMap<(RoomScopeId, RoomScopeGenerationId), CachedRoomScopedClosure>,
    /// Sum of every entry's `bytes`, kept in lockstep with `entries` by
    /// every method that inserts or removes one rather than recomputed on
    /// demand, since [`Self::evict_to_fit`] needs it on every insert.
    total_bytes: usize,
    /// One past the most recently assigned `touched_at`. Wraps rather than
    /// panics on overflow; in practice a `u64` tick never wraps within one
    /// process's lifetime.
    next_tick: u64,
    /// The bound [`Self::evict_to_fit`] enforces. Always
    /// [`ROOM_SCOPED_CLOSURE_CACHE_BYTES`] in production (see `Default`,
    /// below); a smaller value only ever comes from this module's own tests,
    /// so eviction can be exercised without actually admitting tens of
    /// megabytes of operations.
    capacity_bytes: usize,
    /// SW-16 (review HIGH-1): the database generation the entries were read
    /// from. A reopen loses the operations relayed commits had not put on
    /// disk, which breaks the "never removed" argument the module doc makes,
    /// so it empties the cache ([`Self::reopened`]), and a closure read
    /// across it is not stored ([`Store::room_scoped_admission_operations`]).
    epoch: u64,
}

impl Default for RoomScopedClosureCache {
    fn default() -> Self {
        Self::with_capacity(ROOM_SCOPED_CLOSURE_CACHE_BYTES)
    }
}

impl RoomScopedClosureCache {
    fn with_capacity(capacity_bytes: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            total_bytes: 0,
            next_tick: 0,
            capacity_bytes,
            epoch: 0,
        }
    }

    /// SW-16: the store opened its database again as generation `epoch`;
    /// every entry may hold operations it lost.
    pub(crate) fn reopened(&mut self, epoch: u64) {
        self.entries.clear();
        self.total_bytes = 0;
        self.epoch = epoch;
    }

    /// Drops every cached closure; the next read of a scope walks its rows again. Keeps the
    /// epoch: a reopen across a release is still caught by `Store::store_closure`.
    pub(crate) fn release(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    fn bump_tick(&mut self) -> u64 {
        self.next_tick = self.next_tick.wrapping_add(1);
        self.next_tick
    }

    /// `Some(operations)`, in ascending operation-id order, iff this scope
    /// and generation is cached for exactly `heads` -- the DAG-exactness
    /// fast path described in the module doc comment: a hit never touches
    /// redb. Counts as a use for LRU purposes whether or not it hits, so a
    /// scope a caller keeps asking about is never evicted just because its
    /// heads happen to keep moving.
    fn hit(
        &mut self,
        key: (RoomScopeId, RoomScopeGenerationId),
        heads: &[RoomOperationId],
    ) -> Option<Vec<SignedRoomScopedOperation>> {
        let tick = self.bump_tick();
        let entry = self.entries.get_mut(&key)?;
        if entry.heads.as_slice() != heads {
            return None;
        }
        entry.touched_at = tick;
        Some(entry.operations.values().cloned().collect())
    }

    /// A cheap owned snapshot of whatever this scope and generation
    /// currently holds (empty if nothing is cached yet), for a caller about
    /// to extend it with a delta walk outside this cache's lock -- see
    /// [`Store::room_scoped_admission_operations`].
    fn base_for_delta(
        &self,
        key: (RoomScopeId, RoomScopeGenerationId),
    ) -> (BTreeMap<RoomOperationId, SignedRoomScopedOperation>, usize) {
        self.entries
            .get(&key)
            .map(|entry| (entry.operations.clone(), entry.bytes))
            .unwrap_or_default()
    }

    /// Evicts least-recently-used entries until `incoming` more bytes fit
    /// under `capacity_bytes`, or nothing is left to evict. `entries.len()`
    /// is bounded by the number of distinct scopes ever cached, not by
    /// `capacity_bytes`, so this scan-based choice of the minimum
    /// `touched_at` -- rather than a proper O(1) LRU list -- is a
    /// deliberately simple trade-off for an in-memory accelerator of this
    /// scale.
    fn evict_to_fit(&mut self, incoming: usize) {
        while self.total_bytes.saturating_add(incoming) > self.capacity_bytes {
            let Some(&lru_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.touched_at)
                .map(|(key, _)| key)
            else {
                break;
            };
            self.evict(lru_key);
        }
    }

    /// Replaces (or freshly inserts) this scope and generation's cached
    /// closure, evicting other least-recently-used entries first if
    /// needed. A no-op, leaving any existing entry for `key` untouched, if
    /// its `bytes` alone are already over `capacity_bytes`: an entry that
    /// big is simply never cached (caching it would immediately evict
    /// everything else this device is talking to for a single oversized
    /// scope), but a smaller, stale entry already there is left in place
    /// rather than discarded for no benefit -- it remains a valid, cheaper
    /// delta base for the next call.
    fn store(
        &mut self,
        key: (RoomScopeId, RoomScopeGenerationId),
        heads: Vec<RoomOperationId>,
        operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
        bytes: usize,
    ) {
        if bytes > self.capacity_bytes {
            return;
        }
        self.evict(key);
        self.evict_to_fit(bytes);
        let tick = self.bump_tick();
        self.total_bytes += bytes;
        self.entries.insert(
            key,
            CachedRoomScopedClosure {
                heads,
                operations,
                bytes,
                touched_at: tick,
            },
        );
    }

    /// Drops this scope and generation's cached entry, if any. Used both by
    /// [`Self::store`] (to replace an entry cleanly) and directly by
    /// [`Store::room_scoped_admission_operations`] when a delta walk proves
    /// the cached assumption no longer holds.
    fn evict(&mut self, key: (RoomScopeId, RoomScopeGenerationId)) {
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes -= old.bytes;
        }
    }

    /// Forgets every generation of `scope_id`.
    fn evict_scope(&mut self, scope_id: RoomScopeId) {
        let keys: Vec<_> = self
            .entries
            .keys()
            .filter(|(scope, _)| *scope == scope_id)
            .copied()
            .collect();
        for key in keys {
            self.evict(key);
        }
    }
}

#[cfg(test)]
impl RoomScopedClosureCache {
    fn contains(&self, key: (RoomScopeId, RoomScopeGenerationId)) -> bool {
        self.entries.contains_key(&key)
    }

    fn total(&self) -> usize {
        self.total_bytes
    }
}

/// Extends `cached` with every operation reachable from `new_heads` that
/// `cached` does not already hold: a depth-first walk over each newly
/// discovered operation's direct dependencies, stopping the instant it
/// meets an operation `cached` (or this same walk, earlier in its own pass)
/// already has. Point lookups reuse `room_scoped_durable`'s own
/// `decode_operation_row`/`direct_dependencies` against one read
/// transaction with the durable operations table opened exactly once --
/// unlike [`Store::room_scoped_durable_closure`], this never builds that
/// function's disk-backed scratch database, since a delta walk only ever
/// needs to visit the operations a fresh head set adds (typically a
/// handful per call), not bound the memory of a whole from-genesis
/// traversal the way that other callers of that closure need (see the
/// module doc comment).
///
/// A cycle -- impossible in a well-formed causal DAG, so only reachable
/// through a corrupted or hand-edited store -- cannot make this walk loop
/// forever: every operation id is pushed and, once popped, is always either
/// already resolved (in `cached` or `delta`, so skipped) or freshly decoded
/// into `delta`, so each one is decoded at most once and the walk still
/// terminates, just with a closure that (like the uncached path's own
/// cycle handling) reflects however far it got.
///
/// `work_limit` bounds the *resulting* closure -- `cached.len()` plus every
/// operation this call decodes -- the same total
/// [`Store::room_scoped_durable_closure`] bounds for a fresh computation of
/// the same heads, not just the delta this call happens to walk; exceeding
/// it returns the identical
/// [`room_scoped_durable::RoomScopedDurableStoreError::WorkLimit`] the
/// uncached path returns, before decoding the operation that would have
/// crossed it.
///
/// Returns
/// [`room_scoped_durable::RoomScopedDurableStoreError::MissingOperation`] if
/// some operation this walk needs -- one of `new_heads` itself, or one of
/// their ancestors not already in `cached` -- has no durable row and is not
/// absent by design ([`room_scoped_held_from`]: such an operation is a leaf
/// the walk does not continue past, and is not part of the result).
/// [`Store::room_scoped_admission_operations`] treats that as proof
/// `cached` no longer describes a valid prefix of this scope's history
/// (this protocol's own G6/no-pruning invariant means that should never
/// happen; this exists only so a corrupted or externally rewritten store
/// fails safe instead of silently serving a wrong answer) and falls back to
/// the uncached path instead of propagating it.
fn room_scoped_closure_delta(
    store: &Store,
    scope_id: RoomScopeId,
    new_heads: &[RoomOperationId],
    cached: &BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    work_limit: u64,
) -> Result<
    (BTreeMap<RoomOperationId, SignedRoomScopedOperation>, usize),
    room_scoped_durable::RoomScopedDurableStoreError,
> {
    let mut delta: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    let mut delta_bytes = 0_usize;
    let mut stack: Vec<RoomOperationId> = new_heads.to_vec();
    // M3: dependencies a walk may meet missing by design.
    let mut optional: BTreeSet<RoomOperationId> = BTreeSet::new();

    let read = store.database().begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;

    while let Some(operation_id) = stack.pop() {
        if cached.contains_key(&operation_id) || delta.contains_key(&operation_id) {
            continue;
        }
        if (cached.len() + delta.len()) as u64 >= work_limit {
            return Err(room_scoped_durable::RoomScopedDurableStoreError::WorkLimit);
        }
        let key = operation_key(scope_id, operation_id);
        let Some(raw) = table.get(key.as_slice())? else {
            if optional.contains(&operation_id)
                || room_scoped_held_from::absent_by_design(&read, scope_id, operation_id)?
            {
                continue;
            }
            return Err(
                room_scoped_durable::RoomScopedDurableStoreError::MissingOperation { operation_id },
            );
        };
        // Read the row's size before the guard is dropped.
        let row_bytes = raw
            .value()
            .len()
            .saturating_add(CACHED_OPERATION_OVERHEAD_BYTES);
        let operation =
            room_scoped_durable::decode_operation_row(raw.value(), scope_id, operation_id)?;
        #[cfg(test)]
        store
            .room_scoped_closure_rows_decoded
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        optional.extend(room_scoped_durable::optional_dependencies(&operation));
        stack.extend(room_scoped_durable::direct_dependencies(&operation));
        delta.insert(operation_id, operation);
        delta_bytes = delta_bytes.saturating_add(row_bytes);
    }

    Ok((delta, delta_bytes))
}

fn prune_in_write(
    write: &redb::WriteTransaction,
    scope_id: RoomScopeId,
    operation_ids: &[RoomOperationId],
    index: &RoomScopedIndexDelta,
) -> Result<(), RoomScopedAdmissionError> {
    {
        let mut table = write.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
        for &operation_id in operation_ids {
            table.remove(operation_key(scope_id, operation_id).as_slice())?;
        }
    }
    apply_index_delta_in_write(write, index)
}

impl Store {
    /// Durably inserts one room's admission batch in a single write
    /// transaction: every operation token is inserted through
    /// `room_scoped_durable`'s own crate-private helpers (idempotent for a
    /// byte-identical re-admission; a conflicting copy is a typed error),
    /// trusting the check its token already carries; each newly admitted
    /// operation is added to its scope's current head set and, once the
    /// whole batch is in, every such operation's causal parents and
    /// predecessor are retired from it, so the batch's order does not
    /// matter, and the head-set bound applies to the result; every channel
    /// object's commitment shape and ciphertext hash/length are checked
    /// before it is stored; every put and delete of the batch's index delta
    /// is applied (ADR 0055 plan slice S46d); and the room's scoped revision
    /// counter is bumped exactly once iff an operation or object changed
    /// anything -- index rows alone never bump it. A sealed channel epoch key
    /// is an ordinary operation (ADR 0055 plan slice S27b2, owner decision
    /// 26), admitted through the same operation path as any other. Any
    /// failure aborts the whole transaction: nothing from this batch is ever
    /// partially durable. The batch is on disk, with every commit before it,
    /// once this returns. Each newly inserted operation also raises its
    /// author chain's tip (ADR 0055 plan slice P3,
    /// [`Self::room_scoped_author_chain_tip`]) in the same transaction.
    pub fn commit_room_scoped_admission(
        &self,
        batch: &RoomScopedAdmissionBatch,
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        commit_room_scoped_admission_inner(self, batch, work_limit, AdmissionFault::None)
    }

    /// [`Self::commit_room_scoped_admission`] for the message a send request
    /// commits (FE-02): the same write drops the request's unsent row and
    /// keeps `receipt` as its answer. A request that committed already is
    /// refused with [`crate::PendingSendError::AlreadySent`] and writes
    /// nothing, so no request commits a second message.
    pub fn commit_room_scoped_admission_completing_send(
        &self,
        batch: &RoomScopedAdmissionBatch,
        work_limit: u64,
        request: crate::PendingSendRequest,
        receipt: crate::SendReceipt,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        check_work_limit(batch, work_limit)?;
        let prepared = prepare_admission_batch(batch)?;
        let mut write = self.database().begin_write()?;
        configure_durable_write(&mut write)?;
        let committed = commit_batch_in_transaction(&write, &prepared, AdmissionFault::None)
            .and_then(|outcome| {
                crate::pending_sends::complete_pending_send_in_write(&write, request, receipt)?;
                Ok(outcome)
            });
        match committed {
            Ok(outcome) => {
                commit_durable_write(self, write)?;
                if !batch.index.is_empty()
                    || outcome
                        .operations
                        .iter()
                        .chain(&outcome.objects)
                        .any(|item| *item == RoomScopedAdmissionItem::Inserted)
                {
                    self.note_mirror_source_change(Some(batch.room_id));
                }
                Ok(outcome)
            }
            Err(error) => Err(error),
        }
    }

    /// [`Self::commit_room_scoped_admission`] for a join acceptance this device admits as the
    /// join's issuer (M17): the same write records that it owes `joiner` the join's key seals,
    /// so a crash before they commit leaves the debt for the next start to pay
    /// ([`Self::room_scoped_owed_join_seals`]).
    pub fn commit_room_scoped_join_acceptance(
        &self,
        batch: &RoomScopedAdmissionBatch,
        work_limit: u64,
        joiner: AccountId,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        check_work_limit(batch, work_limit)?;
        let prepared = prepare_admission_batch(batch)?;
        let mut write = self.database().begin_write()?;
        configure_durable_write(&mut write)?;
        let outcome = commit_batch_in_transaction(&write, &prepared, AdmissionFault::None)?;
        crate::room_scoped_owed_join_seals::owe_in_write(&write, batch.room_id, joiner)?;
        commit_durable_write(self, write)?;
        if outcome
            .operations
            .contains(&RoomScopedAdmissionItem::Inserted)
            || !batch.index.is_empty()
        {
            self.note_mirror_source_change(Some(batch.room_id));
        }
        Ok(outcome)
    }

    /// Local attachment-origin admission and its exact own custody commit in
    /// one writer. The caller retains a verified filesystem TempTag throughout.
    pub fn commit_room_scoped_attachment_origin(
        &self,
        batch: &RoomScopedAdmissionBatch,
        work_limit: u64,
        now_ms: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        check_work_limit(batch, work_limit)?;
        if batch.operations.len() != 1 || !batch.objects.is_empty() {
            return Err(RoomScopedAdmissionError::InvalidAttachmentCustody);
        }
        let token = &batch.operations.as_slice()[0];
        let operation = token.operation();
        let authority = token.account_authority_commitment();
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(operation)
                .map_err(|_| RoomScopedAdmissionError::InvalidAttachmentCustody)?;
        if publication.kind != hub_core::channel_publication::ChannelPublicationKind::ATTACHMENT {
            return Err(RoomScopedAdmissionError::InvalidAttachmentCustody);
        }
        let binding = &publication.commitment.binding;
        let _identity_guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let identity = crate::identity_init::current_identity_marker(self)?
            .ok_or(RoomScopedAdmissionError::InvalidAttachmentCustody)?;
        let body = &operation.unsigned.id_body;
        if identity.account_id() != body.author_account_id
            || identity.device_id() != body.author_device_id
            || identity.device_generation() != body.author_device_generation
        {
            return Err(RoomScopedAdmissionError::InvalidAttachmentCustody);
        }
        let prepared = prepare_admission_batch(batch)?;
        let mut write = self.database().begin_write()?;
        configure_durable_write(&mut write)?;
        // The signature token proves its exact original; current authority
        // must still match inside this owner-creating writer.
        if authority.account_id != identity.account_id()
            || body.author_manifest_id != authority.target_manifest_id
            || crate::governance::persisted_frontier_in_write(&write, identity.account_id())?
                .as_slice()
                != authority.target_governance_heads.as_slice()
        {
            return Err(RoomScopedAdmissionError::InvalidAttachmentCustody);
        }
        let key = crate::PhysicalBlobKey::from_bytes(*binding.ciphertext_blob_hash.as_bytes());
        // Staging already registered these exact imported bytes as unowned.
        // Admission cannot create fictional custody from an original alone.
        crate::physical_blobs::transaction::require_exact_record_in_write(
            &write,
            key,
            binding.ciphertext_bytes,
        )?;
        let outcome = commit_batch_in_transaction(&write, &prepared, AdmissionFault::None)?;
        let owner = crate::PhysicalBlobOwner {
            kind: crate::PhysicalBlobOwnerKind::ScopedAttachment(binding.content_id),
        };
        let mut budget_after = None;
        if outcome.operations.as_slice() == [RoomScopedAdmissionItem::Inserted] {
            // Test 0.0.1 #27: the staged record carries the stage's clock
            // reading, which may be later than `now_ms` when the clock
            // stepped back since; that is no reason to refuse the upload's
            // owner as a time regression, as an own DM upload's is not.
            let owned_at_ms =
                crate::physical_blobs::transaction::effective_now_in_write(&write, key, now_ms)?;
            let (record, applied) = crate::physical_blobs::transaction::add_owner_in_write(
                &write,
                key,
                binding.ciphertext_bytes,
                owner,
                owned_at_ms,
            )?;
            if applied != crate::PhysicalBlobApply::Duplicate {
                budget_after = self.make_room_in_write(
                    &write,
                    binding.ciphertext_bytes,
                    record.last_used_at_ms,
                    Some(key),
                    false,
                )?;
            }
        } else if !crate::physical_blobs::transaction::has_exact_owner_in_write(
            &write, key, &owner,
        )? {
            // A duplicate can preserve exact existing custody, never
            // resurrect it or bless missing/wrong-size physical metadata.
            return Err(RoomScopedAdmissionError::InvalidAttachmentCustody);
        }
        commit_durable_write(self, write)?;
        self.note_budget_commit(budget_after);
        self.note_mirror_source_change(Some(batch.room_id));
        Ok(outcome)
    }

    /// [`Self::commit_room_scoped_admission`] for operations this device
    /// received from peers rather than authored (ADR 0055 plan slice P1),
    /// committed without waiting for the disk: every later read sees the
    /// batch at once, but it reaches the disk only with the next immediately
    /// durable commit to this store -- this device's own next authored
    /// operation, any other durable write, the flusher's next flush
    /// ([`Self::flush_relayed_admissions`], plan slice PB-B), or the store
    /// closing cleanly. The store is dirty from then on
    /// ([`Self::relayed_dirty_since`]).
    ///
    /// A crash before then loses the batch, and only relayed batches like it:
    /// redb commits in order, so an immediately durable commit keeps every
    /// commit before it, and nothing durable can refer to a lost operation.
    /// That is safe because a relayed operation is never this device's only
    /// copy -- a peer sent it, and the peer's heads and digests bring it
    /// back, at the latest on the first round of the next session.
    pub fn commit_room_scoped_relayed_admission(
        &self,
        batch: &RoomScopedAdmissionBatch,
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        check_work_limit(batch, work_limit)?;
        let prepared = prepare_admission_batch(batch)?;
        let mut write = self.database().begin_write()?;
        match commit_batch_in_transaction(&write, &prepared, AdmissionFault::None) {
            Ok(outcome) => {
                configure_deferred_write(&mut write)?;
                commit_deferred_write(self, write)?;
                if !batch.index.is_empty()
                    || outcome
                        .operations
                        .iter()
                        .chain(&outcome.objects)
                        .any(|item| *item == RoomScopedAdmissionItem::Inserted)
                {
                    self.note_mirror_source_change(Some(batch.room_id));
                }
                Ok(outcome)
            }
            Err(error) => Err(error),
        }
    }

    /// The current head set for one scope's generation: the strictly sorted,
    /// bounded set of operation IDs no admitted operation in this scope
    /// names as a causal parent or predecessor. Empty iff nothing has ever
    /// been admitted for this (scope, generation).
    pub fn room_scoped_heads(
        &self,
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
    ) -> Result<Vec<RoomOperationId>, RoomScopedAdmissionError> {
        let read = self.database().begin_read()?;
        read_heads(
            &read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            scope_id,
            generation_id,
        )
    }

    /// The room's current scoped revision, or `0` if nothing has ever been
    /// admitted for it.
    pub fn room_scoped_revision(&self, room_id: RoomId) -> Result<u64, RoomScopedAdmissionError> {
        let read = self.database().begin_read()?;
        Ok(room_revision(
            &read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?,
            room_id,
        )?)
    }

    /// When the oldest relayed admission this store has not put on disk yet
    /// was committed (ADR 0055 plan slice PB-B), `None` while every one is on
    /// disk: an immediately durable commit clears it, and so does
    /// [`Self::flush_relayed_admissions`].
    pub fn relayed_dirty_since(&self) -> Option<Instant> {
        self.relayed_durability.state().dirty_since
    }

    /// Whether anything waits for the relayed flusher
    /// ([`Self::flush_relayed_admissions`]): a relayed commit not on disk
    /// ([`Self::relayed_dirty_since`]), a local commit that did not wait for
    /// the disk ([`Self::commit_deferred`]), or delivery watermarks held in
    /// memory (`crate::room_scoped_delivery`).
    pub fn relayed_flush_pending(&self) -> bool {
        let local = {
            let state = self.relayed_durability.state();
            state.dirty_since.is_some() || state.local_dirty_since.is_some()
        };
        local || self.room_scoped_delivery_buffer.may_hold_raises()
    }

    /// How many relayed admission commits wait for the disk (ADR 0055 plan
    /// slice PB-B).
    pub fn relayed_unflushed_commits(&self) -> u64 {
        let state = self.relayed_durability.state();
        state.committed - state.durable
    }

    /// SP-4: how many relayed commits this store made since it opened, and
    /// how many of them an immediately durable commit put on disk. Whatever a
    /// read now sees of relayed commits is on disk once `durable` reaches
    /// `committed` as it is now, in the same epoch.
    pub fn relayed_commit_counts(&self) -> RelayedCommitCounts {
        let state = self.relayed_durability.state();
        RelayedCommitCounts {
            epoch: state.epoch,
            committed: state.committed,
            durable: state.durable,
        }
    }

    /// SP-4: whether a flusher registered its waker
    /// ([`Self::set_relayed_flush_waker`]), so relayed commits reach the disk
    /// without anyone else asking.
    pub fn relayed_flusher_registered(&self) -> bool {
        self.relayed_durability
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Registers `waker`, replacing any earlier one, to be called once
    /// [`ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`] relayed commits wait for the
    /// disk (ADR 0055 plan slice PB-B).
    pub fn set_relayed_flush_waker(&self, waker: RelayedFlushWaker) {
        *self
            .relayed_durability
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(waker);
    }

    /// Removes `waker` if it is still the registered one (ADR 0055 plan
    /// slice PB-B), so a flusher that stops never removes the waker of one
    /// that started after it.
    pub fn clear_relayed_flush_waker(&self, waker: &RelayedFlushWaker) {
        let mut registered = self
            .relayed_durability
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if registered
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, waker))
        {
            *registered = None;
        }
    }

    /// Puts every relayed admission and local deferred commit made so far on
    /// disk (ADR 0055 plan slice PB-B), with the delivery watermarks held in
    /// memory: one write transaction committed immediately durable, two-phase
    /// and with quick repair, as every durable scoped write is, holding only
    /// those watermarks. redb 4.1 begins every write transaction from the
    /// latest root, non-durable commits included, and its durable commit
    /// fsyncs the pages those commits wrote before it writes a header naming
    /// that root, so this commit persists them all. Returns whether anything
    /// waited ([`Self::relayed_flush_pending`]); otherwise it writes nothing.
    pub fn flush_relayed_admissions(&self) -> Result<bool, RoomScopedAdmissionError> {
        let deferred = {
            let state = self.relayed_durability.state();
            state.dirty_since.is_some() || state.local_dirty_since.is_some()
        };
        let queued = self.room_scoped_delivery_buffer.lock().since().is_some();
        if !deferred && !queued {
            return Ok(false);
        }
        self.flush_all_to_disk()?;
        Ok(true)
    }

    /// Puts everything committed so far on disk now, whether or not a commit is counted as
    /// waiting: for an app about to be suspended, which may be killed without notice.
    pub fn flush_all_to_disk(&self) -> Result<(), RoomScopedAdmissionError> {
        let mut delivery = self.room_scoped_delivery_buffer.lock();
        let mut write = self.database().begin_write()?;
        configure_durable_write(&mut write)?;
        delivery.write_in(&write)?;
        commit_durable_write(self, write)?;
        delivery.clear();
        Ok(())
    }

    /// Where `chain` ends: the greatest operation, by `author_seq` and then
    /// by operation id, that an admission commit inserted into it, or `None`
    /// when none has (ADR 0055 plan slice P3). One point read, however long
    /// the chain. Only an admission commit maintains it, so an operation some
    /// other path put in the durable table is never counted.
    pub fn room_scoped_author_chain_tip(
        &self,
        chain: &RoomScopedAuthorChain,
    ) -> Result<Option<RoomScopedAuthorChainTip>, RoomScopedAdmissionError> {
        let key = author_chain_tip_key(chain);
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?;
        let tip = AUTHOR_TIP_ROWS
            .get(&table, &key)?
            .map(|value| decode_author_chain_tip(value.value()))
            .transpose()?;
        Ok(tip)
    }

    /// One durable channel object by its commitment digest, alongside the
    /// exact ciphertext bytes admitted for it.
    pub fn room_scoped_object(
        &self,
        object_id: ChannelObjectCommitmentDigest,
    ) -> Result<Option<RoomScopedAdmissionObject>, RoomScopedAdmissionError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)?;
        let Some(raw) = table.get(object_id.as_bytes().as_slice())? else {
            return Ok(None);
        };
        let row = decode_object_row(raw.value())?;
        if derive_channel_object_commitment_digest(&row.commitment)? != object_id {
            return Err(corrupt().into());
        }
        Ok(Some(RoomScopedAdmissionObject {
            commitment: row.commitment,
            ciphertext: row.ciphertext.into_inner(),
        }))
    }

    /// Mirror proof read: source/setting checked in the same MVCC transaction;
    /// raw size is bounded BEFORE object ciphertext is decoded or copied.
    pub fn mirror_object_bounded(
        &self,
        source: &crate::MirrorCustodySourceSnapshot,
        setting_epoch: u64,
        object_id: ChannelObjectCommitmentDigest,
        byte_budget: usize,
    ) -> Result<Option<(RoomScopedAdmissionObject, usize)>, crate::MirrorBookkeepingError> {
        let read = self.database().begin_read()?;
        crate::mirror_bookkeeping::grant_page::check(&read, source, setting_epoch)?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)?;
        let Some(raw) = table.get(object_id.as_bytes().as_slice())? else {
            return Ok(None);
        };
        let bytes = raw.value().len();
        if bytes
            > byte_budget
                .min(hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES)
        {
            return Err(crate::MirrorBookkeepingError::EvidenceLimit);
        }
        let row =
            decode_object_row(raw.value()).map_err(|_| crate::MirrorBookkeepingError::Corrupt)?;
        if derive_channel_object_commitment_digest(&row.commitment)
            .map_err(|_| crate::MirrorBookkeepingError::Corrupt)?
            != object_id
        {
            return Err(crate::MirrorBookkeepingError::Corrupt);
        }
        Ok(Some((
            RoomScopedAdmissionObject {
                commitment: row.commitment,
                ciphertext: row.ciphertext.into_inner(),
            },
            bytes,
        )))
    }

    /// Whether a durable channel object with this commitment digest exists,
    /// without reading or decoding its ciphertext: admission's check for an
    /// object a duplicate push carries again (ADR 0055 plan slice S27d).
    pub fn room_scoped_object_exists(
        &self,
        object_id: ChannelObjectCommitmentDigest,
    ) -> Result<bool, RoomScopedAdmissionError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)?;
        Ok(table.get(object_id.as_bytes().as_slice())?.is_some())
    }

    /// Deletes the durable channel objects `object_ids` names, those this
    /// store holds, in one durable write (P-MODERATION-SCALE: content a
    /// purge or prune covers keeps its signed operations as chain evidence
    /// but not its objects). Returns how many it deleted; a repeated call
    /// deletes nothing new.
    pub fn delete_room_scoped_objects(
        &self,
        object_ids: &[ChannelObjectCommitmentDigest],
    ) -> Result<usize, RoomScopedAdmissionError> {
        if object_ids.is_empty() {
            return Ok(0);
        }
        let mut write = self.database().begin_write()?;
        configure_durable_write(&mut write)?;
        let deleted = {
            let mut table = write.open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)?;
            let mut deleted = 0;
            for object_id in object_ids {
                if table.remove(object_id.as_bytes().as_slice())?.is_some() {
                    deleted += 1;
                }
            }
            deleted
        };
        commit_durable_write(self, write)?;
        Ok(deleted)
    }

    /// Prunes `operation_ids` of `scope_id` (P-SPACE-CHECKPOINTS SC4b):
    /// deletes their durable rows and applies `index` in one immediately
    /// durable write, then forgets every cached closure of the scope, which
    /// may still hold them. `index` must put each one's `GOV_STUBS` row, so
    /// every walk that meets it stops there ([`room_scoped_held_from`])
    /// instead of failing; an operation without one is refused before
    /// anything is written. The caller prunes only operations a retained
    /// one may name, never a head. A repeated prune deletes nothing new.
    /// Freeze decision 2026-11-13: must gain no production caller before finality ships (P-SPACE-CHECKPOINTS, "Freeze decisions").
    pub fn prune_room_scoped_operations(
        &self,
        scope_id: RoomScopeId,
        operation_ids: &[RoomOperationId],
        index: &RoomScopedIndexDelta,
    ) -> Result<(), RoomScopedAdmissionError> {
        if let Some(&operation_id) = operation_ids.iter().find(|&&operation_id| {
            let key = gov_stubs_key(scope_id, operation_id);
            !matches!(
                index.written(RoomScopedIndexTable::GovStubs, &key),
                Some(Some(_))
            )
        }) {
            return Err(RoomScopedAdmissionError::PruneWithoutStub { operation_id });
        }
        let mut write = self.database().begin_write()?;
        configure_durable_write(&mut write)?;
        match prune_in_write(&write, scope_id, operation_ids, index) {
            Ok(()) => commit_durable_write(self, write)?,
            Err(error) => {
                return Err(error);
            }
        }
        self.lock_closure_cache().evict_scope(scope_id);
        Ok(())
    }

    /// Locks this store's scoped-closure cache, recovering from poisoning
    /// the same way every other guard this store hands out does (a panic
    /// while holding it must not wedge every later caller).
    fn lock_closure_cache(&self) -> std::sync::MutexGuard<'_, RoomScopedClosureCache> {
        self.room_scoped_closure_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A bounded listing of a scope's admitted operations, in the durable
    /// closure's own canonical (operation ID) order: the current heads for
    /// `(scope_id, generation_id)`, walked backward with no stop frontier
    /// (genesis has no accepted checkpoint to stop at).
    ///
    /// Backed by [`RoomScopedClosureCache`] (ADR 0055, plan slice S28a; see
    /// the module doc comment and B1a's baseline in
    /// `docs/mvp-implementation-plans/10-scoped-vertical-slice.md`): in a
    /// DAG the same heads always determine the same closure, so whenever
    /// this call's freshly read heads exactly equal the cached ones, the
    /// cached result is returned untouched, with no redb access at all.
    /// Otherwise the cache is extended with only the operations newly
    /// reachable from the fresh heads
    /// ([`room_scoped_closure_delta`]), which is the common case: admission
    /// only ever adds operations to a scope (G6: genesis generation only,
    /// never pruned) and only ever moves heads forward, so a previously
    /// cached closure is always a valid, growable prefix of the current
    /// one. A fresh (never-cached) scope, or one whose entry was just
    /// evicted, runs the same delta walk from an empty base -- exactly a
    /// full closure computation, one dependency lookup at a time; see
    /// [`room_scoped_closure_delta`] for why that, not
    /// [`Self::room_scoped_durable_closure`]'s scratch-database traversal,
    /// is this cache's own uncached path.
    ///
    /// If the delta walk finds that some operation this scope's cache
    /// assumed durable is no longer there -- only reachable if the store
    /// were rewritten out from under the cache, since a prune
    /// ([`Self::prune_room_scoped_operations`]) forgets the scope's cached
    /// closures and leaves a stub the walk stops at -- the stale entry is dropped
    /// and [`Self::room_scoped_durable_closure`] recomputes the closure
    /// fresh, exactly the call this method made before this cache existed.
    pub fn room_scoped_admission_operations(
        &self,
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
        work_limit: u64,
    ) -> Result<Vec<SignedRoomScopedOperation>, RoomScopedAdmissionError> {
        // SW-16: read before anything else, so a closure read across a
        // reopen of the database is not stored (`RoomScopedClosureCache::epoch`).
        let epoch = self.lock_closure_cache().epoch;
        let heads = self.room_scoped_heads(scope_id, generation_id)?;
        if heads.is_empty() {
            return Ok(Vec::new());
        }
        let key = (scope_id, generation_id);

        if let Some(operations) = self.lock_closure_cache().hit(key, &heads) {
            return Ok(operations);
        }

        let (base, base_bytes) = self.lock_closure_cache().base_for_delta(key);
        match room_scoped_closure_delta(self, scope_id, &heads, &base, work_limit) {
            Ok((delta, delta_bytes)) => {
                let mut merged = base;
                merged.extend(delta);
                let operations: Vec<SignedRoomScopedOperation> = merged.values().cloned().collect();
                self.store_closure(
                    epoch,
                    key,
                    heads,
                    merged,
                    base_bytes.saturating_add(delta_bytes),
                );
                Ok(operations)
            }
            Err(room_scoped_durable::RoomScopedDurableStoreError::MissingOperation { .. }) => {
                self.lock_closure_cache().evict(key);
                let closure =
                    self.room_scoped_durable_closure(scope_id, &heads, &[], work_limit)?;
                // No row sizes on this path, so it is not stored: the next call walks from an
                // empty base and stores it with sizes.
                Ok(closure.values().cloned().collect())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Caches `operations` as the closure of `heads`, unless the database was
    /// opened again since `epoch`, when what was read may hold operations
    /// the reopen lost.
    fn store_closure(
        &self,
        epoch: u64,
        key: (RoomScopeId, RoomScopeGenerationId),
        heads: Vec<RoomOperationId>,
        operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
        bytes: usize,
    ) {
        let mut cache = self.lock_closure_cache();
        if cache.epoch == epoch {
            cache.store(key, heads, operations, bytes);
        }
    }

    /// Drops every cached closure: the next read of a scope walks its rows again. For a
    /// hidden or suspended app (H-3).
    pub fn release_room_scoped_closure_cache(&self) {
        self.lock_closure_cache().release();
    }

    /// Every room this store's `ROOM_SCOPED_ADMISSION_SCOPES` registry has
    /// ever recorded a scope for, sorted and deduplicated. A room appears
    /// here as soon as [`Store::commit_room_scoped_admission`] has admitted
    /// an operation or channel object naming any single scope for it --
    /// typically its own genesis first -- and stays here for as long
    /// as this store exists; the registry is never pruned.
    ///
    /// Plan P-SPACE-SCALE R-SPACE-5: the registry holds one row per scope of
    /// every room, so this skip-scans it instead of reading every row. Its
    /// keys are `room_id ++ scope_id`, so after reading a room's first row the
    /// next seek starts past `room_id ++ [0xff; 32]`, the room's last possible
    /// key: one seek per room, whatever its scope count. Unbounded: a list of
    /// 32-byte ids needs no failure mode.
    pub fn room_scoped_known_rooms(&self) -> Result<Vec<RoomId>, RoomScopedAdmissionError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
        let mut rooms = Vec::new();
        let mut past: Option<[u8; 64]> = None;
        loop {
            let next_room = {
                let lower = match &past {
                    Some(last_key) => Bound::Excluded(last_key.as_slice()),
                    None => Bound::Unbounded,
                };
                let mut range = table.range::<&[u8]>((lower, Bound::Unbounded))?;
                match range.next() {
                    None => None,
                    Some(entry) => {
                        let (key, _value) = entry?;
                        #[cfg(test)]
                        KNOWN_ROOMS_ROWS_READ.with(|rows| rows.set(rows.get() + 1));
                        let bytes = key.value();
                        if bytes.len() != 64 {
                            return Err(corrupt().into());
                        }
                        let room_id_bytes: [u8; 32] =
                            bytes[..32].try_into().map_err(|_| corrupt())?;
                        Some(room_id_bytes)
                    }
                }
            };
            let Some(room_id_bytes) = next_room else {
                break;
            };
            rooms.push(RoomId::from_bytes(room_id_bytes));
            let mut last_key = [u8::MAX; 64];
            last_key[..32].copy_from_slice(&room_id_bytes);
            past = Some(last_key);
        }
        Ok(rooms)
    }

    /// Every scope this store's `ROOM_SCOPED_ADMISSION_SCOPES` registry has
    /// recorded for `room_id`, in key order (room_id then scope_id bytes).
    /// Unbounded (ADR 0055 plan slice S46c, design doc section 2.6 class C3,
    /// section 3.3 "Kept: the scope registry, without its read cap"): a room may
    /// register any number of scopes, and every one of them is read back.
    pub fn room_scoped_known_scopes(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopeIdBody>, RoomScopedAdmissionError> {
        let mut start = [0_u8; 64];
        start[..32].copy_from_slice(room_id.as_bytes());
        let mut end = start;
        end[32..].fill(u8::MAX);

        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
        let mut scopes = Vec::new();
        for entry in table.range(start.as_slice()..=end.as_slice())? {
            let (_key, value) = entry?;
            // A row that does not decode, or names another room, is left out of the page.
            if let Ok(scope) = decode_canonical_body::<RoomScopeIdBody>(value.value())
                && scope.room_id == room_id
            {
                scopes.push(scope);
            }
        }
        Ok(scopes)
    }

    /// The scope `scope_id` of `room_id`, when this store's registry has
    /// recorded it: one point read (P2.1).
    pub fn room_scoped_known_scope(
        &self,
        room_id: RoomId,
        scope_id: RoomScopeId,
    ) -> Result<Option<RoomScopeIdBody>, RoomScopedAdmissionError> {
        let mut key = [0_u8; 64];
        key[..32].copy_from_slice(room_id.as_bytes());
        key[32..].copy_from_slice(scope_id.as_bytes());
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
        let Some(value) = table.get(key.as_slice())? else {
            return Ok(None);
        };
        let scope: RoomScopeIdBody = decode_canonical_body(value.value()).map_err(|_| corrupt())?;
        if scope.room_id != room_id {
            return Err(corrupt().into());
        }
        Ok(Some(scope))
    }

    /// A bounded, exclusive page of the existing room-scope registry. This
    /// diagnostic read neither reconstructs an index nor writes a cursor.
    pub fn room_scoped_known_scopes_page(
        &self,
        room_id: RoomId,
        after: Option<RoomScopeId>,
        limit: usize,
    ) -> Result<Vec<RoomScopeIdBody>, RoomScopedAdmissionError> {
        let mut start = [0_u8; 64];
        start[..32].copy_from_slice(room_id.as_bytes());
        if let Some(after) = after {
            start[32..].copy_from_slice(after.as_bytes());
        }
        let mut end = start;
        end[32..].fill(u8::MAX);
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)?;
        let mut scopes = Vec::new();
        for entry in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = entry?;
            if after.is_some() && key.value() == start.as_slice() {
                continue;
            }
            if scopes.len() >= limit.min(512) {
                break;
            }
            // A row that does not decode, or names another room, is left out of the page.
            if let Ok(scope) = decode_canonical_body::<RoomScopeIdBody>(value.value())
                && scope.room_id == room_id
            {
                scopes.push(scope);
            }
        }
        Ok(scopes)
    }
}

/// Refuses a batch of more operations and objects than `work_limit`, before
/// any write.
pub(crate) fn check_work_limit(
    batch: &RoomScopedAdmissionBatch,
    work_limit: u64,
) -> Result<(), RoomScopedAdmissionError> {
    let total_items = (batch.operations.len() + batch.objects.len()) as u64;
    if total_items > work_limit {
        return Err(RoomScopedAdmissionError::WorkLimit {
            items: total_items,
            work_limit,
        });
    }
    Ok(())
}

/// A batch whose objects were checked, hashed and encoded before the writer was taken, so that
/// work never holds it.
pub(crate) struct PreparedRoomScopedAdmission<'a> {
    batch: &'a RoomScopedAdmissionBatch,
    objects: Vec<PreparedChannelObject<'a>>,
}

struct PreparedChannelObject<'a> {
    scope: &'a RoomScopeIdBody,
    scope_id: RoomScopeId,
    object_id: ChannelObjectCommitmentDigest,
    encoded: Vec<u8>,
}

/// Checks `batch`'s room and objects, and hashes and encodes each object row, outside the writer.
pub(crate) fn prepare_admission_batch(
    batch: &RoomScopedAdmissionBatch,
) -> Result<PreparedRoomScopedAdmission<'_>, RoomScopedAdmissionError> {
    if batch
        .index
        .room_context()
        .is_some_and(|room| room != batch.room_id)
        || batch
            .operations
            .as_slice()
            .iter()
            .any(|token| token.operation().unsigned.id_body.scope.room_id != batch.room_id)
    {
        return Err(RoomScopedAdmissionError::WrongRoom);
    }
    let objects = batch
        .objects
        .as_slice()
        .iter()
        .map(|object| {
            let scope = &object.commitment.identity.scope;
            if scope.room_id != batch.room_id {
                return Err(RoomScopedAdmissionError::WrongRoom);
            }
            object.commitment.validate_shape()?;
            if object.ciphertext.len() as u64 != object.commitment.binding.ciphertext_bytes {
                return Err(RoomScopedAdmissionError::ObjectCiphertextLengthMismatch);
            }
            if blake3::hash(&object.ciphertext).as_bytes()
                != object.commitment.binding.ciphertext_blob_hash.as_bytes()
            {
                return Err(RoomScopedAdmissionError::ObjectCiphertextHashMismatch);
            }
            let object_id = derive_channel_object_commitment_digest(&object.commitment)?;
            let row = StoredChannelObject {
                commitment: object.commitment.clone(),
                ciphertext: BoundedBytes::new(object.ciphertext.clone())?,
            };
            Ok(PreparedChannelObject {
                scope,
                scope_id: derive_room_scope_id(scope)?,
                object_id,
                encoded: encode_object_row(&row)?,
            })
        })
        .collect::<Result<Vec<_>, RoomScopedAdmissionError>>()?;
    Ok(PreparedRoomScopedAdmission { batch, objects })
}

/// Shared implementation behind [`Store::commit_room_scoped_admission`].
/// `fault` is always [`AdmissionFault::None`] in production: the public
/// method above never constructs any other variant, so this parameter has no
/// observable effect outside this module's own unit tests, which call this
/// function directly to select a fault. See [`AdmissionFault`].
fn commit_room_scoped_admission_inner(
    store: &Store,
    batch: &RoomScopedAdmissionBatch,
    work_limit: u64,
    fault: AdmissionFault,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    check_work_limit(batch, work_limit)?;
    let prepared = prepare_admission_batch(batch)?;
    let mut write = store.database().begin_write()?;
    configure_durable_write(&mut write)?;
    match commit_batch_in_transaction(&write, &prepared, fault) {
        Ok(outcome) => {
            commit_durable_write(store, write)?;
            if !batch.index.is_empty()
                || outcome
                    .operations
                    .iter()
                    .chain(&outcome.objects)
                    .any(|item| *item == RoomScopedAdmissionItem::Inserted)
            {
                store.note_mirror_source_change(Some(batch.room_id));
            }
            Ok(outcome)
        }
        Err(error) => Err(error),
    }
}

/// The admission core inside a write transaction the caller owns (history admission commits
/// it with its own rows). Runs with [`AdmissionFault::None`], as the public
/// [`Store::commit_room_scoped_admission`] does.
pub(crate) fn commit_room_scoped_admission_batch_in_transaction(
    write: &redb::WriteTransaction,
    prepared: &PreparedRoomScopedAdmission<'_>,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    commit_batch_in_transaction(write, prepared, AdmissionFault::None)
}

fn commit_batch_in_transaction(
    write: &redb::WriteTransaction,
    prepared: &PreparedRoomScopedAdmission<'_>,
    fault: AdmissionFault,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    let batch = prepared.batch;
    let mirror_before =
        crate::mirror_bookkeeping::governance_fence::capture_in_write(write, batch.room_id).ok();
    // Heads, tips, chain index rows and the revision share one physical
    // table, opened once for the whole batch.
    let mut chain_rows = write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS)?;
    let mut changed = false;
    let mut operation_outcomes = Vec::with_capacity(batch.operations.len());
    let mut heads_cache: BTreeMap<(RoomScopeId, RoomScopeGenerationId), BTreeSet<RoomOperationId>> =
        BTreeMap::new();
    // Every newly inserted operation's scope, generation and direct
    // dependencies, which leave the heads only once the whole batch is in:
    // a batch need not list a parent before its child (admission orders it
    // by operation id), and removing a dependency as each operation is
    // inserted would leave a parent inserted after its child a head for
    // good.
    let mut batch_dependencies: Vec<(RoomScopeId, RoomScopeGenerationId, Vec<RoomOperationId>)> =
        Vec::new();
    // The greatest newly inserted operation of every author chain the batch
    // extends, raised into the chain tips once the batch is in (ADR 0055
    // plan slice P3).
    let mut tips: BTreeMap<RoomScopedAuthorChain, RoomScopedAuthorChainTip> = BTreeMap::new();
    let mut any_operation_committed = false;

    for token in batch.operations.as_slice() {
        let operation = token.operation();
        let body = &operation.unsigned.id_body;
        let (scope_id, operation_id, encoded) =
            room_scoped_durable::stage_operation_row_from_token(token)?;

        let key = operation_key(scope_id, operation_id);
        let existing: Option<Vec<u8>> = {
            let table = write.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
            table
                .get(key.as_slice())?
                .map(|value| value.value().to_vec())
        };
        let is_new = existing.is_none();
        room_scoped_durable::commit_operation_row_in_transaction(
            write,
            scope_id,
            operation_id,
            &encoded,
        )?;

        // The batch's returned heads always reflect every touched scope's
        // current state, whether this exact call newly inserted anything for
        // it or found it fully idempotent -- so the cache entry is ensured
        // unconditionally, and only mutated below when `is_new`.
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id)?;
        if let std::collections::btree_map::Entry::Vacant(entry) =
            heads_cache.entry((scope_id, generation_id))
        {
            let loaded = read_heads(&chain_rows, scope_id, generation_id)?;
            entry.insert(loaded.into_iter().collect());
        }

        if is_new {
            if !any_operation_committed && fault == AdmissionFault::CorruptFirstOperation {
                corrupt_row(
                    write,
                    schema::ROOM_SCOPED_DURABLE_OPERATIONS,
                    key.as_slice(),
                )?;
            }
            any_operation_committed = true;
            let reread: Option<Vec<u8>> = {
                let table = write.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
                table
                    .get(key.as_slice())?
                    .map(|value| value.value().to_vec())
            };
            if reread.as_deref() != Some(encoded.as_slice()) {
                return Err(RoomScopedAdmissionError::StableReadMismatch);
            }

            // P-RANGED-HISTORY: an operation below its chain's floor joins
            // the floor or the lower segment there, and is no head: it is
            // older than everything held from the floor up.
            let below_floor = body.scope.kind == RoomScopeKind::WRITER_LANE
                && room_scoped_lane_floor::place_below_floor_in_write(write, scope_id, operation)?;
            if !below_floor {
                heads_cache
                    .get_mut(&(scope_id, generation_id))
                    .expect("entry just ensured")
                    .insert(operation_id);
            }
            batch_dependencies.push((
                scope_id,
                generation_id,
                room_scoped_durable::direct_dependencies(operation),
            ));
            let chain = RoomScopedAuthorChain {
                room_id: batch.room_id,
                scope_id,
                author_account_id: body.author_account_id,
                author_device_id: body.author_device_id,
                author_device_generation: body.author_device_generation,
            };
            let tip = RoomScopedAuthorChainTip {
                author_seq: body.author_seq,
                operation_id,
            };
            let greatest = tips.entry(chain).or_insert(tip);
            *greatest = (*greatest).max(tip);
            changed = true;
            operation_outcomes.push(RoomScopedAdmissionItem::Inserted);
        } else {
            operation_outcomes.push(RoomScopedAdmissionItem::AlreadyPresent);
        }

        if register_scope_in_write(write, batch.room_id, scope_id, &body.scope)? {
            changed = true;
        }
    }

    retire_batch_dependencies(&mut heads_cache, &batch_dependencies)?;

    let mut outcome_heads = Vec::with_capacity(heads_cache.len());
    for ((scope_id, generation_id), set) in &heads_cache {
        let heads_vec: Vec<RoomOperationId> = set.iter().copied().collect();
        write_heads_row(&mut chain_rows, *scope_id, *generation_id, &heads_vec)?;
        outcome_heads.push(RoomScopedAdmissionScopeHeads {
            scope_id: *scope_id,
            generation_id: *generation_id,
            heads: heads_vec,
        });
    }
    raise_author_chain_tips(&mut chain_rows, &tips)?;

    let mut object_outcomes = Vec::with_capacity(batch.objects.len());
    for object in &prepared.objects {
        let object_id = object.object_id;
        let existing: Option<Vec<u8>> = {
            let table = write.open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)?;
            table
                .get(object_id.as_bytes().as_slice())?
                .map(|value| value.value().to_vec())
        };
        match existing {
            Some(bytes) if bytes == object.encoded => {
                object_outcomes.push(RoomScopedAdmissionItem::AlreadyPresent);
            }
            Some(_) => return Err(RoomScopedAdmissionError::ObjectConflict { object_id }),
            None => {
                let mut table = write.open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)?;
                table.insert(object_id.as_bytes().as_slice(), object.encoded.as_slice())?;
                object_outcomes.push(RoomScopedAdmissionItem::Inserted);
                changed = true;
            }
        }
        if register_scope_in_write(write, batch.room_id, object.scope_id, object.scope)? {
            changed = true;
        }
    }

    apply_index_delta_with_chain_rows(write, &batch.index, &mut chain_rows)?;

    if batch.deletion_work && any_operation_committed {
        // S6: the room's deletion work joins the admission's own write, so a commit that does not
        // land never leaves the room marked, and a marked room never lacks the operations that
        // made it so.
        let mut deletion_rooms = write.open_table(schema::ROOM_SCOPED_DELETION_ROOMS)?;
        deletion_rooms.insert(batch.room_id.as_bytes().as_slice(), [].as_slice())?;
    }

    let current_revision = room_revision(&chain_rows, batch.room_id)?;
    let revision = if changed {
        let next = current_revision.checked_add(1).ok_or_else(corrupt)?;
        set_room_revision(&mut chain_rows, batch.room_id, next)?;
        next
    } else {
        current_revision
    };
    drop(chain_rows);

    let mirror_after =
        crate::mirror_bookkeeping::governance_fence::capture_in_write(write, batch.room_id).ok();
    Ok(RoomScopedAdmissionOutcome {
        mirror_governance_commit: crate::mirror_bookkeeping::governance_fence::commit_witness(
            mirror_before,
            mirror_after,
        ),
        revision,
        operations: operation_outcomes,
        objects: object_outcomes,
        heads: outcome_heads,
    })
}

/// Retires every dependency `batch_dependencies` records -- each newly
/// inserted operation's scope, generation and direct dependencies -- from
/// that scope's heads in `heads_cache`, which already holds every new
/// operation, then refuses any touched scope left with more heads than
/// [`MAX_ROOM_SCOPED_ADMISSION_HEADS`]. Run once a batch's operations are
/// all in, so neither the result nor the bound depends on the batch's
/// order.
fn retire_batch_dependencies(
    heads_cache: &mut BTreeMap<(RoomScopeId, RoomScopeGenerationId), BTreeSet<RoomOperationId>>,
    batch_dependencies: &[(RoomScopeId, RoomScopeGenerationId, Vec<RoomOperationId>)],
) -> Result<(), RoomScopedAdmissionError> {
    for (scope_id, generation_id, dependencies) in batch_dependencies {
        if let Some(heads_set) = heads_cache.get_mut(&(*scope_id, *generation_id)) {
            for dependency in dependencies {
                heads_set.remove(dependency);
            }
        }
    }
    for ((scope_id, generation_id), heads_set) in heads_cache.iter() {
        if heads_set.len() > MAX_ROOM_SCOPED_ADMISSION_HEADS {
            return Err(RoomScopedAdmissionError::HeadsLimit {
                scope_id: *scope_id,
                generation_id: *generation_id,
            });
        }
    }
    Ok(())
}

/// Raises each chain's stored tip to its entry in `tips` wherever that entry
/// is greater, so a tip never goes down, whatever order its chain's
/// operations are admitted in (ADR 0055 plan slice P3). One point read per
/// chain the batch extends.
fn raise_author_chain_tips(
    chain_rows: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    tips: &BTreeMap<RoomScopedAuthorChain, RoomScopedAuthorChainTip>,
) -> Result<(), RoomScopedAdmissionError> {
    for (chain, tip) in tips {
        let key = author_chain_tip_key(chain);
        let current = AUTHOR_TIP_ROWS
            .get(&*chain_rows, &key)?
            .map(|value| decode_author_chain_tip(value.value()))
            .transpose()?;
        if current.is_some_and(|current| current >= *tip) {
            continue;
        }
        AUTHOR_TIP_ROWS.insert(chain_rows, &key, &encode_author_chain_tip(*tip))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedAdmissionError {
    #[error("matched history window/cursor/room snapshot changed")]
    StaleHistoryContext,
    #[error("history floor context lacks exact verified signed Original")]
    InvalidHistoryContext,
    #[error("local attachment custody does not match a verified local origin")]
    InvalidAttachmentCustody,
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error(transparent)]
    Physical(#[from] crate::PhysicalBlobStoreError),
    /// FE-02: the send request this commit completes committed already, or
    /// its rows could not be read; nothing was written.
    #[error(transparent)]
    PendingSend(#[from] crate::PendingSendError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Durable(#[from] room_scoped_durable::RoomScopedDurableStoreError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    ObjectShape(#[from] ChannelObjectShapeError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error("room scoped admission batch item belongs to a different room than the batch")]
    WrongRoom,
    #[error(
        "room scoped admission batch would exceed the supplied work limit: {items} over {work_limit}"
    )]
    WorkLimit { items: u64, work_limit: u64 },
    #[error(
        "room scoped admission head set for scope {scope_id:?} generation {generation_id:?} would exceed its bound"
    )]
    HeadsLimit {
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
    },
    #[error("room scoped admission channel object ciphertext length does not match its commitment")]
    ObjectCiphertextLengthMismatch,
    #[error("room scoped admission channel object ciphertext hash does not match its commitment")]
    ObjectCiphertextHashMismatch,
    #[error(
        "room scoped admission channel object conflicts with an existing different object: {object_id:?}"
    )]
    ObjectConflict {
        object_id: ChannelObjectCommitmentDigest,
    },
    #[error(
        "room scoped admission known-scope registry conflicts with an existing different scope body for scope {scope_id:?}"
    )]
    ScopeRegistryConflict { scope_id: RoomScopeId },
    #[error(
        "room scoped admission promoted operation row does not stably re-read back as the bytes just written"
    )]
    StableReadMismatch,
    #[error("room scoped prune of {operation_id:?} puts no stub to stand in for it")]
    PruneWithoutStub { operation_id: RoomOperationId },
}

store_error_from_redb!(RoomScopedAdmissionError);

#[cfg(test)]
mod tests {

    /// A head-list row, byte for byte: the frame (version 1, body length), then the postcard
    /// list (length, operation ids).
    #[test]
    fn heads_row_golden_vector() {
        let heads = [
            RoomOperationId::from_bytes([1; 32]),
            RoomOperationId::from_bytes([2; 32]),
        ];
        let row = encode_heads_row(&heads).unwrap();
        let hex: String = row.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            format!("00010000004102{}{}", "01".repeat(32), "02".repeat(32))
        );
        assert_eq!(decode_heads_row(&row).unwrap(), heads);
        let mut newer = row.clone();
        newer[1] = 2;
        assert!(decode_heads_row(&newer).is_err());
        assert!(decode_heads_row(&row[6..]).is_err());
    }
    use super::*;
    use crate::room_scoped_index::content_key;
    use hub_core::{
        bounded::BoundedVec,
        governance::{GovernanceEnvelope, GovernanceRefs},
        ids::{IrohEndpointId, RoomChannelId},
        manifest::DeviceManifest,
        manifest_authority::ManifestAuthorityCommitment,
        room_operation::RoomOperationKind,
        room_scope::RoomScopeKind,
        room_scoped_operation::{
            RoomScopedGrantKind, RoomScopedGrantReference, RoomScopedOperationAuthority,
            RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
            derive_room_scoped_operation_id,
        },
        room_scoped_support::RoomScopedSupportOperation,
        wire::WireVersion,
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };
    use hub_room::{AcceptedRoomAccountAuthority, verify_scoped_support_signature};

    const ROOM: RoomId = RoomId::from_bytes([220; 32]);
    const FIRST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    struct Entropy(u8);

    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            Ok(())
        }
    }

    fn scope_log_scope(room_id: RoomId) -> RoomScopeIdBody {
        RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        }
    }

    fn scoped_operation_authority(room_id: RoomId) -> RoomScopedOperationAuthority {
        RoomScopedOperationAuthority {
            space_scope: scope_log_scope(room_id),
            channel_scope: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        }
    }

    struct Account {
        root: RootSigningKey,
        device: DeviceKeyBundle,
        governance: Vec<GovernanceEnvelope>,
        manifest: DeviceManifest,
    }

    impl Account {
        fn new(phrase: &str, device_seed: u8, endpoint_marker: u8) -> Self {
            let root = AccountMnemonic::import(phrase)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let device = DeviceKeyBundle::generate(1, &mut Entropy(device_seed)).unwrap();
            let authorize = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([endpoint_marker; 32]),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let governance = vec![authorize];
            let manifest =
                hub_viewbase::validate_complete_governance(root.account_id(), &governance)
                    .unwrap()
                    .authority_snapshot()
                    .unwrap()
                    .manifest()
                    .clone();
            Self {
                root,
                device,
                governance,
                manifest,
            }
        }

        fn authority(&self, room_id: RoomId) -> AcceptedRoomAccountAuthority {
            AcceptedRoomAccountAuthority::new(
                room_id,
                self.root.account_id(),
                ManifestAuthorityCommitment::from_manifest_and_envelopes(
                    &self.manifest,
                    &self.governance,
                )
                .unwrap(),
                self.governance.clone(),
                Vec::new(),
            )
            .unwrap()
        }

        fn message(
            &self,
            room_id: RoomId,
            seq: u64,
            previous: Option<RoomOperationId>,
            marker: u8,
        ) -> SignedRoomScopedOperation {
            let body = RoomScopedOperationIdBody {
                ext: Default::default(),
                version: WireVersion::new(),
                scope: scope_log_scope(room_id),
                author_account_id: self.root.account_id(),
                author_device_id: self.device.device_id(),
                author_device_generation: self.device.generation(),
                author_manifest_id: self.manifest.manifest_id,
                author_seq: seq,
                previous_operation_id: previous,
                causal_parents: BoundedVec::new(Vec::new()).unwrap(),
                authority: scoped_operation_authority(room_id),
                created_at_ms: seq * 10 + u64::from(marker) + 1,
                operation_kind: RoomOperationKind::MESSAGE,
                operation_body: BoundedBytes::new(vec![marker; 8]).unwrap(),
            };
            self.device
                .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                    version: WireVersion::new(),
                    operation_id: derive_room_scoped_operation_id(&body).unwrap(),
                    id_body: body,
                })
                .unwrap()
        }
    }

    /// `operation`'s token, verified against `authority`.
    fn verified(
        operation: &SignedRoomScopedOperation,
        authority: &AcceptedRoomAccountAuthority,
    ) -> VerifiedRoomScopedOperation {
        let record = RoomScopedSupportOperation {
            version: WireVersion::new(),
            scope: operation.unsigned.id_body.scope,
            operation_id: operation.unsigned.operation_id,
        };
        verify_scoped_support_signature(&record, operation, authority)
            .unwrap()
            .into_owned_token()
    }

    /// `operations`, each verified against `account`'s authority in
    /// `room_id`, as one batch with no objects and no index rows.
    fn batch_of(
        account: &Account,
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
    ) -> RoomScopedAdmissionBatch {
        let authority = account.authority(room_id);
        let tokens: Vec<VerifiedRoomScopedOperation> = operations
            .iter()
            .map(|operation| verified(operation, &authority))
            .collect();
        RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(tokens).unwrap(),
            objects: BoundedVec::new(Vec::new()).unwrap(),
            index: RoomScopedIndexDelta::default(),
            deletion_work: false,
        }
    }

    #[test]
    fn malformed_ciphertext_is_rejected_without_waiting_for_the_writer() {
        use hub_core::channel_object::{ChannelObjectIdentity, ChannelObjectKind};
        use std::{sync::mpsc, time::Duration};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: RoomScopeIdBody {
                kind: RoomScopeKind::CHANNEL_AUTHORITY,
                channel_id: Some(RoomChannelId::from_bytes([1; 32])),
                ..scope_log_scope(ROOM)
            },
            kind: ChannelObjectKind::CHANNEL_METADATA,
            author_account_id: account.root.account_id(),
            author_device_id: account.device.device_id(),
            author_device_generation: 1,
            object_nonce: [1; 32],
            message: None,
        };
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &hub_crypto::ChannelEpochKey::try_from_bytes([1; 32]).unwrap(),
            &identity,
            b"metadata",
            &mut Entropy(2),
        )
        .unwrap();
        let mut batch = batch_of(&account, ROOM, Vec::new());
        batch.objects = BoundedVec::new(vec![RoomScopedAdmissionObject {
            commitment: encrypted.commitment,
            ciphertext: Vec::new(),
        }])
        .unwrap();
        for relayed in [false, true] {
            std::thread::scope(|scope| {
                let held_writer = store.database().begin_write().unwrap();
                let (send, recv) = mpsc::channel();
                let store = &store;
                let batch = &batch;
                scope.spawn(move || {
                    let result = if relayed {
                        store.commit_room_scoped_relayed_admission(batch, 64)
                    } else {
                        store.commit_room_scoped_admission(batch, 64)
                    };
                    send.send(result).unwrap();
                });
                let result = recv.recv_timeout(Duration::from_secs(2));
                drop(held_writer);
                // Drain even on failure, so the worker always finishes before the scope exits.
                if result.is_err() {
                    let _ = recv.recv();
                }
                assert!(matches!(
                    result,
                    Ok(Err(
                        RoomScopedAdmissionError::ObjectCiphertextLengthMismatch
                    ))
                ));
            });
        }
    }

    #[test]
    fn stable_read_mismatch_on_first_operation_aborts_and_commits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let operation = account.message(ROOM, 1, None, 5);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let batch = batch_of(&account, ROOM, vec![operation.clone()]);

        let result = commit_room_scoped_admission_inner(
            &store,
            &batch,
            64,
            AdmissionFault::CorruptFirstOperation,
        );
        assert!(matches!(
            result,
            Err(RoomScopedAdmissionError::StableReadMismatch)
        ));

        assert_eq!(
            store
                .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
                .unwrap(),
            None,
            "the corrupted row must not have survived the aborted transaction"
        );
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        assert_eq!(
            store.room_scoped_heads(scope_id, generation_id).unwrap(),
            Vec::new()
        );
        assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 0);
    }

    /// Signs and durably admits one more message in `ROOM`'s scope-log
    /// scope, causally chained onto `previous`. Shared by the closure-cache
    /// tests below (ADR 0055, plan slice S28a) to build up a scope's history
    /// one commit at a time.
    fn commit_message(
        store: &Store,
        account: &Account,
        seq: u64,
        previous: Option<RoomOperationId>,
        marker: u8,
    ) -> SignedRoomScopedOperation {
        let operation = account.message(ROOM, seq, previous, marker);
        let batch = batch_of(account, ROOM, vec![operation.clone()]);
        store.commit_room_scoped_admission(&batch, 64).unwrap();
        operation
    }

    /// ADR 0055 plan slices P1 and PB-B: a relayed commit leaves the disk
    /// for later -- every later read still sees it at once -- and leaves the
    /// store dirty, however many there are; an ordinary commit, which is how
    /// this device admits its own authored operations, is always immediately
    /// durable and clears the store.
    #[test]
    fn relayed_commits_defer_durability_while_authored_ones_are_immediate() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let _ = take_commit_durabilities();
        assert_eq!(store.relayed_dirty_since(), None);

        let mut previous = None;
        for seq in 1..=16_u64 {
            let operation = account.message(ROOM, seq, previous, seq as u8);
            let operation_id = operation.unsigned.operation_id;
            store
                .commit_room_scoped_relayed_admission(
                    &batch_of(&account, ROOM, vec![operation]),
                    64,
                )
                .unwrap();
            assert!(
                store
                    .room_scoped_durable_operation(scope_id, operation_id)
                    .unwrap()
                    .is_some(),
                "relayed commit {seq} is visible at once"
            );
            previous = Some(operation_id);
        }
        assert_eq!(
            take_commit_durabilities(),
            vec![ScopedCommitDurability::Deferred; 16]
        );
        assert!(store.relayed_dirty_since().is_some());
        assert_eq!(store.relayed_unflushed_commits(), 16);

        let ordinary = account.message(ROOM, 17, previous, 17);
        let authored = account.message(ROOM, 18, Some(ordinary.unsigned.operation_id), 18);
        store
            .commit_room_scoped_admission(&batch_of(&account, ROOM, vec![ordinary]), 64)
            .unwrap();
        assert_eq!(store.relayed_dirty_since(), None);
        store
            .commit_room_scoped_admission(&batch_of(&account, ROOM, vec![authored]), 64)
            .unwrap();
        assert_eq!(
            take_commit_durabilities(),
            vec![ScopedCommitDurability::Immediate; 2]
        );
        assert_eq!(store.relayed_unflushed_commits(), 0);
    }

    /// ADR 0055 plan slice PB-B: a flush of a dirty store is one empty,
    /// immediately durable commit that clears it; a clean store writes
    /// nothing; the waker is called when a relayed commit finds the store
    /// clean (B15) and when the [`ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS`]th
    /// one waits; and only the registered waker itself clears it.
    #[test]
    fn a_flush_clears_a_dirty_store_and_the_waker_calls_at_the_bound() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let waker: RelayedFlushWaker = Arc::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        });
        store.set_relayed_flush_waker(Arc::clone(&waker));
        let _ = take_commit_durabilities();
        assert!(!store.flush_relayed_admissions().unwrap());
        assert!(
            take_commit_durabilities().is_empty(),
            "a clean store writes nothing"
        );

        let operation = account.message(ROOM, 1, None, 1);
        let operation_id = operation.unsigned.operation_id;
        store
            .commit_room_scoped_relayed_admission(&batch_of(&account, ROOM, vec![operation]), 64)
            .unwrap();
        assert!(store.relayed_dirty_since().is_some());
        assert!(store.flush_relayed_admissions().unwrap());
        assert_eq!(store.relayed_dirty_since(), None);
        assert_eq!(
            take_commit_durabilities(),
            vec![
                ScopedCommitDurability::Deferred,
                ScopedCommitDurability::Immediate,
            ]
        );

        // Re-admitting the same operation commits nothing new, but each
        // relayed commit still counts towards the bound.
        let again = batch_of(&account, ROOM, vec![account.message(ROOM, 1, None, 1)]);
        for commit in 1..=ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS + 1 {
            store
                .commit_room_scoped_relayed_admission(&again, 64)
                .unwrap();
            // The first commit of a clean store, then the bound.
            let expected = 2 + usize::from(commit >= ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS);
            assert_eq!(wakes.load(Ordering::Relaxed), expected, "after {commit}");
        }
        assert!(store.flush_relayed_admissions().unwrap());
        assert_eq!(store.relayed_unflushed_commits(), 0);

        let other: RelayedFlushWaker = Arc::new(|| {});
        store.clear_relayed_flush_waker(&other);
        for _ in 0..ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS {
            store
                .commit_room_scoped_relayed_admission(&again, 64)
                .unwrap();
        }
        assert_eq!(wakes.load(Ordering::Relaxed), 5, "another waker kept it");
        assert!(store.flush_relayed_admissions().unwrap());
        store.clear_relayed_flush_waker(&waker);
        for _ in 0..ROOM_SCOPED_RELAYED_FLUSH_MAX_COMMITS {
            store
                .commit_room_scoped_relayed_admission(&again, 64)
                .unwrap();
        }
        assert_eq!(wakes.load(Ordering::Relaxed), 5, "its own cleared it");
        assert!(store.flush_relayed_admissions().unwrap());
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        assert!(
            reopened
                .room_scoped_durable_operation(scope_id, operation_id)
                .unwrap()
                .is_some()
        );
    }

    /// PERF1: the decrypt worker's index commits leave the disk for later,
    /// as a relayed admission does, and every later read sees them at once;
    /// they leave the store dirty for the relayed flusher (plan slice PB-B)
    /// until the index writer's other commits, immediately durable, clear it.
    #[test]
    fn deferred_index_commits_are_visible_at_once_and_leave_the_disk_for_later() {
        use crate::room_scoped_index::{RoomScopedIndexDelta, RoomScopedIndexTable};

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let _ = take_commit_durabilities();
        let mut deferred = RoomScopedIndexDelta::default();
        deferred.put(RoomScopedIndexTable::MessagePayloadRefs, &[1; 32], &[2; 32]);
        store.commit_room_scoped_index_deferred(&deferred).unwrap();
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::MessagePayloadRefs, &[1; 32])
                .unwrap(),
            Some(vec![2; 32])
        );
        assert!(
            store.relayed_dirty_since().is_some(),
            "the flusher covers it"
        );
        assert_eq!(store.relayed_unflushed_commits(), 1);
        let mut durable = RoomScopedIndexDelta::default();
        durable.delete(RoomScopedIndexTable::MessagePayloadRefs, &[1; 32]);
        store.commit_room_scoped_index(&durable).unwrap();
        assert_eq!(store.relayed_dirty_since(), None);
        store
            .commit_room_scoped_index_deferred(&RoomScopedIndexDelta::default())
            .unwrap();
        assert_eq!(
            take_commit_durabilities(),
            vec![
                ScopedCommitDurability::Deferred,
                ScopedCommitDurability::Immediate,
            ]
        );
    }

    /// What [`a_reopen_loses_one_relayed_commit`] leaves: the store, its
    /// durable first operation, the relayed one the reopen lost, and the
    /// relayed counts a session stamped delivery evidence naming the relayed
    /// one with.
    struct LostRelayedCommit {
        _dir: tempfile::TempDir,
        store: Store,
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
        first: SignedRoomScopedOperation,
        stamped: RelayedCommitCounts,
    }

    /// SW-16 (review HIGH-1): admits one operation durably and a relayed one
    /// after it, reads the scope's closure (caching it) and the relayed
    /// counts, then fills the disk so the next write fails and poisons the
    /// database, and frees it again: the flusher's next flush opens the
    /// database again in place, from what is on disk, which the relayed
    /// commit never reached.
    fn a_reopen_loses_one_relayed_commit() -> LostRelayedCommit {
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(dir.path(), Arc::clone(&full)).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let first = commit_message(&store, &account, 1, None, 1);
        let relayed = account.message(ROOM, 2, Some(first.unsigned.operation_id), 2);
        let relayed_id = relayed.unsigned.operation_id;
        store
            .commit_room_scoped_relayed_admission(&batch_of(&account, ROOM, vec![relayed]), 64)
            .unwrap();
        assert_eq!(
            store
                .room_scoped_admission_operations(scope_id, generation_id, 64)
                .unwrap()
                .len(),
            2
        );
        let stamped = store.relayed_commit_counts();
        assert!(stamped.committed > stamped.durable, "{stamped:?}");

        full.store(true, Ordering::Release);
        let third = account.message(ROOM, 3, Some(relayed_id), 3);
        assert!(
            store
                .commit_room_scoped_admission(&batch_of(&account, ROOM, vec![third]), 64)
                .is_err()
        );
        full.store(false, Ordering::Release);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while let Err(error) = store.flush_relayed_admissions() {
            assert!(
                Instant::now() < deadline,
                "the database never opened again: {error:?}; {:?}",
                store.database_reopen_error()
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(store.database_reopens() >= 1);
        assert_eq!(
            store
                .room_scoped_durable_operation(scope_id, relayed_id)
                .unwrap(),
            None,
            "the relayed commit was not on disk, so the reopen lost it"
        );
        assert_eq!(
            store.room_scoped_heads(scope_id, generation_id).unwrap(),
            vec![first.unsigned.operation_id]
        );
        LostRelayedCommit {
            _dir: dir,
            store,
            scope_id,
            generation_id,
            first,
            stamped,
        }
    }

    /// SW-16 (review HIGH-1, SP-4): delivery evidence stamped before a reopen
    /// that lost the relayed commits it waits for never counts as on disk,
    /// although the flush after the reopen put everything the new
    /// generation holds there.
    #[test]
    fn evidence_stamped_before_a_reopen_never_counts_on_disk() {
        let lost = a_reopen_loses_one_relayed_commit();
        let now = lost.store.relayed_commit_counts();
        assert!(
            now.epoch != lost.stamped.epoch || now.durable < lost.stamped.committed,
            "a relayed commit the reopen lost counts as on disk: stamped {:?}, now {now:?}",
            lost.stamped
        );
        assert_eq!(lost.store.relayed_dirty_since(), None);
    }

    /// SW-16: the store names the generation a reopen opened, the relayed
    /// epoch with it, so a caller keeping what it read can tell it is stale.
    #[test]
    fn the_store_names_the_generation_a_reopen_opened() {
        let lost = a_reopen_loses_one_relayed_commit();
        let generation = lost.store.database_generation();
        assert!(generation >= 1, "{generation}");
        assert_eq!(generation, lost.store.relayed_commit_counts().epoch);
    }

    /// SW-16 (review HIGH-1): the closure cache never serves an operation a
    /// reopen lost; the closure is what the database holds.
    #[test]
    fn the_closure_cache_forgets_what_a_reopen_lost() {
        let lost = a_reopen_loses_one_relayed_commit();
        assert_eq!(
            lost.store
                .room_scoped_admission_operations(lost.scope_id, lost.generation_id, 64)
                .unwrap()
                .iter()
                .map(|operation| operation.unsigned.operation_id)
                .collect::<Vec<_>>(),
            vec![lost.first.unsigned.operation_id]
        );
    }

    #[test]
    fn cached_admission_operations_match_the_uncached_closure_after_each_commit() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();

        let mut previous = None;
        for seq in 1..=5_u64 {
            let operation = commit_message(&store, &account, seq, previous, seq as u8);
            previous = Some(operation.unsigned.operation_id);

            let cached = store
                .room_scoped_admission_operations(scope_id, generation_id, 64)
                .unwrap();
            let heads = store.room_scoped_heads(scope_id, generation_id).unwrap();
            let uncached: Vec<SignedRoomScopedOperation> = store
                .room_scoped_durable_closure(scope_id, &heads, &[], 64)
                .unwrap()
                .into_values()
                .collect();
            assert_eq!(cached, uncached, "mismatch after commit {seq}");
        }
    }

    #[test]
    fn unchanged_heads_read_from_cache_without_decoding_any_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        commit_message(&store, &account, 1, None, 1);

        store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        let after_first_read = store
            .room_scoped_closure_rows_decoded
            .load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            after_first_read > 0,
            "the first read must decode the genesis operation"
        );

        store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        let after_second_read = store
            .room_scoped_closure_rows_decoded
            .load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            after_first_read, after_second_read,
            "a read with unchanged heads must not decode any row"
        );
    }

    #[test]
    fn one_new_commit_decodes_only_the_new_operation() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let first = commit_message(&store, &account, 1, None, 1);
        store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        let before = store
            .room_scoped_closure_rows_decoded
            .load(std::sync::atomic::Ordering::Relaxed);

        commit_message(&store, &account, 2, Some(first.unsigned.operation_id), 2);
        store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        let after = store
            .room_scoped_closure_rows_decoded
            .load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            after - before,
            1,
            "the delta walk must decode exactly the one newly admitted operation"
        );
    }

    /// A scope past the 10,000-operation work limit (a 5,000-member Space's
    /// governance, two records a member): reading its whole closure at that
    /// limit, as sync's `WantOps` walks once did past their point reads, is
    /// refused; the scope reader walks all of it from its head, one
    /// operation at a time.
    #[test]
    fn a_scope_past_the_work_limit_walks_through_the_scope_reader() {
        const WORK_LIMIT: u64 = MAX_SCOPED_LOG_ACTIONS as u64;
        const TOTAL: u64 = WORK_LIMIT + 50;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let mut previous = None;
        let mut seq = 1_u64;
        while seq <= TOTAL {
            let mut operations = Vec::new();
            for _ in 0..(TOTAL / 2 + 1).min(TOTAL + 1 - seq) {
                let operation = account.message(ROOM, seq, previous, (seq % 251) as u8);
                previous = Some(operation.unsigned.operation_id);
                operations.push(operation);
                seq += 1;
            }
            store
                .commit_room_scoped_relayed_admission(
                    &batch_of(&account, ROOM, operations),
                    WORK_LIMIT,
                )
                .unwrap();
        }

        assert!(matches!(
            store.room_scoped_admission_operations(scope_id, generation_id, WORK_LIMIT),
            Err(RoomScopedAdmissionError::Durable(
                room_scoped_durable::RoomScopedDurableStoreError::WorkLimit
            ))
        ));
        let reader = store.room_scoped_durable_scope_reader(scope_id).unwrap();
        let mut walked = 0_u64;
        let mut next = previous;
        while let Some(operation_id) = next {
            let operation = reader.operation(operation_id).unwrap().expect("held");
            walked += 1;
            next = operation.unsigned.id_body.previous_operation_id;
        }
        assert_eq!(walked, TOTAL);
    }

    /// The encoded size of the largest closure the existing scale fixture
    /// builds: the same `MAX_SCOPED_LOG_ACTIONS + 50` chain as
    /// `a_scope_past_the_work_limit_walks_through_the_scope_reader` -- the
    /// two records a member of a full 5,000-member Space produces. If this
    /// fits the phone cache, an oversized closure is not a real admission
    /// pattern, so refusing to cache one is correct.
    #[test]
    fn the_largest_scale_fixture_closure_fits_the_phone_closure_cache() {
        const PHONE_CLOSURE_CACHE_BYTES: usize = 16 * 1024 * 1024;
        const TOTAL: u64 = MAX_SCOPED_LOG_ACTIONS as u64 + 50;
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let closure = message_chain(&account, TOTAL);

        let encoded: usize = closure
            .iter()
            .map(|operation| encode_canonical_body(operation).unwrap().len())
            .sum();
        let cached = encoded + closure.len() * CACHED_OPERATION_OVERHEAD_BYTES;
        eprintln!(
            "largest scale fixture closure: {TOTAL} operations, {encoded} encoded bytes, \
             {cached} cached bytes"
        );
        assert!(
            cached <= PHONE_CLOSURE_CACHE_BYTES,
            "the largest scale fixture closure costs {cached} bytes, over the \
             {PHONE_CLOSURE_CACHE_BYTES}-byte phone cache"
        );
    }

    #[test]
    fn work_limit_still_errors_through_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let mut previous = None;
        for seq in 1..=3_u64 {
            let operation = commit_message(&store, &account, seq, previous, seq as u8);
            previous = Some(operation.unsigned.operation_id);
        }

        // The closure has 3 operations; a work limit of 2 must still refuse
        // it, exactly like `room_scoped_durable_closure` does uncached.
        let result = store.room_scoped_admission_operations(scope_id, generation_id, 2);
        assert!(
            matches!(
                result,
                Err(RoomScopedAdmissionError::Durable(
                    room_scoped_durable::RoomScopedDurableStoreError::WorkLimit
                ))
            ),
            "a closure over the work limit must still error: {result:?}"
        );
    }

    #[test]
    fn eviction_keeps_the_cached_bytes_under_the_bound() {
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let room1 = RoomId::from_bytes([1; 32]);
        let room2 = RoomId::from_bytes([2; 32]);
        let room3 = RoomId::from_bytes([3; 32]);
        let key_for = |room_id: RoomId| {
            let scope_id = derive_room_scope_id(&scope_log_scope(room_id)).unwrap();
            let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
            (scope_id, generation_id)
        };
        let entry_for = |room_id: RoomId, marker: u8| {
            let operation = account.message(room_id, 1, None, marker);
            let heads = vec![operation.unsigned.operation_id];
            let operations = BTreeMap::from([(operation.unsigned.operation_id, operation)]);
            (heads, operations)
        };

        // Capacity 200 bytes, three 100-byte scopes: the third insert must
        // evict exactly one existing entry to stay at or under the bound.
        let mut cache = RoomScopedClosureCache::with_capacity(200);
        let key1 = key_for(room1);
        let key2 = key_for(room2);
        let key3 = key_for(room3);
        let (heads1, ops1) = entry_for(room1, 1);
        let (heads2, ops2) = entry_for(room2, 2);
        let (heads3, ops3) = entry_for(room3, 3);

        cache.store(key1, heads1.clone(), ops1, 100);
        cache.store(key2, heads2, ops2, 100);
        assert_eq!(cache.total(), 200);

        // Touch key1 so key2, not key1, becomes the least-recently-used
        // entry once key3 needs room.
        assert!(cache.hit(key1, &heads1).is_some());
        cache.store(key3, heads3, ops3, 100);

        assert!(
            cache.contains(key1),
            "a recently touched entry must survive eviction"
        );
        assert!(
            cache.contains(key3),
            "the just-inserted entry must survive eviction"
        );
        assert!(
            !cache.contains(key2),
            "the least-recently-used entry must be evicted"
        );
        assert!(
            cache.total() <= 200,
            "total cached bytes must stay at or under the bound"
        );
    }

    #[test]
    fn a_closure_larger_than_the_cache_is_not_stored() {
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let room = RoomId::from_bytes([4; 32]);
        let scope_id = derive_room_scope_id(&scope_log_scope(room)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let key = (scope_id, generation_id);
        let operation = account.message(room, 1, None, 5);
        let heads = vec![operation.unsigned.operation_id];
        let operations = BTreeMap::from([(operation.unsigned.operation_id, operation)]);

        let mut cache = RoomScopedClosureCache::with_capacity(100);
        cache.store(key, heads, operations, 101);
        assert!(!cache.contains(key), "an oversized closure is never cached");
        assert_eq!(cache.total(), 0);
    }

    #[test]
    fn a_released_cache_reads_the_same_closure_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        commit_message(&store, &account, 1, None, 1);

        let first = store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        store.release_room_scoped_closure_cache();
        let second = store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        assert_eq!(first, second);
    }

    /// A delta putting a stub for each of `operations` (P-SPACE-CHECKPOINTS
    /// SC4b).
    fn stubs_for(scope_id: RoomScopeId, operations: &[RoomOperationId]) -> RoomScopedIndexDelta {
        let mut index = RoomScopedIndexDelta::default();
        for &operation_id in operations {
            index.put(
                RoomScopedIndexTable::GovStubs,
                &gov_stubs_key(scope_id, operation_id),
                b"stub",
            );
        }
        index
    }

    /// P-SPACE-CHECKPOINTS SC4b: a pruned operation's stub stops both closure
    /// walks, the cached one forgets what it held, and a prune without a
    /// stub writes nothing.
    #[test]
    fn closure_walks_stop_at_a_pruned_operations_stub() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let mut ids = Vec::new();
        for seq in 1..=4_u64 {
            let operation = commit_message(&store, &account, seq, ids.last().copied(), seq as u8);
            ids.push(operation.unsigned.operation_id);
        }
        assert_eq!(
            store
                .room_scoped_admission_operations(scope_id, generation_id, 64)
                .unwrap()
                .len(),
            4
        );

        let error = store
            .prune_room_scoped_operations(scope_id, &ids[..2], &stubs_for(scope_id, &ids[..1]))
            .unwrap_err();
        assert!(matches!(
            error,
            RoomScopedAdmissionError::PruneWithoutStub { operation_id } if operation_id == ids[1]
        ));
        assert!(
            store
                .room_scoped_durable_operation(scope_id, ids[0])
                .unwrap()
                .is_some()
        );

        store
            .prune_room_scoped_operations(scope_id, &ids[..2], &stubs_for(scope_id, &ids[..2]))
            .unwrap();
        assert!(
            store
                .room_scoped_durable_operation(scope_id, ids[0])
                .unwrap()
                .is_none()
        );
        let kept: Vec<RoomOperationId> = store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap()
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();
        let mut expected = ids[2..].to_vec();
        expected.sort_unstable();
        assert_eq!(kept, expected);
        let heads = store.room_scoped_heads(scope_id, generation_id).unwrap();
        let uncached: Vec<RoomOperationId> = store
            .room_scoped_durable_closure(scope_id, &heads, &[], 64)
            .unwrap()
            .into_keys()
            .collect();
        assert_eq!(uncached, expected);
    }

    /// A missing operation with no stub is still a broken store, not a
    /// boundary.
    #[test]
    fn a_missing_operation_without_a_stub_still_fails_the_walk() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let first = commit_message(&store, &account, 1, None, 1);
        commit_message(&store, &account, 2, Some(first.unsigned.operation_id), 2);
        let write = store.database().begin_write().unwrap();
        prune_in_write(
            &write,
            scope_id,
            &[first.unsigned.operation_id],
            &RoomScopedIndexDelta::default(),
        )
        .unwrap();
        write.commit().unwrap();

        let heads = store.room_scoped_heads(scope_id, generation_id).unwrap();
        assert!(matches!(
            store.room_scoped_durable_closure(scope_id, &heads, &[], 64),
            Err(room_scoped_durable::RoomScopedDurableStoreError::MissingOperation {
                operation_id
            }) if operation_id == first.unsigned.operation_id
        ));
    }

    /// `ROOM`'s scope-log heads in `store`.
    fn scope_log_heads(store: &Store) -> Vec<RoomOperationId> {
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        store.room_scoped_heads(scope_id, generation_id).unwrap()
    }

    /// A chain of `length` messages in `ROOM`'s scope-log scope, each naming
    /// the one before it as its predecessor, oldest first.
    fn message_chain(account: &Account, length: u64) -> Vec<SignedRoomScopedOperation> {
        let mut chain = Vec::new();
        let mut previous = None;
        for seq in 1..=length {
            let operation = account.message(ROOM, seq, previous, (seq % 251) as u8);
            previous = Some(operation.unsigned.operation_id);
            chain.push(operation);
        }
        chain
    }

    /// A fresh store and one account.
    fn heads_fixture() -> (tempfile::TempDir, Store, Account) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        (dir, store, account)
    }

    #[test]
    fn parent_and_child_committed_child_first_leave_one_head() {
        let (_dir, store, account) = heads_fixture();
        let chain = message_chain(&account, 2);
        let child = chain[1].unsigned.operation_id;
        let batch = batch_of(&account, ROOM, vec![chain[1].clone(), chain[0].clone()]);

        let outcome = store.commit_room_scoped_admission(&batch, 64).unwrap();

        assert_eq!(scope_log_heads(&store), vec![child]);
        assert_eq!(outcome.heads.len(), 1);
        assert_eq!(outcome.heads[0].heads, vec![child]);
    }

    #[test]
    fn chain_committed_in_reverse_id_order_leaves_one_head() {
        let (_dir, store, account) = heads_fixture();
        let chain = message_chain(&account, 8);
        let newest = chain[7].unsigned.operation_id;
        let mut operations = chain;
        operations.sort_by_key(|operation| std::cmp::Reverse(operation.unsigned.operation_id));

        store
            .commit_room_scoped_admission(&batch_of(&account, ROOM, operations), 64)
            .unwrap();

        assert_eq!(scope_log_heads(&store), vec![newest]);
    }

    #[test]
    fn two_concurrent_children_of_one_parent_leave_two_heads() {
        let (_dir, store, account) = heads_fixture();
        let parent = account.message(ROOM, 1, None, 1);
        let parent_id = parent.unsigned.operation_id;
        let left = account.message(ROOM, 2, Some(parent_id), 2);
        let right = account.message(ROOM, 2, Some(parent_id), 3);
        let mut expected = vec![left.unsigned.operation_id, right.unsigned.operation_id];
        expected.sort_unstable();

        let batch = batch_of(&account, ROOM, vec![right, parent, left]);
        store.commit_room_scoped_admission(&batch, 64).unwrap();

        assert_eq!(scope_log_heads(&store), expected);
    }

    /// A chain one longer than the head-set bound, newest first: inserting
    /// each operation before retiring any dependency would pass the bound
    /// partway through, but the batch leaves one head, which is all the
    /// bound applies to.
    #[test]
    fn reverse_chain_past_the_heads_bound_commits_with_one_head() {
        let (_dir, store, account) = heads_fixture();
        let length = u64::try_from(MAX_ROOM_SCOPED_ADMISSION_HEADS + 1).unwrap();
        let mut chain = message_chain(&account, length);
        let newest = chain.last().unwrap().unsigned.operation_id;
        chain.reverse();

        store
            .commit_room_scoped_admission(&batch_of(&account, ROOM, chain), 4_096)
            .unwrap();

        assert_eq!(scope_log_heads(&store), vec![newest]);
    }

    /// A synthetic operation id, distinct for every `index`.
    fn synthetic_operation_id(index: usize) -> RoomOperationId {
        let mut bytes = [0xA0; 32];
        bytes[..8].copy_from_slice(&u64::try_from(index).unwrap().to_le_bytes());
        RoomOperationId::from_bytes(bytes)
    }

    type ScopeGeneration = (RoomScopeId, RoomScopeGenerationId);
    type HeadsCache = BTreeMap<ScopeGeneration, BTreeSet<RoomOperationId>>;

    /// Two synthetic touched scopes, the first holding one head more than
    /// the head-set bound and the second one head, each with its generation.
    fn synthetic_heads_cache() -> (ScopeGeneration, ScopeGeneration, HeadsCache) {
        let crowded = (
            RoomScopeId::from_bytes([1; 32]),
            RoomScopeGenerationId::from_bytes([2; 32]),
        );
        let quiet = (
            RoomScopeId::from_bytes([3; 32]),
            RoomScopeGenerationId::from_bytes([4; 32]),
        );
        let over_bound = (0..=MAX_ROOM_SCOPED_ADMISSION_HEADS)
            .map(synthetic_operation_id)
            .collect();
        let one_head = BTreeSet::from([synthetic_operation_id(0)]);
        let heads_cache = BTreeMap::from([(crowded, over_bound), (quiet, one_head)]);
        (crowded, quiet, heads_cache)
    }

    /// Heads still over the bound once the batch's dependencies are retired
    /// fail with `HeadsLimit` for their own scope -- a dependency retired in
    /// another scope, even one naming the same id, frees nothing there.
    #[test]
    fn heads_over_the_bound_after_retiring_dependencies_fail_for_their_scope() {
        let (crowded, quiet, mut heads_cache) = synthetic_heads_cache();
        let elsewhere = vec![(quiet.0, quiet.1, vec![synthetic_operation_id(0)])];

        let result = retire_batch_dependencies(&mut heads_cache, &elsewhere);

        assert!(
            matches!(
                result,
                Err(RoomScopedAdmissionError::HeadsLimit {
                    scope_id,
                    generation_id,
                }) if (scope_id, generation_id) == crowded
            ),
            "heads over the bound must fail for their scope: {result:?}"
        );
    }

    /// Heads over the bound only before the batch's dependencies are retired
    /// pass: the bound applies to the heads the batch leaves.
    #[test]
    fn heads_over_the_bound_only_before_retiring_dependencies_pass() {
        let (crowded, quiet, mut heads_cache) = synthetic_heads_cache();
        let retired = vec![(crowded.0, crowded.1, vec![synthetic_operation_id(0)])];

        retire_batch_dependencies(&mut heads_cache, &retired).unwrap();

        assert_eq!(heads_cache[&crowded].len(), MAX_ROOM_SCOPED_ADMISSION_HEADS);
        assert!(!heads_cache[&crowded].contains(&synthetic_operation_id(0)));
        assert_eq!(
            heads_cache[&quiet],
            BTreeSet::from([synthetic_operation_id(0)]),
            "a dependency retired in one scope must leave another scope's heads alone"
        );
    }

    /// `account`'s author chain in `ROOM`'s scope-log scope.
    fn scope_log_chain(account: &Account) -> RoomScopedAuthorChain {
        RoomScopedAuthorChain {
            room_id: ROOM,
            scope_id: derive_room_scope_id(&scope_log_scope(ROOM)).unwrap(),
            author_account_id: account.root.account_id(),
            author_device_id: account.device.device_id(),
            author_device_generation: account.device.generation(),
        }
    }

    fn tip_of(operation: &SignedRoomScopedOperation) -> RoomScopedAuthorChainTip {
        RoomScopedAuthorChainTip {
            author_seq: operation.unsigned.id_body.author_seq,
            operation_id: operation.unsigned.operation_id,
        }
    }

    /// ADR 0055 plan slice P3: an author chain's tip follows every admission
    /// commit -- ordinary and relayed -- whatever order a batch lists the
    /// chain in; re-admitting an older operation leaves it alone, and it
    /// survives a reopen.
    #[test]
    fn author_chain_tip_follows_every_commit_path_and_survives_reopen() {
        let (dir, store, account) = heads_fixture();
        let chain = scope_log_chain(&account);
        let operations = message_chain(&account, 5);
        assert_eq!(store.room_scoped_author_chain_tip(&chain).unwrap(), None);

        store
            .commit_room_scoped_admission(
                &batch_of(&account, ROOM, vec![operations[0].clone()]),
                64,
            )
            .unwrap();
        assert_eq!(
            store.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip_of(&operations[0]))
        );

        store
            .commit_room_scoped_relayed_admission(
                &batch_of(&account, ROOM, vec![operations[1].clone()]),
                64,
            )
            .unwrap();
        assert_eq!(
            store.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip_of(&operations[1]))
        );

        store
            .commit_room_scoped_admission(
                &batch_of(&account, ROOM, vec![operations[2].clone()]),
                64,
            )
            .unwrap();
        assert_eq!(
            store.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip_of(&operations[2]))
        );

        let newest_first = vec![operations[4].clone(), operations[3].clone()];
        store
            .commit_room_scoped_admission(&batch_of(&account, ROOM, newest_first), 64)
            .unwrap();
        assert_eq!(
            store.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip_of(&operations[4]))
        );

        store
            .commit_room_scoped_admission(
                &batch_of(&account, ROOM, vec![operations[1].clone()]),
                64,
            )
            .unwrap();
        let tip = store.room_scoped_author_chain_tip(&chain).unwrap();
        assert_eq!(
            tip,
            Some(tip_of(&operations[4])),
            "re-admitting an older operation must not lower the tip"
        );

        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip_of(&operations[4]))
        );
    }

    /// ADR 0055 plan slice P3: a tip is kept per chain -- the same device's
    /// next generation, another device, account or scope each have their own
    /// (a scope id is derived from its room, so the scope tells rooms apart)
    /// -- and never goes down: by `author_seq` first, then by
    /// operation id among equal sequences.
    #[test]
    fn author_chain_tips_are_kept_per_chain_and_never_lowered() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let chain = RoomScopedAuthorChain {
            room_id: ROOM,
            scope_id: RoomScopeId::from_bytes([1; 32]),
            author_account_id: AccountId::from_bytes([2; 32]),
            author_device_id: DeviceId::from_bytes([3; 32]),
            author_device_generation: 1,
        };
        let others = [
            RoomScopedAuthorChain {
                author_device_generation: 2,
                ..chain
            },
            RoomScopedAuthorChain {
                author_device_id: DeviceId::from_bytes([4; 32]),
                ..chain
            },
            RoomScopedAuthorChain {
                author_account_id: AccountId::from_bytes([5; 32]),
                ..chain
            },
            RoomScopedAuthorChain {
                scope_id: RoomScopeId::from_bytes([6; 32]),
                ..chain
            },
        ];
        let tip = |author_seq: u64, marker: u8| RoomScopedAuthorChainTip {
            author_seq,
            operation_id: RoomOperationId::from_bytes([marker; 32]),
        };
        let raise = |tips: BTreeMap<RoomScopedAuthorChain, RoomScopedAuthorChainTip>| {
            let write = store.database().begin_write().unwrap();
            raise_author_chain_tips(
                &mut write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS).unwrap(),
                &tips,
            )
            .unwrap();
            write.commit().unwrap();
        };

        raise(BTreeMap::from([(chain, tip(3, 9))]));
        for other in &others {
            let held = store.room_scoped_author_chain_tip(other).unwrap();
            assert_eq!(held, None, "{other:?}");
        }

        raise(BTreeMap::from([(chain, tip(2, 200))]));
        raise(BTreeMap::from([(chain, tip(3, 8))]));
        let kept = store.room_scoped_author_chain_tip(&chain).unwrap();
        assert_eq!(
            kept,
            Some(tip(3, 9)),
            "a lower sequence, or an equal one under a lower id, must not lower the tip"
        );

        raise(BTreeMap::from([
            (chain, tip(3, 10)),
            (others[0], tip(1, 1)),
        ]));
        assert_eq!(
            store.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip(3, 10))
        );
        let next_generation = store.room_scoped_author_chain_tip(&others[0]).unwrap();
        assert_eq!(
            next_generation,
            Some(tip(1, 1)),
            "a device's next generation starts its own chain"
        );
    }

    /// Schema 131: an admission's heads, author tip and revision are rows of
    /// the one chain-rows table, each at its own tag after its owner -- the
    /// scope for heads and tips, the room for the revision -- beside a chain
    /// position the same batch indexes under that scope, and every one reads
    /// back through its own reader.
    #[test]
    fn heads_tip_and_revision_are_chain_rows_under_their_owners() {
        use crate::room_scoped_index::physical::{
            CHAIN_AUTHOR_TIP, CHAIN_HEADS, CHAIN_POSITION, CHAIN_REVISION,
        };
        let (_dir, store, account) = heads_fixture();
        let operations = message_chain(&account, 2);
        let chain = scope_log_chain(&account);
        let position = crate::chain_positions_key(
            chain.scope_id,
            chain.author_device_id,
            chain.author_device_generation,
            1,
            operations[0].unsigned.operation_id,
        );
        let mut batch = batch_of(&account, ROOM, operations.clone());
        let mut index = RoomScopedIndexDelta::for_room(ROOM);
        index.put(RoomScopedIndexTable::ChainPositions, &position, b"position");
        batch.index = index;
        let outcome = store.commit_room_scoped_admission(&batch, 64).unwrap();

        let stored = |tag: u8, rest: &[&[u8]]| {
            let mut key = chain.scope_id.as_bytes().to_vec();
            key.push(tag);
            for part in rest {
                key.extend_from_slice(part);
            }
            key
        };
        let generation = room_scoped_durable::genesis_generation_id(chain.scope_id).unwrap();
        let read = store.database().begin_read().unwrap();
        let rows = read.open_table(schema::ROOM_SCOPED_CHAIN_ROWS).unwrap();
        let raw = |key: &[u8]| rows.get(key).unwrap().map(|value| value.value().to_vec());

        let heads = raw(&stored(CHAIN_HEADS, &[generation.as_bytes().as_slice()])).unwrap();
        assert_eq!(decode_heads_row(&heads).unwrap(), scope_log_heads(&store));
        assert_eq!(
            scope_log_heads(&store),
            vec![operations[1].unsigned.operation_id]
        );

        let tip = raw(&stored(
            CHAIN_AUTHOR_TIP,
            &[
                chain.author_account_id.as_bytes().as_slice(),
                chain.author_device_id.as_bytes().as_slice(),
                chain.author_device_generation.to_be_bytes().as_slice(),
            ],
        ))
        .unwrap();
        assert_eq!(
            decode_author_chain_tip(&tip).unwrap(),
            tip_of(&operations[1])
        );
        assert_eq!(
            store.room_scoped_author_chain_tip(&chain).unwrap(),
            Some(tip_of(&operations[1]))
        );

        let mut revision_at = ROOM.as_bytes().to_vec();
        revision_at.push(CHAIN_REVISION);
        assert_eq!(
            raw(&revision_at),
            Some(outcome.revision.to_be_bytes().to_vec())
        );
        assert_eq!(store.room_scoped_revision(ROOM).unwrap(), outcome.revision);

        assert_eq!(
            raw(&stored(CHAIN_POSITION, &[&position[32..]])),
            Some(b"position".to_vec())
        );
        let mut scope_end = chain.scope_id.as_bytes().to_vec();
        scope_end.extend_from_slice(&[u8::MAX; 76]);
        assert_eq!(
            store
                .room_scoped_index_range(
                    RoomScopedIndexTable::ChainPositions,
                    chain.scope_id.as_bytes(),
                    &scope_end,
                    usize::MAX,
                )
                .unwrap(),
            vec![(position.to_vec(), b"position".to_vec())],
            "the scope's heads and tip never read as its positions"
        );
        assert!(
            store
                .room_scoped_index_range(
                    RoomScopedIndexTable::Chains,
                    chain.scope_id.as_bytes(),
                    &scope_end,
                    usize::MAX,
                )
                .unwrap()
                .is_empty()
        );
    }

    /// ADR 0055 plan slice S46c (design doc section 2.6 class C3, section 3.3
    /// "Kept: the scope registry, without its read cap"): [`Store::room_scoped_known_scopes`]
    /// no longer refuses past the old `MAX_ROOM_SCOPED_ADMISSION_OPERATIONS`
    /// ceiling -- a room may register more scopes than that and still read
    /// every one of them back.
    #[test]
    fn known_scopes_has_no_read_cap() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let total = MAX_SCOPED_LOG_ACTIONS + 1;
        let write = store.database().begin_write().unwrap();
        for index in 0..total {
            let marker = (index as u32).to_be_bytes();
            let mut channel_bytes = [0_u8; 32];
            channel_bytes[..4].copy_from_slice(&marker);
            channel_bytes[31] |= 1;
            let scope = RoomScopeIdBody {
                version: WireVersion::new(),
                kind: RoomScopeKind::CHANNEL_AUTHORITY,
                room_id: ROOM,
                channel_id: Some(RoomChannelId::from_bytes(channel_bytes)),
                subject_account_id: None,
                authority_grant_id: None,
            };
            let scope_id = derive_room_scope_id(&scope).unwrap();
            register_scope_in_write(&write, ROOM, scope_id, &scope).unwrap();
        }
        write.commit().unwrap();

        let scopes = store.room_scoped_known_scopes(ROOM).unwrap();
        assert_eq!(scopes.len(), total);
    }

    /// Writes one raw `ROOM_SCOPED_ADMISSION_SCOPES` row per `(room, scope)`
    /// pair. [`Store::room_scoped_known_rooms`] reads only keys, so the value
    /// is a placeholder.
    fn seed_scope_registry_rows(store: &Store, rows: &[(RoomId, [u8; 32])]) {
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)
                .unwrap();
            for (room_id, scope_bytes) in rows {
                let key = scope_registry_key(*room_id, RoomScopeId::from_bytes(*scope_bytes));
                table.insert(key.as_slice(), [1_u8].as_slice()).unwrap();
            }
        }
        write.commit().unwrap();
    }

    /// The pre-R-SPACE-5 read: every registry row, deduplicated by room.
    fn known_rooms_by_full_scan(store: &Store) -> Vec<RoomId> {
        let read = store.database().begin_read().unwrap();
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)
            .unwrap();
        let mut rooms = BTreeSet::new();
        for entry in table.iter().unwrap() {
            let (key, _value) = entry.unwrap();
            let room_id_bytes: [u8; 32] = key.value()[..32].try_into().unwrap();
            rooms.insert(RoomId::from_bytes(room_id_bytes));
        }
        rooms.into_iter().collect()
    }

    fn scope_bytes(marker: u32) -> [u8; 32] {
        let mut bytes = [0x5a_u8; 32];
        bytes[..4].copy_from_slice(&marker.to_be_bytes());
        bytes
    }

    /// Plan P-SPACE-SCALE R-SPACE-5: the skip-scan lists exactly what the old
    /// full scan listed -- rooms with one and with many scopes, rooms and
    /// scopes at both key-space edges, and rooms a device has left, which
    /// keep their rows -- while reading one row per room.
    #[test]
    fn known_rooms_skip_scan_lists_each_room_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(store.room_scoped_known_rooms().unwrap(), Vec::new());

        let lowest = RoomId::from_bytes([0x00; 32]);
        let highest = RoomId::from_bytes([0xff; 32]);
        let single = RoomId::from_bytes([0x10; 32]);
        let busy = RoomId::from_bytes([0x80; 32]);
        let left = RoomId::from_bytes([0x81; 32]);
        let mut rows = vec![
            (lowest, [0x00; 32]),
            (lowest, [0xff; 32]),
            (highest, [0x00; 32]),
            (highest, [0xff; 32]),
            (single, scope_bytes(7)),
        ];
        for marker in 0..300 {
            rows.push((busy, scope_bytes(marker)));
            rows.push((left, scope_bytes(marker)));
        }
        rows.push((busy, [0xff; 32]));
        seed_scope_registry_rows(&store, &rows);

        take_known_rooms_rows_read();
        let rooms = store.room_scoped_known_rooms().unwrap();
        assert_eq!(take_known_rooms_rows_read(), 5, "one row per room");
        assert_eq!(rooms, vec![lowest, single, busy, left, highest]);
        assert_eq!(rooms, known_rooms_by_full_scan(&store));
    }

    /// Plan P-SPACE-SCALE R-SPACE-5: rows read per call follow the room count;
    /// a hundredfold more scopes per room reads not one row more.
    #[test]
    fn known_rooms_rows_read_grow_with_rooms_not_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let rooms: Vec<RoomId> = (1..=3_u8)
            .map(|byte| RoomId::from_bytes([byte; 32]))
            .collect();
        let first_scopes: Vec<(RoomId, [u8; 32])> = rooms
            .iter()
            .map(|room_id| (*room_id, scope_bytes(0)))
            .collect();
        seed_scope_registry_rows(&store, &first_scopes);

        take_known_rooms_rows_read();
        assert_eq!(store.room_scoped_known_rooms().unwrap(), rooms);
        let rows_with_one_scope = take_known_rooms_rows_read();

        let more_scopes: Vec<(RoomId, [u8; 32])> = rooms
            .iter()
            .flat_map(|room_id| (1..100).map(move |marker| (*room_id, scope_bytes(marker))))
            .collect();
        seed_scope_registry_rows(&store, &more_scopes);
        assert_eq!(store.room_scoped_known_rooms().unwrap(), rooms);
        assert_eq!(take_known_rooms_rows_read(), rows_with_one_scope);
        assert_eq!(rows_with_one_scope, rooms.len());

        let fourth = RoomId::from_bytes([4; 32]);
        seed_scope_registry_rows(&store, &[(fourth, scope_bytes(0))]);
        assert_eq!(store.room_scoped_known_rooms().unwrap().len(), 4);
        assert_eq!(take_known_rooms_rows_read(), rows_with_one_scope + 1);
    }

    /// Plan P-SPACE-SCALE R-SPACE-5: the old 4,096-room read bound is gone.
    #[test]
    fn known_rooms_has_no_upper_bound() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let rows: Vec<(RoomId, [u8; 32])> = (0..5_000_u32)
            .map(|index| {
                let mut room_bytes = [0_u8; 32];
                room_bytes[..4].copy_from_slice(&index.to_be_bytes());
                (RoomId::from_bytes(room_bytes), scope_bytes(index))
            })
            .collect();
        seed_scope_registry_rows(&store, &rows);

        let rooms = store.room_scoped_known_rooms().unwrap();
        assert_eq!(rooms.len(), 5_000);
        assert_eq!(rooms, known_rooms_by_full_scan(&store));
    }

    /// ADR 0055 plan slice S46d (design doc section 4.1 "one signature check
    /// per operation"): committing a [`hub_room::VerifiedRoomScopedOperation`]
    /// writes exactly the canonical bytes of the operation the token carries,
    /// under its scope and operation id, and reads back as that operation.
    #[test]
    fn token_commit_writes_exactly_the_operation_row_the_token_carries() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 21, 21);
        let operation = account.message(ROOM, 1, None, 40);
        let batch = batch_of(&account, ROOM, vec![operation.clone()]);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let operation_id = operation.unsigned.operation_id;

        store.commit_room_scoped_admission(&batch, 64).unwrap();

        let read = store.database().begin_read().unwrap();
        let table = read
            .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
            .unwrap();
        let row = table
            .get(operation_key(scope_id, operation_id).as_slice())
            .unwrap()
            .map(|value| value.value().to_vec());
        let carried = encode_canonical_body(batch.operations.as_slice()[0].operation()).unwrap();
        assert_eq!(row, Some(carried));
        assert_eq!(
            store
                .room_scoped_durable_operation(scope_id, operation_id)
                .unwrap(),
            Some(operation)
        );
    }

    /// An index delta putting `operation`'s own content row.
    fn content_row(operation: &SignedRoomScopedOperation) -> RoomScopedIndexDelta {
        let mut index = RoomScopedIndexDelta::default();
        index.put(
            RoomScopedIndexTable::Content,
            &content_key(operation.unsigned.operation_id),
            b"content",
        );
        index
    }

    /// `operation`'s content row in `store`, if any.
    fn content_row_of(store: &Store, operation: &SignedRoomScopedOperation) -> Option<Vec<u8>> {
        store
            .room_scoped_index_get(
                RoomScopedIndexTable::Content,
                &content_key(operation.unsigned.operation_id),
            )
            .unwrap()
    }

    /// ADR 0055 plan slice S46d: a batch's index delta rolls back with a
    /// batch the stable re-read fault aborts, and commits with the same
    /// batch once nothing faults.
    #[test]
    fn index_delta_rolls_back_with_a_faulted_batch_and_commits_with_a_clean_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let operation = account.message(ROOM, 1, None, 5);
        let mut batch = batch_of(&account, ROOM, vec![operation.clone()]);
        batch.index = content_row(&operation);

        let result = commit_room_scoped_admission_inner(
            &store,
            &batch,
            64,
            AdmissionFault::CorruptFirstOperation,
        );
        assert!(matches!(
            result,
            Err(RoomScopedAdmissionError::StableReadMismatch)
        ));
        assert_eq!(content_row_of(&store, &operation), None);

        let outcome = store.commit_room_scoped_admission(&batch, 64).unwrap();
        assert_eq!(outcome.revision, 1);
        assert_eq!(
            content_row_of(&store, &operation),
            Some(b"content".to_vec())
        );
    }

    /// ADR 0055 plan slice S46d: index rows already written in the batch's
    /// transaction roll back with it when a later step -- here the revision
    /// bump, over a revision counter at its ceiling -- fails.
    #[test]
    fn index_delta_rolls_back_when_the_batch_fails_after_applying_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let write = store.database().begin_write().unwrap();
        set_room_revision(
            &mut write.open_table(schema::ROOM_SCOPED_CHAIN_ROWS).unwrap(),
            ROOM,
            u64::MAX,
        )
        .unwrap();
        write.commit().unwrap();
        let operation = account.message(ROOM, 1, None, 5);
        let mut batch = batch_of(&account, ROOM, vec![operation.clone()]);
        batch.index = content_row(&operation);

        let result = store.commit_room_scoped_admission(&batch, 64);

        assert!(
            matches!(
                result,
                Err(RoomScopedAdmissionError::Store(StoreError::Corrupt(_)))
            ),
            "the revision bump must fail: {result:?}"
        );
        assert_eq!(content_row_of(&store, &operation), None);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        assert_eq!(
            store
                .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
                .unwrap(),
            None
        );
    }

    /// ADR 0055 plan slice S46d: a batch with index rows but no operation or
    /// object writes its rows and leaves the room's revision where it was.
    #[test]
    fn index_only_batch_leaves_the_revision_alone() {
        let (_dir, store, account) = heads_fixture();
        let operation = commit_message(&store, &account, 1, None, 1);
        assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 1);

        let mut batch = batch_of(&account, ROOM, Vec::new());
        batch.index = content_row(&operation);
        let outcome = store.commit_room_scoped_admission(&batch, 64).unwrap();

        assert_eq!(outcome.revision, 1);
        assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 1);
        assert_eq!(
            content_row_of(&store, &operation),
            Some(b"content".to_vec())
        );
    }

    #[test]
    fn mismatched_index_room_context_rejects_before_durable_admission() {
        let (_dir, store, account) = heads_fixture();
        let operation = account.message(ROOM, 1, None, 5);
        let mut batch = batch_of(&account, ROOM, vec![operation.clone()]);
        let mut delta = crate::RoomScopedIndexDelta::for_room(RoomId::from_bytes([91; 32]));
        delta.put(
            crate::RoomScopedIndexTable::Content,
            &crate::content_key(operation.unsigned.operation_id),
            b"must-not-land",
        );
        batch.index = delta;
        assert!(matches!(
            store.commit_room_scoped_admission(&batch, 64),
            Err(RoomScopedAdmissionError::WrongRoom)
        ));
        assert_eq!(store.room_scoped_revision(ROOM).unwrap(), 0);
        assert_eq!(content_row_of(&store, &operation), None);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        assert_eq!(
            store
                .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
                .unwrap(),
            None
        );
    }

    #[test]
    fn sealed_commit_witness_covers_content_revision_and_intervening_external_governance() {
        let (_dir, store, account) = heads_fixture();
        store.begin_mirror_epoch(ROOM, 0, true).unwrap();
        let cached = store.mirror_governance_stamp(ROOM).unwrap();
        let first = account.message(ROOM, 1, None, 5);
        let batch = batch_of(&account, ROOM, vec![first.clone()]);
        let outcome = store.commit_room_scoped_admission(&batch, 64).unwrap();
        let commit = outcome.mirror_governance_commit().unwrap();
        assert_eq!(commit.before(), cached);
        assert_eq!(commit.after().admission_revision(), outcome.revision);
        assert_ne!(commit.after(), cached);
        assert_eq!(commit.after(), store.mirror_governance_stamp(ROOM).unwrap());
        let actor_old = commit.after();
        let mut external = crate::RoomScopedIndexDelta::for_room(ROOM);
        external.put(
            crate::RoomScopedIndexTable::GovSubjects,
            &[91; 64],
            b"external-derived-change",
        );
        store.commit_room_scoped_index(&external).unwrap();
        let second = account.message(ROOM, 2, Some(first.unsigned.operation_id), 6);
        let outcome = store
            .commit_room_scoped_admission(&batch_of(&account, ROOM, vec![second]), 64)
            .unwrap();
        let commit = outcome.mirror_governance_commit().unwrap();
        assert_ne!(commit.before(), actor_old);
        assert_eq!(commit.after(), store.mirror_governance_stamp(ROOM).unwrap());
    }

    #[test]
    fn corrupt_or_exhausted_governance_metadata_never_blocks_signed_admission() {
        for raw in [b"malformed".to_vec(), {
            // Existing key-bound row codec. MAX is valid before the write.
            let mut key = b"gov-index/".to_vec();
            key.extend_from_slice(ROOM.as_bytes());
            let mut raw = postcard::to_allocvec(&u64::MAX).unwrap();
            let mut hash = blake3::Hasher::new_derive_key("hub.mirror-bookkeeping-row.v1");
            hash.update(&key);
            hash.update(&raw);
            raw.extend_from_slice(hash.finalize().as_bytes());
            raw
        }] {
            let (_dir, store, account) = heads_fixture();
            store.begin_mirror_epoch(ROOM, 0, true).unwrap();
            let mut key = b"gov-index/".to_vec();
            key.extend_from_slice(ROOM.as_bytes());
            let write = store.database().begin_write().unwrap();
            write
                .open_table(schema::MIRROR_ROOM_PROGRESS)
                .unwrap()
                .insert(key.as_slice(), raw.as_slice())
                .unwrap();
            write.commit().unwrap();
            let operation = account.message(ROOM, 1, None, 5);
            let mut batch = batch_of(&account, ROOM, vec![operation.clone()]);
            batch.index = crate::RoomScopedIndexDelta::for_room(ROOM);
            batch.index.put(
                crate::RoomScopedIndexTable::GovSubjects,
                &[91; 64],
                b"ordinary",
            );
            let outcome = store.commit_room_scoped_admission(&batch, 64).unwrap();
            assert!(outcome.mirror_governance_commit().is_none());
            assert_eq!(outcome.revision, 1);
            let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
            assert!(
                store
                    .room_scoped_durable_operation(scope_id, operation.unsigned.operation_id)
                    .unwrap()
                    .is_some()
            );
            assert!(store.mirror_governance_stamp(ROOM).is_err());
        }
    }
    #[test]
    fn duplicate_attachment_origin_requires_exact_existing_record_and_preserves_all_originals() {
        use crate::{
            PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind, PhysicalBlobStoreError,
        };
        use hub_core::{
            channel_object::{ChannelObjectIdentity, ChannelObjectKind},
            channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
            ids::ChannelKeyEpochId,
        };
        use hub_crypto::{IrohEndpointSecret, VaultPassword, VaultRecord};
        for missing in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(Some(dir.path())).unwrap();
            let mut account = Account::new(FIRST_MNEMONIC, 71, 72);
            let endpoint = IrohEndpointSecret::from_bytes([72; 32]);
            let authorization = account
                .root
                .authorize_device(
                    &account.device,
                    endpoint.endpoint_id(),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            account.governance = vec![authorization.clone()];
            account.manifest = hub_viewbase::validate_complete_governance(
                account.root.account_id(),
                &account.governance,
            )
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
            let mnemonic = AccountMnemonic::import(FIRST_MNEMONIC).unwrap();
            let password = VaultPassword::new("duplicate-origin-exact-record");
            let root_vault =
                VaultRecord::seal_root_password(&mnemonic, &password, &mut Entropy(74)).unwrap();
            let device_vault = VaultRecord::seal_device_password(
                account.root.account_id(),
                &account.device,
                &endpoint,
                &password,
                &mut Entropy(75),
            )
            .unwrap();
            store
                .install_initial_identity(
                    &crate::InitialIdentity::new(root_vault, device_vault, authorization).unwrap(),
                )
                .unwrap();
            let channel = RoomChannelId::from_bytes([76; 32]);
            let membership = RoomOperationId::from_bytes([77; 32]);
            let scope = RoomScopeIdBody {
                version: WireVersion::new(),
                kind: RoomScopeKind::WRITER_LANE,
                room_id: ROOM,
                channel_id: Some(channel),
                subject_account_id: Some(account.root.account_id()),
                authority_grant_id: Some(membership),
            };
            let identity = ChannelObjectIdentity {
                version: WireVersion::new(),
                scope,
                kind: ChannelObjectKind::ATTACHMENT,
                author_account_id: account.root.account_id(),
                author_device_id: account.device.device_id(),
                author_device_generation: 1,
                object_nonce: [78; 32],
                message: None,
            };
            let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
                &hub_crypto::ChannelEpochKey::try_from_bytes([79; 32]).unwrap(),
                &identity,
                b"real authenticated attachment original",
                &mut Entropy(80),
            )
            .unwrap();
            let publication = ChannelObjectPublication {
                ext: Default::default(),
                version: WireVersion::new(),
                kind: ChannelPublicationKind::ATTACHMENT,
                commitment: encrypted.commitment,
                original_create_operation_id: None,
                epoch_id: ChannelKeyEpochId::from_bytes([81; 32]),
            };
            let channel_scope = RoomScopeIdBody {
                kind: RoomScopeKind::CHANNEL_AUTHORITY,
                channel_id: Some(channel),
                ..scope_log_scope(ROOM)
            };
            let mut operation_authority = scoped_operation_authority(ROOM);
            operation_authority.channel_scope = Some(channel_scope);
            operation_authority.authorizing_grant = RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_OPERATION,
                operation_id: Some(membership),
            };
            let body = RoomScopedOperationIdBody {
                ext: Default::default(),
                version: WireVersion::new(),
                scope,
                author_account_id: account.root.account_id(),
                author_device_id: account.device.device_id(),
                author_device_generation: 1,
                author_manifest_id: account.manifest.manifest_id,
                author_seq: 1,
                previous_operation_id: None,
                causal_parents: BoundedVec::new(Vec::new()).unwrap(),
                authority: operation_authority,
                created_at_ms: 100,
                operation_kind: RoomOperationKind::MESSAGE,
                operation_body: BoundedBytes::new(encode_canonical_body(&publication).unwrap())
                    .unwrap(),
            };
            let original = account
                .device
                .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                    version: WireVersion::new(),
                    operation_id: derive_room_scoped_operation_id(&body).unwrap(),
                    id_body: body,
                })
                .unwrap();
            let batch = batch_of(&account, ROOM, vec![original.clone()]);
            // The ordinary verified original already exists; this helper may
            // preserve its owner but must never repair arbitrary physical rows.
            store.commit_room_scoped_admission(&batch, 64).unwrap();
            let binding = &publication.commitment.binding;
            let key = PhysicalBlobKey::from_bytes(*binding.ciphertext_blob_hash.as_bytes());
            let owner = PhysicalBlobOwner {
                kind: PhysicalBlobOwnerKind::ScopedAttachment(binding.content_id),
            };
            let (mut record, _) = store
                .physical_blobs()
                .add_owner(key, binding.ciphertext_bytes, owner.clone(), 100)
                .unwrap();
            let write = store.database().begin_write().unwrap();
            if missing {
                write
                    .open_table(crate::physical_blobs::RECORDS)
                    .unwrap()
                    .remove(key.as_bytes().as_slice())
                    .unwrap();
            } else {
                record.exact_bytes += 1;
                crate::physical_blobs::transaction::replace_record_for_test(&write, &record)
                    .unwrap();
            }
            write.commit().unwrap();
            let snapshot = || {
                let read = store.database().begin_read().unwrap();
                let record = read
                    .open_table(crate::physical_blobs::RECORDS)
                    .unwrap()
                    .get(key.as_bytes().as_slice())
                    .unwrap()
                    .map(|v| v.value().to_vec());
                let owners = read
                    .open_table(crate::physical_blobs::OWNERS)
                    .unwrap()
                    .iter()
                    .unwrap()
                    .map(|row| {
                        let (key, value) = row.unwrap();
                        (key.value().to_vec(), value.value().to_vec())
                    })
                    .collect::<Vec<_>>();
                (record, owners)
            };
            let before = snapshot();
            let revision = store.room_scoped_revision(ROOM).unwrap();
            let error = store
                .commit_room_scoped_attachment_origin(&batch, 64, 200)
                .unwrap_err();
            if missing {
                assert!(matches!(
                    error,
                    RoomScopedAdmissionError::Physical(PhysicalBlobStoreError::RecordMissing)
                ));
                assert!(matches!(
                    store
                        .physical_blobs()
                        .has_exact_owner(key, binding.ciphertext_bytes, &owner),
                    Err(PhysicalBlobStoreError::RecordMissing)
                ));
            } else {
                assert!(matches!(
                    error,
                    RoomScopedAdmissionError::Physical(PhysicalBlobStoreError::HashSizeConflict)
                ));
                assert!(matches!(
                    store
                        .physical_blobs()
                        .has_exact_owner(key, binding.ciphertext_bytes, &owner),
                    Err(PhysicalBlobStoreError::HashSizeConflict)
                ));
            }
            assert_eq!(
                snapshot(),
                before,
                "missing/wrong-size record and exact owner originals are not rewritten"
            );
            assert_eq!(store.room_scoped_revision(ROOM).unwrap(), revision);
            assert_eq!(
                store
                    .room_scoped_durable_operation(
                        derive_room_scope_id(&scope).unwrap(),
                        original.unsigned.operation_id
                    )
                    .unwrap(),
                Some(original)
            );
        }
    }
}
