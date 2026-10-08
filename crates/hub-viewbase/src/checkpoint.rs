//! P-ACCOUNT-LOG checkpoints: generation-one AL5-lite and explicit AL6 carried provenance.
//!
//! A signed `ACCOUNT_CHECKPOINT` names a covered head for every source selector its author held.
//! For generation one, at or below a covered head the only operations a store may lack are pruned activity
//! operations: kinds 10 and 11 without causal parents, which carry no state and no causal edge.
//! Every other accepted operation at or below the covered heads is current, and the checkpoint
//! pins those by count and digest. A store that holds them all checks the digest; for the pruned
//! rest it trusts the signature of a current sibling (D8), as it does for DM history copies.
//!
//! Of the valid checkpoints the one with the largest covered sequence sum wins, ties broken by
//! operation id; one that dominates another always has the larger sum. Source reduction then
//! links every covered selector over its pruned operations, and the folds walk the same
//! ancestry with and without them.
//!
//! A rotating checkpoint additionally requires the actual container's carried identities,
//! known original descriptors, accepted source signatures and a current sibling signer.
//! Its count/digest excludes itself; the applied current set includes it. Old entry points
//! never activate rotation or pruning. A retained-history recomputation mismatch is reported,
//! while an incomplete carried set waits without accepting an unverified claim.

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
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};

