//! Bounded pairing offer, QR payload, approver challenge, and public transcript bodies.

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, decode_canonical_body, private,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId, PairingSessionId},
    limits::{
        DIRECT_ADDRESS_STRING_BYTES, PAIRING_APPROVER_CHALLENGE_BYTES,
        PAIRING_AUTHORIZATION_PROPOSAL_BYTES, PAIRING_AUTHORIZATION_REQUEST_BYTES,
        PAIRING_COMPLETION_BYTES, PAIRING_CONFIRMATION_BYTES, PAIRING_DIRECT_ADDRESSES,
        PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES, PAIRING_QR_PAYLOAD_BYTES, PAIRING_RELAY_URLS,
        PAIRING_SESSION_OFFER_BYTES, RELAY_URL_BYTES,
    },
    manifest::{DeviceManifest, DeviceRouteEnvelope, ManifestGovernanceProof},
    manifest_authority::ManifestAuthorityCarrier,
    wire::{
        Ed25519PublicKey, HpkeEncapsulation, PairingConfirmationCiphertext,
        PairingConfirmationDigest, PairingConfirmationRole, PairingMode, PairingNonce,
        PairingTranscriptDigest, WireVersion, X25519PublicKey,
    },
};

pub const PAIRING_SESSION_SECRET_BYTES: usize = 32;

pub type PairingDirectAddresses =
    BoundedVec<BoundedString<DIRECT_ADDRESS_STRING_BYTES>, PAIRING_DIRECT_ADDRESSES>;
pub type PairingRelayUrls = BoundedVec<BoundedString<RELAY_URL_BYTES>, PAIRING_RELAY_URLS>;

#[derive(PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct PairingSessionSecret([u8; PAIRING_SESSION_SECRET_BYTES]);

impl PairingSessionSecret {
    #[must_use]
    pub const fn from_bytes(bytes: [u8; PAIRING_SESSION_SECRET_BYTES]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; PAIRING_SESSION_SECRET_BYTES] {
        &self.0
    }
}

