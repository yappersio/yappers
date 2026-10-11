//! Device-authenticated post-authorization pairing recovery.

use std::fmt;

use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::IrohEndpointId,
    pairing::{PairingAuthorizationProposal, PairingPreAuthorizationTranscript},
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapHash, derive_pairing_bootstrap_hash,
    },
    pairing_recovery::{
        PAIRING_RECOVERY_EXPORTER_DIGEST_DOMAIN,
        PAIRING_RECOVERY_EXPORTER_LABEL as CORE_PAIRING_RECOVERY_EXPORTER_LABEL,
        PAIRING_RECOVERY_HPKE_AAD_DOMAIN, PAIRING_RECOVERY_HPKE_INFO_DOMAIN,
        PairingRecoveryBootstrap, PairingRecoveryBootstrapEnvelopeMetadata,
        PairingRecoveryBootstrapUnsigned, PairingRecoveryDeviceSelector,
        PairingRecoveryExporterDigest, PairingRecoveryInstalled, PairingRecoveryInstalledUnsigned,
        PairingRecoveryNonce, PairingRecoveryProposalHash, PairingRecoveryRequest,
        PairingRecoveryRequestUnsigned, derive_pairing_recovery_proposal_hash,
    },
    wire::{
        Ed25519PublicKey, HpkeEncapsulation, PairingRecoveryPurpose, PairingRecoveryRole,
        WireVersion,
    },
};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    CryptoError, DeviceEncryptionKey, DeviceKeyBundle, EntropySource,
    pairing::verify_pairing_authorization_proposal,
    provider::{
        open_pairing_recovery_payload, seal_pairing_recovery_payload, validate_hpke_public_key,
    },
    signing::{
        verify_device_route_signature, verify_pairing_recovery_bootstrap_signature,
        verify_pairing_recovery_installed_signature, verify_pairing_recovery_request_signature,
        verify_root_governance,
    },
};

const EXPORTER_CONTEXT_DOMAIN: &str = "hub.pairing-recovery-exporter-context.v1";

pub const PAIRING_RECOVERY_EXPORTER_LABEL: &[u8] = CORE_PAIRING_RECOVERY_EXPORTER_LABEL;

pub struct PairingRecoveryExporterSecret([u8; 32]);

impl PairingRecoveryExporterSecret {
    pub fn try_from_bytes(bytes: [u8; 32]) -> Result<Self, CryptoError> {
        if all_zero(&bytes) {
            return Err(CryptoError::PairingRecoveryFailed);
        }
        Ok(Self(bytes))
    }

    fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Drop for PairingRecoveryExporterSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for PairingRecoveryExporterSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PairingRecoveryExporterSecret([REDACTED])")
    }
}

#[derive(Clone)]
pub struct VerifiedPairingRecoveryRequest {
    request: PairingRecoveryRequest,
    proposal_hash: PairingRecoveryProposalHash,
}

/// Memory-only request state created before deriving the live TLS exporter.
pub struct PreparedPairingRecoveryRequest {
    activation: Option<hub_core::governance::GovernanceEnvelope>,
    transcript: PairingPreAuthorizationTranscript,
    authorization_proposal: PairingAuthorizationProposal,
    requester: PairingRecoveryDeviceSelector,
    source: PairingRecoveryDeviceSelector,
    requester_endpoint_id: IrohEndpointId,
    source_endpoint_id: IrohEndpointId,
    requester_nonce: PairingRecoveryNonce,
    proposal_hash: PairingRecoveryProposalHash,
}

impl PreparedPairingRecoveryRequest {
    pub fn with_activation(
        mut self,
        activation: Option<hub_core::governance::GovernanceEnvelope>,
    ) -> Self {
        self.activation = activation;
        self
    }
    /// Context passed to Iroh with [`PAIRING_RECOVERY_EXPORTER_LABEL`].
    #[must_use]
    pub fn exporter_context(&self) -> [u8; 32] {
        exporter_context(self.proposal_hash, self.requester_nonce)
    }

