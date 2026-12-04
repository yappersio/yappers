//! Focused coverage for `HubCardRepository::put_bootstrap_contact`, the
//! crate-public persistence primitive for proofless peer HubCards whose
//! authority was derived from a bounded governance bootstrap closure
//! (ADR 0032). Authority is verified before persistence; the closure is stored
//! as detached authority and no self-account card may be stored this way.

use hub_core::{
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId},
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, CryptographicallyVerifiedHubCard, DeviceKeyBundle, EntropyError,
    EntropySource, RootSigningKey, verify_hub_card,
};
use hub_store::{HubCardPutOutcome, HubCardStoreError, Store};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, reduce_governance};

const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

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

struct PeerFixture {
    root: RootSigningKey,
    governance: Vec<GovernanceEnvelope>,
    validated: ValidatedManifest,
    verified_card: CryptographicallyVerifiedHubCard,
}

impl PeerFixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(PEER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = device(10);

        let authorize = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([40; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance = vec![authorize];
        let manifest = reduce_governance(root.account_id(), &governance)
            .unwrap()
            .manifest
            .unwrap();
        // Proofless HubCard: authority must arrive via bootstrap closure.
        let card = device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 0,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([40; 32]),
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
            })
            .unwrap();
        let verified_card =
            verify_hub_card(&card, &hub_crypto::TestValidatedManifest(&manifest)).unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &governance).unwrap();
        let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
        Self {
            root,
            governance,
            validated,
            verified_card,
        }
    }

    fn peer_account(&self) -> AccountId {
        self.root.account_id()
    }
}

#[test]
fn put_bootstrap_contact_persists_proofless_peer_card_idempotently() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = PeerFixture::new();
    let local_account = AccountId::from_bytes([9; 32]);

    let inserted = store
        .hub_cards()
        .put_bootstrap_contact(
            local_account,
            &fixture.validated,
            &fixture.verified_card,
            &fixture.governance,
        )
        .unwrap();
    assert_eq!(inserted, HubCardPutOutcome::Inserted);

    let snapshot = store
        .hub_cards()
        .current(fixture.peer_account())
        .unwrap()
        .expect("proofless peer card is retrievable after bootstrap import");
    let stored_card = snapshot
        .cards()
        .first()
        .expect("current snapshot exposes the stored route");
    assert_eq!(stored_card.unsigned.account_id, fixture.peer_account());
    assert!(stored_card.unsigned.inline_manifest_proof.is_none());

    let repeated = store
        .hub_cards()
        .put_bootstrap_contact(
            local_account,
            &fixture.validated,
            &fixture.verified_card,
            &fixture.governance,
        )
        .unwrap();
    assert_eq!(repeated, HubCardPutOutcome::AlreadyPresent);

    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .hub_cards()
            .current(fixture.peer_account())
            .unwrap()
            .unwrap()
            .cards()
            .first(),
        Some(fixture.verified_card.card())
    );
}

#[test]
fn put_bootstrap_contact_rejects_self_account_card() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = PeerFixture::new();

    let error = store
        .hub_cards()
        .put_bootstrap_contact(
            fixture.peer_account(),
            &fixture.validated,
            &fixture.verified_card,
            &fixture.governance,
        )
        .unwrap_err();
    assert!(matches!(error, HubCardStoreError::AuthorityMismatch));
}

/// A peer's history, then the same history pruned below a checkpoint, each with a proofless
/// card of the one device that stays: (older manifest, its whole closure, card) and (current
/// manifest, the checkpoint-rooted closure, card).
type PeerCardAt = (
    ValidatedManifest,
    Vec<GovernanceEnvelope>,
    CryptographicallyVerifiedHubCard,
);

struct PrunedPeer {
    root: RootSigningKey,
    /// The whole history in the order it was signed: the first device's authorization, then
    /// forty (authorize, remove) pairs of other devices.
    chain: Vec<GovernanceEnvelope>,
    /// The forty other devices, in pairing order.
    others: Vec<hub_core::ids::DeviceId>,
    older: PeerCardAt,
    current: PeerCardAt,
}

