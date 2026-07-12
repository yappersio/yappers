use hub_core::{
    governance::GovernanceRefsV1,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{DirectAddressesV1, RelayUrlsV1, TransportBindingUnsignedV1},
    wire::WireVersionV1,
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{PeerGovernanceStoreError, Store};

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
    let binding = peer_device
        .sign_transport_binding(TransportBindingUnsignedV1 {
            version: WireVersionV1::new(),
            account_id: peer_root.account_id(),
            device_id: peer_device.device_id(),
            device_generation: 1,
            iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
            relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let authorize = peer_root
        .authorize_device(
            &peer_device,
            binding,
            MailboxInboxId::from_bytes([5; 32]),
            GovernanceRefsV1::new(Vec::new()).unwrap(),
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
    tampered.root_signature = hub_core::wire::Ed25519SignatureV1::from_bytes([0; 64]);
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
