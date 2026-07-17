use hub_core::{
    bounded::BoundedVec,
    device_catalog::{
        CatalogIdBody, CatalogPage, CatalogPageUnsigned, CatalogRequest, CatalogRequestUnsigned,
        derive_catalog_id, derive_catalog_page_id, derive_catalog_request_id,
    },
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    wire::{CatalogRequestNonce, Ed25519Signature, WireVersion},
};
use hub_net::{
    AuthenticatedTransportPeer, DeviceCatalogClient, DeviceCatalogHandler, DeviceCatalogService,
    DeviceCatalogServiceError, EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder,
};
use iroh::SecretKey;

#[derive(Debug)]
struct OnePageService;

impl DeviceCatalogService for OnePageService {
    async fn handle(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        let catalog = CatalogIdBody {
            version: WireVersion::new(),
            account_id: request.unsigned.account_id,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        };
        let unsigned = CatalogPageUnsigned {
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            account_id: request.unsigned.account_id,
            responder_device_id: DeviceId::from_bytes([8; 32]),
            responder_device_generation: 1,
            responder_manifest_id: ManifestId::from_bytes([9; 32]),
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
        };
        Ok(vec![CatalogPage {
            version: WireVersion::new(),
            page_id: derive_catalog_page_id(&unsigned).unwrap(),
            unsigned,
            responder_signature: Ed25519Signature::from_bytes([10; 64]),
        }])
    }
}

#[tokio::test]
async fn catalog_client_reads_terminal_page_over_alpn() {
    let server_key = SecretKey::from_bytes(&[41; 32]);
    let client_key = SecretKey::from_bytes(&[42; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(OnePageService),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let unsigned = CatalogRequestUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([1; 32]),
        requester_device_id: DeviceId::from_bytes([2; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([3; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes(*client_key.public().as_bytes()),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([4; 32]),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        limit: 16,
    };
    let request = CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([5; 64]),
    };
    let pages = DeviceCatalogClient::new()
        .fetch(&client, router.endpoint().addr(), &request)
        .await
        .unwrap();
    assert_eq!(pages.len(), 1);
    assert!(pages[0].unsigned.complete);

    client.close().await;
    router.shutdown().await.unwrap();
}

#[tokio::test]
async fn catalog_handler_rejects_initiator_endpoint_mismatch() {
    let server_key = SecretKey::from_bytes(&[51; 32]);
    let client_key = SecretKey::from_bytes(&[52; 32]);
    let server = EndpointConfig::new(server_key.clone(), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(
            HubProtocol::DeviceCatalog,
            DeviceCatalogHandler::new(OnePageService),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(client_key, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let unsigned = CatalogRequestUnsigned {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([11; 32]),
        requester_device_id: DeviceId::from_bytes([12; 32]),
        requester_device_generation: 1,
        requester_manifest_id: ManifestId::from_bytes([13; 32]),
        initiator_endpoint_id: IrohEndpointId::from_bytes([99; 32]),
        responder_endpoint_id: IrohEndpointId::from_bytes(*server_key.public().as_bytes()),
        request_nonce: CatalogRequestNonce::from_bytes([14; 32]),
        peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
        limit: 16,
    };
    let request = CatalogRequest {
        version: WireVersion::new(),
        request_id: derive_catalog_request_id(&unsigned).unwrap(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([15; 64]),
    };

    assert!(
        DeviceCatalogClient::new()
            .fetch(&client, router.endpoint().addr(), &request)
            .await
            .is_err()
    );

    client.close().await;
    router.shutdown().await.unwrap();
}
