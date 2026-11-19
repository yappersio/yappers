//! M-A: the re-sync worker auto-accepts a crossed request only while this account's own
//! outgoing request is live and no later block superseded it.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId},
    manifest::ManifestProofBytes,
    wire::{ContactState, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_store::InitialIdentity;
use hub_viewbase::validate_complete_governance;
use tempfile::TempDir;

use crate::{CurrentManifestAuthority, HubApp, SettleWait};

const ALICE_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct CrossingAccount {
    mnemonic: AccountMnemonic,
    _directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: HubCard,
}

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: GovernanceEnvelope,
    endpoint_secret: IrohEndpointSecret,
}

impl AccountFixture {
    fn new(words: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(words)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(9); 32]);
        let endpoint_id = IrohEndpointId::from_bytes(
            *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
                .public()
                .as_bytes(),
        );
        let authorization = root
            .authorize_device(
                &device,
                endpoint_id,
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        Self {
            root,
            device,
            authorization,
            endpoint_secret,
        }
    }
}

fn install_initial_account(
    app: &HubApp,
    account: &AccountFixture,
    words: &str,
    password_text: &str,
    marker: u8,
) {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let password = VaultPassword::new(password_text);
    let root_vault =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(marker + 1))
            .unwrap();
    let device_vault = VaultRecord::seal_device_password(
        account.root.account_id(),
        &account.device,
        &account.endpoint_secret,
        &password,
        &mut PatternEntropy(marker + 2),
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(root_vault, device_vault, account.authorization.clone()).unwrap(),
        )
        .unwrap();
    let governance = validate_complete_governance(
        account.root.account_id(),
        std::slice::from_ref(&account.authorization),
    )
    .unwrap();
    let manifest = governance.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, std::slice::from_ref(&account.authorization))
        .unwrap();
    app.persist_validated_manifest(&catalog, manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view(account.root.account_id()).unwrap();
}

fn hub_card(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    authority: &CurrentManifestAuthority,
) -> HubCard {
    let proof = ManifestProofBytes::new(
        encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(authority.manifest().clone()))
                .expect("canonical manifest fixture"),
            governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                authority.operations().to_vec(),
            )
            .unwrap(),
            checkpoint: None,
        })
        .unwrap(),
    )
    .unwrap();
    device
        .sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: authority
                .manifest()
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| {
                    entry.device_id == device.device_id()
                        && entry.device_generation == device.generation()
                })
                .unwrap()
                .iroh_endpoint_id,
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: Some(proof),
        })
        .unwrap()
}

