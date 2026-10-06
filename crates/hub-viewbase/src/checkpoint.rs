//! P-ACCOUNT-LOG AL5-lite: the account checkpoint over retired activity operations.
//!
//! A signed `ACCOUNT_CHECKPOINT` names a covered head for every source selector its author held.
//! At or below a covered head the only operations a store may lack are pruned activity
//! operations: kinds 10 and 11 without causal parents, which carry no state and no causal edge.
//! Every other accepted operation at or below the covered heads is current, and the checkpoint
//! pins those by count and digest. A store that holds them all checks the digest; for the pruned
//! rest it trusts the signature of a current sibling (D8), as it does for DM history copies.
//!
//! Of the valid checkpoints the one with the largest covered sequence sum wins, ties broken by
//! operation id; one that dominates another always has the larger sum. Source reduction then
//! links every covered selector over its pruned operations, and the folds walk the same
//! ancestry with and without them.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::BoundedVec,
    codec::decode_canonical_body,
    domain::{
        AccountCheckpoint, AccountCheckpointCoveredHead, AccountOperationPayload,
        derive_account_checkpoint_current_digest,
    },
    governance::SignedOp,
    ids::{AccountId, DeviceId, OperationId},
    wire::{AccountOperationKind, DeviceOperationKind, WireVersion},
};

use crate::{
    governance::CompleteGovernance,
    manifest_catalog::ManifestCatalog,
    source::{
        SourceReduceError, SourceReduction, VerifiedSignatures, reduce_covered_source_generation,
    },
};

/// A source selector: device and device generation.
pub type SourceSelectorKey = (DeviceId, u32);

/// Whether `operation` is a retired activity operation a checkpoint lets stores prune: an
/// account-domain operation of kind 10 or 11 (P-ACCOUNT-LOG AL2) without causal parents. The
/// kinds are unknown to this build, so the payload prefix is read directly.
#[must_use]
pub fn is_prunable_activity_operation(operation: &SignedOp) -> bool {
    let body = &operation.unsigned.id_body;
    if body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION || body.schema_version != 1 {
        return false;
    }
    let Some((version, rest)) = read_varint(body.payload.as_slice()) else {
        return false;
    };
    let Some((kind, rest)) = read_varint(rest) else {
        return false;
    };
    let Some((causal_parents, _)) = read_varint(rest) else {
        return false;
    };
    version == u64::from(WireVersion::CODE) && matches!(kind, 10 | 11) && causal_parents == 0
}

fn read_varint(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().enumerate().take(10) {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Some((value, &bytes[index + 1..]));
        }
    }
    None
}

/// The checkpoint a reduction applied: the winning valid one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedAccountCheckpoint {
    operation_id: OperationId,
    selector: SourceSelectorKey,
    checkpoint: AccountCheckpoint,
}

impl AppliedAccountCheckpoint {
    #[must_use]
    pub fn operation_id(&self) -> OperationId {
        self.operation_id
    }

    /// The selector that authored the checkpoint.
    #[must_use]
    pub fn selector(&self) -> SourceSelectorKey {
        self.selector
    }

    #[must_use]
    pub fn checkpoint(&self) -> &AccountCheckpoint {
        &self.checkpoint
    }

    /// Whether a store may prune `operation`: a retired activity operation at or below its
    /// selector's covered head.
    #[must_use]
    pub fn prunes(&self, operation: &SignedOp) -> bool {
        let body = &operation.unsigned.id_body;
        is_prunable_activity_operation(operation)
            && self
                .checkpoint
                .covered_head(body.author_device_id, body.author_device_generation)
                .is_some_and(|head| body.source_seq <= head.source_seq)
    }
}

/// Every source selector of one account, reduced under its applied checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSourceReductions {
    checkpoint: Option<AppliedAccountCheckpoint>,
    reductions: BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
}

impl AccountSourceReductions {
    #[must_use]
    pub fn checkpoint(&self) -> Option<&AppliedAccountCheckpoint> {
        self.checkpoint.as_ref()
    }