impl std::fmt::Debug for PairingSessionSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("PairingSessionSecret([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingSessionOffer {
    pub version: WireVersion,
    pub mode: PairingMode,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub initiator_endpoint_id: IrohEndpointId,
    pub initiator_device_id: DeviceId,
    pub proposed_device_generation: u32,
    pub signing_public_key: Ed25519PublicKey,
    pub encryption_public_key: X25519PublicKey,
    pub direct_addresses: PairingDirectAddresses,
    pub relay_urls: PairingRelayUrls,
    pub initiator_nonce: PairingNonce,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingQrPayload {
    pub version: WireVersion,
    pub offer: PairingSessionOffer,
    pub session_secret: PairingSessionSecret,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingApproverChallenge {
    pub version: WireVersion,
    pub mode: PairingMode,
    pub session_id: PairingSessionId,
    pub requested_account_id: AccountId,
    pub approver_endpoint_id: IrohEndpointId,
    pub approver_device_id: DeviceId,
    pub approver_device_generation: u32,
    pub approver_manifest_id: ManifestId,
    pub approver_encryption_public_key: X25519PublicKey,
    pub approver_route: Option<DeviceRouteEnvelope>,
    pub approver_nonce: PairingNonce,
    pub manifest_authority: ManifestAuthorityCarrier,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingPreAuthorizationTranscript {
    pub version: WireVersion,
    pub offer: PairingSessionOffer,
    pub challenge: PairingApproverChallenge,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingConfirmation {
    pub version: WireVersion,
    pub role: PairingConfirmationRole,
    pub encapsulation: HpkeEncapsulation,
    pub ciphertext: PairingConfirmationCiphertext,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingCompletion {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub initiator_confirmation_digest: PairingConfirmationDigest,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingAuthorizationProposal {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub requested_account_id: AccountId,
    pub initiator_device_id: DeviceId,
    pub proposed_device_generation: u32,
    pub signing_public_key: Ed25519PublicKey,
    pub encryption_public_key: X25519PublicKey,
    pub transcript_digest: PairingTranscriptDigest,
    pub stable_device_proof: PairingStableDeviceProof,
    pub initial_route: Option<DeviceRouteEnvelope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingStableDeviceProofUnsigned {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub requested_account_id: AccountId,
    pub transcript_digest: PairingTranscriptDigest,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub signing_public_key: Ed25519PublicKey,
    pub encryption_public_key: X25519PublicKey,
    pub iroh_endpoint_id: IrohEndpointId,
    pub ext: crate::codec::OpaqueExtensions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingStableDeviceProof {
    pub version: WireVersion,
    pub unsigned: PairingStableDeviceProofUnsigned,
    pub device_signature: crate::wire::Ed25519Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingAuthorizationRequest {
    pub version: WireVersion,
    pub session_id: PairingSessionId,
    pub expires_at_ms: u64,
    pub transcript_digest: PairingTranscriptDigest,
    pub ext: crate::codec::OpaqueExtensions,
}

impl std::fmt::Debug for PairingSessionOffer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingSessionOffer")
            .field("mode", &self.mode)
            .field("direct_address_count", &self.direct_addresses.len())
            .field("relay_url_count", &self.relay_urls.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingQrPayload {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingQrPayload")
            .field("mode", &self.offer.mode)
            .field("session_secret", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingApproverChallenge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingApproverChallenge")
            .field("mode", &self.mode)
            .field(
                "manifest_authority_pages_required",
                &self.manifest_authority.requires_pages(),
            )
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingPreAuthorizationTranscript {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingPreAuthorizationTranscript")
            .field("mode", &self.offer.mode)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PairingConfirmation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingConfirmation")
            .field("role", &self.role)
            .field("encapsulation", &"[REDACTED]")
            .field("ciphertext", &"[REDACTED]")
            .finish()
    }
}

impl PairingSessionOffer {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if self.mode != PairingMode::QR {
            return Err(PairingShapeError::UnsupportedMode);
        }
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if self.expires_at_ms == 0 {
            return Err(PairingShapeError::ZeroExpiry);
        }
        if all_zero(self.initiator_endpoint_id.as_bytes()) {
            return Err(PairingShapeError::ZeroEndpointId);
        }
        if all_zero(self.initiator_device_id.as_bytes()) {
            return Err(PairingShapeError::ZeroDeviceId);
        }
        if self.proposed_device_generation == 0 {
            return Err(PairingShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.signing_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroSigningKey);
        }
        if all_zero(self.encryption_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroEncryptionKey);
        }
        if all_zero(self.initiator_nonce.as_bytes()) {
            return Err(PairingShapeError::ZeroNonce);
        }
        validate_routes(&self.direct_addresses, &self.relay_urls)
    }
}

impl PairingQrPayload {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        self.offer.validate_shape()?;
        if all_zero(self.session_secret.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionSecret);
        }
        Ok(())
    }
}

impl PairingApproverChallenge {
    /// Validates optional route evidence for independent cache admission.
    pub fn validate_approver_route_shape(&self) -> Result<(), PairingShapeError> {
        if let Some(route) = &self.approver_route {
            route
                .validate_shape()
                .map_err(|_| PairingShapeError::InvalidApproverDeviceRouteEnvelope)?;
            if route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.approver_device_id
                || route.unsigned.device_generation != self.approver_device_generation
                || all_zero(route.device_signature.as_bytes())
            {
                return Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope);
            }
        }
        Ok(())
    }
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        self.validate_shape_without_authority()?;
        if let Some(proof_bytes) = &self.manifest_authority.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
                .map_err(|_| PairingShapeError::InvalidApproverManifestProof)?;
            self.validate_for_derived_manifest(
                &proof
                    .manifest
                    .decode()
                    .map_err(|_| PairingShapeError::InvalidApproverManifestProof)?,
            )?;
        }
        Ok(())
    }

    /// Caller must pass a manifest derived after complete authority-page assembly.
    /// This validates selectors and reuse only; it does not establish authority.
    pub fn validate_for_derived_manifest(
        &self,
        manifest: &DeviceManifest,
    ) -> Result<(), PairingShapeError> {
        self.validate_shape_without_authority()?;
        manifest
            .validate_integrity()
            .map_err(|_| PairingShapeError::ApproverManifestMismatch)?;
        if manifest.id_body.account_id != self.requested_account_id
            || manifest.manifest_id != self.approver_manifest_id
        {
            return Err(PairingShapeError::ApproverManifestMismatch);
        }
        let entry = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == self.approver_device_id
                    && entry.device_generation == self.approver_device_generation
            })
            .ok_or(PairingShapeError::ApproverDeviceNotActive)?;
        if entry.encryption_public_key != self.approver_encryption_public_key
            || entry.iroh_endpoint_id != self.approver_endpoint_id
        {
            return Err(PairingShapeError::ApproverDeviceBindingMismatch);
        }
        if self.approver_route.as_ref().is_some_and(|route| {
            route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.approver_device_id
                || route.unsigned.device_generation != self.approver_device_generation
                || route.validate_shape().is_err()
        }) {
            return Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope);
        }
        Ok(())
    }

    fn validate_shape_without_authority(&self) -> Result<(), PairingShapeError> {
        if self.mode != PairingMode::QR {
            return Err(PairingShapeError::UnsupportedMode);
        }
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if all_zero(self.requested_account_id.as_bytes()) {
            return Err(PairingShapeError::ZeroRequestedAccountId);
        }
        if all_zero(self.approver_endpoint_id.as_bytes()) {
            return Err(PairingShapeError::ZeroApproverEndpointId);
        }
        if all_zero(self.approver_device_id.as_bytes()) {
            return Err(PairingShapeError::ZeroApproverDeviceId);
        }
        if self.approver_device_generation == 0 {
            return Err(PairingShapeError::ZeroApproverDeviceGeneration);
        }
        if all_zero(self.approver_manifest_id.as_bytes()) {
            return Err(PairingShapeError::ZeroApproverManifestId);
        }
        if all_zero(self.approver_encryption_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroApproverEncryptionKey);
        }
        if all_zero(self.approver_nonce.as_bytes()) {
            return Err(PairingShapeError::ZeroApproverNonce);
        }
        self.manifest_authority
            .validate_shape()
            .map_err(|_| PairingShapeError::InvalidApproverManifestProof)?;
        let binding = &self.manifest_authority.binding.unsigned;
        if binding.commitment.account_id != self.requested_account_id
            || binding.commitment.target_manifest_id != self.approver_manifest_id
            || binding.signer_device_id != self.approver_device_id
            || binding.signer_device_generation != self.approver_device_generation
            || binding.subject
                != crate::manifest_authority::ManifestAuthoritySubject::Pairing(self.session_id)
        {
            return Err(PairingShapeError::ApproverManifestMismatch);
        }
        if self.approver_route.as_ref().is_some_and(|route| {
            route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.approver_device_id
                || route.unsigned.device_generation != self.approver_device_generation
                || route.validate_shape().is_err()
        }) {
            return Err(PairingShapeError::InvalidApproverDeviceRouteEnvelope);
        }
        Ok(())
    }
}

