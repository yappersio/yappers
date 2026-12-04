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
    // A block after the own request must leave that request outside the skew window of the
    // later unblock; otherwise the allowance would revive its old consent.
    let created_at = if block_after {
        now - 600_000
    } else {
        now - 10_000
    };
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
            .block(alice.device.as_ref(), bob.account_id, now - 300_000)
            .unwrap();
        alice
            .app
            .friend_private_decisions()
            .unblock(alice.device.as_ref(), bob.account_id, now - 200_000)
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

struct Renewal {
    alice: CrossingAccount,
    bob: CrossingAccount,
    old_incoming: hub_core::ids::FriendRequestId,
    boundary_ms: u64,
}

/// Alice blocks and unblocks Bob before any request; Bob's old request is created before the
/// block but reaches Alice only afterwards, as an offline device's would. Alice then renews
/// with a request of her own.
fn renewal() -> Renewal {
    let now = hub_core::time::unix_now_ms_saturating();
    let alice = local_account(ALICE_WORDS, "renewal-alice", 151);
    let bob = local_account(BOB_WORDS, "renewal-bob", 141);
    for account in [&alice, &bob] {
        crate::friend_test_support::publish_own_discovery(
            account.app.store(),
            &account.device,
            &account.card,
            now - 40_000,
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
    let blocked_at = now - 1_300_000;
    let unblocked_at = now - 900_000;
    // Signed before the block, admitted only after the renewal: the block never saw it, and
    // the request is more than the skew window older than the unblock.

    let old = bob
        .app
        .friend_authoring()
        .request(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            &alice.card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            blocked_at - 1_000,
            &mut PatternEntropy(81),
        )
        .unwrap();
    alice
        .app
        .friend_private_decisions()
        .block(alice.device.as_ref(), bob.account_id, blocked_at)
        .unwrap();
    alice
        .app
        .friend_private_decisions()
        .unblock(alice.device.as_ref(), bob.account_id, unblocked_at)
        .unwrap();
    let _renewed = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            unblocked_at - 4 * 60 * 1_000,
            &mut PatternEntropy(91),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &old.request,
        bob.authority.operations(),
        now,
    )
    .unwrap();
    let boundary_ms = unblocked_at;
    Renewal {
        alice,
        bob,
        old_incoming: old.request_id,
        boundary_ms,
    }
}

/// REL-07: a renewal after a block and unblock pairs only with a request of its own request
/// generation. The old incoming request that arrived from an offline device during the block
/// is no longer consent, while a request made after the unblock still crosses.
#[tokio::test]
async fn a_renewed_request_does_not_pair_with_a_pre_unblock_request() {
    let renewal = renewal();
    let alice = &renewal.alice;
    let bob = &renewal.bob;
    let (view, _) = alice
        .app
        .friend_view(alice.account_id, SettleWait::Wait)
        .unwrap();
    let checkpoint = view.checkpoint().clone();
    let now = renewal.boundary_ms + 2_000;
    assert!(
        crate::friend_resync::scan::crossed_request(
            &alice.app,
            &checkpoint,
            alice.account_id,
            bob.account_id,
            now,
        )
        .unwrap()
        .is_none(),
        "the old incoming request ({:?}) is from the ended generation",
        renewal.old_incoming
    );

    let fresh = bob
        .app
        .friend_authoring()
        .request_with_work(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            &alice.card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            None,
            true,
            renewal.boundary_ms + 1_500,
            &mut PatternEntropy(231),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &fresh.request,
        bob.authority.operations(),
        now,
    )
    .unwrap();
    let (view, _) = alice
        .app
        .friend_view(alice.account_id, SettleWait::Wait)
        .unwrap();
    let paired = crate::friend_resync::scan::crossed_request(
        &alice.app,
        view.checkpoint(),
        alice.account_id,
        bob.account_id,
        now,
    )
    .unwrap()
    .expect("requests made after the unblock cross");
    assert_eq!(paired.0, fresh.request_id);
}

/// The peer's clock four minutes behind signs a fresh request before the unblock by its own
/// clock. It is hidden behind this account's newer outgoing row, but it is still in the skew
/// window, so resync must find and pair it rather than leave the crossing open.
#[tokio::test]
async fn a_four_minute_slow_peer_request_after_an_unblock_still_crosses() {
    let renewal = renewal();
    let now = renewal.boundary_ms + 2_000;
    let fresh = renewal
        .bob
        .app
        .friend_authoring()
        .request_with_work(
            renewal.bob.device.as_ref(),
            renewal.bob.authority.clone(),
            &renewal.bob.card,
            &renewal.alice.card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            None,
            true,
            renewal.boundary_ms - 3 * 60 * 1_000,
            &mut PatternEntropy(251),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &renewal.alice.app,
        &renewal.alice.device,
        &fresh.request,
        renewal.bob.authority.operations(),
        now,
    )
    .unwrap();
    let (view, _) = renewal
        .alice
        .app
        .friend_view(renewal.alice.account_id, SettleWait::Wait)
        .unwrap();
    let paired = crate::friend_resync::scan::crossed_request(
        &renewal.alice.app,
        view.checkpoint(),
        renewal.alice.account_id,
        renewal.bob.account_id,
        now,
    )
    .unwrap()
    .expect("a request inside the skew window crosses");
    assert_eq!(paired.0, fresh.request_id);
}

fn finalized_authority(
    carrier: &hub_core::sender_authority::ArtifactAuthorityCarrier,
    plan: &hub_core::sender_authority::ArtifactAuthorityPagePlan,
) -> hub_core::sender_authority::FinalizedArtifactAuthorityEvidence {
    let mut sequence =
        hub_core::sender_authority::ArtifactAuthorityPageSequence::new(carrier).unwrap();
    plan.for_each_page(|page| sequence.accept_page(page).unwrap())
        .unwrap();
    sequence.accept_eof().unwrap();
    sequence.finalize().unwrap()
}

fn accepted_by_peer(app: &HubApp, local: AccountId, peer: AccountId) -> bool {
    let (view, _) = app.friend_view(local, SettleWait::Wait).unwrap();
    view.checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .any(|contact| contact.peer_account == peer && contact.state == ContactState::ACCEPTED)
}

/// Two requests made after the same unblock are one generation: they still cross and settle
/// as one friendship, the way two fresh requests do without a block.
#[tokio::test]
async fn two_fresh_requests_after_an_unblock_still_merge() {
    let now = hub_core::time::unix_now_ms_saturating();
    let alice = local_account(ALICE_WORDS, "fresh-crossed-alice", 201);
    let bob = local_account(BOB_WORDS, "fresh-crossed-bob", 221);
    for account in [&alice, &bob] {
        crate::friend_test_support::publish_own_discovery(
            account.app.store(),
            &account.device,
            &account.card,
            now - 40_000,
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
    alice
        .app
        .friend_private_decisions()
        .block(alice.device.as_ref(), bob.account_id, now - 20_000)
        .unwrap();
    alice
        .app
        .friend_private_decisions()
        .unblock(alice.device.as_ref(), bob.account_id, now - 10_000)
        .unwrap();

    let _from_alice = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            now - 1_000,
            &mut PatternEntropy(241),
        )
        .unwrap();
    let from_bob = bob
        .app
        .friend_authoring()
        .request(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            &alice.card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            now - 500,
            &mut PatternEntropy(242),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &from_bob.request,
        bob.authority.operations(),
        now,
    )
    .unwrap();

    let (view, _) = alice
        .app
        .friend_view(alice.account_id, SettleWait::Wait)
        .unwrap();
    let (request_id, requested) = crate::friend_resync::scan::crossed_request(
        &alice.app,
        view.checkpoint(),
        alice.account_id,
        bob.account_id,
        now,
    )
    .unwrap()
    .expect("the fresh requests cross");
    assert_eq!(request_id, from_bob.request_id);
    let accepted = alice
        .app
        .friend_authoring()
        .accept_resync(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            bob.account_id,
            request_id,
            requested,
            None,
            now + 1,
            &mut PatternEntropy(243),
        )
        .unwrap();
    let decision = hub_net::FriendControlBody::decision(accepted.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    let ingress = crate::FriendRequestIngress::new_with_authority(
        Arc::clone(&bob.app),
        Arc::clone(&bob.device),
        bob.authority.clone(),
    )
    .unwrap();
    ingress
        .receive_from_mailbox_with_finalized_authority(decision, &authority)
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();

    assert!(accepted_by_peer(
        &alice.app,
        alice.account_id,
        bob.account_id
    ));
    assert!(accepted_by_peer(&bob.app, bob.account_id, alice.account_id));
    assert_eq!(
        from_bob.request_id,
        alice
            .app
            .friend_view(alice.account_id, SettleWait::Wait)
            .unwrap()
            .0
            .checkpoint()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .find(|contact| contact.peer_account == bob.account_id)
            .and_then(|contact| contact.request_id)
            .expect("the friendship keeps a request identity"),
        "the accepted request is the peer's fresh one"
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

fn contact_of(
    app: &HubApp,
    local: AccountId,
    peer: AccountId,
) -> Option<hub_core::view::ContactView> {
    let (view, _) = app.friend_view(local, SettleWait::Wait).unwrap();
    view.checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .cloned()
}

/// Claim 5 (external review): the requests crossed, Alice accepted Bob's by hand, and her own
/// request stayed unanswered. Removing Bob a few seconds later -- inside the clock-skew window
/// of her own request -- must not bring that request back as pending, and it is no consent
/// for Bob's next request either: that one waits for Alice to answer.
#[tokio::test]
async fn removing_a_friend_after_a_crossing_leaves_no_pending_own_request() {
    let crossing = crossing(false);
    let Crossing { alice, bob, .. } = &crossing;
    let now = hub_core::time::unix_now_ms_saturating();
    let checkpoint = pending_inbound(&crossing);
    let (bob_request, _) = crate::friend_resync::scan::crossed_request(
        &alice.app,
        &checkpoint,
        alice.account_id,
        bob.account_id,
        now,
    )
    .unwrap()
    .expect("the requests cross");
    alice
        .app
        .friend_authoring()
        .accept(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            bob.account_id,
            bob_request,
            now + 100,
            &mut PatternEntropy(250),
        )
        .unwrap();
    assert!(accepted_by_peer(
        &alice.app,
        alice.account_id,
        bob.account_id
    ));

    let ended = alice
        .app
        .friend_private_decisions()
        .remove_friend(alice.device.as_ref(), bob.account_id, now + 1_000)
        .unwrap();
    assert!(!ended.is_empty());
    let contact = contact_of(&alice.app, alice.account_id, bob.account_id);
    assert!(
        contact
            .as_ref()
            .is_none_or(|contact| contact.state != ContactState::PENDING),
        "the removal revived the own crossed request as pending: {contact:?}"
    );

    // Bob asks again with a fresh request (his device never heard of the friendship); Alice's
    // old request is no consent for it.
    let again = bob
        .app
        .friend_authoring()
        .request_with_work(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            &alice.card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            None,
            true,
            now + 2_000,
            &mut PatternEntropy(251),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &again.request,
        bob.authority.operations(),
        now + 2_001,
    )
    .expect("Bob's renewed request is a new one");
    let (view, _) = alice
        .app
        .friend_view(alice.account_id, SettleWait::Wait)
        .unwrap();
    assert!(
        crate::friend_resync::scan::crossed_request(
            &alice.app,
            view.checkpoint(),
            alice.account_id,
            bob.account_id,
            now + 3_000,
        )
        .unwrap()
        .is_none(),
        "the removed friend's new request was auto-accepted on the old consent"
    );
}

/// Hostile audit of land/c2 (B2.4, review MAJOR 1): a re-sync answer is latest-state per
/// friend with or without the requester's older events. A friend asking again and again, with
/// no history for this device to carry, leaves one answer pending, never one per ask.
#[tokio::test]
async fn repeated_history_less_resync_answers_leave_one_pending() {
    let crossing = crossing(false);
    let checkpoint = pending_inbound(&crossing);
    let (alice, bob) = (&crossing.alice, &crossing.bob);
    let now = hub_core::time::unix_now_ms_saturating();
    let (request_id, requested) = crate::friend_resync::scan::crossed_request(
        &alice.app,
        &checkpoint,
        alice.account_id,
        bob.account_id,
        now,
    )
    .unwrap()
    .expect("the fresh requests cross");
    let answers: Vec<hub_core::ids::DeliveryId> = (0..6u8)
        .map(|round| {
            alice
                .app
                .friend_authoring()
                .accept_resync(
                    alice.device.as_ref(),
                    alice.authority.clone(),
                    &alice.card,
                    bob.account_id,
                    request_id,
                    requested.clone(),
                    None,
                    now + 1 + u64::from(round),
                    &mut PatternEntropy(40 + 30 * round),
                )
                .unwrap()
                .delivery
                .envelope
                .delivery_id
        })
        .collect();
    let state = |id| {
        alice
            .app
            .store()
            .outbox()
            .status(id)
            .unwrap()
            .unwrap()
            .state
    };
    for replaced in &answers[..answers.len() - 1] {
        assert_eq!(state(*replaced), hub_store::OutboxState::Cancelled);
    }
    assert_eq!(
        state(*answers.last().unwrap()),
        hub_store::OutboxState::Pending
    );
}
