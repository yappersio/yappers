//! P-ACCOUNT-LOG AL6 checkpoints: account-core rotation.
//!
//! A signed `ACCOUNT_CHECKPOINT` names a covered head for every source selector its author held.
//! Of the valid checkpoints the one of the highest account-core generation wins, then the one with
//! the largest covered sequence sum, ties broken by operation id. Source reduction then links every
//! covered selector over its pruned operations, and the folds walk the same ancestry with and
//! without them.
//!
//! A rotating checkpoint is the first operation of account-core generation two or more; a
//! checkpoint in generation one (the retired AL5-lite activity checkpoint) is never applied.
//! That container carries the original signed current operations (B1); its count and digest pin
//! exactly the carried operations at or below the covered heads, the checkpoint excluded. It is
//! authoritative while its own source accepts it, like any operation a device signed before a
//! revocation froze it. A carried operation such a freeze excludes leaves the current set (D6);
//! any other missing one makes the checkpoint wait. Generation outranks the covered sum. A
//! retained-history recomputation mismatch is reported, never a rejection.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountCheckpoint, AccountCheckpointCoveredHead, AccountCheckpointProofOnlyHeads,
        AccountOperationPayload, derive_account_checkpoint_current_digest,
    },
    governance::SignedOp,
    ids::{AccountId, DeviceId, OperationId},
    limits::CORE_GENERATION_WINDOW,
    wire::{AccountOperationKind, DeviceOperationKind, DocumentKind, WireVersion},
};

use crate::{
    account_document::{AccountDocumentDescriptor, ExtractedDocument},
    domain::DocumentCatalog,
    governance::CompleteGovernance,
    manifest_catalog::ManifestCatalog,
    source::{
        AcceptedSourceOperation, SourceAdmission, SourceReduceError, SourceReduction,
        SourceRejectionReason, reduce_covered_source_generation,
    },
};

/// A source selector: device and device generation.
pub type SourceSelectorKey = (DeviceId, u32);

/// The checkpoint a reduction applied: the winning valid one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedAccountCheckpoint {
    account_id: AccountId,
    operation_id: OperationId,
    selector: SourceSelectorKey,
    checkpoint: AccountCheckpoint,
    core_generation: u32,
    current: BTreeSet<OperationId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RotationOperationClass {
    CoveredCurrent,
    CoveredSuperseded,
    Late,
    New,
}

