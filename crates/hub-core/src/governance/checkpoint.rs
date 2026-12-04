//! The root-signed account governance checkpoint (`GOVERNANCE_CHECKPOINT`, action code 5).
//!
//! A checkpoint closes the operations below it (its parents and their whole causal past, the
//! covered closure) and states the device state those operations reduce to. A device may then
//! drop the covered operations: the checkpoint alone seeds the reducer, and everything above it
//! reduces on top of that seed. A device that still holds the covered operations checks that
//! the checkpoint states exactly what they reduce to, so a device that pruned and one that did
//! not derive the same authority.
//!
//! Code 5 is odd, so a build that does not read it treats it as critical: the account needs a
//! newer app (`GovernanceSemantics::NeedsNewerApp`), never a silently skipped link.
//!
//! The body holds every device generation the account ever authorized, revoked ones included:
//! records a since-removed generation signed stay checkable, and their keys and freeze cutoffs
//! live only here once the operations below are gone.

#![deny(missing_docs)]

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{OpaqueExtensions, canonical_body},
    governance::GovernanceRefs,
    ids::{AccountId, DeviceId, GovernanceOpId, OperationId},
    limits::{
        GOVERNANCE_CHECKPOINT_DEVICES, GOVERNANCE_CHECKPOINT_FREEZES,
        GOVERNANCE_CHECKPOINT_GENERATIONS, GOVERNANCE_CHECKPOINT_PART_BYTES,
        GOVERNANCE_HEADS_PARENTS,
    },
    validation::require_nonzero,
    wire::{SparseMerkleRoot, WireVersion},
};

/// The bytes of one `DeviceAuthorizedPayload`, kept exactly as the authorization signed them.
pub type CheckpointAuthorizationBytes = BoundedBytes<GOVERNANCE_AUTHORIZATION_BYTES>;

/// The largest canonical `DeviceAuthorizedPayload` a checkpoint carries: the payload's own
/// canonical cap.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const GOVERNANCE_AUTHORIZATION_BYTES: usize = 8_192;

/// One removal of a device generation, copied from its `REVOKE_WITH_LANES` operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointFreeze {
    /// The covered removal operation.
    pub governance_op_id: GovernanceOpId,
    /// The removal's frozen source sequence.
    pub frozen_seq: u64,
    /// The removal's frozen source head.
    pub frozen_head: Option<OperationId>,
    /// The removal's relationship lane map root.
    pub relationship_lane_map_root: SparseMerkleRoot,
    /// The removal's room lane map root.
    pub room_lane_map_root: Option<SparseMerkleRoot>,
    /// The removal's instant (ADR 0062 R5).
    pub revoked_at_ms: u64,
}

/// A removal signed with earlier removals of the same generation in its history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRestatement {
    /// The restating removal.
    pub freeze: CheckpointFreeze,
    /// The earlier removals whose cutoffs it restates.
    pub restates: BoundedVec<GovernanceOpId, GOVERNANCE_CHECKPOINT_FREEZES>,
}

/// One device generation as the covered operations reduce it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointGeneration {
    /// The generation's effectful authorizations (none is an ancestor of another).
    pub authorization_ids: GovernanceRefs,
    /// The selected authorization, when the effectful ones agree.
    pub selected_authorization_id: Option<GovernanceOpId>,
    /// The selected authorization's exact canonical payload.
    pub authorization: Option<CheckpointAuthorizationBytes>,
    /// Whether the selected authorization needs the device's activation (schema 2).
    pub requires_activation: bool,
    /// Whether the effectful authorizations disagree.
    pub conflicting_authorizations: bool,
    /// Whether a removal resolved that disagreement.
    pub conflict_resolved: bool,
    /// The removals that freeze this generation.
    pub freezes: BoundedVec<CheckpointFreeze, GOVERNANCE_CHECKPOINT_FREEZES>,
    /// The removals that restate earlier ones.
    pub restatements: BoundedVec<CheckpointRestatement, GOVERNANCE_CHECKPOINT_FREEZES>,
    /// The generation's first activation, when it was activated.
    pub activation_id: Option<GovernanceOpId>,
}

/// Every generation of one device, from generation 1 up, and the generations any covered
/// removal named (a removal that froze nothing still voids a later activation it did not see).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointDevice {
    /// The device.
    pub device_id: DeviceId,
    /// Generations 1, 2, ... in order.
    pub generations: BoundedVec<CheckpointGeneration, GOVERNANCE_CHECKPOINT_GENERATIONS>,
    /// Sorted distinct generations a covered removal named.
    pub removed_generations: BoundedVec<u32, GOVERNANCE_CHECKPOINT_GENERATIONS>,
}

