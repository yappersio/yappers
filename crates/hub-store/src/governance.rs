use std::collections::BTreeMap;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    governance::{DeviceRevokedWithLanesPayload, GovernanceEnvelope},
    ids::{AccountId, GovernanceOpId},
    limits::GOVERNANCE_SIGNED_OP_BODY_BYTES,
    wire::GovernanceActionKind,
};
use hub_crypto::verify_governance_operation_crypto;
use hub_viewbase::validate_complete_governance;
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

mod prepared;

#[allow(unused_imports)] // Consumed by the upcoming same-account adoption composite.
pub(crate) use prepared::{
    AppliedGovernanceAuthority, PreparedFullClosure, apply_prepared_full_closure_in_write,
    prepare_full_closure_in_read,
};
pub use prepared::{
    GovernanceDeltaApplyError, GovernanceDeltaApplyOutcome, GovernanceDeltaPrepareError,
    PreparedGovernanceDelta, PreparedGovernanceOperation,
};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 4;
const FRONTIER_HEADER_BYTES: usize = 2 + 2;
pub const MAX_GOVERNANCE_FRONTIER: usize = hub_core::limits::GOVERNANCE_HEADS_PARENTS;
pub const MAX_GOVERNANCE_OPERATIONS: usize = 100_000;
pub const MAX_GOVERNANCE_BYTES_PER_ACCOUNT: usize = 64 * 1024 * 1024;
pub const MAX_GOVERNANCE_PAGE_BYTES: usize = 16 * 1024 * 1024;
const REFERENCED_VALUE: &[u8] = &[0, 1];
const MAX_PAGE_RECORDS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernancePage {
    pub frontier: Vec<GovernanceOpId>,
    pub operations: Vec<GovernanceEnvelope>,
    pub encoded_bytes: usize,
    pub next_operation_id: Option<GovernanceOpId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GovernanceReadSnapshot {
    pub(crate) frontier: Vec<GovernanceOpId>,
    pub(crate) operations: Vec<GovernanceEnvelope>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct GovernanceUsage {
    operation_count: usize,
    encoded_bytes: usize,
}

pub struct GovernanceRepository<'store> {
    store: &'store Store,
}

impl<'store> GovernanceRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn get(
        &self,
        account_id: AccountId,
        operation_id: GovernanceOpId,
    ) -> Result<Option<GovernanceEnvelope>, GovernanceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::GOVERNANCE)
            .map_err(StoreError::from)?;
        let key = operation_key(account_id, operation_id);
        let encoded = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec());
        encoded
            .as_deref()
            .map(|bytes| decode_operation(bytes, account_id, operation_id))
            .transpose()
    }

    pub fn load_page(
        &self,
        account_id: AccountId,
        after_operation_id: Option<GovernanceOpId>,
        max_records: usize,
    ) -> Result<GovernancePage, GovernanceStoreError> {
        validate_page_request(max_records)?;

        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let operations = read
            .open_table(schema::GOVERNANCE)
            .map_err(StoreError::from)?;
        let frontiers = read
            .open_table(schema::GOVERNANCE_FRONTIER)
            .map_err(StoreError::from)?;
        let referenced = read
            .open_table(schema::GOVERNANCE_REFERENCED)
            .map_err(StoreError::from)?;
        let frontier = read_validated_frontier(account_id, &frontiers, &operations, &referenced)?;
        load_operation_page(
            account_id,
            after_operation_id,
            max_records,
            frontier,
            &operations,
        )
    }

    pub fn load_continuation_page(
        &self,
        account_id: AccountId,
        after_operation_id: GovernanceOpId,
        expected_frontier: &[GovernanceOpId],
        max_records: usize,
    ) -> Result<GovernancePage, GovernanceStoreError> {
        validate_page_request(max_records)?;
        validate_frontier(
            expected_frontier,
            "expected governance continuation frontier is not sorted and unique",
        )?;

        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let operations = read
            .open_table(schema::GOVERNANCE)
            .map_err(StoreError::from)?;
        let frontiers = read
            .open_table(schema::GOVERNANCE_FRONTIER)
            .map_err(StoreError::from)?;
        let actual_frontier = read_persisted_frontier(account_id, &frontiers)?;
        if actual_frontier != expected_frontier {
            return Err(GovernanceStoreError::FrontierConflict {
                expected: expected_frontier.to_vec(),
                actual: actual_frontier,
            });
        }

        let cursor_key = operation_key(account_id, after_operation_id);
        let cursor = operations
            .get(cursor_key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(GovernanceStoreError::InvalidContinuationCursor)?;
        decode_operation(cursor.value(), account_id, after_operation_id)?;

        load_operation_page(
            account_id,
            Some(after_operation_id),
            max_records,
            actual_frontier,
            &operations,
        )
    }

    pub fn frontier(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let frontiers = read
            .open_table(schema::GOVERNANCE_FRONTIER)
            .map_err(StoreError::from)?;
        let operations = read
            .open_table(schema::GOVERNANCE)
            .map_err(StoreError::from)?;
        let referenced = read
            .open_table(schema::GOVERNANCE_REFERENCED)
            .map_err(StoreError::from)?;
        read_validated_frontier(account_id, &frontiers, &operations, &referenced)
    }

    pub fn room_authority_guard(
        &self,
        account_id: AccountId,
        operations: &[GovernanceEnvelope],
        expected_frontier: &[GovernanceOpId],
    ) -> Result<crate::RoomAccountAuthorityGuard, GovernanceStoreError> {
        let complete = validate_complete_governance(account_id, operations)
            .map_err(|_| GovernanceStoreError::InvalidOperation)?;
        if complete.reduction().governance_heads != expected_frontier {
            return Err(GovernanceStoreError::FrontierConflict {
                expected: expected_frontier.to_vec(),
                actual: complete.reduction().governance_heads.clone(),
            });
        }
        let actual = self.frontier(account_id)?;
        if actual != expected_frontier {
            return Err(GovernanceStoreError::FrontierConflict {
                expected: expected_frontier.to_vec(),
                actual,
            });
        }
        Ok(crate::RoomAccountAuthorityGuard::local(
            account_id,
            expected_frontier.to_vec(),
        ))
    }

    /// Reads only the bounded persisted frontier row for optimistic change detection.
    ///
    /// This token does not validate the governance graph and must never grant authority.
    pub fn persisted_frontier_token(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let frontiers = read
            .open_table(schema::GOVERNANCE_FRONTIER)
            .map_err(StoreError::from)?;
        read_persisted_frontier(account_id, &frontiers)
    }

    pub fn append(
        &self,
        envelope: &GovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
    ) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        let resulting_frontier = append_in_write(&write, envelope, expected_frontier)?;
        write.commit().map_err(StoreError::from)?;
        Ok(resulting_frontier)
    }

    pub fn merge_closure(
        &self,
        operations: &[GovernanceEnvelope],
        expected_final_frontier: &[GovernanceOpId],
    ) -> Result<(), GovernanceStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        merge_closure_in_write(&write, operations, expected_final_frontier)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
}