impl PairingPreAuthorizationTranscript {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        self.validate_shape_without_derived_manifest()?;
        if let Some(proof_bytes) = &self.challenge.manifest_authority.inline_manifest_proof {
            let proof = decode_canonical_body::<ManifestGovernanceProof>(proof_bytes.as_slice())
                .map_err(|_| PairingShapeError::InvalidApproverManifestProof)?;
            self.validate_for_derived_manifest(
                &proof
                    .manifest
                    .decode()
                    .map_err(|_| PairingShapeError::InvalidApproverManifestProof)?,
            )?;
        }
        Ok(())
    }

    fn validate_shape_without_derived_manifest(&self) -> Result<(), PairingShapeError> {
        if self.offer.mode != self.challenge.mode {
            return Err(PairingShapeError::TranscriptModeMismatch);
        }
        if self.offer.session_id != self.challenge.session_id {
            return Err(PairingShapeError::TranscriptSessionMismatch);
        }
        self.offer.validate_shape()?;
        self.challenge.validate_shape_without_authority()
    }

    /// Caller must pass a manifest derived after complete authority-page assembly.
    /// This validates pairing semantics; caller still verifies root authority separately.
    pub fn validate_for_derived_manifest(
        &self,
        manifest: &DeviceManifest,
    ) -> Result<(), PairingShapeError> {
        self.validate_shape_without_derived_manifest()?;
        self.challenge.validate_for_derived_manifest(manifest)?;
        if manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == self.offer.initiator_device_id
                    || entry.signing_public_key == self.offer.signing_public_key
                    || entry.encryption_public_key == self.offer.encryption_public_key
                    || entry.iroh_endpoint_id == self.offer.initiator_endpoint_id
            })
        {
            return Err(PairingShapeError::TranscriptActiveDeviceReuse);
        }
        Ok(())
    }
}

