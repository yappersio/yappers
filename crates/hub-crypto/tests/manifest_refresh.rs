use hub_core::{
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxInboxId, ManifestId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteHintMode, DeviceRouteUnsigned, DirectAddresses,
        RelayUrls,
    },
    manifest_refresh::{
        ManifestRefreshPageEnvelopes, ManifestRefreshPageUnsigned, ManifestRefreshRequestUnsigned,
        derive_manifest_refresh_page_id, derive_manifest_refresh_request_id,
    },
    wire::{FriendSubmissionSecret, ManifestRefreshRequestNonce, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_device_route_signature, verify_manifest_refresh_page_signature,
    verify_manifest_refresh_request_signature,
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
fn manifest_refresh_signatures_bind_request_and_page_domains() {
    let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let responder_account = root.account_id();
    let initiator_endpoint_id = IrohEndpointId::from_bytes([30; 32]);
    let responder_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
    let target_manifest_id = ManifestId::from_bytes([32; 32]);

    let request = requester
        .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            requester_account: AccountId::from_bytes([33; 32]),
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: ManifestId::from_bytes([34; 32]),
            initiator_endpoint_id,
            responder_account,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            responder_endpoint_id,
            request_nonce: ManifestRefreshRequestNonce::from_bytes([35; 32]),
            limit: 16,
        })
        .unwrap();
    verify_manifest_refresh_request_signature(requester.signing_key().public_key(), &request)
        .unwrap();
    let mut same_account_unsigned = request.unsigned.clone();
    same_account_unsigned.requester_account = responder_account;
    let same_account_request = requester
        .sign_manifest_refresh_request(same_account_unsigned)
        .unwrap();
    verify_manifest_refresh_request_signature(
        requester.signing_key().public_key(),
        &same_account_request,
    )
    .unwrap();

    let route = responder
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: responder_account,
            device_id: responder.device_id(),
            device_generation: responder.generation(),
            route_generation: 1,
            issued_at_ms: 100,
            expires_at_ms: 200,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    verify_device_route_signature(responder.signing_key().public_key(), &route).unwrap();
    let route_card = responder
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: responder_account,
            rotation_epoch: 0,
            signer_device_id: responder.device_id(),
            signer_device_generation: responder.generation(),
            signer_public_key: responder.signing_key().public_key(),
            iroh_endpoint_id: responder_endpoint_id,
            route: Some(route),
            manifest_id: target_manifest_id,
            manifest_generation: 2,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([36; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([37; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([38; 16]),
        })
        .unwrap();
    let envelope = root
        .revoke_device_with_lanes(
            DeviceId::from_bytes([39; 32]),
            1,
            0,
            None,
            hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
            None,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let heads = GovernanceRefs::new(vec![envelope.unsigned.governance_op_id]).unwrap();
    let page = responder
        .sign_manifest_refresh_page(ManifestRefreshPageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            requester_account: request.unsigned.requester_account,
            responder_account,
            target_manifest_id,
            target_governance_heads: heads,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            initiator_endpoint_id,
            responder_endpoint_id,
            closure_id: hub_core::ids::ManifestRefreshClosureId::from_bytes([40; 32]),
            page_index: 0,
            envelopes: ManifestRefreshPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
            route_card: Some(route_card),
        })
        .unwrap();
    verify_manifest_refresh_page_signature(responder.signing_key().public_key(), &page).unwrap();
    assert_eq!(
        request.requester_signature.as_bytes(),
        &[
            0x9f, 0x84, 0xb0, 0x7f, 0xec, 0x01, 0xd4, 0x1c, 0x73, 0x2b, 0x9f, 0x92, 0xb2, 0x9a,
            0x27, 0x67, 0xf3, 0xe2, 0x5a, 0xe7, 0x38, 0x18, 0x36, 0x2b, 0xd3, 0x8d, 0x1b, 0x11,
            0xd2, 0x19, 0xbd, 0xbc, 0x08, 0x73, 0xe8, 0xa5, 0xda, 0x00, 0x67, 0x6d, 0x69, 0x27,
            0xe1, 0x93, 0xb3, 0x35, 0xa4, 0xe9, 0x66, 0x67, 0x86, 0x1e, 0x63, 0x45, 0x3d, 0x49,
            0x24, 0xda, 0xc2, 0x9f, 0xca, 0xbd, 0x0a, 0x02,
        ]
    );
    assert_eq!(
        page.responder_signature.as_bytes(),
        &[
            0xe0, 0x88, 0xbb, 0x1f, 0x22, 0xe3, 0x6e, 0x6c, 0x2c, 0x6e, 0x3a, 0x75, 0xef, 0x2c,
            0xa9, 0xa6, 0xf6, 0xb0, 0x03, 0xf6, 0x96, 0x87, 0x88, 0xd2, 0xb6, 0xe8, 0x69, 0xf5,
            0x78, 0x84, 0xde, 0x3a, 0x9b, 0x25, 0xfb, 0xa6, 0xd0, 0x6d, 0x8c, 0xfb, 0xa6, 0xc5,
            0xf4, 0xd3, 0x3c, 0xc2, 0x8f, 0xee, 0x4c, 0x43, 0x52, 0xde, 0x69, 0xf7, 0x9b, 0x4c,
            0xc6, 0x6d, 0xee, 0x35, 0xf5, 0x96, 0x07, 0x08,
        ]
    );
    let mut wrong_page_selector = page.unsigned.clone();
    wrong_page_selector.responder_device_id = DeviceId::from_bytes([42; 32]);
    assert_eq!(
        responder.sign_manifest_refresh_page(wrong_page_selector),
        Err(CryptoError::SigningIdentityMismatch)
    );

    let mut request_tamper = request.clone();
    request_tamper.unsigned.requester_manifest_id = ManifestId::from_bytes([41; 32]);
    request_tamper.request_id =
        derive_manifest_refresh_request_id(&request_tamper.unsigned).unwrap();
    assert_eq!(
        verify_manifest_refresh_request_signature(
            requester.signing_key().public_key(),
            &request_tamper,
        ),
        Err(CryptoError::InvalidSignature)
    );

    let mut page_tamper = page;
    page_tamper.unsigned.page_index = 1;
    page_tamper.page_id = derive_manifest_refresh_page_id(&page_tamper.unsigned).unwrap();
    assert_eq!(
        verify_manifest_refresh_page_signature(responder.signing_key().public_key(), &page_tamper),
        Err(CryptoError::InvalidSignature)
    );
}

/// Emits the request and terminal-page signatures from the deterministic fixture.
#[test]
#[ignore]
fn emit_manifest_refresh_signature_vectors() {
    let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
    let responder = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let responder_account = root.account_id();
    let initiator_endpoint_id = IrohEndpointId::from_bytes([30; 32]);
    let responder_endpoint_id = IrohEndpointId::from_bytes([31; 32]);
    let target_manifest_id = ManifestId::from_bytes([32; 32]);
    let request = requester
        .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            requester_account: AccountId::from_bytes([33; 32]),
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: ManifestId::from_bytes([34; 32]),
            initiator_endpoint_id,
            responder_account,
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            responder_endpoint_id,
            request_nonce: ManifestRefreshRequestNonce::from_bytes([35; 32]),
            limit: 16,
        })
        .unwrap();
    let route = responder
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: responder_account,
            device_id: responder.device_id(),
            device_generation: responder.generation(),
            route_generation: 1,
            issued_at_ms: 100,
            expires_at_ms: 200,
            hint_mode: DeviceRouteHintMode::ENDPOINT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let route_card = responder
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: responder_account,
            rotation_epoch: 0,
            signer_device_id: responder.device_id(),
            signer_device_generation: responder.generation(),
            signer_public_key: responder.signing_key().public_key(),
            iroh_endpoint_id: responder_endpoint_id,
            route: Some(route),
            manifest_id: target_manifest_id,
            manifest_generation: 2,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: IrohEndpointId::from_bytes([36; 32]),
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([37; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([38; 16]),
        })
        .unwrap();
    let envelope = root
        .revoke_device_with_lanes(
            DeviceId::from_bytes([39; 32]),
            1,
            0,
            None,
            hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
            None,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let page = responder
        .sign_manifest_refresh_page(ManifestRefreshPageUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            requester_account: request.unsigned.requester_account,
            responder_account,
            target_manifest_id,
            target_governance_heads: GovernanceRefs::new(vec![envelope.unsigned.governance_op_id])
                .unwrap(),
            responder_device_id: responder.device_id(),
            responder_device_generation: responder.generation(),
            initiator_endpoint_id,
            responder_endpoint_id,
            closure_id: hub_core::ids::ManifestRefreshClosureId::from_bytes([40; 32]),
            page_index: 0,
            envelopes: ManifestRefreshPageEnvelopes::new(vec![envelope]).unwrap(),
            next_cursor: None,
            complete: true,
            route_card: Some(route_card),
        })
        .unwrap();
    let output = format!(
        "REQUEST_SIGNATURE={}\nPAGE_SIGNATURE={}",
        data_encoding::HEXLOWER.encode(request.requester_signature.as_bytes()),
        data_encoding::HEXLOWER.encode(page.responder_signature.as_bytes()),
    );
    if let Ok(path) = std::env::var("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, format!("{output}\n")).unwrap();
    } else {
        println!("{output}");
    }
}

#[test]
fn manifest_refresh_signing_rejects_wrong_local_selector() {
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(50)).unwrap();
    let unsigned = ManifestRefreshRequestUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        requester_account: AccountId::from_bytes([51; 32]),
        requester_device_id: DeviceId::from_bytes([52; 32]),
        requester_device_generation: device.generation(),
        requester_manifest_id: ManifestId::from_bytes([53; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([54; 32]),
        responder_account: AccountId::from_bytes([55; 32]),
        responder_device_id: DeviceId::from_bytes([56; 32]),
        responder_device_generation: 1,
        responder_endpoint_id: IrohEndpointId::from_bytes([57; 32]),
        request_nonce: ManifestRefreshRequestNonce::from_bytes([58; 32]),
        limit: 16,
    };
    assert_eq!(
        device.sign_manifest_refresh_request(unsigned),
        Err(CryptoError::SigningIdentityMismatch)
    );
}
