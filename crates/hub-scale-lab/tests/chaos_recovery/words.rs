//! Words restore recovers current authority before authorized known-room catch-up.
use super::*;

#[tokio::test]
async fn lost_device_words_restore_uses_retained_mailbox_then_authorized_known_room_sync() {
    tokio::time::timeout(Duration::from_secs(90), async {
        let service = CurrentService::new(None).await;
        let (mut original, node, words) = account(&service).await;
        let holder = LabDevice::create("restore-holder").unwrap();
        let clock = LabClock::following_wall();
        let (room, mut authorities) =
            space::create_space(&clock, &original, "Known authorized room").unwrap();
        space::join_device(&clock, &original, &holder, room, &mut authorities).unwrap();
        let card = node
            .prepare_local_hub_card(original.app().unwrap(), clock.now())
            .unwrap();
        node.publish_local_hub_card(original.app().unwrap(), &card, clock.now())
            .await
            .unwrap();
        node.shutdown().await;
        original.close().unwrap(); // device genuinely absent; no reopen
        let restored_dir = tempfile::tempdir().unwrap();
        let restored_app = Arc::new(HubApp::open(Some(restored_dir.path())).unwrap());
        assert!(
            restored_app
                .import_account(
                    words.expose_words().as_str(),
                    InitialVaultProtector::Password(&VaultPassword::new(PASSWORD))
                )
                .unwrap()
                .pending()
                .is_some()
        );
        assert!(restored_app.store().local_identity().unwrap().is_none());
        service.configure(&restored_app);
        restored_app.short_codes().use_registry(Arc::new(
            hub_net::short_code_registry::MemoryShortCodeRegistry::default(),
        ));
        let runtime = AccountRestoreRuntime::start_with_password(
            Arc::clone(&restored_app),
            EndpointMode::LocalOnly,
            VaultPassword::new(PASSWORD),
            clock.now(),
        )
        .await
        .unwrap();
        wait_restore(&runtime, &service).await;
        runtime.shutdown().await.unwrap();
        let identity = restored_app.store().local_identity().unwrap().unwrap();
        assert_eq!(identity.account_id(), original.account_id());
        assert_eq!(
            restored_app
                .account_restore_status()
                .unwrap()
                .unwrap()
                .phase,
            AccountRestorePhase::Ready
        );
        let signing = restored_app
            .unlock_local_device_password(&VaultPassword::new(PASSWORD), clock.now())
            .unwrap()
            .into_shared_signing_device();
        let restored = LabDevice::adopt(
            restored_dir,
            restored_app,
            signing,
            identity.account_id(),
            PASSWORD.to_owned(),
        );
        let updated = restored
            .app()
            .unwrap()
            .scoped_rooms()
            .local_account_authority(room)
            .unwrap();
        holder
            .app()
            .unwrap()
            .scoped_rooms()
            .register_account_authority(updated);
        restored.register(&authorities).unwrap();
        // Explicitly known authorized room evidence, not automatic private Space-list backup.
        space::import(
            restored.app().unwrap(),
            room,
            space::missing(holder.app().unwrap(), restored.app().unwrap(), room).unwrap(),
        )
        .unwrap();
        restored
            .app()
            .unwrap()
            .scoped_rooms()
            .rename_space(restored.signing(), room, "Restored owner", clock.now())
            .unwrap();
        restored
            .app()
            .unwrap()
            .scoped_rooms()
            .set_on_screen(Some(room), None)
            .unwrap();
        holder
            .app()
            .unwrap()
            .scoped_rooms()
            .set_on_screen(Some(room), None)
            .unwrap();
        let network = MemoryNetwork::new();
        let a = scoped(&network, &restored);
        let b = scoped(&network, &holder);
        wait_record(&holder, &restored, room).await;
        assert!(a.shutdown().await);
        assert!(b.shutdown().await);
        service.shutdown().await;
    })
    .await
    .expect("real restore must not remain silently incomplete");
}
