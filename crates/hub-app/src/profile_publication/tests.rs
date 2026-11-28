//! Plan slice S47a over two apps: each friend's card travels as a friend
//! packet from one app's outbox into the other's ingress, as the outbox's
//! mailbox copy carries it. The fixture is a trimmed copy of
//! `search::tests`' own, per the convention of copying rather than sharing
//! across sibling test modules, extended with the requester's side of the
//! acceptance so both apps hold the other as an accepted contact.

use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    domain::{ProfileDisplayName, ProfileSmallAvatar},
    friend::{FriendDisplayName, FriendPacketBody},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId},
    manifest::ManifestProofBytes,
    wire::WireVersion,
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_net::FriendControlBody;
use hub_store::{InitialIdentity, OutboxDelivery};
use hub_viewbase::validate_complete_governance;
use tempfile::TempDir;

use crate::{
    AccountContactState, CurrentManifestAuthority, FriendPacketIngress, FriendRequestIngress,
    HubApp, ProfileAvatarUpdate, ProfileUpdate,
};

const ALICE_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const BOB_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const CAROL_WORDS: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";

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

/// Two apps whose accounts accepted each other, each with a profile.
struct Friends {
    alice: LocalAccount,
    bob: LocalAccount,
}

/// Alice asks Bob, Bob accepts, and Alice takes Bob's acceptance; each set
/// its profile first.
async fn friends() -> Friends {
    let alice = local_account(ALICE_WORDS, "s47a-alice", 11).await;
    let bob = local_account(BOB_WORDS, "s47a-bob", 41).await;
    set_name(&alice, "Alice", 1_100);
    set_name(&bob, "Bob", 1_100);

    crate::friend_test_support::know_peer(&alice.app, &bob.app);
    let requested = alice
        .app
        .friend_authoring()
        .request(
            &*alice.device,
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            1_200,
            &mut PatternEntropy(90),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        alice
            .app
            .current_manifest_authority(requested.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        requested
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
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
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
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
        assert_eq!(
            contact_state(local, peer.account_id),
            Some(AccountContactState::Accepted)
        );
    }
    Friends { alice, bob }
}

fn set_name(account: &LocalAccount, name: &str, at_ms: u64) {
    set_profile(account, name, ProfileAvatarUpdate::Keep, at_ms);
}

/// Sets `account`'s profile name and does `avatar` to its photo.
fn set_profile(account: &LocalAccount, name: &str, avatar: ProfileAvatarUpdate, at_ms: u64) {
    account
        .app
        .profile_authoring()
        .set(
            &account.device,
            ProfileUpdate {
                display_name: ProfileDisplayName::new(name.to_owned()).unwrap(),
                about: None,
                status: None,
                avatar,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            at_ms,
        )
        .unwrap();
}

/// A 2x2 RGBA8 PNG photo, distinct per `marker`.
fn photo(marker: u8) -> ProfileSmallAvatar {
    use image::ImageEncoder;

    let mut encoded = Vec::new();
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(&[marker; 16], 2, 2, image::ExtendedColorType::Rgba8)
        .unwrap();
    ProfileSmallAvatar::new(encoded).unwrap()
}

/// Whether `local`'s account projection says its contact `peer` has a
/// photo.
fn contact_has_avatar(local: &LocalAccount, peer: AccountId) -> bool {
    local
        .app
        .project_account(local.account_id, 9_000)
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
        .and_then(|contact| contact.profile)
        .is_some_and(|profile| profile.has_avatar)
}

/// Runs `from`'s publication pass at `now_ms`, and the deliveries it queued.
fn publish(from: &LocalAccount, now_ms: u64) -> Vec<OutboxDelivery> {
    from.app
        .profile_publication()
        .publish(&from.device, now_ms)
        .unwrap()
        .queued
}

/// Hands `delivery`, one of `from`'s, to `to`'s packet ingress as its
/// mailbox copy arrives.
fn deliver(from: &LocalAccount, to: &LocalAccount, delivery: &OutboxDelivery) {
    let authority = from
        .app
        .prepare_packet_authority(&delivery.envelope, &from.device)
        .unwrap();
    let body = FriendPacketBody {
        ext: Default::default(),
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

/// The name `local`'s account projection shows for its contact `peer`.
fn contact_name(local: &LocalAccount, peer: AccountId) -> Option<String> {
    local
        .app
        .project_account(local.account_id, 9_000)
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == peer)
        .and_then(|contact| contact.profile)
        .map(|profile| profile.display_name)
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

/// Plan slice S47a: after the acceptance each side queues its card for the
/// other, and each contact then shows the other's display name; a second
/// pass queues nothing, the cards being on their way already.
#[tokio::test]
async fn accepted_friends_each_hold_the_other_s_display_name() {
    let Friends { alice, bob } = friends().await;
    // #200: Bob took Alice's request, which carried her name; Alice's own request names no one.
    assert_eq!(contact_name(&alice, bob.account_id), None);
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice")
    );

    let from_alice = publish(&alice, 2_000);
    let from_bob = publish(&bob, 2_000);
    assert_eq!(from_alice.len(), 1);
    assert_eq!(from_bob.len(), 1);
    assert_eq!(from_alice[0].envelope.to_account, bob.account_id);
    assert_eq!(from_bob[0].envelope.to_account, alice.account_id);
    deliver(&alice, &bob, &from_alice[0]);
    deliver(&bob, &alice, &from_bob[0]);

    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice")
    );
    assert_eq!(contact_name(&alice, bob.account_id).as_deref(), Some("Bob"));
    assert!(publish(&alice, 2_100).is_empty());
    assert!(publish(&bob, 2_100).is_empty());

    // A repeated card changes nothing.
    deliver(&alice, &bob, &from_alice[0]);
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice")
    );
}

/// #200: the friend who accepts a request lists the requester by the name the request carried
/// at once, never as a placeholder, until the requester's signed card replaces it.
#[tokio::test]
async fn an_accepted_request_shows_the_name_it_carried_until_the_card_arrives() {
    let Friends { alice, bob } = friends().await;
    assert_eq!(
        contact_state(&bob, alice.account_id),
        Some(AccountContactState::Accepted)
    );
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice"),
        "the accepted contact keeps the request's name before any card"
    );

    set_name(&alice, "Alice Liddell", 1_900);
    let card = publish(&alice, 2_000);
    deliver(&alice, &bob, &card[0]);
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice Liddell"),
        "the signed card outranks the request's name"
    );
}