/// What one account-core container of generation two or more holds: every operation, and the
/// carried ones with their source positions. Schema-valid extraction already proved that a carried
/// operation is the account's own and names one of its earlier core generations.
#[derive(Clone, Debug)]
pub struct RotatingCheckpointDocument {
    generation: u32,
    operations: BTreeSet<OperationId>,
    carried: BTreeMap<OperationId, (SourceSelectorKey, u64)>,
    origins: Vec<hub_core::governance::DocumentIdBody>,
}
impl RotatingCheckpointDocument {
    pub fn from_extracted(
        container: &AccountDocumentDescriptor,
        document: &ExtractedDocument,
    ) -> Option<Self> {
        if container.validate().is_err()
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
            if body.account_id != container.account_id || body.scope_id != container.body.scope_id {
                return None;
            }
            operations.insert(op.unsigned.operation_id);
            if body.document_id != container.document_id {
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
            origins: document.origin_descriptors.clone(),
            operations,
            carried,
        })
    }
    pub fn origin_descriptors(&self) -> &[hub_core::governance::DocumentIdBody] {
        &self.origins
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }
    /// Whether the container holds `operation_id`, carried or its own.
    #[must_use]
    pub fn holds(&self, operation_id: OperationId) -> bool {
        self.operations.contains(&operation_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RotationDiagnostic {
    MissingCarriedSet {
        checkpoint: OperationId,
    },
    /// AP-5: the checkpoint's previous checkpoint is not held, or is not of a lower generation.
    BrokenLineage {
        checkpoint: OperationId,
    },
    /// Rule H (AP-5): a covered head's operation is not carried at that exact source position,
    /// or its source reduction does not accept it or freeze it out.
    UnprovenCoveredHead {
        checkpoint: OperationId,
    },
    /// Rule M (AP-5): a candidate covers less than a checkpoint that already applies below it.
    NotMonotone {
        checkpoint: OperationId,
        below: OperationId,
    },
    /// Rule G (AP-5): a checkpoint opens beyond the device's anchor window; it must be paired
    /// again before newer checkpoints apply.
    GenerationBeyondAnchorWindow {
        checkpoint: OperationId,
    },
    /// Forward compatibility: a checkpoint carries a critical extension field this build does not
    /// know, so it cannot judge it. Rotation stops until this build is updated.
    UnknownToThisBuild {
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
    /// The account-core generation the applied checkpoint opened: two or more, since only a
    /// rotating checkpoint is ever applied.
    pub fn core_generation(&self) -> u32 {
        self.core_generation
    }
    pub fn rotating_current_ids(&self) -> &BTreeSet<OperationId> {
        &self.current
    }
    pub fn classify(
        &self,
        operation: &SignedOp,
        documents: &DocumentCatalog,
    ) -> Option<RotationOperationClass> {
        let current = &self.current;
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

    /// Whether a store may prune `operation`: a covered operation the rotation superseded.
    #[must_use]
    pub fn prunes(&self, operation: &SignedOp) -> bool {
        let body = &operation.unsigned.id_body;
        body.account_id == self.account_id
            && !self.current.contains(&operation.unsigned.operation_id)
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

/// The covered heads of the checkpoint a device holding `sources` under `applied` authors: every
/// selector it holds is covered at its head. `None` when no selector has a head, or the selectors
/// exceed what one checkpoint covers. The second value is the head operation of every covered
/// selector, which the author carries into the new container (rule H). The caller pins the
/// rotation's current set.
fn prepare_account_checkpoint(
    applied: Option<&AppliedAccountCheckpoint>,
    sources: &[SourceReduction],
) -> Option<(AccountCheckpoint, Vec<OperationId>)> {
    let mut covered = Vec::new();
    let mut heads = Vec::new();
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
        heads.push(operation_id);
        current.extend(
            reduction
                .accepted()
                .iter()
                .map(|accepted| accepted.operation().unsigned.operation_id),
        );
    }
    if covered.is_empty() {
        return None;
    }
    covered.sort_by_key(|head| (head.device_id, head.device_generation));
    heads.sort_unstable();
    heads.dedup();
    Some((
        AccountCheckpoint {
            version: WireVersion::new(),
            previous: applied.map(|applied| applied.operation_id),
            covered: BoundedVec::new(covered).ok()?,
            current_count: u64::try_from(current.len()).ok()?,
            current_digest: derive_account_checkpoint_current_digest(&current),
            ext: Default::default(),
        },
        heads,
    ))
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
    let mut features = BTreeMap::<(hub_core::ids::DeviceId, u32, u16), (u64, OperationId)>::new();
    let mut wake_reads = BTreeMap::<
        _,
        (
            u64,
            hub_core::ids::RoomOperationId,
            std::cmp::Reverse<OperationId>,
        ),
    >::new();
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
        if kind == AccountOperationKind::SIBLING_WAKE_READS
            && let Ok(update) = decode_canonical_body::<hub_core::sibling_wake::SiblingWakeReads>(
                payload.operation_body.as_slice(),
            )
        {
            for read in update.reads.as_slice() {
                let rank = (read.created_at_ms, read.operation, std::cmp::Reverse(id));
                wake_reads
                    .entry((read.room, read.channel))
                    .and_modify(|old| *old = (*old).max(rank))
                    .or_insert(rank);
            }
            continue;
        }
        if kind == AccountOperationKind::PROFILE_SET
            || kind == AccountOperationKind::ACCOUNT_CHECKPOINT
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
        } else if (kind == AccountOperationKind::DEVICE_FEATURES
            && decode_canonical_body::<hub_core::domain::DeviceFeatures>(
                payload.operation_body.as_slice(),
            )
            .is_ok())
            || (kind == AccountOperationKind::SIBLING_WAKE_STATE
                && decode_canonical_body::<hub_core::sibling_wake::SiblingWakeState>(
                    payload.operation_body.as_slice(),
                )
                .is_ok())
            || (kind == AccountOperationKind::RING_HOLDS
                && decode_canonical_body::<hub_core::ring_holds::RingHolds>(
                    payload.operation_body.as_slice(),
                )
                .is_ok())
            || (kind == AccountOperationKind::READ_RECEIPTS
                && decode_canonical_body::<hub_core::read_receipts::ReadReceipts>(
                    payload.operation_body.as_slice(),
                )
                .is_ok())
        {
            let rank = (body.source_seq, id);
            features
                .entry((
                    body.author_device_id,
                    body.author_device_generation,
                    kind.code(),
                ))
                .and_modify(|previous| *previous = (*previous).max(rank))
                .or_insert(rank);
            continue;
        }
        current.insert(id);
    }
    // Wake read receipts end with the Space: a room with a LEFT record (a leave, deletion or
    // removal) and no live incarnation keeps none.
    let live_rooms: BTreeSet<_> = joined
        .keys()
        .filter(|incarnation| !left.contains(incarnation))
        .map(|(room, _)| *room)
        .collect();
    let departed: BTreeSet<_> = left
        .iter()
        .map(|(room, _)| *room)
        .filter(|room| !live_rooms.contains(room))
        .collect();
    for (incarnation, (first, last)) in joined {
        if !left.contains(&incarnation) {
            current.insert(first.1);
            current.insert(last.1);
        }
    }
    current.extend(features.into_values().map(|(_, id)| id));
    current.extend(
        wake_reads
            .into_iter()
            .filter(|((room, _), _)| !departed.contains(room))
            .map(|(_, (_, _, std::cmp::Reverse(id)))| id),
    );
    current.extend(previous);
    current
}

/// Pins S without the checkpoint's own id; its signed id cannot hash itself.
pub fn prepare_rotating_account_checkpoint(
    applied: Option<&AppliedAccountCheckpoint>,
    sources: &[SourceReduction],
    profile_heads: &[OperationId],
) -> Option<(AccountCheckpoint, Vec<OperationId>)> {
    let (mut checkpoint, heads) = prepare_account_checkpoint(applied, sources)?;
    let current = rotating_current_set(
        sources,
        profile_heads,
        applied.map(AppliedAccountCheckpoint::operation_id),
    );
    let mut proof_only = AccountCheckpointProofOnlyHeads::default();
    for (index, head) in checkpoint.covered.as_slice().iter().enumerate() {
        if !current.contains(&head.operation_id) && !proof_only.mark(index) {
            return None;
        }
    }
    checkpoint.ext.proof_only = (!proof_only.is_empty()).then_some(proof_only);
    checkpoint.current_count = u64::try_from(current.len()).ok()?;
    checkpoint.current_digest = derive_account_checkpoint_current_digest(&current);
    if applied.is_some_and(|applied| !covers_at_least(&checkpoint, applied.checkpoint())) {
        return None;
    }
    Some((checkpoint, heads))
}

/// Rule M (AP-5): whether `candidate` covers at least what `below` covers: every head of
/// `below` has a head in `candidate` for the same selector at a greater source sequence, or at
/// the same sequence with the same operation.
#[must_use]
pub fn covers_at_least(candidate: &AccountCheckpoint, below: &AccountCheckpoint) -> bool {
    below.covered.as_slice().iter().all(|lower| {
        candidate
            .covered_head(lower.device_id, lower.device_generation)
            .is_some_and(|head| {
                head.source_seq > lower.source_seq
                    || (head.source_seq == lower.source_seq
                        && head.operation_id == lower.operation_id)
            })
    })
}

/// What a rotation would retire now (D4): the accepted account-core operations above the applied
/// rotating checkpoint's covered heads, or all of them without one, that `current` leaves out,
/// counted with their canonical bytes.
#[must_use]
pub fn rotation_backlog(
    applied: Option<&AppliedAccountCheckpoint>,
    sources: &[SourceReduction],
    current: &BTreeSet<OperationId>,
    documents: &DocumentCatalog,
) -> (u64, u64) {
    let mut count = 0_u64;
    let mut bytes = 0_u64;
    for operation in sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .map(AcceptedSourceOperation::operation)
    {
        let body = &operation.unsigned.id_body;
        let covered = applied.is_some_and(|applied| {
            applied
                .checkpoint()
                .covered_head(body.author_device_id, body.author_device_generation)
                .is_some_and(|head| body.source_seq <= head.source_seq)
        });
        if covered
            || current.contains(&operation.unsigned.operation_id)
            || documents
                .descriptor(body.document_id)
                .is_none_or(|descriptor| descriptor.document_kind != DocumentKind::ACCOUNT_CORE)
        {
            continue;
        }
        count = count.saturating_add(1);
        bytes = bytes.saturating_add(
            encode_canonical_body(operation).map_or(0, |encoded| encoded.len() as u64),
        );
    }
    (count, bytes)
}

/// What a device keeps under an applied rotating checkpoint, so that no single revocation leaves
/// it without a valid checkpoint over what it detached or pruned.
///
/// A revocation invalidates the applied checkpoint only when it freezes the checkpoint's author
/// below it. The device's own checkpoint falls only with the device itself, so the device keeps
/// the previous checkpoint's window (D5). Under a sibling's checkpoint it keeps everything above
/// the newest earlier rotating checkpoint, along the `previous` chain, whose author is another
/// device: that one stays valid whichever of the two authors is revoked, as its carried
/// operations frozen out leave the current set (D6). Without such a checkpoint the device keeps
/// every generation and prunes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RotationRetention {
    /// Account-core generations below this one may be detached; one keeps every generation.
    pub detach_below: u32,
    /// The checkpoint the device falls back to: own rows are pruned only at or below its covered
    /// head, and operations a detached generation holds above its covered heads are carried
    /// into its container. `None` prunes nothing.
    pub fallback: Option<RetainedCheckpoint>,
}

/// A checkpoint of the applied one's `previous` chain and the account-core generation it opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetainedCheckpoint {
    pub core_generation: u32,
    pub checkpoint: AccountCheckpoint,
}

/// The [`RotationRetention`] of the device `local` under `applied`, from the accepted
/// operations of `sources`, whose documents `documents` places.
#[must_use]
pub fn rotation_retention(
    applied: &AppliedAccountCheckpoint,
    sources: &[SourceReduction],
    documents: &DocumentCatalog,
    local: SourceSelectorKey,
) -> RotationRetention {
    let generation = applied.core_generation();
    let own = applied.selector() == local;
    let author = applied.selector().0;
    let accepted: BTreeMap<_, _> = sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .map(|accepted| {
            (
                accepted.operation().unsigned.operation_id,
                accepted.operation(),
            )
        })
        .collect();
    let mut walked = generation;
    let mut next = applied.checkpoint().previous;
    while let Some(operation_id) = next {
        let Some((device, previous_generation, checkpoint)) = accepted
            .get(&operation_id)
            .and_then(|operation| accepted_checkpoint(operation, documents))
        else {
            break;
        };
        // Each rotation opens a generation above the one it supersedes; anything else is not a
        // chain this walk follows.
        if previous_generation >= walked {
            break;
        }
        if own || (previous_generation >= 2 && device != author) {
            return RotationRetention {
                detach_below: if own {
                    generation - 1
                } else {
                    previous_generation
                },
                fallback: Some(RetainedCheckpoint {
                    core_generation: previous_generation,
                    checkpoint,
                }),
            };
        }
        walked = previous_generation;
        next = checkpoint.previous;
    }
    RotationRetention {
        detach_below: if own { generation - 1 } else { 1 },
        fallback: None,
    }
}

/// Whether the device `local` trails under `applied` (the cadence rule of D9): the applied
/// rotating checkpoint is a sibling's, and the device has no fallback, or one two or more
/// generations below it, so it keeps more than about three generations until it rotates itself.
/// Such a device rotates at any backlog. Right after it does, the sibling's fallback is that
/// rotation, one generation below the sibling's next, so the two do not rotate in turn.
#[must_use]
pub fn rotation_trails(
    applied: &AppliedAccountCheckpoint,
    sources: &[SourceReduction],
    documents: &DocumentCatalog,
    local: SourceSelectorKey,
) -> bool {
    applied.selector() != local
        && rotation_retention(applied, sources, documents, local)
            .fallback
            .is_none_or(|fallback| {
                applied
                    .core_generation()
                    .saturating_sub(fallback.core_generation)
                    >= 2
            })
}

/// The author device, account-core generation and body of `operation` when it is an account
/// checkpoint placed in an account core.
fn accepted_checkpoint(
    operation: &SignedOp,
    documents: &DocumentCatalog,
) -> Option<(DeviceId, u32, AccountCheckpoint)> {
    let body = &operation.unsigned.id_body;
    let descriptor = documents
        .descriptor(body.document_id)
        .filter(|descriptor| descriptor.document_kind == DocumentKind::ACCOUNT_CORE)?;
    if body.carrier_kind != DeviceOperationKind::DOMAIN_OPERATION || body.schema_version != 1 {
        return None;
    }
    let payload = decode_canonical_body::<AccountOperationPayload>(body.payload.as_slice()).ok()?;
    if payload.operation_kind != AccountOperationKind::ACCOUNT_CHECKPOINT {
        return None;
    }
    let checkpoint = decode_canonical_body(payload.operation_body.as_slice()).ok()?;
    Some((body.author_device_id, descriptor.generation, checkpoint))
}

struct Candidate {
    operation_id: OperationId,
    selector: SourceSelectorKey,
    source_seq: u64,
    checkpoint: AccountCheckpoint,
    core_generation: u32,
}

/// Rule M (AP-5): the candidate that applies so far, with the reduction it was judged under and
/// the current set its container pins.
struct ApplicableCandidate {
    candidate: Candidate,
    reductions: BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
    current: BTreeSet<OperationId>,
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
/// reduced as it stands. Every input signature is verified.
pub fn reduce_verified_account_sources(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
) -> AccountSourceReductions {
    reduce_account_sources_inner(
        account_id,
        governance,
        chains,
        manifests,
        SourceAdmission::VerifiedInput,
        None,
        &BTreeMap::new(),
        1,
    )
}

/// [`reduce_verified_account_sources`] that also judges rotating checkpoints, each against the container
/// `rotations` holds for its generation. `documents` places every operation's document.
pub fn reduce_verified_account_sources_with_rotation(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    documents: &DocumentCatalog,
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
    anchor_generation: u32,
) -> AccountSourceReductions {
    reduce_account_sources_inner(
        account_id,
        governance,
        chains,
        manifests,
        SourceAdmission::VerifiedInput,
        Some(documents),
        rotations,
        anchor_generation,
    )
}

/// Reduces operations already admitted to durable storage without rechecking their
/// device signatures. `store_admitted` must come only from the local source journal;
/// `chains` can additionally contain untrusted replicated candidates. Only an exact
/// journal copy skips verification, never another signature variant with the same ID.
/// Integrity, manifests, governance, source links, freezes and checkpoints are checked.
#[allow(clippy::too_many_arguments)]
pub fn reduce_store_admitted_account_sources_with_rotation(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    store_admitted: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    documents: &DocumentCatalog,
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
    anchor_generation: u32,
) -> AccountSourceReductions {
    let admitted = store_admitted
        .values()
        .flatten()
        .map(|operation| (operation.unsigned.operation_id, operation))
        .collect();
    reduce_account_sources_inner(
        account_id,
        governance,
        chains,
        manifests,
        SourceAdmission::StoreAdmitted(&admitted),
        Some(documents),
        rotations,
        anchor_generation,
    )
}

#[allow(clippy::too_many_arguments)]
fn reduce_account_sources_inner(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    admission: SourceAdmission<'_>,
    documents: Option<&DocumentCatalog>,
    rotations: &BTreeMap<u32, RotatingCheckpointDocument>,
    anchor_generation: u32,
) -> AccountSourceReductions {
    let mut diagnostics = Vec::new();
    let (mut candidates, unreadable) = documents.map_or_else(
        || (Vec::new(), BTreeSet::new()),
        |documents| checkpoint_candidates(account_id, chains, documents),
    );
    // Rule M (AP-5): judge candidates in ascending rank, keeping the one that applies so far. A
    // higher candidate never lowers what the candidate below it covers, so B is exactly what
    // would apply if C did not exist, and every device holding the same containers agrees.
    candidates.sort_by_key(Candidate::rank);
    let lineage: BTreeMap<OperationId, u32> = candidates
        .iter()
        .map(|candidate| (candidate.operation_id, candidate.core_generation))
        .collect();
    let mut best: Option<ApplicableCandidate> = None;
    for candidate in candidates {
        if candidate.core_generation > anchor_generation.saturating_add(CORE_GENERATION_WINDOW) {
            diagnostics.push(RotationDiagnostic::GenerationBeyondAnchorWindow {
                checkpoint: candidate.operation_id,
            });
            continue;
        }
        if !lineage_holds(&candidate, &lineage, anchor_generation) {
            diagnostics.push(RotationDiagnostic::BrokenLineage {
                checkpoint: candidate.operation_id,
            });
            continue;
        }
        let reductions = reduce_chains(
            account_id,
            governance,
            chains,
            manifests,
            Some(&candidate.checkpoint),
            admission,
        );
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
        let Some(current) = candidate_holds(&candidate, &reductions, &rotation.carried) else {
            diagnostics.push(RotationDiagnostic::MissingCarriedSet {
                checkpoint: candidate.operation_id,
            });
            continue;
        };
        if !head_proofs_hold(&candidate.checkpoint, &reductions, rotation) {
            diagnostics.push(RotationDiagnostic::UnprovenCoveredHead {
                checkpoint: candidate.operation_id,
            });
            continue;
        }
        if let Some(below) = &best
            && !covers_at_least(&candidate.checkpoint, &below.candidate.checkpoint)
        {
            diagnostics.push(RotationDiagnostic::NotMonotone {
                checkpoint: candidate.operation_id,
                below: below.candidate.operation_id,
            });
            continue;
        }
        best = Some(ApplicableCandidate {
            candidate,
            reductions,
            current,
        });
    }
    let Some(ApplicableCandidate {
        candidate,
        reductions,
        mut current,
    }) = best
    else {
        let reductions = reduce_chains(account_id, governance, chains, manifests, None, admission);
        report_unknown_checkpoints(
            account_id,
            governance,
            &unreadable,
            &reductions,
            &mut diagnostics,
        );
        return AccountSourceReductions {
            checkpoint: None,
            reductions,
            diagnostics,
        };
    };
    if let Some(documents) = documents {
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
                                accepted.operation().unsigned.id_body.source_seq <= head.source_seq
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
            if let Ok(profile) = crate::profile::reduce_profile_with_causal(
                account_id,
                &decoded.decoded,
                &decoded.causal_nodes,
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
    report_unknown_checkpoints(
        account_id,
        governance,
        &unreadable,
        &reductions,
        &mut diagnostics,
    );
    current.insert(candidate.operation_id);
    AccountSourceReductions {
        checkpoint: Some(AppliedAccountCheckpoint {
            account_id,
            operation_id: candidate.operation_id,
            selector: candidate.selector,
            checkpoint: candidate.checkpoint,
            core_generation: candidate.core_generation,
            current,
        }),
        reductions,
        diagnostics,
    }
}

/// The rotating checkpoints of `chains`: account checkpoints placed in an account core of
/// generation two or more. One in generation one is never a candidate. An unreadable checkpoint
/// is returned with its selector, not as a candidate, so the reducer can report it under the
/// reductions that finally apply.
fn checkpoint_candidates(
    account_id: AccountId,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    documents: &DocumentCatalog,
) -> (Vec<Candidate>, BTreeSet<(SourceSelectorKey, OperationId)>) {
    let mut candidates = BTreeMap::new();
    let mut unreadable = BTreeSet::new();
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
            let Some(descriptor) = documents.descriptor(body.document_id) else {
                continue;
            };
            if documents.account_id() != account_id
                || descriptor.document_kind != DocumentKind::ACCOUNT_CORE
                || descriptor.partition != 0
                || descriptor.generation < 2
                || descriptor.scope_id != body.scope_id
            {
                continue;
            }
            let payload =
                match decode_canonical_body::<AccountOperationPayload>(body.payload.as_slice()) {
                    Ok(payload) => payload,
                    Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(_)))
                        if payload_names_account_checkpoint(body.payload.as_slice()) =>
                    {
                        unreadable.insert((*selector, operation.unsigned.operation_id));
                        continue;
                    }
                    Err(_) => continue,
                };
            if payload.operation_kind != AccountOperationKind::ACCOUNT_CHECKPOINT {
                continue;
            }
            // The payload decode above already validated this nested body, so an unknown critical
            // field reaches the arm above, never here; every error here is malformed.
            let Ok(checkpoint) =
                decode_canonical_body::<AccountCheckpoint>(payload.operation_body.as_slice())
            else {
                continue;
            };
            let generation = descriptor.generation;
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
    (candidates.into_values().collect(), unreadable)
}

/// Push `UnknownToThisBuild` for each unreadable checkpoint whose author is an active device of
/// the current manifest and whose final source reduction accepts the operation. A removed device,
/// or one whose source does not accept the operation (`FreezeExcluded` included), keeps the silent
/// skip this build had before the diagnostic existed.
fn report_unknown_checkpoints(
    account_id: AccountId,
    governance: &CompleteGovernance,
    unreadable: &BTreeSet<(SourceSelectorKey, OperationId)>,
    reductions: &BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
    diagnostics: &mut Vec<RotationDiagnostic>,
) {
    for (selector, operation_id) in unreadable {
        if !device_is_active(account_id, governance, *selector) {
            continue;
        }
        let accepted = reductions.get(selector).is_some_and(|reduction| {
            reduction.as_ref().is_ok_and(|reduction| {
                reduction
                    .accepted()
                    .iter()
                    .any(|accepted| accepted.operation().unsigned.operation_id == *operation_id)
            })
        });
        if accepted {
            diagnostics.push(RotationDiagnostic::UnknownToThisBuild {
                checkpoint: *operation_id,
            });
        }
    }
}

/// Whether `selector` is an active device of `governance`'s current manifest.
fn device_is_active(
    account_id: AccountId,
    governance: &CompleteGovernance,
    selector: SourceSelectorKey,
) -> bool {
    governance
        .reduction()
        .manifest
        .as_ref()
        .is_ok_and(|manifest| {
            manifest.id_body.account_id == account_id
                && manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|entry| {
                        entry.device_id == selector.0 && entry.device_generation == selector.1
                    })
        })
}

/// Whether a canonical account operation payload names `ACCOUNT_CHECKPOINT`, read from its
/// version and kind prefix before the rest is validated. A checkpoint whose body this build cannot
/// read still names itself, so the reducer reports it instead of skipping it.
fn payload_names_account_checkpoint(bytes: &[u8]) -> bool {
    let Ok((version, rest)) = postcard::take_from_bytes::<WireVersion>(bytes) else {
        return false;
    };
    let Ok((kind, _)) = postcard::take_from_bytes::<AccountOperationKind>(rest) else {
        return false;
    };
    version == WireVersion::new() && kind == AccountOperationKind::ACCOUNT_CHECKPOINT
}

/// Rule G catch-up (L17): the anchor a device reduces under. It is the sticky `anchor` raised by
/// [`hub_core::limits::CORE_GENERATION_CATCH_UP_PER_DAY`] for each whole day between
/// `anchored_at_ms` (when the device last raised it; `None` when unknown) and `now_ms`, so a
/// device that slept through more than [`CORE_GENERATION_WINDOW`] rotations applies its
/// siblings' newest checkpoint again instead of waiting to be paired anew. A checkpoint still
/// passes every other rule: its author's source must accept it, so a revoked or foreign
/// device's checkpoint never applies. The raise never comes within two windows of `u32::MAX`, so
/// a device that caught up can always open a next generation. Rotation authoring keeps the
/// sticky anchor: only reduction looks further.
#[must_use]
pub fn reduction_anchor(anchor: u32, anchored_at_ms: Option<u64>, now_ms: u64) -> u32 {
    const DAY_MS: u64 = 24 * 60 * 60 * 1000;
    let Some(anchored_at_ms) = anchored_at_ms else {
        return anchor;
    };
    let days = now_ms.saturating_sub(anchored_at_ms) / DAY_MS;
    let raise = u32::try_from(days.saturating_mul(u64::from(
        hub_core::limits::CORE_GENERATION_CATCH_UP_PER_DAY,
    )))
    .unwrap_or(u32::MAX);
    let ceiling = u32::MAX - 2 * CORE_GENERATION_WINDOW;
    anchor.max(anchor.saturating_add(raise).min(ceiling))
}

/// Rule G (AP-5): a checkpoint's generation lineage. A checkpoint that names a previous
/// checkpoint applies only when that previous one is held and of a lower generation: a rotation
/// never goes back, and never rests on a checkpoint nobody holds. Every checkpoint, restart
/// included, opens at most [`CORE_GENERATION_WINDOW`] generations above the device's sticky
/// anchor. Gaps stay legal.
///
/// No local state other than the anchor is read, so a device holding only the newest container
/// judges it like a device with full history.
fn lineage_holds(
    candidate: &Candidate,
    lineage: &BTreeMap<OperationId, u32>,
    anchor_generation: u32,
) -> bool {
    if candidate.core_generation > anchor_generation.saturating_add(CORE_GENERATION_WINDOW) {
        return false;
    }
    candidate.checkpoint.previous.is_none_or(|previous| {
        lineage
            .get(&previous)
            .is_some_and(|generation| *generation < candidate.core_generation)
    })
}

/// Rule H (AP-5): every covered head is proven by the container itself. The container carries the
/// head operation at exactly the covered selector and sequence, and the source reduction under the
/// candidate accepts it or froze it out; no local state is read.
fn head_proofs_hold(
    checkpoint: &AccountCheckpoint,
    reductions: &BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
    rotation: &RotatingCheckpointDocument,
) -> bool {
    checkpoint.covered.as_slice().iter().all(|head| {
        let selector = (head.device_id, head.device_generation);
        if rotation.carried.get(&head.operation_id) != Some(&(selector, head.source_seq)) {
            return false;
        }
        reductions.get(&selector).is_some_and(|reduction| {
            reduction.as_ref().is_ok_and(|reduction| {
                reduction
                    .accepted()
                    .iter()
                    .any(|accepted| accepted.operation().unsigned.operation_id == head.operation_id)
                    || reduction.rejected().iter().any(|rejected| {
                        rejected.operation_id == head.operation_id
                            && rejected.reason == SourceRejectionReason::FreezeExcluded
                    })
            })
        })
    })
}

fn reduce_chains(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    checkpoint: Option<&AccountCheckpoint>,
    admission: SourceAdmission<'_>,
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
                admission,
            );
            ((device_id, device_generation), reduction)
        })
        .collect()
}

