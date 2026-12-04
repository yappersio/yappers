use std::collections::BTreeMap;

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    ids::{AccountId, GovernanceOpId},
    manifest::DeviceManifest,
};
use hub_viewbase::{GovernanceAuthoritySnapshot, validate_complete_governance};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{StoreError, schema};

use super::{
    GovernanceRepository, GovernanceStoreError, MAX_GOVERNANCE_BYTES_PER_ACCOUNT,
    MAX_GOVERNANCE_OPERATIONS, REFERENCED_VALUE, encode_frontier, encode_operation, operation_key,
    reject_unpublished_room_freeze, snapshot_in_read,
};

const PREPARED_DELTA_DIGEST_DOMAIN: &str = "hub.prepared-governance-delta.v1";
const PREPARED_FULL_CLOSURE_DIGEST_DOMAIN: &str = "hub.prepared-full-governance-closure.v1";
const TAG_ACCOUNT_ID: u8 = 1;
const TAG_KIND: u8 = 2;
const TAG_FRONTIER_GUARD: u8 = 3;
const TAG_PROPOSED_FRONTIER_COUNT: u8 = 4;
const TAG_PROPOSED_FRONTIER_ITEM: u8 = 5;
const TAG_OPERATION_ROWS_COUNT: u8 = 6;
const TAG_OPERATION_ROW: u8 = 7;
const TAG_REFERENCE_ROWS_COUNT: u8 = 8;
const TAG_REFERENCE_ROW: u8 = 9;
const TAG_OPERATIONS_COUNT: u8 = 10;
const TAG_OPERATION_ID: u8 = 11;
const TAG_OPERATION_BYTES: u8 = 12;
const TAG_DERIVED_OPERATION_COUNT: u8 = 13;
const TAG_DERIVED_ENCODED_BYTES: u8 = 14;
const TAG_VALIDATED_MANIFEST: u8 = 15;
const TAG_OUTCOME: u8 = 16;
const TAG_GUARD_KEY: u8 = 17;
const TAG_GUARD_EXPECTED: u8 = 18;
const TAG_GUARD_PROPOSED: u8 = 19;
const TAG_PRUNE_COUNT: u8 = 20;
const TAG_PRUNE_ITEM: u8 = 21;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedGovernanceOperation {
    operation_id: GovernanceOpId,
    encoded_bytes: Vec<u8>,
}

impl PreparedGovernanceOperation {
    #[must_use]
    pub const fn operation_id(&self) -> GovernanceOpId {
        self.operation_id
    }