/// #200: accepting a request keeps the name it carried as the friend's last known one and asks
/// for the friend's signed card at once, not only on the next connect.
#[tokio::test]
async fn accepting_a_request_keeps_its_name_and_asks_for_the_card_at_once() {
    let Friends { alice, bob } = friends().await;
    assert_eq!(
        bob.app
            .store()
            .contact_last_known_names(bob.account_id)
            .unwrap()
            .get(&alice.account_id)
            .map(String::as_str),
        Some("Alice"),
        "the request's name is kept on the accepting device"
    );
    let asked = bob.app.profile_card_asks.asked.lock().unwrap();
    assert!(
        asked.contains(&(
            bob.account_id,
            alice.account_id,
            crate::profile_card_asks::AskReason::Accept
        )),
        "accepting asks for the friend's card at once"
    );
}

fn unlock_root(account: &LocalAccount, password_text: &str) -> hub_crypto::RootVaultSession {
    account
        .app
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account.account_id, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(password_text),
            1_000,
        )
        .unwrap()
}

fn export_preferences() -> hub_core::account_state_export::ExportPreferences {
    use hub_core::bounded::{BoundedString, BoundedVec};
    hub_core::account_state_export::ExportPreferences {
        language: BoundedString::new("en".to_owned()).unwrap(),
        theme: BoundedString::new("dark".to_owned()).unwrap(),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: BoundedVec::new(Vec::new()).unwrap(),
        spaces: BoundedVec::new(Vec::new()).unwrap(),
        desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
        ext: Default::default(),
    }
}

/// #181: the account backup carries each friend's last known name, so a device that adopts it
/// lists the friend by name before the friend's card reaches it; the card then replaces it.
#[tokio::test]
async fn a_restored_backup_lists_friends_by_name_before_their_cards() {
    let Friends { alice, bob } = friends().await;
    let from_bob = publish(&bob, 2_000);
    deliver(&bob, &alice, &from_bob[0]);
    assert_eq!(contact_name(&alice, bob.account_id).as_deref(), Some("Bob"));
    let root = unlock_root(&alice, "s47a-alice");
    let backup = alice
        .app
        .export_account_state(
            Some(&root),
            export_preferences(),
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    root.lock();

    // The same account on another device that holds the friendship but no card of Bob's.
    let Friends {
        alice: restored,
        bob: bob_again,
    } = friends().await;
    assert_eq!(contact_name(&restored, bob.account_id), None);
    let root = unlock_root(&restored, "s47a-alice");
    restored
        .app
        .adopt_account_backup(Some(&root), backup.bytes())
        .unwrap();
    root.lock();
    assert_eq!(
        contact_name(&restored, bob.account_id).as_deref(),
        Some("Bob"),
        "the backup's name shows before any card"
    );

    set_name(&bob_again, "Robert", 2_500);
    let card = publish(&bob_again, 2_600);
    deliver(&bob_again, &restored, &card[0]);
    assert_eq!(
        contact_name(&restored, bob.account_id).as_deref(),
        Some("Robert"),
        "the card replaces the backup's name"
    );

    // A removed friend's kept name goes with the friendship.
    restored
        .app
        .friend_private_decisions()
        .remove_friend(&restored.device, bob.account_id, 3_000)
        .unwrap();
    let _ = restored
        .app
        .project_account(restored.account_id, 9_000)
        .unwrap();
    assert!(
        restored
            .app
            .store()
            .contact_last_known_names(restored.account_id)
            .unwrap()
            .is_empty()
    );
}

/// Plan slice S47a: a new profile revision is queued again and replaces the
/// name the friend shows.
#[tokio::test]
async fn a_profile_change_reaches_the_friend() {
    let Friends { alice, bob } = friends().await;
    let first = publish(&alice, 2_000);
    deliver(&alice, &bob, &first[0]);

    set_name(&alice, "Alice Liddell", 3_000);
    let renamed = publish(&alice, 3_100);
    assert_eq!(renamed.len(), 1);
    deliver(&alice, &bob, &renamed[0]);
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice Liddell")
    );

    // The older card, arriving again, does not bring the old name back.
    deliver(&alice, &bob, &first[0]);
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice Liddell")
    );
}

