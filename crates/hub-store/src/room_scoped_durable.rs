//! The durable store of admitted scoped operations, by `(scope, operation)`. Scoped admission
//! writes its rows ([`commit_operation_row_in_transaction`]) from operations whose signatures it
//! already verified ([`stage_operation_row_from_token`]). Reads decode, re-encode and
//! byte-compare a row and check its key binding, but never verify a signature again.

pub(crate) mod scratch;

use std::collections::{BTreeMap, BTreeSet};

use crate::{Store, StoreError, room_scoped_held_from, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{RoomOperationId, RoomScopeGenerationId, RoomScopeId},
    room_scope::{
        RoomScopeGenerationIdBody, derive_room_scope_generation_id, derive_room_scope_id,
    },
    room_scope_frontier::{build_room_scope_frontier, derive_room_scope_frontier_commitment},
    room_scoped_operation::SignedRoomScopedOperation,
    wire::WireVersion,
};
use hub_room::VerifiedRoomScopedOperation;
use redb::{ReadableDatabase, ReadableTable};

/// `scope_id(32) ++ operation_id(32)`.
const OPERATION_KEY_BYTES: usize = 64;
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

/// M3: of `operation`'s dependencies, those a walk may meet missing by design:
/// a writer-lane operation's causal parents other than its previous one, which
/// order content and never block its admission (P-RANGED-HISTORY).
pub(crate) fn optional_dependencies(operation: &SignedRoomScopedOperation) -> Vec<RoomOperationId> {
    let body = &operation.unsigned.id_body;
    if body.scope.kind != hub_core::room_scope::RoomScopeKind::WRITER_LANE {
        return Vec::new();
    }
    body.causal_parents
        .as_slice()
        .iter()
        .copied()
        .filter(|parent| Some(*parent) != body.previous_operation_id)
        .collect()
}

/// The scope's canonical GENESIS generation: `derive_room_scope_generation_id`
/// over the scope and the commitment of the EMPTY frontier manifest for that
/// scope (an ADR-specified derivation).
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

