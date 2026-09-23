//! Durable scoped admission batch: one redb write transaction that inserts a
//! bounded batch of verified scope-log/writer-lane operations, updates each
//! touched scope's current head set, inserts channel objects and their
//! detached key grants, and bumps a per-room scoped revision counter exactly
//! once if anything changed (ADR 0055, plan slice S4).
//!
//! This module sits directly on top of [`crate::room_scoped_durable`]: every
//! operation insert reruns that module's own `verify_and_stage_operation_row`
//! / `commit_operation_row_in_transaction` pair, so an operation's signature
//! and historical-manifest provenance are proven exactly once, the same way
//! `room_support_staging::recovery_commit` reuses them for promotion. Heads,
//! objects, key grants and the revision counter are new tables owned by this
//! module alone.
//!
//! Non-claims (G7): this module never builds or stores an Automerge/CRDT
//! document -- open-generation documents are synthesised later, from the
//! operation closure, by the recovery slice (S5). It also never calls the
//! scope-log staging `stage_operation` path, which revalidates a whole
//! document per append and would make live admission quadratic; heads are
//! instead maintained incrementally from each operation's own direct
//! dependencies.
//!
//! ADR 0055 owner decision 20 (slice K2a) added durable storage for detached
//! channel epoch key grants and the locally opened epoch key material they
//! unwrap to, alongside the existing per-message object/key-grant tables.
//! K2b migrates hub-app's authoring, projection and sync onto epoch keys and
//! retires its own per-message grant paths; here, that slice folds the K2a
//! entry point `Store::commit_room_scoped_admission_with_epoch_key_grants`
//! back into [`Store::commit_room_scoped_admission`] by giving
//! [`RoomScopedAdmissionBatch`] its own `epoch_key_grants` field, since K2a's
//! reason for keeping them separate (every existing caller of the plain
//! entry point staying source-compatible through this exact fold) no longer
//! applies once hub-app is the one updating every such caller in the same
//! change. The per-message `key_grants` field and its handling are
//! unchanged: hub-store's own tests still exercise that path directly, and
//! nothing here assumes hub-app is its only caller.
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
//! invalidation hook anywhere in this module's own commit path above.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Store, StoreError, room_scoped_durable, schema};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_epoch_key_grant::{ChannelEpochKeyGrant, ChannelEpochKeyGrantShapeError},
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::{
        ChannelObjectCommitment, ChannelObjectShapeError, derive_channel_object_commitment_digest,
    },
    channel_object_grant::{ChannelObjectKeyGrant, ChannelObjectKeyGrantShapeError},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, ChannelKeyEpochId, ChannelObjectCommitmentDigest, DeviceId, RoomId,
        RoomOperationId, RoomScopeGenerationId, RoomScopeId,
    },
    limits::{DOCUMENT_SYNC_HEADS, ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES},
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::ChannelEpochKey;
use hub_room::{AcceptedRoomAccountAuthority, MAX_SCOPED_LOG_ACTIONS};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

/// `scope_id(32) ++ operation_id(32)`, matching
/// `room_scoped_durable::operation_key`'s own private key shape. Duplicated
/// here rather than exposed across the module boundary: it is a trivial,
/// non-verification key-concatenation convention, and every existing
/// support-staging submodule already keeps its own local copy of the
/// equivalent key helpers (see `room_support_staging::recovery_commit`'s
/// `durable_operation_key`).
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

fn grant_key(object_id: ChannelObjectCommitmentDigest, target_device_id: DeviceId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(object_id.as_bytes());
    key[32..].copy_from_slice(target_device_id.as_bytes());
    key
}

fn grant_sequence_key(grantor_device_id: DeviceId, target_device_id: DeviceId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(grantor_device_id.as_bytes());
    key[32..].copy_from_slice(target_device_id.as_bytes());
    key
}

/// `epoch_id(32) ++ target_device_id(32)`, the same `(leading identity,
/// target device)` convention [`grant_key`] uses for detached per-message key
/// grants.
fn epoch_key_grant_key(epoch_id: ChannelKeyEpochId, target_device_id: DeviceId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(epoch_id.as_bytes());
    key[32..].copy_from_slice(target_device_id.as_bytes());
    key
}

fn corrupt() -> StoreError {
    StoreError::Corrupt("invalid room scoped admission store")
}

/// One admission batch's operation ceiling, chosen to match
/// [`hub_room::MAX_SCOPED_LOG_ACTIONS`] (the S3 reducer's own per-call
/// operation bound): a batch this store commits can never exceed what one
/// `reduce_scoped_space` call could ever have admitted in the first place.
pub const MAX_ROOM_SCOPED_ADMISSION_OPERATIONS: usize = MAX_SCOPED_LOG_ACTIONS;
/// Channel objects and detached key grants are each produced at most once
/// per `MESSAGE_CREATED`-kind operation in this slice, so they share the
/// same per-batch ceiling as operations instead of inventing unrelated
/// numbers.
pub const MAX_ROOM_SCOPED_ADMISSION_OBJECTS: usize = MAX_ROOM_SCOPED_ADMISSION_OPERATIONS;
pub const MAX_ROOM_SCOPED_ADMISSION_KEY_GRANTS: usize = MAX_ROOM_SCOPED_ADMISSION_OPERATIONS;
/// A channel epoch rotation seals its new key to every currently authorized
/// device at once (ADR 0055 owner decision 20), so -- like the per-message
/// key grants above -- this batch-level ceiling reuses the same per-batch
/// bound rather than modelling the exact fan-out of one rotation.
pub const MAX_ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS: usize = MAX_ROOM_SCOPED_ADMISSION_OPERATIONS;
/// Reuses `DOCUMENT_SYNC_HEADS`, the same bound `room_scoped_durable`'s own
/// `SCOPE_LOG` document rows already enforce on their head list, as this
/// table's per-(scope, generation) head-set ceiling.
const MAX_ROOM_SCOPED_ADMISSION_HEADS: usize = DOCUMENT_SYNC_HEADS;
/// Bounds [`Store::room_scoped_known_rooms`]'s result: the number of
/// distinct rooms one store's `ROOM_SCOPED_ADMISSION_SCOPES` registry may
/// hold before a read refuses rather than silently truncating. Nothing in
/// this slice's data model caps how many rooms one device can locally know
/// about, so this is a fresh, deliberately generous MVP ceiling rather than
/// a reused, unrelated bound.
pub const MAX_ROOM_SCOPED_KNOWN_ROOMS: usize = 4_096;
/// Bounds [`Store::room_scoped_known_scopes`]'s result: the number of
/// distinct scopes registered for one room. Reuses
/// [`MAX_ROOM_SCOPED_ADMISSION_OPERATIONS`] (the S3 reducer's own per-room
/// operation ceiling): a room can never register more distinct scopes than
/// operations it could ever have admitted to canonicalize them in the first
/// place.
pub const MAX_ROOM_SCOPED_KNOWN_SCOPES: usize = MAX_ROOM_SCOPED_ADMISSION_OPERATIONS;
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
/// ciphertext bytes it commits to. Mirrors
/// `hub_room::RoomScopedWriterIndexSnapshot`'s own shape (a hub-core
/// canonical body paired with the plain bytes it binds).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionObject {
    pub commitment: ChannelObjectCommitment,
    pub ciphertext: Vec<u8>,
}

