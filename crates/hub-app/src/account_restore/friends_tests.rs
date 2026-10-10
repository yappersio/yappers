//! Friend-assisted restore: the lookup schedule, the restoring side's admission, privacy-mode
//! hints, and, over two accepted friends, the grant hand-out and the evidence-only lookups.
//! The two-friend fixture is a trimmed copy of `profile_publication::tests`' own, per the
//! convention of copying rather than sharing across sibling test modules.

use super::*;
use hub_core::{
    friend::{FriendDisplayName, FriendPacketBody},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::MailboxInboxId,
    manifest::{DirectAddresses, ManifestProofBytes, RelayUrls},
    wire::FriendSubmissionSecret,
};
use hub_crypto::{
    AccountMnemonic, EntropyError, EntropySource, IrohEndpointSecret, RootSigningKey, VaultRecord,
};
use hub_net::{FriendControlBody, short_code_registry::MemoryShortCodeRegistry};
use hub_store::{InitialIdentity, OutboxDelivery};
use hub_viewbase::validate_complete_governance;
use std::{
    sync::atomic::{AtomicUsize, Ordering as AtomicOrdering},
    time::Duration,
};
use tempfile::TempDir;

use crate::{
    AccountContactState, CurrentManifestAuthority, FriendPacketIngress, FriendRequestIngress,
    HubApp,
};

const ALICE_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

fn peer(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn endpoint_id(seed: u8) -> IrohEndpointId {
    IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&[seed; 32])
            .public()
            .as_bytes(),
    )
}

fn secrets(words: &str) -> RestoreRendezvousSecrets {
    AccountMnemonic::import(words)
        .unwrap()
        .derive_restore_rendezvous()
        .unwrap()
}

// -- The lookup schedule --

/// A probe happens only when admitted, and each empty lookup doubles the wait, across a
/// restart: the waits are kept on disk with the run of empty lookups.
#[test]
fn a_lookup_waits_and_backs_off_across_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let start = 1_000_000;
    let mut schedule = ProbeSchedule::load(directory.path(), start);
    assert!(schedule.admit(peer(1), start));
    assert!(
        !schedule.admit(peer(1), start + 1),
        "a second failed delivery does not look the friend up again"
    );
    schedule.record(peer(1), false);
    schedule.store(directory.path()).unwrap();

    let mut restarted = ProbeSchedule::load(directory.path(), start + 2);
    assert!(
        !restarted.admit(peer(1), start + PROBE_BASE_COOLDOWN_MS - 1),
        "a restart keeps the wait"
    );
    assert!(restarted.admit(peer(2), start + 2));
    let second = start + PROBE_BASE_COOLDOWN_MS;
    assert!(restarted.admit(peer(1), second));
    restarted.record(peer(1), false);
    restarted.store(directory.path()).unwrap();

    let mut restarted = ProbeSchedule::load(directory.path(), second + 1);
    assert!(
        !restarted.admit(peer(1), second + 2 * PROBE_BASE_COOLDOWN_MS - 1),
        "an empty lookup doubled the next wait, and the restart kept it"
    );
    let third = second + 2 * PROBE_BASE_COOLDOWN_MS;
    assert!(restarted.admit(peer(1), third));
    restarted.record(peer(1), true);
    assert!(!restarted.admit(peer(1), third + 4 * PROBE_BASE_COOLDOWN_MS - 1));
    let fourth = third + 4 * PROBE_BASE_COOLDOWN_MS;
    assert!(restarted.admit(peer(1), fourth));
    assert!(
        restarted.admit(peer(1), fourth + PROBE_BASE_COOLDOWN_MS),
        "a live locator found resets the wait to its base"
    );
}