    #[must_use]
    pub fn reductions(
        &self,
    ) -> &BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>> {
        &self.reductions
    }

    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        Option<AppliedAccountCheckpoint>,
        BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
    ) {
        (self.checkpoint, self.reductions)
    }
}

/// How many accepted activity operations of `sources` their covered heads leave out: what a new
/// checkpoint would let every store prune.
#[must_use]
pub fn uncovered_activity_operations(sources: &[SourceReduction]) -> usize {
    sources
        .iter()
        .map(|reduction| {
            reduction
                .accepted()
                .iter()
                .filter(|accepted| {
                    let operation = accepted.operation();
                    is_prunable_activity_operation(operation)
                        && reduction.covered().is_none_or(|head| {
                            operation.unsigned.id_body.source_seq > head.source_seq
                        })
                })
                .count()
        })
        .sum()
}

/// The checkpoint a device holding `sources` under `applied` authors: every selector it holds is
/// covered at its head, and every accepted operation that is not prunable is current. `None`
/// when no selector has a head, or the selectors exceed what one checkpoint covers.
#[must_use]
pub fn prepare_account_checkpoint(
    applied: Option<&AppliedAccountCheckpoint>,
    sources: &[SourceReduction],
) -> Option<AccountCheckpoint> {
    let mut covered = Vec::new();
    let mut current = BTreeSet::new();
    for reduction in sources {
        let accepted_head = reduction
            .accepted()
            .iter()
            .map(|accepted| {
                let unsigned = &accepted.operation().unsigned;
                (unsigned.id_body.source_seq, unsigned.operation_id)
            })
            .max();
        let covered_head = reduction
            .covered()
            .map(|head| (head.source_seq, head.operation_id));
        let Some((source_seq, operation_id)) = accepted_head.max(covered_head) else {
            continue;
        };
        covered.push(AccountCheckpointCoveredHead {
            device_id: reduction.device_id(),
            device_generation: reduction.device_generation(),
            source_seq,
            operation_id,
        });
        current.extend(
            reduction
                .accepted()
                .iter()
                .map(|accepted| accepted.operation())
                .filter(|operation| !is_prunable_activity_operation(operation))
                .map(|operation| operation.unsigned.operation_id),
        );
    }
    if covered.is_empty() {
        return None;
    }
    covered.sort_by_key(|head| (head.device_id, head.device_generation));
    Some(AccountCheckpoint {
        version: WireVersion::new(),
        previous: applied.map(|applied| applied.operation_id),
        covered: BoundedVec::new(covered).ok()?,
        current_count: u64::try_from(current.len()).ok()?,
        current_digest: derive_account_checkpoint_current_digest(&current),
        ext: Default::default(),
    })
}

struct Candidate {
    operation_id: OperationId,
    selector: SourceSelectorKey,
    source_seq: u64,
    checkpoint: AccountCheckpoint,
}

impl Candidate {
    fn rank(&self) -> (u128, OperationId) {
        let sum = self
            .checkpoint
            .covered
            .as_slice()
            .iter()
            .map(|head| u128::from(head.source_seq))
            .sum();
        (sum, self.operation_id)
    }
}

/// Reduces every chain of `account_id`, `chains` keyed by selector, under the winning valid
/// checkpoint among them. A candidate is valid when its own selector accepts it above its own
/// covered head, and the accepted operations at or below its covered heads that are not
/// prunable match its count and digest. One whose current operations have not all arrived yet
/// waits; one whose digest differs is passed over. Without a valid candidate every chain is
/// reduced as it stands. A signature `signatures` holds verified is not checked again (AL3).
pub fn reduce_account_sources(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    signatures: &VerifiedSignatures,
) -> AccountSourceReductions {
    let mut candidates = checkpoint_candidates(account_id, chains);
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.rank()));
    for candidate in candidates {
        let reductions = reduce_chains(
            account_id,
            governance,
            chains,
            manifests,
            Some(&candidate.checkpoint),
            signatures,
        );
        if candidate_holds(&candidate, &reductions) {
            return AccountSourceReductions {
                checkpoint: Some(AppliedAccountCheckpoint {
                    operation_id: candidate.operation_id,
                    selector: candidate.selector,
                    checkpoint: candidate.checkpoint,
                }),
                reductions,
            };
        }
    }
    AccountSourceReductions {
        checkpoint: None,
        reductions: reduce_chains(account_id, governance, chains, manifests, None, signatures),
    }
}

