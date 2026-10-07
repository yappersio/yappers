//! Per-scope durable production store for accepted scope-log, writer-index
//! and writer-segment operations and documents (ADR 0055, "Owner decisions"
//! item 9). Every device durably stores each such accepted operation or
//! document here, independent of temporary `room_support_staging`; a
//! completed recovery later promotes its staged rows into this store, and
//! support responders will later serve from this store plus accepted
//! checkpoint records (item 6). This module is the durable store alone: no
//! promotion, builder, responder or wire changes.
//!
//! Insert functions re-run the same signature and document validation the
//! corresponding `room_support_staging` stager runs before writing --
//! callers are never trusted -- minus the manifest-page binding, because
//! this store has no manifest: a caller supplies the exact
//! operation/snapshot and its accepted historical authority directly, not a
//! staged selector location. Every insert is one redb write transaction with
//! `Durability::Immediate`, exactly like
//! `Store::accept_staged_room_scoped_checkpoint`. A byte-identical re-insert
//! is a no-op; conflicting bytes for the same key are a typed conflict.
//! Reads decode, re-encode and byte-compare on every access, the same
//! discipline `room_support_staging::checkpoint_acceptance::decode_accepted_row`
//! uses, but do not themselves re-verify signatures against a supplied
//! authority: a row only ever reaches this table after
//! `insert_verified_room_scoped_*` has already proven its historical
//! signing provenance, and that provenance is a permanent historical fact
//! independent of current authority state (ADR 0055, "Historical signer
//! resolution for staged operations").

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Store, StoreError, room_scoped_held_from, room_support_staging::closure::scratch, schema,
};
use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId, RoomOperationId, RoomScopeGenerationId, RoomScopeId},
    limits::DOCUMENT_SYNC_HEADS,
    room_scope::{
        RoomScopeGenerationIdBody, RoomScopeKind, derive_room_scope_generation_id,
        derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_document::{
        ROOM_SCOPED_SNAPSHOT_BYTES, ROOM_SCOPED_SNAPSHOT_COMMITMENT_BYTES, RoomScopedDocumentKind,
        RoomScopedSnapshotCommitment, derive_room_scoped_snapshot_commitment,
    },
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_room::{
    AcceptedRoomAccountAuthority, MAX_ROOM_CHANNEL_INDEX_DOCUMENT_BYTES, MAX_SCOPED_LOG_ACTIONS,
    RoomScopedLogStagingDocument, RoomScopedLogStagingError, RoomScopedLogStagingSnapshot,
    RoomScopedWriterIndexError, RoomScopedWriterIndexSnapshot,
    RoomScopedWriterIndexStagingDocument, RoomScopedWriterSegmentError,
    RoomScopedWriterSegmentSnapshot, RoomScopedWriterSegmentStagingDocument,
    ScopedSupportSignatureError, VerifiedRoomScopedOperation, verify_scoped_support_signature,
};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

/// `scope_id(32) ++ operation_id(32)`.
const OPERATION_KEY_BYTES: usize = 64;
/// `scope_id(32) ++ snapshot_digest(32)`.
const DOCUMENT_KEY_BYTES: usize = 64;
/// `scope_id(32) ++ generation_id(32) ++ kind(1)`.
const DOCUMENT_INDEX_KEY_BYTES: usize = 65;
const MAX_WRITER_INDEX_HEADS: usize = 8;
const MAX_SCOPE_LOG_DOCUMENT_BYTES: usize = ROOM_SCOPED_SNAPSHOT_BYTES as usize;
// The scope-log/writer-segment bound dominates the writer-index bound, so the
// row ceiling is sized off the largest variant, mirroring
// `room_support_staging::documents::MAX_DOCUMENT_ROW_BYTES`.
const MAX_DURABLE_DOCUMENT_ROW_BYTES: usize =
    MAX_SCOPE_LOG_DOCUMENT_BYTES + ROOM_SCOPED_SNAPSHOT_COMMITMENT_BYTES + 16;
/// Work limit for the backward reachability traversal from uncheckpointed
/// live heads during pruning. Chosen consistent with staging: it matches
/// `MAX_SCOPED_LOG_ACTIONS`, the same ceiling a staged `SCOPE_LOG` document's
/// own action count is bounded by, since an uncheckpointed live branch's
/// durable ancestry cannot exceed what one scope-log document could ever
/// stage in the first place.
const PRUNE_LIVE_HEAD_WORK_LIMIT: u64 = MAX_SCOPED_LOG_ACTIONS as u64;

fn corrupt() -> StoreError {
    StoreError::Corrupt("invalid room scoped durable store")
}

fn operation_key(
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
) -> [u8; OPERATION_KEY_BYTES] {
    let mut key = [0_u8; OPERATION_KEY_BYTES];
    key[..32].copy_from_slice(scope_id.as_bytes());
    key[32..].copy_from_slice(operation_id.as_bytes());
    key
}

fn document_key(scope_id: RoomScopeId, digest: [u8; 32]) -> [u8; DOCUMENT_KEY_BYTES] {
    let mut key = [0_u8; DOCUMENT_KEY_BYTES];
    key[..32].copy_from_slice(scope_id.as_bytes());
    key[32..].copy_from_slice(&digest);
    key
}

fn document_index_key(
    scope_id: RoomScopeId,
    generation_id: RoomScopeGenerationId,
    kind: RoomScopedDocumentKind,
) -> [u8; DOCUMENT_INDEX_KEY_BYTES] {
    let mut key = [0_u8; DOCUMENT_INDEX_KEY_BYTES];
    key[..32].copy_from_slice(scope_id.as_bytes());
    key[32..64].copy_from_slice(generation_id.as_bytes());
    key[64] = kind.code() as u8;
    key
}

/// Decodes one durable operation row and checks that it binds back to the
/// exact `(scope_id, operation_id)` key it was read from.
///
/// `pub(crate)`: reused verbatim by `room_scoped_admission`'s closure cache
/// (ADR 0055, plan slice S28a) for the point lookups its own delta walk
/// performs against this same table -- the identical decode discipline this
/// module's own [`Store::room_scoped_durable_closure`] traversal uses, just
/// driven by that module's simpler dependency walk instead of this one's
/// disk-backed scratch traversal.
pub(crate) fn decode_operation_row(
    bytes: &[u8],
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
) -> Result<SignedRoomScopedOperation, StoreError> {
    let operation: SignedRoomScopedOperation =
        decode_canonical_body(bytes).map_err(|_| corrupt())?;
    if operation.unsigned.operation_id != operation_id
        || derive_room_scope_id(&operation.unsigned.id_body.scope).map_err(|_| corrupt())?
            != scope_id
    {
        return Err(corrupt());
    }
    Ok(operation)
}

/// The direct dependency IDs a scoped operation declares: its
/// `previous_operation_id` (same-author-lane predecessor) unioned with its
/// `causal_parents`, sorted and deduplicated. This mirrors
/// `hub_room::required_scoped_support_dependencies`'s own rule (ADR 0055,
/// "Direct scoped support dependencies") without that function's
/// `VerifiedScopedSupportSignature` wrapper: a durable row is already
/// signature-verified at insert time, so this traversal reads only
/// already-trusted rows and never reverifies a signature against a supplied
/// authority.
///
/// `pub(crate)`: reused verbatim by `room_scoped_admission`'s durable
/// admission batch to know which operation IDs a newly admitted operation
/// retires from a scope's current head set (ADR 0055, plan slice S4).
pub(crate) fn direct_dependencies(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    let mut dependencies = body.causal_parents.as_slice().to_vec();
    if let Some(previous) = body.previous_operation_id {
        dependencies.push(previous);
    }
    dependencies.sort_unstable();
    dependencies.dedup();
    dependencies
}

/// The scope's canonical GENESIS generation: `derive_room_scope_generation_id`
/// over the scope and the commitment of the EMPTY frontier manifest for that
/// scope. Duplicated from `room_support_staging::checkpoint_acceptance`'s own
/// private helper of the same purpose -- that module does not export it, and
/// the formula is a small, ADR-specified derivation (not a protocol
/// invention). Genesis is never itself stored as an accepted checkpoint or a
/// durable document generation.
///
/// `pub(crate)`: reused verbatim by `room_scoped_admission`, which tracks
/// heads for genesis-generation scopes only (ADR 0055, plan slice S4; G6
/// restricts this slice to genesis generation).
pub(crate) fn genesis_generation_id(
    scope_id: RoomScopeId,
) -> Result<RoomScopeGenerationId, StoreError> {
    let (manifest, _) = build_room_scope_frontier(scope_id, &[]).map_err(|_| corrupt())?;
    let commitment = derive_room_scope_frontier_commitment(&manifest).map_err(|_| corrupt())?;
    derive_room_scope_generation_id(&RoomScopeGenerationIdBody {
        version: WireVersion::new(),
        scope_id,
        frontier_commitment: commitment,
    })
    .map_err(|_| corrupt())
}

// Variant order fixes the postcard enum discriminant; mirrors
// `room_support_staging::documents::StoredSupportDocument`'s shape and
// bounds, but this type does not depend on that staging-namespace code.
//
// `pub(crate)`: `room_support_staging::recovery_commit` builds and passes
// this type opaquely (never naming its variants) so it can reuse
// [`commit_document_row_in_transaction`] inside its own already-open write
// transaction (ADR 0055, "Owner decisions" item 9, promotion slice).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum StoredDurableDocument {
    WriterIndex {
        commitment: RoomScopedSnapshotCommitment,
        bytes: BoundedBytes<MAX_ROOM_CHANNEL_INDEX_DOCUMENT_BYTES>,
    },
    ScopeLog {
        commitment: RoomScopedSnapshotCommitment,
        bytes: BoundedBytes<MAX_SCOPE_LOG_DOCUMENT_BYTES>,
    },
    WriterSegment {
        commitment: RoomScopedSnapshotCommitment,
        bytes: BoundedBytes<MAX_SCOPE_LOG_DOCUMENT_BYTES>,
    },
}

