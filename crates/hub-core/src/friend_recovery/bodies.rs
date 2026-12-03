//! Retained friend-assisted history bodies preserve their exact canonical layout.
//! Root verification and authenticated endpoint checks belong to the receiving boundary.
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, private},
    hub_card::HubCard,
    ids::{AccountId, GovernanceOpId, IrohEndpointId},
    limits::SMALL_EXTENSION_BYTES,
    manifest::{DeviceManifest, DeviceRouteEnvelope},
    manifest_authority::{ManifestAuthorityCommitment, ManifestAuthorityPageEnvelopes},
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

/// Independent maximum for one retained snapshot or history page.
pub const RECOVERY_READ_PAGE_BYTES: usize = 262_000;
/// How long a root-signed recovery read request stays fresh.
pub const RECOVERY_REQUEST_WINDOW_MS: u64 = 5 * 60 * 1_000;
/// Existing bounded authenticated live-route collection.
pub type RecoveryRoutes = BoundedVec<DeviceRouteEnvelope, 256>;

crate::codec::extensions! {
    /// Explicit root-authorized discovery for restoring listed contacts.
    pub struct RecoveryReadExt {
        /// Ask an accepted friend for its public request discovery in the reply.
        2 => friend_discovery: bool,
        /// Freshness window of this root-signed request.
        8 => expires_at_ms: u64,
    }
}

/// Root-read proof binds both actual endpoints and one immutable history selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReadUnsigned {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Exact read identity, echoed in every response frame.
    pub request_id: [u8; 16],
    /// Root account whose history is requested.
    pub account_id: AccountId,
    /// Actual authenticated serving endpoint.
    pub service_endpoint_id: IrohEndpointId,
    /// Actual authenticated restoring endpoint.
    pub claimant_endpoint_id: IrohEndpointId,
    /// Fresh nonzero root-selected read nonce.
    pub nonce: [u8; 32],
    /// Optional immutable commitment that the friend must still hold.
    pub expected: Option<ManifestAuthorityCommitment>,
    /// Existing cursor; whole-history friend reads reject its presence.
    pub after: Option<GovernanceOpId>,
    /// Maximum envelopes in a page, from 1 through 512.
    pub limit: u16,
    /// Exact final E256 region, retained in signatures and rewrites.
    pub ext: RecoveryReadExt,
}

/// Root signature over the exact retained unsigned request including its region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReadRequest {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Root-authorized endpoint, selection and resource binding.
    pub unsigned: RecoveryReadUnsigned,
    /// Root Ed25519 proof under the friend-read domain.
    pub root_signature: Ed25519Signature,
}

impl std::fmt::Debug
    for crate::codec::CanonicalBytes<crate::mailbox::request::FriendDiscovery, 2302>
{
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("FriendDiscovery([REDACTED])")
    }
}

crate::codec::extensions! {
    /// Optional public discovery for ordinary friend resync after root recovery.
    pub struct RecoveryReadSnapshotExt {
        /// Root-authenticated request bootstrap and authority read capability; grants no friendship.
        2 => friend_discovery: crate::codec::CanonicalBytes<crate::mailbox::request::FriendDiscovery, 2302>,
    }
}

/// Exact committed history and current card bound to the requesting root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReadSnapshot {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Exact read identity, echoed in every response frame.
    pub request_id: [u8; 16],
    /// Root account whose history is requested.
    pub account_id: AccountId,
    /// Actual authenticated serving endpoint.
    pub service_endpoint_id: IrohEndpointId,
    /// Actual authenticated restoring endpoint.
    pub claimant_endpoint_id: IrohEndpointId,
    /// Fresh nonzero root-selected read nonce.
    pub nonce: [u8; 32],
    /// Exact immutable manifest and complete-closure commitment.
    pub commitment: ManifestAuthorityCommitment,
    /// Existing projected manifest for the selected closure.
    pub manifest: DeviceManifest,
    /// Current card independently verified after the complete closure.
    pub card: HubCard,
    /// Current routes independently verified after the complete closure.
    pub routes: RecoveryRoutes,
    /// Exact final E256 region, retained in signatures and rewrites.
    pub ext: RecoveryReadSnapshotExt,
}

/// One ordered page of the selected complete immutable account closure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReadPage {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Exact read identity, echoed in every response frame.
    pub request_id: [u8; 16],
    /// Root account whose history is requested.
    pub account_id: AccountId,
    /// Fresh nonzero root-selected read nonce.
    pub nonce: [u8; 32],
    /// Exact immutable manifest and complete-closure commitment.
    pub commitment: ManifestAuthorityCommitment,
    /// Consecutive zero-based page index.
    pub page_index: u32,
    /// Strictly ordered complete governance operations.
    pub envelopes: ManifestAuthorityPageEnvelopes,
    /// Last operation for a nonfinal page; absent on the final page.
    pub next_cursor: Option<GovernanceOpId>,
    /// Exactly one final page closes the read.
    pub complete: bool,
    /// Exact final E256 region, retained in signatures and rewrites.
    pub ext: OpaqueExtensions,
}

