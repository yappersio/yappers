//! Canonical post-authorization pairing recovery bodies.

use crate::codec::{CanonicalShapeError, canonical_body};
use serde::{Deserialize, Serialize};

use crate::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId},
    limits::{
        PAIRING_RECOVERY_BOOTSTRAP_BYTES, PAIRING_RECOVERY_BOOTSTRAP_METADATA_BYTES,
        PAIRING_RECOVERY_BOOTSTRAP_UNSIGNED_BYTES, PAIRING_RECOVERY_CIPHERTEXT_BYTES,
        PAIRING_RECOVERY_INSTALLED_BYTES, PAIRING_RECOVERY_INSTALLED_UNSIGNED_BYTES,
        PAIRING_RECOVERY_REQUEST_BYTES, PAIRING_RECOVERY_REQUEST_UNSIGNED_BYTES,
    },
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    pairing_bootstrap::PairingBootstrapHash,
    wire::{
        Ed25519Signature, HpkeEncapsulation, PairingRecoveryPurpose, PairingRecoveryRole,
        PairingTranscriptDigest, WireVersion,
    },
};

pub const PAIRING_RECOVERY_REQUEST_SIGNATURE_DOMAIN: &[u8] =
    b"hub.pairing-recovery-request-signature.v1";
pub const PAIRING_RECOVERY_BOOTSTRAP_SIGNATURE_DOMAIN: &[u8] =
    b"hub.pairing-recovery-bootstrap-signature.v1";
pub const PAIRING_RECOVERY_INSTALLED_SIGNATURE_DOMAIN: &[u8] =
    b"hub.pairing-recovery-installed-signature.v1";
pub const PAIRING_RECOVERY_HPKE_INFO_DOMAIN: &[u8] = b"hub.pairing-recovery-bootstrap-hpke-info.v1";
pub const PAIRING_RECOVERY_HPKE_AAD_DOMAIN: &[u8] = b"hub.pairing-recovery-bootstrap-aad.v1";
pub const PAIRING_RECOVERY_EXPORTER_LABEL: &[u8] = b"EXPORTER-hub-pairing-recovery-v1";
pub const PAIRING_RECOVERY_EXPORTER_DIGEST_DOMAIN: &str = "hub.pairing-recovery-exporter-digest.v1";
pub const PAIRING_RECOVERY_PROPOSAL_HASH_DOMAIN: &str = "hub.pairing-recovery-proposal-hash.v1";

pub type PairingRecoveryCiphertext = BoundedBytes<PAIRING_RECOVERY_CIPHERTEXT_BYTES>;

macro_rules! fixed_bytes {
    ($name:ident) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name([u8; 32]);

        impl $name {
            pub const BYTE_LEN: usize = 32;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }
        }
    };
}