impl StoredDurableDocument {
    fn commitment(&self) -> &RoomScopedSnapshotCommitment {
        match self {
            Self::WriterIndex { commitment, .. }
            | Self::ScopeLog { commitment, .. }
            | Self::WriterSegment { commitment, .. } => commitment,
        }
    }

    fn kind(&self) -> RoomScopedDocumentKind {
        match self {
            Self::WriterIndex { .. } => RoomScopedDocumentKind::WRITER_INDEX,
            Self::ScopeLog { .. } => RoomScopedDocumentKind::SCOPE_LOG,
            Self::WriterSegment { .. } => RoomScopedDocumentKind::WRITER_SEGMENT,
        }
    }
}

fn validate_document_row(row: &StoredDurableDocument) -> Result<(), StoreError> {
    match row {
        StoredDurableDocument::WriterIndex { commitment, bytes } => {
            if commitment.document.kind != RoomScopedDocumentKind::WRITER_INDEX
                || commitment.document.writer_lane.is_some()
                || commitment.document.segment_id.is_some()
                || commitment.heads.len() > MAX_WRITER_INDEX_HEADS
                || commitment.validate_shape().is_err()
                || commitment.verify_bytes(bytes.as_slice()).is_err()
            {
                return Err(corrupt());
            }
        }
        StoredDurableDocument::ScopeLog { commitment, bytes } => {
            if commitment.document.kind != RoomScopedDocumentKind::SCOPE_LOG
                || commitment.document.scope.kind == RoomScopeKind::WRITER_LANE
                || commitment.document.writer_lane.is_some()
                || commitment.document.segment_id.is_some()
                || commitment.heads.len() > DOCUMENT_SYNC_HEADS
                || commitment.validate_shape().is_err()
                || commitment.verify_bytes(bytes.as_slice()).is_err()
            {
                return Err(corrupt());
            }
        }
        StoredDurableDocument::WriterSegment { commitment, bytes } => {
            let writer_lane_matches = commitment
                .document
                .writer_lane
                .is_some_and(|lane| lane.scope == commitment.document.scope);
            if commitment.document.kind != RoomScopedDocumentKind::WRITER_SEGMENT
                || commitment.document.scope.kind != RoomScopeKind::WRITER_LANE
                || !writer_lane_matches
                || commitment.document.segment_id.is_none()
                || commitment.heads.as_slice().is_empty()
                || commitment.heads.len() > DOCUMENT_SYNC_HEADS
                || commitment.validate_shape().is_err()
                || commitment.verify_bytes(bytes.as_slice()).is_err()
            {
                return Err(corrupt());
            }
        }
    }
    Ok(())
}