/// One durable scoped admission batch for exactly one room: every operation,
/// channel object, detached per-message key grant and detached channel
/// epoch key grant [`Store::commit_room_scoped_admission`] should verify and
/// insert together, atomically.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionBatch {
    pub room_id: RoomId,
    pub operations: BoundedVec<SignedRoomScopedOperation, MAX_ROOM_SCOPED_ADMISSION_OPERATIONS>,
    pub objects: BoundedVec<RoomScopedAdmissionObject, MAX_ROOM_SCOPED_ADMISSION_OBJECTS>,
    pub key_grants: BoundedVec<ChannelObjectKeyGrant, MAX_ROOM_SCOPED_ADMISSION_KEY_GRANTS>,
    /// ADR 0055 owner decision 20 (slice K2a/K2b): detached channel epoch
    /// key grants, committed in the same transaction as everything else in
    /// this batch. Empty for a caller with none to admit.
    pub epoch_key_grants:
        BoundedVec<ChannelEpochKeyGrant, MAX_ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS>,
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

/// Result of a successful [`Store::commit_room_scoped_admission`] call.
/// `operations`/`objects`/`key_grants`/`epoch_key_grants` are each parallel
/// to the batch's own same-named list, in the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionOutcome {
    pub revision: u64,
    pub operations: Vec<RoomScopedAdmissionItem>,
    pub objects: Vec<RoomScopedAdmissionItem>,
    pub key_grants: Vec<RoomScopedAdmissionItem>,
    pub epoch_key_grants: Vec<RoomScopedAdmissionItem>,
    pub heads: Vec<RoomScopedAdmissionScopeHeads>,
}

// Variant order fixes the postcard enum discriminant; this is a hub-store
// internal row shape (not a hub-core canonical body), so it is encoded with
// plain postcard and decoded with the module's own decode-reencode-compare
// discipline, mirroring `room_scoped_durable::StoredDurableDocument`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredChannelObject {
    commitment: ChannelObjectCommitment,
    ciphertext: BoundedBytes<MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES>,
}

fn encode_object_row(row: &StoredChannelObject) -> Result<Vec<u8>, RoomScopedAdmissionError> {
    Ok(postcard::to_allocvec(row).map_err(|_| corrupt())?)
}

fn decode_object_row(bytes: &[u8]) -> Result<StoredChannelObject, RoomScopedAdmissionError> {
    let (row, rest): (StoredChannelObject, _) =
        postcard::take_from_bytes(bytes).map_err(|_| corrupt())?;
    if !rest.is_empty() || encode_object_row(&row)?.as_slice() != bytes {
        return Err(corrupt().into());
    }
    Ok(row)
}

fn encode_heads_row(heads: &[RoomOperationId]) -> Result<Vec<u8>, RoomScopedAdmissionError> {
    Ok(postcard::to_allocvec(heads).map_err(|_| corrupt())?)
}

fn decode_heads_row(bytes: &[u8]) -> Result<Vec<RoomOperationId>, RoomScopedAdmissionError> {
    let (heads, rest): (Vec<RoomOperationId>, _) =
        postcard::take_from_bytes(bytes).map_err(|_| corrupt())?;
    if !rest.is_empty() || encode_heads_row(&heads)?.as_slice() != bytes {
        return Err(corrupt().into());
    }
    Ok(heads)
}

fn read_heads_in_write(
    write: &redb::WriteTransaction,
    scope_id: RoomScopeId,
    generation_id: RoomScopeGenerationId,
) -> Result<Vec<RoomOperationId>, RoomScopedAdmissionError> {
    let key = heads_key(scope_id, generation_id);
    let table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_HEADS)
        .map_err(StoreError::from)?;
    let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
        return Ok(Vec::new());
    };
    decode_heads_row(raw.value())
}

fn write_heads_row(
    write: &redb::WriteTransaction,
    scope_id: RoomScopeId,
    generation_id: RoomScopeGenerationId,
    heads: &[RoomOperationId],
) -> Result<(), RoomScopedAdmissionError> {
    let key = heads_key(scope_id, generation_id);
    let encoded = encode_heads_row(heads)?;
    let mut table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_HEADS)
        .map_err(StoreError::from)?;
    table
        .insert(key.as_slice(), encoded.as_slice())
        .map_err(StoreError::from)?;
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
        let table = write
            .open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)
            .map_err(StoreError::from)?;
        table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec())
    };
    match existing {
        Some(bytes) if bytes == encoded => Ok(false),
        Some(_) => Err(RoomScopedAdmissionError::ScopeRegistryConflict { scope_id }),
        None => {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)
                .map_err(StoreError::from)?;
            table
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            Ok(true)
        }
    }
}

fn read_revision_in_write(
    write: &redb::WriteTransaction,
    room_id: RoomId,
) -> Result<u64, RoomScopedAdmissionError> {
    let table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
        .map_err(StoreError::from)?;
    Ok(table
        .get(room_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value())
        .unwrap_or(0))
}

fn write_revision_in_write(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    revision: u64,
) -> Result<(), RoomScopedAdmissionError> {
    let mut table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
        .map_err(StoreError::from)?;
    table
        .insert(room_id.as_bytes().as_slice(), revision)
        .map_err(StoreError::from)?;
    Ok(())
}

fn read_grant_high_water_in_write(
    write: &redb::WriteTransaction,
    grantor_device_id: DeviceId,
    target_device_id: DeviceId,
) -> Result<u64, RoomScopedAdmissionError> {
    let key = grant_sequence_key(grantor_device_id, target_device_id);
    let table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE)
        .map_err(StoreError::from)?;
    Ok(table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value())
        .unwrap_or(0))
}

fn write_grant_high_water_in_write(
    write: &redb::WriteTransaction,
    grantor_device_id: DeviceId,
    target_device_id: DeviceId,
    sequence: u64,
) -> Result<(), RoomScopedAdmissionError> {
    let key = grant_sequence_key(grantor_device_id, target_device_id);
    let mut table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE)
        .map_err(StoreError::from)?;
    table
        .insert(key.as_slice(), sequence)
        .map_err(StoreError::from)?;
    Ok(())
}

/// Whether some admitted operation -- durably present in this transaction,
/// whether inserted earlier in this same call's own `batch.operations` loop
/// or by an earlier commit -- has ever registered `epoch_id` in
/// [`register_epoch_announcement_in_write`]. The sole reader of
/// `ROOM_SCOPED_ADMISSION_EPOCH_ANNOUNCEMENTS`.
fn epoch_announcement_present_in_write(
    write: &redb::WriteTransaction,
    epoch_id: ChannelKeyEpochId,
) -> Result<bool, RoomScopedAdmissionError> {
    let table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_ANNOUNCEMENTS)
        .map_err(StoreError::from)?;
    Ok(table
        .get(epoch_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .is_some())
}

