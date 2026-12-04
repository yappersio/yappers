//! Current governance persistence, bounded graph indexes and prepared transactional commits.

mod value;
use value::{decode_operation, encode_operation};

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
/// bound: live -- concurrent heads; a merge retires them.
pub const MAX_GOVERNANCE_FRONTIER: usize = hub_core::limits::GOVERNANCE_HEADS_PARENTS;
/// The local account's own governance is never refused below the reachability ceiling every
/// reader shares ([`hub_core::limits::GOVERNANCE_OPERATIONS_CEILING`]): a store limit below what
/// readers accept would brick an account that only kept pairing devices.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_GOVERNANCE_OPERATIONS: usize = hub_core::limits::GOVERNANCE_OPERATIONS_CEILING;
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_GOVERNANCE_BYTES_PER_ACCOUNT: usize = hub_core::limits::GOVERNANCE_BYTES_CEILING;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_GOVERNANCE_PAGE_BYTES: usize = 16 * 1024 * 1024;
const REFERENCED_VALUE: &[u8] = &[0, 1];
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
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
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::GOVERNANCE)?;
        let key = operation_key(account_id, operation_id);
        let encoded = table
            .get(key.as_slice())?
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

        let read = self.store.database().begin_read()?;
        let operations = read.open_table(schema::GOVERNANCE)?;
        let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER)?;
        let referenced = read.open_table(schema::GOVERNANCE_REFERENCED)?;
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

        let read = self.store.database().begin_read()?;
        let operations = read.open_table(schema::GOVERNANCE)?;
        let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER)?;
        let actual_frontier = read_persisted_frontier(account_id, &frontiers)?;
        if actual_frontier != expected_frontier {
            return Err(GovernanceStoreError::FrontierConflict {
                expected: expected_frontier.to_vec(),
                actual: actual_frontier,
            });
        }

        let cursor_key = operation_key(account_id, after_operation_id);
        let cursor = operations
            .get(cursor_key.as_slice())?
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
        let read = self.store.database().begin_read()?;
        let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER)?;
        let operations = read.open_table(schema::GOVERNANCE)?;
        let referenced = read.open_table(schema::GOVERNANCE_REFERENCED)?;
        read_validated_frontier(account_id, &frontiers, &operations, &referenced)
    }

    /// Reads only the bounded persisted frontier row for optimistic change detection.
    ///
    /// This token does not validate the governance graph and must never grant authority.
    pub fn persisted_frontier_token(
        &self,
        account_id: AccountId,
    ) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
        let read = self.store.database().begin_read()?;
        let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER)?;
        read_persisted_frontier(account_id, &frontiers)
    }

    pub fn append(
        &self,
        envelope: &GovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
    ) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let resulting_frontier = append_in_write(&write, envelope, expected_frontier)?;
        write.commit()?;
        Ok(resulting_frontier)
    }

    pub fn merge_closure(
        &self,
        operations: &[GovernanceEnvelope],
        expected_final_frontier: &[GovernanceOpId],
    ) -> Result<(), GovernanceStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        merge_closure_in_write(&write, operations, expected_final_frontier)?;
        write.commit()?;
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
    let frontiers = write.open_table(schema::GOVERNANCE_FRONTIER)?;
    let current = frontiers
        .get(account_id.as_bytes().as_slice())?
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
    // MAJOR 4: the one reduction a device-signed append runs also finds what a checkpoint seen
    // lets this store prune, so the prune never validates the stored governance again.
    let mut prune = Vec::new();
    if matches!(
        envelope.signer,
        hub_core::governance::GovernanceSigner::Device { .. }
    ) {
        let snapshot = snapshot_in_write(write, account_id)?;
        let mut candidate = snapshot.operations;
        candidate.push(envelope.clone());
        let complete = validate_governance(account_id, &candidate)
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
        if body.action_kind == GovernanceActionKind::CHECKPOINT_SEEN {
            prune = below_prunable_base(&complete, &candidate);
        }
    }
    reject_unpublished_room_freeze(envelope)?;
    let operation_id = envelope.unsigned.governance_op_id;
    let canonical = encode_canonical_body(envelope)?;
    let encoded_operation = encode_operation(&canonical)?;
    let operation_storage_key = operation_key(account_id, operation_id);

    let mut operations = write.open_table(schema::GOVERNANCE)?;
    let mut frontiers = write.open_table(schema::GOVERNANCE_FRONTIER)?;
    let mut referenced = write.open_table(schema::GOVERNANCE_REFERENCED)?;
    let current_bytes = frontiers
        .get(account_id.as_bytes().as_slice())?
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
    if operations.get(operation_storage_key.as_slice())?.is_some() {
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
                .get(parent_key.as_slice())?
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
        referenced.insert(parent_key.as_slice(), REFERENCED_VALUE)?;
    }
    operations.insert(
        operation_storage_key.as_slice(),
        encoded_operation.as_slice(),
    )?;
    frontiers.insert(
        account_id.as_bytes().as_slice(),
        encoded_frontier.as_slice(),
    )?;
    drop((operations, frontiers, referenced));
    crate::account_evidence::touch_account_in_write(write, account_id)?;
    // Only a seen can make a base prunable on an append: a checkpoint appended here has nothing
    // stored above it yet, so no live device can have seen it.
    prune_operations_in_write(write, account_id, &prune)?;
    Ok(resulting_frontier)
}