#[test]
fn the_wait_starts_at_six_locator_lifetimes_and_stays_capped() {
    assert_eq!(PROBE_BASE_COOLDOWN_MS, 6 * RESTORE_LOCATOR_LIFETIME_MS);
    assert!(probe_cooldown(0) >= RESTORE_LOCATOR_LIFETIME_MS);
    assert_eq!(probe_cooldown(1), 2 * PROBE_BASE_COOLDOWN_MS);
    assert_eq!(probe_cooldown(u8::MAX), PROBE_MAX_COOLDOWN_MS);
    let mut schedule = ProbeSchedule::default();
    let mut now = 0;
    for _ in 0..10 {
        assert!(schedule.admit(peer(1), now));
        schedule.record(peer(1), false);
        now += PROBE_MAX_COOLDOWN_MS;
    }
}

#[test]
fn lookups_stay_within_the_window_budget() {
    let start = 5_000_000;
    let mut schedule = ProbeSchedule::default();
    let admitted = (0..=u8::MAX)
        .filter(|byte| schedule.admit(peer(*byte), start))
        .count();
    assert_eq!(admitted, MAX_PROBES_PER_WINDOW as usize);
    assert!(schedule.admit(peer(200), start + PROBE_WINDOW_MS));
}

#[test]
fn remembered_waits_stay_bounded() {
    let now_ms = 10_000_000;
    let remembered = |index: usize| {
        let mut id = [7; 32];
        id[..2].copy_from_slice(&u16::try_from(index).unwrap().to_be_bytes());
        AccountId::from_bytes(id)
    };
    let mut full = PROBES_MAGIC.to_vec();
    for index in 0..MAX_REMEMBERED_PROBES {
        full.extend_from_slice(remembered(index).as_bytes());
        full.extend_from_slice(&(now_ms + 1 + index as u64).to_be_bytes());
        full.push(1);
    }
    let mut schedule = ProbeSchedule::decode(&full, now_ms);
    assert_eq!(schedule.entries.len(), MAX_REMEMBERED_PROBES);
    assert!(schedule.admit(peer(1), now_ms));
    assert_eq!(schedule.entries.len(), MAX_REMEMBERED_PROBES);
    assert!(
        !schedule.entries.contains_key(&remembered(0)),
        "the wait ending first is forgotten first"
    );
    assert!(schedule.encode().len() <= MAX_PROBES_FILE_BYTES);
}

#[test]
fn an_unreadable_old_or_stretched_wait_file_is_tolerated() {
    let now_ms = 50_000_000;
    assert_eq!(
        ProbeSchedule::decode(b"not a schedule", now_ms),
        ProbeSchedule::default()
    );
    let mut version_one = b"HUBFRP1\0".to_vec();
    version_one.extend_from_slice(peer(3).as_bytes());
    version_one.extend_from_slice(&(now_ms + 1).to_be_bytes());
    assert_eq!(
        ProbeSchedule::decode(&version_one, now_ms),
        ProbeSchedule::default()
    );
    let mut stretched = PROBES_MAGIC.to_vec();
    stretched.extend_from_slice(peer(3).as_bytes());
    stretched.extend_from_slice(&u64::MAX.to_be_bytes());
    stretched.push(0);
    let mut torn = stretched.clone();
    torn.pop();
    assert_eq!(
        ProbeSchedule::decode(&torn, now_ms),
        ProbeSchedule::default()
    );
    let mut schedule = ProbeSchedule::decode(&stretched, now_ms);
    assert!(!schedule.admit(peer(3), now_ms + PROBE_BASE_COOLDOWN_MS - 1));
    assert!(
        schedule.admit(peer(3), now_ms + PROBE_BASE_COOLDOWN_MS),
        "a clock set back cannot stretch a wait"
    );
}

// -- Routes --