/// Test round 1, T9: a profile card names the photo its friend fetches,
/// who reads it (`HubApp::profile_avatar`) as the owner does its own; a new
/// photo replaces it, and a removal leaves the friend none.
#[tokio::test]
async fn a_profile_photo_reaches_the_friend_and_so_do_its_changes() {
    let Friends { alice, bob } = friends().await;
    // Match the runtime's optional blob protocol on the fixture's actual authorized endpoints.
    let alice_endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[20; 32]),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let bob_endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[50; 32]),
        hub_net::EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let alice_router = hub_net::HubRouterBuilder::new(alice_endpoint.clone())
        .accept_handler(
            hub_net::HubProtocol::ProfilePhoto,
            crate::profile_photo::ProfilePhotoHandler::new(
                Arc::clone(&alice.app),
                alice.account_id,
                alice
                    .app
                    .store()
                    .local_identity()
                    .unwrap()
                    .unwrap()
                    .iroh_endpoint_id(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    // The old fixture's synthetic cards deliberately carry no mutable route hints. A real
    // authenticated request gives Iroh the peer's direct address without copying any photo.
    let connection = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        hub_net::HubDialer::new(hub_net::HubProtocol::ProfilePhoto)
            .connect(&bob_endpoint, alice_endpoint.addr()),
    )
    .await
    .unwrap()
    .unwrap();
    let mut stream = connection.open_bi().await.unwrap();
    let request = hub_core::profile_photo::ProfilePhotoRequest {
        version: WireVersion::new(),
        owner_account: alice.account_id,
        requester_account: bob.account_id,
        photo: hub_core::profile_avatar::ProfileAvatarBlobRef {
            hash: hub_core::ids::ProfilePhotoHash::from_bytes([0x7b; 32]),
            bytes: 1,
        },
        ext: Default::default(),
    };
    hub_net::write_wire_body(
        stream.send_mut(),
        &request,
        std::time::Duration::from_secs(3),
    )
    .await
    .unwrap();
    stream.finish_request().unwrap();
    let response: hub_core::profile_photo::ProfilePhotoResponse =
        hub_net::read_wire_body(stream.recv_mut(), std::time::Duration::from_secs(3))
            .await
            .unwrap();
    stream
        .require_response_end(std::time::Duration::from_secs(3))
        .await
        .unwrap();
    assert_eq!(response.photo, None);
    let photo_recovery = crate::profile_photo::ProfilePhotoRuntime::spawn(
        Arc::clone(&bob.app),
        bob_endpoint.clone(),
        bob.account_id,
        Arc::clone(&bob.device),
        None,
    );
    let first = publish(&alice, 2_000);
    deliver(&alice, &bob, &first[0]);
    assert_eq!(bob.app.profile_avatar(alice.account_id).unwrap(), None);
    assert!(!contact_has_avatar(&bob, alice.account_id));

    for (at_ms, marker) in [(3_000, 3), (4_000, 4)] {
        set_profile(
            &alice,
            "Alice",
            ProfileAvatarUpdate::Set(photo(marker)),
            at_ms,
        );
        assert_eq!(
            alice.app.profile_avatar(alice.account_id).unwrap(),
            Some(photo(marker))
        );
        let pictured = publish(&alice, at_ms + 100);
        assert_eq!(pictured.len(), 1);
        deliver(&alice, &bob, &pictured[0]);
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if bob.app.profile_avatar(alice.account_id).ok().flatten() == Some(photo(marker)) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the recipient recovers the photo its signed friend card names");
        assert_eq!(
            bob.app.profile_avatar(alice.account_id).unwrap(),
            Some(photo(marker))
        );
        assert!(contact_has_avatar(&bob, alice.account_id));
    }

    set_profile(&alice, "Alice", ProfileAvatarUpdate::Remove, 5_000);
    assert_eq!(alice.app.profile_avatar(alice.account_id).unwrap(), None);
    let removed = publish(&alice, 5_100);
    deliver(&alice, &bob, &removed[0]);
    assert_eq!(bob.app.profile_avatar(alice.account_id).unwrap(), None);
    assert!(!contact_has_avatar(&bob, alice.account_id));
    assert_eq!(
        contact_name(&bob, alice.account_id).as_deref(),
        Some("Alice")
    );
    photo_recovery.shutdown().await.unwrap();
    alice_router.shutdown().await.unwrap();
    bob_endpoint.close().await;
}

/// Plan slice S47a: a blocked contact is sent no card of a new profile, its
/// own card is no longer shown, and its publication row is forgotten.
#[tokio::test]
async fn a_blocked_contact_receives_no_more_cards() {
    let Friends { alice, bob } = friends().await;
    let from_alice = publish(&alice, 2_000);
    let from_bob = publish(&bob, 2_000);
    deliver(&alice, &bob, &from_alice[0]);
    deliver(&bob, &alice, &from_bob[0]);
    assert!(
        hub_store::profile_cache_retains_for_test(
            bob.app.store(),
            bob.account_id,
            alice.account_id
        )
        .unwrap()
    );
    assert!(
        bob.app
            .store()
            .profile_card_publications()
            .unwrap()
            .contains_key(&alice.account_id)
    );

    bob.app
        .friend_private_decisions()
        .block(&bob.device, alice.account_id, 3_000)
        .unwrap();
    assert!(
        !hub_store::profile_cache_retains_for_test(
            bob.app.store(),
            bob.account_id,
            alice.account_id
        )
        .unwrap()
    );
    set_name(&bob, "Robert", 3_100);
    let report = bob
        .app
        .profile_publication()
        .publish(&bob.device, 3_200)
        .unwrap();
    assert!(report.queued.is_empty(), "a card went to a blocked contact");
    assert_eq!(report.forgotten, 1);
    assert!(
        bob.app
            .store()
            .profile_card_publications()
            .unwrap()
            .is_empty()
    );
    assert!(
        bob.app
            .store()
            .profile_cache()
            .get(bob.account_id, alice.account_id)
            .unwrap()
            .is_none(),
        "the blocked contact's card is still cached"
    );
}

/// Plan slice S47, R-SYNC-5: a Space session's handshake stores the peer's
/// governance, which is no account-view evidence: the stored view stays current
/// and the account projection still shows the account's own profile and its
/// accepted contacts.
#[tokio::test]
async fn a_space_peer_s_stored_governance_leaves_the_account_projection_whole() {
    let Friends { alice, bob } = friends().await;
    let from_bob = publish(&bob, 2_000);
    deliver(&bob, &alice, &from_bob[0]);
    assert_eq!(contact_name(&alice, bob.account_id).as_deref(), Some("Bob"));

    // What `ScopedRoomUseCases::persist_peer_account_authority` writes for a
    // Space peer that is no contact.
    let carol = local_account(CAROL_WORDS, "s47-carol", 71).await;
    trust_peer_authority(&alice.app, alice.account_id, &carol.authority);
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_some(),
        "a Space peer's governance left the stored view stale"
    );

    let projection = alice.app.project_account(alice.account_id, 9_000).unwrap();
    assert_eq!(
        projection
            .profile
            .map(|profile| profile.display_name)
            .as_deref(),
        Some("Alice")
    );
    let bob_contact = projection
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == bob.account_id)
        .expect("the accepted contact is still listed");
    assert_eq!(bob_contact.state, AccountContactState::Accepted);
    assert_eq!(
        bob_contact
            .profile
            .map(|profile| profile.display_name)
            .as_deref(),
        Some("Bob")
    );
}

