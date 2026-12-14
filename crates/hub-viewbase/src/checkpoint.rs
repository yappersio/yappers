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
//!
//! H22: a selector governance revoked leaves the covered set once its whole accepted history is
//! folded and none of its operations is current: the checkpoint lists it as retired (extension
//! field 3) at its head. A retired selector accepts nothing under that checkpoint, Rule M accepts
//! the retirement in place of coverage, and the entry lives in the retiring checkpoint and its
//! successor only. A selector the previous checkpoint retired accepts nothing under its successor
//! either; one no checkpoint listed is never refused, so records the author never held survive.
//! Once the entry is gone, a device still holding the writer's old records admits them again as
//! uncovered ones: they decide nothing (superseded, or the same as their live copies) and the next
//! rotation retires the writer again. Before retiring, a live sibling re-signs a revoked writer's
//! still-current records under its own selector ([`retirement_adoptions`]).

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    domain::{
        AccountCheckpoint, AccountCheckpointCoveredHead, AccountCheckpointExt,
        AccountCheckpointProofOnlyHeads, AccountOperationPayload,
        derive_account_checkpoint_current_digest,
    },
    governance::SignedOp,
    ids::{AccountId, DeviceId, OperationId},
    limits::{ACCOUNT_CHECKPOINT_RETIRED_HEADS, CORE_GENERATION_WINDOW},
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

/// H22: every device generation complete governance revoked -- an accepted removal froze it and it
/// is neither active nor pending, the evidence pairing and the device roster already trust --
/// with the lowest sequence a removal froze it at. Its source accepts nothing above that sequence.
pub type RevokedSelectors = BTreeMap<SourceSelectorKey, Revocation>;

/// H22: how governance revoked one device generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Revocation {
    /// The lowest sequence a removal froze it at.
    pub frozen_seq: u64,
    /// The logical height of its earliest accepted removal: revocations in the order governance
    /// made them, so retirements that wait for room are listed oldest first.
    pub height: u64,
}

/// The [`RevokedSelectors`] of `governance`.
#[must_use]
pub fn revoked_selectors(governance: &CompleteGovernance) -> RevokedSelectors {
    let reduction = governance.reduction();
    let heights: BTreeMap<_, u64> = reduction
        .accepted
        .iter()
        .map(|node| (node.governance_op_id, node.logical_height))
        .collect();
    reduction
        .devices
        .iter()
        .flat_map(|device| {
            let heights = &heights;
            device
                .generations
                .iter()
                .filter(|generation| !generation.active && !generation.pending)
                .filter_map(move |generation| {
                    let frozen_seq = generation
                        .freezes
                        .iter()
                        .map(|freeze| freeze.frozen_seq)
                        .min()?;
                    let height = generation
                        .freezes
                        .iter()
                        .filter_map(|freeze| heights.get(&freeze.governance_op_id).copied())
                        .min()
                        .unwrap_or(u64::MAX);
                    Some((
                        (device.device_id, generation.device_generation),
                        Revocation { frozen_seq, height },
                    ))
                })
        })
        .collect()
}

/// The selector that signed `operation`.
fn author(operation: &SignedOp) -> SourceSelectorKey {
    let body = &operation.unsigned.id_body;
    (body.author_device_id, body.author_device_generation)
}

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
    /// H22: a checkpoint retires a selector governance has not revoked, below the sequence a
    /// removal froze it at, or while its container still carries one of its operations.
    InvalidRetirement {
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

    /// Whether a store may prune `operation`: a covered operation the rotation superseded, or one
    /// of a selector it retired (H22).
    #[must_use]
    pub fn prunes(&self, operation: &SignedOp) -> bool {
        let body = &operation.unsigned.id_body;
        let at_or_below = |head: &AccountCheckpointCoveredHead| body.source_seq <= head.source_seq;
        body.account_id == self.account_id
            && !self.current.contains(&operation.unsigned.operation_id)
            && (self
                .checkpoint
                .covered_head(body.author_device_id, body.author_device_generation)
                .is_some_and(at_or_below)
                || self
                    .checkpoint
                    .retired_head(body.author_device_id, body.author_device_generation)
                    .is_some_and(at_or_below))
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

/// AL6 current operations at the supplied covered heads. Policies, unknown kinds and
/// legacy contacts are retained; directory selection reads every live incarnation. Original
/// signed Left operations remain current until an authenticated incarnation floor permits
/// retirement; carrying another hash-identified incarnation alone proves no succession.
///
/// H22: a revoked writer's own device records (features, wake state, ring holds) decide nothing
/// and are never current; its read-receipt setting is current only while it is the account's
/// newest. A revoked writer's operation that a live writer re-signed verbatim (same payload bytes,
/// same signed time) is not current either: the copy decides state exactly like it.
#[must_use]
pub fn rotating_current_set(
    sources: &[SourceReduction],
    profile_heads: &[OperationId],
    previous: Option<OperationId>,
    revoked: &RevokedSelectors,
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
        revoked,
    )
}

/// The domain payload of `operation`, when it is a version-one domain operation.
fn domain_payload(operation: &SignedOp) -> Option<&[u8]> {
    let body = &operation.unsigned.id_body;
    (body.carrier_kind == DeviceOperationKind::DOMAIN_OPERATION && body.schema_version == 1)
        .then(|| body.payload.as_slice())
}

/// H22: what makes two domain operations one record: the payload bytes and the signed time.
fn copy_key(operation: &SignedOp) -> Option<(&[u8], u64)> {
    domain_payload(operation).map(|payload| (payload, operation.unsigned.id_body.created_at_ms))
}

/// H22: the account's read-receipt setting among `settings`, chosen as every device chooses it
/// (A8, [`hub_core::read_receipts::choose`]: a replaced choice never wins, then the highest
/// revision, the later signed time, the greater operation id). A retirement adoption's copy of
/// the chosen one names it (`adopts`), so the copy stands for the original.
fn chosen_read_receipts<'a>(
    settings: impl IntoIterator<Item = (&'a SignedOp, hub_core::read_receipts::ReadReceipts)>,
) -> Option<OperationId> {
    let choices: Vec<_> = settings
        .into_iter()
        .map(|(operation, receipts)| hub_core::read_receipts::Choice {
            revision: receipts.revision(),
            created_at_ms: operation.unsigned.id_body.created_at_ms,
            operation_id: operation.unsigned.operation_id,
            supersedes: receipts
                .ext
                .supersedes
                .as_ref()
                .map(|replaced| replaced.as_slice().to_vec())
                .unwrap_or_default(),
            adopts: receipts.ext.adopts,
            enabled: receipts.enabled,
        })
        .collect();
    hub_core::read_receipts::choose(&choices)
        .0
        .map(|choice| choice.operation_id)
}

/// H22: one leave: the Left records of one incarnation with the same signed time and reason. The
/// directory fold reads them as one, so a re-signed copy is the same leave as its original.
type LeaveKey = (
    (hub_core::ids::RoomId, hub_core::ids::RoomOperationId),
    u64,
    u16,
);

/// The Left record a Joined record relists, by its leave when the record is held, else by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RelistClass {
    Leave(LeaveKey),
    Unheld(OperationId),
}

