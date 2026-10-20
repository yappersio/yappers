#[path = "../../../crates/hub-app/tests/support/seeded_fresh_account.rs"]
mod seeded_fresh_account;
mod support;
use seeded_fresh_account::SeededFreshAccountFixture;

use hub_core::{
    control::MailboxCommand,
    ids::{IrohEndpointId, MailboxRequestId},
    mailbox::MailboxRecord,
    mailbox_recovery::RecoveryReadUnsigned,
    wire::{FriendSubmissionSecret, MailboxOperation, MailboxRecordRole, WireVersion},
};
use hub_crypto::AccountMnemonic;
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{
    EndpointConfig, EndpointMode, HubDialer, HubProtocol, MailboxClient, ProtocolLimits,
    read_wire_body, write_wire_body,
};
use std::time::Duration;
use support::ResolverFixture;

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

#[tokio::test]
async fn installed_word_restore_merges_a_concurrent_published_child_before_retrying_activation() {
    use hub_app::{
        AccountRestorePhase, AccountRestoreRuntime, DefaultMailboxRoute, HubApp,
        InitialVaultProtector,
    };
    use hub_crypto::{VaultPassword, VaultRecordKind};
    use std::sync::Arc;

    let service_dir = tempfile::tempdir().unwrap();
    let service = MailboxService::start(
        MailboxServiceConfig::load_or_create(Some(service_dir.path()), EndpointMode::LocalOnly)
            .unwrap(),
    )
    .await
    .unwrap();
    let address = service.endpoint_addr();
    let words = AccountMnemonic::import(WORDS).unwrap();
    let root = words.derive_root_signing_key().unwrap();
    let inbox = words.derive_recovery_material().unwrap().mailbox_inbox_id();
    let fixture = ResolverFixture::new(WORDS, 1, inbox);
    let secret = FriendSubmissionSecret::from_bytes([71; 16]);
    let old = fixture.validated_for_mailbox_addr(7, secret.clone(), &address);
    service.store().put_resolver(&old).unwrap();
    let route = DefaultMailboxRoute::from_endpoint_addr(address.clone()).unwrap();
    let password_text = "concurrent-word-restore";
    let first_dir = tempfile::tempdir().unwrap();
    let first = Arc::new(HubApp::open(Some(first_dir.path())).unwrap());
    let password = VaultPassword::new(password_text);
    first
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let pending = first.store().pending_restore_material().unwrap().unwrap();
    let device = first
        .store()
        .vault()
        .unlock_device_password(
            hub_store::VaultKey::new(root.account_id(), VaultRecordKind::Device),
            &password,
            1,
        )
        .unwrap();
    let endpoint = EndpointConfig::new(
        iroh::SecretKey::from_bytes(&device.iroh_endpoint_secret().to_bytes()),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let request = root
        .sign_recovery_read(RecoveryReadUnsigned {
            version: WireVersion::new(),
            request_id: MailboxRequestId::from_bytes([72; 16]),
            account_id: root.account_id(),
            service_endpoint_id: IrohEndpointId::from_bytes(*address.id.as_bytes()),
            claimant_endpoint_id: pending.status().endpoint_id,
            nonce: pending.nonce(),
            expected: None,
            after: None,
            limit: 512,
            ext: Default::default(),
        })
        .unwrap();
    let fetched = MailboxClient::new()
        .fetch_recovery_closure(&endpoint, address.clone(), &request)
        .await
        .unwrap();
    let verified = first
        .store()
        .prepare_account_restore_history(fetched.snapshot(), fetched.governance())
        .unwrap();
    let height = fetched
        .governance()
        .iter()
        .map(|op| op.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    let first_child = root
        .authorize_pending_device_payload(
            hub_core::governance::DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: device.device().device_id(),
                device_generation: device.device().generation(),
                signing_public_key: device.device().signing_key().public_key(),
                encryption_public_key: device.device().encryption_key().public_key(),
                iroh_endpoint_id: pending.status().endpoint_id,
                mailbox_inbox_id: inbox,
            },
            fetched
                .snapshot()
                .commitment
                .target_governance_heads
                .clone(),
            height,
        )
        .unwrap();
    let first_activation = device
        .device()
        .signing_key()
        .activate_device(
            hub_core::governance::DeviceActivatedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device().device_id(),
                device_generation: device.device().generation(),
                authorization_op_id: first_child.unsigned.governance_op_id,
                bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                    &first_child,
                    &fetched.snapshot().commitment,
                )
                .unwrap(),
            },
            hub_core::governance::GovernanceRefs::new(vec![first_child.unsigned.governance_op_id])
                .unwrap(),
            height.checked_add(1).unwrap(),
        )
        .unwrap();
    first
        .store()
        .finalize_account_restore(
            pending.status().attempt_generation,
            &verified,
            &first_child,
            &first_activation,
            device.opened_binding().unwrap(),
            1,
        )
        .unwrap();
    endpoint.close().await;
    drop(device);

    // Deterministic lost publish race: authorization and activation are durable locally,
    // while another real restoring device publishes under the same old heads.
    let second_dir = tempfile::tempdir().unwrap();
    let second = Arc::new(HubApp::open(Some(second_dir.path())).unwrap());
    let password = VaultPassword::new(password_text);
    second
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let second_runtime = AccountRestoreRuntime::start_with_password(
        Arc::clone(&second),
        EndpointMode::LocalOnly,
        &route,
        password,
        2,
    )
    .await
    .unwrap();
    let mut second_status = second_runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(120), async {
        while second_status.borrow().phase != AccountRestorePhase::Ready {
            second_status.changed().await.unwrap();
        }
    })
    .await
    .expect("the competing real restore publishes first");
    second_runtime.shutdown().await.unwrap();
    let competing = service
        .store()
        .current_resolver(root.account_id())
        .unwrap()
        .unwrap();
    let competing_heads = competing.manifest().id_body.governance_heads.clone();
    assert!(
        !competing_heads
            .as_slice()
            .contains(&first_child.unsigned.governance_op_id)
    );
    assert!(
        !competing_heads
            .as_slice()
            .contains(&first_activation.unsigned.governance_op_id)
    );

    let first_runtime = AccountRestoreRuntime::start_with_password(
        Arc::clone(&first),
        EndpointMode::LocalOnly,
        &route,
        VaultPassword::new(password_text),
        3,
    )
    .await
    .unwrap();
    let mut first_status = first_runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(120), async {
        while first_status.borrow().phase != AccountRestorePhase::Ready {
            first_status.changed().await.unwrap();
        }
    })
    .await
    .expect("resolver rejection must refresh and merge, not retry the stale child forever");
    first_runtime.shutdown().await.unwrap();
    let identity = first.store().local_identity().unwrap().unwrap();
    assert_eq!(
        identity.governance_op_id(),
        first_child.unsigned.governance_op_id,
        "the historical installed marker is not replaced"
    );
    let resolver = service
        .store()
        .current_resolver(root.account_id())
        .unwrap()
        .unwrap();
    assert!(resolver.manifest().id_body.generation > competing.manifest().id_body.generation);
    assert_eq!(
        resolver.card().unsigned.signer_device_id,
        identity.device_id()
    );
    assert_eq!(resolver.card().unsigned.mailbox_inbox_id, inbox);
    assert_eq!(resolver.card().unsigned.friend_submission_secret, secret);
    let frontier = first
        .store()
        .governance()
        .frontier(root.account_id())
        .unwrap();
    assert_eq!(frontier.len(), 1);
    let merged = first
        .store()
        .governance()
        .get(root.account_id(), frontier[0])
        .unwrap()
        .unwrap();
    let mut expected = competing_heads.into_inner();
    expected.push(first_activation.unsigned.governance_op_id);
    expected.sort();
    expected.dedup();
    assert_eq!(
        merged.unsigned.id_body.parents.as_slice(),
        expected.as_slice()
    );
    assert_eq!(
        first.account_restore_status().unwrap().unwrap().phase,
        AccountRestorePhase::Ready
    );
    assert!(first.store().pending_restore_material().unwrap().is_none());
    drop(first);
    let reopened = HubApp::open(Some(first_dir.path())).unwrap();
    assert_eq!(reopened.store().local_identity().unwrap(), Some(identity));
    service.shutdown().await.unwrap();
}