/// `pub(crate)`: `room_support_staging::recovery_commit` uses this to compute
/// the exact bytes it intends to promote, for its post-write stable re-read
/// (owner option B; ADR 0055, "Owner decisions" item 9, promotion slice).
pub(crate) fn encode_document_row(row: &StoredDurableDocument) -> Result<Vec<u8>, StoreError> {
    validate_document_row(row)?;
    let encoded = postcard::to_allocvec(row).map_err(|_| corrupt())?;
    if encoded.len() > MAX_DURABLE_DOCUMENT_ROW_BYTES {
        return Err(corrupt());
    }
    Ok(encoded)
}

fn decode_document_row(bytes: &[u8]) -> Result<StoredDurableDocument, StoreError> {
    if bytes.len() > MAX_DURABLE_DOCUMENT_ROW_BYTES {
        return Err(corrupt());
    }
    let (row, rest): (StoredDurableDocument, _) =
        postcard::take_from_bytes(bytes).map_err(|_| corrupt())?;
    if !rest.is_empty() || encode_document_row(&row)?.as_slice() != bytes {
        return Err(corrupt());
    }
    Ok(row)
}

/// One durable document row, returned by kind so a caller who looked it up
/// only by digest can still tell which of the three supported kinds it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomScopedDurableDocument {
    WriterIndex(RoomScopedWriterIndexSnapshot),
    ScopeLog(RoomScopedLogStagingSnapshot),
    WriterSegment(RoomScopedWriterSegmentSnapshot),
}

fn commit_durable_document(
    store: &Store,
    scope_id: RoomScopeId,
    row: StoredDurableDocument,
) -> Result<(), RoomScopedDurableStoreError> {
    let mut write = store.database().begin_write().map_err(StoreError::from)?;
    write
        .set_durability(redb::Durability::Immediate)
        .map_err(StoreError::from)?;
    match commit_document_row_in_transaction(&write, scope_id, &row) {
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

/// In-transaction core of [`commit_durable_document`]: writes (or confirms
/// the byte-identical idempotent presence of) `row`'s document and
/// generation-index rows, without ever calling `write.commit()`/
/// `write.abort()` itself -- the caller finalizes the whole transaction.
///
/// `pub(crate)`: reused verbatim by
/// `room_support_staging::recovery_commit::commit_scoped_recovery_result`
/// inside its own already-open write transaction, so promotion and the
/// accepted-checkpoint write it also performs commit or abort together
/// (ADR 0055, "Owner decisions" item 9, promotion slice).
pub(crate) fn commit_document_row_in_transaction(
    write: &redb::WriteTransaction,
    scope_id: RoomScopeId,
    row: &StoredDurableDocument,
) -> Result<(), RoomScopedDurableStoreError> {
    let commitment = row.commitment().clone();
    if derive_room_scope_id(&commitment.document.scope).map_err(|_| corrupt())? != scope_id {
        return Err(corrupt().into());
    }
    let digest = derive_room_scoped_snapshot_commitment(&commitment).map_err(|_| corrupt())?;
    let generation_id =
        derive_room_scope_generation_id(&commitment.document.generation).map_err(|_| corrupt())?;
    let kind = row.kind();
    let encoded = encode_document_row(row)?;
    let doc_key = document_key(scope_id, digest);
    let index_key = document_index_key(scope_id, generation_id, kind);

    let existing_doc: Option<Vec<u8>> = {
        let table = write
            .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENTS)
            .map_err(StoreError::from)?;
        table
            .get(doc_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec())
    };
    match existing_doc {
        Some(existing_bytes) if existing_bytes == encoded => {}
        Some(_) => {
            return Err(corrupt().into());
        }
        None => {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENTS)
                .map_err(StoreError::from)?;
            table
                .insert(doc_key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
    }

    let existing_index: Option<[u8; 32]> = {
        let table = write
            .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENT_INDEX)
            .map_err(StoreError::from)?;
        table
            .get(index_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().try_into().map_err(|_| corrupt()))
            .transpose()?
    };
    match existing_index {
        Some(existing_digest) if existing_digest == digest => {}
        Some(_) => {
            return Err(RoomScopedDurableStoreError::DocumentIndexConflict {
                scope_id,
                generation_id,
                kind,
            });
        }
        None => {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENT_INDEX)
                .map_err(StoreError::from)?;
            table
                .insert(index_key.as_slice(), digest.as_slice())
                .map_err(StoreError::from)?;
        }
    }

    Ok(())
}