    #[must_use]
    pub const fn requester_endpoint_id(&self) -> IrohEndpointId {
        self.requester_endpoint_id
    }

    #[must_use]
    pub const fn source_endpoint_id(&self) -> IrohEndpointId {
        self.source_endpoint_id
    }

    fn unsigned(
        &self,
        exporter_digest: PairingRecoveryExporterDigest,
    ) -> PairingRecoveryRequestUnsigned {
        PairingRecoveryRequestUnsigned {
            activation: self.activation.clone(),
            version: WireVersion::new(),
            purpose: PairingRecoveryPurpose::POST_AUTHORIZATION,
            role: PairingRecoveryRole::REQUESTER,
            transcript: self.transcript.clone(),
            authorization_proposal: self.authorization_proposal.clone(),
            requester: self.requester,
            source: self.source,
            requester_endpoint_id: self.requester_endpoint_id,
            source_endpoint_id: self.source_endpoint_id,
            requester_nonce: self.requester_nonce,
            exporter_digest,
        }
    }
}

impl fmt::Debug for PreparedPairingRecoveryRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PreparedPairingRecoveryRequest([PREPARED])")
    }
}

impl VerifiedPairingRecoveryRequest {
    #[must_use]
    pub fn request(&self) -> &PairingRecoveryRequest {
        &self.request
    }
}

impl fmt::Debug for VerifiedPairingRecoveryRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("VerifiedPairingRecoveryRequest([VERIFIED])")
    }
}

pub struct OpenedPairingRecoveryBootstrap {
    bundle: PairingBootstrapBundle,
    metadata: PairingRecoveryBootstrapEnvelopeMetadata,
}

impl OpenedPairingRecoveryBootstrap {
    #[must_use]
    pub fn bundle(&self) -> &PairingBootstrapBundle {
        &self.bundle
    }

    #[must_use]
    pub fn metadata(&self) -> &PairingRecoveryBootstrapEnvelopeMetadata {
        &self.metadata
    }
}

impl fmt::Debug for OpenedPairingRecoveryBootstrap {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OpenedPairingRecoveryBootstrap([VERIFIED PLAINTEXT REDACTED])")
    }
}

fn exporter_context(
    proposal_hash: PairingRecoveryProposalHash,
    requester_nonce: PairingRecoveryNonce,
) -> [u8; 32] {
    let mut binding = [0_u8; 64];
    binding[..32].copy_from_slice(proposal_hash.as_bytes());
    binding[32..].copy_from_slice(requester_nonce.as_bytes());
    blake3::derive_key(EXPORTER_CONTEXT_DOMAIN, &binding)
}

/// Derives the server-side exporter context before verifying the exporter-bound request.
pub fn pairing_recovery_exporter_context(
    request: &PairingRecoveryRequest,
) -> Result<[u8; 32], CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let proposal_hash =
        derive_pairing_recovery_proposal_hash(&request.unsigned.authorization_proposal)
            .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    Ok(exporter_context(
        proposal_hash,
        request.unsigned.requester_nonce,
    ))
}

pub fn prepare_pairing_recovery_request(
    requester: &DeviceKeyBundle,
    transcript: &PairingPreAuthorizationTranscript,
    proposal: &PairingAuthorizationProposal,
    source: PairingRecoveryDeviceSelector,
    source_endpoint_id: IrohEndpointId,
    entropy: &mut impl EntropySource,
) -> Result<PreparedPairingRecoveryRequest, CryptoError> {
    verify_pairing_authorization_proposal(proposal, transcript)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    require_requester_key(requester, proposal)?;
    let requester_selector = PairingRecoveryDeviceSelector {
        account_id: proposal.requested_account_id,
        device_id: requester.device_id(),
        device_generation: requester.generation(),
    };
    let requester_nonce = fresh_nonce(entropy)?;
    let proposal_hash = derive_pairing_recovery_proposal_hash(proposal)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let prepared = PreparedPairingRecoveryRequest {
        activation: None,
        transcript: transcript.clone(),
        authorization_proposal: proposal.clone(),
        requester: requester_selector,
        source,
        requester_endpoint_id: proposal.stable_device_proof.unsigned.iroh_endpoint_id,
        source_endpoint_id,
        requester_nonce,
        proposal_hash,
    };
    prepared
        .unsigned(PairingRecoveryExporterDigest::from_bytes([1_u8; 32]))
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    Ok(prepared)
}

