//! Request signatures establish authorship; complete governance separately grants authority.
use crate::CryptoError;
use hub_core::{
    codec::decode_canonical_body,
    hub_card::HubCard,
    ids::{AccountId, DeviceId},
    mailbox::request::RequestPlain,
    wire::Ed25519PublicKey,
};

/// Signature-checked author selector, not proof of current account membership.
pub struct RequestSigner {
    /// Claimed author device, checked against complete governance by the caller.
    pub device_id: DeviceId,
    /// Claimed device generation.
    pub device_generation: u32,
    /// Key that signed the exact request.
    pub signing_key: Ed25519PublicKey,
}

/// Checks the request signature and its exact author carrier before bounded authority work.
/// Direct cards still require root-verified complete governance before any consent effect.
pub fn verify_live_request_signature(
    request: &RequestPlain,
    recipient: AccountId,
) -> Result<RequestSigner, CryptoError> {
    crate::canonical::understood_body(request)?;
    if request.recipient != recipient
        || request.sender == recipient
        || request.ext.author_manifest_id.is_none()
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    if let Some(mailbox) = &request.ext.mailbox {
        let certificate = mailbox
            .certificate
            .decode()
            .map_err(crate::canonical::error)?;
        let verified = super::verify_request_author(request, recipient, &certificate)?;
        return Ok(RequestSigner {
            device_id: certificate.device_id,
            device_generation: certificate.device_generation,
            signing_key: verified.signing_key(),
        });
    }
    let bytes = request
        .ext
        .direct_card
        .as_ref()
        .ok_or(CryptoError::InvalidProtocolBody)?;
    let card =
        decode_canonical_body::<HubCard>(bytes.as_slice()).map_err(crate::canonical::error)?;
    crate::signing::verify_hub_card_signature(&card)?;
    if let Some(proof) = &card.unsigned.inline_manifest_proof {
        let proof =
            decode_canonical_body::<hub_core::manifest::ManifestGovernanceProof>(proof.as_slice())
                .map_err(crate::canonical::error)?;
        let manifest = proof.manifest.decode().map_err(crate::canonical::error)?;
        crate::verify_hub_card(&card, &manifest)?;
    }
    super::verify_persistent(
        card.unsigned.signer_public_key,
        super::PersistentDomain::Request,
        &[request.sender.as_bytes()],
        &request.unsigned_bytes().map_err(crate::canonical::error)?,
        request.signature,
    )?;
    Ok(RequestSigner {
        device_id: card.unsigned.signer_device_id,
        device_generation: card.unsigned.signer_device_generation,
        signing_key: card.unsigned.signer_public_key,
    })
}