use crate::{
    account_document::{AccountDocumentDescriptor, ExtractedDocument},
    domain::DocumentCatalog,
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
    account_id: AccountId,
    operation_id: OperationId,
    selector: SourceSelectorKey,
    checkpoint: AccountCheckpoint,
    core_generation: u32,
    current: Option<BTreeSet<OperationId>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RotationOperationClass {
    CoveredCurrent,
    CoveredSuperseded,
    Late,
    New,
}

/// Container provenance obtained from schema-valid extraction, never inferred from a hash.
/// The catalog must retain each original descriptor even after its document is detached;
/// a catalog listing only the two live generations cannot establish carried origins.
#[derive(Clone, Debug)]
pub struct RotatingCheckpointDocument {
    generation: u32,
    operations: BTreeSet<OperationId>,
    carried: BTreeMap<OperationId, (SourceSelectorKey, u64)>,
}
impl RotatingCheckpointDocument {
    pub fn from_extracted(
        container: &AccountDocumentDescriptor,
        catalog: &DocumentCatalog,
        document: &ExtractedDocument,
    ) -> Option<Self> {
        if container.validate().is_err()
            || catalog.account_id() != container.account_id
            || container.body.document_kind != DocumentKind::ACCOUNT_CORE
            || container.body.partition != 0
            || container.body.generation < 2
            || !document.rejected.is_empty()
        {
            return None;
        }
        let mut operations = BTreeSet::new();
        let mut carried = BTreeMap::new();
        for op in &document.operations {
            let body = &op.unsigned.id_body;
            let origin = catalog.descriptor(body.document_id)?;
            if body.account_id != container.account_id
                || body.scope_id != container.body.scope_id
                || origin.scope_id != body.scope_id
                || origin.document_kind != DocumentKind::ACCOUNT_CORE
                || origin.partition != 0
                || origin.generation == 0
                || origin.generation > container.body.generation
            {
                return None;
            }
            operations.insert(op.unsigned.operation_id);
            if origin.generation < container.body.generation {
                carried.insert(
                    op.unsigned.operation_id,
                    (
                        (body.author_device_id, body.author_device_generation),
                        body.source_seq,
                    ),
                );
            }
        }
        Some(Self {
            generation: container.body.generation,
            operations,
            carried,
        })
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RotationDiagnostic {
    MissingCarriedSet {
        checkpoint: OperationId,
    },
    RecomputedCurrentSetMismatch {
        checkpoint: OperationId,
        carried_count: usize,
        recomputed_count: usize,
    },
}

impl AppliedAccountCheckpoint {
    pub fn account_id(&self) -> AccountId {
        self.account_id
    }
    pub fn core_generation(&self) -> u32 {
        self.core_generation
    }
    pub fn rotating_current_ids(&self) -> Option<&BTreeSet<OperationId>> {
        self.current.as_ref()
    }
    pub fn classify(
        &self,
        operation: &SignedOp,
        documents: &DocumentCatalog,
    ) -> Option<RotationOperationClass> {
        let current = self.current.as_ref()?;
        let body = &operation.unsigned.id_body;
        let descriptor = documents.descriptor(body.document_id)?;
        if body.account_id != self.account_id
            || documents.account_id() != self.account_id
            || descriptor.scope_id != body.scope_id
            || descriptor.document_kind != DocumentKind::ACCOUNT_CORE
            || descriptor.partition != 0
            || descriptor.generation == 0
        {
            return None;
        }
        if self
            .checkpoint
            .covered_head(body.author_device_id, body.author_device_generation)
            .is_some_and(|head| body.source_seq <= head.source_seq)
        {
            return Some(if current.contains(&operation.unsigned.operation_id) {
                RotationOperationClass::CoveredCurrent
            } else {
                RotationOperationClass::CoveredSuperseded
            });
        }
        if operation.unsigned.operation_id == self.operation_id {
            return Some(RotationOperationClass::CoveredCurrent);
        }
        Some(if descriptor.generation < self.core_generation {
            RotationOperationClass::Late
        } else {
            RotationOperationClass::New
        })
    }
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
    /// selector's covered head for generation one; a covered superseded op for a rotation.
    #[must_use]
    pub fn prunes(&self, operation: &SignedOp) -> bool {
        let body = &operation.unsigned.id_body;
        body.account_id == self.account_id
            && (self.current.as_ref().map_or_else(
                || is_prunable_activity_operation(operation),
                |current| !current.contains(&operation.unsigned.operation_id),
            ))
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
    diagnostics: Vec<RotationDiagnostic>,
}

impl AccountSourceReductions {
    pub fn rotation_diagnostics(&self) -> &[RotationDiagnostic] {
        &self.diagnostics
    }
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

/// AL6 current operations at the supplied covered heads. Policies, unknown kinds and
/// legacy contacts are retained; directory selection reads every live incarnation. Original
/// signed Left operations remain current until an authenticated incarnation floor permits
/// retirement; carrying another hash-identified incarnation alone proves no succession.
#[must_use]
pub fn rotating_current_set(
    sources: &[SourceReduction],
    profile_heads: &[OperationId],
    previous: Option<OperationId>,
) -> BTreeSet<OperationId> {
    rotating_current_set_from_operations(
        sources.iter().flat_map(|source| {
            source
                .accepted()
                .iter()
                .map(|accepted| accepted.operation())
        }),
        profile_heads,
        previous,
    )
}
fn rotating_current_set_from_operations<'a>(
    operations: impl IntoIterator<Item = &'a SignedOp>,
    profile_heads: &[OperationId],
    previous: Option<OperationId>,
) -> BTreeSet<OperationId> {
    let mut current: BTreeSet<_> = profile_heads.iter().copied().collect();
    let mut joined = BTreeMap::<_, ((u64, OperationId), (u64, OperationId))>::new();
    let mut left = BTreeSet::new();
    let mut features = BTreeMap::<SourceSelectorKey, (u64, OperationId)>::new();
    for op in operations {
        let unsigned = &op.unsigned;
        let body = &unsigned.id_body;
        let id = unsigned.operation_id;
        let payload = if body.carrier_kind == DeviceOperationKind::DOMAIN_OPERATION
            && body.schema_version == 1
        {
            decode_canonical_body::<AccountOperationPayload>(body.payload.as_slice()).ok()
        } else {
            None
        };
        let Some(payload) = payload else {
            current.insert(id);
            continue;
        };
        let kind = payload.operation_kind;
        if kind == AccountOperationKind::PROFILE_SET
            || kind == AccountOperationKind::ACCOUNT_CHECKPOINT
            || matches!(kind.code(), 10 | 11)
        {
            continue;
        }
        if kind == AccountOperationKind::SPACE_DIRECTORY_JOINED {
            if let Ok(record) = decode_canonical_body::<hub_core::domain::SpaceDirectoryJoined>(
                payload.operation_body.as_slice(),
            ) {
                let rank = (body.created_at_ms, id);
                let key = (record.room_id, record.membership_operation_id);
                joined
                    .entry(key)
                    .and_modify(|(first, last)| {
                        *first = (*first).min(rank);
                        *last = (*last).max(rank);
                    })
                    .or_insert((rank, rank));
                continue;
            }
        } else if kind == AccountOperationKind::SPACE_DIRECTORY_LEFT {
            if let Ok(record) = decode_canonical_body::<hub_core::domain::SpaceDirectoryLeft>(
                payload.operation_body.as_slice(),
            ) {
                left.insert((record.room_id, record.membership_operation_id));
                // Preserve the original signed ending evidence, including when no Joined
                // is held. Late Joined operations above a covered head or from an
                // uncovered selector must not revive this incarnation after rotation.
                // Keep every accepted Left: selecting one could lose suppression if that
                // operation later becomes ineffective under a source freeze.
                current.insert(id);
                continue;
            }
        } else if kind == AccountOperationKind::DEVICE_FEATURES {
            if decode_canonical_body::<hub_core::domain::DeviceFeatures>(
                payload.operation_body.as_slice(),
            )
            .is_ok()
            {
                let rank = (body.source_seq, id);
                features
                    .entry((body.author_device_id, body.author_device_generation))
                    .and_modify(|previous| *previous = (*previous).max(rank))
                    .or_insert(rank);
                continue;
            }
        }
        current.insert(id);
    }
    for (incarnation, (first, last)) in joined {
        if !left.contains(&incarnation) {
            current.insert(first.1);
            current.insert(last.1);
        }
    }
    current.extend(features.into_values().map(|(_, id)| id));
    current.extend(previous);
    current
}

/// Pins S without the checkpoint's own id; its signed id cannot hash itself.
pub fn prepare_rotating_account_checkpoint(
    applied: Option<&AppliedAccountCheckpoint>,
    sources: &[SourceReduction],
    profile_heads: &[OperationId],
) -> Option<AccountCheckpoint> {
    let mut checkpoint = prepare_account_checkpoint(applied, sources)?;
    let current = rotating_current_set(
        sources,
        profile_heads,
        applied.map(AppliedAccountCheckpoint::operation_id),
    );
    checkpoint.current_count = u64::try_from(current.len()).ok()?;
    checkpoint.current_digest = derive_account_checkpoint_current_digest(&current);
    Some(checkpoint)
}

struct Candidate {
    operation_id: OperationId,
    selector: SourceSelectorKey,
    source_seq: u64,
    checkpoint: AccountCheckpoint,
    core_generation: u32,
}

impl Candidate {
    fn rank(&self) -> (u32, u128, OperationId) {
        let sum = self
            .checkpoint
            .covered
            .as_slice()
            .iter()
            .map(|head| u128::from(head.source_seq))
            .sum();
        (self.core_generation, sum, self.operation_id)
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
    reduce_account_sources_inner(
        account_id,
        governance,
        chains,
        manifests,
        signatures,
        None,
        &BTreeMap::new(),
    )
}

/// Applies a rotating checkpoint only with explicit container provenance and a current signer.
pub fn reduce_account_sources_with_rotation(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    signatures: &VerifiedSignatures,
    documents: &DocumentCatalog,
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
) -> AccountSourceReductions {
    reduce_account_sources_inner(
        account_id,
        governance,
        chains,
        manifests,
        signatures,
        Some(documents),
        rotations,
    )
}

fn reduce_account_sources_inner(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    signatures: &VerifiedSignatures,
    documents: Option<&DocumentCatalog>,
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
) -> AccountSourceReductions {
    let mut diagnostics = Vec::new();
    let mut candidates = checkpoint_candidates(account_id, chains, documents);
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
        let carried = if candidate.core_generation >= 2 {
            let current_signer = governance
                .reduction()
                .manifest
                .as_ref()
                .is_ok_and(|manifest| {
                    manifest
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .any(|device| {
                            (device.device_id, device.device_generation) == candidate.selector
                        })
                });
            if !current_signer {
                continue;
            }
            let Some(rotation) = rotations
                .get(&candidate.core_generation)
                .filter(|rotation| {
                    rotation.generation == candidate.core_generation
                        && rotation.operations.contains(&candidate.operation_id)
                })
            else {
                diagnostics.push(RotationDiagnostic::MissingCarriedSet {
                    checkpoint: candidate.operation_id,
                });
                continue;
            };
            Some(&rotation.carried)
        } else {
            None
        };
        if let Some(mut current) = candidate_holds(&candidate, &reductions, carried) {
            if candidate.core_generation >= 2
                && let Some(documents) = documents
            {
                let complete = candidate.checkpoint.covered.as_slice().iter().all(|head| {
                    reductions
                        .get(&(head.device_id, head.device_generation))
                        .and_then(|reduction| reduction.as_ref().ok())
                        .is_some_and(|reduction| {
                            u64::try_from(
                                reduction
                                    .accepted()
                                    .iter()
                                    .filter(|accepted| {
                                        accepted.operation().unsigned.id_body.source_seq
                                            <= head.source_seq
                                    })
                                    .count(),
                            )
                            .ok()
                                == Some(head.source_seq)
                        })
                });
                if complete {
                    let accepted: Vec<_> = reductions
                        .values()
                        .filter_map(|reduction| reduction.as_ref().ok())
                        .flat_map(|reduction| reduction.accepted().iter())
                        .filter(|accepted| {
                            let body = &accepted.operation().unsigned.id_body;
                            candidate
                                .checkpoint
                                .covered_head(body.author_device_id, body.author_device_generation)
                                .is_some_and(|head| body.source_seq <= head.source_seq)
                        })
                        .collect();
                    let decoded = crate::domain::decode_domain_operation_iter(
                        account_id,
                        accepted.iter().copied(),
                        documents,
                    );
                    if let Ok(profile) = crate::profile::reduce_profile_with_external_causal(
                        account_id,
                        &decoded.decoded,
                        &[],
                        &decoded.causal_nodes,
                        &[],
                    ) {
                        let recomputed = rotating_current_set_from_operations(
                            accepted.iter().map(|accepted| accepted.operation()),
                            &profile.heads,
                            candidate.checkpoint.previous,
                        );
                        if recomputed != current {
                            diagnostics.push(RotationDiagnostic::RecomputedCurrentSetMismatch {
                                checkpoint: candidate.operation_id,
                                carried_count: current.len(),
                                recomputed_count: recomputed.len(),
                            });
                        }
                    }
                }
            }
            current.insert(candidate.operation_id);
            return AccountSourceReductions {
                checkpoint: Some(AppliedAccountCheckpoint {
                    account_id,
                    operation_id: candidate.operation_id,
                    selector: candidate.selector,
                    checkpoint: candidate.checkpoint,
                    core_generation: candidate.core_generation,
                    current: (candidate.core_generation >= 2).then_some(current),
                }),
                reductions,
                diagnostics,
            };
        }
        if candidate.core_generation >= 2 {
            diagnostics.push(RotationDiagnostic::MissingCarriedSet {
                checkpoint: candidate.operation_id,
            });
        }
    }
    AccountSourceReductions {
        checkpoint: None,
        reductions: reduce_chains(account_id, governance, chains, manifests, None, signatures),
        diagnostics,
    }
}

fn checkpoint_candidates(
    account_id: AccountId,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    documents: Option<&DocumentCatalog>,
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
            let generation = if let Some(documents) = documents {
                let Some(descriptor) = documents.descriptor(body.document_id) else {
                    continue;
                };
                if documents.account_id() != account_id
                    || descriptor.document_kind != DocumentKind::ACCOUNT_CORE
                    || descriptor.partition != 0
                    || descriptor.generation == 0
                    || descriptor.scope_id != body.scope_id
                {
                    continue;
                }
                descriptor.generation
            } else {
                let Ok(descriptor) = AccountDocumentDescriptor::account_core(account_id) else {
                    continue;
                };
                if descriptor.document_id != body.document_id
                    || descriptor.body.scope_id != body.scope_id
                {
                    continue;
                }
                1
            };
            candidates
                .entry(operation.unsigned.operation_id)
                .or_insert(Candidate {
                    operation_id: operation.unsigned.operation_id,
                    selector: *selector,
                    source_seq: body.source_seq,
                    checkpoint,
                    core_generation: generation,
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
    carried: Option<&BTreeMap<OperationId, (SourceSelectorKey, u64)>>,
) -> Option<BTreeSet<OperationId>> {
    let Some(Ok(own)) = reductions.get(&candidate.selector) else {
        return None;
    };
    if own
        .covered()
        .is_some_and(|head| head.source_seq >= candidate.source_seq)
        || !own
            .accepted()
            .iter()
            .any(|accepted| accepted.operation().unsigned.operation_id == candidate.operation_id)
    {
        return None;
    }
    let mut current = BTreeSet::new();
    for head in candidate.checkpoint.covered.as_slice() {
        let Some(Ok(reduction)) = reductions.get(&(head.device_id, head.device_generation)) else {
            return None;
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
    if let Some(carried) = carried {
        let expected: BTreeSet<_> = carried
            .iter()
            .filter(|(_, ((device, generation), seq))| {
                candidate
                    .checkpoint
                    .covered_head(*device, *generation)
                    .is_some_and(|head| *seq <= head.source_seq)
            })
            .map(|(id, _)| *id)
            .collect();
        if !expected.is_subset(&current) {
            return None;
        }
        current = expected;
    }
    (u64::try_from(current.len()).is_ok_and(|count| count == candidate.checkpoint.current_count)
        && derive_account_checkpoint_current_digest(&current)
            == candidate.checkpoint.current_digest)
        .then_some(current)
}