impl PairingConfirmation {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if all_zero(self.encapsulation.as_bytes()) {
            return Err(PairingShapeError::ZeroConfirmationEncapsulation);
        }
        if all_zero(self.ciphertext.as_bytes()) {
            return Err(PairingShapeError::ZeroConfirmationCiphertext);
        }
        Ok(())
    }
}

impl PairingCompletion {
    pub fn for_confirmation(
        session_id: PairingSessionId,
        confirmation: &PairingConfirmation,
    ) -> Result<Self, CanonicalWireError> {
        let canonical = crate::codec::encode_canonical_body(confirmation)?;
        Ok(Self {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id,
            initiator_confirmation_digest: PairingConfirmationDigest::from_bytes(
                blake3::derive_key("hub.pairing-confirmation-digest.v1", &canonical),
            ),
        })
    }

    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if all_zero(self.initiator_confirmation_digest.as_bytes()) {
            return Err(PairingShapeError::ZeroConfirmationDigest);
        }
        Ok(())
    }
}

pub fn derive_pairing_transcript_digest(
    transcript: &PairingPreAuthorizationTranscript,
) -> Result<PairingTranscriptDigest, CanonicalWireError> {
    let canonical = crate::codec::encode_canonical_body(transcript)?;
    Ok(PairingTranscriptDigest::from_bytes(blake3::derive_key(
        "hub.pairing-transcript-digest.v1",
        &canonical,
    )))
}

impl PairingAuthorizationRequest {
    pub fn for_transcript(
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<Self, CanonicalWireError> {
        Ok(Self {
            ext: Default::default(),
            version: WireVersion::new(),
            session_id: transcript.offer.session_id,
            expires_at_ms: transcript.offer.expires_at_ms,
            transcript_digest: derive_pairing_transcript_digest(transcript)?,
        })
    }

    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if self.expires_at_ms == 0 {
            return Err(PairingShapeError::ZeroExpiry);
        }
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(PairingShapeError::ZeroTranscriptDigest);
        }
        Ok(())
    }

    pub fn validate_for_transcript(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingShapeError> {
        self.validate_shape()?;
        transcript.validate_shape()?;
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingShapeError::AuthorizationTranscriptMismatch)?;
        if self.session_id != transcript.offer.session_id
            || self.expires_at_ms != transcript.offer.expires_at_ms
            || self.transcript_digest != digest
        {
            return Err(PairingShapeError::AuthorizationTranscriptMismatch);
        }
        Ok(())
    }
}

