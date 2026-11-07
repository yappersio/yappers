#[path = "../../hub-core/tests/support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    governance::{
        DeviceRevokedWithLanesPayload, GovernanceEnvelope, GovernanceOpIdBody, GovernanceUnsigned,
        derive_governance_op_id,
    },
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, PeerGovernanceClosureId,
        PeerGovernancePageId,
    },
    peer_governance_exchange::{PeerGovernancePageUnsigned, PeerGovernanceRequestUnsigned},
    wire::{Ed25519Signature, GovernanceActionKind, PeerGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_peer_governance_page_signature, verify_peer_governance_request_signature,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn envelope(peer_account: AccountId) -> GovernanceEnvelope {
    let revoked = DeviceRevokedWithLanesPayload {
        ext: hub_core::governance::DeviceRevokedExt {
            revoked_at_ms: Some(1),
            ..Default::default()
        },
        version: WireVersion::new(),
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 1,
        frozen_seq: 0,
        frozen_head: None,
        relationship_lane_map_root: hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        room_lane_map_root: None,
    };
    let id_body = GovernanceOpIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: peer_account,
        parents: BoundedVec::new(Vec::new()).unwrap(),
        logical_height: 0,
        action_kind: GovernanceActionKind::REVOKE_WITH_LANES,
        action_schema_version: 1,
        action_payload: BoundedBytes::new(encode_canonical_body(&revoked).unwrap()).unwrap(),
    };
    GovernanceEnvelope {
        signer: hub_core::governance::GovernanceSigner::Root,
        unsigned: GovernanceUnsigned {
            version: WireVersion::new(),
            governance_op_id: derive_governance_op_id(&id_body).unwrap(),
            id_body,
        },
        signature: Ed25519Signature::from_bytes([4; 64]),
    }
}

fn request_unsigned(device: &DeviceKeyBundle) -> PeerGovernanceRequestUnsigned {
    PeerGovernanceRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        local_account: AccountId::from_bytes([1; 32]),
        peer_account: AccountId::from_bytes([2; 32]),
        target_manifest_id: ManifestId::from_bytes([5; 32]),
        target_governance_op_ids: BoundedVec::new(vec![GovernanceOpId::from_bytes([6; 32])])
            .unwrap(),
        requester_device_id: device.device_id(),
        requester_device_generation: device.generation(),
        requester_manifest_id: ManifestId::from_bytes([7; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([8; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([9; 32]),
        request_nonce: PeerGovernanceRequestNonce::from_bytes([10; 32]),
        limit: 16,
    }
}

#[test]
fn peer_governance_signatures_are_selector_bound_and_domain_separated() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let request = device
        .sign_peer_governance_request(request_unsigned(&device))
        .unwrap();
    verify_peer_governance_request_signature(device.signing_key().public_key(), &request).unwrap();

    let page = device
        .sign_peer_governance_page(PeerGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            local_account: request.unsigned.local_account,
            peer_account: request.unsigned.peer_account,
            target_manifest_id: request.unsigned.target_manifest_id,
            responder_device_id: device.device_id(),
            responder_device_generation: device.generation(),
            responder_manifest_id: ManifestId::from_bytes([11; 32]),
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: PeerGovernanceClosureId::from_bytes([12; 32]),
            page_index: 0,
            envelopes: BoundedVec::new(vec![envelope(request.unsigned.peer_account)]).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();
    verify_peer_governance_page_signature(device.signing_key().public_key(), &page).unwrap();

    let mut transplanted = page.clone();
    transplanted.responder_signature = request.requester_signature;
    assert_eq!(
        verify_peer_governance_page_signature(device.signing_key().public_key(), &transplanted),
        Err(CryptoError::InvalidSignature)
    );

    let mut tampered = page;
    tampered.page_id = PeerGovernancePageId::from_bytes([0; 32]);
    assert_eq!(
        verify_peer_governance_page_signature(device.signing_key().public_key(), &tampered),
        Err(CryptoError::InvalidProtocolBody)
    );
}

#[test]
fn peer_governance_signing_rejects_wrong_local_selector() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(30)).unwrap();
    let mut unsigned = request_unsigned(&device);
    unsigned.requester_device_id = DeviceId::from_bytes([99; 32]);
    assert_eq!(
        device.sign_peer_governance_request(unsigned),
        Err(CryptoError::SigningIdentityMismatch)
    );
}

#[test]
fn signed_peer_governance_request_has_canonical_shape() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
    let request = device
        .sign_peer_governance_request(request_unsigned(&device))
        .unwrap();
    assert!(encode_canonical_body(&request).is_ok());
}
