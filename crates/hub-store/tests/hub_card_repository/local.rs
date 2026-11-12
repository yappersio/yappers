//! Current live-card local ownership, discovery monotonicity and restart tests.

use super::*;

#[test]
fn local_live_card_discovery_epoch_survives_restart_and_rejects_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, first) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let (_, second) = fixture.card(&proof, &fixture.device_a, 2, 61);
    let (_, third) = fixture.card(&proof, &fixture.device_a, 3, 62);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install_current_authority(&store, &manifest, &proof);
        assert_eq!(
            store
                .hub_cards()
                .put_current_local_route(&manifest, &first)
                .unwrap(),
            HubCardPutOutcome::Inserted
        );
        assert_eq!(
            store
                .hub_cards()
                .put_current_local_route(&manifest, &second)
                .unwrap(),
            HubCardPutOutcome::Updated
        );
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .hub_cards()
            .local_route_card(fixture.root.account_id())
            .unwrap()
            .unwrap(),
        *second.card()
    );
    assert!(matches!(
        reopened
            .hub_cards()
            .put_current_local_route(&manifest, &first),
        Err(HubCardStoreError::RotationEpochRollback {
            installed: 2,
            proposed: 1
        })
    ));
    assert_eq!(
        reopened
            .hub_cards()
            .local_route_card(fixture.root.account_id())
            .unwrap()
            .unwrap(),
        *second.card()
    );
    assert_eq!(
        reopened
            .hub_cards()
            .put_current_local_route(&manifest, &third)
            .unwrap(),
        HubCardPutOutcome::Updated
    );
    drop(reopened);
    let reopened = Store::open(Some(temp.path())).unwrap();
    let card = reopened
        .hub_cards()
        .local_route_card(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(card, *third.card());
    verify_hub_card(
        &card,
        &hub_crypto::TestValidatedManifest(manifest.manifest()),
    )
    .unwrap();
}

#[test]
fn cached_peer_card_never_becomes_a_local_live_card() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, card) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&manifest, &card).unwrap();
    assert!(
        store
            .hub_cards()
            .local_route_card(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}

#[test]
fn current_inline_and_detached_live_cards_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, inline) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let (_, detached) = fixture.detached_card(&proof, &fixture.device_a, 2, 61);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        install_current_authority(&store, &manifest, &proof);
        store
            .hub_cards()
            .put_current_local_route(&manifest, &inline)
            .unwrap();
        assert_eq!(
            store
                .hub_cards()
                .local_route_card(fixture.root.account_id())
                .unwrap()
                .unwrap(),
            *inline.card()
        );
        store
            .hub_cards()
            .put_current_local_route(&manifest, &detached)
            .unwrap();
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    let card = reopened
        .hub_cards()
        .local_route_card(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(card, *detached.card());
    assert!(card.unsigned.inline_manifest_proof.is_none());
    verify_hub_card(
        &card,
        &hub_crypto::TestValidatedManifest(manifest.manifest()),
    )
    .unwrap();
}

#[test]
fn historical_inline_card_cannot_become_a_current_local_card() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let historical_proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (historical_manifest, historical_card) =
        fixture.signed_card(&historical_proof, &fixture.device_a, 1, 60);
    let current_proof = fixture.proof(&[fixture.authorize_a.clone(), fixture.authorize_b.clone()]);
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &current_proof.manifest.decode().unwrap(),
            current_proof.governance_operations.as_slice(),
        )
        .unwrap();
    let current_manifest = catalog
        .validated_manifest(current_proof.manifest.decode().unwrap().manifest_id)
        .unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    install_current_authority(&store, &current_manifest, &current_proof);
    assert!(matches!(
        store
            .hub_cards()
            .put_current_local_route(&historical_manifest, &historical_card),
        Err(HubCardStoreError::AuthorityMismatch)
    ));
    assert!(
        store
            .hub_cards()
            .local_route_card(fixture.root.account_id())
            .unwrap()
            .is_none()
    );
}
