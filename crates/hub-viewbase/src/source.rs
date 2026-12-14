use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::encode_canonical_body,
    domain::AccountCheckpointCoveredHead,
    governance::SignedOp,
    ids::{AccountId, DeviceId, GovernanceOpId, ManifestId, OperationId},
    manifest::DeviceManifest,
    wire::Ed25519PublicKey,
};
use hub_crypto::verify_device_operation;

use crate::{governance::DeviceGenerationState, manifest_catalog::ManifestCatalog};

/// bound: live -- the unpruned source operations of one account; pruned operations collapse into
/// runs and leave the count (L7/A5).
pub const MAX_SOURCE_OPERATIONS: usize = 1_000_000;
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_SOURCE_CANONICAL_BYTES: usize = 256 * 1024 * 1024;
/// bound: live -- linear in the unpruned source operations one reduction reads; pruned operations
/// leave it (L7/A5).
pub const MAX_SOURCE_TRAVERSAL_STEPS: usize = 10_000_000;

#[derive(Clone, Copy)]
pub(crate) struct SourceLimits {
    pub max_operations: usize,
    pub max_canonical_bytes: usize,
    pub max_traversal_steps: usize,
}

impl SourceLimits {
    pub(crate) const PRODUCTION: Self = Self {
        max_operations: MAX_SOURCE_OPERATIONS,
        max_canonical_bytes: MAX_SOURCE_CANONICAL_BYTES,
        max_traversal_steps: MAX_SOURCE_TRAVERSAL_STEPS,
    };
}

/// Only the named store-admitted reducer bypasses signature verification. All other
/// canonical, manifest, governance, selector and source-chain checks remain mandatory.
#[derive(Clone, Copy)]
pub(crate) enum SourceAdmission<'a> {
    VerifiedInput,
    StoreAdmitted(&'a BTreeMap<OperationId, &'a SignedOp>),
}

impl SourceAdmission<'_> {
    fn verify(self, key: Ed25519PublicKey, operation: &SignedOp) -> Result<(), ()> {
        match self {
            Self::VerifiedInput => verify_device_operation(key, operation).map_err(drop),
            Self::StoreAdmitted(admitted)
                if admitted.get(&operation.unsigned.operation_id) == Some(&operation) =>
            {
                Ok(())
            }
            Self::StoreAdmitted(_) => verify_device_operation(key, operation).map_err(drop),
        }
    }
}

/// Read-only access to semantically verified historical manifests.
pub(crate) trait ManifestLookup {
    fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifest>;
}