    #[must_use]
    pub fn encoded_bytes(&self) -> &[u8] {
        &self.encoded_bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RawGuard {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreparedKind {
    Append,
    FullClosure,
    EmptyAccountInstall,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedGovernanceDeltaSeal;

/// A fully validated governance mutation whose write-side work is limited to raw CAS checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedGovernanceDelta {
    account_id: AccountId,
    kind: PreparedKind,
    frontier: RawGuard,
    proposed_frontier: Vec<GovernanceOpId>,
    operations: Vec<PreparedGovernanceOperation>,
    operation_rows: Vec<RawGuard>,
    reference_rows: Vec<RawGuard>,
    derived_operation_count: usize,
    derived_encoded_bytes: usize,
    validated_authority: GovernanceAuthoritySnapshot,
    outcome: GovernanceDeltaApplyOutcome,
    /// MAJOR 4: the operations below the resulting closure's prunable base, read from the
    /// reduction this preparation already did, so applying it never validates the account's
    /// whole governance again.
    prune: Vec<GovernanceOpId>,
    digest: [u8; 32],
    _seal: PreparedGovernanceDeltaSeal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PreparedGovernanceUsage {
    operation_count: usize,
    encoded_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedFullClosureSeal;

/// Sealed full-closure mutation prepared entirely from one read transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedFullClosure {
    delta: PreparedGovernanceDelta,
    expected_usage: PreparedGovernanceUsage,
    proposed_usage: PreparedGovernanceUsage,
    digest: [u8; 32],
    _seal: PreparedFullClosureSeal,
}

impl PreparedFullClosure {
    pub(crate) fn authority(&self) -> &GovernanceAuthoritySnapshot {
        &self.delta.validated_authority
    }

    pub(crate) const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
}

struct AppliedGovernanceAuthoritySeal;

/// Proof that exact prepared governance authority was checked and applied in this write.
pub(crate) struct AppliedGovernanceAuthority<'prepared, 'write> {
    write: &'write WriteTransaction,
    authority: &'prepared GovernanceAuthoritySnapshot,
    outcome: GovernanceDeltaApplyOutcome,
    _seal: AppliedGovernanceAuthoritySeal,
}

impl<'prepared, 'write> AppliedGovernanceAuthority<'prepared, 'write> {
    pub(crate) const fn write(&self) -> &'write WriteTransaction {
        self.write
    }

    pub(crate) const fn authority(&self) -> &'prepared GovernanceAuthoritySnapshot {
        self.authority
    }

    pub(crate) const fn outcome(&self) -> GovernanceDeltaApplyOutcome {
        self.outcome
    }
}

impl PreparedGovernanceDelta {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn proposed_frontier(&self) -> &[GovernanceOpId] {
        &self.proposed_frontier
    }

    #[must_use]
    pub fn validated_authority(&self) -> &GovernanceAuthoritySnapshot {
        &self.validated_authority
    }

    #[must_use]
    pub fn validated_manifest(&self) -> &DeviceManifest {
        self.validated_authority.manifest()
    }

    #[must_use]
    pub fn operations(&self) -> &[PreparedGovernanceOperation] {
        &self.operations
    }

    #[must_use]
    pub const fn derived_operation_count(&self) -> usize {
        self.derived_operation_count
    }

    #[must_use]
    pub const fn derived_encoded_bytes(&self) -> usize {
        self.derived_encoded_bytes
    }

    #[must_use]
    pub const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GovernanceDeltaApplyOutcome {
    Applied,
    AlreadyCurrent,
}

impl GovernanceRepository<'_> {
    pub fn prepare_append(
        &self,
        envelope: &GovernanceEnvelope,
        expected_frontier: &[GovernanceOpId],
    ) -> Result<PreparedGovernanceDelta, GovernanceDeltaPrepareError> {
        let account_id = envelope.unsigned.id_body.account_id;
        let read = self.store.database().begin_read()?;
        let snapshot = snapshot_in_read(&read, account_id).map_err(map_prepare_store_error)?;
        if snapshot.frontier != expected_frontier {
            return Err(GovernanceDeltaPrepareError::CurrentConflict);
        }
        prepare_in_read(
            &read,
            account_id,
            PreparedKind::Append,
            std::slice::from_ref(envelope),
            None,
            &snapshot.frontier,
            &snapshot.operations,
        )
    }

    pub fn prepare_full_closure(
        &self,
        operations: &[GovernanceEnvelope],
        expected_final_frontier: &[GovernanceOpId],
    ) -> Result<PreparedGovernanceDelta, GovernanceDeltaPrepareError> {
        let read = self.store.database().begin_read()?;
        let prepared = prepare_full_closure_in_read(&read, operations, expected_final_frontier)?;
        Ok(prepared.delta)
    }

    pub fn prepare_install_closure(
        &self,
        operations: &[GovernanceEnvelope],
        expected_final_frontier: &[GovernanceOpId],
    ) -> Result<PreparedGovernanceDelta, GovernanceDeltaPrepareError> {
        let account_id = closure_account_id(operations)?;
        let read = self.store.database().begin_read()?;
        let snapshot = snapshot_in_read(&read, account_id).map_err(map_prepare_store_error)?;
        if !snapshot.frontier.is_empty() || !snapshot.operations.is_empty() {
            return Err(GovernanceDeltaPrepareError::CurrentConflict);
        }
        prepare_in_read(
            &read,
            account_id,
            PreparedKind::EmptyAccountInstall,
            operations,
            Some(expected_final_frontier),
            &snapshot.frontier,
            &snapshot.operations,
        )
    }

    pub fn apply_prepared(
        &self,
        prepared: &PreparedGovernanceDelta,
    ) -> Result<GovernanceDeltaApplyOutcome, GovernanceDeltaApplyError> {
        verify_prepared(prepared)?;
        let write = crate::durable_write(&self.store.database())?;
        #[cfg(test)]
        let _writer_activity = crate::peer_governance::begin_prepared_writer_activity();
        let outcome = apply_prepared_in_write(&write, prepared)?;
        write.commit()?;
        Ok(outcome)
    }
}

fn closure_account_id(
    operations: &[GovernanceEnvelope],
) -> Result<AccountId, GovernanceDeltaPrepareError> {
    operations
        .first()
        .map(|operation| operation.unsigned.id_body.account_id)
        .ok_or(GovernanceDeltaPrepareError::InvalidClosure)
}

pub(crate) fn prepare_full_closure_in_read(
    read: &redb::ReadTransaction,
    operations: &[GovernanceEnvelope],
    expected_frontier: &[GovernanceOpId],
) -> Result<PreparedFullClosure, GovernanceDeltaPrepareError> {
    let account_id = closure_account_id(operations)?;
    let snapshot = snapshot_in_read(read, account_id).map_err(map_prepare_store_error)?;
    let delta = prepare_in_read(
        read,
        account_id,
        PreparedKind::FullClosure,
        operations,
        Some(expected_frontier),
        &snapshot.frontier,
        &snapshot.operations,
    )?;
    let expected_usage = expected_usage(&delta.operation_rows)?;
    let proposed_usage = proposed_usage(&delta.operation_rows)?;
    if expected_usage.operation_count != snapshot.operations.len()
        || proposed_usage.operation_count != delta.derived_operation_count
        || proposed_usage.encoded_bytes != delta.derived_encoded_bytes
    {
        return Err(GovernanceDeltaPrepareError::Corrupt);
    }
    let mut prepared = PreparedFullClosure {
        delta,
        expected_usage,
        proposed_usage,
        digest: [0; 32],
        _seal: PreparedFullClosureSeal,
    };
    prepared.digest = prepared_full_closure_digest(&prepared)
        .map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
    Ok(prepared)
}

fn prepare_in_read(
    read: &redb::ReadTransaction,
    account_id: AccountId,
    kind: PreparedKind,
    incoming: &[GovernanceEnvelope],
    expected_final_frontier: Option<&[GovernanceOpId]>,
    current_frontier: &[GovernanceOpId],
    current: &[GovernanceEnvelope],
) -> Result<PreparedGovernanceDelta, GovernanceDeltaPrepareError> {
    if incoming.is_empty() || incoming.len() > MAX_GOVERNANCE_OPERATIONS {
        return Err(GovernanceDeltaPrepareError::InvalidClosure);
    }

    let mut incoming_by_id = BTreeMap::new();
    for operation in incoming {
        operation
            .validate_integrity()
            .map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
        if operation.unsigned.id_body.account_id != account_id {
            return Err(GovernanceDeltaPrepareError::InvalidClosure);
        }
        hub_crypto::verify_governance_operation_crypto(account_id, operation)
            .map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
        reject_unpublished_room_freeze(operation).map_err(map_prepare_store_error)?;
        if incoming_by_id
            .insert(operation.unsigned.governance_op_id, operation)
            .is_some()
        {
            return Err(GovernanceDeltaPrepareError::InvalidClosure);
        }
    }
    if matches!(kind, PreparedKind::Append) {
        let operation_id = incoming[0].unsigned.governance_op_id;
        if current
            .iter()
            .any(|operation| operation.unsigned.governance_op_id == operation_id)
        {
            return Err(GovernanceDeltaPrepareError::CurrentConflict);
        }
    }

    let mut all_by_id = current
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation.clone()))
        .collect::<BTreeMap<_, _>>();
    let omitted = all_by_id
        .keys()
        .filter(|operation_id| !incoming_by_id.contains_key(operation_id))
        .copied()
        .collect::<Vec<_>>();
    for operation in incoming_by_id.values() {
        match all_by_id.get(&operation.unsigned.governance_op_id) {
            // Finding #5: a re-signed copy (same body, same signer) of a stored operation is the
            // same operation, and the stored copy stays. Another body under one id conflicts.
            Some(existing) if hub_viewbase::same_governance_operation(existing, operation) => {}
            Some(_) => return Err(GovernanceDeltaPrepareError::CurrentConflict),
            None => {
                all_by_id.insert(operation.unsigned.governance_op_id, (*operation).clone());
            }
        }
    }
    let all = all_by_id.values().cloned().collect::<Vec<_>>();
    let complete = validate_complete_governance(account_id, &all)
        .map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
    if !complete.reduction().rejected.is_empty() {
        return Err(GovernanceDeltaPrepareError::InvalidClosure);
    }
    // A full closure may omit only stored operations below the union's base checkpoint: it was
    // pruned there, and this store prunes there when it applies.
    if matches!(
        kind,
        PreparedKind::FullClosure | PreparedKind::EmptyAccountInstall
    ) && !omitted.is_empty()
    {
        let above = complete
            .reduction()
            .base_checkpoint
            .map(|base| super::descendants_and_self(&all, base))
            .ok_or(GovernanceDeltaPrepareError::CurrentConflict)?;
        if omitted.iter().any(|id| above.contains(id)) {
            return Err(GovernanceDeltaPrepareError::CurrentConflict);
        }
    }
    let prune = complete
        .reduction()
        .prunable_base
        .map(|base| {
            let above = super::descendants_and_self(&all, base);
            all.iter()
                .map(|operation| operation.unsigned.governance_op_id)
                .filter(|id| !above.contains(id))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let authority = complete
        .authority_snapshot()
        .map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
    let proposed_frontier_ids = authority.governance_heads().to_vec();
    if expected_final_frontier.is_some_and(|expected| expected != proposed_frontier_ids.as_slice())
    {
        return Err(GovernanceDeltaPrepareError::CurrentConflict);
    }

    let operations_table = read.open_table(schema::GOVERNANCE)?;
    let referenced_table = read.open_table(schema::GOVERNANCE_REFERENCED)?;
    let frontiers_table = read.open_table(schema::GOVERNANCE_FRONTIER)?;
    let frontier_key = account_id.as_bytes().to_vec();
    let expected_frontier = frontiers_table
        .get(frontier_key.as_slice())?
        .map(|value| value.value().to_vec());
    let decoded_expected = expected_frontier
        .as_deref()
        .map(super::decode_frontier)
        .transpose()
        .map_err(map_prepare_store_error)?
        .unwrap_or_default();
    if decoded_expected != current_frontier {
        return Err(GovernanceDeltaPrepareError::Corrupt);
    }
    if matches!(kind, PreparedKind::EmptyAccountInstall) && expected_frontier.is_some() {
        return Err(GovernanceDeltaPrepareError::CurrentConflict);
    }

    let proposed_frontier =
        encode_frontier(&proposed_frontier_ids).map_err(map_prepare_store_error)?;
    let mut operation_rows = Vec::with_capacity(incoming_by_id.len());
    let mut operations = Vec::new();
    let mut reference_rows = BTreeMap::new();
    let mut derived_encoded_bytes = 0_usize;
    for operation in all_by_id.values() {
        let operation_id = operation.unsigned.governance_op_id;
        let canonical = encode_canonical_body(operation)
            .map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
        let encoded = encode_operation(&canonical).map_err(map_prepare_store_error)?;
        derived_encoded_bytes = derived_encoded_bytes
            .checked_add(encoded.len())
            .filter(|bytes| *bytes <= MAX_GOVERNANCE_BYTES_PER_ACCOUNT)
            .ok_or(GovernanceDeltaPrepareError::QuotaExceeded)?;
        let key = operation_key(account_id, operation_id);
        let expected = operations_table
            .get(key.as_slice())?
            .map(|value| value.value().to_vec());
        if let Some(existing) = &expected
            && existing != &encoded
        {
            return Err(GovernanceDeltaPrepareError::CurrentConflict);
        }
        if incoming_by_id.contains_key(&operation_id) {
            operation_rows.push(RawGuard {
                key: key.clone(),
                expected: expected.clone(),
                proposed: Some(encoded.clone()),
            });
            if expected.is_none() {
                operations.push(PreparedGovernanceOperation {
                    operation_id,
                    encoded_bytes: encoded,
                });
            }
        } else if expected.is_none() {
            return Err(GovernanceDeltaPrepareError::Corrupt);
        } else if matches!(
            kind,
            PreparedKind::FullClosure | PreparedKind::EmptyAccountInstall
        ) {
            // A stored operation below the base the closure omits: kept as it is, then pruned.
            operation_rows.push(RawGuard {
                key: key.clone(),
                expected: expected.clone(),
                proposed: expected.clone(),
            });
        }
        for parent in operation.unsigned.id_body.parents.as_slice() {
            // A base checkpoint's covered parents are not stored: nothing to mark.
            if !all_by_id.contains_key(parent) {
                continue;
            }
            let parent_key = operation_key(account_id, *parent);
            let expected = referenced_table
                .get(parent_key.as_slice())?
                .map(|value| value.value().to_vec());
            if expected
                .as_deref()
                .is_some_and(|value| value != REFERENCED_VALUE)
            {
                return Err(GovernanceDeltaPrepareError::Corrupt);
            }
            reference_rows.insert(
                parent_key.clone(),
                RawGuard {
                    key: parent_key,
                    expected,
                    proposed: Some(REFERENCED_VALUE.to_vec()),
                },
            );
        }
    }
    if all_by_id.len() > MAX_GOVERNANCE_OPERATIONS {
        return Err(GovernanceDeltaPrepareError::QuotaExceeded);
    }
    operations.sort_by_key(PreparedGovernanceOperation::operation_id);
    operation_rows.sort_by(|left, right| left.key.cmp(&right.key));
    let reference_rows = reference_rows.into_values().collect::<Vec<_>>();
    let outcome = if operations.is_empty()
        && expected_frontier.as_deref() == Some(proposed_frontier.as_slice())
        && reference_rows
            .iter()
            .all(|guard| guard.expected == guard.proposed)
    {
        GovernanceDeltaApplyOutcome::AlreadyCurrent
    } else {
        GovernanceDeltaApplyOutcome::Applied
    };
    let mut prepared = PreparedGovernanceDelta {
        account_id,
        kind,
        frontier: RawGuard {
            key: frontier_key,
            expected: expected_frontier,
            proposed: Some(proposed_frontier),
        },
        proposed_frontier: proposed_frontier_ids,
        operations,
        operation_rows,
        reference_rows,
        derived_operation_count: all_by_id.len(),
        derived_encoded_bytes,
        validated_authority: authority,
        outcome,
        prune,
        digest: [0; 32],
        _seal: PreparedGovernanceDeltaSeal,
    };
    prepared.digest =
        prepared_digest(&prepared).map_err(|_| GovernanceDeltaPrepareError::InvalidClosure)?;
    Ok(prepared)
}

pub(crate) fn apply_prepared_full_closure_in_write<'prepared, 'write>(
    write: &'write WriteTransaction,
    prepared: &'prepared PreparedFullClosure,
) -> Result<AppliedGovernanceAuthority<'prepared, 'write>, GovernanceDeltaApplyError> {
    #[cfg(test)]
    let _writer_activity = crate::peer_governance::begin_prepared_writer_activity();
    verify_prepared_full_closure(prepared)?;
    let outcome = apply_prepared_in_write(write, &prepared.delta)?;
    Ok(AppliedGovernanceAuthority {
        write,
        authority: &prepared.delta.validated_authority,
        outcome,
        _seal: AppliedGovernanceAuthoritySeal,
    })
}

fn apply_prepared_in_write(
    write: &WriteTransaction,
    prepared: &PreparedGovernanceDelta,
) -> Result<GovernanceDeltaApplyOutcome, GovernanceDeltaApplyError> {
    verify_prepared(prepared)?;
    check_raw_guard(write, schema::GOVERNANCE_FRONTIER, &prepared.frontier)?;
    check_raw_guards(write, schema::GOVERNANCE, &prepared.operation_rows)?;
    check_raw_guards(
        write,
        schema::GOVERNANCE_REFERENCED,
        &prepared.reference_rows,
    )?;
    if prepared.outcome == GovernanceDeltaApplyOutcome::AlreadyCurrent {
        return Ok(GovernanceDeltaApplyOutcome::AlreadyCurrent);
    }
    apply_raw_guards(write, schema::GOVERNANCE, &prepared.operation_rows)?;
    apply_raw_guards(
        write,
        schema::GOVERNANCE_REFERENCED,
        &prepared.reference_rows,
    )?;
    apply_raw_guard(write, schema::GOVERNANCE_FRONTIER, &prepared.frontier)?;
    crate::account_evidence::touch_account_in_write(write, prepared.account_id)
        .map_err(GovernanceDeltaApplyError::Store)?;
    super::prune_operations_in_write(write, prepared.account_id, &prepared.prune).map_err(
        |error| match error {
            GovernanceStoreError::Store(error) => GovernanceDeltaApplyError::Store(error),
            _ => GovernanceDeltaApplyError::InvalidPrepared,
        },
    )?;
    Ok(GovernanceDeltaApplyOutcome::Applied)
}

fn verify_prepared_full_closure(
    prepared: &PreparedFullClosure,
) -> Result<(), GovernanceDeltaApplyError> {
    verify_prepared(&prepared.delta)?;
    if prepared.delta.kind != PreparedKind::FullClosure
        || prepared_full_closure_digest(prepared)
            .map_err(|_| GovernanceDeltaApplyError::InvalidPrepared)?
            != prepared.digest
        || expected_usage(&prepared.delta.operation_rows)
            .map_err(|_| GovernanceDeltaApplyError::InvalidPrepared)?
            != prepared.expected_usage
        || proposed_usage(&prepared.delta.operation_rows)
            .map_err(|_| GovernanceDeltaApplyError::InvalidPrepared)?
            != prepared.proposed_usage
        || prepared.proposed_usage.operation_count != prepared.delta.derived_operation_count
        || prepared.proposed_usage.encoded_bytes != prepared.delta.derived_encoded_bytes
    {
        return Err(GovernanceDeltaApplyError::InvalidPrepared);
    }
    Ok(())
}

fn verify_prepared(prepared: &PreparedGovernanceDelta) -> Result<(), GovernanceDeltaApplyError> {
    if prepared_digest(prepared).map_err(|_| GovernanceDeltaApplyError::InvalidPrepared)?
        != prepared.digest
        || prepared.frontier.key != prepared.account_id.as_bytes()
        || prepared.frontier.proposed.is_none()
        || prepared.validated_authority.governance_heads() != prepared.proposed_frontier.as_slice()
        || prepared.validated_authority.account_id() != prepared.account_id
        || prepared.derived_operation_count == 0
        || prepared.derived_operation_count > MAX_GOVERNANCE_OPERATIONS
        || prepared.derived_encoded_bytes > MAX_GOVERNANCE_BYTES_PER_ACCOUNT
        || !prepared
            .operations
            .windows(2)
            .all(|pair| pair[0].operation_id < pair[1].operation_id)
        || prepared
            .operation_rows
            .iter()
            .any(|guard| guard.proposed.is_none())
    {
        return Err(GovernanceDeltaApplyError::InvalidPrepared);
    }
    Ok(())
}

fn expected_usage(
    operation_rows: &[RawGuard],
) -> Result<PreparedGovernanceUsage, GovernanceDeltaPrepareError> {
    usage_from_rows(operation_rows, |guard| guard.expected.as_deref())
}

fn proposed_usage(
    operation_rows: &[RawGuard],
) -> Result<PreparedGovernanceUsage, GovernanceDeltaPrepareError> {
    usage_from_rows(operation_rows, |guard| guard.proposed.as_deref())
}

fn usage_from_rows<'guard>(
    operation_rows: &'guard [RawGuard],
    value: impl Fn(&'guard RawGuard) -> Option<&'guard [u8]>,
) -> Result<PreparedGovernanceUsage, GovernanceDeltaPrepareError> {
    let mut usage = PreparedGovernanceUsage {
        operation_count: 0,
        encoded_bytes: 0,
    };
    for guard in operation_rows {
        let Some(value) = value(guard) else {
            continue;
        };
        usage.operation_count = usage
            .operation_count
            .checked_add(1)
            .filter(|count| *count <= MAX_GOVERNANCE_OPERATIONS)
            .ok_or(GovernanceDeltaPrepareError::QuotaExceeded)?;
        usage.encoded_bytes = usage
            .encoded_bytes
            .checked_add(value.len())
            .filter(|bytes| *bytes <= MAX_GOVERNANCE_BYTES_PER_ACCOUNT)
            .ok_or(GovernanceDeltaPrepareError::QuotaExceeded)?;
    }
    Ok(usage)
}

fn check_raw_guards(
    write: &WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guards: &[RawGuard],
) -> Result<(), GovernanceDeltaApplyError> {
    for guard in guards {
        check_raw_guard(write, table, guard)?;
    }
    Ok(())
}

fn check_raw_guard(
    write: &WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &RawGuard,
) -> Result<(), GovernanceDeltaApplyError> {
    let table = write.open_table(table)?;
    #[cfg(test)]
    crate::peer_governance::record_prepared_writer_point_read();
    let current = table
        .get(guard.key.as_slice())?
        .map(|value| value.value().to_vec());
    if current != guard.expected {
        return Err(GovernanceDeltaApplyError::CasChanged);
    }
    Ok(())
}

fn apply_raw_guards(
    write: &WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guards: &[RawGuard],
) -> Result<(), GovernanceDeltaApplyError> {
    for guard in guards {
        if guard.expected != guard.proposed {
            apply_raw_guard(write, table, guard)?;
        }
    }
    Ok(())
}

fn apply_raw_guard(
    write: &WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &RawGuard,
) -> Result<(), GovernanceDeltaApplyError> {
    let value = guard
        .proposed
        .as_deref()
        .ok_or(GovernanceDeltaApplyError::InvalidPrepared)?;
    write
        .open_table(table)?
        .insert(guard.key.as_slice(), value)?;
    Ok(())
}

fn prepared_digest(prepared: &PreparedGovernanceDelta) -> Result<[u8; 32], ()> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_DELTA_DIGEST_DOMAIN);
    digest_field(&mut hasher, TAG_ACCOUNT_ID, prepared.account_id.as_bytes())?;
    digest_field(
        &mut hasher,
        TAG_KIND,
        &[match prepared.kind {
            PreparedKind::Append => 0,
            PreparedKind::FullClosure => 1,
            PreparedKind::EmptyAccountInstall => 2,
        }],
    )?;
    digest_field(
        &mut hasher,
        TAG_FRONTIER_GUARD,
        &raw_guard_bytes(&prepared.frontier)?,
    )?;
    digest_count(
        &mut hasher,
        TAG_PROPOSED_FRONTIER_COUNT,
        prepared.proposed_frontier.len(),
    )?;
    for operation_id in &prepared.proposed_frontier {
        digest_field(
            &mut hasher,
            TAG_PROPOSED_FRONTIER_ITEM,
            operation_id.as_bytes(),
        )?;
    }
    digest_count(
        &mut hasher,
        TAG_OPERATION_ROWS_COUNT,
        prepared.operation_rows.len(),
    )?;
    for guard in &prepared.operation_rows {
        digest_field(&mut hasher, TAG_OPERATION_ROW, &raw_guard_bytes(guard)?)?;
    }
    digest_count(
        &mut hasher,
        TAG_REFERENCE_ROWS_COUNT,
        prepared.reference_rows.len(),
    )?;
    for guard in &prepared.reference_rows {
        digest_field(&mut hasher, TAG_REFERENCE_ROW, &raw_guard_bytes(guard)?)?;
    }
    digest_count(&mut hasher, TAG_OPERATIONS_COUNT, prepared.operations.len())?;
    for operation in &prepared.operations {
        digest_field(
            &mut hasher,
            TAG_OPERATION_ID,
            operation.operation_id.as_bytes(),
        )?;
        digest_field(&mut hasher, TAG_OPERATION_BYTES, &operation.encoded_bytes)?;
    }
    digest_field(
        &mut hasher,
        TAG_DERIVED_OPERATION_COUNT,
        &u64::try_from(prepared.derived_operation_count)
            .map_err(|_| ())?
            .to_le_bytes(),
    )?;
    digest_field(
        &mut hasher,
        TAG_DERIVED_ENCODED_BYTES,
        &u64::try_from(prepared.derived_encoded_bytes)
            .map_err(|_| ())?
            .to_le_bytes(),
    )?;
    digest_field(
        &mut hasher,
        TAG_VALIDATED_MANIFEST,
        &encode_canonical_body(prepared.validated_authority.manifest()).map_err(|_| ())?,
    )?;
    digest_field(
        &mut hasher,
        TAG_OUTCOME,
        &[match prepared.outcome {
            GovernanceDeltaApplyOutcome::Applied => 0,
            GovernanceDeltaApplyOutcome::AlreadyCurrent => 1,
        }],
    )?;
    digest_count(&mut hasher, TAG_PRUNE_COUNT, prepared.prune.len())?;
    for operation_id in &prepared.prune {
        digest_field(&mut hasher, TAG_PRUNE_ITEM, operation_id.as_bytes())?;
    }
    Ok(*hasher.finalize().as_bytes())
}

