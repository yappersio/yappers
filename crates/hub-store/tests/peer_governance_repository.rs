use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof},
    wire::WireVersion,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{PeerGovernanceStoreError, Store};
use hub_viewbase::validate_complete_governance;

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

#[test]
fn verified_peer_closure_round_trips_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let peer_root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let peer_device = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[1; 32], [2; 32], [3; 32]],
            index: 0,
        },
    )
    .unwrap();
    let authorize = peer_root
        .authorize_device(
            &peer_device,
            IrohEndpointId::from_bytes([4; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let local_account = AccountId::from_bytes([9; 32]);

    let store = Store::open(Some(temp.path())).unwrap();
    let frontier = store
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_root.account_id(),
            std::slice::from_ref(&authorize),
        )
        .unwrap();
    assert_eq!(frontier.record_count, 1);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let snapshot = reopened
        .peer_governance()
        .snapshot(local_account, peer_root.account_id())
        .unwrap()
        .unwrap();
    assert_eq!(snapshot.frontier, frontier);
    assert_eq!(snapshot.operations, vec![authorize.clone()]);

    let mut tampered = authorize;
    tampered.signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(matches!(
        reopened.peer_governance().merge_verified_closure(
            local_account,
            peer_root.account_id(),
            std::slice::from_ref(&tampered),
        ),
        Err(PeerGovernanceStoreError::InvalidEvidence)
    ));
}

#[test]
fn absent_peer_snapshot_is_none() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    assert!(
        store
            .peer_governance()
            .snapshot(
                AccountId::from_bytes([1; 32]),
                AccountId::from_bytes([2; 32])
            )
            .unwrap()
            .is_none()
    );
}

#[test]
fn manifest_proof_import_commits_governance_and_manifest_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let peer_root = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_root_signing_key()
    .unwrap();
    let peer_device = DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[11; 32], [12; 32], [13; 32]],
            index: 0,
        },
    )
    .unwrap();
    let authorize = peer_root
        .authorize_device(
            &peer_device,
            IrohEndpointId::from_bytes([14; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let governance =
        validate_complete_governance(peer_root.account_id(), std::slice::from_ref(&authorize))
            .unwrap();
    let proof = ManifestGovernanceProof {
        ext: Default::default(),
        version: WireVersion::new(),
        manifest: hub_core::codec::CanonicalBytes::from_value(
            &(governance.reduction().manifest.clone().unwrap()),
        )
        .expect("canonical manifest fixture"),
        governance_operations: GovernanceProofOperations::new(vec![authorize.clone()]).unwrap(),
        checkpoint: None,
    };
    let local_account = AccountId::from_bytes([19; 32]);
    let store = Store::open(Some(temp.path())).unwrap();
    let frontier = store
        .peer_governance()
        .merge_manifest_proof(local_account, &proof)
        .unwrap();
    assert_eq!(frontier.record_count, 1);
    assert_eq!(
        store
            .manifests()
            .get_trusted(
                peer_root.account_id(),
                proof.manifest.decode().unwrap().manifest_id
            )
            .unwrap(),
        Some(proof.manifest.decode().unwrap())
    );

    let mut invalid = proof.clone();
    let mut forged = invalid.manifest.decode().unwrap();
    forged.id_body.generation += 1;
    forged.manifest_id = hub_core::manifest::derive_manifest_id(&forged.id_body).unwrap();
    invalid.manifest = hub_core::codec::CanonicalBytes::from_value(&forged).unwrap();
    assert!(matches!(
        store
            .peer_governance()
            .merge_manifest_proof(local_account, &invalid),
        Err(PeerGovernanceStoreError::InvalidEvidence)
    ));
    assert_eq!(
        store
            .peer_governance()
            .snapshot(local_account, peer_root.account_id())
            .unwrap()
            .unwrap()
            .frontier,
        frontier
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .peer_governance()
            .snapshot(local_account, peer_root.account_id())
            .unwrap()
            .unwrap()
            .operations,
        vec![authorize]
    );
    assert_eq!(
        reopened
            .manifests()
            .get_trusted(
                peer_root.account_id(),
                proof.manifest.decode().unwrap().manifest_id
            )
            .unwrap(),
        Some(proof.manifest.decode().unwrap())
    );
}