impl PairingAuthorizationProposal {
    /// Validates optional route evidence for independent cache admission.
    pub fn validate_initial_route_shape(&self) -> Result<(), PairingShapeError> {
        if let Some(route) = &self.initial_route {
            route
                .validate_shape()
                .map_err(|_| PairingShapeError::InvalidInitialRoute)?;
            if route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.initiator_device_id
                || route.unsigned.device_generation != self.proposed_device_generation
                || all_zero(route.device_signature.as_bytes())
            {
                return Err(PairingShapeError::InvalidInitialRoute);
            }
        }
        Ok(())
    }
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if all_zero(self.session_id.as_bytes()) {
            return Err(PairingShapeError::ZeroSessionId);
        }
        if all_zero(self.requested_account_id.as_bytes()) {
            return Err(PairingShapeError::ZeroRequestedAccountId);
        }
        if all_zero(self.initiator_device_id.as_bytes()) {
            return Err(PairingShapeError::ZeroDeviceId);
        }
        if self.proposed_device_generation == 0 {
            return Err(PairingShapeError::ZeroDeviceGeneration);
        }
        if all_zero(self.signing_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroSigningKey);
        }
        if all_zero(self.encryption_public_key.as_bytes()) {
            return Err(PairingShapeError::ZeroEncryptionKey);
        }
        if all_zero(self.transcript_digest.as_bytes()) {
            return Err(PairingShapeError::ZeroTranscriptDigest);
        }
        self.stable_device_proof.validate_shape()?;
        let proof = &self.stable_device_proof.unsigned;
        if proof.device_id != self.initiator_device_id
            || proof.device_generation != self.proposed_device_generation
            || proof.signing_public_key != self.signing_public_key
            || proof.encryption_public_key != self.encryption_public_key
            || proof.requested_account_id != self.requested_account_id
        {
            return Err(PairingShapeError::InvalidStableDeviceProof);
        }
        if self.initial_route.as_ref().is_some_and(|route| {
            route.unsigned.account_id != self.requested_account_id
                || route.unsigned.device_id != self.initiator_device_id
                || route.unsigned.device_generation != self.proposed_device_generation
                || route.validate_shape().is_err()
        }) {
            return Err(PairingShapeError::InvalidInitialRoute);
        }
        Ok(())
    }

    pub fn validate_for_transcript(
        &self,
        transcript: &PairingPreAuthorizationTranscript,
    ) -> Result<(), PairingShapeError> {
        self.validate_shape()?;
        transcript.validate_shape()?;
        let offer = &transcript.offer;
        let proof = &self.stable_device_proof.unsigned;
        let digest = derive_pairing_transcript_digest(transcript)
            .map_err(|_| PairingShapeError::AuthorizationTranscriptMismatch)?;
        if self.session_id != offer.session_id
            || self.requested_account_id != transcript.challenge.requested_account_id
            || self.initiator_device_id != offer.initiator_device_id
            || self.proposed_device_generation != offer.proposed_device_generation
            || self.signing_public_key != offer.signing_public_key
            || self.encryption_public_key != offer.encryption_public_key
            || self.transcript_digest != digest
            || proof.session_id != offer.session_id
            || proof.transcript_digest != digest
            || proof.iroh_endpoint_id != offer.initiator_endpoint_id
        {
            return Err(PairingShapeError::AuthorizationTranscriptMismatch);
        }
        Ok(())
    }
}

fn validate_routes(
    direct_addresses: &PairingDirectAddresses,
    relay_urls: &PairingRelayUrls,
) -> Result<(), PairingShapeError> {
    if direct_addresses.is_empty() && relay_urls.is_empty() {
        return Err(PairingShapeError::MissingRoute);
    }
    if direct_addresses.as_slice().iter().any(|value| {
        !value
            .as_str()
            .parse::<SocketAddr>()
            .is_ok_and(|parsed| parsed.to_string() == value.as_str())
    }) || !direct_addresses
        .as_slice()
        .windows(2)
        .all(|pair| pair[0].as_str() < pair[1].as_str())
    {
        return Err(PairingShapeError::InvalidDirectAddresses);
    }
    if relay_urls
        .as_slice()
        .iter()
        .any(|value| !canonical_relay_url(value.as_str()))
        || !relay_urls
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].as_str() < pair[1].as_str())
    {
        return Err(PairingShapeError::InvalidRelayUrls);
    }
    Ok(())
}

/// An `https` relay URL in canonical form. Test builds (`cfg(test)`, the `swarm-hooks`
/// feature) also take an `http` one on a loopback host, the swarm's own local relays;
/// production pairing codes stay `https` only.
fn canonical_relay_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|parsed| {
        (parsed.scheme() == "https" || loopback_http_allowed(&parsed))
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.path() == "/"
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.as_str() == value
    })
}

/// Whether `url` is an `http` relay on a loopback host, taken by test builds alone.
#[cfg(any(test, feature = "swarm-hooks"))]
fn loopback_http_allowed(url: &Url) -> bool {
    url.scheme() == "http"
        && match url.host() {
            Some(url::Host::Domain(name)) => name == "localhost",
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        }
}

