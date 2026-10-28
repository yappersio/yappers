//! Real local/card authority regression coverage through current repository gates.
use super::*;

#[test]
fn initialized_account_imports_new_card_and_peer_governance_together() {
    check_initialized_card_import(false);
}

#[test]
fn initialized_card_import_finishes_interrupted_peer_refresh() {
    check_initialized_card_import(true);
}

fn check_initialized_card_import(interrupted_refresh: bool) {
    let temp = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(temp.path())).unwrap();
    let password = hub_crypto::VaultPassword::new("card-authority-import");
    app.create_account(hub_app::InitialVaultProtector::Password(&password))
        .unwrap();
    let local = app.store().local_identity().unwrap().unwrap().account_id();
    let fixture = Fixture::new();
    let initial = fixture.card(&fixture.proof(), true, 1);
    app.import_hub_card(&initial).unwrap();

    let paired = DeviceKeyBundle::generate(1, &mut PatternEntropy(100)).unwrap();
    let authorization = fixture
        .root
        .authorize_device(
            &paired,
            IrohEndpointId::from_bytes([101; 32]),
            GovernanceRefs::new(vec![fixture.authorize.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let mut governance = vec![fixture.authorize.clone(), authorization];
    governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let manifest = validate_complete_governance(fixture.root.account_id(), &governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(&(manifest.clone()))
            .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(governance.clone()).unwrap(),
        checkpoint: None,
    };
    let newer = fixture.card(&proof, true, 2);
    if interrupted_refresh {
        let unlocked = app.unlock_local_device_password(&password, 100).unwrap();
        let local_manifest = app.current_manifest_authority(local).unwrap();
        let request = unlocked
            .signing_device()
            .sign_peer_governance_request(
                hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    local_account: local,
                    peer_account: fixture.root.account_id(),
                    target_manifest_id: manifest.manifest_id,
                    target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                        manifest.id_body.governance_heads.as_slice().to_vec(),
                    )
                    .unwrap(),
                    requester_device_id: unlocked.identity().device_id(),
                    requester_device_generation: unlocked.identity().device_generation(),
                    requester_manifest_id: local_manifest.manifest().manifest_id,
                    initiator_endpoint_id: unlocked.identity().iroh_endpoint_id(),
                    responder_endpoint_id: IrohEndpointId::from_bytes([102; 32]),
                    request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes(
                        [103; 32],
                    ),
                    limit: 512,
                },
            )
            .unwrap();
        app.store()
            .peer_governance_refresh()
            .begin(request)
            .unwrap();
        assert!(
            app.store()
                .peer_governance()
                .snapshot(local, fixture.root.account_id())
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required
        );
        unlocked.lock();
    }
    app.import_hub_card(&newer).unwrap();

    let snapshot = app
        .store()
        .peer_governance()
        .snapshot(local, fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.operations.len(), governance.len());
    assert!(!snapshot.frontier.refresh_required);
    assert!(
        app.store()
            .peer_governance_refresh()
            .marker(local, fixture.root.account_id())
            .unwrap()
            .is_none()
    );
    let destination = app
        .store()
        .peer_destinations()
        .prepare_current(local, fixture.root.account_id(), Some(&newer))
        .unwrap();
    assert_eq!(destination.manifest(), &manifest);
    drop(app);
    let reopened = HubApp::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .store()
            .peer_destinations()
            .prepare_current(local, fixture.root.account_id(), Some(&newer))
            .unwrap()
            .manifest(),
        &manifest
    );
}
