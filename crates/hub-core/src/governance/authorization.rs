//! Canonical device authorization payload and account-authority shape validation.
//!
//! Pure types preserve both existing AUTHORIZE meanings without selecting a
//! schema or reducing governance. Account-format authority never depends on an
//! inbox identifier; the surrounding signed operation grants the authority.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde::{Deserialize, Serialize};

use crate::{
    codec::{canonical_body, extensions},
    governance::GovernanceShapeError,
    ids::{DeviceId, IrohEndpointId},
    limits::GOVERNANCE_ACTION_PAYLOAD_BYTES,
    validation::{StableDeviceAuthorityIssue, validate_stable_device_authority},
    wire::{Ed25519PublicKey, WireVersion, X25519PublicKey},
};

extensions! {
    /// Preserved optional authorization fields; unknown critical fields grant no authority.
    pub struct AuthorizationExtensions {}
}

/// Root-authorized stable device identity, independent of mailbox provisioning.
///
/// Immediate and pending authorization use this same payload. The enclosing
/// AUTHORIZE action's existing schema selects whether activation is required.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuthorizedPayload {
    /// Existing account wire-family discriminator.
    pub version: WireVersion,
    /// Account-local nonzero device identity.
    pub device_id: DeviceId,
    /// Nonzero generation of this device's authority.
    pub device_generation: u32,
    /// Nonzero Ed25519 key authorized to sign for this device.
    pub signing_public_key: Ed25519PublicKey,
    /// Nonzero X25519 key authorized for this device's encrypted traffic.
    pub encryption_public_key: X25519PublicKey,
    /// Nonzero transport endpoint bound by the root authorization.
    pub iroh_endpoint_id: IrohEndpointId,
    /// Final extension region, with 2,048 encoded bytes reserved.
    pub ext: AuthorizationExtensions,
}

impl DeviceAuthorizedPayload {
    /// Checks stable identity shape without interpreting surrounding authority.
    ///
    /// Returns the existing typed governance error for a zero identity, key,
    /// endpoint or generation. Signature and ancestry validation remain external.
    pub fn validate_shape_without_account(&self) -> Result<(), GovernanceShapeError> {
        validate_stable_device_authority(
            self.device_id,
            self.device_generation,
            self.signing_public_key,
            self.encryption_public_key,
            self.iroh_endpoint_id,
        )
        .map_err(|issue| match issue {
            StableDeviceAuthorityIssue::DeviceId => GovernanceShapeError::ZeroDeviceId,
            StableDeviceAuthorityIssue::DeviceGeneration => {
                GovernanceShapeError::InvalidDeviceGeneration
            }
            StableDeviceAuthorityIssue::SigningPublicKey => GovernanceShapeError::ZeroSigningKey,
            StableDeviceAuthorityIssue::EncryptionPublicKey => {
                GovernanceShapeError::ZeroEncryptionKey
            }
            StableDeviceAuthorityIssue::IrohEndpointId => GovernanceShapeError::ZeroEndpointId,
        })
    }
}

canonical_body!(
    DeviceAuthorizedPayload,
    "device-authorized-v1",
    GOVERNANCE_ACTION_PAYLOAD_BYTES,
    DeviceAuthorizedPayload::validate_shape_without_account;
    ext = 2_048
);