/// Finalizes and signs a prepared request after deriving its connection exporter.
pub fn create_pairing_recovery_request(
    requester: &DeviceKeyBundle,
    prepared: PreparedPairingRecoveryRequest,
    exporter: &PairingRecoveryExporterSecret,
) -> Result<PairingRecoveryRequest, CryptoError> {
    require_requester_key(requester, &prepared.authorization_proposal)?;
    let unsigned = prepared.unsigned(exporter_digest(
        exporter,
        prepared.proposal_hash,
        prepared.requester_nonce,
    ));
    requester
        .sign_pairing_recovery_request(unsigned)
        .map_err(|_| CryptoError::PairingRecoveryFailed)
}

pub fn verify_pairing_recovery_request(
    request: &PairingRecoveryRequest,
    expected_source: PairingRecoveryDeviceSelector,
    expected_source_endpoint_id: IrohEndpointId,
    exporter: &PairingRecoveryExporterSecret,
) -> Result<VerifiedPairingRecoveryRequest, CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let unsigned = &request.unsigned;
    if unsigned.source != expected_source
        || unsigned.source_endpoint_id != expected_source_endpoint_id
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    verify_pairing_authorization_proposal(&unsigned.authorization_proposal, &unsigned.transcript)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let proposal_hash = derive_pairing_recovery_proposal_hash(&unsigned.authorization_proposal)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    if unsigned.exporter_digest
        != exporter_digest(exporter, proposal_hash, unsigned.requester_nonce)
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    verify_pairing_recovery_request_signature(
        unsigned.authorization_proposal.signing_public_key,
        request,
    )
    .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    Ok(VerifiedPairingRecoveryRequest {
        request: request.clone(),
        proposal_hash,
    })
}

pub fn seal_pairing_recovery_bootstrap(
    source: &DeviceKeyBundle,
    request: &VerifiedPairingRecoveryRequest,
    bundle: &PairingBootstrapBundle,
    exporter: &PairingRecoveryExporterSecret,
    entropy: &mut impl EntropySource,
) -> Result<PairingRecoveryBootstrap, CryptoError> {
    verify_request_exporter(request, exporter)?;
    validate_recovery_bundle(bundle, &request.request, source.signing_key().public_key())?;
    require_source_key(source, &request.request.unsigned)?;
    let source_nonce = fresh_nonce(entropy)?;
    let bootstrap_hash =
        derive_pairing_bootstrap_hash(bundle).map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let plaintext = Zeroizing::new(
        encode_canonical_body(bundle).map_err(|_| CryptoError::PairingRecoveryFailed)?,
    );
    let info = hpke_info(&request.request)?;
    let request_ref = &request.request;
    let (encapsulation, ciphertext) = seal_pairing_recovery_payload(
        request_ref
            .unsigned
            .authorization_proposal
            .encryption_public_key,
        &info,
        &plaintext,
        entropy,
        |encapsulation| {
            let metadata = bootstrap_metadata(
                request,
                bundle.authorization_operation_id,
                bootstrap_hash,
                source_nonce,
                HpkeEncapsulation::from_bytes(*encapsulation),
            );
            hpke_aad(request_ref, &metadata)
        },
    )?;
    let metadata = bootstrap_metadata(
        request,
        bundle.authorization_operation_id,
        bootstrap_hash,
        source_nonce,
        HpkeEncapsulation::from_bytes(encapsulation),
    );
    let unsigned = PairingRecoveryBootstrapUnsigned {
        version: WireVersion::new(),
        metadata,
        ciphertext: BoundedBytes::new(ciphertext)
            .map_err(|_| CryptoError::PairingRecoveryFailed)?,
    };
    source
        .sign_pairing_recovery_bootstrap(unsigned)
        .map_err(|_| CryptoError::PairingRecoveryFailed)
}