/// Plan slice S47: readers racing for a stale view share one rebuild, and
/// every one of them sees the account's own profile.
/// SW-19: an evidence write (here the account core written again) drops the stored account
/// view until it is rebuilt. A DM sent in that window joins or runs the rebuild and goes out,
/// instead of failing because the view is unavailable.
#[tokio::test]
async fn a_send_right_after_an_evidence_write_waits_for_the_rebuilt_view() {
    let Friends { alice, bob } = friends().await;
    invalidate_account_view(&alice.app, alice.account_id);

    let delivery = alice
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&alice.device),
            alice.authority.clone(),
            bob.account_id,
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "right after the evidence write",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            3_000,
            &mut PatternEntropy(77),
        )
        .unwrap_or_else(|error| panic!("the send failed: {error:?}"));
    deliver(&alice, &bob, &delivery);
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_some()
    );
}

/// Holds `app`'s next account-view rebuild just before it publishes: the first receiver answers
/// once a rebuild got there, and sending on the second lets it publish.
fn hold_next_rebuild(app: &HubApp) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (entered, rebuilding) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
        app,
        Box::new(move |_| {
            entered.send(()).unwrap();
            released.recv().unwrap();
        }),
    );
    (rebuilding, release)
}

/// A read of the account's view, as every screen makes, whose rebuild meets this device
/// declaring itself (`declare_device`, at runtime start) just before it publishes: the
/// publication loses its compare-and-swap, and the read rebuilds again under its one claim
/// instead of failing.
#[tokio::test]
async fn a_view_read_whose_rebuild_meets_a_device_declaration_rebuilds_again() {
    let alice = local_account(ALICE_WORDS, "view-read-declaration", 19).await;
    set_name(&alice, "Alice", 1_100);
    invalidate_account_view(&alice.app, alice.account_id);
    let device = Arc::clone(&alice.device);
    let (declared, declarations) = std::sync::mpsc::channel();
    crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
        &alice.app,
        Box::new(move |app| {
            let declaration = app
                .account_checkpoints()
                .declare_device(&device, 2_900)
                .unwrap();
            declared.send(declaration).unwrap();
        }),
    );
    let refreshes = alice.app.account_view_refreshes_for_test();

    alice.app.current_checkpoint(alice.account_id).unwrap();
    assert!(
        declarations.try_recv().unwrap().is_some(),
        "the declaration was written"
    );
    assert_eq!(alice.app.account_view_refreshes_for_test() - refreshes, 1);
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_some()
    );
}

