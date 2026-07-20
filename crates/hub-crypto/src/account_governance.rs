//! Cryptographic verification for same-account governance bootstrap pages.

use hub_core::{
    account_governance::{
        AccountGovernancePage, AccountGovernanceRequest, AssembledAccountGovernanceClosure,
        assemble_account_governance_pages,
    },
    codec::decode_canonical_body,
    governance::DeviceAuthorizedPayload,
    pairing_bootstrap::{
        PairingBootstrapBundle, PairingBootstrapHash, derive_pairing_bootstrap_hash,
    },
};

use crate::{
    CryptoError, OpenedPairingBootstrap, verify_account_governance_page_signature,
    verify_account_governance_request_signature, verify_governance_operation_crypto,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CryptographicallyVerifiedAccountGovernanceClosure(AssembledAccountGovernanceClosure);

impl CryptographicallyVerifiedAccountGovernanceClosure {
    #[must_use]
    pub fn assembled(&self) -> &AssembledAccountGovernanceClosure {
        &self.0
    }

    #[must_use]
    pub fn into_assembled(self) -> AssembledAccountGovernanceClosure {
        self.0
    }
}

pub fn verify_account_governance_pages(
    opened: &OpenedPairingBootstrap,
    request: &AccountGovernanceRequest,
    pages: &[AccountGovernancePage],
) -> Result<CryptographicallyVerifiedAccountGovernanceClosure, CryptoError> {
    verify_account_governance_pages_for_bootstrap(
        opened.bundle(),
        opened.bootstrap_hash(),
        request,
        pages,
    )
}

/// Verifies pages against an already cryptographically opened bootstrap bundle.
///
/// `bundle` and `bootstrap_hash` must come from same authenticated bootstrap
/// context, such as [`OpenedPairingBootstrap`] or a recovery bootstrap opener.
pub fn verify_account_governance_pages_for_bootstrap(
    bundle: &PairingBootstrapBundle,
    bootstrap_hash: PairingBootstrapHash,
    request: &AccountGovernanceRequest,
    pages: &[AccountGovernancePage],
) -> Result<CryptographicallyVerifiedAccountGovernanceClosure, CryptoError> {
    if derive_pairing_bootstrap_hash(bundle)
        .map_err(|_| CryptoError::CanonicalTranscriptFailed)?
        != bootstrap_hash
    {
        return Err(CryptoError::SelectorMismatch);
    }
    if request.unsigned.account_id != bundle.manifest.id_body.account_id
        || request.unsigned.target_manifest_id != bundle.manifest.manifest_id
        || request.unsigned.target_heads.as_slice() != bundle.catch_up.governance_heads.as_slice()
        || request.unsigned.bootstrap_hash != bootstrap_hash
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let authorized = decode_canonical_body::<DeviceAuthorizedPayload>(
        bundle
            .authorization_operation
            .unsigned
            .id_body
            .action_payload
            .as_slice(),
    )
    .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let requester = active_device(
        bundle,
        request.unsigned.requester_device_id,
        request.unsigned.requester_device_generation,
        request.unsigned.initiator_endpoint_id,
    )?;
    if requester.device_id != authorized.device_id
        || requester.device_generation != authorized.device_generation
    {
        return Err(CryptoError::SelectorMismatch);
    }
    verify_account_governance_request_signature(requester.signing_public_key, request)?;
    let assembled = assemble_account_governance_pages(request, pages)
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    let first = pages.first().ok_or(CryptoError::InvalidProtocolBody)?;
    let source = &bundle.source_transport_binding.unsigned;
    if first.unsigned.responder_manifest_id != bundle.manifest.manifest_id
        || first.unsigned.responder_device_id != source.device_id
        || first.unsigned.responder_device_generation != source.device_generation
        || first.unsigned.responder_endpoint_id != source.iroh_endpoint_id
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let responder = active_device(
        bundle,
        first.unsigned.responder_device_id,
        first.unsigned.responder_device_generation,
        first.unsigned.responder_endpoint_id,
    )?;
    for page in pages {
        verify_account_governance_page_signature(responder.signing_public_key, page)?;
    }
    for operation in &assembled.envelopes {
        verify_governance_operation_crypto(request.unsigned.account_id, operation)?;
    }
    Ok(CryptographicallyVerifiedAccountGovernanceClosure(assembled))
}

fn active_device(
    bundle: &PairingBootstrapBundle,
    device_id: hub_core::ids::DeviceId,
    generation: u32,
    endpoint_id: hub_core::ids::IrohEndpointId,
) -> Result<&hub_core::manifest::ActiveDeviceEntry, CryptoError> {
    bundle
        .manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device_id
                && entry.device_generation == generation
                && entry.transport_binding.unsigned.iroh_endpoint_id == endpoint_id
        })
        .ok_or(CryptoError::SelectorMismatch)
}
