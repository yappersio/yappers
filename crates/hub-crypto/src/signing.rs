//! Typed canonical signing and strict verification.

use hub_core::{
    codec::{CanonicalBodyV1, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    governance::{
        RootGovernanceEnvelopeV1, RootGovernanceUnsignedV1, SignedOpUnsignedV1, SignedOpV1,
    },
    ids::AccountId,
    manifest::{
        DeviceManifestCheckpointUnsignedV1, DeviceManifestCheckpointV1, TransportBindingUnsignedV1,
        TransportBindingV1,
    },
    packet::{PacketEnvelopeV1, PacketSignableV1},
    wire::{Ed25519PublicKeyV1, Ed25519SignatureV1, WireVersionV1},
};

use crate::{
    CryptoError,
    provider::{SigningSecret, verify_strict},
};

pub(crate) fn sign_root_governance(
    signing_key: &SigningSecret,
    unsigned: RootGovernanceUnsignedV1,
) -> Result<RootGovernanceEnvelopeV1, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::RootGovernance, &unsigned)?;
    Ok(RootGovernanceEnvelopeV1 {
        version: WireVersionV1::new(),
        unsigned,
        root_signature,
    })
}

pub fn verify_root_governance(
    account_id: AccountId,
    envelope: &RootGovernanceEnvelopeV1,
) -> Result<(), CryptoError> {
    if envelope.unsigned.id_body.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        Ed25519PublicKeyV1::from_bytes(account_id.into_bytes()),
        SignatureDomain::RootGovernance,
        &envelope.unsigned,
        envelope.root_signature,
    )
}

pub(crate) fn sign_manifest_checkpoint(
    signing_key: &SigningSecret,
    unsigned: DeviceManifestCheckpointUnsignedV1,
) -> Result<DeviceManifestCheckpointV1, CryptoError> {
    unsigned
        .validate_head_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let root_signature = sign_canonical(signing_key, SignatureDomain::DeviceManifest, &unsigned)?;
    Ok(DeviceManifestCheckpointV1 {
        version: WireVersionV1::new(),
        unsigned,
        root_signature,
    })
}

pub fn verify_manifest_checkpoint(
    account_id: AccountId,
    checkpoint: &DeviceManifestCheckpointV1,
) -> Result<(), CryptoError> {
    if checkpoint.unsigned.account_id != account_id {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    checkpoint
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        Ed25519PublicKeyV1::from_bytes(account_id.into_bytes()),
        SignatureDomain::DeviceManifest,
        &checkpoint.unsigned,
        checkpoint.root_signature,
    )
}

pub(crate) fn sign_device_operation(
    signing_key: &SigningSecret,
    unsigned: SignedOpUnsignedV1,
) -> Result<SignedOpV1, CryptoError> {
    unsigned
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::DeviceOperation, &unsigned)?;
    Ok(SignedOpV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_device_operation(
    signing_public_key: Ed25519PublicKeyV1,
    operation: &SignedOpV1,
) -> Result<(), CryptoError> {
    operation
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::DeviceOperation,
        &operation.unsigned,
        operation.device_signature,
    )
}

pub(crate) fn sign_transport_binding(
    signing_key: &SigningSecret,
    unsigned: TransportBindingUnsignedV1,
) -> Result<TransportBindingV1, CryptoError> {
    unsigned
        .validate_hint_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let device_signature =
        sign_canonical(signing_key, SignatureDomain::TransportBinding, &unsigned)?;
    Ok(TransportBindingV1 {
        version: WireVersionV1::new(),
        unsigned,
        device_signature,
    })
}

pub fn verify_transport_binding(
    signing_public_key: Ed25519PublicKeyV1,
    binding: &TransportBindingV1,
) -> Result<(), CryptoError> {
    binding
        .unsigned
        .validate_hint_order()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::TransportBinding,
        &binding.unsigned,
        binding.device_signature,
    )
}

pub(crate) fn sign_packet(
    signing_key: &SigningSecret,
    signable: &PacketSignableV1,
) -> Result<Ed25519SignatureV1, CryptoError> {
    signable
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    sign_canonical(signing_key, SignatureDomain::Packet, signable)
}

pub fn verify_packet_signature(
    signing_public_key: Ed25519PublicKeyV1,
    envelope: &PacketEnvelopeV1,
) -> Result<(), CryptoError> {
    envelope
        .validate_integrity()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    verify_canonical(
        signing_public_key,
        SignatureDomain::Packet,
        &envelope.packet_signable(),
        envelope.device_signature,
    )
}

fn sign_canonical<T: CanonicalBodyV1>(
    signing_key: &SigningSecret,
    domain: SignatureDomain,
    body: &T,
) -> Result<Ed25519SignatureV1, CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    Ok(signing_key.sign(&preimage))
}

fn verify_canonical<T: CanonicalBodyV1>(
    public_key: Ed25519PublicKeyV1,
    domain: SignatureDomain,
    body: &T,
    signature: Ed25519SignatureV1,
) -> Result<(), CryptoError> {
    let preimage = canonical_preimage(domain, body)?;
    verify_strict(public_key, &preimage, signature)
}

fn canonical_preimage<T: CanonicalBodyV1>(
    domain: SignatureDomain,
    body: &T,
) -> Result<Vec<u8>, CryptoError> {
    let canonical =
        encode_canonical_body(body).map_err(|_| CryptoError::CanonicalTranscriptFailed)?;
    signature_preimage(domain, &canonical).map_err(|_| CryptoError::CanonicalTranscriptFailed)
}