/// Privacy mode (relays only) publishes and sends relay-only hints: no IP address, in a
/// restore locator or in a holder hint.
#[test]
fn privacy_mode_hints_name_no_ip_address() {
    let addr = hub_net::endpoint_addr_from_hints(
        endpoint_id(3),
        &DirectAddresses::new(vec![
            hub_core::bounded::BoundedString::new("192.0.2.7:4433".to_owned()).unwrap(),
        ])
        .unwrap(),
        &RelayUrls::new(vec![
            hub_core::bounded::BoundedString::new("https://relay.example.org/".to_owned()).unwrap(),
        ])
        .unwrap(),
    )
    .unwrap();
    let (direct, relays) = hints_from_addr(&addr, EndpointMode::RelayOnly);
    assert!(direct.as_slice().is_empty());
    assert_eq!(relays.as_slice().len(), 1);
    let (direct, relays) = hints_from_addr(&addr, EndpointMode::Public);
    assert_eq!(direct.as_slice()[0].as_str(), "192.0.2.7:4433");
    assert_eq!(relays.as_slice().len(), 1);
}

// -- The restoring side --

fn locator(
    account: AccountId,
    nonce: [u8; 32],
    claimant: IrohEndpointId,
    issued_at_ms: u64,
) -> RestoreLocatorBody {
    RestoreLocatorBody {
        version: WireVersion::new(),
        account_id: account,
        claimant_endpoint_id: claimant,
        nonce,
        issued_at_ms,
        expires_at_ms: issued_at_ms + RESTORE_LOCATOR_LIFETIME_MS,
        direct_addresses: DirectAddresses::new(vec![]).unwrap(),
        relay_urls: RelayUrls::new(vec![]).unwrap(),
    }
}

fn routes() -> (DirectAddresses, RelayUrls) {
    (
        DirectAddresses::new(vec![
            hub_core::bounded::BoundedString::new("127.0.0.1:4000".to_owned()).unwrap(),
        ])
        .unwrap(),
        RelayUrls::new(vec![]).unwrap(),
    )
}

/// Candidates from non-friends are refused before they take a read slot, and each friend
/// account gets one candidate however many endpoints it answers from.
#[test]
fn only_a_granted_friend_takes_a_slot_and_each_friend_takes_one() {
    let owner = Arc::new(secrets(ALICE_WORDS));
    let account = owner.account_id();
    let claimant = endpoint_id(1);
    let nonce = [0x42; 32];
    let (handler, mut candidates) = RendezvousHandler::new(nonce, claimant, Arc::clone(&owner));
    let now = unix_now_ms_saturating();
    let restore = locator(account, nonce, claimant, now);
    let friend = owner.grant_for(peer(9)).unwrap();

    // Anyone without a grant -- a stranger's own words, a friend posing as another -- takes
    // nothing.
    let mut forged = secrets(BOB_WORDS).grant_for(peer(9)).unwrap();
    forged.owner = account;
    let hint = holder_hint(&forged, &restore, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&hint, endpoint_id(10), now),
        Err("restore hint proof")
    );
    let mut posing = holder_hint(&friend, &restore, endpoint_id(10), routes());
    posing.holder_account_id = peer(8);
    assert_eq!(
        handler.admit(&posing, endpoint_id(10), now),
        Err("restore hint proof")
    );
    // The hint binds the restore, its nonce and endpoint, and the endpoint that sends it.
    let hint = holder_hint(&friend, &restore, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&hint, endpoint_id(11), now),
        Err("restore hint binding")
    );
    let other_restore = locator(account, [0x43; 32], claimant, now);
    let moved = holder_hint(&friend, &other_restore, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&moved, endpoint_id(10), now),
        Err("restore hint binding")
    );
    let elsewhere = locator(account, nonce, endpoint_id(2), now);
    let elsewhere = holder_hint(&friend, &elsewhere, endpoint_id(10), routes());
    assert_eq!(
        handler.admit(&elsewhere, endpoint_id(10), now),
        Err("restore hint proof")
    );
    assert!(
        candidates.try_recv().is_err(),
        "no refused hint queued a candidate"
    );

    // The friend takes one slot, from whichever of its devices answers first.
    let admitted = handler.admit(&hint, endpoint_id(10), now).unwrap();
    assert_eq!(admitted.id.as_bytes(), endpoint_id(10).as_bytes());
    assert_eq!(candidates.try_recv().unwrap(), admitted);
    let sibling = holder_hint(&friend, &restore, endpoint_id(12), routes());
    assert_eq!(
        handler.admit(&sibling, endpoint_id(12), now),
        Err("restore hint holder already queued")
    );

    // Friends past the limit are refused, and every admitted friend was queued.
    for index in 1..MAX_RENDEZVOUS_HOLDERS {
        let index = u8::try_from(index).unwrap();
        let grant = owner.grant_for(peer(100 + index)).unwrap();
        let source = endpoint_id(index + 20);
        handler
            .admit(
                &holder_hint(&grant, &restore, source, routes()),
                source,
                now,
            )
            .unwrap();
    }
    let late = owner.grant_for(peer(99)).unwrap();
    assert_eq!(
        handler.admit(
            &holder_hint(&late, &restore, endpoint_id(5), routes()),
            endpoint_id(5),
            now
        ),
        Err("restore hint holder limit")
    );
    assert!(handler.holders_full());
    let mut queued = 0;
    while candidates.try_recv().is_ok() {
        queued += 1;
    }
    assert_eq!(queued, MAX_RENDEZVOUS_HOLDERS - 1);
}

