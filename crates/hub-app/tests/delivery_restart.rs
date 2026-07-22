use hub_app::HubApp;
use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
        RelayUrls, TransportBindingUnsigned, derive_manifest_id,
    },
    receipt::ReceiptUnsigned,
    wire::{ContentType, PacketKind, PayloadClass, ReceiptStatus, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata, encrypt_packet_with_nonce,
    verify_receipt_for_manifest,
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
                    PacketMetadata {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms: 1_000,
                        expires_at_ms: None,
                        kind: PacketKind::GENERIC,
                        content_type: ContentType::new("application/octet-stream".to_owned())
                            .unwrap(),
                        schema_version: 1,
                        payload_class: PayloadClass::INLINE,
                    },
                    allocation.nonce,
                    b"repository-backed packet",
                    entropy,
                )
            },
        )
        .unwrap();
    let receipt = recipient
        .sign_receipt(ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: queued.envelope.delivery_id,
            delivery_revision: queued.envelope.delivery_revision,
            packet_id: queued.envelope.packet_id,
            sender_account,
            receiver_account: recipient_account,
            receiving_device: recipient.device_id(),
            receiving_device_generation: recipient.generation(),
            recipient_manifest_id: recipient_manifest.manifest_id,
            receipt_seq: 1,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 2_000,
        })
        .unwrap();

    let authority_guard = app
        .store()
        .peer_governance()
        .snapshot_with_guard(sender_account, recipient_account)
        .unwrap()
        .1;
    let verified = verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap();
    let status = app
        .store()
        .outbox()
        .apply_receipt(verified, &authority_guard, 4_000)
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

fn manifest(account_id: AccountId, device: &DeviceKeyBundle) -> DeviceManifest {
    let transport_binding = device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding,
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
