//! The cutoffs an account's device removal committed for its relationship lanes with one
//! friend, sent to that friend. A removal signs only the root of its lane map into governance;
//! the openings that prove each lane's cutoff exist on the removing device alone. Without them
//! the friend keeps every record of the removed device waiting, and the friendship with it.
//!
//! The evidence grants nothing by itself: the receiver admits each lane only through the same
//! verified relationship gate sibling sync uses, against the sender's own governance.
use crate::{
    bounded::BoundedVec,
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        private, validate_nested_body,
    },
    limits::{INLINE_PLAINTEXT_PAYLOAD_BYTES, SMALL_EXTENSION_BYTES},
    relationship::RelationshipLaneEvents,
    relationship_smt::RelationshipLaneFreezeOpenings,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

/// The friend packet content type that carries a [`RelationshipFreezeEvidence`].
pub const RELATIONSHIP_FREEZE_EVIDENCE_CONTENT_TYPE: &str =
    "application/vnd.hub.relationship-freeze-evidence.v1";

/// The most lanes one packet carries; a sender splits the rest over further packets.
pub const RELATIONSHIP_FREEZE_EVIDENCE_LANES: usize = 64;

/// Up to three openings of one lane, and that lane's events the sender holds up to their heads.
/// A lane with more openings travels as several entries, each adopted on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipFreezeLane {
    /// Sorted by removal, one lane selector.
    pub openings: RelationshipLaneFreezeOpenings,
    /// Events of that lane only, so a receiver missing some still reduces it whole.
    pub events: RelationshipLaneEvents,
}

/// One friend's lanes a device removal froze, bundled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipFreezeEvidence {
    pub version: WireVersion,
    pub lanes: BoundedVec<RelationshipFreezeLane, RELATIONSHIP_FREEZE_EVIDENCE_LANES>,
    pub ext: OpaqueExtensions,
}

impl RelationshipFreezeLane {
    /// One lane selector across every opening and event; openings sorted and unique.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let bad = || CanonicalShapeError::new("invalid relationship freeze evidence lane");
        let openings = self.openings.as_slice();
        let first = openings.first().ok_or_else(bad)?;
        let lane = &first.lane_head;
        if !openings
            .windows(2)
            .all(|pair| pair[0].revoke_governance_op_id < pair[1].revoke_governance_op_id)
        {
            return Err(bad());
        }
        for opening in openings {
            let head = &opening.lane_head;
            if opening.validate_shape().is_err()
                || head.account_id != lane.account_id
                || head.peer_account != lane.peer_account
                || head.device_id != lane.device_id
                || head.device_generation != lane.device_generation
            {
                return Err(bad());
            }
        }
        for event in self.events.as_slice() {
            let body = &event.unsigned.id_body;
            if body.account_id != lane.account_id
                || body.peer_account != lane.peer_account
                || body.author_device_id != lane.device_id
                || body.author_device_generation != lane.device_generation
            {
                return Err(bad());
            }
        }
        Ok(())
    }
}

impl private::Sealed for RelationshipFreezeEvidence {}

impl CanonicalBody for RelationshipFreezeEvidence {
    const BODY_NAME: &'static str = "relationship-freeze-evidence-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = INLINE_PLAINTEXT_PAYLOAD_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        for lane in self.lanes.as_slice() {
            for opening in lane.openings.as_slice() {
                validate_nested_body(opening)?;
            }
            for event in lane.events.as_slice() {
                validate_nested_body(event)?;
            }
        }
        Ok(())
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.lanes.is_empty() {
            return Err(CanonicalShapeError::new(
                "empty relationship freeze evidence",
            ));
        }
        self.lanes
            .as_slice()
            .iter()
            .try_for_each(RelationshipFreezeLane::validate_shape)
    }
}
