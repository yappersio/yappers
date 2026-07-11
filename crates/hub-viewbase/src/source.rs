use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    governance::SignedOpV1,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId, OperationId},
    manifest::DeviceManifestV1,
};
use hub_crypto::verify_device_operation;

use crate::{governance::DeviceGenerationState, manifest_catalog::ManifestCatalog};

pub const MAX_SOURCE_OPERATIONS: usize = 1_000_000;
pub const MAX_SOURCE_CANONICAL_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_SOURCE_TRAVERSAL_STEPS: usize = 10_000_000;

#[derive(Clone, Copy)]
pub(crate) struct SourceLimits {
    pub max_operations: usize,
    pub max_canonical_bytes: usize,
    pub max_traversal_steps: usize,
}

impl SourceLimits {
    const PRODUCTION: Self = Self {
        max_operations: MAX_SOURCE_OPERATIONS,
        max_canonical_bytes: MAX_SOURCE_CANONICAL_BYTES,
        max_traversal_steps: MAX_SOURCE_TRAVERSAL_STEPS,
    };
}

/// Read-only access to semantically verified historical manifests.
pub(crate) trait ManifestLookup {
    fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifestV1>;
}

impl ManifestLookup for ManifestCatalog {
    fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifestV1> {
        ManifestCatalog::manifest(self, manifest_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedSourceOperation {
    operation: SignedOpV1,
}

impl AcceptedSourceOperation {
    pub(crate) fn new(operation: SignedOpV1) -> Self {
        Self { operation }
    }

    #[must_use]
    pub fn operation(&self) -> &SignedOpV1 {
        &self.operation
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferedSourceOperation {
    pub operation_id: OperationId,
    pub reason: SourceBufferReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedSourceOperation {
    pub operation_id: OperationId,
    pub reason: SourceRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceReduction {
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance_manifest_id: Option<ManifestId>,
    accepted: Vec<AcceptedSourceOperation>,
    buffered: Vec<BufferedSourceOperation>,
    rejected: Vec<RejectedSourceOperation>,
}

impl SourceReduction {
    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    #[must_use]
    pub fn device_generation(&self) -> u32 {
        self.device_generation
    }

    #[must_use]
    pub fn governance_manifest_id(&self) -> Option<ManifestId> {
        self.governance_manifest_id
    }

    #[must_use]
    pub fn accepted(&self) -> &[AcceptedSourceOperation] {
        &self.accepted
    }

    #[must_use]
    pub fn buffered(&self) -> &[BufferedSourceOperation] {
        &self.buffered
    }

    #[must_use]
    pub fn rejected(&self) -> &[RejectedSourceOperation] {
        &self.rejected
    }

    #[cfg(test)]
    pub(crate) fn from_test_evidence(
        account_id: AccountId,
        device_id: DeviceId,
        governance_manifest_id: ManifestId,
        accepted: Vec<SignedOpV1>,
        buffered: usize,
    ) -> Self {
        Self {
            account_id,
            device_id,
            device_generation: 1,
            governance_manifest_id: Some(governance_manifest_id),
            accepted: accepted
                .into_iter()
                .map(AcceptedSourceOperation::new)
                .collect(),
            buffered: (0..buffered)
                .map(|index| BufferedSourceOperation {
                    operation_id: OperationId::from_bytes([index as u8; 32]),
                    reason: SourceBufferReason::MissingPredecessor {
                        predecessor: OperationId::from_bytes([0xff; 32]),
                    },
                })
                .collect(),
            rejected: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceBufferReason {
    MissingManifest { manifest_id: ManifestId },
    MissingPredecessor { predecessor: OperationId },
    PredecessorBuffered { predecessor: OperationId },
    MissingFrozenHead { frozen_head: OperationId },
    FrozenHeadBuffered { frozen_head: OperationId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceRejectionReason {
    WrongAccount,
    WrongDeviceSelector,
    InvalidOperation,
    InvalidManifest,
    ManifestOutsideGovernance,
    DeviceNotActiveInManifest,
    InvalidSignature,
    InvalidPredecessor {
        predecessor: OperationId,
    },
    PreviousSequenceMismatch {
        predecessor: OperationId,
        expected: u64,
        actual: u64,
    },
    Fork {
        divergence_seq: u64,
    },
    InvalidFreeze,
    InvalidFrozenHead {
        frozen_head: OperationId,
    },
    FreezeExcluded,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SourceReduceError {
    #[error("source input exceeds limit: {actual} > {limit}")]
    InputLimit { actual: usize, limit: usize },
    #[error("source input exceeds canonical byte limit: {actual} > {limit}")]
    InputBytesLimit { actual: usize, limit: usize },
    #[error("source input contains a body that cannot be canonically encoded")]
    InvalidCanonicalInput,
    #[error("source traversal work exceeds deterministic limit: {limit}")]
    TraversalWorkLimit { limit: usize },
    #[error("governance reduction belongs to another account")]
    GovernanceAccountMismatch,
    #[error("governance reduction has no matching device generation")]
    UnknownDeviceGeneration,
    #[error("complete governance has no current device manifest")]
    GovernanceManifestUnavailable,
}

#[derive(Clone)]
enum Status {
    Valid(Box<SignedOpV1>),
    Buffered(SourceBufferReason),
    Rejected(SourceRejectionReason),
}

pub fn reduce_source_generation(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance: &crate::governance::CompleteGovernance,
    operations: &[SignedOpV1],
    manifests: &ManifestCatalog,
) -> Result<SourceReduction, SourceReduceError> {
    let governance = governance.reduction();
    if governance.account_id != account_id {
        return Err(SourceReduceError::GovernanceAccountMismatch);
    }
    let governance_manifest_id = governance
        .manifest
        .as_ref()
        .map(|manifest| manifest.manifest_id)
        .map_err(|_| SourceReduceError::GovernanceManifestUnavailable)?;
    let generation = governance
        .devices
        .iter()
        .find(|device| device.device_id == device_id)
        .and_then(|device| {
            device
                .generations
                .iter()
                .find(|generation| generation.device_generation == device_generation)
        })
        .ok_or(SourceReduceError::UnknownDeviceGeneration)?;
    let accepted_governance: BTreeSet<_> = governance
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let mut reduction = reduce_source_generation_with_lookup(
        account_id,
        device_id,
        generation,
        operations,
        manifests,
        Some(&accepted_governance),
    )?;
    reduction.governance_manifest_id = Some(governance_manifest_id);
    Ok(reduction)
}

pub(crate) fn reduce_source_generation_with_lookup(
    account_id: AccountId,
    device_id: DeviceId,
    generation: &DeviceGenerationState,
    operations: &[SignedOpV1],
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&BTreeSet<GovernanceOpId>>,
) -> Result<SourceReduction, SourceReduceError> {
    reduce_source_generation_with_lookup_and_limits(
        account_id,
        device_id,
        generation,
        operations,
        manifests,
        accepted_governance,
        SourceLimits::PRODUCTION,
    )
}

pub(crate) fn reduce_source_generation_with_lookup_and_limits(
    account_id: AccountId,
    device_id: DeviceId,
    generation: &DeviceGenerationState,
    operations: &[SignedOpV1],
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&BTreeSet<GovernanceOpId>>,
    limits: SourceLimits,
) -> Result<SourceReduction, SourceReduceError> {
    enforce_input_limits_with_limits(
        operations,
        limits.max_operations,
        limits.max_canonical_bytes,
    )?;

    let mut statuses = validate_and_dedupe(
        account_id,
        device_id,
        generation.device_generation,
        operations,
        manifests,
        accepted_governance,
    );
    validate_links(&mut statuses);

    if generation.freezes.is_empty() {
        apply_unfrozen_fork_rule(&mut statuses);
    } else {
        apply_freezes(&mut statuses, generation, limits.max_traversal_steps)?;
    }

    Ok(collect_reduction(
        account_id,
        device_id,
        generation.device_generation,
        statuses,
    ))
}

pub(crate) fn enforce_input_limits_with_limits(
    operations: &[SignedOpV1],
    max_operations: usize,
    max_canonical_bytes: usize,
) -> Result<(), SourceReduceError> {
    if operations.len() > max_operations {
        return Err(SourceReduceError::InputLimit {
            actual: operations.len(),
            limit: max_operations,
        });
    }
    let mut canonical_bytes = 0_usize;
    for operation in operations {
        let encoded = encode_canonical_body(operation)
            .map_err(|_| SourceReduceError::InvalidCanonicalInput)?;
        canonical_bytes = canonical_bytes.checked_add(encoded.len()).ok_or(
            SourceReduceError::InputBytesLimit {
                actual: usize::MAX,
                limit: max_canonical_bytes,
            },
        )?;
        if canonical_bytes > max_canonical_bytes {
            return Err(SourceReduceError::InputBytesLimit {
                actual: canonical_bytes,
                limit: max_canonical_bytes,
            });
        }
    }
    Ok(())
}

fn validate_and_dedupe(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    operations: &[SignedOpV1],
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&BTreeSet<GovernanceOpId>>,
) -> BTreeMap<OperationId, Status> {
    let mut grouped: BTreeMap<OperationId, Vec<&SignedOpV1>> = BTreeMap::new();
    for operation in operations {
        grouped
            .entry(operation.unsigned.operation_id)
            .or_default()
            .push(operation);
    }

    grouped
        .into_iter()
        .map(|(operation_id, copies)| {
            let mut best_failure = None;
            for operation in copies {
                match validate_operation(
                    account_id,
                    device_id,
                    device_generation,
                    operation,
                    manifests,
                    accepted_governance,
                ) {
                    Ok(()) => return (operation_id, Status::Valid(Box::new(operation.clone()))),
                    Err(status) => {
                        if failure_rank(&status) < failure_rank_opt(best_failure.as_ref()) {
                            best_failure = Some(status);
                        }
                    }
                }
            }
            (
                operation_id,
                best_failure.expect("each operation id has at least one copy"),
            )
        })
        .collect()
}

fn failure_rank(status: &Status) -> u8 {
    match status {
        Status::Buffered(_) => 0,
        Status::Rejected(SourceRejectionReason::WrongAccount) => 1,
        Status::Rejected(SourceRejectionReason::WrongDeviceSelector) => 2,
        Status::Rejected(SourceRejectionReason::InvalidOperation) => 3,
        Status::Rejected(SourceRejectionReason::InvalidManifest) => 4,
        Status::Rejected(SourceRejectionReason::ManifestOutsideGovernance) => 5,
        Status::Rejected(SourceRejectionReason::DeviceNotActiveInManifest) => 6,
        Status::Rejected(_) => 7,
        Status::Valid(_) => 8,
    }
}

fn failure_rank_opt(status: Option<&Status>) -> u8 {
    status.map_or(u8::MAX, failure_rank)
}

fn validate_operation(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    operation: &SignedOpV1,
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&BTreeSet<GovernanceOpId>>,
) -> Result<(), Status> {
    let body = &operation.unsigned.id_body;
    if body.account_id != account_id {
        return Err(Status::Rejected(SourceRejectionReason::WrongAccount));
    }
    if body.author_device_id != device_id
        || body.author_device_generation != device_generation
        || device_generation == 0
    {
        return Err(Status::Rejected(SourceRejectionReason::WrongDeviceSelector));
    }
    if operation.validate_integrity().is_err() {
        return Err(Status::Rejected(SourceRejectionReason::InvalidOperation));
    }

    let Some(manifest) = manifests.manifest(body.author_manifest_id) else {
        return Err(Status::Buffered(SourceBufferReason::MissingManifest {
            manifest_id: body.author_manifest_id,
        }));
    };
    if manifest.manifest_id != body.author_manifest_id
        || manifest.id_body.account_id != account_id
        || manifest.validate_integrity().is_err()
    {
        return Err(Status::Rejected(SourceRejectionReason::InvalidManifest));
    }
    if accepted_governance.is_some_and(|accepted| {
        manifest
            .id_body
            .governance_heads
            .as_slice()
            .iter()
            .any(|head| !accepted.contains(head))
    }) {
        return Err(Status::Rejected(
            SourceRejectionReason::ManifestOutsideGovernance,
        ));
    }
    let Some(device) = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
    else {
        return Err(Status::Rejected(
            SourceRejectionReason::DeviceNotActiveInManifest,
        ));
    };
    verify_device_operation(device.signing_public_key, operation)
        .map_err(|_| Status::Rejected(SourceRejectionReason::InvalidSignature))
}

fn validate_links(statuses: &mut BTreeMap<OperationId, Status>) {
    let mut ordered: Vec<_> = statuses
        .iter()
        .filter_map(|(id, status)| match status {
            Status::Valid(operation) => Some((operation.unsigned.id_body.source_seq, *id)),
            _ => None,
        })
        .collect();
    ordered.sort_unstable();

    for (_, operation_id) in ordered {
        let Status::Valid(operation) = &statuses[&operation_id] else {
            continue;
        };
        let body = &operation.unsigned.id_body;
        let Some(predecessor) = body.previous_operation_id else {
            continue;
        };
        let expected = body.source_seq - 1;
        let status = match statuses.get(&predecessor) {
            None => Some(Status::Buffered(SourceBufferReason::MissingPredecessor {
                predecessor,
            })),
            Some(Status::Buffered(_)) => {
                Some(Status::Buffered(SourceBufferReason::PredecessorBuffered {
                    predecessor,
                }))
            }
            Some(Status::Rejected(_)) => Some(Status::Rejected(
                SourceRejectionReason::InvalidPredecessor { predecessor },
            )),
            Some(Status::Valid(previous)) if previous.unsigned.id_body.source_seq != expected => {
                Some(Status::Rejected(
                    SourceRejectionReason::PreviousSequenceMismatch {
                        predecessor,
                        expected,
                        actual: previous.unsigned.id_body.source_seq,
                    },
                ))
            }
            Some(Status::Valid(_)) => None,
        };
        if let Some(status) = status {
            statuses.insert(operation_id, status);
        }
    }
}

fn apply_unfrozen_fork_rule(statuses: &mut BTreeMap<OperationId, Status>) {
    let mut counts = BTreeMap::<u64, usize>::new();
    for status in statuses.values() {
        if let Status::Valid(operation) = status {
            *counts
                .entry(operation.unsigned.id_body.source_seq)
                .or_default() += 1;
        }
    }
    let divergence = counts
        .into_iter()
        .find_map(|(sequence, count)| (count > 1).then_some(sequence));
    if let Some(divergence_seq) = divergence {
        for status in statuses.values_mut() {
            if matches!(status, Status::Valid(operation) if operation.unsigned.id_body.source_seq >= divergence_seq)
            {
                *status = Status::Rejected(SourceRejectionReason::Fork { divergence_seq });
            }
        }
    }
}

fn apply_freezes(
    statuses: &mut BTreeMap<OperationId, Status>,
    generation: &DeviceGenerationState,
    max_traversal_steps: usize,
) -> Result<(), SourceReduceError> {
    let mut paths = Vec::new();
    let mut steps = 0_usize;
    let mut pending = None;
    let mut freezes: Vec<_> = generation.freezes.iter().collect();
    freezes.sort_by_key(|freeze| {
        (
            freeze.frozen_seq,
            freeze.frozen_head,
            freeze.governance_op_id,
        )
    });
    for freeze in freezes {
        match (freeze.frozen_seq, freeze.frozen_head) {
            (0, None) => paths.push(Vec::new()),
            (0, Some(_)) | (1.., None) => {
                reject_generation(statuses, SourceRejectionReason::InvalidFreeze);
                return Ok(());
            }
            (frozen_seq, Some(frozen_head)) => match statuses.get(&frozen_head) {
                None => {
                    pending.get_or_insert(SourceBufferReason::MissingFrozenHead { frozen_head });
                }
                Some(Status::Buffered(_)) => {
                    pending.get_or_insert(SourceBufferReason::FrozenHeadBuffered { frozen_head });
                }
                Some(Status::Rejected(_)) => {
                    reject_generation(
                        statuses,
                        SourceRejectionReason::InvalidFrozenHead { frozen_head },
                    );
                    return Ok(());
                }
                Some(Status::Valid(operation))
                    if operation.unsigned.id_body.source_seq != frozen_seq =>
                {
                    reject_generation(
                        statuses,
                        SourceRejectionReason::InvalidFrozenHead { frozen_head },
                    );
                    return Ok(());
                }
                Some(Status::Valid(_)) => {
                    paths.push(path_to_genesis(
                        statuses,
                        frozen_head,
                        &mut steps,
                        max_traversal_steps,
                    )?);
                }
            },
        }
    }

    if let Some(reason) = pending {
        buffer_valid_generation(statuses, reason);
        return Ok(());
    }

    let common = common_prefix(&paths);
    for (operation_id, status) in statuses.iter_mut() {
        if matches!(status, Status::Valid(_)) && !common.contains(operation_id) {
            *status = Status::Rejected(SourceRejectionReason::FreezeExcluded);
        }
    }
    Ok(())
}

fn path_to_genesis(
    statuses: &BTreeMap<OperationId, Status>,
    frozen_head: OperationId,
    steps: &mut usize,
    max_traversal_steps: usize,
) -> Result<Vec<OperationId>, SourceReduceError> {
    let mut reversed = Vec::new();
    let mut current = frozen_head;
    loop {
        *steps = steps
            .checked_add(1)
            .ok_or(SourceReduceError::TraversalWorkLimit {
                limit: max_traversal_steps,
            })?;
        if *steps > max_traversal_steps {
            return Err(SourceReduceError::TraversalWorkLimit {
                limit: max_traversal_steps,
            });
        }
        let Status::Valid(operation) = &statuses[&current] else {
            unreachable!("freeze path starts from a chain-valid operation");
        };
        reversed.push(current);
        match operation.unsigned.id_body.previous_operation_id {
            Some(previous) => current = previous,
            None => break,
        }
    }
    reversed.reverse();
    Ok(reversed)
}

fn common_prefix(paths: &[Vec<OperationId>]) -> BTreeSet<OperationId> {
    let common_len = (0..paths.iter().map(Vec::len).min().unwrap_or(0))
        .take_while(|index| {
            paths
                .windows(2)
                .all(|pair| pair[0][*index] == pair[1][*index])
        })
        .count();
    paths
        .first()
        .into_iter()
        .flat_map(|path| path[..common_len].iter().copied())
        .collect()
}

fn buffer_valid_generation(
    statuses: &mut BTreeMap<OperationId, Status>,
    reason: SourceBufferReason,
) {
    for status in statuses.values_mut() {
        if matches!(status, Status::Valid(_)) {
            *status = Status::Buffered(reason.clone());
        }
    }
}

fn reject_generation(statuses: &mut BTreeMap<OperationId, Status>, reason: SourceRejectionReason) {
    for status in statuses.values_mut() {
        if matches!(status, Status::Valid(_) | Status::Buffered(_)) {
            *status = Status::Rejected(reason.clone());
        }
    }
}

fn collect_reduction(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    statuses: BTreeMap<OperationId, Status>,
) -> SourceReduction {
    let mut accepted = Vec::new();
    let mut buffered = Vec::new();
    let mut rejected = Vec::new();
    for (operation_id, status) in statuses {
        match status {
            Status::Valid(operation) => accepted.push(AcceptedSourceOperation::new(*operation)),
            Status::Buffered(reason) => buffered.push(BufferedSourceOperation {
                operation_id,
                reason,
            }),
            Status::Rejected(reason) => rejected.push(RejectedSourceOperation {
                operation_id,
                reason,
            }),
        }
    }
    accepted.sort_by_key(|accepted| {
        (
            accepted.operation.unsigned.id_body.source_seq,
            accepted.operation.unsigned.operation_id,
        )
    });
    SourceReduction {
        account_id,
        device_id,
        device_generation,
        governance_manifest_id: None,
        accepted,
        buffered,
        rejected,
    }
}
