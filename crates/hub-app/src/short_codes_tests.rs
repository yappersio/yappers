//! Plan slice FF1 over two apps sharing one in-memory short-code registry
//! (`hub_net::short_code_registry::MemoryShortCodeRegistry`, which keeps the
//! same signed pkarr packets n0's relay would): one shares a code, the other
//! resolves it and acts on it. The account fixture is a trimmed copy of
//! `friend_private_decision::block_tests`' own, per the convention of
//! copying rather than sharing across sibling test modules.

use std::sync::Arc;

use hub_core::{
    bounded::BoundedString,
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    friend_invite::FriendInvite,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, MailboxInboxId, RoomId},
    limits::QR_HUB_CARD_PAYLOAD_BYTES,
    manifest::{DirectAddresses, ManifestProofBytes, RelayUrls},
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, SHORT_CODE_CHUNK_BYTES, SHORT_CODE_MAX_CHUNKS, ShortCode, ShortCodeKind,
    ShortTicketKind, VaultPassword, VaultRecord, seal_short_ticket, verify_hub_card,
};
use hub_net::{
    FriendControlBody, IrohEndpointAddr,
    short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry},
};
use hub_store::InitialIdentity;
use hub_viewbase::validate_complete_governance;
use tempfile::TempDir;

use super::{ResolvedShortCode, ShortCodeUseError, ticket_binary};
use crate::{
    AccountContactState, CurrentManifestAuthority, FriendRequestIngress, HubApp,
    ScopedEndpointHint, ScopedJoinLink,
};

const ALICE_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

const NOW_MS: u64 = 1_800_000_000_000;
const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct LocalAccount {
    directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: hub_core::hub_card::HubCard,
}

impl LocalAccount {
    fn invite(&self) -> FriendInvite {
        FriendInvite::new(self.card.clone()).expect("the card fits a friend invite")
    }
}

/// A `hubjoin1:` link text for a Space of room id `room`.
fn join_link_text(room: u8) -> String {
    let address = IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[0x22; 32]).public())
        .with_ip_addr("192.168.1.20:4433".parse().unwrap())
        .with_relay_url("https://relay.example".parse().unwrap());
    ScopedJoinLink::new(
        RoomId::from_bytes([room; 32]),
        ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint"),
    )
    .into_text()
    .expect("the join link encodes")
}

/// Plan slice FF1: the personal friend code stands for the account's friend
/// invite. Another account resolves it -- through the pkarr packets, the
/// seal and the chunking -- to the very invite, and sends an ordinary friend
/// request with it, which the code's owner receives as pending. A friend
/// invite fits in at most four records.
#[tokio::test]
async fn a_friend_code_stands_for_the_invite_and_a_request_goes_out() {
    let alice = local_account(ALICE_WORDS, "ff1-alice", 11).await;
    let bob = local_account(BOB_WORDS, "ff1-bob", 41).await;
    let registry = MemoryShortCodeRegistry::default();

    let invite = alice.invite();
    let text = invite.encode().unwrap();
    let binary = ticket_binary(ShortTicketKind::FriendInvite, &text).unwrap();
    let code = alice
        .app
        .short_codes()
        .friend_code(&registry, &invite)
        .await
        .unwrap();
    assert_eq!(code.kind(), ShortCodeKind::Friend);
    let records = registry.record_count();
    println!(
        "FF1 friend invite: {} text characters, {} binary bytes, {records} records of at most \
         {SHORT_CODE_CHUNK_BYTES} bytes",
        text.len(),
        binary.len()
    );
    assert!((1..=4).contains(&records), "{records} records");
    assert_eq!(
        alice
            .app
            .short_codes()
            .friend_code(&registry, &invite)
            .await,
        Ok(code),
        "the kept code is the one handed out again"
    );

    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display().to_lowercase(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite(resolved) = resolved else {
        panic!("a friend code stands for a friend invite");
    };
    assert_eq!(resolved, invite);

    request_through_mailbox(&bob, &alice, resolved.card(), 90);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// Plan slice FF1: a Space code stands for its join link until it expires:
/// another app resolves it to the very link text, and after the expiry to
/// `Expired`. Revoking it stops its republishing, so once the relay lets the
/// records lapse, it is gone.
#[tokio::test]
async fn a_space_code_stands_for_its_link_until_it_expires_or_is_revoked() {
    let alice = local_account(ALICE_WORDS, "ff1-space-alice", 13).await;
    let bob = local_account(BOB_WORDS, "ff1-space-bob", 43).await;
    let registry = MemoryShortCodeRegistry::default();
    let link = join_link_text(0x11);

    let shared = alice
        .app
        .short_codes()
        .create_space_code(&registry, &link, NOW_MS + DAY_MS, NOW_MS)
        .await
        .unwrap();
    assert_eq!(shared.code.kind(), ShortCodeKind::Space);
    assert_eq!(shared.room_id, RoomId::from_bytes([0x11; 32]));
    assert_eq!(shared.invite_operation_id, None);
    assert_eq!(
        alice
            .app
            .short_codes()
            .space_codes(shared.room_id, NOW_MS)
            .unwrap(),
        vec![shared]
    );

    let display = shared.code.display();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS)
            .await,
        Ok(ResolvedShortCode::SpaceJoin { link_text: link })
    );
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS + DAY_MS)
            .await,
        Err(ShortCodeUseError::Expired)
    );

    assert!(
        alice
            .app
            .short_codes()
            .revoke_space_code(&shared.code)
            .unwrap()
    );
    registry.clear();
    let report = alice
        .app
        .short_codes()
        .republish(&registry, NOW_MS)
        .await
        .unwrap();
    assert_eq!(report.published, 0);
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &display, NOW_MS)
            .await,
        Err(ShortCodeUseError::NotFound)
    );
}