// -- Two accepted friends --

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct LocalAccount {
    _directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: hub_core::hub_card::HubCard,
}

struct Friends {
    alice: LocalAccount,
    bob: LocalAccount,
}

/// Alice asks Bob, Bob accepts, and Alice takes Bob's acceptance.
async fn friends() -> Friends {
    let alice = local_account(ALICE_WORDS, "restore-alice", 11).await;
    let bob = local_account(BOB_WORDS, "restore-bob", 41).await;
    let requested = alice
        .app
        .friend_authoring()
        .request(
            &*alice.device,
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            None,
            1_200,
            &mut PatternEntropy(90),
        )
        .unwrap();
    let request_authority =
        finalized_authority(&requested.request.authority, &requested.authority_plan);
    FriendRequestIngress::new_with_authority(
        Arc::clone(&bob.app),
        Arc::clone(&bob.device),
        bob.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(
        FriendControlBody::Request(requested.request),
        &request_authority,
    )
    .unwrap();
    trust_peer_authority(&bob.app, bob.account_id, &alice.authority);
    let accepted = bob
        .app
        .friend_authoring()
        .accept(
            &*bob.device,
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            requested.request_id,
            1_500,
            &mut PatternEntropy(110),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let decision = FriendControlBody::Decision(accepted.decision);
    let decision_authority = finalized_authority(decision.authority(), &accepted.authority_plan);
    FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(decision, &decision_authority)
    .unwrap();
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    for (local, peer) in [(&alice, &bob), (&bob, &alice)] {
        let state = local
            .app
            .project_account(local.account_id, 9_000)
            .unwrap()
            .contacts
            .into_iter()
            .find(|contact| contact.account_id == peer.account_id)
            .map(|contact| contact.state);
        assert_eq!(state, Some(AccountContactState::Accepted));
    }
    Friends { alice, bob }
}

/// Hands `delivery`, one of `from`'s, to `to`'s packet ingress as its mailbox copy arrives.
fn deliver(from: &LocalAccount, to: &LocalAccount, delivery: &OutboxDelivery) {
    let authority = from
        .app
        .prepare_packet_authority(&delivery.envelope, &from.device)
        .unwrap();
    let body = FriendPacketBody {
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
    };
    let finalized = finalized_authority(&body.authority, &authority.page_plan);
    FriendPacketIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(body, &finalized)
    .unwrap();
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

fn trust_peer_authority(
    app: &HubApp,
    local_account: AccountId,
    peer_authority: &CurrentManifestAuthority,
) {
    app.store()
        .peer_governance()
        .merge_verified_closure(
            local_account,
            peer_authority.manifest().id_body.account_id,
            peer_authority.operations(),
        )
        .unwrap();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(peer_authority.manifest(), peer_authority.operations())
        .unwrap();
    app.persist_validated_manifest(&catalog, peer_authority.manifest().manifest_id)
        .unwrap();
}

async fn local_account(words: &str, password_text: &str, marker: u8) -> LocalAccount {
    let root = AccountMnemonic::import(words)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(9); 32]);
    let temp = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(temp.path())).unwrap());
    install_initial_account(
        &app,
        &root,
        &device,
        &endpoint_secret,
        words,
        password_text,
        marker,
    );
    let account_id = root.account_id();
    let device = Arc::new(device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let card = hub_card(account_id, &device, &authority, marker);
    app.install_local_hub_card(&card, 1_000).unwrap();
    LocalAccount {
        _directory: temp,
        app,
        account_id,
        device,
        authority,
        card,
    }
}

