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
//! ADR 0055 owner decision 20 (slice K2a) adds durable storage for detached
//! channel epoch key grants and the locally opened epoch key material they
//! unwrap to, alongside the existing per-message object/key-grant tables --
//! this slice keeps those working unchanged; K2b migrates authoring,
//! projection and sync onto epoch keys and retires the per-message path.
//! [`Store::commit_room_scoped_admission_with_epoch_key_grants`] is a
//! separate entry point rather than a new field on
//! [`RoomScopedAdmissionBatch`]/a new parameter on
//! [`Store::commit_room_scoped_admission`], so every existing caller that
//! already constructs that batch or calls that method through a plain,
//! exhaustive struct literal keeps compiling unchanged; both entry points
//! share the same in-transaction core, so K2b can fold the field in later
//! without changing this module's storage behaviour.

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
    content::{CONTENT_AEAD_TAG_BYTES, CONTENT_CONTAINER_PREFIX_BYTES},
    ids::{
        AccountId, ChannelKeyEpochId, ChannelObjectCommitmentDigest, DeviceId, RoomId,
        RoomOperationId, RoomScopeGenerationId, RoomScopeId,
    },
    limits::{CHANNEL_OBJECT_IDENTITY_BYTES, DOCUMENT_SYNC_HEADS},
    room_scope::{RoomScopeIdBody, derive_room_scope_id},
    room_scoped_control::{DecodedRoomScopedControlAction, decode_room_scoped_control_action},
    room_scoped_operation::SignedRoomScopedOperation,
};
use hub_crypto::{ChannelEpochKey, channel_object::MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES};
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
/// always adds.
const MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES: usize = MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES
    + CHANNEL_OBJECT_IDENTITY_BYTES
    + CONTENT_CONTAINER_PREFIX_BYTES
    + CONTENT_AEAD_TAG_BYTES;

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
/// channel object and detached key grant [`Store::commit_room_scoped_admission`]
/// should verify and insert together, atomically.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedAdmissionBatch {
    pub room_id: RoomId,
    pub operations: BoundedVec<SignedRoomScopedOperation, MAX_ROOM_SCOPED_ADMISSION_OPERATIONS>,
    pub objects: BoundedVec<RoomScopedAdmissionObject, MAX_ROOM_SCOPED_ADMISSION_OBJECTS>,
    pub key_grants: BoundedVec<ChannelObjectKeyGrant, MAX_ROOM_SCOPED_ADMISSION_KEY_GRANTS>,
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

/// Result of a successful [`Store::commit_room_scoped_admission`] or
/// [`Store::commit_room_scoped_admission_with_epoch_key_grants`] call.
/// `operations`/`objects`/`key_grants` are parallel to the batch's own lists,
/// and `epoch_key_grants` is parallel to that call's own epoch-key-grant
/// list (always empty for a plain [`Store::commit_room_scoped_admission`]
/// call), each in the same order.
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

impl Store {
    /// Verifies and durably inserts one room's admission batch in a single
    /// write transaction: every operation is verified and inserted through
    /// `room_scoped_durable`'s own crate-private helpers (idempotent for a
    /// byte-identical re-admission; a conflicting copy is a typed error);
    /// each newly admitted operation's causal parents and predecessor are
    /// retired from its scope's current head set and the operation itself is
    /// added; every channel object's commitment shape and ciphertext
    /// hash/length are checked before it is stored; every detached key grant
    /// must reference an object already known to this store (inserted
    /// earlier in this same batch or by an earlier commit) and its sequence
    /// must be strictly greater than the current high-water mark for its
    /// exact (grantor device, target device) pair; and the room's scoped
    /// revision counter is bumped exactly once iff anything changed. Any
    /// failure aborts the whole transaction: nothing from this batch is ever
    /// partially durable.
    ///
    /// Carries no detached channel epoch key grants; the returned outcome's
    /// `epoch_key_grants` is always empty. See
    /// [`Self::commit_room_scoped_admission_with_epoch_key_grants`].
    pub fn commit_room_scoped_admission(
        &self,
        batch: &RoomScopedAdmissionBatch,
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        commit_room_scoped_admission_inner(
            self,
            batch,
            &[],
            authorities,
            work_limit,
            AdmissionFault::None,
        )
    }

    /// Exactly [`Self::commit_room_scoped_admission`], plus one detached
    /// channel epoch key grant list committed atomically in the same write
    /// transaction (ADR 0055 owner decision 20, slice K2a). Each grant is
    /// checked for shape, that its `epoch_id` names a `CHANNEL_KEY_EPOCH`
    /// announcement operation admitted either earlier or by this same call's
    /// own `batch.operations`, and that its `grant_sequence` is strictly
    /// greater than the current high-water mark for its exact (grantor
    /// device, target device) pair -- the same durable
    /// `ROOM_SCOPED_ADMISSION_GRANT_SEQUENCE` high-water this store already
    /// maintains for per-message key grants, reused as-is because
    /// [`hub_core::channel_epoch_key_grant::ChannelEpochKeyGrantAad`] carries
    /// the identical `(grantor_device_id, target_device_id, grant_sequence)`
    /// fields with the same strictly-increasing-per-pair meaning.
    ///
    /// A separate entry point rather than a new field on
    /// [`RoomScopedAdmissionBatch`] -- see the module doc comment for why.
    pub fn commit_room_scoped_admission_with_epoch_key_grants(
        &self,
        batch: &RoomScopedAdmissionBatch,
        epoch_key_grants: &BoundedVec<
            ChannelEpochKeyGrant,
            MAX_ROOM_SCOPED_ADMISSION_EPOCH_KEY_GRANTS,
        >,
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
        work_limit: u64,
    ) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
        commit_room_scoped_admission_inner(
            self,
            batch,
            epoch_key_grants.as_slice(),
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
    /// stored grant, unlike
    /// [`Self::commit_room_scoped_admission_with_epoch_key_grants`].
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

    /// A bounded listing of a scope's admitted operations, in the durable
    /// closure's own canonical (operation ID) order: the current heads for
    /// `(scope_id, generation_id)`, walked backward with no stop frontier
    /// (genesis has no accepted checkpoint to stop at) by reusing
    /// [`Store::room_scoped_durable_closure`] directly.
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
        let closure = self.room_scoped_durable_closure(scope_id, &heads, &[], work_limit)?;
        Ok(closure.into_values().collect())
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
    epoch_key_grants: &[ChannelEpochKeyGrant],
    authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
    work_limit: u64,
    fault: AdmissionFault,
) -> Result<RoomScopedAdmissionOutcome, RoomScopedAdmissionError> {
    let total_items = (batch.operations.len()
        + batch.objects.len()
        + batch.key_grants.len()
        + epoch_key_grants.len()) as u64;
    if total_items > work_limit {
        return Err(RoomScopedAdmissionError::WorkLimit {
            items: total_items,
            work_limit,
        });
    }

    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    configure_durable_write(&mut write)?;
    match commit_batch_in_transaction(&write, batch, epoch_key_grants, authorities, fault) {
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
    // grants (out of scope for slice K2a); it shares this core with an empty
    // list, exactly like the plain `commit_room_scoped_admission` entry point.
    commit_batch_in_transaction(write, batch, &[], authorities, AdmissionFault::None)
}

fn commit_batch_in_transaction(
    write: &redb::WriteTransaction,
    batch: &RoomScopedAdmissionBatch,
    epoch_key_grants: &[ChannelEpochKeyGrant],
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

    let mut epoch_key_grant_outcomes = Vec::with_capacity(epoch_key_grants.len());
    for grant in epoch_key_grants {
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
            &[],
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
}