/// SW-19 follow-up: a send that finds another reader rebuilding the account's view waits for
/// that rebuild to end and takes the view it published -- told when it ends, never reading the
/// stored view again and again meanwhile (no polling), and running no rebuild of its own.
#[tokio::test]
async fn a_reader_joining_a_rebuild_is_told_when_it_ends_instead_of_polling() {
    let Friends { alice, .. } = friends().await;
    invalidate_account_view(&alice.app, alice.account_id);
    let (rebuilding, release) = hold_next_rebuild(&alice.app);
    let refreshes = alice.app.account_view_refreshes_for_test();

    std::thread::scope(|scope| {
        let rebuilder = scope.spawn(|| alice.app.current_view(alice.account_id).unwrap());
        rebuilding.recv().unwrap();
        let reads = alice.app.account_view_wait_reads_for_test();
        let waiter = scope.spawn(|| {
            alice
                .app
                .current_view_within(alice.account_id, std::time::Duration::from_secs(30))
                .unwrap()
        });
        std::thread::sleep(std::time::Duration::from_millis(400));
        release.send(()).unwrap();
        let rebuilt = rebuilder.join().unwrap();
        assert_eq!(waiter.join().unwrap(), Some(rebuilt));
        let polled = alice.app.account_view_wait_reads_for_test() - reads;
        assert!(
            polled <= 2,
            "the waiting reader read the stored view {polled} times while the rebuild ran"
        );
    });
    assert_eq!(
        alice.app.account_view_refreshes_for_test() - refreshes,
        1,
        "the waiting reader rebuilt the view again"
    );
}

/// MEDIUM-2: a typing notice is best effort and runs in the shared document CPU lane, so its
/// contact check reads the stored current view only: with the view stale it neither waits for
/// another reader's rebuild nor runs one, and the notice counts as no contact.
#[tokio::test]
async fn typing_never_waits_for_or_runs_an_account_view_rebuild() {
    let Friends { alice, bob } = friends().await;
    invalidate_account_view(&alice.app, alice.account_id);
    let refreshes = alice.app.account_view_refreshes_for_test();
    assert!(!alice.app.dm_typing_active(alice.account_id, bob.account_id));
    assert_eq!(
        alice.app.account_view_refreshes_for_test(),
        refreshes,
        "a typing check rebuilt the account view"
    );

    let (rebuilding, release) = hold_next_rebuild(&alice.app);
    std::thread::scope(|scope| {
        let rebuilder = scope.spawn(|| alice.app.current_view(alice.account_id).unwrap());
        rebuilding.recv().unwrap();
        let started = std::time::Instant::now();
        assert!(!alice.app.dm_typing_active(alice.account_id, bob.account_id));
        let waited = started.elapsed();
        release.send(()).unwrap();
        rebuilder.join().unwrap();
        assert!(
            waited < std::time::Duration::from_secs(1),
            "a typing check waited {waited:?} for another reader's rebuild"
        );
    });
}

#[tokio::test]
async fn concurrent_readers_of_a_stale_view_share_one_rebuild() {
    let Friends { alice, .. } = friends().await;
    invalidate_account_view(&alice.app, alice.account_id);
    let before = alice.app.account_view_refreshes_for_test();

    std::thread::scope(|scope| {
        let readers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    alice
                        .app
                        .current_checkpoint(alice.account_id)
                        .unwrap()
                        .snapshot
                        .id_body
                        .profile
                        .map(|profile| profile.display_name.as_str().to_owned())
                })
            })
            .collect();
        for reader in readers {
            assert_eq!(reader.join().unwrap().as_deref(), Some("Alice"));
        }
    });
    assert_eq!(
        alice.app.account_view_refreshes_for_test() - before,
        1,
        "every stale reader rebuilt the view on its own"
    );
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

/// Leaves `account_id`'s stored view stale: its account core is written again, unchanged, which
/// drops the checkpoint as any account-core write does.
fn invalidate_account_view(app: &HubApp, account_id: AccountId) {
    let entry = app
        .store()
        .documents()
        .catalog_entries(account_id)
        .unwrap()
        .into_iter()
        .find(|entry| {
            entry.descriptor.account.as_ref().is_some_and(|body| {
                body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
            })
        })
        .unwrap();
    let descriptor =
        hub_store::DocumentDescriptor::new(account_id, entry.descriptor.account.unwrap()).unwrap();
    let snapshot = app
        .store()
        .documents()
        .get(account_id, descriptor.document_id)
        .unwrap()
        .unwrap();
    app.store()
        .documents()
        .compare_and_replace(
            &descriptor,
            Some(snapshot.revision),
            &snapshot.heads,
            &snapshot.bytes,
        )
        .unwrap();
    assert!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(account_id)
            .unwrap()
            .is_none()
    );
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
) -> hub_core::hub_card::HubCard {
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
            iroh_endpoint_id: authority.manifest().id_body.active_devices.as_slice()[0]
                .iroh_endpoint_id,
            route: None,
            manifest_id: authority.manifest().manifest_id,
            manifest_generation: authority.manifest().id_body.generation,
            inline_manifest_proof: Some(proof),
        })
        .unwrap()
}