/// Opens a bootstrap using a source key selected from the verified current manifest.
pub fn open_pairing_recovery_bootstrap(
    recipient: &DeviceEncryptionKey,
    request: &PairingRecoveryRequest,
    source_signing_public_key: Ed25519PublicKey,
    exporter: &PairingRecoveryExporterSecret,
    bootstrap: &PairingRecoveryBootstrap,
) -> Result<OpenedPairingRecoveryBootstrap, CryptoError> {
    let verified = verify_pairing_recovery_request(
        request,
        request.unsigned.source,
        request.unsigned.source_endpoint_id,
        exporter,
    )?;
    bootstrap
        .validate_for_request(request)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    if recipient.public_key()
        != request
            .unsigned
            .authorization_proposal
            .encryption_public_key
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    verify_pairing_recovery_bootstrap_signature(source_signing_public_key, bootstrap)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let info = hpke_info(request)?;
    let aad = hpke_aad(request, &bootstrap.unsigned.metadata)?;
    let plaintext = open_pairing_recovery_payload(
        recipient.recipient_secret(),
        &info,
        bootstrap.unsigned.metadata.encapsulation.as_bytes(),
        bootstrap.unsigned.ciphertext.as_slice(),
        &aad,
    )?;
    let bundle = decode_canonical_body::<PairingBootstrapBundle>(&plaintext)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    validate_recovery_bundle(&bundle, request, source_signing_public_key)?;
    let metadata = &bootstrap.unsigned.metadata;
    if metadata.proposal_hash != verified.proposal_hash
        || metadata.authorization_operation_id != bundle.authorization_operation_id
        || metadata.bootstrap_hash
            != derive_pairing_bootstrap_hash(&bundle)
                .map_err(|_| CryptoError::PairingRecoveryFailed)?
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    Ok(OpenedPairingRecoveryBootstrap {
        bundle,
        metadata: metadata.clone(),
    })
}

