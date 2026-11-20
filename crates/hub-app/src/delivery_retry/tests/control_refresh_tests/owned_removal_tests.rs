use super::*;
#[test]
fn removed_peer_route_is_selected_only_by_its_owned_pending_removal_and_cancel_retires_it() {
    let requester = RelationshipAccountFixture::new(LOCAL_MNEMONIC, 101);
    let remover = RelationshipAccountFixture::new(PEER_MNEMONIC, 81);
    let requester_account = requester.root.account_id();
    let remover_account = remover.root.account_id();
    let requester_directory = tempfile::tempdir().unwrap();
    let requester_app = Arc::new(HubApp::open(Some(requester_directory.path())).unwrap());
    install_local_account(&requester_app, &requester);
    let remover_directory = tempfile::tempdir().unwrap();
    let remover_app = Arc::new(HubApp::open(Some(remover_directory.path())).unwrap());
    install_local_account(&remover_app, &remover);
    crate::friend_test_support::know_peer(&requester_app, &remover_app);
    crate::friend_test_support::know_peer(&remover_app, &requester_app);
    let requested = requester_app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester_app
                .current_manifest_authority(requester_account)
                .unwrap(),
            &requester.card(),
            &remover.card(),
            FriendDisplayName::new("Requester".to_owned()).unwrap(),
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &remover_app,
        &remover.device,
        &requested.request,
        requester_app
            .current_manifest_authority(requested.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
    )
    .unwrap();
    remover_app
        .friend_authoring()
        .accept(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            requested.request_id,
            2_500,
            &mut PatternEntropy(131),
        )
        .unwrap();
    let mut ended = remover_app
        .friend_authoring()
        .end_friendship(
            Arc::clone(&remover.device),
            remover_app
                .current_manifest_authority(remover_account)
                .unwrap(),
            &remover.card(),
            requester_account,
            3_000,
            &mut PatternEntropy(141),
        )
        .unwrap();
    assert_eq!(ended.len(), 1);
    let removal = ended.remove(0);
    let checkpoint = remover_app
        .store()
        .account_views()
        .materialize_current_checkpoint(remover_account)
        .unwrap()
        .unwrap();
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == requester_account);
    assert!(contact.is_none_or(|contact| contact.state != ContactState::ACCEPTED));

    assert!(
        crate::queued_friend_control::is_owned_pending_removal(
            &remover_app,
            &remover.device,
            remover_account,
            &removal.delivery
        )
        .unwrap()
    );
    assert!(
        crate::queued_friend_control::owned_removals(
            &remover_app,
            &remover.device,
            remover_account
        )
        .unwrap()
        .contains_key(&requester_account)
    );
    assert!(
        !crate::queued_friend_control::is_owned_pending_removal(
            &requester_app,
            &requester.device,
            requester_account,
            &removal.delivery
        )
        .unwrap()
    );
    let mut generic = removal.delivery.clone();
    generic.envelope.kind = PacketKind::GENERIC;
    assert!(
        !crate::queued_friend_control::is_owned_pending_removal(
            &remover_app,
            &remover.device,
            remover_account,
            &generic
        )
        .unwrap()
    );
    remover_app
        .store()
        .outbox()
        .cancel(removal.delivery.envelope.delivery_id, 3001)
        .unwrap();
    assert!(
        !crate::queued_friend_control::owned_removals(
            &remover_app,
            &remover.device,
            remover_account
        )
        .unwrap()
        .contains_key(&requester_account)
    );
}
