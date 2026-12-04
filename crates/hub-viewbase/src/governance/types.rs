//! Shared governance types implementation.

use super::*;

/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_GOVERNANCE_OPERATIONS: usize = hub_core::limits::GOVERNANCE_OPERATIONS_CEILING;
/// Bound class: per-reduction work bound, linear in the history: ancestry walks stop at the
/// previous generation and at the queried height, so a reduction takes a few steps per
/// operation. Sixteen per operation of the reachability ceiling leaves wide room for concurrent
/// branches while still refusing a crafted graph that would make the walk quadratic.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const MAX_ANCESTRY_STEPS: usize = 16 * hub_core::limits::GOVERNANCE_OPERATIONS_CEILING;
pub(super) const COMPLETE_GOVERNANCE_ENVELOPE_DIGEST_DOMAIN: &str =
    "hub.complete-governance-envelope-digest.v1";

/// Whether two copies of one governance operation id are the same operation: the same signed
/// body by the same signer. Only the signature may differ (a re-signed copy, finding #5); a caller
/// treats them as one only when both copies' signatures verified.
#[must_use]
pub fn same_governance_operation(left: &GovernanceEnvelope, right: &GovernanceEnvelope) -> bool {
    left.unsigned == right.unsigned && left.signer == right.signer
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
    pub relationship_lane_map_root: SparseMerkleRoot,
    pub room_lane_map_root: Option<SparseMerkleRoot>,
    /// The removal's instant (ADR 0062 R5): Space records the removed generation signed from
    /// then on are refused. Read it here, never from the removal operation, which a device
    /// that holds only a later checkpoint no longer has.
    pub revoked_at_ms: u64,
}