pub fn create_pairing_recovery_installed(
    requester: &DeviceKeyBundle,
    request: &PairingRecoveryRequest,
    opened: &OpenedPairingRecoveryBootstrap,
) -> Result<PairingRecoveryInstalled, CryptoError> {
    require_requester_key(requester, &request.unsigned.authorization_proposal)?;
    if opened.metadata.validate_for_request(request).is_err() {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    let metadata = &opened.metadata;
    let unsigned = PairingRecoveryInstalledUnsigned {
        activation: None,
        version: WireVersion::new(),
        purpose: PairingRecoveryPurpose::POST_AUTHORIZATION,
        role: PairingRecoveryRole::REQUESTER,
        transcript_digest: metadata.transcript_digest,
        proposal_hash: metadata.proposal_hash,
        requester: metadata.requester,
        source: metadata.source,
        requester_endpoint_id: metadata.requester_endpoint_id,
        source_endpoint_id: metadata.source_endpoint_id,
        requester_nonce: metadata.requester_nonce,
        source_nonce: metadata.source_nonce,
        exporter_digest: metadata.exporter_digest,
        authorization_operation_id: metadata.authorization_operation_id,
        bootstrap_hash: metadata.bootstrap_hash,
    };
    requester
        .sign_pairing_recovery_installed(unsigned)
        .map_err(|_| CryptoError::PairingRecoveryFailed)
}

/// Bind a previously durable self-activation to this authenticated recovery
/// acknowledgement, without exposing a general device-signing surface.
pub fn create_pairing_recovery_installed_with_activation(
    requester: &DeviceKeyBundle,
    request: &PairingRecoveryRequest,
    opened: &OpenedPairingRecoveryBootstrap,
    activation: Option<hub_core::governance::GovernanceEnvelope>,
) -> Result<PairingRecoveryInstalled, CryptoError> {
    if let Some(activation) = &activation {
        let hub_core::governance::GovernanceSigner::Device { signing_public_key } =
            activation.signer
        else {
            return Err(CryptoError::PairingRecoveryFailed);
        };
        if signing_public_key != requester.signing_key().public_key() {
            return Err(CryptoError::PairingRecoveryFailed);
        }
        crate::verify_governance_operation_crypto(
            request.unsigned.requester.account_id,
            activation,
        )?;
    }
    let mut installed = create_pairing_recovery_installed(requester, request, opened)?;
    installed.unsigned.activation = activation;
    requester.sign_pairing_recovery_installed(installed.unsigned)
}

pub fn verify_pairing_recovery_installed(
    request: &PairingRecoveryRequest,
    bootstrap: &PairingRecoveryBootstrap,
    installed: &PairingRecoveryInstalled,
) -> Result<(), CryptoError> {
    bootstrap
        .validate_for_request(request)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    installed
        .validate_for_bootstrap(bootstrap)
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    verify_pairing_recovery_installed_signature(
        request.unsigned.authorization_proposal.signing_public_key,
        installed,
    )
    .map_err(|_| CryptoError::PairingRecoveryFailed)
}

fn bootstrap_metadata(
    request: &VerifiedPairingRecoveryRequest,
    authorization_operation_id: hub_core::ids::GovernanceOpId,
    bootstrap_hash: PairingBootstrapHash,
    source_nonce: PairingRecoveryNonce,
    encapsulation: HpkeEncapsulation,
) -> PairingRecoveryBootstrapEnvelopeMetadata {
    let unsigned = &request.request.unsigned;
    PairingRecoveryBootstrapEnvelopeMetadata {
        version: WireVersion::new(),
        purpose: PairingRecoveryPurpose::POST_AUTHORIZATION,
        role: PairingRecoveryRole::SOURCE,
        transcript_digest: unsigned.authorization_proposal.transcript_digest,
        proposal_hash: request.proposal_hash,
        requester: unsigned.requester,
        source: unsigned.source,
        requester_endpoint_id: unsigned.requester_endpoint_id,
        source_endpoint_id: unsigned.source_endpoint_id,
        requester_nonce: unsigned.requester_nonce,
        source_nonce,
        exporter_digest: unsigned.exporter_digest,
        authorization_operation_id,
        bootstrap_hash,
        encapsulation,
    }
}

fn validate_recovery_bundle(
    bundle: &PairingBootstrapBundle,
    request: &PairingRecoveryRequest,
    source_signing_public_key: Ed25519PublicKey,
) -> Result<(), CryptoError> {
    bundle
        .validate_for_recovery(
            &request.unsigned.transcript,
            &request.unsigned.authorization_proposal,
            request.unsigned.source,
            request.unsigned.source_endpoint_id,
        )
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let proposal = &request.unsigned.authorization_proposal;
    verify_root_governance(
        proposal.requested_account_id,
        &bundle.authorization_operation,
    )
    .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    let source = active_device(bundle, request.unsigned.source)?;
    if source.signing_public_key != source_signing_public_key
        || source.iroh_endpoint_id != request.unsigned.source_endpoint_id
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    bundle
        .validate_source_route_shape()
        .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    if let Some(route) = &bundle.source_route {
        verify_device_route_signature(source_signing_public_key, route)
            .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    }
    for entry in bundle.manifest.id_body.active_devices.as_slice() {
        validate_hpke_public_key(entry.encryption_public_key)
            .map_err(|_| CryptoError::PairingRecoveryFailed)?;
    }
    Ok(())
}

fn active_device(
    bundle: &PairingBootstrapBundle,
    selector: PairingRecoveryDeviceSelector,
) -> Result<&hub_core::manifest::ActiveDeviceEntry, CryptoError> {
    bundle
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == selector.device_id
                && entry.device_generation == selector.device_generation
        })
        .ok_or(CryptoError::PairingRecoveryFailed)
}