pub(crate) fn assert_frontier_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    expected_frontier: &[GovernanceOpId],
) -> Result<(), GovernanceStoreError> {
    validate_frontier(
        expected_frontier,
        "expected governance frontier is not sorted and unique",
    )?;
    let frontiers = write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    let current = frontiers
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_frontier(value.value()))
        .transpose()?
        .unwrap_or_default();
    if current != expected_frontier {
        return Err(GovernanceStoreError::FrontierConflict {
            expected: expected_frontier.to_vec(),
            actual: current,
        });
    }
    Ok(())
}

pub(crate) fn append_in_write(
    write: &redb::WriteTransaction,
    envelope: &GovernanceEnvelope,
    expected_frontier: &[GovernanceOpId],
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
    validate_frontier(
        expected_frontier,
        "expected governance frontier is not sorted and unique",
    )?;
    envelope
        .validate_integrity()
        .map_err(|_| GovernanceStoreError::InvalidOperation)?;
    let body = &envelope.unsigned.id_body;
    let account_id = body.account_id;
    verify_governance_operation_crypto(account_id, envelope)
        .map_err(|_| GovernanceStoreError::InvalidOperation)?;
    if matches!(
        envelope.signer,
        hub_core::governance::GovernanceSigner::Device { .. }
    ) {
        let snapshot = snapshot_in_write(write, account_id)?;
        let mut candidate = snapshot.operations;
        candidate.push(envelope.clone());
        let complete = validate_complete_governance(account_id, &candidate)
            .map_err(|_| GovernanceStoreError::InvalidOperation)?;
        if !complete.reduction().rejected.is_empty()
            || !complete
                .reduction()
                .accepted
                .iter()
                .any(|node| node.governance_op_id == envelope.unsigned.governance_op_id)
        {
            return Err(GovernanceStoreError::InvalidOperation);
        }
    }
    reject_unpublished_room_freeze(envelope)?;
    let operation_id = envelope.unsigned.governance_op_id;
    let canonical = encode_canonical_body(envelope)?;
    let encoded_operation = encode_operation(&canonical)?;
    let operation_storage_key = operation_key(account_id, operation_id);

    let mut operations = write
        .open_table(schema::GOVERNANCE)
        .map_err(StoreError::from)?;
    let mut frontiers = write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    let mut referenced = write
        .open_table(schema::GOVERNANCE_REFERENCED)
        .map_err(StoreError::from)?;
    let current_bytes = frontiers
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let current = current_bytes
        .as_deref()
        .map(decode_frontier)
        .transpose()?
        .unwrap_or_default();
    let usage = validate_frontier_graph(account_id, &current, &operations, &referenced)?;
    if usage.operation_count >= MAX_GOVERNANCE_OPERATIONS {
        return Err(GovernanceStoreError::OperationQuotaExceeded);
    }
    if checked_bounded_add(
        usage.encoded_bytes,
        encoded_operation.len(),
        MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
    )
    .is_none()
    {
        return Err(GovernanceStoreError::EncodedByteQuotaExceeded);
    }
    if current != expected_frontier {
        return Err(GovernanceStoreError::FrontierConflict {
            expected: expected_frontier.to_vec(),
            actual: current,
        });
    }
    if operations
        .get(operation_storage_key.as_slice())
        .map_err(StoreError::from)?
        .is_some()
    {
        return Err(GovernanceStoreError::DuplicateOperation);
    }

    let parents = body.parents.as_slice();
    if parents.is_empty() {
        if body.logical_height != 0 {
            return Err(GovernanceStoreError::LogicalHeightMismatch {
                expected: 0,
                actual: body.logical_height,
            });
        }
    } else {
        let mut max_parent_height = 0;
        for parent_id in parents {
            let parent_key = operation_key(account_id, *parent_id);
            let parent = operations
                .get(parent_key.as_slice())
                .map_err(StoreError::from)?
                .ok_or(GovernanceStoreError::MissingParent(*parent_id))?;
            let parent = decode_operation(parent.value(), account_id, *parent_id)?;
            max_parent_height = max_parent_height.max(parent.unsigned.id_body.logical_height);
        }
        let required_height = max_parent_height
            .checked_add(1)
            .ok_or(GovernanceStoreError::LogicalHeightOverflow)?;
        if body.logical_height != required_height {
            return Err(GovernanceStoreError::LogicalHeightMismatch {
                expected: required_height,
                actual: body.logical_height,
            });
        }
    }

    let resulting_frontier = next_frontier(&current, parents, operation_id)?;
    let encoded_frontier = encode_frontier(&resulting_frontier)?;
    for parent_id in parents {
        let parent_key = operation_key(account_id, *parent_id);
        referenced
            .insert(parent_key.as_slice(), REFERENCED_VALUE)
            .map_err(StoreError::from)?;
    }
    operations
        .insert(
            operation_storage_key.as_slice(),
            encoded_operation.as_slice(),
        )
        .map_err(StoreError::from)?;
    frontiers
        .insert(
            account_id.as_bytes().as_slice(),
            encoded_frontier.as_slice(),
        )
        .map_err(StoreError::from)?;
    drop((operations, frontiers, referenced));
    crate::account_evidence::touch_in_write(write, account_id)?;
    Ok(resulting_frontier)
}