#[cfg(not(any(test, feature = "swarm-hooks")))]
const fn loopback_http_allowed(_url: &Url) -> bool {
    false
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PairingShapeError {
    #[error("pairing mode is not enabled")]
    UnsupportedMode,
    #[error("pairing session id must not be zero")]
    ZeroSessionId,
    #[error("pairing expiry must be nonzero")]
    ZeroExpiry,
    #[error("pairing initiator EndpointId must not be zero")]
    ZeroEndpointId,
    #[error("pairing initiator device id must not be zero")]
    ZeroDeviceId,
    #[error("pairing device generation must be at least one")]
    ZeroDeviceGeneration,
    #[error("pairing signing key must not be zero")]
    ZeroSigningKey,
    #[error("pairing encryption key must not be zero")]
    ZeroEncryptionKey,
    #[error("pairing nonce must not be zero")]
    ZeroNonce,
    #[error("pairing session secret must not be zero")]
    ZeroSessionSecret,
    #[error("pairing requested account id must not be zero")]
    ZeroRequestedAccountId,
    #[error("pairing approver EndpointId must not be zero")]
    ZeroApproverEndpointId,
    #[error("pairing approver device id must not be zero")]
    ZeroApproverDeviceId,
    #[error("pairing approver device generation must be at least one")]
    ZeroApproverDeviceGeneration,
    #[error("pairing approver manifest id must not be zero")]
    ZeroApproverManifestId,
    #[error("pairing approver encryption key must not be zero")]
    ZeroApproverEncryptionKey,
    #[error("pairing approver nonce must not be zero")]
    ZeroApproverNonce,
    #[error("pairing approver manifest proof is invalid")]
    InvalidApproverManifestProof,
    #[error("pairing approver manifest does not match the challenge")]
    ApproverManifestMismatch,
    #[error("pairing approver device is not active in the manifest")]
    ApproverDeviceNotActive,
    #[error("pairing approver device binding does not match the challenge")]
    ApproverDeviceBindingMismatch,
    #[error("pairing approver route is invalid")]
    InvalidApproverDeviceRouteEnvelope,
    #[error("pairing transcript modes do not match")]
    TranscriptModeMismatch,
    #[error("pairing transcript session ids do not match")]
    TranscriptSessionMismatch,
    #[error("pairing initiator must not reuse an active device identity or key")]
    TranscriptActiveDeviceReuse,
    #[error("pairing confirmation HPKE encapsulation must not be zero")]
    ZeroConfirmationEncapsulation,
    #[error("pairing confirmation ciphertext must not be zero")]
    ZeroConfirmationCiphertext,
    #[error("pairing completion confirmation digest must not be zero")]
    ZeroConfirmationDigest,
    #[error("pairing transcript digest must not be zero")]
    ZeroTranscriptDigest,
    #[error("pairing stable-device possession proof is invalid")]
    InvalidStableDeviceProof,
    #[error("pairing authorization initial route is invalid")]
    InvalidInitialRoute,
    #[error("pairing authorization proposal does not match the transcript")]
    AuthorizationTranscriptMismatch,
    #[error("pairing offer must contain at least one route")]
    MissingRoute,
    #[error("pairing direct addresses must be nonempty, sorted, and unique")]
    InvalidDirectAddresses,
    #[error("pairing relay URLs must be nonempty, sorted, and unique")]
    InvalidRelayUrls,
}

impl private::Sealed for PairingSessionOffer {}

impl CanonicalBody for PairingSessionOffer {
    const BODY_NAME: &'static str = "pairing-session-offer-v1";
    const MAX_BODY_BYTES: usize = PAIRING_SESSION_OFFER_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing session offer"))
    }
}

impl private::Sealed for PairingQrPayload {}

impl CanonicalBody for PairingQrPayload {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "pairing-qr-payload-v1";
    const MAX_BODY_BYTES: usize = PAIRING_QR_PAYLOAD_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing QR payload"))
    }
}

impl private::Sealed for PairingApproverChallenge {}

impl CanonicalBody for PairingApproverChallenge {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        if let Some(nested_0) = &value.approver_route {
            crate::codec::validate_nested_body(nested_0)?;
        }
        crate::codec::validate_nested_body(&value.manifest_authority)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "pairing-approver-challenge-v1";
    const MAX_BODY_BYTES: usize = PAIRING_APPROVER_CHALLENGE_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing approver challenge"))
    }
}

