//! Durable allocation binding and exact accepted-roster replay floor.

use super::super::ids::AllocationId;
use super::super::ids::StoreId;
use super::super::mailbox_body;
use super::super::provisioning::RootSlotRoster;
use crate::codec::CanonicalBytes;
use crate::codec::CanonicalWireError;

mailbox_body! {
    /// Allocation binding and highest accepted roster floor, durable before success.
    AdmissionLedger, max=218, ext=64, {
        /// Stable service namespace owning this admission binding.
        store_id: StoreId,
        /// Allocation derived from its per-store recovery authority.
        allocation: AllocationId,
        /// Admitted Ed25519 recovery verification key.
        recovery_key: [u8; 32],
        /// Admitted HPKE recovery public key.
        recovery_encryption_key: [u8; 32],
        /// Highest accepted signed roster revision, never lowered by message DB loss.
        roster_revision: u64,
        /// BLAKE3 of the exact complete canonical accepted roster bytes.
        roster_hash: [u8; 32],
    }
}

/// Outcome of a pure replay-floor comparison, after caller verification of authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloorDecision {
    /// Exact accepted revision and bytes may restore the fenced control image.
    Current,
    /// Higher authenticated revision may advance the durable floor before success.
    Advance,
}

/// Refusal to treat presented control as current under a retained admission binding.
#[derive(Debug, thiserror::Error)]
pub enum FloorError {
    /// Store, allocation or admitted recovery public keys differ.
    #[error("roster differs from the durable allocation binding")]
    BindingMismatch,
    /// Presented revision is below the accepted durable floor.
    #[error("roster is older than the durable revision floor")]
    Stale,
    /// An equal revision attempts to replace the exact accepted bytes.
    #[error("equal roster revision has different canonical bytes")]
    Conflict,
    /// Canonical validation failed; unknown parts keep their typed codec result.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
}

impl AdmissionLedger {
    /// Compares a caller-authenticated roster with durable binding and replay state.
    ///
    /// This does not verify signatures or actor possession, update either database,
    /// or establish freshness after this ledger itself is lost. The service must
    /// complete those checks and durably advance this floor before acknowledging.
    pub fn check_roster(
        &self,
        bytes: &CanonicalBytes<RootSlotRoster, 10792>,
    ) -> Result<FloorDecision, FloorError> {
        crate::codec::validate_nested_body(self)?;
        let roster = bytes.decode()?;
        if roster.store_id != self.store_id
            || roster.allocation != self.allocation
            || roster.recovery_key != self.recovery_key
            || roster.recovery_encryption_key != self.recovery_encryption_key
        {
            return Err(FloorError::BindingMismatch);
        }
        if roster.revision < self.roster_revision {
            return Err(FloorError::Stale);
        }
        if roster.revision == self.roster_revision {
            if blake3::hash(bytes.as_bytes()).as_bytes() != &self.roster_hash {
                return Err(FloorError::Conflict);
            }
            return Ok(FloorDecision::Current);
        }
        Ok(FloorDecision::Advance)
    }
}