/// Records that `operation_id` (in `scope_id`) decoded as a
/// `CHANNEL_KEY_EPOCH` announcement for `epoch_id`, first-writer-wins: an
/// existing row for `epoch_id` is left untouched rather than compared or
/// conflicted. Unlike [`register_scope_in_write`]'s scope registry --
/// `scope_id` is a pure function of its `RoomScopeIdBody`, so two different
/// bodies mapping to one `scope_id` would be corruption -- two *different*,
/// independently valid, signature-verified operations legitimately naming
/// the same `epoch_id` is a scoped-authority question for `hub_room`'s own
/// reducer (which one wins is decided there; see `authorize_channel_key_epoch`),
/// not a durability conflict this non-semantic module should reject. This
/// index exists purely so a later epoch key grant's "is its announcement
/// admitted" check is a point lookup instead of a scan over every known
/// channel scope's operation closure; which exact witness operation it
/// records is never read back or relied on beyond that presence check.
fn register_epoch_announcement_in_write(
    write: &redb::WriteTransaction,
    epoch_id: ChannelKeyEpochId,
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
) -> Result<(), RoomScopedAdmissionError> {
    if epoch_announcement_present_in_write(write, epoch_id)? {
        return Ok(());
    }
    let value = operation_key(scope_id, operation_id);
    let mut table = write
        .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_ANNOUNCEMENTS)
        .map_err(StoreError::from)?;
    table
        .insert(epoch_id.as_bytes().as_slice(), value.as_slice())
        .map_err(StoreError::from)?;
    Ok(())
}

/// In-transaction core of [`Store::put_channel_epoch_key`]: idempotent for a
/// byte-identical re-write, a typed conflict for a differing one.
fn put_channel_epoch_key_in_transaction(
    write: &redb::WriteTransaction,
    epoch_id: ChannelKeyEpochId,
    key: &[u8; 32],
) -> Result<(), RoomScopedAdmissionError> {
    let existing: Option<Vec<u8>> = {
        let table = write
            .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEYS)
            .map_err(StoreError::from)?;
        table
            .get(epoch_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec())
    };
    match existing {
        Some(bytes) if bytes == key.as_slice() => Ok(()),
        Some(_) => Err(RoomScopedAdmissionError::ChannelEpochKeyConflict { epoch_id }),
        None => {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEYS)
                .map_err(StoreError::from)?;
            table
                .insert(epoch_id.as_bytes().as_slice(), key.as_slice())
                .map_err(StoreError::from)?;
            Ok(())
        }
    }
}

fn configure_durable_write(
    write: &mut redb::WriteTransaction,
) -> Result<(), RoomScopedAdmissionError> {
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    write.set_two_phase_commit(true);
    write.set_quick_repair(true);
    Ok(())
}

/// Flips the last byte of the row at `key` in `table`, if present. Used only
/// to exercise [`AdmissionFault`] from this module's own unit tests, exactly
/// mirroring `room_support_staging::recovery_commit`'s own `corrupt_row`.
fn corrupt_row(
    write: &redb::WriteTransaction,
    table: redb::TableDefinition<&[u8], &[u8]>,
    key: &[u8],
) -> Result<(), RoomScopedAdmissionError> {
    let mut table = write.open_table(table).map_err(StoreError::from)?;
    let Some(mut bytes) = table
        .get(key)
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec())
    else {
        return Ok(());
    };
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    table
        .insert(key, bytes.as_slice())
        .map_err(StoreError::from)?;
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

/// Upper bound on the total number of decoded admitted operations
/// [`RoomScopedClosureCache`] may hold, summed across every cached
/// `(scope, generation)` entry at once (ADR 0055, plan slice S28a). This is
/// a purely in-memory read accelerator, not a protocol-derived limit like
/// the bounds above it in this module: 250,000 operations is a generous but
/// bounded amount of memory for a desktop process to dedicate to this
/// cache (each entry is, at most, a `SignedRoomScopedOperation` bounded well
/// under this module's own wire ceilings, plus a 32-byte key), and it is
/// 25x `hub_room::MAX_SCOPED_LOG_ACTIONS` -- the work limit every real
/// caller passes today (see hub-app's `SCOPED_ROOM_WORK_LIMIT`) -- so a
/// device active in a couple of dozen Spaces, each at their own per-scope
/// closure ceiling, still fits comfortably before anything is evicted.
const MAX_CACHED_ROOM_SCOPED_ADMISSION_OPERATIONS: usize = 250_000;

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
    touched_at: u64,
}

impl CachedRoomScopedClosure {
    fn len(&self) -> usize {
        self.operations.len()
    }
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
    /// Sum of every entry's `len()`, kept in lockstep with `entries` by
    /// every method that inserts or removes one rather than recomputed on
    /// demand, since [`Self::evict_to_fit`] needs it on every insert.
    total_operations: usize,
    /// One past the most recently assigned `touched_at`. Wraps rather than
    /// panics on overflow; in practice a `u64` tick never wraps within one
    /// process's lifetime.
    next_tick: u64,
    /// The bound [`Self::evict_to_fit`] enforces. Always
    /// [`MAX_CACHED_ROOM_SCOPED_ADMISSION_OPERATIONS`] in production
    /// (see `Default`, below); a smaller value only ever comes from this
    /// module's own tests, so eviction can be exercised without actually
    /// admitting hundreds of thousands of operations.
    capacity: usize,
}

impl Default for RoomScopedClosureCache {
    fn default() -> Self {
        Self::with_capacity(MAX_CACHED_ROOM_SCOPED_ADMISSION_OPERATIONS)
    }
}