fn reject_unpublished_room_freeze(
    envelope: &GovernanceEnvelope,
) -> Result<(), GovernanceStoreError> {
    if envelope.unsigned.id_body.action_kind != GovernanceActionKind::REVOKE_WITH_LANES {
        return Ok(());
    }
    let payload = decode_canonical_body::<DeviceRevokedWithLanesPayload>(
        envelope.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| GovernanceStoreError::InvalidOperation)?;
    if payload.room_lane_map_root.is_some() {
        return Err(GovernanceStoreError::RoomFreezePublicationUnavailable);
    }
    Ok(())
}

pub(crate) fn merge_closure_in_write(
    write: &redb::WriteTransaction,
    incoming: &[GovernanceEnvelope],
    expected_final_frontier: &[GovernanceOpId],
) -> Result<(), GovernanceStoreError> {
    if incoming.is_empty() {
        return Err(GovernanceStoreError::InvalidOperation);
    }
    if incoming.len() > MAX_GOVERNANCE_OPERATIONS {
        return Err(GovernanceStoreError::OperationQuotaExceeded);
    }
    validate_frontier(
        expected_final_frontier,
        "governance closure frontier is not sorted and unique",
    )?;

    let account_id = incoming[0].unsigned.id_body.account_id;
    if incoming.iter().any(|node| {
        matches!(
            node.signer,
            hub_core::governance::GovernanceSigner::Device { .. }
        )
    }) {
        let complete = validate_complete_governance(account_id, incoming)
            .map_err(|_| GovernanceStoreError::InvalidOperation)?;
        if !complete.reduction().rejected.is_empty()
            || complete.reduction().accepted.len() != incoming.len()
        {
            return Err(GovernanceStoreError::InvalidOperation);
        }
    }
    let mut prepared = BTreeMap::new();
    let mut encoded_bytes = 0_usize;
    for operation in incoming {
        operation
            .validate_integrity()
            .map_err(|_| GovernanceStoreError::InvalidOperation)?;
        if operation.unsigned.id_body.account_id != account_id {
            return Err(GovernanceStoreError::InvalidOperation);
        }
        verify_governance_operation_crypto(account_id, operation)
            .map_err(|_| GovernanceStoreError::InvalidOperation)?;
        reject_unpublished_room_freeze(operation)?;

        let operation_id = operation.unsigned.governance_op_id;
        let canonical = encode_canonical_body(operation)?;
        let encoded = encode_operation(&canonical)?;
        let encoded_len = encoded.len();
        if prepared
            .insert(operation_id, (operation, encoded))
            .is_some()
        {
            return Err(GovernanceStoreError::DuplicateOperation);
        }
        encoded_bytes =
            checked_bounded_add(encoded_bytes, encoded_len, MAX_GOVERNANCE_BYTES_PER_ACCOUNT)
                .ok_or(GovernanceStoreError::EncodedByteQuotaExceeded)?;
    }

    let mut ordered = prepared.values().collect::<Vec<_>>();
    ordered.sort_by_key(|(operation, _)| {
        (
            operation.unsigned.id_body.logical_height,
            operation.unsigned.governance_op_id,
        )
    });
    let mut heights = BTreeMap::new();
    let mut frontier = Vec::new();
    for (operation, _) in &ordered {
        let operation_id = operation.unsigned.governance_op_id;
        let parents = operation.unsigned.id_body.parents.as_slice();
        let required_height = if parents.is_empty() {
            0
        } else {
            parents
                .iter()
                .map(|parent| {
                    heights
                        .get(parent)
                        .copied()
                        .ok_or(GovernanceStoreError::MissingParent(*parent))
                })
                .collect::<Result<Vec<u64>, GovernanceStoreError>>()?
                .into_iter()
                .max()
                .expect("non-empty governance parents")
                .checked_add(1)
                .ok_or(GovernanceStoreError::LogicalHeightOverflow)?
        };
        if operation.unsigned.id_body.logical_height != required_height {
            return Err(GovernanceStoreError::LogicalHeightMismatch {
                expected: required_height,
                actual: operation.unsigned.id_body.logical_height,
            });
        }
        if heights.insert(operation_id, required_height).is_some() {
            return Err(GovernanceStoreError::DuplicateOperation);
        }
        frontier = next_frontier(&frontier, parents, operation_id)?;
    }
    if frontier != expected_final_frontier {
        return Err(GovernanceStoreError::FrontierConflict {
            expected: expected_final_frontier.to_vec(),
            actual: frontier,
        });
    }
    let encoded_frontier = encode_frontier(expected_final_frontier)?;

    let mut operation_table = write
        .open_table(schema::GOVERNANCE)
        .map_err(StoreError::from)?;
    let mut frontier_table = write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    let mut referenced = write
        .open_table(schema::GOVERNANCE_REFERENCED)
        .map_err(StoreError::from)?;
    let current_frontier = read_persisted_frontier(account_id, &frontier_table)?;
    validate_frontier_graph(account_id, &current_frontier, &operation_table, &referenced)?;
    let mut changed = current_frontier != expected_final_frontier;

    let range_start = operation_key(account_id, GovernanceOpId::from_bytes([0; 32]));
    let range_end = operation_key(account_id, GovernanceOpId::from_bytes([0xff; 32]));
    for entry in operation_table
        .range(range_start.as_slice()..=range_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, durable) = entry.map_err(StoreError::from)?;
        let operation_id = operation_id_from_key(key.value(), account_id)?;
        let (_, incoming_encoded) =
            prepared
                .get(&operation_id)
                .ok_or(GovernanceStoreError::ClosureConflict(
                    "incoming governance closure omits a durable operation",
                ))?;
        if durable.value() != incoming_encoded.as_slice() {
            return Err(GovernanceStoreError::ClosureConflict(
                "incoming governance operation collides with durable bytes",
            ));
        }
    }

    for (operation, encoded) in ordered {
        let operation_id = operation.unsigned.governance_op_id;
        for parent in operation.unsigned.id_body.parents.as_slice() {
            let key = operation_key(account_id, *parent);
            if !is_referenced(&referenced, key.as_slice())? {
                referenced
                    .insert(key.as_slice(), REFERENCED_VALUE)
                    .map_err(StoreError::from)?;
            }
        }
        let key = operation_key(account_id, operation_id);
        if operation_table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .is_none()
        {
            operation_table
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
            changed = true;
        }
    }
    frontier_table
        .insert(
            account_id.as_bytes().as_slice(),
            encoded_frontier.as_slice(),
        )
        .map_err(StoreError::from)?;
    drop((operation_table, frontier_table, referenced));
    if changed {
        crate::account_evidence::touch_in_write(write, account_id)?;
    }
    Ok(())
}