fixed_bytes!(PairingRecoveryNonce);
fixed_bytes!(PairingRecoveryExporterDigest);
fixed_bytes!(PairingRecoveryProposalHash);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryDeviceSelector {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryRequestUnsigned {
    pub version: WireVersion,
    pub purpose: PairingRecoveryPurpose,
    pub role: PairingRecoveryRole,
    pub transcript: PairingPreAuthorizationTranscript,
    pub authorization_proposal: PairingAuthorizationProposal,
    pub requester: PairingRecoveryDeviceSelector,
    pub source: PairingRecoveryDeviceSelector,
    pub requester_endpoint_id: IrohEndpointId,
    pub source_endpoint_id: IrohEndpointId,
    pub requester_nonce: PairingRecoveryNonce,
    pub exporter_digest: PairingRecoveryExporterDigest,
    pub activation: Option<crate::governance::GovernanceEnvelope>,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryRequest {
    pub version: WireVersion,
    pub unsigned: PairingRecoveryRequestUnsigned,
    pub requester_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryBootstrapEnvelopeMetadata {
    pub version: WireVersion,
    pub purpose: PairingRecoveryPurpose,
    pub role: PairingRecoveryRole,
    pub transcript_digest: PairingTranscriptDigest,
    pub proposal_hash: PairingRecoveryProposalHash,
    pub requester: PairingRecoveryDeviceSelector,
    pub source: PairingRecoveryDeviceSelector,
    pub requester_endpoint_id: IrohEndpointId,
    pub source_endpoint_id: IrohEndpointId,
    pub requester_nonce: PairingRecoveryNonce,
    pub source_nonce: PairingRecoveryNonce,
    pub exporter_digest: PairingRecoveryExporterDigest,
    pub authorization_operation_id: GovernanceOpId,
    pub bootstrap_hash: PairingBootstrapHash,
    pub encapsulation: HpkeEncapsulation,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryBootstrapUnsigned {
    pub version: WireVersion,
    pub metadata: PairingRecoveryBootstrapEnvelopeMetadata,
    pub ciphertext: PairingRecoveryCiphertext,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryBootstrap {
    pub version: WireVersion,
    pub unsigned: PairingRecoveryBootstrapUnsigned,
    pub source_signature: Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryInstalledUnsigned {
    pub version: WireVersion,
    pub purpose: PairingRecoveryPurpose,
    pub role: PairingRecoveryRole,
    pub transcript_digest: PairingTranscriptDigest,
    pub proposal_hash: PairingRecoveryProposalHash,
    pub requester: PairingRecoveryDeviceSelector,
    pub source: PairingRecoveryDeviceSelector,
    pub requester_endpoint_id: IrohEndpointId,
    pub source_endpoint_id: IrohEndpointId,
    pub requester_nonce: PairingRecoveryNonce,
    pub source_nonce: PairingRecoveryNonce,
    pub exporter_digest: PairingRecoveryExporterDigest,
    pub authorization_operation_id: GovernanceOpId,
    pub bootstrap_hash: PairingBootstrapHash,
    pub activation: crate::governance::GovernanceEnvelope,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRecoveryInstalled {
    pub version: WireVersion,
    pub unsigned: PairingRecoveryInstalledUnsigned,
    pub requester_signature: Ed25519Signature,
}

impl PairingRecoveryDeviceSelector {
    fn validate_shape(self) -> Result<(), PairingRecoveryShapeError> {
        if all_zero(self.account_id.as_bytes())
            || all_zero(self.device_id.as_bytes())
            || self.device_generation == 0
        {
            return Err(PairingRecoveryShapeError::InvalidSelector);
        }
        Ok(())
    }
}

impl PairingRecoveryRequestUnsigned {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        if !self.purpose.is_known() {
            return Err(PairingRecoveryShapeError::UnknownPurpose(
                self.purpose.code(),
            ));
        }
        if self.purpose != PairingRecoveryPurpose::POST_AUTHORIZATION {
            return Err(PairingRecoveryShapeError::InvalidPurpose);
        }
        if self.role != PairingRecoveryRole::REQUESTER {
            return Err(PairingRecoveryShapeError::InvalidRole);
        }
        self.transcript
            .validate_shape()
            .map_err(|_| PairingRecoveryShapeError::InvalidProposal)?;
        self.authorization_proposal
            .validate_for_transcript(&self.transcript)
            .map_err(|_| PairingRecoveryShapeError::InvalidProposal)?;
        validate_public_binding(
            self.requester,
            self.source,
            self.requester_endpoint_id,
            self.source_endpoint_id,
            self.requester_nonce,
            self.exporter_digest,
        )?;
        let proposal = &self.authorization_proposal;
        if self.requester.account_id != proposal.requested_account_id
            || self.requester.device_id != proposal.initiator_device_id
            || self.requester.device_generation != proposal.proposed_device_generation
            || self.requester_endpoint_id != proposal.stable_device_proof.unsigned.iroh_endpoint_id
        {
            return Err(PairingRecoveryShapeError::RequestMismatch);
        }
        if let Some(activation) = &self.activation {
            validate_activation(activation, self.requester, None)?;
            let crate::governance::GovernanceSigner::Device { signing_public_key } =
                activation.signer
            else {
                return Err(PairingRecoveryShapeError::RequestMismatch);
            };
            if signing_public_key != proposal.signing_public_key {
                return Err(PairingRecoveryShapeError::RequestMismatch);
            }
        }
        Ok(())
    }
}

impl PairingRecoveryRequest {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        self.unsigned.validate_shape()?;
        if self.version != self.unsigned.version {
            return Err(PairingRecoveryShapeError::VersionMismatch);
        }
        if all_zero(self.requester_signature.as_bytes()) {
            return Err(PairingRecoveryShapeError::ZeroSignature);
        }
        Ok(())
    }
}

impl PairingRecoveryBootstrapEnvelopeMetadata {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        if !self.purpose.is_known() {
            return Err(PairingRecoveryShapeError::UnknownPurpose(
                self.purpose.code(),
            ));
        }
        if self.purpose != PairingRecoveryPurpose::POST_AUTHORIZATION {
            return Err(PairingRecoveryShapeError::InvalidPurpose);
        }
        if self.role != PairingRecoveryRole::SOURCE {
            return Err(PairingRecoveryShapeError::InvalidRole);
        }
        validate_public_binding(
            self.requester,
            self.source,
            self.requester_endpoint_id,
            self.source_endpoint_id,
            self.requester_nonce,
            self.exporter_digest,
        )?;
        if all_zero(self.transcript_digest.as_bytes())
            || all_zero(self.proposal_hash.as_bytes())
            || all_zero(self.source_nonce.as_bytes())
            || all_zero(self.authorization_operation_id.as_bytes())
            || all_zero(self.bootstrap_hash.as_bytes())
            || all_zero(self.encapsulation.as_bytes())
        {
            return Err(PairingRecoveryShapeError::InvalidBootstrapBinding);
        }
        Ok(())
    }

    pub fn validate_for_request(
        &self,
        request: &PairingRecoveryRequest,
    ) -> Result<(), PairingRecoveryShapeError> {
        self.validate_shape()?;
        request.validate_shape()?;
        if self.transcript_digest != request.unsigned.authorization_proposal.transcript_digest
            || self.proposal_hash
                != derive_pairing_recovery_proposal_hash(&request.unsigned.authorization_proposal)?
            || self.requester != request.unsigned.requester
            || self.source != request.unsigned.source
            || self.requester_endpoint_id != request.unsigned.requester_endpoint_id
            || self.source_endpoint_id != request.unsigned.source_endpoint_id
            || self.requester_nonce != request.unsigned.requester_nonce
            || self.exporter_digest != request.unsigned.exporter_digest
        {
            return Err(PairingRecoveryShapeError::RequestMismatch);
        }
        Ok(())
    }
}

impl PairingRecoveryBootstrapUnsigned {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        self.metadata.validate_shape()?;
        if self.version != self.metadata.version {
            return Err(PairingRecoveryShapeError::VersionMismatch);
        }
        if self.ciphertext.is_empty() {
            return Err(PairingRecoveryShapeError::InvalidCiphertext);
        }
        Ok(())
    }
}

impl PairingRecoveryBootstrap {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        self.unsigned.validate_shape()?;
        if self.version != self.unsigned.version {
            return Err(PairingRecoveryShapeError::VersionMismatch);
        }
        if all_zero(self.source_signature.as_bytes()) {
            return Err(PairingRecoveryShapeError::ZeroSignature);
        }
        Ok(())
    }

    pub fn validate_for_request(
        &self,
        request: &PairingRecoveryRequest,
    ) -> Result<(), PairingRecoveryShapeError> {
        self.validate_shape()?;
        self.unsigned.metadata.validate_for_request(request)
    }
}

impl PairingRecoveryInstalledUnsigned {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        if !self.purpose.is_known() {
            return Err(PairingRecoveryShapeError::UnknownPurpose(
                self.purpose.code(),
            ));
        }
        if self.purpose != PairingRecoveryPurpose::POST_AUTHORIZATION {
            return Err(PairingRecoveryShapeError::InvalidPurpose);
        }
        if self.role != PairingRecoveryRole::REQUESTER {
            return Err(PairingRecoveryShapeError::InvalidRole);
        }
        validate_public_binding(
            self.requester,
            self.source,
            self.requester_endpoint_id,
            self.source_endpoint_id,
            self.requester_nonce,
            self.exporter_digest,
        )?;
        if all_zero(self.transcript_digest.as_bytes())
            || all_zero(self.proposal_hash.as_bytes())
            || all_zero(self.source_nonce.as_bytes())
            || all_zero(self.authorization_operation_id.as_bytes())
            || all_zero(self.bootstrap_hash.as_bytes())
        {
            return Err(PairingRecoveryShapeError::InvalidInstalledBinding);
        }
        validate_activation(
            &self.activation,
            self.requester,
            Some(self.authorization_operation_id),
        )?;
        Ok(())
    }
}

fn validate_activation(
    activation: &crate::governance::GovernanceEnvelope,
    requester: PairingRecoveryDeviceSelector,
    authorization_id: Option<GovernanceOpId>,
) -> Result<(), PairingRecoveryShapeError> {
    activation
        .validate_integrity()
        .map_err(|_| PairingRecoveryShapeError::RequestMismatch)?;
    let payload: crate::governance::DeviceActivatedPayload =
        crate::codec::decode_canonical_body(activation.unsigned.id_body.action_payload.as_slice())
            .map_err(|_| PairingRecoveryShapeError::RequestMismatch)?;
    if payload.account_id != requester.account_id
        || payload.device_id != requester.device_id
        || payload.device_generation != requester.device_generation
        || authorization_id.is_some_and(|id| id != payload.authorization_op_id)
    {
        return Err(PairingRecoveryShapeError::RequestMismatch);
    }
    Ok(())
}

impl PairingRecoveryInstalled {
    pub fn validate_shape(&self) -> Result<(), PairingRecoveryShapeError> {
        validate_version(self.version)?;
        self.unsigned.validate_shape()?;
        if self.version != self.unsigned.version {
            return Err(PairingRecoveryShapeError::VersionMismatch);
        }
        if all_zero(self.requester_signature.as_bytes()) {
            return Err(PairingRecoveryShapeError::ZeroSignature);
        }
        Ok(())
    }

    pub fn validate_for_bootstrap(
        &self,
        bootstrap: &PairingRecoveryBootstrap,
    ) -> Result<(), PairingRecoveryShapeError> {
        self.validate_shape()?;
        bootstrap.validate_shape()?;
        let metadata = &bootstrap.unsigned.metadata;
        let unsigned = &self.unsigned;
        if unsigned.transcript_digest != metadata.transcript_digest
            || unsigned.proposal_hash != metadata.proposal_hash
            || unsigned.requester != metadata.requester
            || unsigned.source != metadata.source
            || unsigned.requester_endpoint_id != metadata.requester_endpoint_id
            || unsigned.source_endpoint_id != metadata.source_endpoint_id
            || unsigned.requester_nonce != metadata.requester_nonce
            || unsigned.source_nonce != metadata.source_nonce
            || unsigned.exporter_digest != metadata.exporter_digest
            || unsigned.authorization_operation_id != metadata.authorization_operation_id
            || unsigned.bootstrap_hash != metadata.bootstrap_hash
        {
            return Err(PairingRecoveryShapeError::BootstrapMismatch);
        }
        Ok(())
    }
}

pub fn derive_pairing_recovery_proposal_hash(
    proposal: &PairingAuthorizationProposal,
) -> Result<PairingRecoveryProposalHash, PairingRecoveryShapeError> {
    let canonical =
        encode_canonical_body(proposal).map_err(|_| PairingRecoveryShapeError::InvalidProposal)?;
    Ok(PairingRecoveryProposalHash::from_bytes(blake3::derive_key(
        PAIRING_RECOVERY_PROPOSAL_HASH_DOMAIN,
        &canonical,
    )))
}

fn pairing_recovery_shape_error(
    reason: &'static str,
    error: PairingRecoveryShapeError,
) -> CanonicalShapeError {
    match error {
        PairingRecoveryShapeError::UnknownPurpose(code) => CanonicalShapeError::unknown(code),
        _ => CanonicalShapeError::new(reason),
    }
}

fn validate_version(version: WireVersion) -> Result<(), PairingRecoveryShapeError> {
    if version != WireVersion::new() {
        return Err(PairingRecoveryShapeError::UnsupportedVersion);
    }
    Ok(())
}

fn validate_public_binding(
    requester: PairingRecoveryDeviceSelector,
    source: PairingRecoveryDeviceSelector,
    requester_endpoint_id: IrohEndpointId,
    source_endpoint_id: IrohEndpointId,
    requester_nonce: PairingRecoveryNonce,
    exporter_digest: PairingRecoveryExporterDigest,
) -> Result<(), PairingRecoveryShapeError> {
    requester.validate_shape()?;
    source.validate_shape()?;
    if requester.account_id != source.account_id
        || requester == source
        || all_zero(requester_endpoint_id.as_bytes())
        || all_zero(source_endpoint_id.as_bytes())
        || requester_endpoint_id == source_endpoint_id
    {
        return Err(PairingRecoveryShapeError::InvalidPeerBinding);
    }
    if all_zero(requester_nonce.as_bytes()) || all_zero(exporter_digest.as_bytes()) {
        return Err(PairingRecoveryShapeError::InvalidFreshBinding);
    }
    Ok(())
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl std::fmt::Debug for PairingRecoveryBootstrapUnsigned {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingRecoveryBootstrapUnsigned")
            .field("version", &self.version)
            .field("metadata", &self.metadata)
            .field("ciphertext", &"[REDACTED]")
            .finish()
    }
}

impl std::fmt::Debug for PairingRecoveryBootstrap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingRecoveryBootstrap")
            .field("version", &self.version)
            .field("unsigned", &self.unsigned)
            .field("source_signature", &self.source_signature)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingRecoveryShapeError {
    #[error("pairing recovery wire version is unsupported")]
    UnsupportedVersion,
    #[error("pairing recovery nested wire versions do not match")]
    VersionMismatch,
    #[error("pairing recovery selector is invalid")]
    InvalidSelector,
    #[error("pairing recovery purpose is invalid")]
    InvalidPurpose,
    #[error("pairing recovery purpose {0} is unknown to this build")]
    UnknownPurpose(u16),
    #[error("pairing recovery role is invalid for body")]
    InvalidRole,
    #[error("pairing recovery proposal is invalid")]
    InvalidProposal,
    #[error("pairing recovery requester does not match proposal")]
    RequestMismatch,
    #[error("pairing recovery peer binding is invalid")]
    InvalidPeerBinding,
    #[error("pairing recovery nonce or exporter digest is zero")]
    InvalidFreshBinding,
    #[error("pairing recovery signature is zero")]
    ZeroSignature,
    #[error("pairing recovery bootstrap binding is invalid")]
    InvalidBootstrapBinding,
    #[error("pairing recovery ciphertext or source signature is invalid")]
    InvalidCiphertext,
    #[error("pairing recovery installed binding is invalid")]
    InvalidInstalledBinding,
    #[error("pairing recovery installed acknowledgement does not match bootstrap")]
    BootstrapMismatch,
}

canonical_body!(
    PairingRecoveryRequestUnsigned,
    "pairing-recovery-request-unsigned-v1",
    PAIRING_RECOVERY_REQUEST_UNSIGNED_BYTES,
    PairingRecoveryRequestUnsigned::validate_shape
    => |error| pairing_recovery_shape_error(
        "invalid pairing-recovery-request-unsigned-v1",
        error
    );
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PairingRecoveryRequestUnsigned| {
crate::codec::validate_nested_body(&value.transcript)?;
crate::codec::validate_nested_body(&value.authorization_proposal)?;
if let Some(nested_0) = &value.activation {
crate::codec::validate_nested_body(nested_0)?;
}
Ok(())
}
);
canonical_body!(
    PairingRecoveryRequest,
    "pairing-recovery-request-v1",
    PAIRING_RECOVERY_REQUEST_BYTES,
    PairingRecoveryRequest::validate_shape
    => |error| pairing_recovery_shape_error("invalid pairing-recovery-request-v1", error);
    nested = |value: &PairingRecoveryRequest| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    PairingRecoveryBootstrapEnvelopeMetadata,
    "pairing-recovery-bootstrap-envelope-metadata-v1",
    PAIRING_RECOVERY_BOOTSTRAP_METADATA_BYTES,
    PairingRecoveryBootstrapEnvelopeMetadata::validate_shape
);
canonical_body!(
    PairingRecoveryBootstrapUnsigned,
    "pairing-recovery-bootstrap-unsigned-v1",
    PAIRING_RECOVERY_BOOTSTRAP_UNSIGNED_BYTES,
    PairingRecoveryBootstrapUnsigned::validate_shape
    => |error| pairing_recovery_shape_error(
        "invalid pairing-recovery-bootstrap-unsigned-v1",
        error
    );
    ext = crate::limits::SMALL_EXTENSION_BYTES
);
canonical_body!(
    PairingRecoveryBootstrap,
    "pairing-recovery-bootstrap-v1",
    PAIRING_RECOVERY_BOOTSTRAP_BYTES,
    PairingRecoveryBootstrap::validate_shape
    => |error| pairing_recovery_shape_error("invalid pairing-recovery-bootstrap-v1", error);
    nested = |value: &PairingRecoveryBootstrap| crate::codec::validate_nested_body(&value.unsigned)
);
canonical_body!(
    PairingRecoveryInstalledUnsigned,
    "pairing-recovery-installed-unsigned-v1",
    PAIRING_RECOVERY_INSTALLED_UNSIGNED_BYTES,
    PairingRecoveryInstalledUnsigned::validate_shape
    => |error| pairing_recovery_shape_error(
        "invalid pairing-recovery-installed-unsigned-v1",
        error
    );
    ext = crate::limits::SMALL_EXTENSION_BYTES;
    nested = |value: &PairingRecoveryInstalledUnsigned| crate::codec::validate_nested_body(&value.activation)
);
canonical_body!(
    PairingRecoveryInstalled,
    "pairing-recovery-installed-v1",
    PAIRING_RECOVERY_INSTALLED_BYTES,
    PairingRecoveryInstalled::validate_shape
    => |error| pairing_recovery_shape_error("invalid pairing-recovery-installed-v1", error);
    nested = |value: &PairingRecoveryInstalled| crate::codec::validate_nested_body(&value.unsigned)
);