/// Plan slice FF1: the kept codes outlive the app, and republishing brings
/// them back after the relay let them lapse; an expired Space code is
/// forgotten instead.
#[tokio::test]
async fn kept_codes_survive_a_restart_and_come_back_when_republished() {
    let alice = local_account(ALICE_WORDS, "ff1-restart-alice", 17).await;
    let registry = MemoryShortCodeRegistry::default();
    let friend = alice
        .app
        .short_codes()
        .friend_code(&registry, &alice.invite())
        .await
        .unwrap();
    let lasting = alice
        .app
        .short_codes()
        .create_space_code(
            &registry,
            &join_link_text(0x12),
            NOW_MS + 7 * DAY_MS,
            NOW_MS,
        )
        .await
        .unwrap();
    let brief = alice
        .app
        .short_codes()
        .create_space_code(&registry, &join_link_text(0x13), NOW_MS + DAY_MS, NOW_MS)
        .await
        .unwrap();

    let LocalAccount { directory, app, .. } = alice;
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    let codes = reopened.short_codes();
    assert_eq!(codes.current_friend_code(), Ok(Some(friend)));
    assert!(codes.has_codes().unwrap());

    registry.clear();
    let later = NOW_MS + 2 * DAY_MS;
    let report = codes.republish(&registry, later).await.unwrap();
    assert_eq!(report.expired, 1);
    assert_eq!(report.published, 2);
    assert_eq!(report.failed, 0);
    assert_eq!(
        codes.space_codes(lasting.room_id, later).unwrap(),
        vec![lasting]
    );
    assert!(codes.space_codes(brief.room_id, later).unwrap().is_empty());
    assert!(matches!(
        codes.resolve(&registry, &friend.display(), later).await,
        Ok(ResolvedShortCode::FriendInvite(_))
    ));
    assert!(matches!(
        codes
            .resolve(&registry, &lasting.code.display(), later)
            .await,
        Ok(ResolvedShortCode::SpaceJoin { .. })
    ));
}

