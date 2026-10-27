//! Shared current account-format vectors; production types live with their owning families.
//!
//! This private test facade groups fixtures without exporting another account API.
//! The existing governance reducer owns account authority (I27).
#![deny(missing_docs)]
#![deny(warnings)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![deny(clippy::panic, clippy::indexing_slicing)]

pub use crate::device_sync::{
    DeviceSyncBody, DeviceSyncCarrierKind as DeviceSyncControlKind, DeviceSyncRecord,
    DeviceSyncRecordKind,
};
pub use crate::governance::{AuthorizationExtensions, DeviceAuthorizedPayload};
pub use crate::governance::{
    GovernanceActionKind, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
    derive_governance_op_id,
};
pub use crate::hub_card::{HubCard, HubCardUnsigned};
pub use crate::manifest::{
    DeviceManifest, MANIFEST_ID_MAX_ENCODING_BYTES, MANIFEST_MAX_ENCODING_BYTES,
    ManifestExtensions, ManifestIdBody, derive_manifest_id,
};
pub use crate::manifest::{GovernanceProofOperations, ManifestGovernanceProof};
pub use crate::pairing::{
    PAIRING_PROPOSAL_MAX_BYTES, PairingAuthorizationProposal, PairingSlotProposals,
};
pub use crate::pairing_bootstrap::{
    PairingBootstrapBundle as PairingBootstrap, derive_pairing_bootstrap_hash,
};

#[cfg(test)]
mod card_tests;
#[cfg(test)]
mod device_sync_tests;
#[cfg(test)]
mod pairing_proposal_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wrapper_tests;