const PEER_ENDPOINT: [u8; 32] = [40; 32];

/// The card of the first device under the manifest `governance` reduces to.
fn card_at(account: AccountId, governance: Vec<GovernanceEnvelope>) -> PeerCardAt {
    let device = device(10);
    let endpoint = IrohEndpointId::from_bytes(PEER_ENDPOINT);
    let mut governance = governance;
    governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let manifest = hub_viewbase::validate_complete_governance(account, &governance)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let card = device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            rotation_epoch: 0,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: endpoint,
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: None,
        })
        .unwrap();
    let verified = verify_hub_card(&card, &hub_crypto::TestValidatedManifest(&manifest)).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &governance).unwrap();
    (
        catalog.validated_manifest(manifest.manifest_id).unwrap(),
        governance,
        verified,
    )
}

fn pruned_peer() -> PrunedPeer {
    let root = AccountMnemonic::import(PEER_MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account = root.account_id();
    let device = device(10);
    let endpoint = IrohEndpointId::from_bytes(PEER_ENDPOINT);
    let mut chain = vec![
        root.authorize_device(
            &device,
            endpoint,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap(),
    ];
    let mut others = Vec::new();
    let mut head = chain[0].unsigned.governance_op_id;
    let mut height = 0;
    for marker in 0..40_u8 {
        let other = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [
                    [100 + marker; 32],
                    [150 + marker; 32],
                    [200 + marker / 2; 32],
                ],
                index: 0,
            },
        )
        .unwrap();
        height += 1;
        let authorize = root
            .authorize_device(
                &other,
                IrohEndpointId::from_bytes(*other.signing_key().public_key().as_bytes()),
                GovernanceRefs::new(vec![head]).unwrap(),
                height,
            )
            .unwrap();
        height += 1;
        let revoke = root
            .revoke_device(
                other.device_id(),
                1,
                0,
                None,
                GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
                height,
            )
            .unwrap();
        head = revoke.unsigned.governance_op_id;
        others.push(other.device_id());
        chain.push(authorize);
        chain.push(revoke);
    }
    let older = card_at(account, chain.clone());
    let mut governance = chain.clone();
    governance.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = hub_viewbase::validate_complete_governance(account, &governance).unwrap();
    let parts = hub_viewbase::sign_governance_checkpoint(&root, &complete).unwrap();
    let last = parts.last().unwrap();
    let seen = device
        .signing_key()
        .sign_checkpoint_seen(
            &hub_core::governance::GovernanceCheckpointSeenPayload {
                version: WireVersion::new(),
                account_id: account,
                device_id: device.device_id(),
                device_generation: device.generation(),
                checkpoint_id: last.unsigned.governance_op_id,
                ext: Default::default(),
            },
            GovernanceRefs::new(vec![last.unsigned.governance_op_id]).unwrap(),
            last.unsigned.id_body.logical_height + 1,
        )
        .unwrap();
    let mut pruned = parts.clone();
    pruned.push(seen);
    let current = card_at(account, pruned);
    assert!(current.1.len() < older.1.len());
    PrunedPeer {
        root,
        chain,
        others,
        older,
        current,
    }
}