/// Plan slice FF1: rotating the friend code keeps only the new one: once the
/// relay lets the old records lapse, only the new code resolves.
#[tokio::test]
async fn a_rotated_friend_code_replaces_the_old_one() {
    let alice = local_account(ALICE_WORDS, "ff1-rotate-alice", 19).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let old = codes.friend_code(&registry, &alice.invite()).await.unwrap();
    let new = codes
        .rotate_friend_code(&registry, &alice.invite())
        .await
        .unwrap();
    assert_ne!(old, new);
    assert_eq!(codes.current_friend_code(), Ok(Some(new)));

    registry.clear();
    codes.republish(&registry, NOW_MS).await.unwrap();
    assert_eq!(
        codes.resolve(&registry, &old.display(), NOW_MS).await,
        Err(ShortCodeUseError::NotFound)
    );
    assert!(
        codes
            .resolve(&registry, &new.display(), NOW_MS)
            .await
            .is_ok()
    );
}

/// Test round 1, T33: an invite resolved before its owner rotated the code
/// still names the owner's card, which a rotation leaves as it was, so the
/// request sent with it arrives; only the old code itself stops resolving
/// once its records lapse.
#[tokio::test]
async fn a_request_by_an_invite_resolved_before_a_rotation_still_arrives() {
    let alice = local_account(ALICE_WORDS, "t33-rotate-alice", 37).await;
    let bob = local_account(BOB_WORDS, "t33-rotate-bob", 67).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let old = codes.friend_code(&registry, &alice.invite()).await.unwrap();
    let ResolvedShortCode::FriendInvite(resolved) = bob
        .app
        .short_codes()
        .resolve(&registry, &old.display(), NOW_MS)
        .await
        .unwrap()
    else {
        panic!("a friend code stands for a friend invite");
    };

    codes
        .rotate_friend_code(&registry, &alice.invite())
        .await
        .unwrap();
    registry.clear();
    codes.republish(&registry, NOW_MS).await.unwrap();
    assert_eq!(
        bob.app
            .short_codes()
            .resolve(&registry, &old.display(), NOW_MS)
            .await,
        Err(ShortCodeUseError::NotFound)
    );

    request_through_mailbox(&bob, &alice, resolved.card(), 91);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// Test round 1, T33: the friend code follows the account's HubCard. Once
/// the card moves to another mailbox, a republishing pass has the kept code
/// stand for the new card's invite, so a sender resolving the code reaches
/// the new mailbox without the owner opening the code again. A pass over an
/// unchanged card, or with a device that signed no card, changes nothing.
#[tokio::test]
async fn the_friend_code_follows_the_card_to_a_new_mailbox() {
    let alice = local_account(ALICE_WORDS, "t33-follow-alice", 29).await;
    let bob = local_account(BOB_WORDS, "t33-follow-bob", 59).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let code = codes.friend_code(&registry, &alice.invite()).await.unwrap();
    assert!(
        !codes.follow_current_card(&alice.device, NOW_MS).unwrap(),
        "the kept code already stands for the current card"
    );

    let moved = rotated_card(&alice, 2, 0x5c, Vec::new());
    alice.app.install_local_hub_card(&moved, 2_000).unwrap();
    let stranger = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x71)).unwrap();
    assert!(
        !codes.follow_current_card(&stranger, NOW_MS).unwrap(),
        "only the card's signer makes its invite"
    );
    assert!(codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    assert!(
        !codes.follow_current_card(&alice.device, NOW_MS).unwrap(),
        "an unchanged card changes nothing"
    );
    codes.republish(&registry, NOW_MS).await.unwrap();

    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite(resolved) = resolved else {
        panic!("a friend code stands for a friend invite");
    };
    assert_eq!(resolved.card(), &moved);
    assert_ne!(
        resolved.card().unsigned.mailbox_service_endpoint_id,
        alice.card.unsigned.mailbox_service_endpoint_id
    );
}