impl RecoveryReadUnsigned {
    /// Checks the unchanged retained body invariants without granting authority.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.account_id.as_bytes() == &[0; 32]
            || self.nonce == [0; 32]
            || self.service_endpoint_id.as_bytes() == &[0; 32]
            || self.claimant_endpoint_id.as_bytes() == &[0; 32]
            || !(1..=512).contains(&self.limit)
            || self.after.is_some() && self.expected.is_none()
        {
            return Err(CanonicalShapeError::new("invalid recovery read binding"));
        }
        if let Some(expected) = &self.expected {
            expected
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid recovery commitment"))?;
            if expected.account_id != self.account_id {
                return Err(CanonicalShapeError::new("recovery account mismatch"));
            }
        }
        Ok(())
    }
}
impl RecoveryReadRequest {
    /// Checks the unchanged retained body invariants without granting authority.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()?;
        if let Some(field) = self.unsigned.ext.unknown_critical() {
            return Err(CanonicalShapeError::from_unknown(
                crate::codec::UnknownPart::CriticalField(field),
            ));
        }
        crate::codec::encode_canonical_body(&self.unsigned).map_err(|error| match error {
            crate::codec::CanonicalWireError::Unknown(part) => {
                CanonicalShapeError::from_unknown(part)
            }
            _ => CanonicalShapeError::new("invalid nested recovery read body"),
        })?;
        if self.root_signature.as_bytes() == &[0; 64] {
            return Err(CanonicalShapeError::new("missing recovery root proof"));
        }
        Ok(())
    }
}
impl RecoveryReadSnapshot {
    /// Checks the unchanged retained body invariants without granting authority.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.commitment
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid recovery commitment"))?;
        if self.nonce == [0; 32]
            || self.account_id != self.commitment.account_id
            || self.manifest.id_body.account_id != self.account_id
            || self.card.unsigned.account_id != self.account_id
            || self.commitment.target_manifest_id != self.manifest.manifest_id
            || self.commitment.target_manifest_generation != self.manifest.id_body.generation
            || self.commitment.target_governance_heads != self.manifest.id_body.governance_heads
        {
            return Err(CanonicalShapeError::new("recovery snapshot mismatch"));
        }
        Ok(())
    }
}
impl RecoveryReadPage {
    /// Checks the unchanged retained body invariants without granting authority.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.commitment
            .validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid recovery commitment"))?;
        if self.nonce == [0; 32]
            || self.account_id != self.commitment.account_id
            || self.envelopes.is_empty()
            || self
                .envelopes
                .as_slice()
                .iter()
                .any(|op| op.unsigned.id_body.account_id != self.account_id)
            || self.envelopes.as_slice().windows(2).any(|pair| {
                pair.first().zip(pair.get(1)).is_some_and(|(a, b)| {
                    a.unsigned.governance_op_id >= b.unsigned.governance_op_id
                })
            })
            || self.complete && self.next_cursor.is_some()
            || !self.complete
                && self.next_cursor
                    != self
                        .envelopes
                        .as_slice()
                        .last()
                        .map(|op| op.unsigned.governance_op_id)
        {
            return Err(CanonicalShapeError::new("invalid recovery page"));
        }
        Ok(())
    }
}
// Extensible nested unsigned request carries its own extension-region contract.
impl private::Sealed for RecoveryReadUnsigned {}
impl CanonicalBody for RecoveryReadUnsigned {
    const BODY_NAME: &'static str = "recovery-read-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 4096;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Self::validate_shape(self)
    }
}
impl private::Sealed for RecoveryReadRequest {}
impl CanonicalBody for RecoveryReadRequest {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        crate::codec::validate_nested_body(&self.unsigned)
    }

    const BODY_NAME: &'static str = "recovery-read-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = 8192;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Self::validate_shape(self)
    }
}
impl private::Sealed for RecoveryReadSnapshot {}
impl CanonicalBody for RecoveryReadSnapshot {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        if let Some(discovery) = &self.ext.friend_discovery {
            discovery.decode()?;
        }
        crate::codec::validate_nested_body(&value.manifest)?;
        crate::codec::validate_nested_body(&value.commitment)?;
        crate::codec::validate_nested_body(&value.card)?;
        for nested_0 in value.routes.as_slice() {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "recovery-read-snapshot-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RECOVERY_READ_PAGE_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = 4096;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Self::validate_shape(self)
    }
}
impl private::Sealed for RecoveryReadPage {}
impl CanonicalBody for RecoveryReadPage {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        for nested_0 in value.envelopes.as_slice() {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "recovery-read-page-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = RECOVERY_READ_PAGE_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Self::validate_shape(self)
    }
}
