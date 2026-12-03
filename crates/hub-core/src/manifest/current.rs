//! Inbox-independent manifest identity and pure canonical validation.
//!
//! Exact canonical identity bytes, including E256, define the manifest hash.
//! Existing account proofs authenticate this identity; a manifest is not itself
//! a signed envelope. No governance reduction or storage side effects occur.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde::{Deserialize, Serialize};

use crate::{
    codec::{CanonicalWireError, canonical_body, encode_canonical_body, extensions},
    domains::IdentifierDomain,
    governance::GovernanceRefs,
    ids::{AccountId, ManifestId},
    limits::DEVICE_MANIFEST_BODY_BYTES,
    manifest::{ActiveDevices, ManifestShapeError},
    validation::{StableDeviceAuthorityIssue, require_nonzero, validate_stable_device_authority},
    wire::WireVersion,
};

/// Largest legal manifest identity encoding, including 32 heads/devices and E256.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MANIFEST_ID_MAX_ENCODING_BYTES: usize = 5_576;
/// Largest legal complete manifest encoding, including version and identifier.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MANIFEST_MAX_ENCODING_BYTES: usize = 5_609;

extensions! {
    /// Exact future manifest identity fields, included in identifier derivation.
    pub struct ManifestExtensions {}
}

/// Canonical identity inputs for the current device manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestIdBody {
    /// Existing account wire-family discriminator.
    pub version: WireVersion,
    /// Nonzero account identity whose governance authorizes the devices.
    pub account_id: AccountId,
    /// Nonzero manifest generation selected by the existing reducer.
    pub generation: u32,
    /// Distinct nonzero governance heads in ascending operation-ID order.
    pub governance_heads: GovernanceRefs,
    /// Stable device authorities in ascending distinct device-ID order.
    pub active_devices: ActiveDevices,
    /// Final E256 region retained byte-for-byte and included in the manifest ID.
    pub ext: ManifestExtensions,
}

/// Account-proof-authenticated device manifest with one physical final region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifest {
    /// Existing account wire-family discriminator.
    pub version: WireVersion,
    /// Identifier derived from the exact canonical identity body.
    pub manifest_id: ManifestId,
    /// Final identity body whose extension region this wrapper forwards.
    pub id_body: ManifestIdBody,
}

impl ManifestIdBody {
    /// Checks nonzero stable authority and canonical sorted/distinct collections.
    ///
    /// This preserves existing manifest shape rules, omitting inbox-dependent
    /// validation. It does not prove that governance authorizes these entries.
    pub fn validate_canonical_order(&self) -> Result<(), ManifestShapeError> {
        if !require_nonzero(self.account_id.as_bytes()) {
            return Err(ManifestShapeError::ZeroAccountId);
        }
        if self.generation == 0 {
            return Err(ManifestShapeError::ZeroManifestGeneration);
        }
        let heads = self.governance_heads.as_slice();
        if heads.iter().any(|head| !require_nonzero(head.as_bytes())) {
            return Err(ManifestShapeError::ZeroGovernanceHead);
        }
        if heads.iter().zip(heads.iter().skip(1)).any(|(a, b)| a >= b) {
            return Err(ManifestShapeError::GovernanceHeadsNotSortedUnique);
        }
        let devices = self.active_devices.as_slice();
        if devices
            .iter()
            .zip(devices.iter().skip(1))
            .any(|(a, b)| a.device_id >= b.device_id)
        {
            return Err(ManifestShapeError::ActiveDevicesNotSortedUnique);
        }
        for (index, entry) in devices.iter().enumerate() {
            validate_stable_device_authority(
                entry.device_id,
                entry.device_generation,
                entry.signing_public_key,
                entry.encryption_public_key,
                entry.iroh_endpoint_id,
            )
            .map_err(stable_authority_error)?;
            for other in devices.iter().skip(index + 1) {
                if entry.signing_public_key == other.signing_public_key {
                    return Err(ManifestShapeError::DuplicateSigningKey);
                }
                if entry.encryption_public_key == other.encryption_public_key {
                    return Err(ManifestShapeError::DuplicateEncryptionKey);
                }
                if entry.iroh_endpoint_id == other.iroh_endpoint_id {
                    return Err(ManifestShapeError::DuplicateIrohEndpointId);
                }
            }
        }
        Ok(())
    }
}

fn stable_authority_error(issue: StableDeviceAuthorityIssue) -> ManifestShapeError {
    match issue {
        StableDeviceAuthorityIssue::DeviceId => ManifestShapeError::ZeroDeviceId,
        StableDeviceAuthorityIssue::DeviceGeneration => ManifestShapeError::ZeroDeviceGeneration,
        StableDeviceAuthorityIssue::SigningPublicKey => ManifestShapeError::ZeroSigningPublicKey,
        StableDeviceAuthorityIssue::EncryptionPublicKey => {
            ManifestShapeError::ZeroEncryptionPublicKey
        }
        StableDeviceAuthorityIssue::IrohEndpointId => ManifestShapeError::ZeroIrohEndpointId,
    }
}

impl DeviceManifest {
    /// Checks the canonical shape and exact identifier, without asserting authority.
    ///
    /// Returns the existing manifest error if the body is invalid, cannot encode
    /// canonically, or hashes to a different ID.
    pub fn validate_integrity(&self) -> Result<(), ManifestShapeError> {
        self.id_body.validate_canonical_order()?;
        let derived = derive_manifest_id(&self.id_body)
            .map_err(|_| ManifestShapeError::IdentifierEncodingFailed)?;
        if derived != self.manifest_id {
            return Err(ManifestShapeError::IdentifierMismatch);
        }
        Ok(())
    }
}

/// Derives the existing account manifest identifier from exact canonical bytes.
///
/// Every extension byte participates. Invalid shape and encoding bounds return
/// the canonical codec's typed error; callers still apply authority validation.
pub fn derive_manifest_id(body: &ManifestIdBody) -> Result<ManifestId, CanonicalWireError> {
    let canonical = encode_canonical_body(body)?;
    Ok(ManifestId::from_bytes(blake3::derive_key(
        IdentifierDomain::Manifest.as_str(),
        &canonical,
    )))
}

canonical_body!(
    ManifestIdBody,
    "manifest-id-body-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    ManifestIdBody::validate_canonical_order;
    ext = crate::limits::MANIFEST_EXTENSION_BYTES
);
canonical_body!(
    DeviceManifest,
    "device-manifest-v1",
    DEVICE_MANIFEST_BODY_BYTES,
    DeviceManifest::validate_integrity;
    forward_ext = id_body, crate::limits::MANIFEST_EXTENSION_BYTES;
    wire = crate::message::MessageType::DeviceManifest
);
