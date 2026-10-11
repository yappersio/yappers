use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

#[cfg(test)]
use std::cell::Cell;

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    governance::{
        DeviceActivatedPayload, DeviceAuthorizedPayload, DeviceRevokedPayload,
        DeviceRevokedWithLanesPayload, GovernanceEnvelope,
    },
    ids::{AccountId, DeviceId, GovernanceOpId, MailboxInboxId, ManifestId, OperationId},
    limits::{ACTIVE_DEVICES, GOVERNANCE_HEADS_PARENTS},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    wire::{GovernanceActionKind, SparseMerkleRoot, WireVersion},
};
use hub_crypto::verify_governance_operation_crypto;

use crate::{
    error::{
        GovernanceBufferReason, GovernanceReduceError, GovernanceRejectionReason, ManifestError,
    },
    manifest_catalog::MAX_MANIFEST_GOVERNANCE_OPERATIONS,
};

pub const MAX_GOVERNANCE_OPERATIONS: usize = 100_000;
pub const MAX_ANCESTRY_STEPS: usize = 10_000_000;
const COMPLETE_GOVERNANCE_ENVELOPE_DIGEST_DOMAIN: &str =
    "hub.complete-governance-envelope-digest.v1";

#[derive(Clone, Copy)]
pub(crate) struct GovernanceLimits {
    pub max_operations: usize,
    pub max_ancestry_steps: usize,
}

