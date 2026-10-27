//! Bounded root-free pairing bootstrap bodies.

mod current;
pub use crate::mailbox_next::bootstrap::PairingBootstrapAccountRoute;
pub use current::{PairingBootstrapBundle, derive_pairing_bootstrap_hash};

use crate::codec::canonical_body;
use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DocumentId, GovernanceOpId, PairingSessionId},
    limits::{
        PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES, PAIRING_BOOTSTRAP_CONFIRMATION_BYTES,
        PAIRING_BOOTSTRAP_ENVELOPE_BYTES, SYNC_OFFER_DOCUMENTS,
    },
    wire::{
        HpkeEncapsulation, PairingConfirmationCiphertext, PairingTranscriptDigest, WireVersion,
    },
};

pub type PairingBootstrapDocuments = BoundedVec<PairingBootstrapDocumentHint, SYNC_OFFER_DOCUMENTS>;
pub type PairingBootstrapCiphertext = BoundedBytes<PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapHash([u8; 32]);

impl PairingBootstrapHash {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapDocumentHint {
    pub document_id: DocumentId,
    pub document: SyncDocumentDescriptor,
    pub heads: SyncHeads,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapCatchUpPlan {
    pub governance_heads: GovernanceRefs,
    pub governance_page_records: u16,
    pub document_catalog_page_records: u16,
    pub require_complete_governance: bool,
    pub require_complete_document_catalog: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapEnvelope {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub transcript_digest: PairingTranscriptDigest,
    pub authorization_operation_id: GovernanceOpId,
    pub bootstrap_hash: PairingBootstrapHash,
    pub encapsulation: HpkeEncapsulation,
    pub ciphertext: PairingBootstrapCiphertext,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingBootstrapConfirmation {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub authorization_operation_id: GovernanceOpId,
    /// Exact delivered bundle, bound by this connection's PSK/exporter proof.
    /// The activation separately commits to the bootstrap already installed durably.
    pub bootstrap_hash: PairingBootstrapHash,
    pub encapsulation: HpkeEncapsulation,
    pub ciphertext: PairingConfirmationCiphertext,
    pub activation: GovernanceEnvelope,
    pub ext: crate::codec::OpaqueExtensions,
}

impl PairingBootstrapDocumentHint {
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        if self
            .document
            .derive_document_id()
            .map_err(|_| PairingBootstrapShapeError::InvalidDocument)?
            != self.document_id
            || self
                .heads
                .as_slice()
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
        {
            return Err(PairingBootstrapShapeError::InvalidDocument);
        }
        Ok(())
    }
}

impl PairingBootstrapEnvelope {
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        validate_public_binding(
            self.session_id,
            self.transcript_digest,
            self.authorization_operation_id,
        )?;
        if all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.encapsulation.as_bytes())
            || self.ciphertext.is_empty()
        {
            return Err(PairingBootstrapShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

impl PairingBootstrapConfirmation {
    pub fn validate_shape(&self) -> Result<(), PairingBootstrapShapeError> {
        if all_zero(self.session_id.as_bytes())
            || all_zero(self.authorization_operation_id.as_bytes())
            || all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.encapsulation.as_bytes())
            || all_zero(self.ciphertext.as_bytes())
        {
            return Err(PairingBootstrapShapeError::InvalidCiphertext);
        }
        {
            let activation = &self.activation;
            activation
                .validate_integrity()
                .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)?;
            let payload = crate::codec::decode_canonical_body::<
                crate::governance::DeviceActivatedPayload,
            >(activation.unsigned.id_body.action_payload.as_slice())
            .map_err(|_| PairingBootstrapShapeError::InvalidAuthorization)?;
            if payload.authorization_op_id != self.authorization_operation_id {
                return Err(PairingBootstrapShapeError::InvalidAuthorization);
            }
        }
        Ok(())
    }
}

fn validate_public_binding(
    session_id: PairingSessionId,
    transcript_digest: PairingTranscriptDigest,
    operation_id: GovernanceOpId,
) -> Result<(), PairingBootstrapShapeError> {
    if all_zero(session_id.as_bytes())
        || all_zero(transcript_digest.as_bytes())
        || all_zero(operation_id.as_bytes())
    {
        return Err(PairingBootstrapShapeError::InvalidPublicBinding);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

macro_rules! redacted_debug {
    ($type:ty, $name:literal) => {
        impl std::fmt::Debug for $type {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(concat!($name, "([REDACTED])"))
            }
        }
    };
}
redacted_debug!(PairingBootstrapEnvelope, "PairingBootstrapEnvelope");
redacted_debug!(PairingBootstrapConfirmation, "PairingBootstrapConfirmation");

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingBootstrapShapeError {
    #[error("pairing bootstrap public binding is invalid")]
    InvalidPublicBinding,
    #[error("pairing bootstrap authorization operation is invalid")]
    InvalidAuthorization,
    #[error("pairing bootstrap manifest is invalid")]
    InvalidManifest,
    #[error("pairing bootstrap stable source selector or EndpointId is invalid")]
    InvalidSourceBinding,
    #[error("pairing bootstrap source route is invalid")]
    InvalidSourceRoute,
    #[error("pairing bootstrap document hint is invalid")]
    InvalidDocument,
    #[error("pairing bootstrap document hints must be sorted and unique")]
    DocumentsNotSortedUnique,
    #[error("pairing bootstrap document belongs to another account")]
    DocumentAccountMismatch,
    #[error("pairing bootstrap catch-up plan is incomplete or out of bounds")]
    InvalidCatchUpPlan,
    #[error("pairing bootstrap account mailbox route is invalid")]
    InvalidAccountRoute,
    #[error("pairing bootstrap transcript does not match")]
    TranscriptMismatch,
    #[error("pairing bootstrap target device is absent")]
    TargetDeviceMissing,
    #[error("pairing bootstrap target device does not match transcript")]
    TargetDeviceMismatch,
    #[error("pairing bootstrap ciphertext is invalid")]
    InvalidCiphertext,
}

canonical_body!(
    PairingBootstrapEnvelope,
    "pairing-bootstrap-envelope-v1",
    PAIRING_BOOTSTRAP_ENVELOPE_BYTES,
    PairingBootstrapEnvelope::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    PairingBootstrapConfirmation,
    "pairing-bootstrap-confirmation-v1",
    PAIRING_BOOTSTRAP_CONFIRMATION_BYTES,
    PairingBootstrapConfirmation::validate_shape;
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PairingBootstrapConfirmation| crate::codec::validate_nested_body(&value.activation)
);