pub(crate) fn get_operation_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    operation_id: GovernanceOpId,
) -> Result<Option<GovernanceEnvelope>, GovernanceStoreError> {
    let table = read
        .open_table(schema::GOVERNANCE)
        .map_err(StoreError::from)?;
    let key = operation_key(account_id, operation_id);
    table
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_operation(value.value(), account_id, operation_id))
        .transpose()
}

/// Startup audit of every account's stored governance: each account's
/// operations, frontier rows and referenced index load as one snapshot, and
/// its operations validate as one complete governance history (ids, root
/// signatures, parents and the reduction), so a store whose governance rows
/// were corrupted or tampered with refuses to open.
pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::GOVERNANCE)?;
    let mut accounts = std::collections::BTreeSet::new();
    for row in table.iter()? {
        let (key, _) = row?;
        let key = key.value();
        if key.len() != 64 {
            return Err(governance_audit_failed());
        }
        let account: [u8; 32] = key[..32]
            .try_into()
            .map_err(|_| governance_audit_failed())?;
        accounts.insert(AccountId::from_bytes(account));
    }
    drop(table);
    for account_id in accounts {
        let snapshot =
            snapshot_in_read(&read, account_id).map_err(|_| governance_audit_failed())?;
        validate_complete_governance(account_id, &snapshot.operations)
            .map_err(|_| governance_audit_failed())?;
    }
    Ok(())
}

fn governance_audit_failed() -> StoreError {
    StoreError::Corrupt("governance audit failed")
}

pub(crate) fn snapshot_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<GovernanceReadSnapshot, GovernanceStoreError> {
    let operations = read
        .open_table(schema::GOVERNANCE)
        .map_err(StoreError::from)?;
    let frontiers = read
        .open_table(schema::GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    let referenced = read
        .open_table(schema::GOVERNANCE_REFERENCED)
        .map_err(StoreError::from)?;
    snapshot_from_tables(account_id, &operations, &frontiers, &referenced)
}

pub(crate) fn snapshot_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<GovernanceReadSnapshot, GovernanceStoreError> {
    let operations = write
        .open_table(schema::GOVERNANCE)
        .map_err(StoreError::from)?;
    let frontiers = write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    let referenced = write
        .open_table(schema::GOVERNANCE_REFERENCED)
        .map_err(StoreError::from)?;
    snapshot_from_tables(account_id, &operations, &frontiers, &referenced)
}

fn snapshot_from_tables<O, F, R>(
    account_id: AccountId,
    operations: &O,
    frontiers: &F,
    referenced: &R,
) -> Result<GovernanceReadSnapshot, GovernanceStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
    F: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let frontier = read_validated_frontier(account_id, frontiers, operations, referenced)?;
    let start = operation_key(account_id, GovernanceOpId::from_bytes([0; 32]));
    let end = operation_key(account_id, GovernanceOpId::from_bytes([0xff; 32]));
    let mut result = Vec::new();
    let mut bytes = 0_usize;
    for entry in operations
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let operation_id = operation_id_from_key(key.value(), account_id)?;
        bytes = bytes
            .checked_add(value.value().len())
            .filter(|bytes| *bytes <= MAX_GOVERNANCE_BYTES_PER_ACCOUNT)
            .ok_or(GovernanceStoreError::EncodedByteQuotaExceeded)?;
        result.push(decode_operation(value.value(), account_id, operation_id)?);
        if result.len() > MAX_GOVERNANCE_OPERATIONS {
            return Err(GovernanceStoreError::OperationQuotaExceeded);
        }
    }
    Ok(GovernanceReadSnapshot {
        frontier,
        operations: result,
    })
}