/// Test round 1, T33: a card past the 2 KB an invite holds is shared without
/// its inline proof and its route -- the very card its device answers a
/// governance bootstrap for -- and a sender holding the governance such a
/// bootstrap fetched sends its request to that card. Before, the request
/// insisted on the proof the invite had dropped and always failed
/// `ManifestResolutionRequired`, whether the owner was online or not.
#[tokio::test]
async fn a_card_past_two_kilobytes_is_shared_without_its_proof_and_still_befriended() {
    let alice = local_account(ALICE_WORDS, "t33-large-alice", 31).await;
    let bob = local_account(BOB_WORDS, "t33-large-bob", 61).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    let code = codes.friend_code(&registry, &alice.invite()).await.unwrap();

    let large = rotated_card(&alice, 2, 0x5d, padding_relay_urls(&alice));
    assert!(encode_canonical_body(&large).unwrap().len() > QR_HUB_CARD_PAYLOAD_BYTES);
    alice.app.install_local_hub_card(&large, 2_000).unwrap();
    assert!(codes.follow_current_card(&alice.device, NOW_MS).unwrap());
    codes.republish(&registry, NOW_MS).await.unwrap();

    let resolved = bob
        .app
        .short_codes()
        .resolve(&registry, &code.display(), NOW_MS)
        .await
        .unwrap();
    let ResolvedShortCode::FriendInvite(resolved) = resolved else {
        panic!("a friend code stands for a friend invite");
    };
    let shared = resolved.card();
    assert!(shared.unsigned.inline_manifest_proof.is_none());
    assert!(shared.unsigned.route.is_none());
    assert_eq!(
        shared.unsigned.mailbox_service_relay_urls,
        large.unsigned.mailbox_service_relay_urls
    );
    assert_eq!(shared.unsigned.rotation_epoch, 2);

    // What `HubApp::import_hub_card_via_bootstrap` stores once alice's
    // device answered with her governance.
    let manifest = alice.authority.manifest();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog
        .validate_and_insert(manifest, alice.authority.operations())
        .unwrap();
    let validated = catalog.validated_manifest(manifest.manifest_id).unwrap();
    let verified = verify_hub_card(shared, manifest).unwrap();
    bob.app
        .store()
        .hub_cards()
        .put_bootstrap_contact(
            bob.account_id,
            &validated,
            &verified,
            alice.authority.operations(),
        )
        .unwrap();

    request_through_mailbox(&bob, &alice, shared, 92);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

/// Plan slice FF1: a code that is no code, one nobody published, a relay
/// that is down, and records that do not open with the code are told apart.
#[tokio::test]
async fn codes_fail_as_they_should() {
    let alice = local_account(ALICE_WORDS, "ff1-fail-alice", 23).await;
    let registry = MemoryShortCodeRegistry::default();
    let codes = alice.app.short_codes();
    for malformed in ["", "7K2P-9QX", "7K2P-9QXU", "hubjoin1:AAAA"] {
        assert_eq!(
            codes.resolve(&registry, malformed, NOW_MS).await,
            Err(ShortCodeUseError::Malformed),
            "{malformed}"
        );
    }
    assert_eq!(
        codes.resolve(&registry, "7K2P-9QXM", NOW_MS).await,
        Err(ShortCodeUseError::NotFound)
    );

    // Records sealed under one code, published under another's keys.
    let sealed_under = ShortCode::parse("7K2P-9QXM").unwrap();
    let published_under = ShortCode::parse("7K2P-9QXN").unwrap();
    let chunks = seal_short_ticket(
        &sealed_under,
        ShortTicketKind::SpaceJoin,
        b"ticket",
        None,
        &mut PatternEntropy(1),
    )
    .unwrap();
    assert!(chunks.len() <= SHORT_CODE_MAX_CHUNKS);
    registry
        .publish(&published_under.record_seed(0), &chunks[0])
        .await
        .unwrap();
    assert_eq!(
        codes.resolve(&registry, "7K2P-9QXN", NOW_MS).await,
        Err(ShortCodeUseError::Unreadable)
    );

    registry.set_unreachable(true);
    assert_eq!(
        codes.resolve(&registry, "7K2P-9QXM", NOW_MS).await,
        Err(ShortCodeUseError::Unreachable)
    );
    assert_eq!(
        codes
            .create_space_code(&registry, &join_link_text(0x14), NOW_MS + DAY_MS, NOW_MS)
            .await,
        Err(ShortCodeUseError::Unreachable)
    );
    assert!(
        !codes.has_codes().unwrap(),
        "a code that never reached the relay is not kept"
    );
    registry.set_unreachable(false);
    assert_eq!(
        codes
            .create_space_code(&registry, "hubinvite1:AAAA", NOW_MS + DAY_MS, NOW_MS)
            .await,
        Err(ShortCodeUseError::TicketMalformed)
    );
    assert_eq!(
        codes
            .create_space_code(&registry, &join_link_text(0x14), NOW_MS, NOW_MS)
            .await,
        Err(ShortCodeUseError::Expired)
    );
}

/// `from` sends `to` a friend request by `card`, `to`'s card as `from` holds
/// it, and `to` takes it in from its mailbox.
fn request_through_mailbox(from: &LocalAccount, to: &LocalAccount, card: &HubCard, marker: u8) {
    let requested = from
        .app
        .friend_authoring()
        .request(
            &*from.device,
            from.authority.clone(),
            &from.card,
            card,
            FriendDisplayName::new("Bob".to_owned()).unwrap(),
            None,
            NOW_MS,
            &mut PatternEntropy(marker),
        )
        .unwrap();
    let authority = finalized_authority(&requested.request.authority, &requested.authority_plan);
    FriendRequestIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(
        FriendControlBody::Request(requested.request),
        &authority,
    )
    .unwrap();
}

/// `local`'s card at `rotation_epoch`, naming the mailbox the key
/// `[mailbox; 32]` stands for, reached through `relay_urls`.
fn rotated_card(
    local: &LocalAccount,
    rotation_epoch: u32,
    mailbox: u8,
    relay_urls: Vec<String>,
) -> HubCard {
    let mailbox_service_endpoint_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&[mailbox; 32])
            .public()
            .as_bytes(),
    );
    let relay_urls = relay_urls
        .into_iter()
        .map(|url| BoundedString::new(url).unwrap())
        .collect();
    local
        .device
        .sign_hub_card(HubCardUnsigned {
            rotation_epoch,
            mailbox_service_endpoint_id,
            mailbox_service_relay_urls: RelayUrls::new(relay_urls).unwrap(),
            ..local.card.unsigned.clone()
        })
        .unwrap()
}