impl private::Sealed for PairingPreAuthorizationTranscript {}

impl CanonicalBody for PairingPreAuthorizationTranscript {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.challenge)?;
        Ok(())
    }

    const BODY_NAME: &'static str = "pairing-pre-authorization-transcript-v1";
    const MAX_BODY_BYTES: usize = PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing pre-authorization transcript"))
    }
}

impl private::Sealed for PairingConfirmation {}

impl CanonicalBody for PairingConfirmation {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "pairing-confirmation-v1";
    const MAX_BODY_BYTES: usize = PAIRING_CONFIRMATION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing confirmation"))
    }
}

impl private::Sealed for PairingCompletion {}

impl CanonicalBody for PairingCompletion {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "pairing-completion-v1";
    const MAX_BODY_BYTES: usize = PAIRING_COMPLETION_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing completion"))
    }
}

impl private::Sealed for PairingAuthorizationProposal {}

impl CanonicalBody for PairingAuthorizationProposal {
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        (&value.stable_device_proof).validate_nested_regions()?;
        if let Some(nested_0) = &value.initial_route {
            crate::codec::validate_nested_body(nested_0)?;
        }
        Ok(())
    }

    const BODY_NAME: &'static str = "pairing-authorization-proposal-v1";
    const MAX_BODY_BYTES: usize = PAIRING_AUTHORIZATION_PROPOSAL_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing authorization proposal"))
    }
}

impl PairingStableDeviceProofUnsigned {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        if all_zero(self.session_id.as_bytes())
            || all_zero(self.requested_account_id.as_bytes())
            || all_zero(self.transcript_digest.as_bytes())
            || all_zero(self.device_id.as_bytes())
            || self.device_generation == 0
            || all_zero(self.signing_public_key.as_bytes())
            || all_zero(self.encryption_public_key.as_bytes())
            || all_zero(self.iroh_endpoint_id.as_bytes())
        {
            return Err(PairingShapeError::InvalidStableDeviceProof);
        }
        Ok(())
    }
}
impl PairingStableDeviceProof {
    pub fn validate_shape(&self) -> Result<(), PairingShapeError> {
        self.unsigned.validate_shape()?;
        if self.version != self.unsigned.version || all_zero(self.device_signature.as_bytes()) {
            return Err(PairingShapeError::InvalidStableDeviceProof);
        }
        Ok(())
    }
}
impl private::Sealed for PairingStableDeviceProofUnsigned {}
impl CanonicalBody for PairingStableDeviceProofUnsigned {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "pairing-stable-device-proof-unsigned-v1";
    const MAX_BODY_BYTES: usize = PAIRING_AUTHORIZATION_PROPOSAL_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing stable-device proof"))
    }
}

impl private::Sealed for PairingAuthorizationRequest {}

impl CanonicalBody for PairingAuthorizationRequest {
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "pairing-authorization-request-v1";
    const MAX_BODY_BYTES: usize = PAIRING_AUTHORIZATION_REQUEST_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid pairing authorization request"))
    }
}

#[cfg(test)]
mod relay_url_tests {
    use super::canonical_relay_url;

    /// A test build's pairing code names an `https` relay, or an `http` one on loopback
    /// only; a production build takes `https` alone.
    #[test]
    fn a_pairing_relay_is_https_or_a_loopback_http_relay() {
        assert!(canonical_relay_url("https://eu-1.relay.yappers.io/"));
        assert!(canonical_relay_url("http://127.0.0.1:3340/"));
        assert!(canonical_relay_url("http://localhost:3340/"));
        assert!(canonical_relay_url("http://[::1]:3340/"));
        assert!(!canonical_relay_url("http://relay.example.org/"));
        assert!(!canonical_relay_url("http://192.168.1.2:3340/"));
        assert!(!canonical_relay_url("https://relay.example.org"));
    }
}

impl PairingStableDeviceProof {
    pub(crate) fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        let value = self;
        crate::codec::validate_nested_body(&value.unsigned)?;
        Ok(())
    }
}
