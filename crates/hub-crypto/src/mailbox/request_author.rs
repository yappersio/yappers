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
#[derive(Clone, Copy)]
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
    // A request node is immutable signed data an account view re-reads on every reduction of
    // its pair; its signature checks once per process (cost per action never grows with the
    // pair's history). Only a success is kept, by a digest of the exact canonical bytes.
    let digest = hub_core::codec::encode_canonical_body(request)
        .ok()
        .map(|bytes| {
            let mut hasher = blake3::Hasher::new();
            hasher.update(recipient.as_bytes());
            hasher.update(&bytes);
            *hasher.finalize().as_bytes()
        });
    if let Some(digest) = digest
        && let Some(signer) = VERIFIED_REQUESTS
            .lock()
            .ok()
            .and_then(|held| held.get(&digest).copied())
    {
        return Ok(signer);
    }
    let signer = verify_live_request_signature_once(request, recipient)?;
    if let (Some(digest), Ok(mut held)) = (digest, VERIFIED_REQUESTS.lock()) {
        if held.len() >= VERIFIED_REQUESTS_HELD {
            held.clear();
        }
        held.insert(digest, signer);
    }
    Ok(signer)
}

static VERIFIED_REQUESTS: std::sync::Mutex<std::collections::BTreeMap<[u8; 32], RequestSigner>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
const VERIFIED_REQUESTS_HELD: usize = 1 << 14;

fn verify_live_request_signature_once(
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
        crate::check_hub_card(&card, &manifest)?;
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
