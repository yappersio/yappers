//! H8: a rebuild re-validates only the peers whose governance evidence moved.
use hub_core::{
    governance::GovernanceRefs,
    ids::{AccountId, IrohEndpointId},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, OsEntropy};
use hub_store::AccountViewPeerGovernanceEvidence;

use super::*;

fn peer_evidence(
    store: &Store,
    local: AccountId,
    root: &hub_crypto::RootSigningKey,
    operations: Vec<hub_core::governance::GovernanceEnvelope>,
) -> AccountViewPeerGovernanceEvidence {
    let peer = root.account_id();
    store
        .peer_governance()
        .merge_verified_closure(local, peer, &operations)
        .unwrap();
    let frontier = store
        .peer_governance()
        .snapshot(local, peer)
        .unwrap()
        .map(|snapshot| snapshot.frontier);
    AccountViewPeerGovernanceEvidence {
        peer_account: peer,
        frontier,
        operations,
        manifests: Vec::new(),
    }
}

/// The uncached computation is the oracle each cached context must equal.
fn assert_matches_oracle(
    contexts: &BTreeMap<AccountId, std::sync::Arc<PeerContext>>,
    peers: &[AccountViewPeerGovernanceEvidence],
) {
    for peer in peers {
        assert_eq!(
            *contexts[&peer.peer_account],
            peer_context(peer).unwrap(),
            "the cached context differs from the uncached oracle"
        );
    }
}

/// MEDIUM: a per-peer refresh validates and caches its one peer without dropping every other
/// peer's context, so the next full fold revalidates none of them.
#[test]
fn a_per_peer_rebuild_keeps_every_other_peers_context() {
    hub_store::take_peer_context_validations_for_test();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([1; 32]);
    let mut entropy = OsEntropy;
    let mut peers = Vec::new();
    for marker in 0..2u8 {
        let root = AccountMnemonic::generate(&mut entropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker + 30; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        peers.push(peer_evidence(&store, local, &root, vec![authorization]));
    }
    let full = build_peer_contexts(&store, local, &peers).unwrap();
    assert_eq!(hub_store::take_peer_context_validations_for_test(), 2);

    // The per-peer refresh builds the context of the peer it rebuilt, without retaining only
    // the peers of its one-element slice.
    let one = build_peer_contexts_without_retaining(&store, local, &peers[..1]).unwrap();
    assert_eq!(one.len(), 1);

    let again = build_peer_contexts(&store, local, &peers).unwrap();
    assert_eq!(again, full);
    assert_eq!(
        hub_store::take_peer_context_validations_for_test(),
        0,
        "a per-peer rebuild must not evict another peer's validated context"
    );
}

#[test]
fn a_rebuild_revalidates_only_the_peer_whose_governance_changed() {
    hub_store::take_peer_context_validations_for_test();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([1; 32]);
    let mut entropy = OsEntropy;
    let mut peers = Vec::new();
    let mut roots = Vec::new();
    for marker in 0..2u8 {
        let root = AccountMnemonic::generate(&mut entropy)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([marker + 10; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        peers.push(peer_evidence(&store, local, &root, vec![authorization]));
        roots.push(root);
    }

    let first = build_peer_contexts(&store, local, &peers).unwrap();
    assert_eq!(first.len(), 2);
    assert_matches_oracle(&first, &peers);
    assert_eq!(hub_store::take_peer_context_validations_for_test(), 2);
    let second = build_peer_contexts(&store, local, &peers).unwrap();
    assert_eq!(
        second, first,
        "an unchanged evidence set reuses each context"
    );
    assert_matches_oracle(&second, &peers);
    assert_eq!(
        hub_store::take_peer_context_validations_for_test(),
        0,
        "no peer is re-validated while its evidence is unchanged"
    );

    // One peer gains a device: only that peer's context is validated again.
    let root = &roots[0];
    let device = DeviceKeyBundle::generate(2, &mut entropy).unwrap();
    let first_head = peers[0].operations[0].unsigned.governance_op_id;
    let authorization = root
        .authorize_device(
            &device,
            IrohEndpointId::from_bytes([20; 32]),
            GovernanceRefs::new(vec![first_head]).unwrap(),
            1,
        )
        .unwrap();
    peers[0] = peer_evidence(
        &store,
        local,
        root,
        vec![peers[0].operations[0].clone(), authorization],
    );
    let third = build_peer_contexts(&store, local, &peers).unwrap();
    assert_eq!(third.len(), 2);
    assert_matches_oracle(&third, &peers);
    assert_eq!(hub_store::take_peer_context_validations_for_test(), 1);
    assert_ne!(
        third[&peers[0].peer_account],
        second[&peers[0].peer_account]
    );
    assert_eq!(
        third[&peers[1].peer_account], second[&peers[1].peer_account],
        "the unchanged peer keeps its context"
    );
}