/// The row of an operation a [`VerifiedRoomScopedOperation`] token already proved: the
/// signature is checked once, by the token. Performs no I/O of its own.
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
pub(crate) fn commit_operation_row_in_transaction(
    write: &redb::WriteTransaction,
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
    encoded: &[u8],
) -> Result<(), RoomScopedDurableStoreError> {
    let key = operation_key(scope_id, operation_id);
    let existing: Option<Vec<u8>> = {
        let table = write.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
        table
            .get(key.as_slice())?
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
    let mut table = write.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
    table.insert(key.as_slice(), encoded)?;
    Ok(())
}

impl Store {
    /// Reads one durable operation. The row decodes canonically, re-encodes
    /// and byte-compares on every read, and its key binding is checked, but
    /// its signature is not reverified here (see the module documentation).
    pub fn room_scoped_durable_operation(
        &self,
        scope_id: RoomScopeId,
        operation_id: RoomOperationId,
    ) -> Result<Option<SignedRoomScopedOperation>, RoomScopedDurableStoreError> {
        let key = operation_key(scope_id, operation_id);
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
        let Some(raw) = table.get(key.as_slice())? else {
            return Ok(None);
        };
        let operation = decode_operation_row(raw.value(), scope_id, operation_id)?;
        Ok(Some(operation))
    }

    /// A reader of `scope_id`'s durable operations by id, all in one read
    /// transaction: for a walk over a scope's history of any length, one
    /// operation at a time, that never loads the whole history or meets a
    /// work limit.
    pub fn room_scoped_durable_scope_reader(
        &self,
        scope_id: RoomScopeId,
    ) -> Result<RoomScopedDurableScopeReader, RoomScopedDurableStoreError> {
        let read = self.database().begin_read()?;
        Ok(RoomScopedDurableScopeReader {
            scope_id,
            table: read.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?,
        })
    }

    /// Backward same-scope traversal from `heads` over the durable operation
    /// table, stopping at `base_frontier` (an accepted checkpoint's base,
    /// which may already be pruned away and is never looked up), and at an
    /// operation absent by design ([`crate::room_scoped_held_from`]), which
    /// is a leaf missing from the result: a disk-backed, cycle-detecting
    /// traversal ([`scratch::traverse`]) with point lookups against this table.
    ///
    /// `work_limit` is the most operations the closure may hold, refused past
    /// it with [`RoomScopedDurableStoreError::WorkLimit`]. The walk's own steps
    /// -- an enter per edge, a revisit included, and an exit per node -- are
    /// bounded in proportion ([`CLOSURE_STEPS_PER_OPERATION`] per operation,
    /// two per head), so a closure of `work_limit` operations is never refused
    /// for its edges.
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

        let read = self.database().begin_read()?;
        let file = tempfile::tempfile_in(self.data_dir())?;
        // The scratch rows reach the disk too: a throwaway key encrypts them (ADR 0066).
        let scratch_key = hub_crypto::DataAtRestKey::generate(&mut hub_crypto::OsEntropy)
            .map_err(|_| crate::StoreError::Corrupt("operating-system entropy is unavailable"))?;
        let scratch_database = redb::Database::builder()
            .set_cache_size(16 * 1024 * 1024)
            .create_with_backend(
                hub_crypto::data_at_rest::EncryptedFileBackend::new(
                    file,
                    scratch_key.sector_cipher(hub_crypto::DataPurpose::DbPages, "scratch"),
                )
                .map_err(redb::Error::from)?,
            )
            .map_err(redb::Error::from)?;

        let mut results: BTreeMap<RoomOperationId, SignedRoomScopedOperation> = BTreeMap::new();
        let mut optional: BTreeSet<RoomOperationId> = BTreeSet::new();
        let step_limit = work_limit
            .saturating_mul(CLOSURE_STEPS_PER_OPERATION)
            .saturating_add(
                u64::try_from(roots.len())
                    .unwrap_or(u64::MAX)
                    .saturating_mul(2),
            );
        scratch::traverse(
            &scratch_database,
            &roots,
            step_limit,
            |operation_id| -> Result<Vec<RoomOperationId>, RoomScopedDurableStoreError> {
                if stop.contains(&operation_id) {
                    return Ok(Vec::new());
                }
                let table = read.open_table(schema::ROOM_SCOPED_DURABLE_OPERATIONS)?;
                let key = operation_key(scope_id, operation_id);
                let Some(raw) = table.get(key.as_slice())? else {
                    if optional.contains(&operation_id)
                        || room_scoped_held_from::absent_by_design(&read, scope_id, operation_id)?
                    {
                        return Ok(Vec::new());
                    }
                    return Err(RoomScopedDurableStoreError::MissingOperation { operation_id });
                };
                if u64::try_from(results.len()).unwrap_or(u64::MAX) >= work_limit {
                    return Err(RoomScopedDurableStoreError::WorkLimit);
                }
                let operation = decode_operation_row(raw.value(), scope_id, operation_id)?;
                optional.extend(optional_dependencies(&operation));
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
}

/// The most walk steps one closure operation can cost: each edge it can have
/// (its causal parents and its previous operation) is entered once, and what
/// it reaches -- the next operation, or a leaf outside the closure -- is
/// exited once.
const CLOSURE_STEPS_PER_OPERATION: u64 =
    2 * (hub_core::limits::ROOM_OPERATION_CAUSAL_PARENTS as u64 + 1);

/// One scope's durable operations as of one read transaction
/// ([`Store::room_scoped_durable_scope_reader`]).
pub struct RoomScopedDurableScopeReader {
    scope_id: RoomScopeId,
    table: redb::ReadOnlyTable<&'static [u8], &'static [u8]>,
}

impl RoomScopedDurableScopeReader {
    /// One durable operation of the scope, read and checked as
    /// [`Store::room_scoped_durable_operation`] reads it.
    pub fn operation(
        &self,
        operation_id: RoomOperationId,
    ) -> Result<Option<SignedRoomScopedOperation>, RoomScopedDurableStoreError> {
        let key = operation_key(self.scope_id, operation_id);
        let Some(raw) = self.table.get(key.as_slice())? else {
            return Ok(None);
        };
        Ok(Some(decode_operation_row(
            raw.value(),
            self.scope_id,
            operation_id,
        )?))
    }

    /// At most `limit` of the scope's durable operations in operation-id order, after
    /// `after` (from the first when `None`): one bounded page of a walk over the whole scope.
    /// The page ends early when the scope does; an empty page means none is left.
    pub fn operations_page(
        &self,
        after: Option<RoomOperationId>,
        limit: usize,
    ) -> Result<Vec<SignedRoomScopedOperation>, RoomScopedDurableStoreError> {
        let start = operation_key(
            self.scope_id,
            after.unwrap_or_else(|| RoomOperationId::from_bytes([0; 32])),
        );
        let mut page = Vec::with_capacity(limit.min(256));
        for row in self.table.range(start.as_slice()..)? {
            if page.len() >= limit {
                break;
            }
            let (key, value) = row?;
            let key = key.value();
            if key.len() != OPERATION_KEY_BYTES || key[..32] != *self.scope_id.as_bytes() {
                break;
            }
            let operation_id = RoomOperationId::from_bytes(
                key[32..]
                    .try_into()
                    .expect("an operation key ends in its 32-byte id"),
            );
            if after == Some(operation_id) {
                continue;
            }
            page.push(decode_operation_row(
                value.value(),
                self.scope_id,
                operation_id,
            )?);
        }
        Ok(page)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedDurableStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(
        "durable room scoped operation conflicts with an existing different record: scope {scope_id:?} operation {operation_id:?}"
    )]
    OperationConflict {
        scope_id: RoomScopeId,
        operation_id: RoomOperationId,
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

store_error_from_redb!(RoomScopedDurableStoreError);
