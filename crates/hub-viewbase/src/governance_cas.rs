use hub_core::{governance::GovernanceRefs, ids::ManifestId};

/// Immutable governance state used to guard one compare-and-swap transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GovernanceCasSnapshot {
    Absent,
    Current {
        manifest_id: ManifestId,
        manifest_generation: u32,
        governance_heads: GovernanceRefs,
        commitment_fingerprint: [u8; 32],
    },
}

/// Expected and proposed governance snapshots for one atomic transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GovernanceCas {
    expected: GovernanceCasSnapshot,
    proposed: GovernanceCasSnapshot,
}

impl GovernanceCas {
    #[must_use]
    pub const fn new(expected: GovernanceCasSnapshot, proposed: GovernanceCasSnapshot) -> Self {
        Self { expected, proposed }
    }

    #[must_use]
    pub const fn expected(&self) -> &GovernanceCasSnapshot {
        &self.expected
    }

    #[must_use]
    pub const fn proposed(&self) -> &GovernanceCasSnapshot {
        &self.proposed
    }
}