struct AccountFixture {
    root: RootSigningKey,
    device: DeviceKeyBundle,
    authorization: hub_core::governance::GovernanceEnvelope,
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

/// App-content #13: a contact whose card did not queue waits for its retry, doubling up to an
/// hour; a queued contact, one no longer due, or a changed card ends the wait.
#[test]
fn a_contact_whose_card_did_not_queue_backs_off_until_the_card_changes() {
    use super::{PeerBackoff, ProfilePublicationReport, RETRY_BASE, RETRY_MAX};
    let peer = AccountId::from_bytes([1; 32]);
    let card = hub_store::ProfileCardPublication {
        profile_revision: 1,
        manifest_id: hub_core::ids::ManifestId::from_bytes([2; 32]),
    };
    let report = |failed: bool, skipped: bool| ProfilePublicationReport {
        failed: if failed { vec![peer] } else { Vec::new() },
        skipped: if skipped { vec![peer] } else { Vec::new() },
        card: Some(card),
        ..ProfilePublicationReport::default()
    };
    let now = tokio::time::Instant::now();
    let mut backoff = PeerBackoff::default();
    backoff.record(&report(true, false), now);
    assert_eq!(backoff.next_due(), Some(now + RETRY_BASE));
    assert!(backoff.waiting(peer, &card, now));
    let changed = hub_store::ProfileCardPublication {
        profile_revision: 2,
        ..card
    };
    assert!(!backoff.waiting(peer, &changed, now));

    // Skipped while waiting: the retry stands. Each failure doubles it, up to the cap.
    backoff.record(&report(false, true), now);
    assert_eq!(backoff.next_due(), Some(now + RETRY_BASE));
    for _ in 0..12 {
        backoff.record(&report(true, false), now);
    }
    assert_eq!(backoff.next_due(), Some(now + RETRY_MAX));
    assert!(!backoff.waiting(peer, &card, now + RETRY_MAX));

    // Queued, or no longer due: forgotten.
    backoff.record(&report(false, false), now);
    assert_eq!(backoff.next_due(), None);
}

#[tokio::test]
async fn ordinary_dm_authoring_uses_no_full_checkpoint_decode() {
    let Friends { alice, bob } = friends().await;
    hub_store::take_account_checkpoint_decodes_for_test();
    let _ = crate::account_view_publication::take_full_peer_folds_for_test();
    alice
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&alice.device),
            alice.authority.clone(),
            bob.account_id,
            hub_core::wire::ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "indexed contact authorization",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            2_000,
            &mut PatternEntropy(160),
        )
        .unwrap();
    assert_eq!(hub_store::take_account_checkpoint_decodes_for_test(), 0);
    assert_eq!(
        crate::account_view_publication::take_full_peer_folds_for_test(),
        0,
        "a message must not rebuild every peer"
    );
}

#[tokio::test]
async fn a_profile_batch_rechecks_committed_blocks_and_unfriends() {
    for block in [false, true] {
        let Friends { alice, bob } = friends().await;
        let publication = alice.app.profile_publication();
        let mut plan = publication
            .prepare(&alice.device, 2_000, |_, _| false)
            .unwrap();
        // A full batch then a queued recipient of the same real relationship isolates the
        // authorization boundary from provisioning 33 separate accounts.
        plan.due =
            std::iter::repeat_n(bob.account_id, super::PROFILE_PUBLICATION_BATCH + 1).collect();
        assert!(
            !publication
                .publish_batch(&alice.device, 2_000, &mut plan)
                .unwrap()
        );
        assert_eq!(plan.report.queued.len(), super::PROFILE_PUBLICATION_BATCH);
        if block {
            alice
                .app
                .friend_private_decisions()
                .block(&alice.device, bob.account_id, 3_000)
                .unwrap();
        } else {
            alice
                .app
                .friend_private_decisions()
                .remove_friend(&alice.device, bob.account_id, 3_000)
                .unwrap();
        }
        assert!(
            publication
                .publish_batch(&alice.device, 3_100, &mut plan)
                .unwrap()
        );
        assert_eq!(plan.report.queued.len(), super::PROFILE_PUBLICATION_BATCH);
        assert_eq!(plan.report.failed, vec![bob.account_id]);
    }
}

