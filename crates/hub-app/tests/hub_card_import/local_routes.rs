//! Real local/card authority regression coverage through current repository gates.
use super::*;

#[test]
fn local_route_install_requires_own_authority_and_explicit_owner_path_across_restart() {
    const NOW_MS: u64 = 20_000;
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof();
    let first = fixture.card(&proof, true, 1);
    let second = fixture.card(&proof, true, 2);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        assert!(matches!(
            app.install_local_hub_card(&first, NOW_MS),
            Err(ImportHubCardError::LocalAuthorityMismatch)
        ));
        fixture.install_governance(&app);
        app.install_local_hub_card(&first, NOW_MS).unwrap();
        assert!(matches!(
            app.import_hub_card(&second),
            Err(ImportHubCardError::LocalRouteRequiresExplicitInstall)
        ));
        app.install_local_hub_card(&second, NOW_MS + 1).unwrap();
        assert_eq!(
            app.store()
                .hub_cards()
                .local_route_for_authority_refresh(fixture.root.account_id())
                .unwrap(),
            Some(second.clone())
        );
    }
    let reopened = HubApp::open(Some(temp.path())).unwrap();
    let current = reopened
        .store()
        .hub_cards()
        .local_route_for_authority_refresh(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current, second);
    assert_ne!(current, first);
    assert_eq!(current.unsigned.rotation_epoch, 2);
}

#[test]
fn proofless_local_route_uses_trusted_governance_and_survives_restart() {
    const NOW_MS: u64 = 25_000;

    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof();
    let proofless = fixture.card(&proof, false, 1);
    {
        let app = HubApp::open(Some(temp.path())).unwrap();
        assert!(app.install_local_hub_card(&proofless, NOW_MS).is_err());
        fixture.install_governance(&app);
        let installed = app.install_local_hub_card(&proofless, NOW_MS).unwrap();
        assert_eq!(installed.put_outcome(), HubCardPutOutcome::Inserted);
        let routes = app
            .store()
            .hub_cards()
            .local_route_for_authority_refresh(fixture.root.account_id())
            .unwrap()
            .unwrap();
        assert_eq!(routes, proofless);
        assert!(routes.unsigned.inline_manifest_proof.is_none());
    }

    let reopened = HubApp::open(Some(temp.path())).unwrap();
    let routes = reopened
        .store()
        .hub_cards()
        .local_route_for_authority_refresh(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(routes, proofless);
    assert!(routes.unsigned.inline_manifest_proof.is_none());
}