fn checkpoint_candidates(
    account_id: AccountId,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
) -> Vec<Candidate> {
    let mut candidates = BTreeMap::new();
    for (selector, operations) in chains {
        for operation in operations {
            let body = &operation.unsigned.id_body;
            if body.account_id != account_id
                || (body.author_device_id, body.author_device_generation) != *selector
                || body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION
                || body.schema_version != 1
            {
                continue;
            }
            let Ok(payload) =
                decode_canonical_body::<AccountOperationPayload>(body.payload.as_slice())
            else {
                continue;
            };
            if payload.operation_kind != AccountOperationKind::ACCOUNT_CHECKPOINT {
                continue;
            }
            let Ok(checkpoint) =
                decode_canonical_body::<AccountCheckpoint>(payload.operation_body.as_slice())
            else {
                continue;
            };
            candidates
                .entry(operation.unsigned.operation_id)
                .or_insert(Candidate {
                    operation_id: operation.unsigned.operation_id,
                    selector: *selector,
                    source_seq: body.source_seq,
                    checkpoint,
                });
        }
    }
    candidates.into_values().collect()
}

fn reduce_chains(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    checkpoint: Option<&AccountCheckpoint>,
    signatures: &VerifiedSignatures,
) -> BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>> {
    // A covered selector whose every operation was pruned still holds its covered head.
    let mut selectors = chains.keys().copied().collect::<BTreeSet<_>>();
    if let Some(checkpoint) = checkpoint {
        selectors.extend(
            checkpoint
                .covered
                .as_slice()
                .iter()
                .map(|head| (head.device_id, head.device_generation)),
        );
    }
    selectors
        .into_iter()
        .map(|(device_id, device_generation)| {
            let operations = chains
                .get(&(device_id, device_generation))
                .map_or(&[][..], Vec::as_slice);
            let covered = checkpoint
                .and_then(|checkpoint| checkpoint.covered_head(device_id, device_generation))
                .copied();
            let reduction = reduce_covered_source_generation(
                account_id,
                device_id,
                device_generation,
                governance,
                operations,
                manifests,
                covered,
                signatures,
            );
            ((device_id, device_generation), reduction)
        })
        .collect()
}

fn candidate_holds(
    candidate: &Candidate,
    reductions: &BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
) -> bool {
    let Some(Ok(own)) = reductions.get(&candidate.selector) else {
        return false;
    };
    if own
        .covered()
        .is_some_and(|head| head.source_seq >= candidate.source_seq)
        || !own
            .accepted()
            .iter()
            .any(|accepted| accepted.operation().unsigned.operation_id == candidate.operation_id)
    {
        return false;
    }
    let mut current = BTreeSet::new();
    for head in candidate.checkpoint.covered.as_slice() {
        let Some(Ok(reduction)) = reductions.get(&(head.device_id, head.device_generation)) else {
            return false;
        };
        current.extend(
            reduction
                .accepted()
                .iter()
                .map(|accepted| accepted.operation())
                .filter(|operation| {
                    operation.unsigned.id_body.source_seq <= head.source_seq
                        && !is_prunable_activity_operation(operation)
                })
                .map(|operation| operation.unsigned.operation_id),
        );
    }
    u64::try_from(current.len()).is_ok_and(|count| count == candidate.checkpoint.current_count)
        && derive_account_checkpoint_current_digest(&current) == candidate.checkpoint.current_digest
}