fn read_validated_frontier<F, O, R>(
    account_id: AccountId,
    frontiers: &F,
    operations: &O,
    referenced: &R,
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError>
where
    F: ReadableTable<&'static [u8], &'static [u8]>,
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let frontier = read_persisted_frontier(account_id, frontiers)?;
    validate_frontier_graph(account_id, &frontier, operations, referenced)?;
    Ok(frontier)
}

fn read_persisted_frontier<F>(
    account_id: AccountId,
    frontiers: &F,
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError>
where
    F: ReadableTable<&'static [u8], &'static [u8]>,
{
    let frontier = frontiers
        .get(account_id.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_frontier(value.value()))
        .transpose()?
        .unwrap_or_default();
    Ok(frontier)
}

pub(crate) fn persisted_frontier_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
    let frontiers = write
        .open_table(schema::GOVERNANCE_FRONTIER)
        .map_err(StoreError::from)?;
    read_persisted_frontier(account_id, &frontiers)
}

fn load_operation_page<O>(
    account_id: AccountId,
    after_operation_id: Option<GovernanceOpId>,
    max_records: usize,
    frontier: Vec<GovernanceOpId>,
    operations: &O,
) -> Result<GovernancePage, GovernanceStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
{
    let range_start = operation_key(
        account_id,
        after_operation_id.unwrap_or_else(|| GovernanceOpId::from_bytes([0; 32])),
    );
    let range_end = operation_key(account_id, GovernanceOpId::from_bytes([0xff; 32]));
    let range = operations
        .range(range_start.as_slice()..=range_end.as_slice())
        .map_err(StoreError::from)?;
    let mut page = Vec::with_capacity(max_records);
    let mut encoded_bytes = 0_usize;
    let mut has_more = false;

    for entry in range {
        let (key, value) = entry.map_err(StoreError::from)?;
        let operation_id = operation_id_from_key(key.value(), account_id)?;
        if after_operation_id == Some(operation_id) {
            continue;
        }
        if page.len() == max_records {
            has_more = true;
            break;
        }
        let Some(next_bytes) = checked_bounded_add(
            encoded_bytes,
            value.value().len(),
            MAX_GOVERNANCE_PAGE_BYTES,
        ) else {
            if page.is_empty() {
                return Err(GovernanceStoreError::PageOperationByteQuotaExceeded);
            }
            has_more = true;
            break;
        };
        page.push(decode_operation(value.value(), account_id, operation_id)?);
        encoded_bytes = next_bytes;
    }

    Ok(GovernancePage {
        frontier,
        next_operation_id: has_more.then(|| {
            page.last()
                .expect("byte and record bounded page made progress")
                .unsigned
                .governance_op_id
        }),
        operations: page,
        encoded_bytes,
    })
}

fn validate_page_request(max_records: usize) -> Result<(), GovernanceStoreError> {
    if max_records == 0 || max_records > MAX_PAGE_RECORDS {
        return Err(GovernanceStoreError::InvalidPageRequest);
    }
    Ok(())
}

fn operation_key(account_id: AccountId, operation_id: GovernanceOpId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN);
    key.extend_from_slice(account_id.as_bytes());
    key.extend_from_slice(operation_id.as_bytes());
    key
}

fn operation_id_from_key(
    key: &[u8],
    account_id: AccountId,
) -> Result<GovernanceOpId, GovernanceStoreError> {
    if key.len() != AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN
        || &key[..AccountId::BYTE_LEN] != account_id.as_bytes()
    {
        return Err(GovernanceStoreError::Corrupt(
            "governance operation key length or account prefix is invalid",
        ));
    }
    Ok(GovernanceOpId::from_bytes(
        key[AccountId::BYTE_LEN..]
            .try_into()
            .expect("fixed governance operation id"),
    ))
}

fn encode_operation(canonical: &[u8]) -> Result<Vec<u8>, GovernanceStoreError> {
    if canonical.len() > GOVERNANCE_SIGNED_OP_BODY_BYTES {
        return Err(GovernanceStoreError::Corrupt(
            "governance value exceeds byte quota",
        ));
    }
    let length = u32::try_from(canonical.len())
        .map_err(|_| GovernanceStoreError::Corrupt("governance value length overflow"))?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(canonical);
    Ok(encoded)
}