fn candidate_holds(
    candidate: &Candidate,
    reductions: &BTreeMap<SourceSelectorKey, Result<SourceReduction, SourceReduceError>>,
    carried: &BTreeMap<OperationId, (SourceSelectorKey, u64)>,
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
    // Rule H (AP-5): every proof-only bit must name a covered head.
    let covered_len = candidate.checkpoint.covered.as_slice().len();
    let proof_only = candidate.checkpoint.ext.proof_only.unwrap_or_default();
    if proof_only.validate_against(covered_len).is_err() {
        return None;
    }
    let proof_ids: BTreeSet<_> = proof_only
        .indexes(covered_len)
        .filter_map(|index| {
            candidate
                .checkpoint
                .covered
                .as_slice()
                .get(index)
                .map(|head| head.operation_id)
        })
        .collect();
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
                .filter(|operation| operation.unsigned.id_body.source_seq <= head.source_seq)
                .map(|operation| operation.unsigned.operation_id)
                .filter(|operation_id| !proof_ids.contains(operation_id)),
        );
    }
    // The checkpoint pins exactly the operations its container carries at or below its covered
    // heads, except the proof-only heads, which prove a head and are never current. One that a
    // revocation froze out of its source leaves the current set (D6); any other that its source
    // does not accept makes the checkpoint wait.
    let pinned: BTreeSet<_> = carried
        .iter()
        .filter(|(id, ((device, generation), seq))| {
            !proof_ids.contains(id)
                && candidate
                    .checkpoint
                    .covered_head(*device, *generation)
                    .is_some_and(|head| *seq <= head.source_seq)
        })
        .map(|(id, _)| *id)
        .collect();
    if u64::try_from(pinned.len()).ok() != Some(candidate.checkpoint.current_count)
        || derive_account_checkpoint_current_digest(&pinned) != candidate.checkpoint.current_digest
    {
        return None;
    }
    let mut kept = BTreeSet::new();
    for id in pinned {
        if current.contains(&id) {
            kept.insert(id);
            continue;
        }
        let ((device, generation), _) = carried[&id];
        let frozen_out = reductions
            .get(&(device, generation))
            .and_then(|reduction| reduction.as_ref().ok())
            .is_some_and(|reduction| {
                reduction.rejected().iter().any(|rejected| {
                    rejected.operation_id == id
                        && rejected.reason == SourceRejectionReason::FreezeExcluded
                })
            });
        if !frozen_out {
            return None;
        }
    }
    Some(kept)
}

#[cfg(test)]
#[path = "checkpoint/lineage_tests.rs"]
mod lineage_tests;
