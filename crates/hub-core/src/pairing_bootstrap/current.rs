//! Current pairing bundle with bounded manifest and mailbox bootstrap children.
//!
//! Pure validation preserves existing transcript, target, source and catch-up
//! bindings. Durable installation and root-free activation remain app effects;
//! the small mailbox fragment precedes activation and full state follows later.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::codec::CanonicalBytes;
use crate::codec::CanonicalShapeError;
use crate::codec::canonical_body;
use crate::codec::decode_canonical_body;
use crate::codec::extensions;
use crate::governance::ScopeIdBody;
use crate::governance::derive_scope_id;
use crate::ids::DeviceId;
use crate::ids::GovernanceOpId;
use crate::ids::IrohEndpointId;
use crate::ids::PairingSessionId;
use crate::limits::PAIRING_BOOTSTRAP_BUNDLE_BYTES;
use crate::limits::PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS;
use crate::limits::PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS;
use crate::mailbox::bootstrap::PairingBootstrapAccountRoute;
use crate::manifest::DeviceRouteEnvelope;
use crate::pairing::PairingPreAuthorizationTranscript;
use crate::pairing::derive_pairing_transcript_digest;
use crate::pairing_bootstrap::PairingBootstrapCatchUpPlan;
use crate::pairing_bootstrap::PairingBootstrapDocuments;
use crate::pairing_bootstrap::PairingBootstrapHash;
use crate::wire::GovernanceActionKind;
use crate::wire::PairingTranscriptDigest;
use crate::wire::WireVersion;
use crate::{
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    manifest::DeviceManifest,
};
use serde::{Deserialize, Serialize};

extensions! {
    /// The pairing bundle's extension region.
    pub struct PairingBootstrapBundleExt {
        /// Rule G (AP-5): the source device's sticky account-core anchor generation. Absent means
        /// one. Critical: a reader that does not know it would seed the joiner at generation one
        /// and refuse the account's real checkpoints, so it must not install the bundle.
        1 => anchor_core_generation: u32,
    }
}

/// Existing encrypted bootstrap plaintext with current bounded account children.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapBundle {
    /// Existing account wire family.
    pub version: WireVersion,
    /// Nonzero authenticated pairing session identifier.
    pub session_id: PairingSessionId,
    /// Hash of the mutually authenticated pairing transcript.
    pub transcript_digest: PairingTranscriptDigest,
    /// Exact pending authorization included in this bundle.
    pub authorization_operation_id: GovernanceOpId,
    /// Existing root-signed governance envelope with current AUTHORIZE bytes.
    pub authorization_operation: GovernanceEnvelope,
    /// Canonical current manifest, bounded separately from later fields.
    pub manifest: CanonicalBytes<DeviceManifest, 262144>,
    /// Active source providing the bootstrap.
    pub source_device_id: DeviceId,
    /// Source's current authority generation.
    pub source_device_generation: u32,
    /// Stable source endpoint certified by the included manifest.
    pub source_endpoint_id: IrohEndpointId,
    /// Existing signed live-route body; no new transport trust is inferred.
    pub source_route: Option<DeviceRouteEnvelope>,
    /// Small private seed/roster fragment, never a full mailbox state page.
    pub account_route: Option<CanonicalBytes<PairingBootstrapAccountRoute, 36624>>,
    /// Existing complete-governance/catalog paging requirements.
    pub catch_up: PairingBootstrapCatchUpPlan,
    /// Existing bounded document catch-up hints.
    pub document_hints: PairingBootstrapDocuments,
    /// Preserved final E256 region included in the bootstrap commitment.
    pub ext: PairingBootstrapBundleExt,
}

impl PairingBootstrapBundle {
    /// Decodes the current root-authorized target; pending authority is not activation.
    pub fn authorized_target(&self) -> Result<DeviceAuthorizedPayload, CanonicalShapeError> {
        decode_canonical_body(
            self.authorization_operation
                .unsigned
                .id_body
                .action_payload
                .as_slice(),
        )
        .map_err(crate::codec::child_error)
    }