/// The checkpoint's action body. Its operation's parents are the covered heads, and its
/// logical height is one above the highest covered operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceCheckpointPayload {
    /// Account wire family.
    pub version: WireVersion,
    /// Accepted operations in the covered closure, counted through every earlier checkpoint, so
    /// a device that holds only the checkpoint derives the same manifest generation (H1).
    pub base_accepted_count: u32,
    /// Chained commitment to the covered accepted operations: the covered closure's own base
    /// checkpoint's digest, then the sorted ids above it.
    pub covered_digest: [u8; 32],
    /// Devices with a covered authorization or removal, sorted by device id: this part's run of
    /// the whole table.
    pub devices: BoundedVec<CheckpointDevice, GOVERNANCE_CHECKPOINT_DEVICES>,
    /// Whether another part follows. A table larger than one operation is split into a chain of
    /// parts: the first part's parents are the covered heads, each next part's only parent is
    /// the part before it, and the last part (this flag false) is the checkpoint. Every part
    /// states the same count and digest; the table is the parts' runs in order.
    pub more_parts: bool,
    /// P-FORWARD-COMPAT region; an odd unknown field is critical.
    pub ext: OpaqueExtensions,
}

impl GovernanceCheckpointPayload {
    /// Sorted distinct devices, generations and ids; nonzero identities.
    pub fn validate_shape(&self) -> Result<(), crate::codec::CanonicalShapeError> {
        let invalid = || crate::codec::CanonicalShapeError::new("invalid governance checkpoint");
        if self.base_accepted_count == 0
            || self.covered_digest == [0; 32]
            || (self.more_parts && self.devices.is_empty())
        {
            return Err(invalid());
        }
        let devices = self.devices.as_slice();
        if devices
            .windows(2)
            .any(|pair| pair[0].device_id >= pair[1].device_id)
        {
            return Err(invalid());
        }
        for device in devices {
            if !require_nonzero(device.device_id.as_bytes())
                || (device.generations.is_empty() && device.removed_generations.is_empty())
                || device
                    .removed_generations
                    .as_slice()
                    .windows(2)
                    .any(|pair| pair[0] >= pair[1])
                || device.removed_generations.as_slice().contains(&0)
            {
                return Err(invalid());
            }
            for generation in device.generations.as_slice() {
                let ids = generation.authorization_ids.as_slice();
                if ids.is_empty()
                    || ids.windows(2).any(|pair| pair[0] >= pair[1])
                    || generation
                        .selected_authorization_id
                        .is_some_and(|id| !ids.contains(&id))
                    || generation.selected_authorization_id.is_some()
                        != generation.authorization.is_some()
                {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }
}

const _: () = assert!(GOVERNANCE_HEADS_PARENTS <= GOVERNANCE_CHECKPOINT_FREEZES);

canonical_body!(
    GovernanceCheckpointPayload,
    "governance-checkpoint-v1",
    GOVERNANCE_CHECKPOINT_PART_BYTES,
    GovernanceCheckpointPayload::validate_shape => |error| error;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);

/// A device's statement that it accepted a checkpoint (`CHECKPOINT_SEEN`, action code 7),
/// signed by the device generation it names. Its parents are the device's heads when it signed,
/// so it descends from the checkpoint and from every operation the device held then. A holder
/// drops the operations below its base checkpoint only once every active or pending device
/// generation has one above that base: an operation concurrent with the checkpoint that some
/// device still carries then reaches every holder through that device's statement, never after
/// the holder dropped the parents it names.
///
/// Code 7 is odd, so a build that does not read it needs a newer app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceCheckpointSeenPayload {
    /// Account wire family.
    pub version: WireVersion,
    /// The account.
    pub account_id: AccountId,
    /// The signing device.
    pub device_id: DeviceId,
    /// The signing device's generation; its authorized signing key signs this operation.
    pub device_generation: u32,
    /// The checkpoint seen (its last part), in the operation's causal past.
    pub checkpoint_id: GovernanceOpId,
    /// P-FORWARD-COMPAT region; an odd unknown field is critical.
    pub ext: OpaqueExtensions,
}

impl GovernanceCheckpointSeenPayload {
    /// Nonzero identities and a positive generation.
    pub fn validate_shape(&self) -> Result<(), crate::codec::CanonicalShapeError> {
        if self.device_generation == 0
            || !require_nonzero(self.account_id.as_bytes())
            || !require_nonzero(self.device_id.as_bytes())
            || !require_nonzero(self.checkpoint_id.as_bytes())
        {
            return Err(crate::codec::CanonicalShapeError::new(
                "invalid governance checkpoint seen",
            ));
        }
        Ok(())
    }
}

/// The largest canonical `GovernanceCheckpointSeenPayload`: version (1), account (32), device
/// (32), generation (5) and checkpoint (32) are 102 bytes, beside its extension region (256)
/// and the canonical framing.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const GOVERNANCE_CHECKPOINT_SEEN_BYTES: usize = 512;

canonical_body!(
    GovernanceCheckpointSeenPayload,
    "governance-checkpoint-seen-v1",
    GOVERNANCE_CHECKPOINT_SEEN_BYTES,
    GovernanceCheckpointSeenPayload::validate_shape => |error| error;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