/// The operations of `operations` below `complete`'s base checkpoint once every live device has
/// seen it (`GovernanceReduction::prunable_base`); `complete` is the reduction of exactly
/// `operations`. The checkpoint stands for them from then on, so the stored operations follow
/// the account's live devices, not its history. Nothing is pruned while an operation concurrent
/// with the newest checkpoint keeps it from closing everything below it (the next checkpoint
/// closes both), nor while an active or pending device has not stated it saw the checkpoint:
/// such a device may still carry an operation concurrent with it, whose parents this store must
/// keep to accept it.
pub(crate) fn below_prunable_base(
    complete: &hub_viewbase::CompleteGovernance,
    operations: &[GovernanceEnvelope],
) -> Vec<GovernanceOpId> {
    let reduction = complete.reduction();
    let Some(base) = reduction.prunable_base else {
        return Vec::new();
    };
    if !reduction.rejected.is_empty() {
        return Vec::new();
    }
    let above = descendants_and_self(operations, base);
    operations
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .filter(|id| !above.contains(id))
        .collect()
}

/// The reduction of a closure every operation of which must be accepted.
fn reduce_closure(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<hub_viewbase::CompleteGovernance, GovernanceStoreError> {
    let complete = validate_governance(account_id, operations)
        .map_err(|_| GovernanceStoreError::InvalidOperation)?;
    if !complete.reduction().rejected.is_empty()
        || complete.reduction().accepted.len() != operations.len()
    {
        return Err(GovernanceStoreError::InvalidOperation);
    }
    Ok(complete)
}

/// [`validate_complete_governance`], counted in tests: the cost test reads how many stored
/// operations the store's governance writes reduce.
fn validate_governance(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<hub_viewbase::CompleteGovernance, hub_viewbase::CompleteGovernanceError> {
    #[cfg(test)]
    REDUCED_OPERATIONS.with(|count| count.set(count.get() + operations.len() as u64));
    validate_complete_governance(account_id, operations)
}

#[cfg(test)]
thread_local! {
    /// Tests only: the operations the store's governance writes passed to a reduction.
    pub(crate) static REDUCED_OPERATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Deletes `below`, the operations under the account's prunable base a caller's own reduction
/// found, without validating the account's governance again.
pub(crate) fn prune_operations_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    below: &[GovernanceOpId],
) -> Result<usize, GovernanceStoreError> {
    if below.is_empty() {
        return Ok(0);
    }
    let mut operations = write.open_table(schema::GOVERNANCE)?;
    let mut referenced = write.open_table(schema::GOVERNANCE_REFERENCED)?;
    for id in below {
        let key = operation_key(account_id, *id);
        operations.remove(key.as_slice())?;
        referenced.remove(key.as_slice())?;
    }
    drop((operations, referenced));
    crate::account_evidence::touch_account_in_write(write, account_id)?;
    Ok(below.len())
}

/// `base` and every operation of `operations` that descends from it.
pub(crate) fn descendants_and_self(
    operations: &[GovernanceEnvelope],
    base: GovernanceOpId,
) -> std::collections::BTreeSet<GovernanceOpId> {
    let mut sorted = operations.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|operation| operation.unsigned.id_body.logical_height);
    let mut above = std::collections::BTreeSet::from([base]);
    for operation in sorted {
        if operation
            .unsigned
            .id_body
            .parents
            .as_slice()
            .iter()
            .any(|parent| above.contains(parent))
        {
            above.insert(operation.unsigned.governance_op_id);
        }
    }
    above
}

/// Whether `operation` may stand in a closure without its parents: a checkpoint, whose covered
/// operations a device pruned or never received.
fn is_rootless_checkpoint(
    operation: &GovernanceEnvelope,
    has: impl Fn(&GovernanceOpId) -> bool,
) -> bool {
    let body = &operation.unsigned.id_body;
    body.action_kind == GovernanceActionKind::CHECKPOINT
        && body.parents.as_slice().iter().all(|parent| !has(parent))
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
    // MAJOR 4: the incoming closure is reduced at most once, and its prune set reuses that
    // reduction instead of validating the stored governance again.
    let mut incoming_complete = None;
    if incoming.iter().any(|node| {
        matches!(
            node.signer,
            hub_core::governance::GovernanceSigner::Device { .. }
        )
    }) {
        incoming_complete = Some(reduce_closure(account_id, incoming)?);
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
    let mut roots = 0_usize;
    for (operation, _) in &ordered {
        let operation_id = operation.unsigned.governance_op_id;
        let parents = operation.unsigned.id_body.parents.as_slice();
        let required_height = if parents.is_empty() {
            0
        } else if is_rootless_checkpoint(operation, |parent| prepared.contains_key(parent)) {
            // The checkpoint a pruned closure starts from.
            roots += 1;
            if roots > 1 {
                return Err(GovernanceStoreError::InvalidOperation);
            }
            operation.unsigned.id_body.logical_height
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
    if roots > 0 && incoming_complete.is_none() {
        // A pruned closure is complete authority only through its checkpoint: check it as one.
        incoming_complete = Some(reduce_closure(account_id, incoming)?);
    }
    if frontier != expected_final_frontier {
        return Err(GovernanceStoreError::FrontierConflict {
            expected: expected_final_frontier.to_vec(),
            actual: frontier,
        });
    }
    let encoded_frontier = encode_frontier(expected_final_frontier)?;

    let mut operation_table = write.open_table(schema::GOVERNANCE)?;
    let mut frontier_table = write.open_table(schema::GOVERNANCE_FRONTIER)?;
    let mut referenced = write.open_table(schema::GOVERNANCE_REFERENCED)?;
    let current_frontier = read_persisted_frontier(account_id, &frontier_table)?;
    validate_frontier_graph(account_id, &current_frontier, &operation_table, &referenced)?;
    let mut changed = current_frontier != expected_final_frontier;
    // A durable operation the incoming closure omits must lie below the base checkpoint of the
    // union: the incoming closure was pruned there, and so will this store be.
    let mut omitted = Vec::new();

    let range_start = operation_key(account_id, GovernanceOpId::from_bytes([0; 32]));
    let range_end = operation_key(account_id, GovernanceOpId::from_bytes([0xff; 32]));
    for entry in operation_table.range(range_start.as_slice()..=range_end.as_slice())? {
        let (key, durable) = entry?;
        let operation_id = operation_id_from_key(key.value(), account_id)?;
        let Some((incoming_operation, incoming_encoded)) = prepared.get(&operation_id) else {
            omitted.push(decode_operation(durable.value(), account_id, operation_id)?);
            continue;
        };
        // Finding #5: a re-signed copy (same body, same signer) of a durable operation is the
        // same operation; the durable copy stays (the write below never replaces a row).
        if durable.value() != incoming_encoded.as_slice()
            && !hub_viewbase::same_governance_operation(
                &decode_operation(durable.value(), account_id, operation_id)?,
                incoming_operation,
            )
        {
            return Err(GovernanceStoreError::ClosureConflict(
                "incoming governance operation collides with durable bytes",
            ));
        }
    }

    // What this write prunes, from the one reduction of what the store holds after it: the
    // union when the incoming closure omits durable operations, else the incoming closure
    // itself (every durable operation is in it). Only a checkpoint or a seen, or a union over a
    // pruned closure, can move the prunable base.
    let prune = if !omitted.is_empty() {
        let mut union = omitted.clone();
        union.extend(incoming.iter().cloned());
        let complete = validate_governance(account_id, &union).ok();
        let base = complete
            .as_ref()
            .and_then(|complete| complete.reduction().base_checkpoint)
            .ok_or(GovernanceStoreError::ClosureConflict(
                "incoming governance closure omits a durable operation",
            ))?;
        let above = descendants_and_self(&union, base);
        if omitted
            .iter()
            .any(|operation| above.contains(&operation.unsigned.governance_op_id))
        {
            return Err(GovernanceStoreError::ClosureConflict(
                "incoming governance closure omits a durable operation",
            ));
        }
        complete
            .map(|complete| below_prunable_base(&complete, &union))
            .unwrap_or_default()
    } else if incoming.iter().any(|operation| {
        matches!(
            operation.unsigned.id_body.action_kind,
            GovernanceActionKind::CHECKPOINT | GovernanceActionKind::CHECKPOINT_SEEN
        )
    }) {
        // A closure that does not validate as complete governance on its own (it reaches
        // operations only this store holds) prunes nothing here; the next seen does.
        incoming_complete
            .map_or_else(|| reduce_closure(account_id, incoming).ok(), Some)
            .map(|complete| below_prunable_base(&complete, incoming))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    for (operation, encoded) in ordered {
        let operation_id = operation.unsigned.governance_op_id;
        for parent in operation.unsigned.id_body.parents.as_slice() {
            if !prepared.contains_key(parent)
                && operation_table
                    .get(operation_key(account_id, *parent).as_slice())?
                    .is_none()
            {
                continue;
            }
            let key = operation_key(account_id, *parent);
            if !is_referenced(&referenced, key.as_slice())? {
                referenced.insert(key.as_slice(), REFERENCED_VALUE)?;
            }
        }
        let key = operation_key(account_id, operation_id);
        if operation_table.get(key.as_slice())?.is_none() {
            operation_table.insert(key.as_slice(), encoded.as_slice())?;
            changed = true;
        }
    }
    frontier_table.insert(
        account_id.as_bytes().as_slice(),
        encoded_frontier.as_slice(),
    )?;
    drop((operation_table, frontier_table, referenced));
    if changed {
        crate::account_evidence::touch_account_in_write(write, account_id)?;
    }
    prune_operations_in_write(write, account_id, &prune)?;
    Ok(())
}

pub(crate) fn get_operation_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    operation_id: GovernanceOpId,
) -> Result<Option<GovernanceEnvelope>, GovernanceStoreError> {
    let table = read.open_table(schema::GOVERNANCE)?;
    let key = operation_key(account_id, operation_id);
    table
        .get(key.as_slice())?
        .map(|value| decode_operation(value.value(), account_id, operation_id))
        .transpose()
}

/// [`GovernanceRepository::persisted_frontier_token`] in `read`; never authority.
pub(crate) fn persisted_frontier_token_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
    let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER)?;
    read_persisted_frontier(account_id, &frontiers)
}

pub(crate) fn snapshot_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
) -> Result<GovernanceReadSnapshot, GovernanceStoreError> {
    let operations = read.open_table(schema::GOVERNANCE)?;
    let frontiers = read.open_table(schema::GOVERNANCE_FRONTIER)?;
    let referenced = read.open_table(schema::GOVERNANCE_REFERENCED)?;
    snapshot_from_tables(account_id, &operations, &frontiers, &referenced)
}

pub(crate) fn snapshot_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<GovernanceReadSnapshot, GovernanceStoreError> {
    let operations = write.open_table(schema::GOVERNANCE)?;
    let frontiers = write.open_table(schema::GOVERNANCE_FRONTIER)?;
    let referenced = write.open_table(schema::GOVERNANCE_REFERENCED)?;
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
    for entry in operations.range(start.as_slice()..=end.as_slice())? {
        let (key, value) = entry?;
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
        .get(account_id.as_bytes().as_slice())?
        .map(|value| decode_frontier(value.value()))
        .transpose()?
        .unwrap_or_default();
    Ok(frontier)
}

pub(crate) fn persisted_frontier_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
) -> Result<Vec<GovernanceOpId>, GovernanceStoreError> {
    let frontiers = write.open_table(schema::GOVERNANCE_FRONTIER)?;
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
    let range = operations.range(range_start.as_slice()..=range_end.as_slice())?;
    let mut page = Vec::with_capacity(max_records);
    let mut encoded_bytes = 0_usize;
    let mut has_more = false;

    for entry in range {
        let (key, value) = entry?;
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
            .get(key.as_slice())?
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
    let mut roots = 0_usize;
    let mut range_start = Vec::with_capacity(AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN);
    range_start.extend_from_slice(account_id.as_bytes());
    range_start.extend_from_slice(&[0; GovernanceOpId::BYTE_LEN]);
    let mut range_end = Vec::with_capacity(AccountId::BYTE_LEN + GovernanceOpId::BYTE_LEN);
    range_end.extend_from_slice(account_id.as_bytes());
    range_end.extend_from_slice(&[0xff; GovernanceOpId::BYTE_LEN]);
    for entry in operations.range(range_start.as_slice()..=range_end.as_slice())? {
        let (key, value) = entry?;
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
        let mut missing = 0_usize;
        for parent_id in operation.unsigned.id_body.parents.as_slice() {
            let parent_key = operation_key(account_id, *parent_id);
            if operations.get(parent_key.as_slice())?.is_none() {
                missing += 1;
            }
        }
        // Only the base checkpoint stands without its (pruned) parents, and only one does.
        if missing > 0 {
            if operation.unsigned.id_body.action_kind != GovernanceActionKind::CHECKPOINT
                || missing != operation.unsigned.id_body.parents.len()
                || roots > 0
            {
                return Err(GovernanceStoreError::Corrupt(
                    "governance operation references a missing parent",
                ));
            }
            roots += 1;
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
    for entry in referenced.range(range_start.as_slice()..=range_end.as_slice())? {
        let (key, marker) = entry?;
        let key = key.value();
        operation_id_from_key(key, account_id)?;
        if marker.value() != REFERENCED_VALUE {
            return Err(GovernanceStoreError::Corrupt(
                "governance referenced marker is invalid",
            ));
        }
        if operations.get(key)?.is_none() {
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
    match referenced.get(key)? {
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

store_error_from_redb!(GovernanceStoreError);

#[cfg(test)]
#[path = "governance/checkpoint_tests.rs"]
mod checkpoint_tests;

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
    use crate::Store;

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
        let write = store.database().begin_write()?;
        merge_closure_in_write(&write, operations, expected_frontier)?;
        write.commit()?;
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
                1,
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