/// What makes two Joined records one: the body without `relists_left`, the signed time, and the
/// leave relisted. A copy that names a re-signed copy of the Left record is the same record.
type JoinedKey = (Vec<u8>, u64, Option<RelistClass>);

/// The directory facts of one account operation.
#[derive(Clone, Debug)]
enum DirectoryFact {
    Joined {
        incarnation: (hub_core::ids::RoomId, hub_core::ids::RoomOperationId),
        at: u64,
        relists: Option<OperationId>,
        stripped: Vec<u8>,
    },
    Left {
        leave: LeaveKey,
    },
}

fn directory_fact(op: &SignedOp, payload: &AccountOperationPayload) -> Option<DirectoryFact> {
    let at = op.unsigned.id_body.created_at_ms;
    let body = payload.operation_body.as_slice();
    if payload.operation_kind == AccountOperationKind::SPACE_DIRECTORY_JOINED {
        let mut joined =
            decode_canonical_body::<hub_core::domain::SpaceDirectoryJoined>(body).ok()?;
        let relists = joined.ext.relists_left.take();
        return Some(DirectoryFact::Joined {
            incarnation: (joined.room_id, joined.membership_operation_id),
            at,
            relists,
            stripped: encode_canonical_body(&joined).ok()?,
        });
    }
    if payload.operation_kind == AccountOperationKind::SPACE_DIRECTORY_LEFT {
        let left = decode_canonical_body::<hub_core::domain::SpaceDirectoryLeft>(body).ok()?;
        return Some(DirectoryFact::Left {
            leave: (
                (left.room_id, left.membership_operation_id),
                at,
                left.reason.code(),
            ),
        });
    }
    None
}

/// The directory facts of a set of operations, and what follows from them for adoption.
struct DirectoryFacts {
    facts: BTreeMap<OperationId, DirectoryFact>,
}

impl DirectoryFacts {
    fn new(decoded: &[(&SignedOp, Option<AccountOperationPayload>)]) -> Self {
        Self {
            facts: decoded
                .iter()
                .filter_map(|(op, payload)| {
                    Some((
                        op.unsigned.operation_id,
                        directory_fact(op, payload.as_ref()?)?,
                    ))
                })
                .collect(),
        }
    }

    fn leave(&self, id: OperationId) -> Option<LeaveKey> {
        match self.facts.get(&id)? {
            DirectoryFact::Left { leave } => Some(*leave),
            DirectoryFact::Joined { .. } => None,
        }
    }

    /// The [`JoinedKey`] of `id`, when it is a Joined record.
    fn joined_key(&self, id: OperationId) -> Option<JoinedKey> {
        let DirectoryFact::Joined {
            at,
            relists,
            stripped,
            ..
        } = self.facts.get(&id)?
        else {
            return None;
        };
        let class = relists.map(|named| {
            self.leave(named)
                .map_or(RelistClass::Unheld(named), RelistClass::Leave)
        });
        Some((stripped.clone(), *at, class))
    }

    /// Every Joined record and the Left record it names.
    fn relists(&self) -> impl Iterator<Item = (OperationId, OperationId)> + '_ {
        self.facts.iter().filter_map(|(id, fact)| match fact {
            DirectoryFact::Joined {
                relists: Some(named),
                ..
            } => Some((*id, *named)),
            _ => None,
        })
    }
}