fn require_requester_key(
    requester: &DeviceKeyBundle,
    proposal: &PairingAuthorizationProposal,
) -> Result<(), CryptoError> {
    if requester.device_id() != proposal.initiator_device_id
        || requester.generation() != proposal.proposed_device_generation
        || requester.signing_key().public_key() != proposal.signing_public_key
        || requester.encryption_key().public_key() != proposal.encryption_public_key
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    Ok(())
}

fn require_source_key(
    source: &DeviceKeyBundle,
    request: &PairingRecoveryRequestUnsigned,
) -> Result<(), CryptoError> {
    if source.device_id() != request.source.device_id
        || source.generation() != request.source.device_generation
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    Ok(())
}

fn verify_request_exporter(
    request: &VerifiedPairingRecoveryRequest,
    exporter: &PairingRecoveryExporterSecret,
) -> Result<(), CryptoError> {
    if request.request.unsigned.exporter_digest
        != exporter_digest(
            exporter,
            request.proposal_hash,
            request.request.unsigned.requester_nonce,
        )
    {
        return Err(CryptoError::PairingRecoveryFailed);
    }
    Ok(())
}

fn exporter_digest(
    exporter: &PairingRecoveryExporterSecret,
    proposal_hash: PairingRecoveryProposalHash,
    requester_nonce: PairingRecoveryNonce,
) -> PairingRecoveryExporterDigest {
    let mut binding = Zeroizing::new([0_u8; 96]);
    binding[..32].copy_from_slice(proposal_hash.as_bytes());
    binding[32..64].copy_from_slice(requester_nonce.as_bytes());
    binding[64..].copy_from_slice(exporter.as_bytes());
    PairingRecoveryExporterDigest::from_bytes(blake3::derive_key(
        PAIRING_RECOVERY_EXPORTER_DIGEST_DOMAIN,
        &binding[..],
    ))
}

fn hpke_info(request: &PairingRecoveryRequest) -> Result<Vec<u8>, CryptoError> {
    canonical_binding(
        PAIRING_RECOVERY_HPKE_INFO_DOMAIN,
        &[encode_canonical_body(request).map_err(|_| CryptoError::PairingRecoveryFailed)?],
    )
}

fn hpke_aad(
    request: &PairingRecoveryRequest,
    metadata: &PairingRecoveryBootstrapEnvelopeMetadata,
) -> Result<Vec<u8>, CryptoError> {
    canonical_binding(
        PAIRING_RECOVERY_HPKE_AAD_DOMAIN,
        &[
            encode_canonical_body(request).map_err(|_| CryptoError::PairingRecoveryFailed)?,
            encode_canonical_body(metadata).map_err(|_| CryptoError::PairingRecoveryFailed)?,
        ],
    )
}

fn canonical_binding(domain: &[u8], bodies: &[Vec<u8>]) -> Result<Vec<u8>, CryptoError> {
    let mut length = domain.len() + 2;
    for body in bodies {
        length = length
            .checked_add(4)
            .and_then(|value| value.checked_add(body.len()))
            .ok_or(CryptoError::PairingRecoveryFailed)?;
    }
    let mut output = Vec::with_capacity(length);
    output.extend_from_slice(domain);
    output.extend_from_slice(
        &u16::try_from(bodies.len())
            .map_err(|_| CryptoError::PairingRecoveryFailed)?
            .to_be_bytes(),
    );
    for body in bodies {
        output.extend_from_slice(
            &u32::try_from(body.len())
                .map_err(|_| CryptoError::PairingRecoveryFailed)?
                .to_be_bytes(),
        );
        output.extend_from_slice(body);
    }
    Ok(output)
}

fn fresh_nonce(entropy: &mut impl EntropySource) -> Result<PairingRecoveryNonce, CryptoError> {
    let mut bytes = [0_u8; 32];
    entropy.fill(&mut bytes)?;
    if all_zero(&bytes) {
        bytes.zeroize();
        return Err(CryptoError::PairingRecoveryFailed);
    }
    Ok(PairingRecoveryNonce::from_bytes(bytes))
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