impl GovernanceLimits {
    const PRODUCTION: Self = Self {
        max_operations: MAX_GOVERNANCE_OPERATIONS,
        max_ancestry_steps: MAX_ANCESTRY_STEPS,
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedGovernanceNode {
    pub governance_op_id: GovernanceOpId,
    pub logical_height: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferedGovernanceNode {
    pub governance_op_id: GovernanceOpId,
    pub reason: GovernanceBufferReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedGovernanceNode {
    pub governance_op_id: GovernanceOpId,
    pub reason: GovernanceRejectionReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreezeConstraint {
    pub governance_op_id: GovernanceOpId,
    pub frozen_seq: u64,
    pub frozen_head: Option<OperationId>,
    pub relationship_lane_map_root: Option<SparseMerkleRoot>,
    pub room_lane_map_root: Option<SparseMerkleRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceGenerationState {
    pub device_generation: u32,
    pub authorization_ids: Vec<GovernanceOpId>,
    pub selected_authorization_id: Option<GovernanceOpId>,
    pub authorization: Option<DeviceAuthorizedPayload>,
    pub conflicting_authorizations: bool,
    pub conflict_resolved: bool,
    pub freezes: Vec<FreezeConstraint>,
    pub activation_id: Option<GovernanceOpId>,
    pub pending: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceGovernanceState {
    pub device_id: DeviceId,
    pub generations: Vec<DeviceGenerationState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceReduction {
    pub account_id: AccountId,
    pub accepted: Vec<AcceptedGovernanceNode>,
    pub buffered: Vec<BufferedGovernanceNode>,
    pub rejected: Vec<RejectedGovernanceNode>,
    pub governance_heads: Vec<GovernanceOpId>,
    pub mailbox_inbox_id: Option<MailboxInboxId>,
    pub devices: Vec<DeviceGovernanceState>,
    pub manifest: Result<DeviceManifest, ManifestError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompleteGovernance {
    reduction: GovernanceReduction,
    trusted_digests: Arc<BTreeMap<GovernanceOpId, [u8; 32]>>,
}

/// Compact proof that a manifest was produced by complete validated governance.
/// Store mutations must still compare its heads to the current durable frontier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceAuthoritySnapshot {
    manifest: DeviceManifest,
}

impl CompleteGovernance {
    #[must_use]
    pub fn reduction(&self) -> &GovernanceReduction {
        &self.reduction
    }

    pub fn authority_snapshot(&self) -> Result<GovernanceAuthoritySnapshot, ManifestError> {
        Ok(GovernanceAuthoritySnapshot {
            manifest: self.reduction.manifest.clone()?,
        })
    }

    pub(crate) fn trusted_digest(&self, governance_op_id: GovernanceOpId) -> Option<[u8; 32]> {
        self.trusted_digests.get(&governance_op_id).copied()
    }

    #[cfg(test)]
    pub(crate) fn from_test_manifest(account_id: AccountId, manifest: DeviceManifest) -> Self {
        Self {
            reduction: GovernanceReduction {
                account_id,
                accepted: Vec::new(),
                buffered: Vec::new(),
                rejected: Vec::new(),
                governance_heads: Vec::new(),
                mailbox_inbox_id: Some(manifest.id_body.mailbox_inbox_id),
                devices: Vec::new(),
                manifest: Ok(manifest),
            },
            trusted_digests: Arc::new(BTreeMap::new()),
        }
    }
}

impl GovernanceAuthoritySnapshot {
    #[must_use]
    pub fn manifest(&self) -> &DeviceManifest {
        &self.manifest
    }

    #[must_use]
    pub fn account_id(&self) -> AccountId {
        self.manifest.id_body.account_id
    }

    #[must_use]
    pub fn governance_heads(&self) -> &[GovernanceOpId] {
        self.manifest.id_body.governance_heads.as_slice()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompleteGovernanceError {
    #[error(transparent)]
    Reduction(#[from] GovernanceReduceError),
    #[error("governance evidence has unresolved buffered nodes")]
    Buffered,
    #[error("trusted governance catalog does not contain operation: {governance_op_id:?}")]
    TrustedCatalogMissing { governance_op_id: GovernanceOpId },
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GovernanceValidationCounts {
    pub(crate) signature_checks: usize,
    pub(crate) reductions: usize,
}

#[cfg(test)]
thread_local! {
    static VALIDATION_COUNTS: Cell<GovernanceValidationCounts> =
        const { Cell::new(GovernanceValidationCounts { signature_checks: 0, reductions: 0 }) };
}

#[cfg(test)]
pub(crate) fn reset_governance_validation_counts() {
    VALIDATION_COUNTS.set(GovernanceValidationCounts::default());
}

#[cfg(test)]
pub(crate) fn governance_validation_counts() -> GovernanceValidationCounts {
    VALIDATION_COUNTS.get()
}

#[cfg(test)]
fn record_signature_check() {
    let counts = VALIDATION_COUNTS.get();
    VALIDATION_COUNTS.set(GovernanceValidationCounts {
        signature_checks: counts.signature_checks + 1,
        ..counts
    });
}

#[cfg(test)]
fn record_reduction() {
    let counts = VALIDATION_COUNTS.get();
    VALIDATION_COUNTS.set(GovernanceValidationCounts {
        reductions: counts.reductions + 1,
        ..counts
    });
}

#[derive(Clone)]
enum Action {
    Authorize(Box<DeviceAuthorizedPayload>),
    Revoke(DeviceRevokedPayload),
    RevokeWithLanes(DeviceRevokedWithLanesPayload),
    Activate(DeviceActivatedPayload),
}

#[derive(Clone)]
struct Node<'a> {
    envelope: &'a GovernanceEnvelope,
    action: Action,
    digest: Option<[u8; 32]>,
}

#[derive(Clone, Copy)]
struct Revocation {
    governance_op_id: GovernanceOpId,
    frozen_seq: u64,
    frozen_head: Option<OperationId>,
    relationship_lane_map_root: Option<SparseMerkleRoot>,
    room_lane_map_root: Option<SparseMerkleRoot>,
}

#[derive(Clone)]
enum DagStatus {
    Accepted,
    Buffered(Vec<GovernanceOpId>),
    Rejected(GovernanceRejectionReason),
}

pub fn reduce_governance(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<GovernanceReduction, GovernanceReduceError> {
    reduce_governance_with_limits(account_id, operations, GovernanceLimits::PRODUCTION)
}

pub(crate) fn reduce_governance_with_limits(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
    limits: GovernanceLimits,
) -> Result<GovernanceReduction, GovernanceReduceError> {
    reduce_governance_with_admission(
        account_id,
        operations,
        limits,
        GovernanceAdmission::VerifyCrypto,
    )
}

pub(crate) fn reduce_trusted_governance(
    account_id: AccountId,
    operations: &[&GovernanceEnvelope],
) -> Result<GovernanceReduction, GovernanceReduceError> {
    enforce_governance_operation_limit(
        operations.len(),
        GovernanceLimits::PRODUCTION.max_operations,
    )?;
    let (nodes, statuses) = validate_and_dedupe(
        account_id,
        operations.iter().copied(),
        GovernanceAdmission::TrustedCatalog,
    );
    reduce_semantic_governance(account_id, &nodes, statuses, GovernanceLimits::PRODUCTION)
}

#[derive(Clone, Copy)]
enum GovernanceAdmission {
    VerifyCrypto,
    TrustedCatalog,
}

fn reduce_governance_with_admission(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
    limits: GovernanceLimits,
    admission: GovernanceAdmission,
) -> Result<GovernanceReduction, GovernanceReduceError> {
    enforce_governance_operation_limit(operations.len(), limits.max_operations)?;

    let (nodes, statuses) = validate_and_dedupe(account_id, operations.iter(), admission);
    reduce_semantic_governance(account_id, &nodes, statuses, limits)
}

fn reduce_semantic_governance(
    account_id: AccountId,
    nodes: &BTreeMap<GovernanceOpId, Node<'_>>,
    mut statuses: BTreeMap<GovernanceOpId, DagStatus>,
    limits: GovernanceLimits,
) -> Result<GovernanceReduction, GovernanceReduceError> {
    #[cfg(test)]
    record_reduction();
    reduce_dag(nodes, &mut statuses);
    let mut ancestry_steps = 0;
    validate_device_activations(
        nodes,
        &mut statuses,
        limits.max_ancestry_steps,
        &mut ancestry_steps,
    )?;

    let mut accepted_ids: Vec<_> = statuses
        .iter()
        .filter_map(|(id, status)| matches!(status, DagStatus::Accepted).then_some(*id))
        .collect();
    accepted_ids.sort_by_key(|id| (nodes[id].envelope.unsigned.id_body.logical_height, *id));

    let accepted = accepted_ids
        .iter()
        .map(|id| AcceptedGovernanceNode {
            governance_op_id: *id,
            logical_height: nodes[id].envelope.unsigned.id_body.logical_height,
        })
        .collect();
    let buffered = collect_buffered(&statuses);
    let rejected = collect_rejected(&statuses);
    let governance_heads = governance_heads(&accepted_ids, nodes);
    let mailbox_inbox_id = establish_mailbox(&accepted_ids, nodes);
    let devices = reduce_devices(
        &accepted_ids,
        nodes,
        mailbox_inbox_id,
        limits.max_ancestry_steps,
        &mut ancestry_steps,
        None,
    )?;
    let manifest = derive_manifest(
        account_id,
        accepted_ids.len(),
        &governance_heads,
        mailbox_inbox_id,
        &devices,
    );

    Ok(GovernanceReduction {
        account_id,
        accepted,
        buffered,
        rejected,
        governance_heads,
        mailbox_inbox_id,
        devices,
        manifest,
    })
}

fn enforce_governance_operation_limit(
    actual: usize,
    max_operations: usize,
) -> Result<(), GovernanceReduceError> {
    if actual > max_operations {
        return Err(GovernanceReduceError::InputLimit {
            actual,
            limit: max_operations,
        });
    }
    Ok(())
}

fn consume_ancestry_step(
    steps: &mut usize,
    max_ancestry_steps: usize,
) -> Result<(), GovernanceReduceError> {
    *steps = steps
        .checked_add(1)
        .ok_or(GovernanceReduceError::AncestryWorkLimit {
            limit: max_ancestry_steps,
        })?;
    if *steps > max_ancestry_steps {
        return Err(GovernanceReduceError::AncestryWorkLimit {
            limit: max_ancestry_steps,
        });
    }
    Ok(())
}

pub fn validate_complete_governance(
    account_id: AccountId,
    operations: &[GovernanceEnvelope],
) -> Result<CompleteGovernance, CompleteGovernanceError> {
    enforce_governance_operation_limit(
        operations.len(),
        GovernanceLimits::PRODUCTION.max_operations,
    )?;
    let (nodes, statuses) = validate_and_dedupe(
        account_id,
        operations.iter(),
        GovernanceAdmission::VerifyCrypto,
    );
    let reduction =
        reduce_semantic_governance(account_id, &nodes, statuses, GovernanceLimits::PRODUCTION)?;
    if !reduction.buffered.is_empty() {
        return Err(CompleteGovernanceError::Buffered);
    }
    let trusted_digests = reduction
        .accepted
        .iter()
        .map(|accepted| {
            (
                accepted.governance_op_id,
                nodes[&accepted.governance_op_id]
                    .digest
                    .expect("crypto-verified governance envelope has canonical digest"),
            )
        })
        .collect();
    Ok(CompleteGovernance {
        reduction,
        trusted_digests: Arc::new(trusted_digests),
    })
}

/// The most earlier manifests [`historical_manifests`] derives (ADR 0055 plan
/// slice S37d).
pub const MAX_DERIVED_MANIFESTS: usize = 256;

/// The most earlier states [`historical_manifests`] holds at once, waiting or
/// seen: an account whose governance runs wide -- tens of concurrent heads --
/// has far more states than it derives manifests of, and each is kept.
const MAX_DERIVED_STATES: usize = 4 * MAX_DERIVED_MANIFESTS;

/// Every earlier manifest the account of `complete` held that its governance
/// history shows (ADR 0055 plan slice S37d, owner decision 64): the manifest
/// every earlier state of its governance reduces to. A state is a down-set of
/// the accepted operations -- every operation of it with all its parents --
/// whose heads are the manifest's governance heads, a single operation's
/// ancestor closure or several concurrent heads, as a pairing of two devices
/// that each imported the seed leaves. `operations` must be the closure
/// `complete` was validated from. A manifest is a pure function of the
/// governance under its heads, so an operation signed under any of these
/// verifies against its account's history without that manifest ever being
/// fetched. The states are visited from the current one down, one head
/// removed at a time, so the most recent come first; the current manifest is
/// left out.
///
/// Bounded whatever the governance's shape: at most [`MAX_DERIVED_MANIFESTS`]
/// manifests, at most [`MAX_DERIVED_STATES`] states ever generated, each a
/// bitset over the accepted operations, and at most
/// [`MAX_MANIFEST_GOVERNANCE_OPERATIONS`] operations of state reduced in
/// total, checked before a state is reduced or expanded.
#[must_use]
pub fn historical_manifests(
    complete: &CompleteGovernance,
    operations: &[GovernanceEnvelope],
) -> Vec<DeviceManifest> {
    let reduction = complete.reduction();
    let account_id = reduction.account_id;
    let current = reduction
        .manifest
        .as_ref()
        .ok()
        .map(|manifest| manifest.manifest_id);
    let accepted: BTreeSet<GovernanceOpId> = reduction
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let by_id: BTreeMap<GovernanceOpId, &GovernanceEnvelope> = operations
        .iter()
        .filter(|operation| {
            let governance_op_id = operation.unsigned.governance_op_id;
            accepted.contains(&governance_op_id)
                && complete.trusted_digest(governance_op_id).is_some()
        })
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect();
    // The accepted operations by index, each with its parents' indices.
    let nodes: Vec<&GovernanceEnvelope> = by_id.values().copied().collect();
    let index: BTreeMap<GovernanceOpId, usize> = by_id
        .keys()
        .enumerate()
        .map(|(position, governance_op_id)| (*governance_op_id, position))
        .collect();
    let parents: Vec<Vec<usize>> = nodes
        .iter()
        .map(|operation| {
            operation
                .unsigned
                .id_body
                .parents
                .as_slice()
                .iter()
                .filter_map(|parent| index.get(parent).copied())
                .collect()
        })
        .collect();

    let whole = StateBits::full(nodes.len());
    let mut seen: BTreeSet<StateBits> = BTreeSet::from([whole.clone()]);
    let mut states: VecDeque<StateBits> = VecDeque::from([whole]);
    let mut known: BTreeSet<ManifestId> = current.into_iter().collect();
    let mut manifests = Vec::new();
    let mut work = 0_usize;
    while let Some(state) = states.pop_front() {
        if manifests.len() >= MAX_DERIVED_MANIFESTS {
            break;
        }
        let members: Vec<usize> = state.members().collect();
        if work.saturating_add(members.len()) > MAX_MANIFEST_GOVERNANCE_OPERATIONS {
            break;
        }
        work += members.len();
        // Every earlier state: this one without one of its heads.
        if seen.len() < MAX_DERIVED_STATES {
            let mut has_child = StateBits::empty(nodes.len());
            for member in &members {
                for parent in &parents[*member] {
                    has_child.insert(*parent);
                }
            }
            for head in members
                .iter()
                .filter(|member| !has_child.contains(**member))
            {
                if seen.len() >= MAX_DERIVED_STATES {
                    break;
                }
                let mut earlier = state.clone();
                earlier.remove(*head);
                if !earlier.is_empty() && seen.insert(earlier.clone()) {
                    states.push_back(earlier);
                }
            }
        }
        let closure: Vec<&GovernanceEnvelope> =
            members.iter().map(|member| nodes[*member]).collect();
        let Ok(prefix) = reduce_trusted_governance(account_id, &closure) else {
            continue;
        };
        if !prefix.rejected.is_empty() || !prefix.buffered.is_empty() {
            continue;
        }
        let Ok(manifest) = prefix.manifest else {
            continue;
        };
        if known.insert(manifest.manifest_id) {
            manifests.push(manifest);
        }
    }
    manifests
}

/// One state [`historical_manifests`] visits: a set of accepted operations,
/// by index, one bit each.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct StateBits(Vec<u64>);

impl StateBits {
    fn empty(len: usize) -> Self {
        Self(vec![0; len.div_ceil(64)])
    }

    fn full(len: usize) -> Self {
        let mut bits = Self::empty(len);
        for position in 0..len {
            bits.insert(position);
        }
        bits
    }

    fn insert(&mut self, position: usize) {
        self.0[position / 64] |= 1 << (position % 64);
    }

    fn remove(&mut self, position: usize) {
        self.0[position / 64] &= !(1 << (position % 64));
    }

    fn contains(&self, position: usize) -> bool {
        self.0[position / 64] & (1 << (position % 64)) != 0
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    fn members(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(word_index, word)| {
            (0..64)
                .filter(move |bit| word & (1 << bit) != 0)
                .map(move |bit| word_index * 64 + bit)
        })
    }
}

pub(crate) fn validate_complete_trusted_governance(
    account_id: AccountId,
    operations: &[&GovernanceEnvelope],
    trusted_catalogs: &[&CompleteGovernance],
) -> Result<CompleteGovernance, CompleteGovernanceError> {
    let mut trusted_digests = BTreeMap::new();
    for operation in operations {
        let governance_op_id = operation.unsigned.governance_op_id;
        let digest = complete_governance_envelope_digest(operation)
            .ok_or(CompleteGovernanceError::TrustedCatalogMissing { governance_op_id })?;
        if !trusted_catalogs
            .iter()
            .any(|catalog| catalog.trusted_digest(governance_op_id) == Some(digest))
        {
            return Err(CompleteGovernanceError::TrustedCatalogMissing { governance_op_id });
        }
        trusted_digests.insert(governance_op_id, digest);
    }

    let reduction = reduce_trusted_governance(account_id, operations)?;
    if !reduction.buffered.is_empty() {
        return Err(CompleteGovernanceError::Buffered);
    }
    Ok(CompleteGovernance {
        reduction,
        trusted_digests: Arc::new(trusted_digests),
    })
}

fn validate_and_dedupe<'a>(
    account_id: AccountId,
    operations: impl IntoIterator<Item = &'a GovernanceEnvelope>,
    admission: GovernanceAdmission,
) -> (
    BTreeMap<GovernanceOpId, Node<'a>>,
    BTreeMap<GovernanceOpId, DagStatus>,
) {
    let mut grouped: BTreeMap<GovernanceOpId, Vec<&'a GovernanceEnvelope>> = BTreeMap::new();
    for operation in operations {
        grouped
            .entry(operation.unsigned.governance_op_id)
            .or_default()
            .push(operation);
    }

    // Select the authorization's key before deduplication. Otherwise an unrelated
    // key can sign the same activation body/id and win the first-copy choice,
    // making acceptance depend on arrival order even when the valid copy exists.
    let known_ids: BTreeSet<_> = grouped.keys().copied().collect();
    let authorization_bindings: BTreeMap<_, _> = grouped
        .iter()
        .filter_map(|(id, copies)| {
            copies.iter().find_map(|operation| {
                if !matches!(
                    operation.signer,
                    hub_core::governance::GovernanceSigner::Root
                ) || operation.unsigned.id_body.account_id != account_id
                    || operation.unsigned.id_body.action_kind != GovernanceActionKind::AUTHORIZE
                    || operation.unsigned.id_body.action_schema_version != 2
                    || operation.validate_integrity().is_err()
                {
                    return None;
                }
                let payload: DeviceAuthorizedPayload =
                    decode_canonical_body(operation.unsigned.id_body.action_payload.as_slice())
                        .ok()?;
                Some((*id, payload))
            })
        })
        .collect();
    let mut nodes = BTreeMap::new();
    let mut statuses = BTreeMap::new();
    for (id, copies) in grouped {
        let mut valid = None;
        let mut saw_wrong_account = false;
        let mut saw_wrong_activation_key = false;
        for operation in copies {
            if operation.unsigned.id_body.account_id != account_id {
                saw_wrong_account = true;
                continue;
            }
            if let hub_core::governance::GovernanceSigner::Device { signing_public_key } =
                operation.signer
            {
                let payload = decode_canonical_body::<DeviceActivatedPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .ok();
                if payload.as_ref().is_none_or(|payload| {
                    known_ids.contains(&payload.authorization_op_id)
                        && authorization_bindings
                            .get(&payload.authorization_op_id)
                            .is_none_or(|authorization| {
                                authorization.signing_public_key != signing_public_key
                                    || authorization.device_id != payload.device_id
                                    || authorization.device_generation != payload.device_generation
                            })
                }) {
                    saw_wrong_activation_key = true;
                    continue;
                }
            }
            if matches!(admission, GovernanceAdmission::VerifyCrypto) && {
                #[cfg(test)]
                record_signature_check();
                verify_governance_operation_crypto(account_id, operation).is_err()
            } {
                continue;
            }
            if let Some(action) = decode_action(operation) {
                let digest = if matches!(admission, GovernanceAdmission::VerifyCrypto) {
                    let Some(digest) = complete_governance_envelope_digest(operation) else {
                        continue;
                    };
                    Some(digest)
                } else {
                    None
                };
                valid = Some(Node {
                    envelope: operation,
                    action,
                    digest,
                });
                break;
            }
        }
        if let Some(node) = valid {
            nodes.insert(id, node);
        } else {
            let reason = if saw_wrong_account {
                GovernanceRejectionReason::WrongAccount
            } else if saw_wrong_activation_key {
                GovernanceRejectionReason::InvalidActivation
            } else {
                GovernanceRejectionReason::InvalidCryptography
            };
            statuses.insert(id, DagStatus::Rejected(reason));
        }
    }
    (nodes, statuses)
}

pub(crate) fn complete_governance_envelope_digest(
    operation: &GovernanceEnvelope,
) -> Option<[u8; 32]> {
    let bytes = encode_canonical_body(operation).ok()?;
    Some(blake3::derive_key(
        COMPLETE_GOVERNANCE_ENVELOPE_DIGEST_DOMAIN,
        &bytes,
    ))
}

fn decode_action(operation: &GovernanceEnvelope) -> Option<Action> {
    let body = &operation.unsigned.id_body;
    if body.action_kind == GovernanceActionKind::AUTHORIZE {
        decode_canonical_body(body.action_payload.as_slice())
            .ok()
            .map(Box::new)
            .map(Action::Authorize)
    } else if body.action_kind == GovernanceActionKind::REVOKE {
        decode_canonical_body(body.action_payload.as_slice())
            .ok()
            .map(Action::Revoke)
    } else if body.action_kind == GovernanceActionKind::DEVICE_ACTIVATED {
        decode_canonical_body(body.action_payload.as_slice())
            .ok()
            .map(Action::Activate)
    } else {
        decode_canonical_body(body.action_payload.as_slice())
            .ok()
            .map(Action::RevokeWithLanes)
    }
}

/// Device signatures confer only possession. Authority comes from the selected
/// schema-2 authorization in this node's causal past, before any generation freeze.
fn validate_device_activations(
    nodes: &BTreeMap<GovernanceOpId, Node<'_>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
    max_ancestry_steps: usize,
    steps: &mut usize,
) -> Result<(), GovernanceReduceError> {
    let mut ordered: Vec<_> = nodes.keys().copied().collect();
    ordered.sort_by_key(|id| (nodes[id].envelope.unsigned.id_body.logical_height, *id));
    for id in ordered {
        if !matches!(statuses.get(&id), Some(DagStatus::Accepted)) {
            continue;
        }
        if let Some(parent) = nodes[&id]
            .envelope
            .unsigned
            .id_body
            .parents
            .as_slice()
            .iter()
            .find(|parent| matches!(statuses.get(parent), Some(DagStatus::Rejected(_))))
        {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidParent { parent: *parent }),
            );
            continue;
        }
        let Action::Activate(payload) = &nodes[&id].action else {
            continue;
        };
        let hub_core::governance::GovernanceSigner::Device { signing_public_key } =
            nodes[&id].envelope.signer
        else {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidActivation),
            );
            continue;
        };
        let mut causal = BTreeSet::new();
        let mut pending = nodes[&id]
            .envelope
            .unsigned
            .id_body
            .parents
            .as_slice()
            .to_vec();
        while let Some(parent) = pending.pop() {
            if !causal.insert(parent) {
                continue;
            }
            consume_ancestry_step(steps, max_ancestry_steps)?;
            pending.extend(nodes[&parent].envelope.unsigned.id_body.parents.as_slice());
        }
        let causal_ids: Vec<_> = causal.into_iter().collect();
        let mailbox = establish_mailbox(&causal_ids, nodes);
        let devices = reduce_devices(
            &causal_ids,
            nodes,
            mailbox,
            max_ancestry_steps,
            steps,
            Some(payload.device_id),
        )?;
        let selected = devices
            .iter()
            .find(|device| device.device_id == payload.device_id)
            .and_then(|device| device.generations.last());
        let valid = selected.is_some_and(|generation| {
            generation.device_generation == payload.device_generation
                && !generation.conflicting_authorizations
                && generation.freezes.is_empty()
                && generation.selected_authorization_id == Some(payload.authorization_op_id)
                && generation
                    .authorization
                    .as_ref()
                    .is_some_and(|authorization| {
                        authorization.signing_public_key == signing_public_key
                    })
                && nodes[&payload.authorization_op_id]
                    .envelope
                    .unsigned
                    .id_body
                    .action_schema_version
                    == 2
        });
        if !valid {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidActivation),
            );
        }
    }
    Ok(())
}

fn reduce_dag(
    nodes: &BTreeMap<GovernanceOpId, Node<'_>>,
    statuses: &mut BTreeMap<GovernanceOpId, DagStatus>,
) {
    let all_ids: BTreeSet<_> = nodes.keys().chain(statuses.keys()).copied().collect();
    let mut ordered_ids: Vec<_> = nodes.keys().copied().collect();
    ordered_ids.sort_by_key(|id| (nodes[id].envelope.unsigned.id_body.logical_height, *id));

    for id in ordered_ids {
        let body = &nodes[&id].envelope.unsigned.id_body;
        if let Some(parent) = body
            .parents
            .as_slice()
            .iter()
            .filter(|parent| matches!(statuses.get(parent), Some(DagStatus::Rejected(_))))
            .min()
        {
            statuses.insert(
                id,
                DagStatus::Rejected(GovernanceRejectionReason::InvalidParent { parent: *parent }),
            );
            continue;
        }

        let mut missing: Vec<_> = body
            .parents
            .as_slice()
            .iter()
            .filter(|parent| !all_ids.contains(parent))
            .copied()
            .collect();
        missing.extend(
            body.parents
                .as_slice()
                .iter()
                .filter(|parent| matches!(statuses.get(parent), Some(DagStatus::Buffered(_))))
                .copied(),
        );
        missing.sort_unstable();
        missing.dedup();
        if !missing.is_empty() {
            statuses.insert(id, DagStatus::Buffered(missing));
            continue;
        }

        let expected = if body.parents.is_empty() {
            Some(0)
        } else {
            body.parents
                .as_slice()
                .iter()
                .filter_map(|parent| nodes.get(parent))
                .map(|parent| parent.envelope.unsigned.id_body.logical_height)
                .max()
                .and_then(|height| height.checked_add(1))
        };
        let status = match expected {
            Some(expected) if expected != body.logical_height => {
                DagStatus::Rejected(GovernanceRejectionReason::InvalidLogicalHeight {
                    expected,
                    actual: body.logical_height,
                })
            }
            None => DagStatus::Rejected(GovernanceRejectionReason::LogicalHeightOverflow),
            Some(_) => {
                let invalid_parent = body
                    .parents
                    .as_slice()
                    .iter()
                    .find(|parent| !matches!(statuses.get(parent), Some(DagStatus::Accepted)));
                if let Some(parent) = invalid_parent {
                    DagStatus::Rejected(GovernanceRejectionReason::InvalidParent {
                        parent: *parent,
                    })
                } else {
                    DagStatus::Accepted
                }
            }
        };
        statuses.insert(id, status);
    }
}

fn collect_buffered(statuses: &BTreeMap<GovernanceOpId, DagStatus>) -> Vec<BufferedGovernanceNode> {
    statuses
        .iter()
        .filter_map(|(id, status)| match status {
            DagStatus::Buffered(missing) => Some(BufferedGovernanceNode {
                governance_op_id: *id,
                reason: GovernanceBufferReason::MissingParents(missing.clone()),
            }),
            _ => None,
        })
        .collect()
}

fn collect_rejected(statuses: &BTreeMap<GovernanceOpId, DagStatus>) -> Vec<RejectedGovernanceNode> {
    statuses
        .iter()
        .filter_map(|(id, status)| match status {
            DagStatus::Rejected(reason) => Some(RejectedGovernanceNode {
                governance_op_id: *id,
                reason: reason.clone(),
            }),
            _ => None,
        })
        .collect()
}

fn governance_heads(
    accepted_ids: &[GovernanceOpId],
    nodes: &BTreeMap<GovernanceOpId, Node<'_>>,
) -> Vec<GovernanceOpId> {
    let mut heads: BTreeSet<_> = accepted_ids.iter().copied().collect();
    for id in accepted_ids {
        for parent in nodes[id].envelope.unsigned.id_body.parents.as_slice() {
            heads.remove(parent);
        }
    }
    heads.into_iter().collect()
}

fn establish_mailbox(
    accepted_ids: &[GovernanceOpId],
    nodes: &BTreeMap<GovernanceOpId, Node<'_>>,
) -> Option<MailboxInboxId> {
    accepted_ids
        .iter()
        .filter_map(|id| match &nodes[id].action {
            Action::Authorize(payload)
                if nodes[id].envelope.unsigned.id_body.logical_height == 0 =>
            {
                Some((*id, payload.mailbox_inbox_id))
            }
            _ => None,
        })
        .min_by_key(|(id, _)| *id)
        .map(|(_, mailbox)| mailbox)
}

fn reduce_devices(
    accepted_ids: &[GovernanceOpId],
    nodes: &BTreeMap<GovernanceOpId, Node<'_>>,
    mailbox: Option<MailboxInboxId>,
    max_ancestry_steps: usize,
    work: &mut usize,
    only_device: Option<DeviceId>,
) -> Result<Vec<DeviceGovernanceState>, GovernanceReduceError> {
    let Some(mailbox) = mailbox else {
        return Ok(Vec::new());
    };
    let accepted: BTreeSet<_> = accepted_ids.iter().copied().collect();
    let mut reachability = Reachability::new(nodes, &accepted, max_ancestry_steps);
    reachability.steps = *work;
    let mut authorizations: BTreeMap<
        (DeviceId, u32),
        Vec<(GovernanceOpId, DeviceAuthorizedPayload)>,
    > = BTreeMap::new();
    let mut revocations: BTreeMap<(DeviceId, u32), Vec<Revocation>> = BTreeMap::new();
    for id in accepted_ids {
        match &nodes[id].action {
            Action::Authorize(payload)
                if payload.mailbox_inbox_id == mailbox
                    && only_device.is_none_or(|device| device == payload.device_id) =>
            {
                authorizations
                    .entry((payload.device_id, payload.device_generation))
                    .or_default()
                    .push((*id, payload.as_ref().clone()));
            }
            Action::Revoke(payload)
                if only_device.is_none_or(|device| device == payload.device_id) =>
            {
                revocations
                    .entry((payload.device_id, payload.device_generation))
                    .or_default()
                    .push(Revocation {
                        governance_op_id: *id,
                        frozen_seq: payload.frozen_seq,
                        frozen_head: payload.frozen_head,
                        relationship_lane_map_root: None,
                        room_lane_map_root: None,
                    });
            }
            Action::RevokeWithLanes(payload)
                if only_device.is_none_or(|device| device == payload.device_id) =>
            {
                revocations
                    .entry((payload.device_id, payload.device_generation))
                    .or_default()
                    .push(Revocation {
                        governance_op_id: *id,
                        frozen_seq: payload.frozen_seq,
                        frozen_head: payload.frozen_head,
                        relationship_lane_map_root: Some(payload.relationship_lane_map_root),
                        room_lane_map_root: payload.room_lane_map_root,
                    });
            }
            Action::Authorize(_)
            | Action::Activate(_)
            | Action::Revoke(_)
            | Action::RevokeWithLanes(_) => {}
        }
    }

    let device_ids: BTreeSet<_> = authorizations.keys().map(|key| key.0).collect();
    let mut devices = Vec::new();
    for device_id in device_ids {
        let mut generations = Vec::new();
        let mut prior_evidence = Vec::new();
        let mut expected_generation = 1_u32;
        loop {
            let Some(candidates) = authorizations.get(&(device_id, expected_generation)) else {
                break;
            };
            let mut eligible = Vec::new();
            for candidate in candidates {
                if reachability.contains_all_ancestors(candidate.0, &prior_evidence)? {
                    eligible.push(candidate.clone());
                }
            }
            if eligible.is_empty() {
                break;
            }

            let effectful = generation_roots(&eligible, &mut reachability)?;
            let frontier = &effectful;
            let authorization_ids: Vec<_> = effectful.iter().map(|(id, _)| *id).collect();
            let identical = frontier.windows(2).all(|pair| pair[0].1 == pair[1].1);
            let (selected_authorization_id, authorization, conflicting_authorizations) =
                if identical {
                    let selected = frontier.iter().min_by_key(|(id, _)| *id).expect("nonempty");
                    (Some(selected.0), Some(selected.1.clone()), false)
                } else {
                    (None, None, true)
                };

            let mut freezes = Vec::new();
            for revocation in revocations
                .get(&(device_id, expected_generation))
                .into_iter()
                .flatten()
            {
                let mut stateful = false;
                for (authorize_id, _) in &effectful {
                    if !reachability.is_ancestor(revocation.governance_op_id, *authorize_id)? {
                        stateful = true;
                        break;
                    }
                }
                if stateful {
                    freezes.push(FreezeConstraint {
                        governance_op_id: revocation.governance_op_id,
                        frozen_seq: revocation.frozen_seq,
                        frozen_head: revocation.frozen_head,
                        relationship_lane_map_root: revocation.relationship_lane_map_root,
                        room_lane_map_root: revocation.room_lane_map_root,
                    });
                }
            }
            let mut conflict_resolved = !conflicting_authorizations;
            if !conflict_resolved {
                for freeze in &freezes {
                    if reachability
                        .contains_all_ancestors(freeze.governance_op_id, &authorization_ids)?
                    {
                        conflict_resolved = true;
                        break;
                    }
                }
            }

            prior_evidence.extend(eligible.iter().map(|(id, _)| *id));
            prior_evidence.extend(freezes.iter().map(|freeze| freeze.governance_op_id));
            prior_evidence.sort_unstable();
            prior_evidence.dedup();
            let activation_id = selected_authorization_id.and_then(|authorization_id| {
                accepted_ids
                    .iter()
                    .copied()
                    .filter(|id| {
                        matches!(&nodes[id].action, Action::Activate(payload)
                        if payload.device_id == device_id
                            && payload.device_generation == expected_generation
                            && payload.authorization_op_id == authorization_id)
                    })
                    .min()
            });
            generations.push(DeviceGenerationState {
                device_generation: expected_generation,
                authorization_ids,
                selected_authorization_id,
                authorization,
                conflicting_authorizations,
                conflict_resolved,
                freezes,
                activation_id,
                pending: false,
                active: false,
            });
            if generations
                .last()
                .is_some_and(|generation| generation.freezes.is_empty())
            {
                break;
            }
            let Some(next) = expected_generation.checked_add(1) else {
                break;
            };
            expected_generation = next;
        }

        if let Some(last) = generations.last_mut() {
            let eligible = last.authorization.is_some()
                && !last.conflicting_authorizations
                && last.freezes.is_empty();
            let requires_activation = last
                .selected_authorization_id
                .is_some_and(|id| nodes[&id].envelope.unsigned.id_body.action_schema_version == 2);
            last.pending = eligible && requires_activation && last.activation_id.is_none();
            last.active = eligible && (!requires_activation || last.activation_id.is_some());
        }
        if !generations.is_empty() {
            devices.push(DeviceGovernanceState {
                device_id,
                generations,
            });
        }
    }
    *work = reachability.steps;
    Ok(devices)
}

fn generation_roots(
    candidates: &[(GovernanceOpId, DeviceAuthorizedPayload)],
    reachability: &mut Reachability<'_, '_>,
) -> Result<Vec<(GovernanceOpId, DeviceAuthorizedPayload)>, GovernanceReduceError> {
    let candidate_ids: BTreeSet<_> = candidates.iter().map(|(id, _)| *id).collect();
    let mut roots = Vec::new();
    for candidate in candidates {
        if !reachability.has_any_ancestor_in(candidate.0, &candidate_ids)? {
            roots.push(candidate.clone());
        }
    }
    Ok(roots)
}

struct Reachability<'nodes, 'operation> {
    nodes: &'nodes BTreeMap<GovernanceOpId, Node<'operation>>,
    accepted: &'nodes BTreeSet<GovernanceOpId>,
    steps: usize,
    max_steps: usize,
}

impl<'nodes, 'operation> Reachability<'nodes, 'operation> {
    fn new(
        nodes: &'nodes BTreeMap<GovernanceOpId, Node<'operation>>,
        accepted: &'nodes BTreeSet<GovernanceOpId>,
        max_steps: usize,
    ) -> Self {
        Self {
            nodes,
            accepted,
            steps: 0,
            max_steps,
        }
    }

    fn is_ancestor(
        &mut self,
        ancestor: GovernanceOpId,
        descendant: GovernanceOpId,
    ) -> Result<bool, GovernanceReduceError> {
        if ancestor == descendant {
            return Ok(false);
        }
        self.walk_ancestors(descendant, |parent| parent == ancestor)
    }

    fn has_any_ancestor_in(
        &mut self,
        descendant: GovernanceOpId,
        candidates: &BTreeSet<GovernanceOpId>,
    ) -> Result<bool, GovernanceReduceError> {
        self.walk_ancestors(descendant, |parent| candidates.contains(&parent))
    }

    fn contains_all_ancestors(
        &mut self,
        descendant: GovernanceOpId,
        required: &[GovernanceOpId],
    ) -> Result<bool, GovernanceReduceError> {
        if required.is_empty() {
            return Ok(true);
        }
        let required: BTreeSet<_> = required.iter().copied().collect();
        let mut found = BTreeSet::new();
        self.walk_ancestors(descendant, |parent| {
            if required.contains(&parent) {
                found.insert(parent);
            }
            found.len() == required.len()
        })?;
        Ok(found.len() == required.len())
    }

    fn walk_ancestors(
        &mut self,
        descendant: GovernanceOpId,
        mut visit: impl FnMut(GovernanceOpId) -> bool,
    ) -> Result<bool, GovernanceReduceError> {
        let mut pending = vec![descendant];
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            consume_ancestry_step(&mut self.steps, self.max_steps)?;
            for parent in self.nodes[&id].envelope.unsigned.id_body.parents.as_slice() {
                if visit(*parent) {
                    return Ok(true);
                }
                if self.accepted.contains(parent) {
                    pending.push(*parent);
                }
            }
        }
        Ok(false)
    }
}

fn derive_manifest(
    account_id: AccountId,
    accepted_count: usize,
    governance_heads: &[GovernanceOpId],
    mailbox: Option<MailboxInboxId>,
    devices: &[DeviceGovernanceState],
) -> Result<DeviceManifest, ManifestError> {
    let mailbox_inbox_id = mailbox.ok_or(ManifestError::MissingMailbox)?;
    if governance_heads.len() > GOVERNANCE_HEADS_PARENTS {
        return Err(ManifestError::TooManyGovernanceHeads {
            actual: governance_heads.len(),
            limit: GOVERNANCE_HEADS_PARENTS,
        });
    }
    let generation =
        u32::try_from(accepted_count).map_err(|_| ManifestError::GenerationOverflow)?;
    let mut active_devices = Vec::new();
    for device in devices {
        let Some(generation_state) = device.generations.last() else {
            continue;
        };
        if generation_state.conflicting_authorizations && !generation_state.conflict_resolved {
            return Err(ManifestError::ConflictingAuthorization);
        }
        if !generation_state.active {
            continue;
        }
        let authorization = generation_state
            .authorization
            .as_ref()
            .expect("active generation has authorization");
        active_devices.push(ActiveDeviceEntry {
            device_id: device.device_id,
            device_generation: generation_state.device_generation,
            signing_public_key: authorization.signing_public_key,
            encryption_public_key: authorization.encryption_public_key,
            iroh_endpoint_id: authorization.iroh_endpoint_id,
        });
    }
    if active_devices.is_empty() {
        return Err(ManifestError::ZeroActiveDevices);
    }
    if active_devices.len() > ACTIVE_DEVICES {
        return Err(ManifestError::TooManyActiveDevices {
            actual: active_devices.len(),
            limit: ACTIVE_DEVICES,
        });
    }
    for (index, entry) in active_devices.iter().enumerate() {
        for other in &active_devices[index + 1..] {
            if entry.signing_public_key == other.signing_public_key {
                return Err(ManifestError::SigningKeyReuse);
            }
            if entry.encryption_public_key == other.encryption_public_key {
                return Err(ManifestError::EncryptionKeyReuse);
            }
            if entry.iroh_endpoint_id == other.iroh_endpoint_id {
                return Err(ManifestError::IrohEndpointIdReuse);
            }
        }
    }

    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: hub_core::governance::GovernanceRefs::new(governance_heads.to_vec())
            .map_err(|_| ManifestError::Encoding)?,
        active_devices: ActiveDevices::new(active_devices).map_err(|_| ManifestError::Encoding)?,
        mailbox_inbox_id,
    };
    let manifest_id = derive_manifest_id(&id_body).map_err(|_| ManifestError::Encoding)?;
    Ok(DeviceManifest {
        version: WireVersion::new(),
        manifest_id,
        id_body,
    })
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn governance_operation_limit_accepts_boundary_and_rejects_plus_one() {
        assert_eq!(
            enforce_governance_operation_limit(
                MAX_GOVERNANCE_OPERATIONS,
                MAX_GOVERNANCE_OPERATIONS,
            ),
            Ok(())
        );
        assert_eq!(
            enforce_governance_operation_limit(
                MAX_GOVERNANCE_OPERATIONS + 1,
                MAX_GOVERNANCE_OPERATIONS,
            ),
            Err(GovernanceReduceError::InputLimit {
                actual: MAX_GOVERNANCE_OPERATIONS + 1,
                limit: MAX_GOVERNANCE_OPERATIONS,
            })
        );
    }

    #[test]
    fn governance_ancestry_limit_accepts_boundary_and_rejects_plus_one() {
        let mut boundary_minus_one = MAX_ANCESTRY_STEPS - 1;
        assert_eq!(
            consume_ancestry_step(&mut boundary_minus_one, MAX_ANCESTRY_STEPS),
            Ok(())
        );
        assert_eq!(boundary_minus_one, MAX_ANCESTRY_STEPS);

        let mut boundary = MAX_ANCESTRY_STEPS;
        assert_eq!(
            consume_ancestry_step(&mut boundary, MAX_ANCESTRY_STEPS),
            Err(GovernanceReduceError::AncestryWorkLimit {
                limit: MAX_ANCESTRY_STEPS,
            })
        );
    }
}