/// H22: the revoked writers' operations a live writer re-signed, which are no longer current:
/// a live operation with the same payload and signed time; for a Joined record, a live one with
/// the same [`JoinedKey`]. A revoked writer's Left record that a Joined record names stays until
/// some Joined record names a live record of its leave: until then the relisting would end with
/// it.
fn adopted_operations(
    decoded: &[(&SignedOp, Option<AccountOperationPayload>)],
    revoked: &RevokedSelectors,
) -> BTreeSet<OperationId> {
    let is_revoked = |op: &SignedOp| revoked.contains_key(&author(op));
    let facts = DirectoryFacts::new(decoded);
    let live: BTreeSet<OperationId> = decoded
        .iter()
        .filter(|(op, _)| !is_revoked(op))
        .map(|(op, _)| op.unsigned.operation_id)
        .collect();
    let live_copies: BTreeSet<(&[u8], u64)> = decoded
        .iter()
        .filter(|(op, _)| !is_revoked(op))
        .filter_map(|(op, _)| copy_key(op))
        .collect();
    let live_joined: BTreeSet<JoinedKey> =
        live.iter().filter_map(|id| facts.joined_key(*id)).collect();
    let named: BTreeSet<OperationId> = facts.relists().map(|(_, named)| named).collect();
    let relisted_live: BTreeSet<LeaveKey> = facts
        .relists()
        .filter(|(_, named)| live.contains(named))
        .filter_map(|(_, named)| facts.leave(named))
        .collect();
    decoded
        .iter()
        .filter(|(op, _)| is_revoked(op))
        .map(|(op, _)| (*op, op.unsigned.operation_id))
        .filter(|(op, id)| match facts.facts.get(id) {
            Some(DirectoryFact::Joined { .. }) => facts
                .joined_key(*id)
                .is_some_and(|key| live_joined.contains(&key)),
            Some(DirectoryFact::Left { leave }) => {
                copy_key(op).is_some_and(|key| live_copies.contains(&key))
                    && (!named.contains(id) || relisted_live.contains(leave))
            }
            None => copy_key(op).is_some_and(|key| live_copies.contains(&key)),
        })
        .map(|(_, id)| id)
        .collect()
}