fn decode_operation(
    encoded: &[u8],
    account_id: AccountId,
    operation_id: GovernanceOpId,
) -> Result<GovernanceEnvelope, GovernanceStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(GovernanceStoreError::Corrupt(
            "governance value header is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != VALUE_VERSION {
        return Err(GovernanceStoreError::Corrupt(
            "unsupported governance value version",
        ));
    }
    let declared = u32::from_be_bytes(encoded[2..6].try_into().expect("fixed slice")) as usize;
    if declared > GOVERNANCE_SIGNED_OP_BODY_BYTES {
        return Err(GovernanceStoreError::Corrupt(
            "governance value exceeds byte quota",
        ));
    }
    if declared != encoded.len() - VALUE_HEADER_BYTES {
        return Err(GovernanceStoreError::Corrupt(
            "governance value length mismatch",
        ));
    }
    let envelope = decode_canonical_body::<GovernanceEnvelope>(&encoded[VALUE_HEADER_BYTES..])
        .map_err(|_| GovernanceStoreError::Corrupt("governance canonical value is invalid"))?;
    if envelope.unsigned.id_body.account_id != account_id
        || envelope.unsigned.governance_op_id != operation_id
    {
        return Err(GovernanceStoreError::Corrupt(
            "governance storage key mismatch",
        ));
    }
    verify_governance_operation_crypto(account_id, &envelope)
        .map_err(|_| GovernanceStoreError::Corrupt("governance root signature is invalid"))?;
    Ok(envelope)
}

fn validate_frontier_graph<O, R>(
    account_id: AccountId,
    frontier: &[GovernanceOpId],
    operations: &O,
    referenced: &R,
) -> Result<GovernanceUsage, GovernanceStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    for operation_id in frontier {
        let key = operation_key(account_id, *operation_id);
        let operation = operations
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .ok_or(GovernanceStoreError::Corrupt(
                "governance frontier references a missing operation",
            ))?;
        decode_operation(operation.value(), account_id, *operation_id)?;
        if is_referenced(referenced, key.as_slice())? {
            return Err(GovernanceStoreError::Corrupt(
                "governance frontier contains a referenced non-head",
            ));
        }
    }
    let mut usage = GovernanceUsage::default();
    let mut range_start = Vec::with_capacity(AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN);
    range_start.extend_from_slice(account_id.as_bytes());
    range_start.extend_from_slice(&[0; GovernanceOpId::BYTE_LEN]);
    let mut range_end = Vec::with_capacity(AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN);
    range_end.extend_from_slice(account_id.as_bytes());
    range_end.extend_from_slice(&[0xff; GovernanceOpId::BYTE_LEN]);
    for entry in operations
        .range(range_start.as_slice()..=range_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = entry.map_err(StoreError::from)?;
        let key = key.value();
        if key.len() != AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN {
            return Err(GovernanceStoreError::Corrupt(
                "governance operation key length is invalid",
            ));
        }
        usage.operation_count = usage
            .operation_count
            .checked_add(1)
            .ok_or(GovernanceStoreError::OperationQuotaExceeded)?;
        if usage.operation_count > MAX_GOVERNANCE_OPERATIONS {
            return Err(GovernanceStoreError::OperationQuotaExceeded);
        }
        usage.encoded_bytes = checked_bounded_add(
            usage.encoded_bytes,
            value.value().len(),
            MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
        )
        .ok_or(GovernanceStoreError::EncodedByteQuotaExceeded)?;
        let operation_id = GovernanceOpId::from_bytes(
            key[AccountId::BYTE_LEN..]
                .try_into()
                .expect("fixed governance key"),
        );
        let operation = decode_operation(value.value(), account_id, operation_id)?;
        for parent_id in operation.unsigned.id_body.parents.as_slice() {
            let parent_key = operation_key(account_id, *parent_id);
            if operations
                .get(parent_key.as_slice())
                .map_err(StoreError::from)?
                .is_none()
            {
                return Err(GovernanceStoreError::Corrupt(
                    "governance operation references a missing parent",
                ));
            }
        }
        if !is_referenced(referenced, key)? && frontier.binary_search(&operation_id).is_err() {
            return Err(GovernanceStoreError::Corrupt(
                "governance frontier omits an unreferenced head",
            ));
        }
    }
    validate_referenced_index(account_id, operations, referenced)?;
    Ok(usage)
}

fn validate_referenced_index<O, R>(
    account_id: AccountId,
    operations: &O,
    referenced: &R,
) -> Result<(), GovernanceStoreError>
where
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let range_start = operation_key(account_id, GovernanceOpId::from_bytes([0; 32]));
    let range_end = operation_key(account_id, GovernanceOpId::from_bytes([0xff; 32]));
    for entry in referenced
        .range(range_start.as_slice()..=range_end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, marker) = entry.map_err(StoreError::from)?;
        let key = key.value();
        operation_id_from_key(key, account_id)?;
        if marker.value() != REFERENCED_VALUE {
            return Err(GovernanceStoreError::Corrupt(
                "governance referenced marker is invalid",
            ));
        }
        if operations.get(key).map_err(StoreError::from)?.is_none() {
            return Err(GovernanceStoreError::Corrupt(
                "governance referenced marker has no operation",
            ));
        }
    }
    Ok(())
}

fn checked_bounded_add(current: usize, additional: usize, limit: usize) -> Option<usize> {
    current
        .checked_add(additional)
        .filter(|total| *total <= limit)
}

fn is_referenced<R>(referenced: &R, key: &[u8]) -> Result<bool, GovernanceStoreError>
where
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    match referenced.get(key).map_err(StoreError::from)? {
        None => Ok(false),
        Some(marker) if marker.value() == REFERENCED_VALUE => Ok(true),
        Some(_) => Err(GovernanceStoreError::Corrupt(
            "governance referenced marker is invalid",
        )),
    }
}

