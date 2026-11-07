use hub_core::{
    account_governance::{
        AccountGovernanceClosureBody, AccountGovernanceEvidenceSetBody,
        AccountGovernancePageEnvelopes, AccountGovernancePageUnsigned,
        AccountGovernanceRequestUnsigned, AccountGovernanceTargetHeads,
        derive_account_governance_closure_id,
    },
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{DeviceId, IrohEndpointId, ManifestId},
    pairing_bootstrap::PairingBootstrapHash,
    wire::{AccountGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_account_governance_page_signature, verify_account_governance_request_signature,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn account_governance_request_and_page_signatures_are_domain_separated() {
    let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account = root.account_id();
    let manifest = ManifestId::from_bytes([31; 32]);
    let envelope = governance_envelope(&root);
    let heads =
        AccountGovernanceTargetHeads::new(vec![envelope.unsigned.governance_op_id]).unwrap();
    let request = requester
        .sign_account_governance_request(AccountGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            target_manifest_id: manifest,
            target_heads: heads.clone(),
            bootstrap_hash: PairingBootstrapHash::from_bytes([32; 32]),
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: manifest,
            initiator_endpoint_id: IrohEndpointId::from_bytes([33; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([34; 32]),
            request_nonce: AccountGovernanceRequestNonce::from_bytes([35; 32]),
            limit: 16,
        })
        .unwrap();
    verify_account_governance_request_signature(requester.signing_key().public_key(), &request)
        .unwrap();

    let evidence =
        AccountGovernanceEvidenceSetBody::from_envelopes(account, std::slice::from_ref(&envelope))
            .unwrap();
    let closure = AccountGovernanceClosureBody::from_evidence(
        account,
        manifest,
        heads.clone(),
        request.unsigned.bootstrap_hash,
        &evidence,
    )
    .unwrap();
    let page = responder
        .sign_account_governance_page(AccountGovernancePageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            account_id: account,
            target_manifest_id: manifest,
            target_heads: heads,
            bootstrap_hash: request.unsigned.bootstrap_hash,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            responder_manifest_id: manifest,
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id: derive_account_governance_closure_id(&closure).unwrap(),
            closure,
            page_index: 0,
            envelopes: AccountGovernancePageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
        })
        .unwrap();
    page.validate_for_request(&request).unwrap();
    verify_account_governance_page_signature(responder.signing_key().public_key(), &page).unwrap();
    let mut transplanted = page.clone();
    transplanted.responder_signature = request.requester_signature;
    assert_eq!(
        verify_account_governance_page_signature(
            requester.signing_key().public_key(),
            &transplanted,
        ),
        Err(CryptoError::InvalidSignature)
    );
}

#[test]
fn account_governance_signing_rejects_wrong_device_selectors() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
    let mut unsigned = request_unsigned(&device);
    unsigned.requester_device_id = DeviceId::from_bytes([99; 32]);
    assert_eq!(
        device.sign_account_governance_request(unsigned),
        Err(CryptoError::SigningIdentityMismatch)
    );
}

fn request_unsigned(device: &DeviceKeyBundle) -> AccountGovernanceRequestUnsigned {
    let manifest = ManifestId::from_bytes([50; 32]);
    AccountGovernanceRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: hub_core::ids::AccountId::from_bytes([51; 32]),
        target_manifest_id: manifest,
        target_heads: AccountGovernanceTargetHeads::new(vec![
            hub_core::ids::GovernanceOpId::from_bytes([52; 32]),
        ])
        .unwrap(),
        bootstrap_hash: PairingBootstrapHash::from_bytes([53; 32]),
        requester_device_id: device.device_id(),
        requester_device_generation: device.generation(),
        requester_manifest_id: manifest,
        initiator_endpoint_id: IrohEndpointId::from_bytes([54; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([55; 32]),
        request_nonce: AccountGovernanceRequestNonce::from_bytes([56; 32]),
        limit: 16,
    }
}

fn governance_envelope(root: &hub_crypto::RootSigningKey) -> GovernanceEnvelope {
    root.revoke_device_with_lanes(
        DeviceId::from_bytes([60; 32]),
        1,
        0,
        None,
        hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
        None,
        GovernanceRefs::new(Vec::new()).unwrap(),
        0,
        1,
    )
    .unwrap()
}