fn rotating_current_set_from_operations<'a>(
    operations: impl IntoIterator<Item = &'a SignedOp>,
    profile_heads: &[OperationId],
    previous: Option<OperationId>,
    revoked: &RevokedSelectors,
) -> BTreeSet<OperationId> {
    let decoded: Vec<(&SignedOp, Option<AccountOperationPayload>)> = operations
        .into_iter()
        .map(|op| {
            let payload = domain_payload(op)
                .and_then(|bytes| decode_canonical_body::<AccountOperationPayload>(bytes).ok());
            (op, payload)
        })
        .collect();
    let adopted_ids = adopted_operations(&decoded, revoked);
    let is_revoked = |op: &SignedOp| revoked.contains_key(&author(op));
    // H22: the account's read-receipt setting, which a revoked writer may still hold.
    let latest_receipts = chosen_read_receipts(
        decoded
            .iter()
            .filter(|(op, _)| !adopted_ids.contains(&op.unsigned.operation_id))
            .filter_map(|(op, payload)| {
                let payload = payload.as_ref()?;
                (payload.operation_kind == AccountOperationKind::READ_RECEIPTS)
                    .then(|| {
                        decode_canonical_body::<hub_core::read_receipts::ReadReceipts>(
                            payload.operation_body.as_slice(),
                        )
                        .ok()
                    })
                    .flatten()
                    .map(|receipts| (*op, receipts))
            }),
    );
    let mut current: BTreeSet<_> = profile_heads
        .iter()
        .copied()
        .filter(|id| !adopted_ids.contains(id))
        .collect();
    let mut joined = BTreeMap::<_, ((u64, OperationId), (u64, OperationId))>::new();
    // Each incarnation's newest Left record, every Left record by id, and every Joined record
    // that relists a Left one, by rank: the directory fold's own inputs.
    let mut left = BTreeMap::<_, (u64, OperationId)>::new();
    let mut left_records = BTreeMap::<OperationId, (_, LeaveKey)>::new();
    let mut leaves = BTreeMap::<LeaveKey, (u64, OperationId)>::new();
    let mut relists = Vec::new();
    let mut features = BTreeMap::<(hub_core::ids::DeviceId, u32, u16), (u64, OperationId)>::new();
    let mut wake_reads = BTreeMap::<
        _,
        (
            u64,
            hub_core::ids::RoomOperationId,
            std::cmp::Reverse<OperationId>,
        ),
    >::new();
    for (op, payload) in &decoded {
        let unsigned = &op.unsigned;
        let body = &unsigned.id_body;
        let id = unsigned.operation_id;
        if adopted_ids.contains(&id) {
            continue;
        }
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
                relists.extend(record.ext.relists_left.map(|left| (key, left, id)));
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
                let rank = (body.created_at_ms, id);
                let key = (record.room_id, record.membership_operation_id);
                left.entry(key)
                    .and_modify(|latest| *latest = (*latest).max(rank))
                    .or_insert(rank);
                let leave = (key, body.created_at_ms, record.reason.code());
                left_records.insert(id, (key, leave));
                leaves
                    .entry(leave)
                    .and_modify(|newest| *newest = (*newest).max(rank))
                    .or_insert(rank);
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
            || (kind == AccountOperationKind::PERSONAL_SOUNDS
                && decode_canonical_body::<hub_core::personal_sounds::PersonalSoundLibrary>(
                    payload.operation_body.as_slice(),
                )
                .is_ok())
        {
            // H22: a revoked device's own records decide nothing; its read-receipt setting stays
            // only while it is the account's newest.
            if is_revoked(op)
                && (kind != AccountOperationKind::READ_RECEIPTS || latest_receipts != Some(id))
            {
                continue;
            }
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
    // As the directory folds: an incarnation stays live over its newest Left record when a Joined
    // record relists that record (or a later one); naming one record of a leave relists every
    // record of it. The relisting Joined record with the newest relisted Left stays current with
    // the first and last Joined, or rotation would end the incarnation again.
    let mut relisted = BTreeMap::<_, ((u64, OperationId), OperationId)>::new();
    for (incarnation, named, joined_id) in relists {
        if let Some((named_incarnation, leave)) = left_records.get(&named)
            && *named_incarnation == incarnation
        {
            let rank = &leaves[leave];
            relisted
                .entry(incarnation)
                .and_modify(|best| *best = (*best).max((*rank, joined_id)))
                .or_insert((*rank, joined_id));
        }
    }
    let live = |incarnation: &_| {
        left.get(incarnation).is_none_or(|latest| {
            relisted
                .get(incarnation)
                .is_some_and(|(through, _)| through >= latest)
        })
    };
    // Wake read receipts end with the Space: a room with a LEFT record (a leave, deletion or
    // removal) and no live incarnation keeps none.
    let live_rooms: BTreeSet<_> = joined
        .keys()
        .filter(|incarnation| live(incarnation))
        .map(|(room, _)| *room)
        .collect();
    let departed: BTreeSet<_> = left
        .keys()
        .map(|(room, _)| *room)
        .filter(|room| !live_rooms.contains(room))
        .collect();
    for (incarnation, (first, last)) in &joined {
        if live(incarnation) {
            current.insert(first.1);
            current.insert(last.1);
            if let Some((_, relisting)) = relisted.get(incarnation) {
                current.insert(*relisting);
            }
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

/// H22: what a re-signed relisting Joined record names in `relists_left`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AdoptionRelists {
    /// The payload is re-signed unchanged.
    Unchanged,
    /// The Left copy signed just before this one.
    PreviousCopy,
    /// A Left copy already held.
    Copy(OperationId),
}

/// H22: a revoked writer's still-current operation a live sibling re-signs under its own selector
/// before it retires the writer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetirementAdoption {
    /// The original account-operation payload bytes, re-signed unchanged unless `relists` says
    /// otherwise.
    pub payload: Vec<u8>,
    /// The signed time of the copy: the original's, so the copy decides state exactly like it.
    /// A copy of the account-wide read-receipt setting also names its original (`adopts`), so
    /// the live copy stands for the revoked writer's setting.
    pub created_at_ms: u64,
    /// For a relisting Joined record's copy, the Left copy its `relists_left` names
    /// ([`Self::payload_after`]).
    pub relists: AdoptionRelists,
}

impl RetirementAdoption {
    /// The payload to sign, given the operation id of the adoption signed just before this one.
    /// `None` when a relisting copy has no Left copy to name, or its payload does not decode.
    #[must_use]
    pub fn payload_after(&self, previous: Option<OperationId>) -> Option<Vec<u8>> {
        let named = match self.relists {
            AdoptionRelists::Unchanged => return Some(self.payload.clone()),
            AdoptionRelists::PreviousCopy => previous?,
            AdoptionRelists::Copy(copy) => copy,
        };
        let mut payload = decode_canonical_body::<AccountOperationPayload>(&self.payload).ok()?;
        let mut joined = decode_canonical_body::<hub_core::domain::SpaceDirectoryJoined>(
            payload.operation_body.as_slice(),
        )
        .ok()?;
        joined.ext.relists_left = Some(named);
        payload.operation_body =
            hub_core::domain::AccountOperationBody::new(encode_canonical_body(&joined).ok()?)
                .ok()?;
        encode_canonical_body(&payload).ok()
    }
}

/// H22: the read-receipt setting `bytes` re-signed as the copy of `original`: the same choice,
/// naming the original it adopts. `None` when the payload does not decode.
fn adopting_read_receipts(bytes: &[u8], original: OperationId) -> Option<Vec<u8>> {
    let mut payload = decode_canonical_body::<AccountOperationPayload>(bytes).ok()?;
    let mut receipts = decode_canonical_body::<hub_core::read_receipts::ReadReceipts>(
        payload.operation_body.as_slice(),
    )
    .ok()?;
    receipts.ext.adopts = Some(original);
    payload.operation_body =
        hub_core::domain::AccountOperationBody::new(encode_canonical_body(&receipts).ok()?).ok()?;
    encode_canonical_body(&payload).ok()
}

/// What a record competes with in the folds: Joined and Left records within their incarnation,
/// every other kind (or an undecodable payload) with its own kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum RecordKey {
    Incarnation(u16, hub_core::ids::RoomId, hub_core::ids::RoomOperationId),
    Kind(Option<u16>),
}

/// The [`RecordKey`] of `op` and its account-operation kind.
fn record_key(op: &SignedOp, facts: &DirectoryFacts) -> (Option<AccountOperationKind>, RecordKey) {
    let kind = domain_payload(op)
        .and_then(|bytes| decode_canonical_body::<AccountOperationPayload>(bytes).ok())
        .map(|payload| payload.operation_kind);
    let key = match facts.facts.get(&op.unsigned.operation_id) {
        Some(DirectoryFact::Joined { incarnation, .. }) => RecordKey::Incarnation(
            AccountOperationKind::SPACE_DIRECTORY_JOINED.code(),
            incarnation.0,
            incarnation.1,
        ),
        Some(DirectoryFact::Left { leave }) => RecordKey::Incarnation(
            AccountOperationKind::SPACE_DIRECTORY_LEFT.code(),
            leave.0.0,
            leave.0.1,
        ),
        None => RecordKey::Kind(kind.map(AccountOperationKind::code)),
    };
    (kind, key)
}

/// H22: the operations a live device re-signs so that no revoked writer stays pinned in the
/// covered set by a current operation. Every current operation of a revoked writer is adopted,
/// except:
///
/// - a checkpoint: the previous one leaves the current set at the next rotation;
/// - a profile edit: later edits name it by id in `profile_parents`, so a copy would orphan a
///   sibling's edit written against the original. Its writer stays covered until an edit
///   supersedes it;
/// - a record whose copy would tie with another current record of the same kind (and
///   incarnation) at the same signed time: the folds break such ties by operation id, which a
///   copy changes. Its writer stays covered.
///
/// Both exceptions cost at most one covered slot per such writer and never grow with history:
/// a covered selector is one head, whatever it wrote, and a later profile edit or a later record
/// of the tied kind frees it.
///
/// A Left record that a Joined record relists by id is adopted together with a copy of the
/// newest relisting Joined record (same body and time) whose `relists_left` names the Left copy.
/// The Left copy is the same leave, so the directory reads the same incarnation from any subset
/// of the original pair and its copies. Until the Joined copy exists the revoked Left record stays
/// current, so a pass that wrote only the Left copy plans the Joined copy again on the next one.
#[must_use]
pub fn retirement_adoptions(
    sources: &[SourceReduction],
    profile_heads: &[OperationId],
    previous: Option<OperationId>,
    revoked: &RevokedSelectors,
) -> Vec<RetirementAdoption> {
    if revoked.is_empty() {
        return Vec::new();
    }
    let current = rotating_current_set(sources, profile_heads, previous, revoked);
    let accepted: Vec<&SignedOp> = sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .map(AcceptedSourceOperation::operation)
        .collect();
    let decoded: Vec<(&SignedOp, Option<AccountOperationPayload>)> = accepted
        .iter()
        .map(|op| {
            let payload = domain_payload(op)
                .and_then(|bytes| decode_canonical_body::<AccountOperationPayload>(bytes).ok());
            (*op, payload)
        })
        .collect();
    let facts = DirectoryFacts::new(&decoded);
    let is_revoked = |op: &SignedOp| revoked.contains_key(&author(op));
    let keyed: BTreeMap<OperationId, (Option<AccountOperationKind>, RecordKey)> = accepted
        .iter()
        .map(|op| (op.unsigned.operation_id, record_key(op, &facts)))
        .collect();
    let time = |op: &SignedOp| op.unsigned.id_body.created_at_ms;
    let by_id: BTreeMap<OperationId, &SignedOp> = accepted
        .iter()
        .map(|op| (op.unsigned.operation_id, *op))
        .collect();
    // Current records by key and signed time, for the equal-time guard.
    let mut taken = BTreeMap::<(RecordKey, u64), BTreeSet<OperationId>>::new();
    for op in &accepted {
        let id = op.unsigned.operation_id;
        if current.contains(&id) {
            taken
                .entry((keyed[&id].1, time(op)))
                .or_default()
                .insert(id);
        }
    }
    let ties = |key: RecordKey, at: u64, except: OperationId| {
        taken
            .get(&(key, at))
            .is_some_and(|ids| ids.iter().any(|id| *id != except))
    };
    // The newest Joined record of the same incarnation relisting each Left record.
    let mut relisting = BTreeMap::<OperationId, (u64, OperationId)>::new();
    for (joined_id, named) in facts.relists() {
        let (Some(DirectoryFact::Joined { incarnation, .. }), Some(leave)) =
            (facts.facts.get(&joined_id), facts.leave(named))
        else {
            continue;
        };
        if leave.0 == *incarnation {
            let rank = (time(by_id[&joined_id]), joined_id);
            relisting
                .entry(named)
                .and_modify(|best| *best = (*best).max(rank))
                .or_insert(rank);
        }
    }
    // A live record of each revoked Left record's payload and time: its copy, when one is held.
    let mut live_copy = BTreeMap::<(&[u8], u64), OperationId>::new();
    for op in &accepted {
        if !is_revoked(op)
            && let Some(key) = copy_key(op)
        {
            let id = op.unsigned.operation_id;
            live_copy
                .entry(key)
                .and_modify(|best| *best = (*best).max(id))
                .or_insert(id);
        }
    }
    // Relisting Joined records a pair re-signs: their own copy is that pair's Joined copy.
    let mut paired = BTreeSet::new();
    let mut plans = Vec::new();
    for op in &accepted {
        let id = op.unsigned.operation_id;
        if !current.contains(&id) || Some(id) == previous || !is_revoked(op) {
            continue;
        }
        let Some(bytes) = domain_payload(op) else {
            continue;
        };
        let (kind, key) = keyed[&id];
        // A checkpoint, readable or not, is never re-signed: it would open a rotation.
        if payload_names_account_checkpoint(bytes)
            || kind == Some(AccountOperationKind::PROFILE_SET)
        {
            continue;
        }
        let original = time(op);
        if let Some(DirectoryFact::Left { .. }) = facts.facts.get(&id)
            && let Some((joined_at, joined_id)) = relisting.get(&id)
        {
            let joined = by_id[joined_id];
            let Some(joined_bytes) = domain_payload(joined) else {
                continue;
            };
            let held_copy = copy_key(op).and_then(|key| live_copy.get(&key).copied());
            if (held_copy.is_none() && ties(key, original, id))
                || ties(keyed[joined_id].1, *joined_at, *joined_id)
            {
                continue;
            }
            paired.insert(*joined_id);
            let relists = match held_copy {
                Some(copy) => AdoptionRelists::Copy(copy),
                None => {
                    plans.push(RetirementAdoption {
                        payload: bytes.to_vec(),
                        created_at_ms: original,
                        relists: AdoptionRelists::Unchanged,
                    });
                    AdoptionRelists::PreviousCopy
                }
            };
            plans.push(RetirementAdoption {
                payload: joined_bytes.to_vec(),
                created_at_ms: *joined_at,
                relists,
            });
            continue;
        }
        if ties(key, original, id) {
            continue;
        }
        let payload = if kind == Some(AccountOperationKind::READ_RECEIPTS) {
            let Some(payload) = adopting_read_receipts(bytes, id) else {
                continue;
            };
            payload
        } else {
            bytes.to_vec()
        };
        plans.push(RetirementAdoption {
            payload,
            created_at_ms: original,
            relists: AdoptionRelists::Unchanged,
        });
    }
    // A revoked relisting Joined record a pair re-signs needs no verbatim copy of its own; a
    // Joined copy follows its Left copy directly, so each pair is kept whole.
    let paired_payloads: BTreeSet<(Vec<u8>, u64)> = paired
        .iter()
        .filter_map(|id| Some((domain_payload(by_id[id])?.to_vec(), time(by_id[id]))))
        .collect();
    let mut seen = BTreeSet::new();
    let mut adoptions = Vec::new();
    let mut index = 0;
    while index < plans.len() {
        let plan = &plans[index];
        let pair = plan.relists == AdoptionRelists::Unchanged
            && plans
                .get(index + 1)
                .is_some_and(|next| next.relists == AdoptionRelists::PreviousCopy);
        let group = if pair { 2 } else { 1 };
        let verbatim_of_paired = plan.relists == AdoptionRelists::Unchanged
            && !pair
            && paired_payloads.contains(&(plan.payload.clone(), plan.created_at_ms));
        let fresh = plans[index..index + group]
            .iter()
            .all(|plan| !seen.contains(&(plan.payload.clone(), plan.created_at_ms, plan.relists)));
        if fresh && !verbatim_of_paired {
            for plan in &plans[index..index + group] {
                seen.insert((plan.payload.clone(), plan.created_at_ms, plan.relists));
                adoptions.push(plan.clone());
            }
        }
        index += group;
    }
    adoptions
}

/// The checkpoint body `operation` carries, when it is an account checkpoint.
fn checkpoint_body(operation: &SignedOp) -> Option<AccountCheckpoint> {
    let payload =
        decode_canonical_body::<AccountOperationPayload>(domain_payload(operation)?).ok()?;
    (payload.operation_kind == AccountOperationKind::ACCOUNT_CHECKPOINT)
        .then(|| decode_canonical_body(payload.operation_body.as_slice()).ok())
        .flatten()
}

/// The checkpoint a device holding `sources` under `applied` authors, and the head operation of
/// every covered selector, which the author carries into the new container (rule H). Every
/// selector with a head is covered at it, except a revoked one whose head reaches the sequence a
/// removal froze it at and none of whose operations is current: that one is retired (H22). The
/// entries `applied` itself retired first ride along once more, when they fit. Pins S without the
/// checkpoint's own id; its signed id cannot hash itself. Covered and retired heads share the
/// body bound: when they do not fit, the retirements Rule M does not ask for are listed only as far as
/// they fit, and the rest wait, uncovered, for a later rotation. `None` when no selector has a head, the covered
/// and required retired selectors alone exceed one checkpoint, or the result would not cover
/// `applied` (Rule M).
pub fn prepare_rotating_account_checkpoint(
    applied: Option<&AppliedAccountCheckpoint>,
    sources: &[SourceReduction],
    profile_heads: &[OperationId],
    revoked: &RevokedSelectors,
) -> Option<(AccountCheckpoint, Vec<OperationId>)> {
    let previous = applied.map(AppliedAccountCheckpoint::operation_id);
    let current = rotating_current_set(sources, profile_heads, previous, revoked);
    let pinned: BTreeSet<SourceSelectorKey> = sources
        .iter()
        .flat_map(SourceReduction::accepted)
        .map(AcceptedSourceOperation::operation)
        .filter(|op| current.contains(&op.unsigned.operation_id))
        .map(author)
        .collect();
    let mut covered = Vec::new();
    let mut retired = Vec::new();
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
        let selector = (reduction.device_id(), reduction.device_generation());
        let head = AccountCheckpointCoveredHead {
            device_id: selector.0,
            device_generation: selector.1,
            source_seq,
            operation_id,
        };
        let retires = !pinned.contains(&selector)
            && revoked
                .get(&selector)
                .is_some_and(|revocation| source_seq >= revocation.frozen_seq);
        if retires {
            retired.push(head);
        } else {
            covered.push(head);
        }
    }
    let key = |head: &AccountCheckpointCoveredHead| (head.device_id, head.device_generation);
    retired.sort_by_key(key);
    // Rule M asks for the retirements of selectors `applied` covers; the others may be left out
    // when the body is full. A selector left out is neither covered nor listed, so it is not
    // refused: its records stay as uncovered ones (none is current) and a later rotation lists it.
    let (required, optional): (Vec<_>, Vec<_>) = retired.into_iter().partition(|head| {
        applied.is_some_and(|applied| {
            applied
                .checkpoint
                .covered_head(head.device_id, head.device_generation)
                .is_some()
        })
    });
    let (mut required, mut optional) = (required, optional);
    // The ones that waited longest first: revocations in governance order, so no retirement
    // starves behind later ones while the body is full.
    optional.sort_by_key(|head| {
        (
            revoked
                .get(&key(head))
                .map_or(u64::MAX, |revocation| revocation.height),
            key(head),
        )
    });
    // A checkpoint covers at least one selector; covering a retirable one is always valid.
    if covered.is_empty() {
        covered.extend(required.pop().or_else(|| optional.pop()));
    }
    if covered.is_empty() {
        return None;
    }
    let mut retired = required.clone();
    retired.extend(optional.iter().copied());
    retired.sort_by_key(key);
    covered.sort_by_key(key);
    let mut heads: Vec<_> = covered.iter().map(|head| head.operation_id).collect();
    heads.sort_unstable();
    heads.dedup();
    // The entries `applied` retired first (absent from its own previous checkpoint's list) live
    // through this checkpoint too, so a device that judges this one against the checkpoint below
    // `applied` still finds them.
    let carried: Vec<_> = applied
        .map(|applied| {
            let below = applied.checkpoint.previous.and_then(|previous| {
                sources
                    .iter()
                    .flat_map(SourceReduction::accepted)
                    .map(AcceptedSourceOperation::operation)
                    .find(|op| op.unsigned.operation_id == previous)
                    .and_then(checkpoint_body)
            });
            applied
                .checkpoint
                .retired()
                .iter()
                .filter(|head| {
                    below.as_ref().is_none_or(|below| {
                        below
                            .retired_head(head.device_id, head.device_generation)
                            .is_none()
                    })
                })
                .filter(|head| {
                    let selector = key(head);
                    covered.binary_search_by_key(&selector, key).is_err()
                        && retired.binary_search_by_key(&selector, key).is_err()
                })
                .copied()
                .collect()
        })
        .unwrap_or_default();
    let build = |retired: Vec<AccountCheckpointCoveredHead>| -> Option<AccountCheckpoint> {
        let mut proof_only = AccountCheckpointProofOnlyHeads::default();
        for (index, head) in covered.iter().enumerate() {
            if !current.contains(&head.operation_id) && !proof_only.mark(index) {
                return None;
            }
        }
        let checkpoint = AccountCheckpoint {
            version: WireVersion::new(),
            previous,
            covered: BoundedVec::new(covered.clone()).ok()?,
            current_count: u64::try_from(current.len()).ok()?,
            current_digest: derive_account_checkpoint_current_digest(&current),
            ext: AccountCheckpointExt {
                proof_only: (!proof_only.is_empty()).then_some(proof_only),
                retired: if retired.is_empty() {
                    None
                } else {
                    Some(BoundedVec::new(retired).ok()?)
                },
                ..Default::default()
            },
        };
        // Covered and retired heads share the body bound.
        encode_canonical_body(&checkpoint).ok()?;
        Some(checkpoint)
    };
    let with_carried = {
        let mut all = retired.clone();
        all.extend(carried.iter().copied());
        all.sort_by_key(key);
        all
    };
    let with_optional = |count: usize| {
        let mut listed = required.clone();
        listed.extend(optional.iter().take(count).copied());
        listed.sort_by_key(key);
        (listed.len() <= ACCOUNT_CHECKPOINT_RETIRED_HEADS)
            .then(|| build(listed))
            .flatten()
    };
    let checkpoint = match (!carried.is_empty()
        && with_carried.len() <= ACCOUNT_CHECKPOINT_RETIRED_HEADS)
        .then(|| build(with_carried))
        .flatten()
        .or_else(|| with_optional(optional.len()))
    {
        Some(checkpoint) => checkpoint,
        None => {
            // The body is full: list the most optional retirements that fit, oldest revocation
            // first, so every author leaves out the same ones; the bytes grow with the count.
            let (mut fits, mut over) = (0, optional.len());
            let mut best = with_optional(0)?;
            while fits + 1 < over {
                let middle = fits + (over - fits) / 2;
                match with_optional(middle) {
                    Some(checkpoint) => {
                        fits = middle;
                        best = checkpoint;
                    }
                    None => over = middle,
                }
            }
            best
        }
    };
    if applied.is_some_and(|applied| !covers_at_least(&checkpoint, applied.checkpoint())) {
        return None;
    }
    Some((checkpoint, heads))
}

/// Rule M (AP-5): whether `candidate` covers at least what `below` covers: every head of
/// `below` has a head in `candidate` for the same selector at a greater source sequence, or at
/// the same sequence with the same operation -- covered, or retired (H22). A selector `below`
/// retired is never covered again; one `below` neither covers nor retires asks nothing of
/// `candidate`.
#[must_use]
pub fn covers_at_least(candidate: &AccountCheckpoint, below: &AccountCheckpoint) -> bool {
    below.covered.as_slice().iter().all(|lower| {
        let reaches = |head: &AccountCheckpointCoveredHead| {
            head.source_seq > lower.source_seq
                || (head.source_seq == lower.source_seq && head.operation_id == lower.operation_id)
        };
        candidate
            .covered_head(lower.device_id, lower.device_generation)
            .is_some_and(reaches)
            || candidate
                .retired_head(lower.device_id, lower.device_generation)
                .is_some_and(reaches)
    }) && below.retired().iter().all(|retired| {
        candidate
            .covered_head(retired.device_id, retired.device_generation)
            .is_none()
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
    let revoked = revoked_selectors(governance);
    let (mut candidates, unreadable) = documents.map_or_else(
        || (Vec::new(), BTreeSet::new()),
        |documents| checkpoint_candidates(account_id, chains, documents),
    );
    // Rule M (AP-5): judge candidates in ascending rank, keeping the one that applies so far. A
    // higher candidate never lowers what the candidate below it covers, so B is exactly what
    // would apply if C did not exist, and every device holding the same containers agrees.
    candidates.sort_by_key(Candidate::rank);
    // H22: each held checkpoint's retired selectors, for the refusal of its successor.
    let retired_by: BTreeMap<OperationId, BTreeSet<SourceSelectorKey>> = candidates
        .iter()
        .map(|candidate| {
            (
                candidate.operation_id,
                candidate
                    .checkpoint
                    .retired()
                    .iter()
                    .map(|head| (head.device_id, head.device_generation))
                    .collect(),
            )
        })
        .collect();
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
        let rejected = rejected_selectors(
            &candidate,
            candidate
                .checkpoint
                .previous
                .and_then(|previous| retired_by.get(&previous)),
        );
        let reductions = reduce_chains(
            account_id,
            governance,
            chains,
            manifests,
            Some(&candidate.checkpoint),
            &rejected,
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
        if !retirement_holds(&candidate.checkpoint, &revoked, rotation) {
            diagnostics.push(RotationDiagnostic::InvalidRetirement {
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
        let reductions = reduce_chains(
            account_id,
            governance,
            chains,
            manifests,
            None,
            &BTreeSet::new(),
            admission,
        );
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
                    &revoked,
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

/// H22: every selector `checkpoint` retires is revoked by the complete governance the device
/// trusts, retired at or above the lowest sequence a removal froze it at (so its whole acceptable
/// history is folded), and has no operation in the checkpoint's container (so nothing of it is
/// current). Only signed data is read: the checkpoint, its container and governance.
fn retirement_holds(
    checkpoint: &AccountCheckpoint,
    revoked: &RevokedSelectors,
    rotation: &RotatingCheckpointDocument,
) -> bool {
    let retired = checkpoint.retired();
    if retired.is_empty() {
        return true;
    }
    let carried: BTreeSet<SourceSelectorKey> = rotation
        .carried
        .values()
        .map(|(selector, _)| *selector)
        .collect();
    retired.iter().all(|head| {
        let selector = (head.device_id, head.device_generation);
        revoked
            .get(&selector)
            .is_some_and(|revocation| head.source_seq >= revocation.frozen_seq)
            && !carried.contains(&selector)
    })
}

/// H22: the selectors that accept nothing under `candidate`: those it retires, and those the
/// checkpoint it names as previous retired that it does not cover. A retirement is listed by the
/// checkpoint that retires it and by its successor, so the refusal holds through both and the one
/// after. A selector no checkpoint of the lineage listed is never refused, even when the author
/// left it uncovered: the author may never have held its records, and a sibling that did keeps
/// them until its own rotation folds them.
fn rejected_selectors(
    candidate: &Candidate,
    previous_retired: Option<&BTreeSet<SourceSelectorKey>>,
) -> BTreeSet<SourceSelectorKey> {
    let checkpoint = &candidate.checkpoint;
    let mut rejected: BTreeSet<SourceSelectorKey> = checkpoint
        .retired()
        .iter()
        .map(|head| (head.device_id, head.device_generation))
        .collect();
    rejected.extend(
        previous_retired
            .into_iter()
            .flatten()
            .filter(|selector| checkpoint.covered_head(selector.0, selector.1).is_none()),
    );
    rejected
}

fn reduce_chains(
    account_id: AccountId,
    governance: &CompleteGovernance,
    chains: &BTreeMap<SourceSelectorKey, Vec<SignedOp>>,
    manifests: &ManifestCatalog,
    checkpoint: Option<&AccountCheckpoint>,
    rejected: &BTreeSet<SourceSelectorKey>,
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
            let reduction = if rejected.contains(&(device_id, device_generation)) {
                reduction.map(SourceReduction::into_retired)
            } else {
                reduction
            };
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
