//! The root-removal executor can clear an unreadable stolen-slot record at both real stores.
use super::scripted::Host;
use super::*;
enum Content {
    Unreadable,
    Unknown,
    Stale,
}
async fn case(content: Content) {
    let rotate = matches!(content, Content::Unreadable);
    let unknown = matches!(content, Content::Unknown);
    let stale = matches!(content, Content::Stale);
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&app, &password).await;
    settle(&app, &node).await;
    let old_key = locator(&app).decode().unwrap().seal_key;
    host.configure(&sibling);
    let stolen = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(stolen.endpoint());
    let plaintext = if unknown || stale {
        super::classification::stream(&sibling, &stolen, unknown, false)
    } else {
        vec![255; 128]
    };
    let bad = super::classification::install_stream(
        &host,
        &sibling,
        &stolen,
        matches!(content, Content::Unreadable).then_some([237; 32]),
        &plaintext,
    )
    .await;
    if !stale {
        assert_eq!(turn(&app, &node).await.published, 1);
        assert!(host.script.lock().unwrap().puts.is_empty());
    }
    let mut stale_reply = None;
    let account = node.identity().account_id();
    let root = app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &password,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap();
    let current = app.current_manifest_authority(account).unwrap();
    let revoke = root
        .root()
        .revoke_device_with_lanes(
            stolen.identity().device_id(),
            stolen.identity().device_generation(),
            0,
            None,
            hub_core::wire::SparseMerkleRoot::from_bytes([0; 32]),
            None,
            hub_core::governance::GovernanceRefs::new(
                current
                    .manifest()
                    .id_body
                    .governance_heads
                    .clone()
                    .into_inner(),
            )
            .unwrap(),
            current
                .operations()
                .iter()
                .map(|op| op.unsigned.id_body.logical_height)
                .max()
                .unwrap()
                + 1,
            1,
        )
        .unwrap();
    super::union::install(&app, account, revoke);
    if stale {
        for _ in 0..2 {
            let before = host.script.lock().unwrap().puts.len();
            let report = turn(&app, &node).await;
            assert!(!report.authority_changed);
            assert!(host.script.lock().unwrap().puts.len() - before <= 1);
            super::classification::install_stream(&host, &sibling, &stolen, None, &plaintext).await;
            assert!(
                app.store()
                    .mailbox()
                    .load_control_authority(account, account)
                    .unwrap()
                    .unwrap()
                    .known_revoked(
                        stolen.identity().device_id(),
                        stolen.identity().device_generation()
                    )
            );
        }
        stale_reply = Some(host.current(&sibling, &stolen).await);
    }
    let mut state = app
        .store()
        .mailbox()
        .current_sync_state(account)
        .unwrap()
        .unwrap();
    let catalog = app.mailbox_catalog().unwrap();
    let mut rosters = Vec::new();
    let mut removed = Vec::new();
    for exact in state.rosters.as_slice() {
        let mut roster = exact.decode().unwrap();
        let mut slots = Vec::new();
        for exact in roster.slots.as_slice() {
            let slot = exact.decode().unwrap();
            if slot
                .activation_rule
                .as_ref()
                .is_some_and(|rule| rule.decode().unwrap().device == stolen.identity().device_id())
            {
                removed.push((roster.store_id, slot.slot));
            } else {
                slots.push(exact.clone());
            }
        }
        roster.slots = hub_core::bounded::BoundedVec::new(slots).unwrap();
        roster.revision += 1;
        let secrets = root.mailbox_root(roster.store_id).unwrap();
        let pin = catalog.pin(roster.store_id).unwrap().service_key();
        rosters.push(
            CanonicalBytes::from_value(
                &secrets
                    .recovery_signing()
                    .sign_root_slot_roster(pin, roster)
                    .unwrap(),
            )
            .unwrap(),
        );
    }
    assert_eq!(removed.len(), 2);
    state.rosters = hub_core::bounded::BoundedVec::new(rosters).unwrap();
    state.publisher_revision += 1;
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(account, state, |store| {
            catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_root_slot_removal(&root, prepared)
        .unwrap();
    for (service, slot) in &removed {
        assert!(
            app.store()
                .mailbox()
                .removed_publisher(account, *service, *slot)
                .unwrap()
        );
    }
    if rotate {
        super::access::rotate(&app, &root);
    }
    if unknown {
        let mut forged = host.current(&app, &node).await;
        let mut head = forged.head.decode().unwrap();
        head.record_id = [244; 32];
        head.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
        forged.head = CanonicalBytes::from_value(&head).unwrap();
        host.script.lock().unwrap().fault = super::scripted::Fault::Current(Some(forged));
        let report = turn(&app, &node).await;
        assert_eq!(report.published, 1);
        assert!(host.script.lock().unwrap().puts.is_empty());
        host.script.lock().unwrap().fault = super::scripted::Fault::Pass;
    }
    settle(&app, &node).await;
    assert_ne!(
        host.current(&app, &node)
            .await
            .head
            .decode()
            .unwrap()
            .record_id,
        bad.record_id
    );
    assert_eq!(host.script.lock().unwrap().puts.len(), 1);
    assert!(
        app.store()
            .mailbox()
            .load_control_authority(account, account)
            .unwrap()
            .unwrap()
            .known_revoked(
                stolen.identity().device_id(),
                stolen.identity().device_generation()
            )
    );
    for (service, slot) in removed {
        assert!(
            !app.store()
                .mailbox()
                .removed_publisher(account, service, slot)
                .unwrap()
        );
    }
    assert_eq!(turn(&app, &node).await.authority_pages, 0);
    if rotate {
        super::access::assert_rotated_page(&host, &app, &node, old_key).await;
    }

    if let Some(stale_reply) = stale_reply {
        let (_reader_directory, reader, reader_node) = host.account().await;
        let current_locator = locator(&app).decode().unwrap();
        let known =
            super::readers::acquire(&reader, &reader_node, account, current_locator.clone()).await;
        host.script.lock().unwrap().fault = super::scripted::Fault::Current(Some(stale_reply));
        let retained =
            super::readers::acquire(&reader, &reader_node, account, current_locator).await;
        assert_eq!(known.operations(), retained.operations());
        assert!(retained.known_revoked(
            stolen.identity().device_id(),
            stolen.identity().device_generation()
        ));
        host.script.lock().unwrap().fault = super::scripted::Fault::Pass;
        reader
            .mailbox_resources
            .close_from(reader_node.endpoint().id());
        reader_node.shutdown().await;
    }
    app.mailbox_resources.close_from(node.endpoint().id());
    sibling.mailbox_resources.close_from(stolen.endpoint().id());
    node.shutdown().await;
    stolen.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn device_removal_rotation_invalidates_old_key_and_clears_unreadable_record() {
    case(Content::Unreadable).await;
}
#[tokio::test]
async fn removed_stolen_slot_cannot_strand_a_parked_unknown_current_record() {
    case(Content::Unknown).await;
}

#[tokio::test]
async fn stale_valid_stolen_publications_cannot_erase_a_racing_revocation_or_a_readers_union() {
    case(Content::Stale).await;
}