#[tokio::test]
async fn a_block_after_profile_preflight_cannot_commit_outbox_or_publication_marker() {
    let Friends { alice, bob } = friends().await;
    let device = Arc::clone(&alice.device);
    let peer = bob.account_id;
    crate::friend_test_hooks::set_before_generic_enqueue_hook(
        &alice.app,
        Box::new(move |app| {
            app.friend_private_decisions()
                .block(&device, peer, 3_000)
                .unwrap();
        }),
    );
    let report = alice
        .app
        .profile_publication()
        .publish(&alice.device, 2_000)
        .unwrap();
    assert!(report.queued.is_empty());
    assert_eq!(report.failed, vec![peer]);
    assert!(
        !alice
            .app
            .store()
            .profile_card_publications()
            .unwrap()
            .contains_key(&peer)
    );
}

#[tokio::test]
async fn three_thousand_profile_recipients_resume_in_bounded_batches_without_checkpoint_fanout() {
    use hub_crypto::OsEntropy;
    struct Seed([u8; 32]);
    impl EntropySource for Seed {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            for (n, byte) in bytes.iter_mut().enumerate() {
                *byte = self.0[n % 32];
            }
            Ok(())
        }
    }
    let peer_device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let peers: Vec<_> = (0..3_000u32)
        .map(|n| {
            let mnemonic = AccountMnemonic::generate(&mut Seed(blake3::derive_key(
                "limits-publication-peer",
                &n.to_be_bytes(),
            )))
            .unwrap();
            let root = mnemonic.derive_root_signing_key().unwrap();
            let authorization = root
                .authorize_device(
                    &peer_device,
                    IrohEndpointId::from_bytes([40; 32]),
                    Default::default(),
                    0,
                )
                .unwrap();
            (root.account_id(), authorization)
        })
        .collect();
    let (_directory, app, local) = crate::limits_test_support::contacts_profiled_with_accounts(
        peers.iter().map(|(peer, _)| *peer).collect(),
    );
    let app = Arc::new(app);
    let checkpoint = app.current_checkpoint(local).unwrap();
    hub_store::reserve_relationship_peers_for_test(
        app.store(),
        local,
        &peers.iter().map(|(peer, _)| *peer).collect::<Vec<_>>(),
    );
    for (peer, authorization) in &peers {
        app.store()
            .peer_governance()
            .merge_verified_closure(local, *peer, std::slice::from_ref(authorization))
            .unwrap();
    }
    hub_store::install_account_checkpoint_for_test(app.store(), &checkpoint);
    let password = VaultPassword::new("limits projection fixture");
    let unlocked = app.unlock_local_device_password(&password, 1).unwrap();
    let device = unlocked.signing_device();
    // The projection fixture is trusted stored acceptance, not 3,000 source documents.
    // Author the card against real own-profile evidence before installing that projection;
    // every recipient still traverses normal cryptography and both fresh authorization checks.
    let card = app
        .store()
        .profile_cache()
        .get(local, local)
        .unwrap()
        .unwrap()
        .card()
        .clone();
    let authority = app.current_manifest_authority(local).unwrap();
    let mut due = peers.iter().map(|(peer, _)| *peer).collect::<Vec<_>>();
    due.sort();
    let prepared = super::PublicationPlan {
        report: super::ProfilePublicationReport {
            card: Some(hub_store::ProfileCardPublication {
                profile_revision: card.unsigned.profile_revision,
                manifest_id: card.unsigned.manifest_id,
            }),
            ..Default::default()
        },
        due: due.into(),
        stale: Default::default(),
        payload: Some(super::PublicationPayload {
            local,
            authority,
            content_type: hub_core::wire::ContentType::new(
                hub_core::profile_card::PROFILE_CARD_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            bytes: encode_canonical_body(&card).unwrap(),
        }),
    };
    hub_store::install_account_checkpoint_for_test(app.store(), &checkpoint);
    assert_eq!(
        app.store()
            .account_views()
            .accepted_contact_status(local, prepared.due[0])
            .unwrap(),
        Some(true)
    );
    // Exercise one real recipient directly so fixture authority failures retain their exact
    // error instead of the runtime's best-effort fan-out report.
    let payload = prepared.payload.as_ref().unwrap();
    app.friend_packet_authoring()
        .enqueue_with_payload_class(
            device,
            payload.authority.clone(),
            prepared.due[0],
            payload.content_type.clone(),
            hub_core::wire::PayloadClass::INLINE,
            &payload.bytes,
            2_000,
            &mut OsEntropy,
        )
        .expect("capacity fixture recipient is authorable");
    let cancel = tokio_util::sync::CancellationToken::new();
    let cancelled = cancel.clone();
    crate::friend_test_hooks::set_before_generic_enqueue_hook(
        &app,
        Box::new(move |_| cancelled.cancel()),
    );
    hub_store::take_account_checkpoint_decodes_for_test();
    let start = std::time::Instant::now();
    let mut first_plan = prepared;
    // The direct diagnostic enqueue above is already durable and must be skipped on resume.
    first_plan.due.pop_front();
    assert!(
        !super::publish_prepared(&app, device, 2_000, &mut first_plan, &cancel)
            .await
            .unwrap()
    );
    assert_eq!(
        app.store().profile_card_publications().unwrap().len(),
        super::PROFILE_PUBLICATION_BATCH + 1
    );
    // Durable publication markers, rather than a volatile cursor, skip the cancelled pass's cards.
    let publication = app.profile_publication();
    // Reconstruct from durable publication markers as a restarted runtime does.
    let published = app.store().profile_card_publications().unwrap();
    let mut plan = first_plan;
    plan.due = peers
        .iter()
        .map(|(peer, _)| *peer)
        .filter(|peer| !published.contains_key(peer))
        .collect();
    plan.report.queued.clear();
    plan.report.failed.clear();
    let mut batches = 2;
    loop {
        let before = plan.report.queued.len();
        let complete = publication.publish_batch(device, 2_000, &mut plan).unwrap();
        assert!(plan.report.queued.len() - before <= super::PROFILE_PUBLICATION_BATCH);
        batches += 1;
        if complete {
            break;
        }
    }
    assert!(plan.report.failed.is_empty(), "{:?}", plan.report.failed);
    assert_eq!(
        plan.report.queued.len() + super::PROFILE_PUBLICATION_BATCH + 1,
        3_000
    );
    assert_eq!(
        app.store().profile_card_publications().unwrap().len(),
        3_000
    );
    let decodes = hub_store::take_account_checkpoint_decodes_for_test();
    assert!(decodes <= 8, "{decodes} full checkpoint decodes");
    let mut count = 0;
    let mut cursor = None;
    loop {
        let (page, next) = app
            .store()
            .outbox()
            .pending_account_page(local, cursor, 100)
            .unwrap();
        assert!(page.iter().all(|d| d.envelope.content_type.as_str()
            == hub_core::profile_card::PROFILE_CARD_CONTENT_TYPE));
        count += page.len();
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(count, 3_000);
    eprintln!(
        "LIMIT-10 recipients=3000 old_checkpoint_decodes=6000 new_checkpoint_decodes={decodes} old_commits=6000 new_enqueue_and_marker_commits=3000 max_batch=32 batches={batches} elapsed={:?}",
        start.elapsed()
    );
}

/// Arms `left` rebuilds of `account`'s view in `app` to lose their publication: each writes the
/// account's evidence again just before it publishes, as a concurrent write would.
fn beat_view_rebuilds(app: &HubApp, account: AccountId, left: usize) {
    if left == 0 {
        return;
    }
    crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
        app,
        Box::new(move |app| {
            hub_store::touch_account_evidence_for_test(app.store(), account);
            beat_view_rebuilds(app, account, left - 1);
        }),
    );
}