fn hub_card(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    authority: &CurrentManifestAuthority,
    marker: u8,
) -> hub_core::hub_card::HubCard {
    let proof = ManifestProofBytes::new(
        encode_canonical_body(&hub_core::manifest::ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: authority.manifest().clone(),
            governance_operations: hub_core::manifest::GovernanceProofOperations::new(
                authority.operations().to_vec(),
            )
            .unwrap(),
            checkpoint: None,
        })
        .unwrap(),
    )
    .unwrap();
    let mailbox_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(7); 32]);
    let mailbox_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&mailbox_secret.to_bytes())
            .public()
            .as_bytes(),
    );
    device
        .sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id,
            rotation_epoch: 1,
            signer_device_id: device.device_id(),
            signer_device_generation: device.generation(),
            signer_public_key: device.signing_key().public_key(),
            iroh_endpoint_id: authority.manifest().id_body.active_devices.as_slice()[0]
                .iroh_endpoint_id,
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: Some(proof),
            mailbox_service_endpoint_id: mailbox_id,
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([marker; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
        })
        .unwrap()
}

fn install_initial_account(
    app: &HubApp,
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    endpoint_secret: &IrohEndpointSecret,
    words: &str,
    password_text: &str,
    marker: u8,
) {
    let endpoint_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
            .public()
            .as_bytes(),
    );
    let authorization = root
        .authorize_device(
            device,
            endpoint_id,
            MailboxInboxId::from_bytes([marker; 32]),
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let password = VaultPassword::new(password_text);
    let root_vault =
        VaultRecord::seal_root_password(&mnemonic, &password, &mut PatternEntropy(marker + 1))
            .unwrap();
    let device_vault = VaultRecord::seal_device_password(
        root.account_id(),
        device,
        endpoint_secret,
        &password,
        &mut PatternEntropy(marker + 2),
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(root_vault, device_vault, authorization.clone()).unwrap(),
        )
        .unwrap();
    let governance =
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
            .unwrap();
    let manifest = governance.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(&manifest, std::slice::from_ref(&authorization))
        .unwrap();
    app.persist_validated_manifest(&catalog, manifest.manifest_id)
        .unwrap();
    app.rebuild_account_view(root.account_id()).unwrap();
}

/// A root-holding device hands each accepted friend one grant through the friend packet lane;
/// the friend keeps exactly the grant the owner's words derive for it, and a second pass sends
/// nothing. Without the root, the pass only says a grant is due.
#[tokio::test]
async fn a_root_device_hands_each_friend_one_grant_that_the_friend_keeps() {
    let Friends { alice, bob } = friends().await;
    let alice_secrets = secrets(ALICE_WORDS);
    assert!(matches!(
        hand_out_grants(&alice.app, &alice.device, alice.account_id, None, 2_000).unwrap(),
        GrantPass::NeedsRoot
    ));
    let GrantPass::Queued(queued) = hand_out_grants(
        &alice.app,
        &alice.device,
        alice.account_id,
        Some(&alice_secrets),
        2_000,
    )
    .unwrap() else {
        panic!("a grant was due");
    };
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].envelope.to_account, bob.account_id);
    assert_eq!(
        queued[0].envelope.content_type.as_str(),
        RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE
    );
    assert_eq!(
        bob.app
            .store()
            .restore_rendezvous_grant(bob.account_id, alice.account_id)
            .unwrap(),
        None
    );
    deliver(&alice, &bob, &queued[0]);
    let kept = bob
        .app
        .store()
        .restore_rendezvous_grant(bob.account_id, alice.account_id)
        .unwrap()
        .unwrap();
    assert_eq!(kept, alice_secrets.grant_for(bob.account_id).unwrap());
    assert_ne!(&kept.locator_key, alice.account_id.as_bytes());
    // A repeated packet changes nothing, and nothing more is due.
    deliver(&alice, &bob, &queued[0]);
    assert!(matches!(
        hand_out_grants(&alice.app, &alice.device, alice.account_id, None, 2_100).unwrap(),
        GrantPass::Queued(queued) if queued.is_empty()
    ));
    assert!(matches!(
        hand_out_grants(
            &alice.app,
            &alice.device,
            alice.account_id,
            Some(&alice_secrets),
            2_100
        )
        .unwrap(),
        GrantPass::Queued(queued) if queued.is_empty()
    ));
}

