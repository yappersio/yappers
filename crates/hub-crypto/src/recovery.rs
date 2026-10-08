//! Same-account recovery capability proofs.

use hub_core::{
    codec::encode_canonical_body,
    recovery::{RecoveryClaimBody, RecoveryProbeBody},
    wire::{RecoveryCapability, RecoveryProof},
};

use crate::CryptoError;

const RECOVERY_PROOF_DOMAIN: &[u8] = b"hub.account-recovery-proof.v1";
const RECOVERY_PROBE_PROOF_DOMAIN: &[u8] = b"hub.account-recovery-probe-proof.v1";

pub(crate) fn recovery_read_signing_bytes(
    body: &hub_core::mailbox_recovery::RecoveryReadUnsigned,
) -> Result<Vec<u8>, CryptoError> {
    let bytes = encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut message = hub_core::mailbox_recovery::RECOVERY_READ_SIGNATURE_DOMAIN.to_vec();
    message.extend(bytes);
    Ok(message)
}

pub fn verify_recovery_read(
    request: &hub_core::mailbox_recovery::RecoveryReadRequest,
    authenticated_claimant: hub_core::ids::IrohEndpointId,
    service: hub_core::ids::IrohEndpointId,
) -> Result<(), CryptoError> {
    request
        .validate_shape()
        .map_err(|_| CryptoError::InvalidProtocolBody)?;
    if request.unsigned.claimant_endpoint_id != authenticated_claimant
        || request.unsigned.service_endpoint_id != service
    {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    crate::provider::verify_strict(
        hub_core::wire::Ed25519PublicKey::from_bytes(*request.unsigned.account_id.as_bytes()),
        &recovery_read_signing_bytes(&request.unsigned)?,
        request.root_signature,
    )
}

pub fn create_recovery_proof(
    capability: RecoveryCapability,
    body: &RecoveryClaimBody,
) -> Result<RecoveryProof, CryptoError> {
    let encoded = encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut input = Vec::with_capacity(RECOVERY_PROOF_DOMAIN.len() + encoded.len());
    input.extend_from_slice(RECOVERY_PROOF_DOMAIN);
    input.extend_from_slice(&encoded);
    Ok(RecoveryProof::from_bytes(
        *blake3::keyed_hash(capability.as_bytes(), &input).as_bytes(),
    ))
}

pub fn create_recovery_probe_proof(
    capability: RecoveryCapability,
    body: &RecoveryProbeBody,
) -> Result<RecoveryProof, CryptoError> {
    create_proof(capability, RECOVERY_PROBE_PROOF_DOMAIN, body)
}

pub fn verify_recovery_probe_proof(
    capability: RecoveryCapability,
    body: &RecoveryProbeBody,
    proof: RecoveryProof,
) -> Result<(), CryptoError> {
    verify_proof(create_recovery_probe_proof(capability, body)?, proof)
}

pub fn verify_recovery_proof(
    capability: RecoveryCapability,
    body: &RecoveryClaimBody,
    proof: RecoveryProof,
) -> Result<(), CryptoError> {
    verify_proof(create_recovery_proof(capability, body)?, proof)
}

fn create_proof(
    capability: RecoveryCapability,
    domain: &[u8],
    body: &impl hub_core::codec::CanonicalBody,
) -> Result<RecoveryProof, CryptoError> {
    let encoded = encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut input = Vec::with_capacity(domain.len() + encoded.len());
    input.extend_from_slice(domain);
    input.extend_from_slice(&encoded);
    Ok(RecoveryProof::from_bytes(
        *blake3::keyed_hash(capability.as_bytes(), &input).as_bytes(),
    ))
}

fn verify_proof(expected: RecoveryProof, proof: RecoveryProof) -> Result<(), CryptoError> {
    let difference = expected
        .as_bytes()
        .iter()
        .zip(proof.as_bytes())
        .fold(0_u8, |difference, (expected, actual)| {
            difference | (expected ^ actual)
        });
    if difference == 0 {
        Ok(())
    } else {
        Err(CryptoError::InvalidSignature)
    }
}

macro_rules! paging_proof {
    ($create:ident, $verify:ident, $ty:ty, $domain:literal) => {
        pub fn $create(
            capability: RecoveryCapability,
            body: &$ty,
        ) -> Result<RecoveryProof, CryptoError> {
            create_proof(capability, $domain, body)
        }
        pub fn $verify(
            capability: RecoveryCapability,
            body: &$ty,
            proof: RecoveryProof,
        ) -> Result<(), CryptoError> {
            verify_proof($create(capability, body)?, proof)
        }
    };
}
paging_proof!(
    create_recovery_claim_header_proof,
    verify_recovery_claim_header_proof,
    hub_core::recovery::RecoveryClaimHeaderBody,
    b"hub.account-recovery-claim-header.v2"
);
paging_proof!(
    create_recovery_claim_page_proof,
    verify_recovery_claim_page_proof,
    hub_core::recovery::RecoveryClaimPageBody,
    b"hub.account-recovery-claim-page.v2"
);
paging_proof!(
    create_recovery_ancestry_request_proof,
    verify_recovery_ancestry_request_proof,
    hub_core::recovery::RecoveryAncestryRequestBody,
    b"hub.account-recovery-ancestry-request.v2"
);
paging_proof!(
    create_recovery_ancestry_header_proof,
    verify_recovery_ancestry_header_proof,
    hub_core::recovery::RecoveryClaimHeaderBody,
    b"hub.account-recovery-ancestry-header.v2"
);
paging_proof!(
    create_recovery_ancestry_page_proof,
    verify_recovery_ancestry_page_proof,
    hub_core::recovery::RecoveryClaimPageBody,
    b"hub.account-recovery-ancestry-page.v2"
);

#[cfg(test)]
mod hosted_read_tests {
    use super::*;
    #[test]
    fn words_root_read_proof_is_bound_to_account_endpoints_nonce_and_request() {
        use hub_core::{
            ids::{IrohEndpointId, MailboxRequestId},
            mailbox_recovery::RecoveryReadUnsigned,
            wire::WireVersion,
        };
        let root=crate::AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap();
        let claimant = IrohEndpointId::from_bytes([2; 32]);
        let service = IrohEndpointId::from_bytes([3; 32]);
        let request = root
            .sign_recovery_read(RecoveryReadUnsigned {
                version: WireVersion::new(),
                request_id: MailboxRequestId::from_bytes([4; 16]),
                account_id: root.account_id(),
                service_endpoint_id: service,
                claimant_endpoint_id: claimant,
                nonce: [5; 32],
                expected: None,
                after: None,
                limit: 512,
                ext: Default::default(),
            })
            .unwrap();
        verify_recovery_read(&request, claimant, service).unwrap();
        for change in 0..5 {
            let mut altered = request.clone();
            match change {
                0 => altered.unsigned.nonce[0] ^= 1,
                1 => altered.unsigned.account_id = hub_core::ids::AccountId::from_bytes([99; 32]),
                2 => altered.unsigned.service_endpoint_id = claimant,
                3 => altered.unsigned.claimant_endpoint_id = service,
                _ => altered.unsigned.limit = 1,
            }
            assert!(verify_recovery_read(&altered, claimant, service).is_err());
        }
        assert!(verify_recovery_read(&request, service, service).is_err());
        assert!(verify_recovery_read(&request, claimant, claimant).is_err());
        // Claim fragments cannot be replayed as their separately fetched
        // ancestry, even though the bounded header layouts are shared.
        let capability = hub_core::wire::RecoveryCapability::from_bytes([12; 32]);
        let header = hub_core::recovery::RecoveryClaimHeaderBody {
            version: WireVersion::new(),
            kind: hub_core::recovery::RecoveryClaimKind::Request,
            account_id: root.account_id(),
            topic_id: hub_core::ids::RecoveryTopicId::from_bytes([13; 32]),
            device_id: hub_core::ids::DeviceId::from_bytes([14; 32]),
            device_generation: 1,
            endpoint_id: claimant,
            nonce: [5; 32],
            operation_count: 1,
            aggregate_bytes: 1,
            chain_digest: [15; 32],
        };
        let proof = create_recovery_claim_header_proof(capability, &header).unwrap();
        verify_recovery_claim_header_proof(capability, &header, proof).unwrap();
        assert!(verify_recovery_ancestry_header_proof(capability, &header, proof).is_err());
        let mut changed = header.clone();
        changed.nonce[0] ^= 1;
        assert!(verify_recovery_claim_header_proof(capability, &changed, proof).is_err());
        changed = header;
        changed.chain_digest[0] ^= 1;
        assert!(verify_recovery_claim_header_proof(capability, &changed, proof).is_err());
    }
}
