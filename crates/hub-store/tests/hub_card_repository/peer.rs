//! Current live-card peer authority, authenticated route conflicts and cache repair tests.

use super::*;

#[test]
fn imported_card_and_manifest_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, card) = fixture.card(&proof, &fixture.device_a, 1, 60);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.hub_cards().put(&manifest, &card).unwrap(),
            HubCardPutOutcome::Inserted
        );
        assert_eq!(
            store.hub_cards().put(&manifest, &card).unwrap(),
            HubCardPutOutcome::AlreadyPresent
        );
    }

    let reopened = Store::open(Some(temp.path())).unwrap();
    let current = reopened
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        current.manifest_id(),
        proof.manifest.decode().unwrap().manifest_id
    );
    assert_eq!(current.manifest(), &proof.manifest.decode().unwrap());
    assert_eq!(current.rotation_epoch(), 1);
    assert_eq!(current.cards(), std::slice::from_ref(card.card()));
}

#[test]
fn discovery_rollback_and_equal_route_generation_conflict_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, epoch_two) = fixture.card(&proof, &fixture.device_a, 2, 61);
    let (_, rollback) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let (_, conflict) = fixture.card(&proof, &fixture.device_a, 2, 62);
    let (_, recovered) = fixture.card(&proof, &fixture.device_a, 3, 63);
    {
        let store = Store::open(Some(temp.path())).unwrap();
        store.hub_cards().put(&manifest, &epoch_two).unwrap();
        assert!(matches!(
            store.hub_cards().put(&manifest, &rollback),
            Err(HubCardStoreError::RotationEpochRollback {
                installed: 2,
                proposed: 1
            })
        ));
        assert!(matches!(
            store.hub_cards().put(&manifest, &conflict),
            Err(HubCardStoreError::RouteGenerationConflicted { generation: 2 })
        ));
        assert!(matches!(
            store.hub_cards().current(fixture.root.account_id()),
            Err(HubCardStoreError::RouteGenerationConflicted { generation: 2 })
        ));
    }
    let reopened = Store::open(Some(temp.path())).unwrap();
    assert!(matches!(
        reopened.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::RouteGenerationConflicted { generation: 2 })
    ));
    reopened.hub_cards().put(&manifest, &recovered).unwrap();
    assert_eq!(
        reopened
            .hub_cards()
            .current(fixture.root.account_id())
            .unwrap()
            .unwrap()
            .rotation_epoch(),
        3
    );
}

#[test]
fn concurrent_equal_live_route_generations_converge_to_durable_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let (manifest, first) = fixture.card(&proof, &fixture.device_a, 1, 60);
    let (_, second) = fixture.card(&proof, &fixture.device_a, 1, 61);
    let store = Store::open(Some(temp.path())).unwrap();
    let barrier = std::sync::Barrier::new(3);
    let results = std::thread::scope(|scope| {
        let first_result = scope.spawn(|| {
            barrier.wait();
            store.hub_cards().put(&manifest, &first)
        });
        let second_result = scope.spawn(|| {
            barrier.wait();
            store.hub_cards().put(&manifest, &second)
        });
        barrier.wait();
        [first_result.join().unwrap(), second_result.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(HubCardStoreError::RouteGenerationConflicted { generation: 1 })
            ))
            .count(),
        1
    );
    assert!(matches!(
        store.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::RouteGenerationConflicted { generation: 1 })
    ));
}

#[test]
fn newer_revoke_manifest_prevents_old_signer_card_replay() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let old_proof = fixture.proof(std::slice::from_ref(&fixture.authorize_a));
    let revoked_proof = fixture.proof(&[
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        fixture.revoke_a.clone(),
    ]);
    let (old_manifest, old_card) = fixture.card(&old_proof, &fixture.device_a, 1, 60);
    let (revoked_manifest, current_card) = fixture.card(&revoked_proof, &fixture.device_b, 1, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store.hub_cards().put(&old_manifest, &old_card).unwrap();
    store
        .hub_cards()
        .put(&revoked_manifest, &current_card)
        .unwrap();
    assert!(matches!(
        store.hub_cards().put(&old_manifest, &old_card),
        Err(HubCardStoreError::ManifestLineageRollback)
    ));
    let current = store
        .hub_cards()
        .current(fixture.root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(current.manifest_generation(), 3);
    assert_eq!(
        current.cards()[0].unsigned.signer_device_id,
        fixture.device_b.device_id()
    );
}

#[test]
fn larger_incomparable_governance_branch_records_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let device_c = device(70);
    let device_d = device(80);
    let authorize_c = fixture
        .root
        .authorize_device(
            &device_c,
            IrohEndpointId::from_bytes([72; 32]),
            GovernanceRefs::new(vec![fixture.authorize_b.unsigned.governance_op_id]).unwrap(),
            2,
        )
        .unwrap();
    let authorize_d = fixture
        .root
        .authorize_device(
            &device_d,
            IrohEndpointId::from_bytes([82; 32]),
            GovernanceRefs::new(vec![authorize_c.unsigned.governance_op_id]).unwrap(),
            3,
        )
        .unwrap();
    let revoke_branch = fixture.proof(&[
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        fixture.revoke_a.clone(),
    ]);
    let mut larger_branch = fixture.proof(&[
        fixture.authorize_a.clone(),
        fixture.authorize_b.clone(),
        authorize_c,
        authorize_d,
    ]);
    let mut advertised_operations = larger_branch.governance_operations.into_inner();
    advertised_operations.push(fixture.revoke_a.clone());
    advertised_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
    larger_branch.governance_operations =
        GovernanceProofOperations::new(advertised_operations).unwrap();
    assert!(
        larger_branch.manifest.decode().unwrap().id_body.generation
            > revoke_branch.manifest.decode().unwrap().id_body.generation
    );
    let (revoke_manifest, revoke_card) = fixture.card(&revoke_branch, &fixture.device_b, 1, 60);
    let (larger_manifest, larger_card) = fixture.card(&larger_branch, &fixture.device_a, 1, 60);
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .hub_cards()
        .put(&revoke_manifest, &revoke_card)
        .unwrap();
    assert!(matches!(
        store.hub_cards().put(&larger_manifest, &larger_card),
        Err(HubCardStoreError::ManifestLineageConflicted)
    ));
    assert!(matches!(
        store.hub_cards().current(fixture.root.account_id()),
        Err(HubCardStoreError::ManifestLineageConflicted)
    ));
}

#[test]
fn startup_drops_malformed_hub_card_rows_after_open() {
    let temp = tempfile::tempdir().unwrap();
    let database_path = {
        let store = Store::open(Some(temp.path())).unwrap();
        store.database_path()
    };
    let database = hub_store::open_database_file(&database_path, false).unwrap();
    let write = database.begin_write().unwrap();
    let definition: redb::TableDefinition<&[u8], &[u8]> = redb::TableDefinition::new("hub_cards");
    write
        .open_table(definition)
        .unwrap()
        .insert(&[1_u8][..], &[2_u8][..])
        .unwrap();
    write.commit().unwrap();
    drop(database);

    assert!(
        Store::open(Some(temp.path()))
            .unwrap()
            .run_deferred_audits()
            .iter()
            .any(|finding| finding.table == "hub_cards"
                && finding.state == hub_store::StoreTableState::Repaired)
    );
    let database = hub_store::open_database_file(&database_path, false).unwrap();
    assert_eq!(
        database
            .begin_read()
            .unwrap()
            .open_table(definition)
            .unwrap()
            .len()
            .unwrap(),
        0
    );
}