    /// Checks existing public, source, catch-up and document bindings plus new CB children.
    ///
    /// Signatures and complete account reduction remain separate required admission.
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_bootstrap_reservation()?;
        if self.session_id.as_bytes() == &[0; 16]
            || self.transcript_digest.as_bytes() == &[0; 32]
            || self.authorization_operation_id.as_bytes() == &[0; 32]
            || self.ext.anchor_core_generation == Some(0)
        {
            return Err(CanonicalShapeError::new("invalid pairing public binding"));
        }
        self.authorization_operation.validate_integrity()?;
        let manifest = self.manifest.decode().map_err(crate::codec::child_error)?;
        if self.authorization_operation.unsigned.governance_op_id != self.authorization_operation_id
            || self.authorization_operation.unsigned.id_body.account_id
                != manifest.id_body.account_id
            || self
                .authorization_operation
                .unsigned
                .id_body
                .action_kind
                .code()
                != GovernanceActionKind::AUTHORIZE.code()
        {
            return Err(CanonicalShapeError::new(
                "pairing authorization binding mismatch",
            ));
        }
        let source = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == self.source_device_id
                    && entry.device_generation == self.source_device_generation
            })
            .ok_or_else(|| CanonicalShapeError::new("pairing source is not active"))?;
        if self.source_device_id.as_bytes() == &[0; 32]
            || self.source_device_generation == 0
            || self.source_endpoint_id.as_bytes() == &[0; 32]
            || self.source_endpoint_id != source.iroh_endpoint_id
        {
            return Err(CanonicalShapeError::new("pairing source identity mismatch"));
        }
        if self.catch_up.governance_heads != manifest.id_body.governance_heads
            || self.catch_up.governance_page_records == 0
            || usize::from(self.catch_up.governance_page_records)
                > PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS
            || self.catch_up.document_catalog_page_records == 0
            || usize::from(self.catch_up.document_catalog_page_records)
                > PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS
            || !self.catch_up.require_complete_governance
            || !self.catch_up.require_complete_document_catalog
        {
            return Err(CanonicalShapeError::new("incomplete pairing catch-up plan"));
        }
        if let Some(route) = &self.account_route {
            route.decode().map_err(crate::codec::child_error)?;
        }
        self.validate_documents(manifest.id_body.account_id)?;
        if let Some(route) = &self.source_route {
            route
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid pairing source route"))?;
            if route.unsigned.account_id != manifest.id_body.account_id
                || route.unsigned.device_id != self.source_device_id
                || route.unsigned.device_generation != self.source_device_generation
            {
                return Err(CanonicalShapeError::new(
                    "pairing source route selector mismatch",
                ));
            }
        }
        Ok(())
    }

    fn validate_bootstrap_reservation(&self) -> Result<(), CanonicalShapeError> {
        use crate::codec::ExtensionRegion;
        let total = postcard::experimental::serialized_size(self)
            .map_err(|_| CanonicalShapeError::new("pairing bundle size cannot be measured"))?;
        let mailbox = postcard::experimental::serialized_size(&self.account_route)
            .map_err(|_| CanonicalShapeError::new("pairing route size cannot be measured"))?;
        let other = total
            .checked_sub(mailbox)
            .and_then(|bytes| bytes.checked_sub(usize::from(self.ext.is_empty())))
            .ok_or_else(|| CanonicalShapeError::new("pairing bundle size arithmetic failed"))?;
        if other > PAIRING_BOOTSTRAP_BUNDLE_BYTES - 40 * 1024 {
            return Err(CanonicalShapeError::new(
                "pairing content exceeds reserved non-mailbox budget",
            ));
        }
        Ok(())
    }

    fn validate_documents(
        &self,
        account: crate::ids::AccountId,
    ) -> Result<(), CanonicalShapeError> {
        let documents = self.document_hints.as_slice();
        if documents
            .iter()
            .zip(documents.iter().skip(1))
            .any(|(a, b)| a.document_id >= b.document_id)
        {
            return Err(CanonicalShapeError::new(
                "pairing documents are not sorted and distinct",
            ));
        }
        let scope =
            derive_scope_id(&ScopeIdBody::account(account)).map_err(crate::codec::child_error)?;
        for document in documents {
            document
                .validate_shape()
                .map_err(|_| CanonicalShapeError::new("invalid pairing document"))?;
            let matches = document
                .document
                .account
                .as_ref()
                .is_some_and(|body| body.scope_id == scope)
                || document
                    .document
                    .relationship
                    .as_ref()
                    .is_some_and(|body| body.owner_account == account);
            if !matches {
                return Err(CanonicalShapeError::new(
                    "pairing document account mismatch",
                ));
            }
        }
        Ok(())
    }

    /// Requires the existing pending AUTHORIZE meaning for a new pairing install.
    pub fn validate_pairing_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()?;
        if self
            .authorization_operation
            .unsigned
            .id_body
            .action_schema_version
            != 2
        {
            return Err(CanonicalShapeError::new(
                "pairing requires pending authorization",
            ));
        }
        Ok(())
    }

    /// Checks target and approver bindings against the authenticated existing transcript.
    pub fn validate_for_transcript(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), CanonicalShapeError> {
        self.validate_pairing_shape()?;
        let digest =
            derive_pairing_transcript_digest(transcript).map_err(crate::codec::child_error)?;
        let manifest = self.manifest.decode().map_err(crate::codec::child_error)?;
        let target = self.authorized_target()?;
        if self.session_id != transcript.offer.session_id
            || self.transcript_digest != digest
            || self.source_device_id != transcript.challenge.approver_device_id
            || self.source_device_generation != transcript.challenge.approver_device_generation
            || self.source_endpoint_id != transcript.challenge.approver_endpoint_id
            || manifest.id_body.account_id != transcript.challenge.requested_account_id
            || target.device_id != transcript.offer.initiator_device_id
            || target.device_generation != transcript.offer.proposed_device_generation
            || target.signing_public_key != transcript.offer.signing_public_key
            || target.encryption_public_key != transcript.offer.encryption_public_key
            || target.iroh_endpoint_id != transcript.offer.initiator_endpoint_id
        {
            return Err(CanonicalShapeError::new(
                "pairing transcript binding mismatch",
            ));
        }
        Ok(())
    }

    /// Preserves recovery-source and authorization-proposal binding for pairing recovery.
    ///
    /// The serving sibling can differ from the original approver, but its current
    /// certified identity and the target's authenticated transcript must match.
    pub fn validate_for_recovery(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
        proposal: &crate::pairing::PairingAuthorizationProposal,
        source: crate::pairing_recovery::PairingRecoveryDeviceSelector,
        source_endpoint: IrohEndpointId,
    ) -> Result<(), CanonicalShapeError> {
        self.validate_pairing_shape()?;
        proposal.validate_for_transcript(transcript)?;
        let manifest = self.manifest.decode().map_err(crate::codec::child_error)?;
        let target = self.authorized_target()?;
        let digest =
            derive_pairing_transcript_digest(transcript).map_err(crate::codec::child_error)?;
        if self.session_id != transcript.offer.session_id
            || self.transcript_digest != digest
            || manifest.id_body.account_id != transcript.challenge.requested_account_id
            || source.account_id != manifest.id_body.account_id
            || self.source_device_id != source.device_id
            || self.source_device_generation != source.device_generation
            || self.source_endpoint_id != source_endpoint
            || target.device_id != transcript.offer.initiator_device_id
            || target.device_generation != transcript.offer.proposed_device_generation
            || target.signing_public_key != transcript.offer.signing_public_key
            || target.encryption_public_key != transcript.offer.encryption_public_key
            || target.iroh_endpoint_id != transcript.offer.initiator_endpoint_id
            || target.signing_public_key != proposal.signing_public_key
            || target.encryption_public_key != proposal.encryption_public_key
            || target.iroh_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
        {
            return Err(CanonicalShapeError::new(
                "pairing recovery target or source mismatch",
            ));
        }
        Ok(())
    }
}