/// A registry that counts lookups and holds nothing but what is published to it.
#[derive(Default)]
struct CountingRegistry {
    memory: MemoryShortCodeRegistry,
    lookups: AtomicUsize,
}

impl ShortCodeRegistry for CountingRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<hub_net::short_code_registry::ShortCodePublishReport, ShortCodeRegistryError>,
    > {
        self.memory.publish(seed, payload)
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<Option<Vec<u8>>, ShortCodeRegistryError>,
    > {
        self.lookups.fetch_add(1, AtomicOrdering::SeqCst);
        self.memory.resolve(seed)
    }

    fn resolve_packet<'a>(
        &'a self,
        key: &'a [u8; 32],
    ) -> hub_net::short_code_registry::ShortCodeRegistryFuture<
        'a,
        Result<Option<Vec<u8>>, ShortCodeRegistryError>,
    > {
        self.lookups.fetch_add(1, AtomicOrdering::SeqCst);
        self.memory.resolve_packet(key)
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

async fn lookups_reach(registry: &CountingRegistry, count: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while registry.lookups.load(AtomicOrdering::SeqCst) < count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the lookup ran");
}

/// Nothing is looked up at startup. A failed delivery to a friend looks it up once, only with
/// the grant it gave, and the wait that follows holds across a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn friend_lookups_follow_failed_deliveries_only_and_their_wait_survives_a_restart() {
    let Friends { alice, bob } = friends().await;
    let registry = Arc::new(CountingRegistry::default());
    bob.app
        .short_codes()
        .use_registry(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>);
    let endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x61; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let start = || {
        FriendRecoveryDiscovery::spawn(
            &bob.app,
            endpoint.clone(),
            EndpointMode::LocalOnly,
            bob.account_id,
            Arc::clone(&bob.device),
        )
    };
    let discovery = start();
    settle().await;
    assert_eq!(
        registry.lookups.load(AtomicOrdering::SeqCst),
        0,
        "no lookup at startup"
    );

    // A failed delivery to a friend that gave no grant, or to a stranger, looks nothing up.
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    bob.app
        .signal_friend_recovery_probe(bob.account_id, peer(77));
    settle().await;
    assert_eq!(registry.lookups.load(AtomicOrdering::SeqCst), 0);

    let grant = secrets(ALICE_WORDS).grant_for(bob.account_id).unwrap();
    assert!(
        bob.app
            .store()
            .keep_restore_rendezvous_grant(&grant)
            .unwrap()
    );
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    lookups_reach(&registry, 1).await;
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    settle().await;
    assert_eq!(
        registry.lookups.load(AtomicOrdering::SeqCst),
        1,
        "another failed delivery waits out the friend's wait"
    );
    discovery.shutdown().await;

    let restarted = start();
    settle().await;
    bob.app
        .signal_friend_recovery_probe(bob.account_id, alice.account_id);
    settle().await;
    assert_eq!(
        registry.lookups.load(AtomicOrdering::SeqCst),
        1,
        "a restart keeps the wait"
    );
    restarted.shutdown().await;
    endpoint.close().await;
}