/// The name and the friends `local`'s ready projection shows.
fn projected_name_and_friends(local: &LocalAccount) -> (Option<String>, Vec<AccountId>) {
    let projected = local
        .app
        .project_ready_account(local.account_id, 9_000)
        .unwrap()
        .account;
    (
        projected.profile.map(|profile| profile.display_name),
        projected
            .contacts
            .into_iter()
            .filter(|contact| contact.state == AccountContactState::Accepted)
            .map(|contact| contact.account_id)
            .collect(),
    )
}

/// 0.0.1 test #117: evidence written while a projection's rebuild publishes beats that rebuild
/// on every attempt (`CandidateChanged`). The projection then folds the view for reading and
/// shows the account with its profile and its friend; it once projected a ready account with
/// neither, which sent the app back to onboarding.
#[tokio::test]
async fn evidence_written_during_every_rebuild_never_projects_the_account_without_its_profile() {
    let Friends { alice, bob } = friends().await;
    hub_store::touch_account_evidence_for_test(alice.app.store(), alice.account_id);
    beat_view_rebuilds(
        &alice.app,
        alice.account_id,
        crate::account_view_publication::VIEW_PUBLICATION_ATTEMPTS,
    );
    assert_eq!(
        projected_name_and_friends(&alice),
        (Some("Alice".to_owned()), vec![bob.account_id])
    );
    // Nothing beats the next rebuild: the view is published again.
    assert_eq!(
        projected_name_and_friends(&alice),
        (Some("Alice".to_owned()), vec![bob.account_id])
    );
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_some()
    );
}

/// 0.0.1 test #117: while the account view can be neither rebuilt nor folded, the projection
/// serves the last one this app read, with its profile and its friends, never a ready account
/// without them; once the view can be had again, the projection reads it.
#[tokio::test]
async fn a_view_that_cannot_be_had_serves_the_last_good_projection() {
    let Friends { alice, bob } = friends().await;
    let good = alice
        .app
        .project_ready_account(alice.account_id, 9_000)
        .unwrap();
    assert_eq!(
        projected_name_and_friends(&alice),
        (Some("Alice".to_owned()), vec![bob.account_id])
    );

    hub_store::touch_account_evidence_for_test(alice.app.store(), alice.account_id);
    crate::account_projection::FAIL_PROJECTION_VIEWS.set(true);
    let served = alice.app.project_ready_account(alice.account_id, 9_000);
    crate::account_projection::FAIL_PROJECTION_VIEWS.set(false);
    assert_eq!(served.unwrap(), good);

    set_name(&alice, "Alice B", 9_100);
    assert_eq!(
        projected_name_and_friends(&alice),
        (Some("Alice B".to_owned()), vec![bob.account_id])
    );
}
