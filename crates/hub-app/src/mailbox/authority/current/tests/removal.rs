//! The root-removal executor can clear an unreadable stolen-slot record at both real stores.
use super::scripted::Host;
use super::*;
async fn case(unknown: bool) {
    let host = Host::pair().await;
    let (_directory, app, node) = host.account().await;
    let password = VaultPassword::new(ACCOUNT_PASSWORD);
    let (_sibling_directory, sibling, _) =
        crate::paired_account_test_support::join(&app, &password).await;
    settle(&app, &node).await;
    host.configure(&sibling);
    let stolen = sibling
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    host.lookup(stolen.endpoint());
    let plaintext = if unknown {
        super::classification::stream(&sibling, &stolen, true, false)
    } else {
        vec![255; 128]
    };
    let bad = super::classification::install_stream(
        &host,
        &sibling,
        &stolen,
        (!unknown).then_some([237; 32]),
        &plaintext,
    )
    .await;
    assert_eq!(turn(&app, &node).await.published, 1);
    assert!(host.script.lock().unwrap().puts.is_empty());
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
        )
        .unwrap();
    super::union::install(&app, account, revoke);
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
    app.mailbox_resources.close_from(node.endpoint().id());
    sibling.mailbox_resources.close_from(stolen.endpoint().id());
    node.shutdown().await;
    stolen.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn removed_stolen_slot_cannot_strand_an_unreadable_current_record() {
    case(false).await;
}
#[tokio::test]
async fn removed_stolen_slot_cannot_strand_a_parked_unknown_current_record() {
    case(true).await;
}