/// Four relay URLs that take `local`'s card past the 2 KB an invite holds
/// while its inline proof rides along, and leave it well within them without
/// the proof and the route.
fn padding_relay_urls(local: &LocalAccount) -> Vec<String> {
    let bare = local
        .device
        .sign_hub_card(HubCardUnsigned {
            route: None,
            inline_manifest_proof: None,
            ..local.card.unsigned.clone()
        })
        .unwrap();
    let room = QR_HUB_CARD_PAYLOAD_BYTES - encode_canonical_body(&bare).unwrap().len() - 128;
    (0..4)
        .map(|index| {
            let url = format!("https://relay{index}.example.invalid/");
            let padding = "a".repeat(room / 4 - url.len());
            format!("{url}{padding}")
        })
        .collect()
}

fn contact_state(local: &LocalAccount, peer: AccountId) -> Option<AccountContactState> {
    local
        .app
        .project_account(local.account_id, 9_000)
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
        .map(|contact| contact.state)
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

async fn local_account(words: &str, password_text: &str, marker: u8) -> LocalAccount {
    let fixture = AccountFixture::new(words, marker);
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, &fixture, words, password_text, marker);
    let account_id = fixture.root.account_id();
    let device = Arc::new(fixture.device);
    let authority = app.current_manifest_authority(account_id).unwrap();
    let card = hub_card(account_id, &device, &authority, marker);
    app.install_local_hub_card(&card, 1_000).unwrap();
    LocalAccount {
        directory,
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
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(7); 32]);
    let endpoint_id = IrohEndpointId::from_bytes(
        *hub_net::IrohSecretKey::from_bytes(&endpoint_secret.to_bytes())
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
            mailbox_service_endpoint_id: endpoint_id,
            mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            mailbox_inbox_id: MailboxInboxId::from_bytes([marker; 32]),
            friend_submission_secret: FriendSubmissionSecret::from_bytes([marker; 16]),
        })
        .unwrap()
}

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: hub_core::governance::RootGovernanceEnvelope,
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
                MailboxInboxId::from_bytes([marker; 32]),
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