fn local_account(words: &str, password_text: &str, marker: u8) -> CrossingAccount {
    let fixture = AccountFixture::new(words, marker);
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_initial_account(&app, &fixture, words, password_text, marker);
    let account_id = fixture.root.account_id();
    let device = Arc::new(fixture.device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let mnemonic = AccountMnemonic::import(words).unwrap();
    crate::friend_test_support::install_local(&app, &mnemonic, &device, authority.operations());
    let card = hub_card(account_id, &device, &authority);
    app.install_local_hub_card(&card, 1_000).unwrap();
    CrossingAccount {
        mnemonic,
        _directory: temp,
        app,
        account_id,
        device,
        authority,
        card,
    }
}

struct Crossing {
    alice: CrossingAccount,
    bob: CrossingAccount,
    outgoing_created_at: u64,
}

/// Alice's request to Bob stays unanswered; Bob then requests Alice. With `block_after`,
/// Alice blocks and unblocks Bob between the two, which supersedes her consent.
fn crossing(block_after: bool) -> Crossing {
    for attempt in 0..16u8 {
        if let Some(crossing) = crossing_attempt(block_after, attempt) {
            return crossing;
        }
    }
    panic!("no crossing fixture whose peer request sorts after the own request");
}

/// One fresh pair of accounts. The pair shows one pending contact -- the greatest request
/// node -- so this returns `None` unless Bob's request sorts after Alice's unanswered one.
fn crossing_attempt(block_after: bool, attempt: u8) -> Option<Crossing> {
    let now = hub_core::time::unix_now_ms_saturating();
    let marker = attempt.wrapping_mul(4);
    let alice = local_account(ALICE_WORDS, "crossed-alice", 201u8.wrapping_add(marker));
    let bob = local_account(BOB_WORDS, "crossed-bob", 221u8.wrapping_add(marker));
    for account in [&alice, &bob] {
        crate::friend_test_support::publish_own_discovery(
            account.app.store(),
            &account.device,
            &account.card,
            now - 20_000,
        );
    }
    for (local, peer) in [(&alice, &bob), (&bob, &alice)] {
        crate::friend_test_support::install_peer(
            &local.app,
            &peer.mnemonic,
            &peer.device,
            peer.authority.operations(),
        );
        crate::friend_test_support::know_peer(&local.app, &peer.app);
    }
    let created_at = now - 10_000;
    let outgoing = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            created_at,
            &mut PatternEntropy(231u8.wrapping_add(attempt)),
        )
        .unwrap();
    if block_after {
        alice
            .app
            .friend_private_decisions()
            .block(alice.device.as_ref(), bob.account_id, now - 5_000)
            .unwrap();
        alice
            .app
            .friend_private_decisions()
            .unblock(alice.device.as_ref(), bob.account_id, now - 4_000)
            .unwrap();
    }
    let request = bob
        .app
        .friend_authoring()
        .request(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            &alice.card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            now - 1_000,
            &mut PatternEntropy(240u8.wrapping_add(attempt)),
        )
        .unwrap();
    if request.node <= outgoing.node {
        return None;
    }
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &request.request,
        bob.authority.operations(),
        now,
    )
    .unwrap();
    Some(Crossing {
        alice,
        bob,
        outgoing_created_at: created_at,
    })
}

fn pending_inbound(crossing: &Crossing) -> hub_core::account_view::AccountViewCheckpoint {
    let (view, _) = crossing
        .alice
        .app
        .friend_view(crossing.alice.account_id, SettleWait::Wait)
        .unwrap();
    let contact = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == crossing.bob.account_id)
        .expect("the peer's request is the contact");
    assert_eq!(contact.state, ContactState::PENDING);
    assert!(contact.is_pending_inbound());
    view.checkpoint().clone()
}

/// A request months old is no consent: the peer's new request stays for the person to answer.
#[tokio::test]
async fn a_stale_own_request_does_not_auto_accept_a_crossing_request() {
    let crossing = crossing(false);
    let checkpoint = pending_inbound(&crossing);
    let later = hub_core::time::unix_now_ms_saturating()
        .saturating_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
        .saturating_add(60_000);
    assert!(
        crate::friend_resync::scan::crossed_request(
            &crossing.alice.app,
            &checkpoint,
            crossing.alice.account_id,
            crossing.bob.account_id,
            later,
        )
        .unwrap()
        .is_none(),
        "an expired own request is no consent"
    );
}

/// A block between the two requests supersedes the old consent, even after the unblock.
#[tokio::test]
async fn a_block_supersedes_a_crossing_own_request() {
    let crossing = crossing(true);
    let checkpoint = pending_inbound(&crossing);
    let intervals = crossing
        .alice
        .app
        .store()
        .account_block_intervals(crossing.alice.account_id, crossing.bob.account_id)
        .unwrap();
    assert!(
        intervals
            .iter()
            .any(|interval| interval.blocked_at_ms > crossing.outgoing_created_at),
        "the fixture records a block after the own request"
    );
    assert!(
        crate::friend_resync::scan::crossed_request(
            &crossing.alice.app,
            &checkpoint,
            crossing.alice.account_id,
            crossing.bob.account_id,
            hub_core::time::unix_now_ms_saturating(),
        )
        .unwrap()
        .is_none(),
        "a later block supersedes the own request"
    );
}