fn encode_frontier(frontier: &[GovernanceOpId]) -> Result<Vec<u8>, GovernanceStoreError> {
    validate_frontier(frontier, "governance frontier is not sorted and unique")?;
    let count =
        u16::try_from(frontier.len()).map_err(|_| GovernanceStoreError::FrontierQuotaExceeded)?;
    let mut encoded =
        Vec::with_capacity(FRONTIER_HEADER_BYTES + frontier.len() * GovernanceOpId::BYTE_LEN);
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&count.to_be_bytes());
    for operation_id in frontier {
        encoded.extend_from_slice(operation_id.as_bytes());
    }
    Ok(encoded)
}

fn decode_frontier(encoded: &[u8]) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
    if encoded.len() < FRONTIER_HEADER_BYTES {
        return Err(GovernanceStoreError::Corrupt(
            "governance frontier header is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().expect("fixed slice")) != VALUE_VERSION {
        return Err(GovernanceStoreError::Corrupt(
            "unsupported governance frontier version",
        ));
    }
    let count = usize::from(u16::from_be_bytes(
        encoded[2..4].try_into().expect("fixed slice"),
    ));
    if count > MAX_GOVERNANCE_FRONTIER {
        return Err(GovernanceStoreError::Corrupt(
            "governance frontier exceeds item quota",
        ));
    }
    let required = FRONTIER_HEADER_BYTES + count * GovernanceOpId::BYTE_LEN;
    if encoded.len() != required {
        return Err(GovernanceStoreError::Corrupt(
            "governance frontier length mismatch",
        ));
    }
    let frontier = encoded[FRONTIER_HEADER_BYTES..]
        .chunks_exact(GovernanceOpId::BYTE_LEN)
        .map(|bytes| GovernanceOpId::from_bytes(bytes.try_into().expect("fixed slice")))
        .collect::<Vec<_>>();
    if !is_sorted_unique(&frontier) {
        return Err(GovernanceStoreError::Corrupt(
            "persisted governance frontier is not sorted and unique",
        ));
    }
    Ok(frontier)
}

fn validate_frontier(
    frontier: &[GovernanceOpId],
    reason: &'static str,
) -> Result<(), GovernanceStoreError> {
    if frontier.len() > MAX_GOVERNANCE_FRONTIER {
        return Err(GovernanceStoreError::FrontierQuotaExceeded);
    }
    if !is_sorted_unique(frontier) {
        return Err(GovernanceStoreError::InvalidExpectedFrontier(reason));
    }
    Ok(())
}

fn is_sorted_unique(frontier: &[GovernanceOpId]) -> bool {
    frontier.windows(2).all(|pair| pair[0] < pair[1])
}

fn next_frontier(
    current: &[GovernanceOpId],
    parents: &[GovernanceOpId],
    operation_id: GovernanceOpId,
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
    let mut next = current
        .iter()
        .copied()
        .filter(|head| parents.binary_search(head).is_err())
        .collect::<Vec<_>>();
    next.push(operation_id);
    next.sort_unstable();
    next.dedup();
    if next.len() > MAX_GOVERNANCE_FRONTIER {
        return Err(GovernanceStoreError::FrontierQuotaExceeded);
    }
    Ok(next)
}

#[derive(Debug, thiserror::Error)]
pub enum GovernanceStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("governance operation is structurally invalid")]
    InvalidOperation,
    #[error("room freeze publication is not available yet")]
    RoomFreezePublicationUnavailable,
    #[error("governance canonical value is invalid: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error("{0}")]
    InvalidExpectedFrontier(&'static str),
    #[error("governance frontier changed: expected {expected:?}, actual {actual:?}")]
    FrontierConflict {
        expected: Vec<GovernanceOpId>,
        actual: Vec<GovernanceOpId>,
    },
    #[error("governance operation already exists")]
    DuplicateOperation,
    #[error("governance closure conflicts with durable state: {0}")]
    ClosureConflict(&'static str),
    #[error("governance parent does not exist for this account: {0:?}")]
    MissingParent(GovernanceOpId),
    #[error("governance logical height mismatch: expected {expected}, actual {actual}")]
    LogicalHeightMismatch { expected: u64, actual: u64 },
    #[error("governance logical height overflows u64")]
    LogicalHeightOverflow,
    #[error("governance frontier exceeds {MAX_GOVERNANCE_FRONTIER} heads")]
    FrontierQuotaExceeded,
    #[error("governance operation count exceeds {MAX_GOVERNANCE_OPERATIONS}")]
    OperationQuotaExceeded,
    #[error("governance encoded bytes exceed {MAX_GOVERNANCE_BYTES_PER_ACCOUNT}")]
    EncodedByteQuotaExceeded,
    #[error("governance page request is outside its bounded limits")]
    InvalidPageRequest,
    #[error("governance continuation cursor does not exist for this account")]
    InvalidContinuationCursor,
    #[error("one governance operation exceeds the page encoded-byte quota")]
    PageOperationByteQuotaExceeded,
    #[error("governance storage is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use hub_core::{
        governance::{GovernanceEnvelope, GovernanceRefs},
        ids::{DeviceId, GovernanceOpId},
        wire::SparseMerkleRoot,
    };
    use hub_crypto::{AccountMnemonic, RootSigningKey};

    use super::{
        GovernanceStoreError, MAX_GOVERNANCE_BYTES_PER_ACCOUNT, MAX_GOVERNANCE_PAGE_BYTES,
        checked_bounded_add, merge_closure_in_write,
    };
    use crate::{Store, StoreError};

    const PHRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const OTHER_PHRASE: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    fn root(phrase: &str) -> RootSigningKey {
        AccountMnemonic::import(phrase)
            .expect("mnemonic")
            .derive_root_signing_key()
            .expect("root")
    }

    fn operation(
        root: &RootSigningKey,
        marker: u8,
        parents: Vec<GovernanceOpId>,
        logical_height: u64,
    ) -> GovernanceEnvelope {
        root.revoke_device(
            DeviceId::from_bytes([marker; 32]),
            1,
            0,
            None,
            GovernanceRefs::new(parents).expect("bounded parents"),
            logical_height,
        )
        .expect("governance operation")
    }

    fn id(operation: &GovernanceEnvelope) -> GovernanceOpId {
        operation.unsigned.governance_op_id
    }

    fn merge(
        store: &Store,
        operations: &[GovernanceEnvelope],
        expected_frontier: &[GovernanceOpId],
    ) -> Result<(), GovernanceStoreError> {
        let write = store.database().begin_write().map_err(StoreError::from)?;
        merge_closure_in_write(&write, operations, expected_frontier)?;
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    #[test]
    fn encoded_byte_limits_accept_exact_boundary_and_reject_one_more() {
        for limit in [MAX_GOVERNANCE_PAGE_BYTES, MAX_GOVERNANCE_BYTES_PER_ACCOUNT] {
            assert_eq!(checked_bounded_add(limit - 1, 1, limit), Some(limit));
            assert_eq!(checked_bounded_add(limit, 1, limit), None);
            assert_eq!(checked_bounded_add(usize::MAX, 1, limit), None);
        }
    }

    #[test]
    fn closure_merge_extends_durable_subset_in_deterministic_order() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = root(PHRASE);
        let account_id = root.account_id();
        let genesis = operation(&root, 1, vec![], 0);
        let child = operation(&root, 2, vec![id(&genesis)], 1);
        let grandchild = operation(&root, 3, vec![id(&child)], 2);
        let store = Store::open(Some(temp.path())).expect("store");
        store.governance().append(&genesis, &[]).expect("genesis");

        let shuffled = [grandchild.clone(), genesis.clone(), child.clone()];
        merge(&store, &shuffled, &[id(&grandchild)]).expect("merge closure");
        merge(&store, &shuffled, &[id(&grandchild)]).expect("idempotent merge");

        assert_eq!(
            store.governance().frontier(account_id).expect("frontier"),
            vec![id(&grandchild)]
        );
        for operation in [genesis, child, grandchild] {
            assert_eq!(
                store
                    .governance()
                    .get(account_id, id(&operation))
                    .expect("stored operation"),
                Some(operation)
            );
        }
    }

    #[test]
    fn closure_merge_rejects_rollback_and_incomparable_state() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = root(PHRASE);
        let account_id = root.account_id();
        let genesis = operation(&root, 10, vec![], 0);
        let left = operation(&root, 11, vec![id(&genesis)], 1);
        let right = operation(&root, 12, vec![id(&genesis)], 1);
        let store = Store::open(Some(temp.path())).expect("store");
        store.governance().append(&genesis, &[]).expect("genesis");
        store
            .governance()
            .append(&left, &[id(&genesis)])
            .expect("left");

        assert!(matches!(
            merge(&store, std::slice::from_ref(&genesis), &[id(&genesis)]),
            Err(GovernanceStoreError::ClosureConflict(_))
        ));
        assert!(matches!(
            merge(&store, &[genesis, right.clone()], &[id(&right)]),
            Err(GovernanceStoreError::ClosureConflict(_))
        ));
        assert_eq!(
            store.governance().frontier(account_id).expect("frontier"),
            vec![id(&left)]
        );
    }

    #[test]
    fn closure_merge_rejects_duplicates_and_mixed_accounts() {
        let temp = tempfile::tempdir().expect("tempdir");
        let first = operation(&root(PHRASE), 20, vec![], 0);
        let second = operation(&root(OTHER_PHRASE), 21, vec![], 0);
        let store = Store::open(Some(temp.path())).expect("store");

        assert!(matches!(
            merge(&store, &[first.clone(), first.clone()], &[id(&first)]),
            Err(GovernanceStoreError::DuplicateOperation)
        ));
        assert!(matches!(
            merge(&store, &[first, second], &[]),
            Err(GovernanceStoreError::InvalidOperation)
        ));
    }

    #[test]
    fn closure_merge_rejects_room_freeze_without_mutation() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = root(PHRASE);
        let account_id = root.account_id();
        let blocked = root
            .revoke_device_with_lanes(
                DeviceId::from_bytes([31; 32]),
                1,
                0,
                None,
                SparseMerkleRoot::from_bytes([32; 32]),
                Some(SparseMerkleRoot::from_bytes([33; 32])),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();

        assert!(matches!(
            merge(
                &Store::open(Some(temp.path())).unwrap(),
                std::slice::from_ref(&blocked),
                &[id(&blocked)]
            ),
            Err(GovernanceStoreError::RoomFreezePublicationUnavailable)
        ));
        let store = Store::open(Some(temp.path())).unwrap();
        assert!(store.governance().frontier(account_id).unwrap().is_empty());
        assert_eq!(
            store.governance().get(account_id, id(&blocked)).unwrap(),
            None
        );
    }
}