/// Hashes the complete bounded canonical installed bundle using the existing domain.
pub fn derive_pairing_bootstrap_hash(
    bundle: &PairingBootstrapBundle,
) -> Result<PairingBootstrapHash, crate::codec::CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(bundle)?;
    Ok(PairingBootstrapHash::from_bytes(blake3::derive_key(
        "hub.pairing-bootstrap-hash.v1",
        &canonical,
    )))
}

canonical_body!(PairingBootstrapBundle, "pairing-bootstrap-bundle-v1", PAIRING_BOOTSTRAP_BUNDLE_BYTES,
PairingBootstrapBundle::validate_shape => |error| error;
ext = 256;
nested = |value: &PairingBootstrapBundle| {
    crate::codec::validate_nested_body(&value.authorization_operation)?;
    value.manifest.decode()?;
    if let Some(route) = &value.source_route { crate::codec::validate_nested_body(route)?; }
    if let Some(route) = &value.account_route { route.decode()?; }
    Ok(())
});

impl std::fmt::Debug for PairingBootstrapBundle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingBootstrapBundle")
            .field("document_hint_count", &self.document_hints.len())
            .field("manifest_bytes", &self.manifest.as_bytes().len())
            .field("has_mailbox_fragment", &self.account_route.is_some())
            .finish_non_exhaustive()
    }
}

impl PairingBootstrapBundle {
    /// Checks advisory live-route evidence separately from account membership and bootstrap trust.
    pub fn validate_source_route_shape(&self) -> Result<(), super::PairingBootstrapShapeError> {
        if let Some(route) = &self.source_route {
            let manifest = self
                .manifest
                .decode()
                .map_err(|_| super::PairingBootstrapShapeError::InvalidSourceRoute)?;
            route
                .validate_shape()
                .map_err(|_| super::PairingBootstrapShapeError::InvalidSourceRoute)?;
            if route.unsigned.account_id != manifest.id_body.account_id
                || route.unsigned.device_id != self.source_device_id
                || route.unsigned.device_generation != self.source_device_generation
            {
                return Err(super::PairingBootstrapShapeError::InvalidSourceRoute);
            }
        }
        Ok(())
    }
}
