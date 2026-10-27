//! Ignorable pairing targets retain unknown entries and confer no slot authority.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::PairingApproverChallenge;
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalBytes, CanonicalShapeError, CanonicalWireError, extensions},
    mailbox_next::bootstrap::{MAX_PAIRING_SLOT_TARGETS, PairingSlotTarget},
};
use serde::{Deserialize, Serialize};

/// Bounded canonical target entries, with count-only Debug.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PairingSlotTargets(
    BoundedVec<CanonicalBytes<PairingSlotTarget, 112>, MAX_PAIRING_SLOT_TARGETS>,
);
impl PairingSlotTargets {
    /// Validates one to three entries, retaining unknown children without authority.
    pub fn from_targets(
        entries: Vec<CanonicalBytes<PairingSlotTarget, 112>>,
    ) -> Result<Self, CanonicalWireError> {
        let value =
            Self(BoundedVec::new(entries).map_err(|_| invalid("too many pairing slot targets"))?);
        value.known()?;
        Ok(value)
    }
    /// Exact entries, including retained Unknown children and their extension bytes.
    pub fn as_slice(&self) -> &[CanonicalBytes<PairingSlotTarget, 112>] {
        self.0.as_slice()
    }
    /// Target count only; never a device enrollment count or readiness claim.
    pub fn len(&self) -> usize {
        self.0.len()
    }
    /// Whether the field is invalidly present with no entries.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn known(&self) -> Result<Vec<PairingSlotTarget>, CanonicalWireError> {
        if self.is_empty() {
            return Err(invalid("empty present pairing slot targets"));
        }
        let mut previous = None;
        let mut targets = Vec::new();
        for exact in self.as_slice() {
            let (target, unknown) = exact.decode_preserving_unknown()?;
            if unknown.is_some() {
                continue;
            }
            if target.store_id.is_zero()
                || target.allocation.is_zero()
                || previous.is_some_and(|id| id >= target.store_id)
            {
                return Err(invalid(
                    "pairing targets must be nonzero, ordered and distinct",
                ));
            }
            previous = Some(target.store_id);
            targets.push(target);
        }
        Ok(targets)
    }
}
impl std::fmt::Debug for PairingSlotTargets {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("PairingSlotTargets")
            .field("count", &self.len())
            .finish()
    }
}

extensions! {
    /// Trailing E512 advisory challenge fields, forwarded by the transcript.
    pub struct PairingChallengeExtensions {
        /// Ignorable field 2; absence means no targets, never an empty present vector.
        2 => slot_targets: PairingSlotTargets,
    }
}

impl PairingApproverChallenge {
    /// Returns only understood targets after checking the region and canonical children.
    /// A critical challenge field makes this whole challenge Unknown. A critical
    /// child is retained and skipped; it cannot produce a slot proposal.
    pub fn known_slot_targets(&self) -> Result<Vec<PairingSlotTarget>, CanonicalWireError> {
        crate::codec::validate_nested_region(&self.ext, 512, Self::BODY_NAME)?;
        self.ext
            .slot_targets
            .as_ref()
            .map_or_else(|| Ok(Vec::new()), PairingSlotTargets::known)
    }
}

fn invalid(reason: &'static str) -> CanonicalWireError {
    CanonicalWireError::InvalidShape {
        body_name: PairingApproverChallenge::BODY_NAME,
        error: CanonicalShapeError::new(reason),
    }
}