/// A peer card store that keeps a peer's card under its older, whole-history manifest takes
/// that peer's refresh under its checkpoint-rooted (pruned) closure as an advance, not a lineage
/// conflict, and the refresh becomes current; offered the other way round, the older card is a
/// rollback.
#[test]
fn a_pruned_peer_closure_advances_over_its_older_manifest_card() {
    let local_account = AccountId::from_bytes([9; 32]);
    let PrunedPeer {
        root,
        older,
        current,
        ..
    } = pruned_peer();
    let account = root.account_id();
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let cards = store.hub_cards();
    assert_eq!(
        cards
            .put_bootstrap_contact(local_account, &older.0, &older.2, &older.1)
            .unwrap(),
        HubCardPutOutcome::Inserted
    );
    cards
        .put_bootstrap_contact(local_account, &current.0, &current.2, &current.1)
        .unwrap();
    let snapshot = cards.current(account).unwrap().unwrap();
    assert_eq!(snapshot.manifest(), current.0.manifest());
    assert_eq!(snapshot.cards().first(), Some(current.2.card()));
    // Reopened, the stored authorities still order the same way.
    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        store
            .hub_cards()
            .current(account)
            .unwrap()
            .unwrap()
            .manifest(),
        current.0.manifest()
    );

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .hub_cards()
        .put_bootstrap_contact(local_account, &current.0, &current.2, &current.1)
        .unwrap();
    assert!(matches!(
        store
            .hub_cards()
            .put_bootstrap_contact(local_account, &older.0, &older.2, &older.1),
        Err(HubCardStoreError::ManifestLineageRollback)
    ));
}

/// A store holding `fork`'s card takes the pruned closure's `current` card as a lineage
/// conflict, not an advance over it; a store holding `current` refuses `fork`.
fn assert_conflicted(local_account: AccountId, fork: &PeerCardAt, current: &PeerCardAt) {
    let put = |store: &Store, card: &PeerCardAt| {
        store
            .hub_cards()
            .put_bootstrap_contact(local_account, &card.0, &card.2, &card.1)
    };
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    put(&store, fork).unwrap();
    let outcome = put(&store, current);
    assert!(
        matches!(outcome, Err(HubCardStoreError::ManifestLineageConflicted)),
        "{outcome:?}"
    );

    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    put(&store, current).unwrap();
    assert!(put(&store, fork).is_err());
}

/// m1: a card under a manifest the pruned closure no longer reaches orders below its base only
/// when the covered history derived it. A fork the root signed is still a conflict: one that
/// authorized a device the main line never had (its generation below the base count), and one
/// at the base's own count over other heads.
#[test]
fn a_fork_below_a_pruned_peer_closure_base_stays_conflicted() {
    let local_account = AccountId::from_bytes([9; 32]);
    let peer = pruned_peer();
    let account = peer.root.account_id();

    // Twenty pairings in, the fork authorizes a device the main line never had.
    let stranger = device(60);
    let fork_head = &peer.chain[40];
    let mut fork = peer.chain[..41].to_vec();
    fork.push(
        peer.root
            .authorize_device(
                &stranger,
                IrohEndpointId::from_bytes(*stranger.signing_key().public_key().as_bytes()),
                GovernanceRefs::new(vec![fork_head.unsigned.governance_op_id]).unwrap(),
                fork_head.unsigned.id_body.logical_height + 1,
            )
            .unwrap(),
    );
    let unknown_device = card_at(account, fork);
    assert!(
        unknown_device.0.manifest().id_body.generation < peer.older.0.manifest().id_body.generation
    );
    assert_conflicted(local_account, &unknown_device, &peer.current);

    // The last removal signed again over the same parents (another removal time): the same
    // devices at the base's own count, over other heads.
    let last_authorize = &peer.chain[79];
    let mut fork = peer.chain[..80].to_vec();
    fork.push(
        peer.root
            .revoke_device_with_lanes(
                peer.others[39],
                1,
                0,
                None,
                hub_core::relationship_smt::RelationshipLaneMap::from_heads(&[])
                    .unwrap()
                    .root(),
                None,
                GovernanceRefs::new(vec![last_authorize.unsigned.governance_op_id]).unwrap(),
                last_authorize.unsigned.id_body.logical_height + 1,
                2,
            )
            .unwrap(),
    );
    let other_heads = card_at(account, fork);
    assert_eq!(
        other_heads.0.manifest().id_body.generation,
        peer.older.0.manifest().id_body.generation
    );
    assert_ne!(other_heads.0.manifest(), peer.older.0.manifest());
    assert_conflicted(local_account, &other_heads, &peer.current);
}

fn device(marker: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[marker; 32], [marker + 1; 32], [marker + 2; 32]],
            index: 0,
        },
    )
    .unwrap()
}
