use hub_app::HubApp;
use hub_core::{
    governance::GovernanceRefsV1,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntryV1, ActiveDevicesV1, DeviceManifestV1, DirectAddressesV1,
        ManifestIdBodyV1, RelayUrlsV1, TransportBindingUnsignedV1, derive_manifest_id,
    },
    receipt::ReceiptUnsignedV1,
    wire::{ContentTypeV1, PacketKindV1, PayloadClassV1, ReceiptStatusV1, WireVersionV1},
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, PacketMetadataV1, encrypt_packet_with_nonce,
};
use hub_store::{OutboxState, SenderSelector};

struct CounterEntropy(u8);

impl EntropySource for CounterEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn repository_delivery_and_verified_receipt_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let sender_account = AccountId::from_bytes([1; 32]);
    let recipient_account = AccountId::from_bytes([2; 32]);
    let sender = DeviceKeyBundle::generate(1, &mut CounterEntropy(10)).unwrap();
    let recipient = DeviceKeyBundle::generate(1, &mut CounterEntropy(40)).unwrap();
    let sender_manifest = manifest(sender_account, &sender);
    let recipient_manifest = manifest(recipient_account, &recipient);
    let selector = SenderSelector {
        account_id: sender_account,
        device_id: sender.device_id(),
        device_generation: sender.generation(),
    };

    let app = HubApp::open(Some(temp.path())).unwrap();
    let queued = app
        .deliveries()
        .enqueue(
            selector,
            recipient_account,
            &mut CounterEntropy(80),
            |allocation, entropy| {
                encrypt_packet_with_nonce(
                    &sender,
                    &sender_manifest,
                    &recipient_manifest,
                    PacketMetadataV1 {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 1_000,
                        expires_at_ms: None,
                        kind: PacketKindV1::GENERIC,
                        content_type: ContentTypeV1::new("application/octet-stream".to_owned())
                            .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClassV1::INLINE,
                    },
                    allocation.nonce,
                    b"repository-backed packet",
                    entropy,
                )
            },
        )
        .unwrap();
    let receipt = recipient
        .sign_receipt(ReceiptUnsignedV1 {
            version: WireVersionV1::new(),
            delivery_id: queued.envelope.delivery_id,
            delivery_revision: queued.envelope.delivery_revision,
            packet_id: queued.envelope.packet_id,
            sender_account,
            receiver_account: recipient_account,
            receiving_device: recipient.device_id(),
            receiving_device_generation: recipient.generation(),
            recipient_manifest_id: recipient_manifest.manifest_id,
            receipt_seq: 1,
            status: ReceiptStatusV1::RECEIVED,
            received_at_ms: 2_000,
        })
        .unwrap();

    let status = app
        .deliveries()
        .apply_receipt(&receipt, &recipient_manifest, 4_000)
        .unwrap();
    assert_eq!(status.state, OutboxState::Delivered);
    drop(app);

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .outbox()
            .status(queued.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifestV1 {
    let transport_binding = device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
            addressing_generation: 1,
            direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
            relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let id_body = ManifestIdBodyV1 {
        version: WireVersionV1::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefsV1::new(Vec::new()).unwrap(),
        active_devices: ActiveDevicesV1::new(vec![ActiveDeviceEntryV1 {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding,
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
    };
    DeviceManifestV1 {
        version: WireVersionV1::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
