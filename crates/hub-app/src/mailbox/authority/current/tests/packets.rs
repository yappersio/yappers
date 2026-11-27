//! Replacement preserves real frozen packets and their retired server authority records.
use super::scripted::Host;
use super::*;
use hub_core::{
    mailbox::{copy::Wake, ids::GrantId, ticket::StoreTicket},
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_store::mailbox::send_intent::{CompactSend, PacketSendOptions, SendKey};
pub(super) fn freeze_packet(
    app: &HubApp,
    node: &LocalDeviceNode,
    marker: u8,
) -> (hub_core::packet::PacketEnvelope, SendKey, Vec<StoreTicket>) {
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let before = locator(app).decode().unwrap();
    let device = node.shared_signing_device();
    let own = app.current_manifest_authority(account).unwrap();
    let peer = hub_store::mailbox::test_support::TestAccount::new(217);
    let packet = hub_crypto::encrypt_mailbox_packet(
        &device,
        own.manifest(),
        peer.manifest(),
        hub_crypto::PacketMetadata {
            delivery_id: hub_core::direct_message::dm_delivery_id(account, &[marker; 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: now,
            expires_at_ms: Some(now + 3_600_000),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &hub_core::direct_message::DirectMessage::encode_text(
            "unchanged frozen Inner",
            None,
            [marker; 16],
        )
        .unwrap(),
        &mut OsEntropy,
    )
    .unwrap();
    let compact = CompactSend::packet(
        &packet,
        PacketSendOptions {
            intent_seed: [218; 32],
            receipts_allowed: false,
        },
    )
    .unwrap();
    let row = app.store().mailbox().insert_compact_send(&compact).unwrap();
    let tickets = before
        .routes
        .as_slice()
        .iter()
        .map(|route| StoreTicket {
            store_id: route.decode().unwrap().store.decode().unwrap().store_id,
            grant_id: GrantId::from_bytes([219; 16]),
            grant_revision: 1,
            write_seed: [220; 32],
            outer_key: hub_crypto::mailbox::MailboxRecipientKey::from_ikm([223; 32].into())
                .public_key()
                .into_bytes(),
            epoch: 1,
            copy_key: [221; 32],
            retention_seconds: 3600,
            ext: Default::default(),
        })
        .collect::<Vec<_>>();
    app.store()
        .mailbox()
        .prepare_send(compact.key(), row.generation, &tickets)
        .unwrap();
    let pins = |store| {
        app.mailbox_catalog()
            .unwrap()
            .pin(store)
            .map(|pin| pin.service_key())
    };
    crate::mailbox::send::materialize::packet(app.store(), &device, &packet, pins, now, Wake::NONE)
        .unwrap();
    (packet, compact.key(), tickets)
}
#[tokio::test]
async fn replacement_preserves_frozen_inner_and_old_pinned_records_at_both_stores() {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let account = node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let before = locator(&app).decode().unwrap();
    let device = node.shared_signing_device();
    let own = app.current_manifest_authority(account).unwrap();
    let (packet, key, tickets) = freeze_packet(&app, &node, 217);
    let original = app
        .store()
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap()
        .inner
        .unwrap();
    let copies = tickets
        .iter()
        .map(|ticket| {
            hub_core::codec::encode_canonical_body(
                &app.store()
                    .mailbox()
                    .sealed_send_copy(key, ticket.store_id)
                    .unwrap(),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            now,
        )
        .unwrap();
    let extra = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let operation = root
        .root()
        .authorize_device(
            &extra,
            hub_core::ids::IrohEndpointId::from_bytes([222; 32]),
            hub_core::governance::GovernanceRefs::new(
                own.manifest().id_body.governance_heads.clone().into_inner(),
            )
            .unwrap(),
            1,
        )
        .unwrap();
    super::union::install(&app, account, operation);
    assert_eq!(turn(&app, &node).await.published, 2);
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    let resources = app.mailbox_resources.get(account).unwrap();
    let connections = AccountMailboxConnections::with_account_resources(
        account,
        app.shared_store(),
        Arc::clone(&device),
        app.mailbox_catalog().unwrap(),
        &resources,
        false,
    );
    let mut opportunity = resources.fetch.begin().unwrap();
    for (index, route) in before.routes.as_slice().iter().enumerate() {
        let route = route.decode().unwrap();
        let service = route.store.decode().unwrap().store_id;
        let anchor = hub_store::mailbox::restore::publication_job(
            account,
            device.device_id(),
            device.generation(),
            service,
            hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        );
        let retained = app
            .store()
            .mailbox()
            .publication_for_record(account, anchor, route.record_id)
            .unwrap()
            .unwrap();
        let connection = connections
            .connect_configured_slot(
                opportunity.deadline(),
                &mut opportunity,
                node.endpoint(),
                service,
                None,
                now,
                &mut OsEntropy,
            )
            .await
            .unwrap();
        let pinned = connection
            .owned_record(
                &mut opportunity,
                hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
                Some(route.record_id),
                0,
            )
            .await
            .unwrap();
        assert!(pinned.head == *retained.head());
        let head = pinned.head.decode().unwrap();
        let plaintext = hub_crypto::mailbox::open_authority_page(
            &before.seal_key,
            &hub_crypto::mailbox::RecordPageContext {
                store: service,
                record_id: &route.record_id,
                index: 0,
                count: head.page_count,
                plaintext_hash: &head.plaintext_hash,
            },
            pinned.page.as_slice(),
        )
        .unwrap();
        assert_eq!(*blake3::hash(&plaintext).as_bytes(), before.plaintext_hash);
        assert!(
            hub_core::codec::encode_canonical_body(
                &app.store()
                    .mailbox()
                    .sealed_send_copy(key, service)
                    .unwrap()
            )
            .unwrap()
                == copies[index]
        );
    }
    crate::mailbox::send::materialize::packet(
        app.store(),
        &device,
        &packet,
        |_| None,
        now + 1000,
        Wake::NONE,
    )
    .unwrap();
    assert!(
        app.store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .unwrap()
            == original
    );
    drop(opportunity);
    app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    host.shutdown().await;
}