fn prepared_full_closure_digest(prepared: &PreparedFullClosure) -> Result<[u8; 32], ()> {
    let mut hasher = blake3::Hasher::new_derive_key(PREPARED_FULL_CLOSURE_DIGEST_DOMAIN);
    hasher.update(prepared.delta.digest());
    for value in [
        prepared.expected_usage.operation_count,
        prepared.expected_usage.encoded_bytes,
        prepared.proposed_usage.operation_count,
        prepared.proposed_usage.encoded_bytes,
    ] {
        hasher.update(&u64::try_from(value).map_err(|_| ())?.to_le_bytes());
    }
    Ok(*hasher.finalize().as_bytes())
}

fn raw_guard_bytes(guard: &RawGuard) -> Result<Vec<u8>, ()> {
    let mut bytes = Vec::new();
    append_field(&mut bytes, TAG_GUARD_KEY, &guard.key)?;
    append_optional_field(&mut bytes, TAG_GUARD_EXPECTED, guard.expected.as_deref())?;
    append_optional_field(&mut bytes, TAG_GUARD_PROPOSED, guard.proposed.as_deref())?;
    Ok(bytes)
}

fn append_optional_field(output: &mut Vec<u8>, tag: u8, bytes: Option<&[u8]>) -> Result<(), ()> {
    let mut value = Vec::new();
    match bytes {
        Some(bytes) => {
            value.push(1);
            value.extend_from_slice(bytes);
        }
        None => value.push(0),
    }
    append_field(output, tag, &value)
}