/// Re-runs the same signature/record verification
/// `stage_room_support_operation` runs, with the record selector derived
/// directly from `operation` since this store has no staged manifest to bind
/// against, and returns the exact `(scope_id, operation_id, encoded_bytes)`
/// [`commit_operation_row_in_transaction`] needs. Performs no I/O of its own.
///
/// `pub(crate)`: reused verbatim by
/// `room_support_staging::recovery_commit::commit_scoped_recovery_result` so
/// staged-operation promotion re-verifies through this exact same path
/// (ADR 0055, "Owner decisions" item 9, promotion slice).
pub(crate) fn verify_and_stage_operation_row(
    operation: &SignedRoomScopedOperation,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(RoomScopeId, RoomOperationId, Vec<u8>), RoomScopedDurableStoreError> {
    let record = RoomScopedSupportOperation {
        version: WireVersion::new(),
        scope: operation.unsigned.id_body.scope,
        operation_id: operation.unsigned.operation_id,
    };
    verify_scoped_support_signature(&record, operation, authority)?;

    let scope_id =
        derive_room_scope_id(&operation.unsigned.id_body.scope).map_err(|_| corrupt())?;
    let operation_id = operation.unsigned.operation_id;
    let encoded = encode_canonical_body(operation).map_err(|_| corrupt())?;
    Ok((scope_id, operation_id, encoded))
}

/// [`verify_and_stage_operation_row`]'s counterpart for an operation already
/// proven by a [`VerifiedRoomScopedOperation`] token (ADR 0055 plan slice
/// S46c, design doc section 4.1 "one signature check per operation"): it
/// trusts the token's own signature/provenance check instead of re-running
/// `verify_scoped_support_signature` against a fresh authority snapshot, so
/// an admission stage that already holds a token pays for the check once.
/// Every scoped admission commit stages its operations through it (plan
/// slice S46d). Performs no I/O of its own.
pub(crate) fn stage_operation_row_from_token(
    token: &VerifiedRoomScopedOperation,
) -> Result<(RoomScopeId, RoomOperationId, Vec<u8>), RoomScopedDurableStoreError> {
    let operation = token.operation();
    let scope_id =
        derive_room_scope_id(&operation.unsigned.id_body.scope).map_err(|_| corrupt())?;
    let operation_id = operation.unsigned.operation_id;
    let encoded = encode_canonical_body(operation).map_err(|_| corrupt())?;
    Ok((scope_id, operation_id, encoded))
}

/// In-transaction core of operation persistence: writes (or confirms the
/// byte-identical idempotent presence of) one durable operation row, without
/// ever calling `write.commit()`/`write.abort()` itself -- the caller
/// finalizes the whole transaction.
///
/// `pub(crate)`: reused verbatim by
/// `room_support_staging::recovery_commit::commit_scoped_recovery_result`
/// inside its own already-open write transaction (ADR 0055, "Owner
/// decisions" item 9, promotion slice).
pub(crate) fn commit_operation_row_in_transaction(
    write: &redb::WriteTransaction,
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
    encoded: &[u8],
) -> Result<(), RoomScopedDurableStoreError> {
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
    if let Some(existing_bytes) = existing {
        if existing_bytes == encoded {
            return Ok(());
        }
        return Err(RoomScopedDurableStoreError::OperationConflict {
            scope_id,
            operation_id,
        });
    }
    let mut table = write
        .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
        .map_err(StoreError::from)?;
    table
        .insert(key.as_slice(), encoded)
        .map_err(StoreError::from)?;
    Ok(())
}

/// Re-runs the same verification `insert_verified_room_scoped_writer_index`
/// does and returns the derived scope ID plus the row to persist. Performs
/// no I/O of its own.
///
/// `pub(crate)`: reused by `room_support_staging::recovery_commit` (ADR
/// 0055, "Owner decisions" item 9, promotion slice).
pub(crate) fn verify_and_stage_writer_index_row(
    snapshot: &RoomScopedWriterIndexSnapshot,
    authority: &AcceptedRoomAccountAuthority,
) -> Result<(RoomScopeId, StoredDurableDocument), RoomScopedDurableStoreError> {
    if snapshot.commitment.document.kind != RoomScopedDocumentKind::WRITER_INDEX {
        return Err(RoomScopedDurableStoreError::UnsupportedDocumentKind);
    }
    if snapshot.commitment.heads.len() > MAX_WRITER_INDEX_HEADS {
        return Err(RoomScopedWriterIndexError::Limit.into());
    }
    let parsed = RoomScopedWriterIndexStagingDocument::load(
        &snapshot.commitment,
        snapshot.bytes.as_slice(),
    )?;
    parsed.verify_historical_signatures(authority)?;

    let scope_id =
        derive_room_scope_id(&snapshot.commitment.document.scope).map_err(|_| corrupt())?;
    let row = StoredDurableDocument::WriterIndex {
        commitment: snapshot.commitment.clone(),
        bytes: BoundedBytes::new(snapshot.bytes.clone())
            .map_err(|_| RoomScopedWriterIndexError::Limit)?,
    };
    Ok((scope_id, row))
}

/// Re-runs the same verification `insert_verified_room_scoped_scope_log`
/// does and returns the derived scope ID plus the row to persist. Performs
/// no I/O of its own.
///
/// `pub(crate)`: reused by `room_support_staging::recovery_commit` (ADR
/// 0055, "Owner decisions" item 9, promotion slice).
pub(crate) fn verify_and_stage_scope_log_row(
    snapshot: &RoomScopedLogStagingSnapshot,
    authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
) -> Result<(RoomScopeId, StoredDurableDocument), RoomScopedDurableStoreError> {
    if snapshot.commitment.document.kind != RoomScopedDocumentKind::SCOPE_LOG {
        return Err(RoomScopedDurableStoreError::UnsupportedDocumentKind);
    }
    if snapshot.commitment.heads.len() > DOCUMENT_SYNC_HEADS {
        return Err(RoomScopedLogStagingError::Limit.into());
    }
    let parsed = RoomScopedLogStagingDocument::load(&snapshot.commitment, &snapshot.bytes)?;
    parsed.verify_historical_signatures(authorities)?;

    let scope_id =
        derive_room_scope_id(&snapshot.commitment.document.scope).map_err(|_| corrupt())?;
    let row = StoredDurableDocument::ScopeLog {
        commitment: snapshot.commitment.clone(),
        bytes: BoundedBytes::new(snapshot.bytes.clone())
            .map_err(|_| RoomScopedLogStagingError::Limit)?,
    };
    Ok((scope_id, row))
}

/// Re-runs the same verification `insert_verified_room_scoped_writer_segment`
/// does and returns the derived scope ID plus the row to persist. Performs
/// no I/O of its own.
///
/// `pub(crate)`: reused by `room_support_staging::recovery_commit` (ADR
/// 0055, "Owner decisions" item 9, promotion slice).
pub(crate) fn verify_and_stage_writer_segment_row(
    snapshot: &RoomScopedWriterSegmentSnapshot,
    authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
) -> Result<(RoomScopeId, StoredDurableDocument), RoomScopedDurableStoreError> {
    if snapshot.commitment.document.kind != RoomScopedDocumentKind::WRITER_SEGMENT {
        return Err(RoomScopedDurableStoreError::UnsupportedDocumentKind);
    }
    if snapshot.commitment.heads.as_slice().is_empty() {
        return Err(RoomScopedWriterSegmentError::EmptySealedSegment.into());
    }
    if snapshot.commitment.heads.len() > DOCUMENT_SYNC_HEADS {
        return Err(RoomScopedWriterSegmentError::Limit.into());
    }
    let parsed =
        RoomScopedWriterSegmentStagingDocument::load(&snapshot.commitment, &snapshot.bytes)?;
    parsed.verify_historical_signatures(authorities)?;

    let scope_id =
        derive_room_scope_id(&snapshot.commitment.document.scope).map_err(|_| corrupt())?;
    let row = StoredDurableDocument::WriterSegment {
        commitment: snapshot.commitment.clone(),
        bytes: BoundedBytes::new(snapshot.bytes.clone())
            .map_err(|_| RoomScopedWriterSegmentError::Limit)?,
    };
    Ok((scope_id, row))
}

impl Store {
    /// Persists one signed operation into this device's durable per-scope
    /// production store after re-running the same signature/record
    /// verification `stage_room_support_operation` runs, with the record
    /// selector derived directly from `operation` since this store has no
    /// staged manifest to bind against. Idempotent for a byte-identical
    /// re-insert; a conflicting record for the same `(scope_id,
    /// operation_id)` is a typed conflict and nothing is written.
    pub fn insert_verified_room_scoped_operation(
        &self,
        operation: &SignedRoomScopedOperation,
        authority: &AcceptedRoomAccountAuthority,
    ) -> Result<(), RoomScopedDurableStoreError> {
        let (scope_id, operation_id, encoded) =
            verify_and_stage_operation_row(operation, authority)?;
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        match commit_operation_row_in_transaction(&write, scope_id, operation_id, &encoded) {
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

    /// Reads one durable operation. The row decodes canonically, re-encodes
    /// and byte-compares on every read, and its key binding is checked, but
    /// its signature is not reverified here: insertion already proved that,
    /// permanently (see the module documentation).
    pub fn room_scoped_durable_operation(
        &self,
        scope_id: RoomScopeId,
        operation_id: RoomOperationId,
    ) -> Result<Option<SignedRoomScopedOperation>, RoomScopedDurableStoreError> {
        let key = operation_key(scope_id, operation_id);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(None);
        };
        let operation = decode_operation_row(raw.value(), scope_id, operation_id)?;
        Ok(Some(operation))
    }

    /// Persists one structurally canonical writer-index snapshot after fresh
    /// historical-signature verification, mirroring
    /// `stage_room_support_writer_index` minus the manifest/page/record
    /// binding. Also writes the `(scope_id, generation_id, WRITER_INDEX)`
    /// generation-index row; a conflicting index row is a typed conflict.
    pub fn insert_verified_room_scoped_writer_index(
        &self,
        snapshot: &RoomScopedWriterIndexSnapshot,
        authority: &AcceptedRoomAccountAuthority,
    ) -> Result<(), RoomScopedDurableStoreError> {
        let (scope_id, row) = verify_and_stage_writer_index_row(snapshot, authority)?;
        commit_durable_document(self, scope_id, row)
    }

    /// Persists one structurally canonical scope-log snapshot after fresh
    /// historical-signature verification of every staged operation,
    /// mirroring `stage_room_support_scope_log` minus the manifest/page/
    /// record binding. The caller supplies the exact accepted authorities
    /// keyed by `(room_id, author_account_id)`.
    pub fn insert_verified_room_scoped_scope_log(
        &self,
        snapshot: &RoomScopedLogStagingSnapshot,
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
    ) -> Result<(), RoomScopedDurableStoreError> {
        let (scope_id, row) = verify_and_stage_scope_log_row(snapshot, authorities)?;
        commit_durable_document(self, scope_id, row)
    }

    /// Persists one structurally canonical sealed writer-segment snapshot
    /// after fresh historical-signature verification of every staged
    /// operation, mirroring `stage_room_support_writer_segment` minus the
    /// manifest/page/record binding. The caller supplies the exact accepted
    /// authorities keyed by `(room_id, author_account_id)`.
    pub fn insert_verified_room_scoped_writer_segment(
        &self,
        snapshot: &RoomScopedWriterSegmentSnapshot,
        authorities: &BTreeMap<(RoomId, AccountId), AcceptedRoomAccountAuthority>,
    ) -> Result<(), RoomScopedDurableStoreError> {
        let (scope_id, row) = verify_and_stage_writer_segment_row(snapshot, authorities)?;
        commit_durable_document(self, scope_id, row)
    }

    /// Reads one durable document by its exact snapshot digest. The row
    /// decodes canonically, re-encodes and byte-compares on every read, and
    /// its key binding is checked; signatures are not reverified here (see
    /// the module documentation).
    pub fn room_scoped_durable_document(
        &self,
        scope_id: RoomScopeId,
        digest: [u8; 32],
    ) -> Result<Option<RoomScopedDurableDocument>, RoomScopedDurableStoreError> {
        let key = document_key(scope_id, digest);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENTS)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(None);
        };
        let row = decode_document_row(raw.value())?;
        if derive_room_scope_id(&row.commitment().document.scope).map_err(|_| corrupt())?
            != scope_id
            || derive_room_scoped_snapshot_commitment(row.commitment()).map_err(|_| corrupt())?
                != digest
        {
            return Err(corrupt().into());
        }
        Ok(Some(match row {
            StoredDurableDocument::WriterIndex { commitment, bytes } => {
                RoomScopedDurableDocument::WriterIndex(RoomScopedWriterIndexSnapshot {
                    bytes: bytes.into_inner(),
                    commitment,
                })
            }
            StoredDurableDocument::ScopeLog { commitment, bytes } => {
                RoomScopedDurableDocument::ScopeLog(RoomScopedLogStagingSnapshot {
                    bytes: bytes.into_inner(),
                    commitment,
                })
            }
            StoredDurableDocument::WriterSegment { commitment, bytes } => {
                RoomScopedDurableDocument::WriterSegment(RoomScopedWriterSegmentSnapshot {
                    bytes: bytes.into_inner(),
                    commitment,
                })
            }
        }))
    }

    /// Looks up the exact snapshot digest stored for one
    /// `(scope_id, generation_id, kind)`. There is at most one document per
    /// generation and kind: `commit_durable_document` rejects a conflicting
    /// digest at the same generation/kind as a typed conflict.
    pub fn room_scoped_durable_document_by_generation(
        &self,
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
        kind: RoomScopedDocumentKind,
    ) -> Result<Option<[u8; 32]>, RoomScopedDurableStoreError> {
        let key = document_index_key(scope_id, generation_id, kind);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENT_INDEX)
            .map_err(StoreError::from)?;
        let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
            return Ok(None);
        };
        let digest: [u8; 32] = raw.value().try_into().map_err(|_| corrupt())?;
        if digest == [0_u8; 32] {
            return Err(corrupt().into());
        }
        Ok(Some(digest))
    }

    /// Backward same-scope traversal from `heads` over the durable operation
    /// table, stopping at `base_frontier` (an accepted checkpoint's base,
    /// which may already be pruned away and is never looked up), and at an
    /// operation absent by design ([`crate::room_scoped_held_from`]), which
    /// is a leaf missing from the result. Reuses
    /// `room_support_staging::closure::scratch::traverse` verbatim, the same
    /// disk-backed cycle-detecting traversal engine the staging causal
    /// closure uses, but with point lookups against this durable table
    /// instead of staged support pages, and without reverifying signatures
    /// (durable rows are already signature-verified at insert time).
    pub fn room_scoped_durable_closure(
        &self,
        scope_id: RoomScopeId,
        heads: &[RoomOperationId],
        base_frontier: &[RoomOperationId],
        work_limit: u64,
    ) -> Result<BTreeMap<RoomOperationId, SignedRoomScopedOperation>, RoomScopedDurableStoreError>
    {
        let stop: BTreeSet<RoomOperationId> = base_frontier.iter().copied().collect();
        let mut roots: Vec<RoomOperationId> = heads.to_vec();
        roots.sort_unstable();
        roots.dedup();

        let read = self.database().begin_read().map_err(StoreError::from)?;
        let file = tempfile::tempfile_in(self.data_dir())?;
        let scratch_database = redb::Database::builder()
            .set_cache_size(16 * 1024 * 1024)
            .create_file(file)
            .map_err(redb::Error::from)?;

        let mut results: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
        scratch::traverse(
            &scratch_database,
            &roots,
            work_limit,
            |operation_id| -> Result<Vec<RoomOperationId>, RoomScopedDurableStoreError> {
                if stop.contains(&operation_id) {
                    return Ok(Vec::new());
                }
                let table = read
                    .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
                    .map_err(StoreError::from)?;
                let key = operation_key(scope_id, operation_id);
                let Some(raw) = table.get(key.as_slice()).map_err(StoreError::from)? else {
                    if room_scoped_held_from::absent_by_design(&read, scope_id, operation_id)? {
                        return Ok(Vec::new());
                    }
                    return Err(RoomScopedDurableStoreError::MissingOperation { operation_id });
                };
                let operation = decode_operation_row(raw.value(), scope_id, operation_id)?;
                let dependencies = direct_dependencies(&operation);
                results.insert(operation_id, operation);
                Ok(dependencies)
            },
            |_operation_id| Ok(()),
        )
        .map_err(|error| match error {
            scratch::Error::Callback(error) => error,
            scratch::Error::Cycle => RoomScopedDurableStoreError::Cycle,
            scratch::Error::WorkLimit => RoomScopedDurableStoreError::WorkLimit,
            scratch::Error::Storage(error) => RoomScopedDurableStoreError::ScratchStorage(error),
            scratch::Error::CorruptScratch(message) => {
                RoomScopedDurableStoreError::ScratchState(message)
            }
        })?;
        Ok(results)
    }

    /// Every strict ancestor of `start` reachable by transitively following
    /// accepted `predecessor_generation_ids` chains, stopping at the scope's
    /// genesis (which has no accepted record and is never included). Exact
    /// and bounded by the total number of accepted checkpoints ever
    /// recorded for the scope, never an approximation.
    fn ancestor_generations(
        &self,
        scope_id: RoomScopeId,
        start: RoomScopeGenerationId,
    ) -> Result<BTreeSet<RoomScopeGenerationId>, RoomScopedDurableStoreError> {
        let genesis = genesis_generation_id(scope_id)?;
        let mut seen = BTreeSet::new();
        let mut stack: Vec<RoomScopeGenerationId> = Vec::new();
        if let Some(accepted) = self.room_scoped_checkpoint_accepted(scope_id, start)? {
            stack.extend(accepted.predecessor_generation_ids);
        }
        while let Some(id) = stack.pop() {
            if id == genesis || !seen.insert(id) {
                continue;
            }
            if let Some(accepted) = self.room_scoped_checkpoint_accepted(scope_id, id)? {
                stack.extend(accepted.predecessor_generation_ids);
            }
        }
        Ok(seen)
    }

    /// `true` iff at least one durable operation row under `scope_id` is not
    /// a member of `covered`. Used only to decide whether an empty
    /// `live_heads` is actually safe (nothing durable would be swept
    /// without any supplied proof) or must be refused. A bounded prefix
    /// scan over already-persisted rows, the same style
    /// `room_scoped_checkpoint_tips` already uses -- not a closure
    /// traversal, so it needs no work limit of its own.
    fn scope_has_uncovered_durable_operation(
        &self,
        scope_id: RoomScopeId,
        covered: &BTreeSet<RoomOperationId>,
    ) -> Result<bool, RoomScopedDurableStoreError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
            .map_err(StoreError::from)?;
        for row in table
            .range(scope_id.as_bytes().as_slice()..)
            .map_err(StoreError::from)?
        {
            let (key, _) = row.map_err(StoreError::from)?;
            if !key.value().starts_with(scope_id.as_bytes()) {
                break;
            }
            if key.value().len() != OPERATION_KEY_BYTES {
                return Err(corrupt().into());
            }
            let operation_id =
                RoomOperationId::from_bytes(key.value()[32..64].try_into().map_err(|_| corrupt())?);
            if !covered.contains(&operation_id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Prunes durable rows covered by the accepted checkpoint at
    /// `(scope_id, generation_id)`, **sound relative to the supplied
    /// `live_heads`**: `live_heads` must be the caller's complete current
    /// live tip set for this scope (every head not itself covered by some
    /// accepted checkpoint), the same way a comparable sync store prunes
    /// only what is unreachable from the complete set of live refs. Given a
    /// complete `live_heads`, this call never deletes a row still needed by
    /// any live branch; given an incomplete one, it deletes only what it can
    /// prove is safe and refuses outright rather than silently
    /// under-protecting (see the typed errors below) -- it does not
    /// second-guess or complete a caller-supplied set.
    ///
    /// Coverage rule, in order:
    /// 1. Start from the operations the accepted checkpoint's own retained
    ///    pre-checkpoint snapshot bytes cover (ADR 0055, "Accepted scoped
    ///    checkpoint persistence" / "Replay-derived checkpoint
    ///    verification" -- reloading those bytes recovers the exact base
    ///    closure, never an approximation).
    /// 2. Subtract every operation reachable backward, in the durable store,
    ///    from any `live_heads` entry the checkpoint does not already cover
    ///    -- reusing [`Store::room_scoped_durable_closure`] (same traversal
    ///    engine, same work-limit discipline) with an empty stop frontier,
    ///    so a live branch's ancestry is walked in full and protected even
    ///    where it re-enters history the checkpoint also covers.
    /// 3. Subtract every operation still reachable from another currently
    ///    accepted checkpoint tip, exactly as before -- kept as an
    ///    additional guard against concurrent/sibling checkpoint branches,
    ///    never a replacement for step 2.
    /// 4. Delete only what remains.
    ///
    /// Document rows at strictly older generations than this checkpoint's
    /// own boundary generation are cleared the same way as before (the
    /// boundary generation's own document is always kept); this part is
    /// unaffected by `live_heads`, since checkpoints -- and therefore
    /// generation identity -- exist only for `SCOPE_LOG` scopes.
    ///
    /// Returns the number of durable rows removed (operation rows, plus one
    /// document row and one index row per pruned document). The whole call
    /// is one redb write transaction: either every planned removal commits,
    /// or (on any error) nothing does.
    ///
    /// Typed refusals, each leaving the store untouched:
    /// - a `live_heads` entry (or one of its ancestors, walked during step 2)
    ///   is not present in the durable store and the checkpoint does not
    ///   cover it: [`RoomScopedDurableStoreError::MissingOperation`];
    /// - step 2's traversal exceeds its work limit:
    ///   [`RoomScopedDurableStoreError::WorkLimit`];
    /// - `live_heads` is empty while the store still holds an operation for
    ///   this scope the checkpoint does not cover (nothing was supplied to
    ///   prove that operation is safe to sweep):
    ///   [`RoomScopedDurableStoreError::EmptyLiveHeadsWithUncoveredOperations`];
    /// - no accepted checkpoint exists at `(scope_id, generation_id)`:
    ///   [`RoomScopedDurableStoreError::MissingAcceptedCheckpoint`].
    pub fn prune_room_scoped_durable_operations_below_checkpoint(
        &self,
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
        live_heads: &[RoomOperationId],
    ) -> Result<u64, RoomScopedDurableStoreError> {
        let accepted = self
            .room_scoped_checkpoint_accepted(scope_id, generation_id)?
            .ok_or(RoomScopedDurableStoreError::MissingAcceptedCheckpoint {
                scope_id,
                generation_id,
            })?;

        let base_document = RoomScopedLogStagingDocument::load(
            &accepted.snapshot_commitment,
            &accepted.snapshot_bytes,
        )?;
        let covered: BTreeSet<RoomOperationId> = base_document
            .operations()
            .iter()
            .map(|operation| operation.unsigned.operation_id)
            .collect();

        if live_heads.is_empty()
            && self.scope_has_uncovered_durable_operation(scope_id, &covered)?
        {
            return Err(
                RoomScopedDurableStoreError::EmptyLiveHeadsWithUncoveredOperations { scope_id },
            );
        }

        // Step 2: every operation reachable backward from an uncovered live
        // head, walked with no stop frontier so the traversal also protects
        // any point where a live branch's ancestry re-enters `covered`.
        let mut uncovered_live_heads: Vec<RoomOperationId> = live_heads
            .iter()
            .copied()
            .filter(|operation_id| !covered.contains(operation_id))
            .collect();
        uncovered_live_heads.sort_unstable();
        uncovered_live_heads.dedup();
        let mut protected_operations: BTreeSet<RoomOperationId> = if uncovered_live_heads.is_empty()
        {
            BTreeSet::new()
        } else {
            self.room_scoped_durable_closure(
                scope_id,
                &uncovered_live_heads,
                &[],
                PRUNE_LIVE_HEAD_WORK_LIMIT,
            )?
            .into_keys()
            .collect()
        };

        // Step 3: the existing tip-DAG guard, kept as an ADDITIONAL
        // protection over step 2, never a replacement for it.
        let mut protected_generations: BTreeSet<RoomScopeGenerationId> = BTreeSet::new();
        for tip in self.room_scoped_checkpoint_tips(scope_id)? {
            if tip == generation_id {
                continue;
            }
            protected_generations.insert(tip);
            protected_generations.extend(self.ancestor_generations(scope_id, tip)?);
            if let Some(tip_accepted) = self.room_scoped_checkpoint_accepted(scope_id, tip)? {
                let tip_document = RoomScopedLogStagingDocument::load(
                    &tip_accepted.snapshot_commitment,
                    &tip_accepted.snapshot_bytes,
                )?;
                protected_operations.extend(
                    tip_document
                        .operations()
                        .iter()
                        .map(|operation| operation.unsigned.operation_id),
                );
            }
        }

        let operations_to_delete: Vec<RoomOperationId> =
            covered.difference(&protected_operations).copied().collect();
        let older_generations = self.ancestor_generations(scope_id, generation_id)?;
        let generations_to_clear: Vec<RoomScopeGenerationId> = older_generations
            .difference(&protected_generations)
            .copied()
            .collect();

        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let mut removed: u64 = 0;
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)
                .map_err(StoreError::from)?;
            for operation_id in operations_to_delete {
                let key = operation_key(scope_id, operation_id);
                if table
                    .remove(key.as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                {
                    removed += 1;
                }
            }
        }
        for ancestor in generations_to_clear {
            for kind in [
                RoomScopedDocumentKind::SCOPE_LOG,
                RoomScopedDocumentKind::WRITER_INDEX,
                RoomScopedDocumentKind::WRITER_SEGMENT,
            ] {
                let index_key = document_index_key(scope_id, ancestor, kind);
                let digest: Option<[u8; 32]> = {
                    let mut index_table = write
                        .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENT_INDEX)
                        .map_err(StoreError::from)?;
                    index_table
                        .remove(index_key.as_slice())
                        .map_err(StoreError::from)?
                        .map(|value| value.value().try_into().map_err(|_| corrupt()))
                        .transpose()?
                };
                let Some(digest) = digest else {
                    continue;
                };
                removed += 1;
                let doc_key = document_key(scope_id, digest);
                let mut documents = write
                    .open_table(schema::ROOM_SCOPED_DURABLE_DOCUMENTS)
                    .map_err(StoreError::from)?;
                if documents
                    .remove(doc_key.as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                {
                    removed += 1;
                }
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedDurableStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Signature(#[from] ScopedSupportSignatureError),
    #[error(transparent)]
    WriterIndexDocument(#[from] RoomScopedWriterIndexError),
    #[error(transparent)]
    ScopeLogDocument(#[from] RoomScopedLogStagingError),
    #[error(transparent)]
    WriterSegmentDocument(#[from] RoomScopedWriterSegmentError),
    #[error(transparent)]
    CheckpointAcceptance(#[from] crate::RoomScopedCheckpointAcceptanceError),
    #[error("durable room scoped document kind is not supported by this call")]
    UnsupportedDocumentKind,
    #[error(
        "durable room scoped operation conflicts with an existing different record: scope {scope_id:?} operation {operation_id:?}"
    )]
    OperationConflict {
        scope_id: RoomScopeId,
        operation_id: RoomOperationId,
    },
    #[error(
        "durable room scoped document-generation index conflicts with an existing different document: scope {scope_id:?} generation {generation_id:?} kind {kind:?}"
    )]
    DocumentIndexConflict {
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
        kind: RoomScopedDocumentKind,
    },
    #[error("durable room scoped closure operation is missing: {operation_id:?}")]
    MissingOperation { operation_id: RoomOperationId },
    #[error("durable room scoped closure ancestry contains a structural cycle")]
    Cycle,
    #[error("durable room scoped closure work limit exhausted")]
    WorkLimit,
    #[error("temporary scratch file failed")]
    TemporaryIo(#[from] std::io::Error),
    #[error(transparent)]
    ScratchStorage(#[from] redb::Error),
    #[error("temporary scratch database state is invalid: {0}")]
    ScratchState(&'static str),
    #[error(
        "no accepted scoped checkpoint exists for scope {scope_id:?} generation {generation_id:?}"
    )]
    MissingAcceptedCheckpoint {
        scope_id: RoomScopeId,
        generation_id: RoomScopeGenerationId,
    },
    #[error(
        "prune was given an empty live-head set for scope {scope_id:?} while the durable store still holds an operation the checkpoint does not cover"
    )]
    EmptyLiveHeadsWithUncoveredOperations { scope_id: RoomScopeId },
}