impl ManifestLookup for ManifestCatalog {
    fn manifest(&self, manifest_id: ManifestId) -> Option<&DeviceManifest> {
        ManifestCatalog::manifest(self, manifest_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedSourceOperation {
    operation: SignedOp,
}

impl AcceptedSourceOperation {
    pub(crate) fn new(operation: SignedOp) -> Self {
        Self { operation }
    }

    #[must_use]
    pub fn operation(&self) -> &SignedOp {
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
    /// The head through which an account checkpoint folded this selector (P-ACCOUNT-LOG AL5):
    /// below it, a predecessor may be missing because it was a pruned activity operation.
    covered: Option<AccountCheckpointCoveredHead>,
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
    pub fn covered(&self) -> Option<&AccountCheckpointCoveredHead> {
        self.covered.as_ref()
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

    /// H22: the same selector with nothing accepted: every operation it held, accepted or
    /// waiting, is rejected as a retired selector's.
    #[must_use]
    pub(crate) fn into_retired(mut self) -> Self {
        let retired = self
            .accepted
            .drain(..)
            .map(|accepted| accepted.operation.unsigned.operation_id)
            .chain(
                self.buffered
                    .drain(..)
                    .map(|buffered| buffered.operation_id),
            );
        let mut rejected: Vec<_> = retired
            .map(|operation_id| RejectedSourceOperation {
                operation_id,
                reason: SourceRejectionReason::RetiredSelector,
            })
            .collect();
        rejected.append(&mut self.rejected);
        rejected.sort_by_key(|rejected| rejected.operation_id);
        self.rejected = rejected;
        self.covered = None;
        self
    }

    #[cfg(test)]
    pub(crate) fn from_test_evidence(
        account_id: AccountId,
        device_id: DeviceId,
        governance_manifest_id: ManifestId,
        accepted: Vec<SignedOp>,
        buffered: usize,
    ) -> Self {
        Self {
            account_id,
            device_id,
            device_generation: 1,
            governance_manifest_id: Some(governance_manifest_id),
            covered: None,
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
    /// H22: the applied account checkpoint retired this revoked selector, or leaves it uncovered
    /// although the manifest that signed the checkpoint had already removed it. Its history is
    /// folded or gone; none of its operations is accepted again.
    RetiredSelector,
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
    Valid(Box<SignedOp>),
    Buffered(SourceBufferReason),
    Rejected(SourceRejectionReason),
}

pub fn reduce_source_generation(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance: &crate::governance::CompleteGovernance,
    operations: &[SignedOp],
    manifests: &ManifestCatalog,
) -> Result<SourceReduction, SourceReduceError> {
    reduce_covered_source_generation(
        account_id,
        device_id,
        device_generation,
        governance,
        operations,
        manifests,
        None,
        SourceAdmission::VerifiedInput,
    )
}

/// [`reduce_source_generation`] under an account checkpoint's covered head for this selector,
/// retaining all non-signature checks for store-admitted operations.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reduce_covered_source_generation(
    account_id: AccountId,
    device_id: DeviceId,
    device_generation: u32,
    governance: &crate::governance::CompleteGovernance,
    operations: &[SignedOp],
    manifests: &ManifestCatalog,
    covered: Option<AccountCheckpointCoveredHead>,
    admission: SourceAdmission<'_>,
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
    let accepted_governance = SourceGovernance {
        accepted: governance
            .accepted
            .iter()
            .map(|node| node.governance_op_id)
            .collect(),
        reduction: governance,
    };
    let mut reduction = reduce_covered_with_lookup_and_limits(
        account_id,
        device_id,
        generation,
        operations,
        manifests,
        Some(&accepted_governance),
        SourceLimits::PRODUCTION,
        covered,
        admission,
    )?;
    reduction.governance_manifest_id = Some(governance_manifest_id);
    Ok(reduction)
}

// Path-local integration fixtures (tests/source.rs) reduce through this entry point without
// governance; the crate's own unit tests do not call it.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn reduce_source_generation_with_lookup_and_limits(
    account_id: AccountId,
    device_id: DeviceId,
    generation: &DeviceGenerationState,
    operations: &[SignedOp],
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&SourceGovernance<'_>>,
    limits: SourceLimits,
) -> Result<SourceReduction, SourceReduceError> {
    reduce_covered_with_lookup_and_limits(
        account_id,
        device_id,
        generation,
        operations,
        manifests,
        accepted_governance,
        limits,
        None,
        SourceAdmission::VerifiedInput,
    )
}

/// The governance a source operation's author is checked against: its accepted operations and,
/// for a manifest below a base checkpoint, the checkpoint's generation table (Blocker 2, C).
pub(crate) struct SourceGovernance<'a> {
    pub(crate) accepted: BTreeSet<GovernanceOpId>,
    pub(crate) reduction: &'a crate::governance::GovernanceReduction,
}

#[allow(clippy::too_many_arguments)]
fn reduce_covered_with_lookup_and_limits(
    account_id: AccountId,
    device_id: DeviceId,
    generation: &DeviceGenerationState,
    operations: &[SignedOp],
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&SourceGovernance<'_>>,
    limits: SourceLimits,
    covered: Option<AccountCheckpointCoveredHead>,
    admission: SourceAdmission<'_>,
) -> Result<SourceReduction, SourceReduceError> {
    let covered = covered.filter(|head| {
        head.device_id == device_id && head.device_generation == generation.device_generation
    });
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
        admission,
    );
    validate_links(&mut statuses, covered.as_ref());

    if generation.freezes.is_empty() {
        apply_unfrozen_fork_rule(&mut statuses);
    } else {
        apply_freezes(
            &mut statuses,
            generation,
            limits.max_traversal_steps,
            covered.as_ref(),
        )?;
    }

    Ok(collect_reduction(
        account_id,
        device_id,
        generation.device_generation,
        covered,
        statuses,
    ))
}

pub(crate) fn enforce_input_limits_with_limits(
    operations: &[SignedOp],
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
    operations: &[SignedOp],
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&SourceGovernance<'_>>,
    admission: SourceAdmission<'_>,
) -> BTreeMap<OperationId, Status> {
    let mut grouped: BTreeMap<OperationId, Vec<&SignedOp>> = BTreeMap::new();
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
                    admission,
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
    operation: &SignedOp,
    manifests: &impl ManifestLookup,
    accepted_governance: Option<&SourceGovernance<'_>>,
    admission: SourceAdmission<'_>,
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

    let stored = manifests.manifest(body.author_manifest_id);
    let known = stored.filter(|manifest| {
        !accepted_governance.is_some_and(|governance| {
            governance
                .reduction
                .below_base(manifest.id_body.governance_heads.as_slice())
        })
    });
    let checkpoint = accepted_governance
        .map(|governance| governance.reduction)
        .filter(|reduction| reduction.base_checkpoint.is_some());
    let Some(manifest) = known else {
        let Some(reduction) = checkpoint else {
            return Err(Status::Buffered(SourceBufferReason::MissingManifest {
                manifest_id: body.author_manifest_id,
            }));
        };
        // A manifest below the base checkpoint (Blocker 2, option C): every holder checks the
        // author against the checkpoint's generation table, whatever older history it holds;
        // the generation's freezes still bound the operation (`apply_freezes`).
        // An unheld manifest may be newer than this reader's governance (a device paired since):
        // with no generation in the table it waits like any missing manifest. Only one held
        // below the base refuses the device.
        let author = reduction
            .checkpoint_author(device_id, device_generation)
            .ok_or(if stored.is_some() {
                Status::Rejected(SourceRejectionReason::DeviceNotActiveInManifest)
            } else {
                Status::Buffered(SourceBufferReason::MissingManifest {
                    manifest_id: body.author_manifest_id,
                })
            })?;
        return admission
            .verify(author.entry.signing_public_key, operation)
            .map_err(|()| Status::Rejected(SourceRejectionReason::InvalidSignature));
    };
    if manifest.manifest_id != body.author_manifest_id
        || manifest.id_body.account_id != account_id
        || manifest.validate_integrity().is_err()
    {
        return Err(Status::Rejected(SourceRejectionReason::InvalidManifest));
    }
    if accepted_governance.is_some_and(|governance| {
        manifest
            .id_body
            .governance_heads
            .as_slice()
            .iter()
            .any(|head| !governance.accepted.contains(head))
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
    admission
        .verify(device.signing_public_key, operation)
        .map_err(|()| Status::Rejected(SourceRejectionReason::InvalidSignature))
}

/// Whether `covered` vouches for a missing predecessor of the operation at `source_seq`: at or
/// below the covered head every missing operation was a pruned activity operation, and the
/// operation right above the head links to the head itself.
fn covered_gap(
    covered: Option<&AccountCheckpointCoveredHead>,
    source_seq: u64,
    predecessor: OperationId,
) -> bool {
    covered.is_some_and(|head| {
        source_seq <= head.source_seq
            || (source_seq == head.source_seq.saturating_add(1) && predecessor == head.operation_id)
    })
}

/// The chain-valid operation with the highest sequence below `source_seq`: where a covered
/// selector's chain continues over pruned activity operations.
fn nearest_valid_below(
    statuses: &BTreeMap<OperationId, Status>,
    source_seq: u64,
) -> Option<OperationId> {
    statuses
        .iter()
        .filter_map(|(id, status)| match status {
            Status::Valid(operation) if operation.unsigned.id_body.source_seq < source_seq => {
                Some((operation.unsigned.id_body.source_seq, *id))
            }
            _ => None,
        })
        .max()
        .map(|(_, id)| id)
}

fn validate_links(
    statuses: &mut BTreeMap<OperationId, Status>,
    covered: Option<&AccountCheckpointCoveredHead>,
) {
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
            None if covered_gap(covered, body.source_seq, predecessor) => None,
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
    covered: Option<&AccountCheckpointCoveredHead>,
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
                // A frozen head that was a pruned activity operation freezes the chain at the
                // kept operations up to its sequence.
                None if covered.is_some_and(|head| frozen_seq <= head.source_seq) => {
                    let path = match nearest_valid_below(statuses, frozen_seq.saturating_add(1)) {
                        Some(start) => {
                            path_to_genesis(statuses, start, &mut steps, max_traversal_steps)?
                        }
                        None => Vec::new(),
                    };
                    paths.push(path);
                }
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
        let body = &operation.unsigned.id_body;
        match body.previous_operation_id {
            Some(previous) if statuses.contains_key(&previous) => current = previous,
            // A predecessor a covered gap let go missing: the chain continues at the nearest kept
            // operation below.
            Some(_) => match nearest_valid_below(statuses, body.source_seq) {
                Some(previous) => current = previous,
                None => break,
            },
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
    covered: Option<AccountCheckpointCoveredHead>,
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
        covered,
        accepted,
        buffered,
        rejected,
    }
}