fn digest_count(hasher: &mut blake3::Hasher, tag: u8, count: usize) -> Result<(), ()> {
    digest_field(
        hasher,
        tag,
        &u64::try_from(count).map_err(|_| ())?.to_le_bytes(),
    )
}

fn digest_field(hasher: &mut blake3::Hasher, tag: u8, bytes: &[u8]) -> Result<(), ()> {
    let mut field = Vec::new();
    append_field(&mut field, tag, bytes)?;
    hasher.update(&field);
    Ok(())
}

fn append_field(output: &mut Vec<u8>, tag: u8, bytes: &[u8]) -> Result<(), ()> {
    output.push(tag);
    output.extend_from_slice(&u64::try_from(bytes.len()).map_err(|_| ())?.to_le_bytes());
    output.extend_from_slice(bytes);
    Ok(())
}

fn map_prepare_store_error(error: GovernanceStoreError) -> GovernanceDeltaPrepareError {
    match error {
        GovernanceStoreError::Store(error) => GovernanceDeltaPrepareError::Store(error),
        GovernanceStoreError::OperationQuotaExceeded
        | GovernanceStoreError::EncodedByteQuotaExceeded => {
            GovernanceDeltaPrepareError::QuotaExceeded
        }
        GovernanceStoreError::Corrupt(_) => GovernanceDeltaPrepareError::Corrupt,
        _ => GovernanceDeltaPrepareError::InvalidClosure,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GovernanceDeltaPrepareError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("prepared governance closure is invalid")]
    InvalidClosure,
    #[error("prepared governance closure conflicts with current durable state")]
    CurrentConflict,
    #[error("prepared governance closure exceeds durable quota")]
    QuotaExceeded,
    #[error("durable governance state is corrupt during preparation")]
    Corrupt,
}

store_error_from_redb!(GovernanceDeltaPrepareError);

#[derive(Debug, thiserror::Error)]
pub enum GovernanceDeltaApplyError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("prepared governance delta is malformed or has a bad digest")]
    InvalidPrepared,
    #[error("governance state changed before prepared commit")]
    CasChanged,
    #[cfg(test)]
    #[error("injected governance write fault")]
    InjectedWriteFault,
}

store_error_from_redb!(GovernanceDeltaApplyError);

#[cfg(test)]
mod tests;
