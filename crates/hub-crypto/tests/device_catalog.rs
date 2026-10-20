use hub_core::{
    bounded::BoundedVec,
    device_catalog::{
        CatalogIdBody, CatalogPageUnsigned, CatalogRequestUnsigned, derive_catalog_id,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    wire::{CatalogRequestNonce, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource, verify_catalog_page_signature,
    verify_catalog_request_signature,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn request_unsigned(device: &DeviceKeyBundle) -> CatalogRequestUnsigned {
    CatalogRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: device.device_id(),
        requester_device_generation: device.generation(),
        requester_manifest_id: ManifestId::from_bytes([2; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([3; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
        request_nonce: CatalogRequestNonce::from_bytes([5; 32]),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        limit: 16,
    }
}

#[test]
fn device_catalog_request_and_page_signatures_are_domain_separated() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let request = device
        .sign_catalog_request(request_unsigned(&device))
        .unwrap();
    verify_catalog_request_signature(device.signing_key().public_key(), &request).unwrap();

    let catalog = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: request.unsigned.account_id,
        entries: BoundedVec::new(Vec::new()).unwrap(),
        manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
        hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
    };
    let page = device
        .sign_catalog_page(CatalogPageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            account_id: request.unsigned.account_id,
            responder_device_id: device.device_id(),
            responder_device_generation: device.generation(),
            responder_manifest_id: ManifestId::from_bytes([6; 32]),
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            catalog_id: derive_catalog_id(&catalog).unwrap(),
            page_index: 0,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            manifests: BoundedVec::new(Vec::new()).unwrap(),
            hub_cards: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
            next_cursor: None,
            next_manifest_cursor: None,
            next_hub_card_cursor: None,
            complete: true,
        })
        .unwrap();
    verify_catalog_page_signature(device.signing_key().public_key(), &page).unwrap();

    let mut transplanted = page.clone();
    transplanted.responder_signature = request.device_signature;
    assert_eq!(
        verify_catalog_page_signature(device.signing_key().public_key(), &transplanted),
        Err(CryptoError::InvalidSignature)
    );
}

#[test]
fn catalog_signing_rejects_wrong_local_device_selector() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let mut unsigned = request_unsigned(&device);
    unsigned.requester_device_id = DeviceId::from_bytes([99; 32]);
    assert_eq!(
        device.sign_catalog_request(unsigned),
        Err(CryptoError::SigningIdentityMismatch)
    );
}