#[tokio::test]
async fn real_mailbox_recovers_retained_history_and_rejects_raw_wrong_root_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let config =
        MailboxServiceConfig::load_or_create(Some(dir.path()), EndpointMode::LocalOnly).unwrap();
    let service = MailboxService::start(config).await.unwrap();
    let address = service.endpoint_addr();
    let client_endpoint = EndpointConfig::new(
        iroh::SecretKey::from_bytes(&[91; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let root = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let inbox = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_recovery_material()
        .unwrap()
        .mailbox_inbox_id();
    let fixture =
        ResolverFixture::new(WORDS, 1, inbox).with_historical_and_active_devices(100, 1, 20, 140);
    let validated = fixture.validated(7, FriendSubmissionSecret::from_bytes([5; 16]));
    service.store().put_resolver(&validated).unwrap();
    let unsigned = RecoveryReadUnsigned {
        version: WireVersion::new(),
        request_id: MailboxRequestId::from_bytes([92; 16]),
        account_id: root.account_id(),
        service_endpoint_id: IrohEndpointId::from_bytes(*address.id.as_bytes()),
        claimant_endpoint_id: IrohEndpointId::from_bytes(*client_endpoint.id().as_bytes()),
        nonce: [93; 32],
        expected: None,
        after: None,
        limit: 17,
        ext: Default::default(),
    };
    let request = root.sign_recovery_read(unsigned.clone()).unwrap();
    let fetched = MailboxClient::new()
        .fetch_recovery_closure(&client_endpoint, address.clone(), &request)
        .await
        .unwrap();
    assert!(fetched.governance().len() >= 200);
    assert_eq!(fetched.snapshot().card, *validated.card());
    assert_eq!(fetched.snapshot().manifest, *validated.manifest());
    let baseline = service.store().current_resolver(root.account_id()).unwrap();
    let health = service.store().health_snapshot().unwrap();
    // Raw ALPN calls intentionally bypass MailboxClient's own proof checks.
    // The server must reject them before dispatcher/storage effects.
    for mutation in 0..4 {
        let mut body = unsigned.clone();
        if mutation == 2 {
            body.claimant_endpoint_id = IrohEndpointId::from_bytes([99; 32]);
        }
        if mutation == 3 {
            body.service_endpoint_id = IrohEndpointId::from_bytes([99; 32]);
        }
        let mut wrong = root.sign_recovery_read(body).unwrap();
        if mutation == 0 {
            let mut signature = *wrong.root_signature.as_bytes();
            signature[0] ^= 1;
            wrong.root_signature = hub_core::wire::Ed25519Signature::from_bytes(signature);
        }
        if mutation == 1 {
            wrong.unsigned.nonce[0] ^= 1;
        }
        let connection = HubDialer::new(HubProtocol::Mailbox)
            .connect(&client_endpoint, address.clone())
            .await
            .unwrap();
        let mut stream = connection.open_bi().await.unwrap();
        let record = MailboxRecord::from_selected(
            MailboxRecordRole::REQUEST,
            MailboxOperation::RECOVERY_READ,
            wrong.unsigned.request_id,
            &wrong,
        )
        .unwrap();
        let command = MailboxCommand::from_record(&record).unwrap();
        let limits = ProtocolLimits::for_protocol(HubProtocol::Mailbox);
        write_wire_body(stream.send_mut(), &command, limits.frame_write_timeout)
            .await
            .unwrap();
        stream.finish_request().unwrap();
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            read_wire_body::<MailboxCommand>(stream.recv_mut(), limits.frame_read_timeout),
        )
        .await
        .expect("server rejects bad root proof promptly");
        assert!(
            response.is_err(),
            "mutated proof or authenticated endpoint/service binding must be refused"
        );
        connection.close(0u8.into(), b"wrong-proof test complete");
        assert_eq!(
            service.store().current_resolver(root.account_id()).unwrap(),
            baseline
        );
        let after = service.store().health_snapshot().unwrap();
        assert_eq!(after.resolver_count, health.resolver_count);
        assert_eq!(after.resolver_bytes, health.resolver_bytes);
    }
    let absent_root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let absent = absent_root
        .sign_recovery_read(RecoveryReadUnsigned {
            account_id: absent_root.account_id(),
            ..unsigned
        })
        .unwrap();
    let absent_result = MailboxClient::new()
        .fetch_recovery_closure(&client_endpoint, address, &absent)
        .await;
    assert!(
        matches!(
            absent_result,
            Err(hub_net::RecoveryReadError::HistoryNotFound)
        ),
        "an authenticated absent root must report HistoryNotFound: {:?}",
        absent_result.as_ref().err()
    );
    service.shutdown().await.unwrap();
    client_endpoint.close().await;
}

#[tokio::test]
async fn no_sibling_word_restore_publishes_a_descendant_card_and_fetches_its_old_inbox() {
    use hub_app::{
        AccountRestorePhase, AccountRestoreRuntime, DefaultMailboxRoute, HubApp,
        InitialVaultProtector,
    };
    use hub_crypto::VaultPassword;
    use std::sync::Arc;
    let mailbox_dir = tempfile::tempdir().unwrap();
    let config =
        MailboxServiceConfig::load_or_create(Some(mailbox_dir.path()), EndpointMode::LocalOnly)
            .unwrap();
    let service = MailboxService::start(config).await.unwrap();
    let address = service.endpoint_addr();
    let mnemonic = AccountMnemonic::import(WORDS).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let inbox = mnemonic
        .derive_recovery_material()
        .unwrap()
        .mailbox_inbox_id();
    let fixture =
        ResolverFixture::new(WORDS, 1, inbox).with_historical_and_active_devices(100, 1, 20, 140);
    let secret = FriendSubmissionSecret::from_bytes([81; 16]);
    let old = fixture.validated_for_mailbox_addr(0, 7, secret.clone(), &address);
    service.store().put_resolver(&old).unwrap();
    let old_heads = old.manifest().id_body.governance_heads.clone();
    let sender = ResolverFixture::new(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
        82,
        hub_core::ids::MailboxInboxId::from_bytes([83; 32]),
    );
    let sender_endpoint = EndpointConfig::new(
        // ResolverFixture marker82 authorizes endpoint marker82+20.
        iroh::SecretKey::from_bytes(&[102; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let now_before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let metadata = hub_crypto::PacketMetadata {
        delivery_id: hub_core::ids::DeliveryId::from_bytes([85; 16]),
        delivery_revision: 0,
        packet_seq: 1,
        created_at_ms: now_before,
        expires_at_ms: None,
        kind: hub_core::wire::PacketKind::GENERIC,
        content_type: hub_core::wire::ContentType::new("application/octet-stream".to_owned())
            .unwrap(),
        schema_version: 1,
        payload_class: hub_core::wire::PayloadClass::INLINE,
    };
    let legacy_packet =
        fixture.packet_from(&sender, metadata, b"legacy old-device slot ciphertext", 86);
    submit_packet(
        &sender,
        &sender_endpoint,
        address.clone(),
        inbox,
        secret.clone(),
        &legacy_packet,
        87,
        now_before,
    )
    .await;
    let legacy_item = hub_core::mailbox::mailbox_packet_item_id(legacy_packet.packet_id);
    assert!(
        service
            .store()
            .queued_items(inbox, now_before)
            .unwrap()
            .iter()
            .any(|row| row.item_id == legacy_item)
    );
    let restore_dir = tempfile::tempdir().unwrap();
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    let password = VaultPassword::new("no-sibling-recovery-transport");
    restored
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    assert!(restored.store().local_identity().unwrap().is_none());
    assert!(
        restored
            .store()
            .governance()
            .frontier(root.account_id())
            .unwrap()
            .is_empty()
    );
    let route = DefaultMailboxRoute::from_endpoint_addr(address.clone()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let runtime = AccountRestoreRuntime::start_with_password(
        Arc::clone(&restored),
        EndpointMode::LocalOnly,
        &route,
        password,
        now,
    )
    .await
    .unwrap();
    let mut status = runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            if status.borrow().phase == AccountRestorePhase::Ready {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await
    .expect("real restore must publish its card and fetch its inbox before Ready");
    let ready = status.borrow().clone();
    runtime.shutdown().await.unwrap();
    let identity = restored.store().local_identity().unwrap().unwrap();
    assert_eq!(identity.account_id(), root.account_id());
    assert_eq!(identity.kind(), hub_store::LocalIdentityKind::Restored);
    let child = restored
        .store()
        .governance()
        .get(root.account_id(), identity.governance_op_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        child.unsigned.id_body.parents, old_heads,
        "new device authorizes under the existing history, never a new root"
    );
    let resolver = service
        .store()
        .current_resolver(root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        resolver.card().unsigned.signer_device_id,
        identity.device_id()
    );
    assert_eq!(resolver.card().unsigned.rotation_epoch, 7);
    assert_eq!(resolver.card().unsigned.friend_submission_secret, secret);
    assert_eq!(resolver.card().unsigned.mailbox_inbox_id, inbox);
    assert_eq!(ready.phase, AccountRestorePhase::Ready);
    assert!(
        restored
            .store()
            .pending_restore_material()
            .unwrap()
            .is_none()
    );
    // Missing old device slots never authorize deleting their account-inbox copy.
    assert!(
        service
            .store()
            .queued_items(inbox, now_before)
            .unwrap()
            .iter()
            .any(|row| row.item_id == legacy_item)
    );
    let now_after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let current = restored
        .current_manifest_authority(root.account_id())
        .unwrap();
    let current_packet = sender.packet_to_manifest(
        current.manifest(),
        hub_crypto::PacketMetadata {
            delivery_id: hub_core::ids::DeliveryId::from_bytes([88; 16]),
            delivery_revision: 0,
            packet_seq: 2,
            created_at_ms: now_after,
            expires_at_ms: None,
            kind: hub_core::wire::PacketKind::FRIEND_REQUEST,
            content_type: hub_core::wire::ContentType::new(
                hub_core::friend::FRIEND_REQUEST_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            schema_version: 1,
            payload_class: hub_core::wire::PayloadClass::INLINE,
        },
        &friend_request_payload(&sender, current.manifest().id_body.account_id, now_after),
        89,
    );
    submit_packet(
        &sender,
        &sender_endpoint,
        address.clone(),
        inbox,
        secret.clone(),
        &current_packet,
        90,
        now_after,
    )
    .await;
    let unlocked = restored
        .unlock_local_device_password(
            &VaultPassword::new("no-sibling-recovery-transport"),
            now_after,
        )
        .unwrap();
    let node = unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
    let inbox_usecase = hub_app::MailboxInbox::new_with_authority(
        Arc::clone(&restored),
        node.shared_signing_device(),
        current,
    )
    .unwrap();
    let report = inbox_usecase
        .poll(
            node.endpoint(),
            address.clone(),
            hub_app::MailboxPollRequestIds {
                fetch: MailboxRequestId::from_bytes([94; 16]),
                lease_ack: MailboxRequestId::from_bytes([95; 16]),
            },
            now_after,
            1,
        )
        .await
        .unwrap();
    assert!(report.fetched >= 1);
    assert_eq!(
        report.packets_admitted, 1,
        "the fresh device slot is admitted from the preserved inbox"
    );
    let projection = restored
        .store()
        .account_views()
        .load_current_checkpoint(root.account_id())
        .unwrap()
        .unwrap();
    assert!(
        projection
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == sender.account_id()
                && contact.state == hub_core::wire::ContactState::PENDING),
        "the new-slot packet creates the actual pending friend projection"
    );
    assert!(
        service
            .store()
            .queued_items(inbox, now_after)
            .unwrap()
            .iter()
            .any(|row| row.item_id == legacy_item)
    );
    node.endpoint().close().await;
    drop(inbox_usecase);
    drop(node);
    drop(restored);
    let reopened = HubApp::open(Some(restore_dir.path())).unwrap();
    assert_eq!(reopened.store().local_identity().unwrap(), Some(identity));
    assert_eq!(
        reopened.account_restore_status().unwrap().unwrap().phase,
        AccountRestorePhase::Ready
    );
    // Reproduce the old importer: an initialized password-protected store
    // already owns a competing genesis. Repair must be a real union child.
    let legacy_dir = tempfile::tempdir().unwrap();
    let legacy = Arc::new(HubApp::open(Some(legacy_dir.path())).unwrap());
    let legacy_password = VaultPassword::new("legacy-password-recovery-transport");
    let legacy_identity = legacy
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::Password(&legacy_password))
        .unwrap();
    assert_eq!(legacy_identity.kind(), hub_store::LocalIdentityKind::Root);
    let before = service
        .store()
        .current_resolver(root.account_id())
        .unwrap()
        .unwrap();
    let mut expected_parents = before
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    expected_parents.push(legacy_identity.governance_op_id());
    expected_parents.sort();
    expected_parents.dedup();
    let legacy_runtime = AccountRestoreRuntime::start_root_reconcile_with_password(
        Arc::clone(&legacy),
        EndpointMode::LocalOnly,
        &route,
        legacy_password,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
    )
    .await
    .unwrap();
    let mut legacy_status = legacy_runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(45),async {
        loop {
            if legacy_status.borrow().phase==AccountRestorePhase::Ready {break;}
            legacy_status.changed().await.unwrap();
        }
    }).await.expect("password legacy repair publishes its higher-generation union card and fetches the same inbox");
    legacy_runtime.shutdown().await.unwrap();
    let frontier = legacy
        .store()
        .governance()
        .frontier(root.account_id())
        .unwrap();
    assert_eq!(frontier.len(), 1);
    let repaired_child = legacy
        .store()
        .governance()
        .get(root.account_id(), frontier[0])
        .unwrap()
        .unwrap();
    assert_eq!(
        repaired_child.unsigned.id_body.parents.as_slice(),
        expected_parents.as_slice()
    );
    assert_ne!(
        repaired_child.unsigned.governance_op_id,
        legacy_identity.governance_op_id()
    );
    assert_eq!(
        legacy.store().local_identity().unwrap(),
        Some(legacy_identity),
        "the historical credential marker is retained"
    );
    assert!(legacy.store().pending_account_restore().unwrap().is_none());
    let accepted = service
        .store()
        .current_resolver(root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        accepted.card().unsigned.signer_device_id,
        legacy_identity.device_id()
    );
    assert!(accepted.manifest().id_body.generation > before.manifest().id_body.generation);
    assert_eq!(accepted.card().unsigned.rotation_epoch, 7);
    assert_eq!(accepted.card().unsigned.friend_submission_secret, secret);
    assert_eq!(accepted.card().unsigned.mailbox_inbox_id, inbox);
    assert!(
        service
            .store()
            .queued_items(inbox, now_after)
            .unwrap()
            .iter()
            .any(|row| row.item_id == legacy_item),
        "repair cannot ACK an old ciphertext without the old device slot"
    );
    drop(legacy);
    let legacy = HubApp::open(Some(legacy_dir.path())).unwrap();
    assert_eq!(
        legacy.store().local_identity().unwrap(),
        Some(legacy_identity)
    );
    assert_eq!(
        legacy
            .store()
            .governance()
            .frontier(root.account_id())
            .unwrap(),
        frontier
    );
    service.shutdown().await.unwrap();
    sender_endpoint.close().await;
}

async fn submit_packet(
    sender: &ResolverFixture,
    endpoint: &hub_net::IrohEndpoint,
    address: hub_net::IrohEndpointAddr,
    inbox: hub_core::ids::MailboxInboxId,
    secret: FriendSubmissionSecret,
    packet: &hub_core::packet::PacketEnvelope,
    marker: u8,
    now: u64,
) {
    let (authority, _evidence, plan) = sender.packet_submission_authority(packet);
    let request = hub_core::mailbox::MailboxSubmitRequest {
        version: WireVersion::new(),
        friend_submission_secret: secret,
        target_inbox_id: inbox,
        item_kind: hub_core::wire::MailboxItemKind::PACKET,
        item_id: hub_core::mailbox::mailbox_packet_item_id(packet.packet_id),
        authority,
        requested_copy_expires_at_ms: now + hub_core::limits::DEFAULT_MAILBOX_COPY_TTL_MS,
        ext: Default::default(),
    };
    let response = MailboxClient::new()
        .submit(
            endpoint,
            address,
            MailboxRequestId::from_bytes([marker; 16]),
            &request,
            &hub_net::MailboxItemFrame::Packet(packet.clone()),
            &plan,
        )
        .await
        .unwrap();
    assert_eq!(response.outcome, hub_core::wire::MailboxOutcome::ACCEPTED);
}

fn friend_request_payload(
    sender: &ResolverFixture,
    peer: hub_core::ids::AccountId,
    now: u64,
) -> Vec<u8> {
    use hub_core::{
        codec::encode_canonical_body,
        friend::{FriendDisplayName, FriendRequestPayload},
        relationship::{
            RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
            RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
            derive_relationship_event_id,
        },
        relationship_proof::RelationshipLaneProofCarrier,
    };
    let request_id = hub_core::ids::FriendRequestId::from_bytes([96; 16]);
    let request = RelationshipContactRequested {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id,
        peer_account: peer,
        display_name: FriendDisplayName::new("Recovery sender".to_owned()).unwrap(),
        avatar_included: false,
    };
    let body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: sender.account_id(),
        peer_account: peer,
        author_device_id: sender.device().device_id(),
        author_device_generation: sender.device().generation(),
        author_manifest_id: sender.manifest().manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![]).unwrap(),
        created_at_ms: now,
        event_kind: hub_core::wire::RelationshipEventKind::CONTACT_REQUESTED,
        event_body: hub_core::bounded::BoundedBytes::new(encode_canonical_body(&request).unwrap())
            .unwrap(),
    };
    let event = sender
        .device()
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap();
    let payload = FriendRequestPayload {
        version: WireVersion::new(),
        request_id,
        proof: RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(vec![event]).unwrap(),
        }),
        return_hub_card: sender.card(1, FriendSubmissionSecret::from_bytes([97; 16])),
        display_name: FriendDisplayName::new("Recovery sender".to_owned()).unwrap(),
        small_avatar: None,
        ext: Default::default(),
    };
    encode_canonical_body(&payload).unwrap()
}
