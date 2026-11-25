//! Same-account recovery capability proofs.

use hub_core::{
    codec::encode_canonical_body,
    recovery::RecoveryProbeBody,
    wire::{RecoveryCapability, RecoveryProof},
};

use crate::CryptoError;

const RECOVERY_PROBE_PROOF_DOMAIN: &[u8] = b"hub.account-recovery-probe-proof.v1";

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

fn create_proof(
    capability: RecoveryCapability,
    domain: &[u8],
    body: &impl hub_core::codec::CanonicalBody,
) -> Result<RecoveryProof, CryptoError> {
    if body
        .extensions()
        .and_then(|region| region.unknown_critical())
        .is_some()
    {
        return Err(CryptoError::InvalidProtocolBody);
    }
    let encoded = encode_canonical_body(body).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let mut input = Vec::with_capacity(domain.len() + encoded.len());
    input.extend_from_slice(domain);
    input.extend_from_slice(&encoded);
    Ok(RecoveryProof::from_bytes(
        *blake3::keyed_hash(capability.as_bytes(), &input).as_bytes(),
    ))
}

fn verify_proof(expected: RecoveryProof, proof: RecoveryProof) -> Result<(), CryptoError> {
    // `blake3::Hash` compares in constant time.
    if blake3::Hash::from_bytes(expected.into_bytes())
        == blake3::Hash::from_bytes(proof.into_bytes())
    {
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
    use crate::verify_friend_recovery_read;
    #[test]
    fn words_root_read_proof_is_bound_to_account_endpoints_nonce_and_request() {
        use hub_core::{
            friend_recovery::RecoveryReadUnsigned, ids::IrohEndpointId, wire::WireVersion,
        };
        let root=crate::AccountMnemonic::import("abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").unwrap().derive_root_signing_key().unwrap();
        let claimant = IrohEndpointId::from_bytes([2; 32]);
        let service = IrohEndpointId::from_bytes([3; 32]);
        let request = root
            .sign_friend_recovery_read(RecoveryReadUnsigned {
                version: WireVersion::new(),
                request_id: [4; 16],
                account_id: root.account_id(),
                service_endpoint_id: service,
                claimant_endpoint_id: claimant,
                nonce: [5; 32],
                expected: None,
                after: None,
                limit: 512,
                ext: hub_core::friend_recovery::RecoveryReadExt {
                    expires_at_ms: Some(
                        hub_core::time::unix_now_ms_saturating()
                            + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
                    ),
                    ..Default::default()
                },
            })
            .unwrap();
        verify_friend_recovery_read(
            &request,
            claimant,
            service,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
        for change in 0..8 {
            let mut altered = request.clone();
            match change {
                0 => altered.unsigned.nonce[0] ^= 1,
                1 => altered.unsigned.account_id = hub_core::ids::AccountId::from_bytes([99; 32]),
                2 => altered.unsigned.service_endpoint_id = claimant,
                3 => altered.unsigned.claimant_endpoint_id = service,
                4 => altered.unsigned.limit = 1,
                5 => altered.unsigned.request_id = [6; 16],
                6 => {
                    altered.unsigned.expected = Some(
                        hub_core::manifest_authority::ManifestAuthorityCommitment {
                            version: WireVersion::new(),
                            account_id: root.account_id(),
                            target_manifest_id: hub_core::ids::ManifestId::from_bytes([7; 32]),
                            target_manifest_generation: 1,
                            target_governance_heads: hub_core::governance::GovernanceRefs::new(
                                vec![hub_core::ids::GovernanceOpId::from_bytes([8; 32])],
                            )
                            .unwrap(),
                            evidence_set_hash:
                                hub_core::ids::ManifestAuthorityEvidenceSetHash::from_bytes([9; 32]),
                            operation_count: 1,
                            aggregate_closure_byte_count: 100,
                        },
                    )
                }
                _ => altered.unsigned.ext = postcard::from_bytes(&[3, 4, 1, 0xaa]).unwrap(),
            }
            assert!(
                verify_friend_recovery_read(
                    &altered,
                    claimant,
                    service,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .is_err()
            );
        }
        assert!(
            verify_friend_recovery_read(
                &request,
                service,
                service,
                hub_core::time::unix_now_ms_saturating(),
            )
            .is_err()
        );
        assert!(
            verify_friend_recovery_read(
                &request,
                claimant,
                claimant,
                hub_core::time::unix_now_ms_saturating(),
            )
            .is_err()
        );
        // Claim fragments cannot be replayed as their separately fetched
        // ancestry, even though the bounded header layouts are shared.
        let capability = hub_core::wire::RecoveryCapability::from_bytes([12; 32]);
        let mut header = hub_core::recovery::RecoveryClaimHeaderBody {
            ext: Default::default(),
            version: WireVersion::new(),
            kind: hub_core::recovery::RecoveryClaimKind::REQUEST,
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
        let proof = create_recovery_claim_header_proof(capability.clone(), &header).unwrap();
        verify_recovery_claim_header_proof(capability.clone(), &header, proof).unwrap();
        assert!(verify_recovery_ancestry_header_proof(capability.clone(), &header, proof).is_err());
        let mut changed = header.clone();
        changed.nonce[0] ^= 1;
        assert!(verify_recovery_claim_header_proof(capability.clone(), &changed, proof).is_err());
        changed = header.clone();
        changed.chain_digest[0] ^= 1;
        assert!(verify_recovery_claim_header_proof(capability.clone(), &changed, proof).is_err());
        let core = postcard::to_allocvec(&(
            header.version,
            header.kind,
            header.account_id,
            header.topic_id,
            header.device_id,
            header.device_generation,
            header.endpoint_id,
            header.nonce,
            header.operation_count,
            header.aggregate_bytes,
            header.chain_digest,
        ))
        .unwrap();
        let mut old_preimage = b"hub.account-recovery-claim-header.v2".to_vec();
        old_preimage.extend_from_slice(&core);
        assert_eq!(
            proof.as_bytes(),
            blake3::keyed_hash(capability.as_bytes(), &old_preimage).as_bytes()
        );
        let mut expected_frame = core;
        expected_frame.push(0); // The empty body region is nested before the proof.
        expected_frame.extend_from_slice(proof.as_bytes());
        let frame = hub_core::recovery::RecoveryClaimHeader {
            body: header.clone(),
            proof,
        };
        assert_eq!(encode_canonical_body(&frame).unwrap(), expected_frame);
        assert_eq!(
            hub_core::codec::decode_canonical_body::<hub_core::recovery::RecoveryClaimHeader>(
                &expected_frame
            )
            .unwrap(),
            frame
        );
        header.ext.authority_heads = Some(
            hub_core::recovery::RecoveryAuthorityHeads::new(vec![
                hub_core::ids::GovernanceOpId::from_bytes([2; 32]),
                hub_core::ids::GovernanceOpId::from_bytes([3; 32]),
            ])
            .unwrap(),
        );
        let bound = create_recovery_claim_header_proof(capability.clone(), &header).unwrap();
        verify_recovery_claim_header_proof(capability.clone(), &header, bound).unwrap();
        assert!(verify_recovery_claim_header_proof(capability.clone(), &header, proof).is_err());
        header.ext.authority_heads = Some(
            hub_core::recovery::RecoveryAuthorityHeads::new(vec![
                hub_core::ids::GovernanceOpId::from_bytes([4; 32]),
            ])
            .unwrap(),
        );
        assert!(verify_recovery_claim_header_proof(capability.clone(), &header, bound).is_err());
        header.ext.authority_heads = Some(
            hub_core::recovery::RecoveryAuthorityHeads::new(vec![
                hub_core::ids::GovernanceOpId::from_bytes([2; 32]),
                hub_core::ids::GovernanceOpId::from_bytes([2; 32]),
            ])
            .unwrap(),
        );
        assert!(create_recovery_claim_header_proof(capability.clone(), &header).is_err());
        // Field 2 is named; an unknown even field is still MAC-bound and
        // preserved at the full header-region cap, including both lengths.
        let entries = postcard::to_allocvec(&(4_u16, vec![0xa5_u8; 2_059])).unwrap();
        let region = postcard::to_allocvec(&entries).unwrap();
        assert_eq!(
            region.len(),
            hub_core::recovery::RECOVERY_HEADER_EXTENSION_BYTES
        );
        header.ext = postcard::from_bytes(&region).unwrap();
        let full = create_recovery_claim_header_proof(capability.clone(), &header).unwrap();
        verify_recovery_claim_header_proof(capability.clone(), &header, full).unwrap();
        assert!(verify_recovery_claim_header_proof(capability.clone(), &header, proof).is_err());
        let encoded = encode_canonical_body(&header).unwrap();
        let decoded = hub_core::codec::decode_canonical_body::<
            hub_core::recovery::RecoveryClaimHeaderBody,
        >(&encoded)
        .unwrap();
        assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
        let oversized = postcard::to_allocvec(&(4_u16, vec![0xa5_u8; 2_060])).unwrap();
        header.ext = postcard::from_bytes(&postcard::to_allocvec(&oversized).unwrap()).unwrap();
        assert!(create_recovery_claim_header_proof(capability.clone(), &header).is_err());
        header.ext = postcard::from_bytes(&[3, 3, 1, 1]).unwrap();
        assert!(matches!(
            create_recovery_claim_header_proof(capability.clone(), &header),
            Err(CryptoError::InvalidProtocolBody)
        ));
        assert!(
            hub_core::recovery::RecoveryAuthorityHeads::new(
                vec![hub_core::ids::GovernanceOpId::from_bytes([2; 32]); 65]
            )
            .is_err()
        );
    }
}