/// A removal of a device generation signed with earlier removals of it in its history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreezeRestatement {
    pub freeze: FreezeConstraint,
    /// The earlier removals in its history whose lane cutoffs it restates.
    pub restates: Vec<GovernanceOpId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceGenerationState<A = DeviceAuthorizedPayload> {
    pub device_generation: u32,
    pub authorization_ids: Vec<GovernanceOpId>,
    pub selected_authorization_id: Option<GovernanceOpId>,
    pub authorization: Option<A>,
    /// Whether the selected authorization needs the device's own activation (schema 2).
    pub requires_activation: bool,
    pub conflicting_authorizations: bool,
    pub conflict_resolved: bool,
    pub freezes: Vec<FreezeConstraint>,
    /// Removals signed with earlier removals of this generation (`freezes`) in their history.
    /// A restatement never replaces those: it only supplies the relationship cutoff of a lane
    /// that holds no opening of the removal it restates.
    pub restatements: Vec<FreezeRestatement>,
    pub activation_id: Option<GovernanceOpId>,
    pub pending: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceGovernanceState<A = DeviceAuthorizedPayload> {
    pub device_id: DeviceId,
    pub generations: Vec<DeviceGenerationState<A>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceReduction {
    pub account_id: AccountId,
    pub accepted: Vec<AcceptedGovernanceNode>,
    pub buffered: Vec<BufferedGovernanceNode>,
    pub rejected: Vec<RejectedGovernanceNode>,
    pub governance_heads: Vec<GovernanceOpId>,
    pub devices: Vec<DeviceGovernanceState>,
    /// Accepted activations the whole set voids: they never activate their generation
    /// (security finding #4).
    pub void_activations: Vec<GovernanceOpId>,
    /// Accepted operations counted through every checkpoint below the base: the manifest
    /// generation. Equal for a device that holds the whole history and one that holds only
    /// the base checkpoint and what is above it (H1).
    pub accepted_count: usize,
    /// The checkpoint the reduction starts from, when one closes everything below it. The
    /// operations below it are dropped only once it is also [`Self::prunable_base`].
    pub base_checkpoint: Option<GovernanceOpId>,
    /// The base checkpoint once every active or pending device generation has seen it (an
    /// accepted `CHECKPOINT_SEEN` above it, or an authorization above it): only then may a
    /// holder drop the operations below it. Until then an operation concurrent with the base may
    /// still arrive from a device that held it, and it names parents below the base.
    pub prunable_base: Option<GovernanceOpId>,
    /// The active or pending device generations that have not yet seen the base checkpoint (in
    /// device and generation order); empty without a base and once it is prunable. A lost device
    /// that stays authorized stays here, and the operations below the base stay stored.
    pub base_unseen_by: Vec<(DeviceId, u32)>,
    /// The base checkpoint and the accepted operations that descend from it; empty without a
    /// base. The same set on a device that holds the whole history and on one that holds only
    /// the base and above, so [`Self::below_base`] classifies a manifest alike on both.
    pub above_base: BTreeSet<GovernanceOpId>,
    /// Chained commitment to the accepted operations (the base's covered digest, then the
    /// sorted ids above it): the `covered_digest` a checkpoint over these heads states.
    pub accepted_digest: [u8; 32],
    /// Per device, the generations an accepted removal named.
    pub removed_generations: BTreeMap<DeviceId, BTreeSet<u32>>,
    pub manifest: Result<DeviceManifest, ManifestError>,
}

impl GovernanceReduction {
    /// Whether a manifest over `heads` is below the base checkpoint (Blocker 2, option C): the
    /// account's governance has a base and some head is not the base or above it. A device that
    /// holds only the base and above cannot derive such a manifest, so every holder checks a
    /// record naming it against the checkpoint ([`Self::checkpoint_author`]) instead, whatever
    /// older history it still holds: a checkpoint-only device and a full-history device reach
    /// the same verdict. A record naming a manifest the reader does not know at all is below the
    /// base too once a base exists: every manifest at or above it is derivable.
    #[must_use]
    pub fn below_base(&self, heads: &[GovernanceOpId]) -> bool {
        self.base_checkpoint.is_some() && heads.iter().any(|head| !self.above_base.contains(head))
    }

    /// The author of a record checked against the base checkpoint (Blocker 2, option C): the
    /// generation's keys from the reduced generation table (the checkpoint's table carried up),
    /// once it was authorized without an open conflict and activated where it must be. `None`
    /// for a generation the table does not hold or never let sign. Whether it was still active
    /// at the record's cutoff is the caller's: [`CheckpointAuthor::freezes`] are the
    /// generation's freezes (the same the lane and Space freeze rules already read).
    #[must_use]
    pub fn checkpoint_author(
        &self,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Option<CheckpointAuthor<'_>> {
        let state = self
            .devices
            .iter()
            .find(|device| device.device_id == device_id)?
            .generations
            .iter()
            .find(|state| state.device_generation == device_generation)?;
        let authorization = state.authorization.as_ref()?;
        if state.selected_authorization_id.is_none()
            || (state.conflicting_authorizations && !state.conflict_resolved)
            || (state.requires_activation && state.activation_id.is_none())
        {
            return None;
        }
        Some(CheckpointAuthor {
            entry: ActiveDeviceEntry {
                device_id,
                device_generation,
                signing_public_key: authorization.signing_public_key,
                encryption_public_key: authorization.encryption_public_key,
                iroh_endpoint_id: authorization.iroh_endpoint_id,
            },
            freezes: &state.freezes,
            restatements: &state.restatements,
            active_now: state.active,
        })
    }
    /// Whether the account holds an operation this build cannot read and may not ignore. Its
    /// authority stays at what this build can read: the account needs a newer app.
    #[must_use]
    pub fn needs_newer_app(&self) -> bool {
        self.rejected
            .iter()
            .any(|node| node.reason == GovernanceRejectionReason::NeedsNewerApp)
    }
}

/// The author of a record below the base checkpoint, read from the generation table
/// ([`GovernanceReduction::checkpoint_author`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointAuthor<'a> {
    /// The generation's keys as its selected authorization stated them.
    pub entry: ActiveDeviceEntry,
    /// The generation's freezes: a removal and the cutoffs it states.
    pub freezes: &'a [FreezeConstraint],
    /// The freezes a later removal restated for it.
    pub restatements: &'a [FreezeRestatement],
    /// Whether the generation is active at the current heads.
    pub active_now: bool,
}

impl CheckpointAuthor<'_> {
    /// Whether the generation was still active at `at_ms`: no freeze revoked it at or before
    /// that instant. The wall-clock cutoff for records that carry no lane sequence (receipts,
    /// packets); lane events use the freezes' `frozen_seq` through their lane rules.
    #[must_use]
    pub fn active_at_ms(&self, at_ms: u64) -> bool {
        self.freezes
            .iter()
            .all(|freeze| freeze.revoked_at_ms > at_ms)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompleteGovernance {
    pub(super) reduction: GovernanceReduction,
    pub(super) trusted_digests: Arc<BTreeMap<GovernanceOpId, [u8; 32]>>,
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
                devices: Vec::new(),
                void_activations: Vec::new(),
                accepted_count: 0,
                base_checkpoint: None,
                prunable_base: None,
                base_unseen_by: Vec::new(),
                above_base: BTreeSet::new(),
                accepted_digest: [0; 32],
                removed_generations: BTreeMap::new(),
                manifest: Ok(manifest),
            },
            trusted_digests: Arc::new(BTreeMap::new()),
        }
    }
}

/// M-07: the manifest complete validated governance produced.
impl hub_crypto::GovernanceValidatedManifest for GovernanceAuthoritySnapshot {
    fn governance_validated_manifest(&self) -> &DeviceManifest {
        &self.manifest
    }
}

impl GovernanceAuthoritySnapshot {
    /// The manifest `reduction` produced, which its caller checked accepted the whole
    /// closure: none rejected or buffered (`crate::validate_hub_card_governance_bootstrap`).
    pub(crate) fn from_complete_reduction(
        reduction: &GovernanceReduction,
    ) -> Result<Self, ManifestError> {
        Ok(Self {
            manifest: reduction.manifest.clone()?,
        })
    }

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
    pub(super) static VALIDATION_COUNTS: Cell<GovernanceValidationCounts> =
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
pub(super) fn record_signature_check() {
    let counts = VALIDATION_COUNTS.get();
    VALIDATION_COUNTS.set(GovernanceValidationCounts {
        signature_checks: counts.signature_checks + 1,
        ..counts
    });
}

#[cfg(test)]
pub(super) fn record_reduction() {
    let counts = VALIDATION_COUNTS.get();
    VALIDATION_COUNTS.set(GovernanceValidationCounts {
        reductions: counts.reductions + 1,
        ..counts
    });
}