impl RoomScopedClosureCache {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            total_operations: 0,
            next_tick: 0,
            capacity,
        }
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
    ) -> BTreeMap<RoomOperationId, SignedRoomScopedOperation> {
        self.entries
            .get(&key)
            .map(|entry| entry.operations.clone())
            .unwrap_or_default()
    }

    /// Evicts least-recently-used entries until `incoming` more operations
    /// fit under `capacity`, or nothing is left to evict. `entries.len()` is
    /// bounded by the number of distinct scopes ever cached, not by
    /// `capacity`, so this scan-based choice of the minimum `touched_at` --
    /// rather than a proper O(1) LRU list -- is a deliberately simple
    /// trade-off for an in-memory accelerator of this scale.
    fn evict_to_fit(&mut self, incoming: usize) {
        while self.total_operations.saturating_add(incoming) > self.capacity {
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
    /// `operations` alone is already over `capacity`: an entry that big is
    /// simply never cached (caching it would immediately evict everything
    /// else this device is talking to for a single oversized scope), but a
    /// smaller, stale entry already there is left in place rather than
    /// discarded for no benefit -- it remains a valid, cheaper delta base
    /// for the next call.
    fn store(
        &mut self,
        key: (RoomScopeId, RoomScopeGenerationId),
        heads: Vec<RoomOperationId>,
        operations: BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    ) {
        let size = operations.len();
        if size > self.capacity {
            return;
        }
        self.evict(key);
        self.evict_to_fit(size);
        let tick = self.bump_tick();
        self.total_operations += size;
        self.entries.insert(
            key,
            CachedRoomScopedClosure {
                heads,
                operations,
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
            self.total_operations -= old.len();
        }
    }
}

#[cfg(test)]
impl RoomScopedClosureCache {
    fn contains(&self, key: (RoomScopeId, RoomScopeGenerationId)) -> bool {
        self.entries.contains_key(&key)
    }

    fn total(&self) -> usize {
        self.total_operations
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
/// their ancestors not already in `cached` -- has no durable row.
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
    BTreeMap<RoomOperationId, SignedRoomScopedOperation>,
    room_scoped_durable::RoomScopedDurableStoreError,
> {
    let mut delta: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
    let mut stack: Vec<RoomOperationId> = new_heads.to_vec();

    let read = store.database().begin_read().map_err(StoreError::from)?;
    let table = read
        .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
        .map_err(StoreError::from)?;

    while let Some(operation_id) = stack.pop() {
        if cached.contains_key(&operation_id) || delta.contains_key(&operation_id) {
            continue;
        }
        if (cached.len() + delta.len()) as u64 >= work_limit {
            return Err(room_scoped_durable::RoomScopedDurableStoreError::WorkLimit);
        }
        let key = operation_key(scope_id, operation_id);
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Err(
                room_scoped_durable::RoomScopedDurableStoreError::MissingOperation { operation_id },
            );
        };
        let operation =
            room_scoped_durable::decode_operation_row(raw.value(), scope_id, operation_id)?;
        #[cfg(test)]
        store
            .room_scoped_closure_rows_decoded
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        stack.extend(room_scoped_durable::direct_dependencies(&operation));
        delta.insert(operation_id, operation);
    }

    Ok(delta)
}

impl Store {
    /// Verifies and durably inserts one room's admission batch in a single
    /// write transaction: every operation is verified and inserted through
    /// `room_scoped_durable`'s own crate-private helpers (idempotent for a
    /// byte-identical re-admission; a conflicting copy is a typed error);
    /// each newly admitted operation's causal parents and predecessor are
    /// retired from its scope's current head set and the operation itself is
    /// added; every channel object's commitment shape and ciphertext
    /// hash/length are checked before it is stored; every detached
    /// per-message key grant must reference an object already known to this
    /// store (inserted earlier in this same batch or by an earlier commit)
    /// and its sequence must be strictly greater than the current high-water
    /// mark for its exact (grantor device, target device) pair; every
    /// detached channel epoch key grant (`batch.epoch_key_grants`) is
    /// checked the same way against its `CHANNEL_KEY_EPOCH` announcement
    /// instead of an object, reusing the identical high-water table (ADR
    /// 0055 owner decision 20: `ChannelEpochKeyGrantAad` carries the same
    /// `(grantor_device_id, target_device_id, grant_sequence)` fields with
    /// the same strictly-increasing-per-pair meaning); and the room's scoped
    /// revision counter is bumped exactly once iff anything changed. Any
    /// failure aborts the whole transaction: nothing from this batch is ever
    /// partially durable.
    pub fn commit_room_scoped_admission(
        &self,
        batch: &RoomScopedAdmissionBatch,
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        commit_room_scoped_admission_inner(
            self,
            batch,
            authorities,
            work_limit,
            AdmissionFault::None,
        )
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
        let key = heads_key(scope_id, generation_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_HEADS)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(Vec::new());
        };
        decode_heads_row(raw.value())
    }

    /// The room's current scoped revision, or `0` if nothing has ever been
    /// admitted for it.
    pub fn room_scoped_revision(&self, room_id: RoomId) -> Result<u64, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_REVISION)
            .map_err(StoreError::from)?;
        Ok(table
            .get(room_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value())
            .unwrap_or(0))
    }

    /// The current key-grant sequence high-water mark for one exact
    /// (grantor device, target device) pair (G10: strictly increasing per
    /// pair), or `None` if no key grant has ever been admitted for it. The
    /// read-only counterpart of this module's own
    /// `read_grant_high_water_in_write`/`write_grant_high_water_in_write`
    /// pair, which every admitted key grant's strict-monotonicity check
    /// already maintains; exposed publicly so a caller authoring a new
    /// grant (see `hub_app::scoped_room::ScopedRoomUseCases::send_text`) can
    /// derive its next sequence without depending on a strictly increasing
    /// clock.
    pub fn room_scoped_key_grant_sequence(
        &self,
        grantor_device_id: DeviceId,
        target_device_id: DeviceId,
    ) -> Result<Option<u64>, RoomScopedAdmissionError> {
        let key = grant_sequence_key(grantor_device_id, target_device_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE)
            .map_err(StoreError::from)?;
        Ok(table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value()))
    }

    /// One durable channel object by its commitment digest, alongside the
    /// exact ciphertext bytes admitted for it.
    pub fn room_scoped_object(
        &self,
        object_id: ChannelObjectCommitmentDigest,
    ) -> Result<Option<RoomScopedAdmissionObject>, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)
            .map_err(StoreError::from)?;
        let Some(raw) = table
            .get(object_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
        else {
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

    /// One detached key grant by its exact `(object, target device)` key.
    pub fn room_scoped_key_grant(
        &self,
        object_id: ChannelObjectCommitmentDigest,
        target_device_id: DeviceId,
    ) -> Result<Option<ChannelObjectKeyGrant>, RoomScopedAdmissionError> {
        let key = grant_key(object_id, target_device_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_KEY_GRANTS)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(None);
        };
        let grant: ChannelObjectKeyGrant =
            decode_canonical_body(raw.value()).map_err(|_| corrupt())?;
        if grant.unsigned.aad.object_commitment_digest != object_id
            || grant.unsigned.aad.target_device_id != target_device_id
        {
            return Err(corrupt().into());
        }
        Ok(Some(grant))
    }

    /// One detached channel epoch key grant by its exact `(epoch, target
    /// device)` key (ADR 0055 owner decision 20, slice K2a).
    pub fn room_scoped_channel_epoch_grant(
        &self,
        epoch_id: ChannelKeyEpochId,
        target_device_id: DeviceId,
    ) -> Result<Option<ChannelEpochKeyGrant>, RoomScopedAdmissionError> {
        let key = epoch_key_grant_key(epoch_id, target_device_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(None);
        };
        let grant: ChannelEpochKeyGrant =
            decode_canonical_body(raw.value()).map_err(|_| corrupt())?;
        if grant.unsigned.aad.epoch_id != epoch_id
            || grant.unsigned.aad.target_device_id != target_device_id
        {
            return Err(corrupt().into());
        }
        Ok(Some(grant))
    }

    /// Every detached channel epoch key grant admitted for `target_device_id`,
    /// across every epoch this store knows, sorted by ascending `epoch_id`
    /// bytes (the table's own key order) and capped at `limit` entries --
    /// bounded for a session serving one of a peer's devices (ADR 0055 owner
    /// decision 20, slice K2a). The primary table is keyed `(epoch_id,
    /// target_device_id)`, so this scans every row rather than a
    /// target-device key prefix; `limit` bounds the result, not the scan,
    /// the same trade-off [`Self::room_scoped_known_rooms`] already makes
    /// for a full-table listing.
    pub fn room_scoped_channel_epoch_grants_for_target(
        &self,
        target_device_id: DeviceId,
        limit: usize,
    ) -> Result<Vec<ChannelEpochKeyGrant>, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS)
            .map_err(StoreError::from)?;
        let mut grants = Vec::new();
        for entry in table.iter().map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            let bytes = key.value();
            if bytes.len() != 64 {
                return Err(corrupt().into());
            }
            let row_target_device_id: [u8; 32] = bytes[32..].try_into().map_err(|_| corrupt())?;
            if row_target_device_id != *target_device_id.as_bytes() {
                continue;
            }
            let grant: ChannelEpochKeyGrant =
                decode_canonical_body(value.value()).map_err(|_| corrupt())?;
            if grant.unsigned.aad.target_device_id != target_device_id {
                return Err(corrupt().into());
            }
            grants.push(grant);
            if grants.len() >= limit {
                break;
            }
        }
        Ok(grants)
    }

    /// The locally opened 32-byte symmetric key for one channel epoch, if
    /// [`Self::put_channel_epoch_key`] has ever stored one for it. Stored
    /// plainly in this store's own private database file: unlike account
    /// root/device identity secrets (see `crate::vault`, a separate
    /// password-protected file this store does not touch), this store has no
    /// existing at-rest wrapping for an arbitrary application secret, so this
    /// row is protected the same way every other local device state in this
    /// database file already is, no more and no less.
    pub fn room_scoped_channel_epoch_key(
        &self,
        epoch_id: ChannelKeyEpochId,
    ) -> Result<Option<[u8; 32]>, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEYS)
            .map_err(StoreError::from)?;
        let Some(raw) = table
            .get(epoch_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
        else {
            return Ok(None);
        };
        let bytes = raw.value();
        if bytes.len() != 32 {
            return Err(corrupt().into());
        }
        let mut key = [0_u8; 32];
        key.copy_from_slice(bytes);
        Ok(Some(key))
    }

    /// Durably stores `key` as the locally opened epoch key material for
    /// `epoch_id`, keyed by `epoch_id` alone (ADR 0055 owner decision 20,
    /// slice K2a). Callers -- the app, after it opens a detached epoch key
    /// grant with `hub_crypto::open_channel_epoch_key_grant` -- write here so
    /// a later message under the same epoch never needs to re-open a grant;
    /// this call performs no admission of its own and does not check that
    /// `epoch_id` names an admitted `CHANNEL_KEY_EPOCH` announcement or a
    /// stored grant, unlike [`Self::commit_room_scoped_admission`]'s own
    /// `epoch_key_grants` handling.
    ///
    /// Idempotent for a byte-identical re-write; a conflicting key for the
    /// same `epoch_id` is a typed error, matching every other keyed row this
    /// module maintains. Rejects the all-zero key using
    /// [`hub_crypto::ChannelEpochKey::try_from_bytes`]'s own shape check
    /// rather than duplicating it -- `ChannelEpochKey` exposes no raw bytes
    /// outside `hub_crypto`, so this only ever proves `key` is shape-valid;
    /// the bytes stored are the exact ones the caller supplied.
    pub fn put_channel_epoch_key(
        &self,
        epoch_id: ChannelKeyEpochId,
        key: [u8; 32],
    ) -> Result<(), RoomScopedAdmissionError> {
        if ChannelEpochKey::try_from_bytes(key).is_err() {
            return Err(RoomScopedAdmissionError::InvalidChannelEpochKeyMaterial);
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        match put_channel_epoch_key_in_transaction(&write, epoch_id, &key) {
            Ok(()) => {
                write.commit().map_err(StoreError::from)?;
                Ok(())
            }
            Err(error) => {
                write.abort().map_err(StoreError::from)?;
                Err(error)
            }
        }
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
    /// were rewritten out from under the cache, since this protocol itself
    /// never removes an admitted operation -- the stale entry is dropped
    /// and [`Self::room_scoped_durable_closure`] recomputes the closure
    /// fresh, exactly the call this method made before this cache existed.
    pub fn room_scoped_admission_operations(
        &self,
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
        work_limit: u64,
    ) -> Result<Vec<SignedRoomScopedOperation>, RoomScopedAdmissionError> {
        let heads = self.room_scoped_heads(scope_id, generation_id)?;
        if heads.is_empty() {
            return Ok(Vec::new());
        }
        let key = (scope_id, generation_id);

        if let Some(operations) = self.lock_closure_cache().hit(key, &heads) {
            return Ok(operations);
        }

        let base = self.lock_closure_cache().base_for_delta(key);
        match room_scoped_closure_delta(self, scope_id, &heads, &base, work_limit) {
            Ok(delta) => {
                let mut merged = base;
                merged.extend(delta);
                let operations: Vec<SignedRoomScopedOperation> = merged.values().cloned().collect();
                self.lock_closure_cache().store(key, heads, merged);
                Ok(operations)
            }
            Err(room_scoped_durable::RoomScopedDurableStoreError::MissingOperation { .. }) => {
                self.lock_closure_cache().evict(key);
                let closure =
                    self.room_scoped_durable_closure(scope_id, &heads, &[], work_limit)?;
                let operations: Vec<SignedRoomScopedOperation> =
                    closure.values().cloned().collect();
                self.lock_closure_cache().store(key, heads, closure);
                Ok(operations)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Every room this store's `ROOM_SCOPED_ADMISSION_SCOPES` registry has
    /// ever recorded a scope for, sorted and deduplicated. A room appears
    /// here as soon as [`Store::commit_room_scoped_admission`] has admitted
    /// an operation, channel object or key grant naming any single scope for
    /// it -- typically its own genesis first -- and stays here for as long
    /// as this store exists; the registry is never pruned. Bounded by
    /// [`MAX_ROOM_SCOPED_KNOWN_ROOMS`].
    pub fn room_scoped_known_rooms(&self) -> Result<Vec<RoomId>, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)
            .map_err(StoreError::from)?;
        let mut rooms = BTreeSet::new();
        for entry in table.iter().map_err(StoreError::from)? {
            let (key, _value) = entry.map_err(StoreError::from)?;
            let bytes = key.value();
            if bytes.len() != 64 {
                return Err(corrupt().into());
            }
            let room_id_bytes: [u8; 32] = bytes[..32].try_into().map_err(|_| corrupt())?;
            rooms.insert(RoomId::from_bytes(room_id_bytes));
            if rooms.len() > MAX_ROOM_SCOPED_KNOWN_ROOMS {
                return Err(RoomScopedAdmissionError::KnownRoomsLimit {
                    limit: MAX_ROOM_SCOPED_KNOWN_ROOMS,
                });
            }
        }
        Ok(rooms.into_iter().collect())
    }

    /// Every scope this store's `ROOM_SCOPED_ADMISSION_SCOPES` registry has
    /// recorded for `room_id`, in key order (room_id then scope_id bytes).
    /// Bounded by [`MAX_ROOM_SCOPED_KNOWN_SCOPES`].
    pub fn room_scoped_known_scopes(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopeIdBody>, RoomScopedAdmissionError> {
        let mut start = [0_u8; 64];
        start[..32].copy_from_slice(room_id.as_bytes());
        let mut end = start;
        end[32..].fill(u8::MAX);

        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_ADMISSION_SCOPES)
            .map_err(StoreError::from)?;
        let mut scopes = Vec::new();
        for entry in table
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (_key, value) = entry.map_err(StoreError::from)?;
            let scope: RoomScopeIdBody =
                decode_canonical_body(value.value()).map_err(|_| corrupt())?;
            if scope.room_id != room_id {
                return Err(corrupt().into());
            }
            if scopes.len() >= MAX_ROOM_SCOPED_KNOWN_SCOPES {
                return Err(RoomScopedAdmissionError::KnownScopesLimit {
                    room_id,
                    limit: MAX_ROOM_SCOPED_KNOWN_SCOPES,
                });
            }
            scopes.push(scope);
        }
        Ok(scopes)
    }
}

/// Shared implementation behind [`Store::commit_room_scoped_admission`].
/// `fault` is always [`AdmissionFault::None`] in production: the public
/// method above never constructs any other variant, so this parameter has no
/// observable effect outside this module's own unit tests, which call this
/// function directly to select a fault. See [`AdmissionFault`].
fn commit_room_scoped_admission_inner(
    store: &Store,
    batch: &RoomScopedAdmissionBatch,
    authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
    work_limit: u64,
    fault: AdmissionFault,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    let total_items = (batch.operations.len()
        + batch.objects.len()
        + batch.key_grants.len()
        + batch.epoch_key_grants.len()) as u64;
    if total_items > work_limit {
        return Err(RoomScopedAdmissionError::WorkLimit {
            items: total_items,
            work_limit,
        });
    }

    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    configure_durable_write(&mut write)?;
    match commit_batch_in_transaction(&write, batch, authorities, fault) {
        Ok(outcome) => {
            write.commit().map_err(StoreError::from)?;
            Ok(outcome)
        }
        Err(error) => {
            write.abort().map_err(StoreError::from)?;
            Err(error)
        }
    }
}

/// `pub(crate)`: reused verbatim by
/// `room_support_staging::recovery_commit`'s open-generation promotion
/// (ADR 0055, plan slice S5) so it shares this exact head-retirement and
/// per-room revision-bump core inside its own already-open write
/// transaction, rather than duplicating it -- open-generation promotion
/// must end with precisely the heads and revision the same operations
/// would have produced through ordinary live admission. Always runs the
/// fault-injectable core with [`AdmissionFault::None`], the same as the
/// public [`Store::commit_room_scoped_admission`] entry point above; fault
/// injection stays reachable only from this module's own unit tests.
pub(crate) fn commit_room_scoped_admission_batch_in_transaction(
    write: &redb::WriteTransaction,
    batch: &RoomScopedAdmissionBatch,
    authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    // Open-generation promotion does not yet promote detached epoch key
    // grants (out of scope for slice K2a/K2b): the caller-supplied `batch`
    // it builds never populates `epoch_key_grants`, so this shares the exact
    // same core the plain `commit_room_scoped_admission` entry point uses
    // without needing its own special case here.
    commit_batch_in_transaction(write, batch, authorities, AdmissionFault::None)
}

fn commit_batch_in_transaction(
    write: &redb::WriteTransaction,
    batch: &RoomScopedAdmissionBatch,
    authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
    fault: AdmissionFault,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    let mut changed = false;
    let mut operation_outcomes = Vec::with_capacity(batch.operations.len());
    let mut heads_cache: BTreeMap<(RoomScopeId, RoomScopeGenerationId), BTreeSet<RoomOperationId>> =
        BTreeMap::new();
    let mut any_operation_committed = false;

    for operation in batch.operations.as_slice() {
        let body = &operation.unsigned.id_body;
        if body.scope.room_id != batch.room_id {
            return Err(RoomScopedAdmissionError::WrongRoom);
        }
        let authority = authorities
            .get(&(batch.room_id, body.author_account_id))
            .ok_or(RoomScopedAdmissionError::MissingAuthority {
                room_id: batch.room_id,
                account_id: body.author_account_id,
            })?;
        let (scope_id, operation_id, encoded) =
            room_scoped_durable::verify_and_stage_operation_row(operation, authority)?;

        let key = operation_key(scope_id, operation_id);
        let existing: Option<Vec<u8>> = {
            let table = write
                .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
                .map_err(StoreError::from)?;
            table
                .get(key.as_slice())
                .map_err(StoreError::from)?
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
        if !heads_cache.contains_key(&(scope_id, generation_id)) {
            let loaded = read_heads_in_write(write, scope_id, generation_id)?;
            heads_cache.insert((scope_id, generation_id), loaded.into_iter().collect());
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
                let table = write
                    .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
                    .map_err(StoreError::from)?;
                table
                    .get(key.as_slice())
                    .map_err(StoreError::from)?
                    .map(|value| value.value().to_vec())
            };
            if reread.as_deref() != Some(encoded.as_slice()) {
                return Err(RoomScopedAdmissionError::StableReadMismatch);
            }

            let heads_set = heads_cache
                .get_mut(&(scope_id, generation_id))
                .expect("entry just ensured");
            for dependency in room_scoped_durable::direct_dependencies(operation) {
                heads_set.remove(&dependency);
            }
            heads_set.insert(operation_id);
            if heads_set.len() > MAX_ROOM_SCOPED_ADMISSION_HEADS {
                return Err(RoomScopedAdmissionError::HeadsLimit {
                    scope_id,
                    generation_id,
                });
            }
            changed = true;
            operation_outcomes.push(RoomScopedAdmissionItem::Inserted);
        } else {
            operation_outcomes.push(RoomScopedAdmissionItem::AlreadyPresent);
        }

        if register_scope_in_write(write, batch.room_id, scope_id, &body.scope)? {
            changed = true;
        }

        // Every operation this batch just durably confirmed (freshly
        // inserted or idempotently already present) is checked for a
        // `CHANNEL_KEY_EPOCH` announcement, regardless of whether this batch
        // carries any epoch key grants at all: a later batch's epoch key
        // grant may need to find this exact announcement as already
        // admitted. `decode_room_scoped_control_action` is cheap (shape and
        // ID re-derivation only, no signature work) and already the
        // canonical shape/scope check `hub_room`'s own reducer uses for this
        // action kind; anything that fails to decode as one, including
        // every non-`GOVERNANCE` operation, is silently not an epoch
        // announcement for this index's purposes.
        if let Ok(DecodedRoomScopedControlAction::ChannelKeyEpoch(action)) =
            decode_room_scoped_control_action(operation)
        {
            let epoch_id = derive_channel_key_epoch_id(&action.epoch)?;
            register_epoch_announcement_in_write(write, epoch_id, scope_id, operation_id)?;
        }
    }

    let mut outcome_heads = Vec::with_capacity(heads_cache.len());
    for ((scope_id, generation_id), set) in &heads_cache {
        let heads_vec: Vec<RoomOperationId> = set.iter().copied().collect();
        write_heads_row(write, *scope_id, *generation_id, &heads_vec)?;
        outcome_heads.push(RoomScopedAdmissionScopeHeads {
            scope_id: *scope_id,
            generation_id: *generation_id,
            heads: heads_vec,
        });
    }

    let mut object_outcomes = Vec::with_capacity(batch.objects.len());
    for object in batch.objects.as_slice() {
        if object.commitment.identity.scope.room_id != batch.room_id {
            return Err(RoomScopedAdmissionError::WrongRoom);
        }
        object.commitment.validate_shape()?;
        if object.ciphertext.len() as u64 != object.commitment.binding.ciphertext_bytes {
            return Err(RoomScopedAdmissionError::ObjectCiphertextLengthMismatch);
        }
        let ciphertext_hash = *blake3::hash(&object.ciphertext).as_bytes();
        if ciphertext_hash != *object.commitment.binding.ciphertext_blob_hash.as_bytes() {
            return Err(RoomScopedAdmissionError::ObjectCiphertextHashMismatch);
        }
        let object_id = derive_channel_object_commitment_digest(&object.commitment)?;
        let row = StoredChannelObject {
            commitment: object.commitment.clone(),
            ciphertext: BoundedBytes::new(object.ciphertext.clone())?,
        };
        let encoded = encode_object_row(&row)?;
        let existing: Option<Vec<u8>> = {
            let table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)
                .map_err(StoreError::from)?;
            table
                .get(object_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
        };
        match existing {
            Some(bytes) if bytes == encoded => {
                object_outcomes.push(RoomScopedAdmissionItem::AlreadyPresent);
            }
            Some(_) => return Err(RoomScopedAdmissionError::ObjectConflict { object_id }),
            None => {
                let mut table = write
                    .open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)
                    .map_err(StoreError::from)?;
                table
                    .insert(object_id.as_bytes().as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                object_outcomes.push(RoomScopedAdmissionItem::Inserted);
                changed = true;
            }
        }
        let object_scope_id = derive_room_scope_id(&object.commitment.identity.scope)?;
        if register_scope_in_write(
            write,
            batch.room_id,
            object_scope_id,
            &object.commitment.identity.scope,
        )? {
            changed = true;
        }
    }

    let mut grant_outcomes = Vec::with_capacity(batch.key_grants.len());
    for grant in batch.key_grants.as_slice() {
        grant.validate_shape()?;
        let aad = &grant.unsigned.aad;
        let object_id = aad.object_commitment_digest;
        let target_device_id = aad.target_device_id;
        let grantor_device_id = aad.grantor_device_id;
        let sequence = aad.grant_sequence;

        let object_present = {
            let table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_OBJECTS)
                .map_err(StoreError::from)?;
            table
                .get(object_id.as_bytes().as_slice())
                .map_err(StoreError::from)?
                .is_some()
        };
        if !object_present {
            return Err(RoomScopedAdmissionError::UnknownObject { object_id });
        }

        let key = grant_key(object_id, target_device_id);
        let encoded = encode_canonical_body(grant)?;
        let existing: Option<Vec<u8>> = {
            let table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_KEY_GRANTS)
                .map_err(StoreError::from)?;
            table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
        };
        match existing {
            Some(bytes) if bytes == encoded => {
                grant_outcomes.push(RoomScopedAdmissionItem::AlreadyPresent);
            }
            Some(_) => {
                return Err(RoomScopedAdmissionError::KeyGrantConflict {
                    object_id,
                    target_device_id,
                });
            }
            None => {
                let high_water =
                    read_grant_high_water_in_write(write, grantor_device_id, target_device_id)?;
                if sequence <= high_water {
                    return Err(RoomScopedAdmissionError::NonMonotonicGrantSequence {
                        sequence,
                        high_water,
                    });
                }
                let mut table = write
                    .open_table(schema::ROOM_SCOPED_ADMISSION_KEY_GRANTS)
                    .map_err(StoreError::from)?;
                table
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                drop(table);
                write_grant_high_water_in_write(
                    write,
                    grantor_device_id,
                    target_device_id,
                    sequence,
                )?;
                grant_outcomes.push(RoomScopedAdmissionItem::Inserted);
                changed = true;
            }
        }
    }

    let mut epoch_key_grant_outcomes = Vec::with_capacity(batch.epoch_key_grants.len());
    for grant in batch.epoch_key_grants.as_slice() {
        grant.validate_shape()?;
        let aad = &grant.unsigned.aad;
        let epoch_id = aad.epoch_id;
        let target_device_id = aad.target_device_id;
        let grantor_device_id = aad.grantor_device_id;
        let sequence = aad.grant_sequence;

        // No `batch.room_id` field to compare against exists on this grant
        // (unlike `objects`, whose commitment carries a full scope): unlike
        // an arbitrary caller-supplied selector, `epoch_id` is a BLAKE3
        // digest over a `ChannelKeyEpochIdBody` that already includes
        // `room_id`/`channel_id`, so a room mismatch could only arise from a
        // genuine hash collision, not from a caller naming the wrong room.
        if !epoch_announcement_present_in_write(write, epoch_id)? {
            return Err(RoomScopedAdmissionError::UnknownChannelKeyEpoch { epoch_id });
        }

        let key = epoch_key_grant_key(epoch_id, target_device_id);
        let encoded = encode_canonical_body(grant)?;
        let existing: Option<Vec<u8>> = {
            let table = write
                .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS)
                .map_err(StoreError::from)?;
            table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
        };
        match existing {
            Some(bytes) if bytes == encoded => {
                epoch_key_grant_outcomes.push(RoomScopedAdmissionItem::AlreadyPresent);
            }
            Some(_) => {
                return Err(RoomScopedAdmissionError::EpochKeyGrantConflict {
                    epoch_id,
                    target_device_id,
                });
            }
            None => {
                // Reuses the exact same durable high-water table and helpers
                // per-message key grants use: `ChannelEpochKeyGrantAad`
                // carries the identical `(grantor_device_id,
                // target_device_id, grant_sequence)` fields with the same
                // strictly-increasing-per-pair meaning (see the module doc
                // comment), so one shared sequence space per device pair
                // covers both grant kinds rather than tracking two.
                let high_water =
                    read_grant_high_water_in_write(write, grantor_device_id, target_device_id)?;
                if sequence <= high_water {
                    return Err(RoomScopedAdmissionError::NonMonotonicGrantSequence {
                        sequence,
                        high_water,
                    });
                }
                let mut table = write
                    .open_table(schema::ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS)
                    .map_err(StoreError::from)?;
                table
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                drop(table);
                write_grant_high_water_in_write(
                    write,
                    grantor_device_id,
                    target_device_id,
                    sequence,
                )?;
                epoch_key_grant_outcomes.push(RoomScopedAdmissionItem::Inserted);
                changed = true;
            }
        }
    }

    let current_revision = read_revision_in_write(write, batch.room_id)?;
    let revision = if changed {
        let next = current_revision.checked_add(1).ok_or_else(corrupt)?;
        write_revision_in_write(write, batch.room_id, next)?;
        next
    } else {
        current_revision
    };

    Ok(RoomScopedAdmissionOutcome {
        revision,
        operations: operation_outcomes,
        objects: object_outcomes,
        key_grants: grant_outcomes,
        epoch_key_grants: epoch_key_grant_outcomes,
        heads: outcome_heads,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedAdmissionError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Durable(#[from] room_scoped_durable::RoomScopedDurableStoreError),
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    ObjectShape(#[from] ChannelObjectShapeError),
    #[error(transparent)]
    KeyGrantShape(#[from] ChannelObjectKeyGrantShapeError),
    #[error(transparent)]
    EpochKeyGrantShape(#[from] ChannelEpochKeyGrantShapeError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error("room scoped admission batch item belongs to a different room than the batch")]
    WrongRoom,
    #[error(
        "no accepted historical authority is available for room {room_id:?} account {account_id:?}"
    )]
    MissingAuthority {
        room_id: RoomId,
        account_id: AccountId,
    },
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
        "room scoped admission key grant references an object absent from this store: {object_id:?}"
    )]
    UnknownObject {
        object_id: ChannelObjectCommitmentDigest,
    },
    #[error(
        "room scoped admission key grant conflicts with an existing different grant for object {object_id:?} target device {target_device_id:?}"
    )]
    KeyGrantConflict {
        object_id: ChannelObjectCommitmentDigest,
        target_device_id: DeviceId,
    },
    #[error(
        "room scoped admission key grant sequence {sequence} is not greater than the current high-water mark {high_water} for this grantor/target device pair"
    )]
    NonMonotonicGrantSequence { sequence: u64, high_water: u64 },
    #[error(
        "room scoped admission epoch key grant references a channel key epoch whose announcement is absent from this store: {epoch_id:?}"
    )]
    UnknownChannelKeyEpoch { epoch_id: ChannelKeyEpochId },
    #[error(
        "room scoped admission epoch key grant conflicts with an existing different grant for epoch {epoch_id:?} target device {target_device_id:?}"
    )]
    EpochKeyGrantConflict {
        epoch_id: ChannelKeyEpochId,
        target_device_id: DeviceId,
    },
    #[error("room scoped admission channel epoch key material must not be the all-zero key")]
    InvalidChannelEpochKeyMaterial,
    #[error(
        "room scoped admission channel epoch key material conflicts with an existing different key for epoch {epoch_id:?}"
    )]
    ChannelEpochKeyConflict { epoch_id: ChannelKeyEpochId },
    #[error(
        "room scoped admission known-scope registry conflicts with an existing different scope body for scope {scope_id:?}"
    )]
    ScopeRegistryConflict { scope_id: RoomScopeId },
    #[error(
        "room scoped admission promoted operation row does not stably re-read back as the bytes just written"
    )]
    StableReadMismatch,
    #[error("room scoped admission has more distinct known rooms than the read bound of {limit}")]
    KnownRoomsLimit { limit: usize },
    #[error(
        "room scoped admission room {room_id:?} has more known scopes than the read bound of {limit}"
    )]
    KnownScopesLimit { room_id: RoomId, limit: usize },
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bounded::BoundedVec,
        governance::{GovernanceRefs, RootGovernanceEnvelope},
        ids::{IrohEndpointId, MailboxInboxId},
        manifest::DeviceManifest,
        manifest_authority::ManifestAuthorityCommitment,
        room_operation::RoomOperationKind,
        room_scope::{RoomScopeGenerationIdBody, RoomScopeKind},
        room_scoped_operation::{
            RoomScopeProofReference, RoomScopedGrantKind, RoomScopedGrantReference,
            RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
            derive_room_scoped_operation_id,
        },
        wire::WireVersion,
    };
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey,
    };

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
        let scope = scope_log_scope(room_id);
        RoomScopedOperationAuthority {
            space_proof: RoomScopeProofReference {
                scope,
                generation: RoomScopeGenerationIdBody {
                    version: WireVersion::new(),
                    scope_id: derive_room_scope_id(&scope).unwrap(),
                    frontier_commitment: [7; 32],
                },
            },
            channel_proof: None,
            authorizing_grant: RoomScopedGrantReference {
                kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                operation_id: None,
            },
        }
    }

    struct Account {
        root: RootSigningKey,
        device: DeviceKeyBundle,
        governance: Vec<RootGovernanceEnvelope>,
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
                    MailboxInboxId::from_bytes([endpoint_marker; 32]),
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

    fn batch_of(
        room_id: RoomId,
        operations: Vec<SignedRoomScopedOperation>,
    ) -> RoomScopedAdmissionBatch {
        RoomScopedAdmissionBatch {
            room_id,
            operations: BoundedVec::new(operations).unwrap(),
            objects: BoundedVec::new(Vec::new()).unwrap(),
            key_grants: BoundedVec::new(Vec::new()).unwrap(),
            epoch_key_grants: BoundedVec::new(Vec::new()).unwrap(),
        }
    }

    #[test]
    fn stable_read_mismatch_on_first_operation_aborts_and_commits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let authorities =
            BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
        let operation = account.message(ROOM, 1, None, 5);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let batch = batch_of(ROOM, vec![operation.clone()]);

        let result = commit_room_scoped_admission_inner(
            &store,
            &batch,
            &authorities,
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
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
        seq: u64,
        previous: Option<RoomOperationId>,
        marker: u8,
    ) -> SignedRoomScopedOperation {
        let operation = account.message(ROOM, seq, previous, marker);
        let batch = batch_of(ROOM, vec![operation.clone()]);
        store
            .commit_room_scoped_admission(&batch, authorities, 64)
            .unwrap();
        operation
    }

    #[test]
    fn cached_admission_operations_match_the_uncached_closure_after_each_commit() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let authorities =
            BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();

        let mut previous = None;
        for seq in 1..=5_u64 {
            let operation =
                commit_message(&store, &account, &authorities, seq, previous, seq as u8);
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
        let authorities =
            BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        commit_message(&store, &account, &authorities, 1, None, 1);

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
        let authorities =
            BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let first = commit_message(&store, &account, &authorities, 1, None, 1);
        store
            .room_scoped_admission_operations(scope_id, generation_id, 64)
            .unwrap();
        let before = store
            .room_scoped_closure_rows_decoded
            .load(std::sync::atomic::Ordering::Relaxed);

        commit_message(
            &store,
            &account,
            &authorities,
            2,
            Some(first.unsigned.operation_id),
            2,
        );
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

    #[test]
    fn work_limit_still_errors_through_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = Account::new(FIRST_MNEMONIC, 1, 1);
        let authorities =
            BTreeMap::from([((ROOM, account.root.account_id()), account.authority(ROOM))]);
        let scope_id = derive_room_scope_id(&scope_log_scope(ROOM)).unwrap();
        let generation_id = room_scoped_durable::genesis_generation_id(scope_id).unwrap();
        let mut previous = None;
        for seq in 1..=3_u64 {
            let operation =
                commit_message(&store, &account, &authorities, seq, previous, seq as u8);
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
    fn eviction_keeps_total_cached_operations_under_the_bound() {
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

        // Capacity 2, three one-operation scopes: the third insert must
        // evict exactly one existing entry to stay at or under the bound.
        let mut cache = RoomScopedClosureCache::with_capacity(2);
        let key1 = key_for(room1);
        let key2 = key_for(room2);
        let key3 = key_for(room3);
        let (heads1, ops1) = entry_for(room1, 1);
        let (heads2, ops2) = entry_for(room2, 2);
        let (heads3, ops3) = entry_for(room3, 3);

        cache.store(key1, heads1.clone(), ops1);
        cache.store(key2, heads2, ops2);
        assert_eq!(cache.total(), 2);

        // Touch key1 so key2, not key1, becomes the least-recently-used
        // entry once key3 needs room.
        assert!(cache.hit(key1, &heads1).is_some());
        cache.store(key3, heads3, ops3);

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
            cache.total() <= 2,
            "total cached operations must stay at or under the bound"
        );
    }
}
