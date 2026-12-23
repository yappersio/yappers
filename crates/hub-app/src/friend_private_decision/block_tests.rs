//! Plan slice S40c over two apps: a block ends a friendship for both sides,
//! the removal travelling from the blocker's outbox into the peer's friend
//! ingress as its mailbox copy carries it, and anyone may be blocked, a
//! friend or not. The fixture is a trimmed copy of `profile_publication`'s
//! own, per the convention of copying rather than sharing across sibling
//! test modules.

use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    friend::{FriendDisplayName, FriendPacketBody},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, FriendRequestId, IrohEndpointId},
    manifest::ManifestProofBytes,
    wire::{ContentType, RelationshipEventKind, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_net::FriendControlBody;
use hub_store::{
    IncomingShare, IncomingShareState, InitialIdentity, MessageArchiveHistoryEntry, OutboxDelivery,
    OutgoingShare, OutgoingShareState,
};
use hub_viewbase::validate_complete_governance;
use tempfile::TempDir;

use crate::{
    AccountContactState, CurrentManifestAuthority, EndedFriendship, FriendPacketIngress,
    FriendPrivateDecisionError, FriendPrivateDecisionWrite, FriendRequestIngress, HubApp,
    scoped_room::test_support::blocked_accounts_for_tests,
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
    mnemonic: AccountMnemonic,
    _directory: TempDir,
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    authority: CurrentManifestAuthority,
    card: hub_core::hub_card::HubCard,
}

/// Two apps whose accounts accepted each other.
struct Friends {
    alice: LocalAccount,
    bob: LocalAccount,
}

/// Alice asks Bob, Bob accepts, and Alice takes Bob's acceptance.
async fn friends() -> Friends {
    let alice = local_account(ALICE_WORDS, "s40c-alice", 11).await;
    let bob = local_account(BOB_WORDS, "s40c-bob", 41).await;
    befriend(&alice, &bob, 1_200, 90);
    Friends { alice, bob }
}

/// `alice` asks `bob` at `at_ms`, `bob` accepts 300 ms later, and `alice` takes the acceptance;
/// `entropy` seeds both.
fn befriend(alice: &LocalAccount, bob: &LocalAccount, at_ms: u64, entropy: u8) {
    for account in [alice, bob] {
        crate::friend_test_support::publish_own_discovery(
            account.app.store(),
            &account.device,
            &account.card,
            at_ms - 1,
        );
    }
    crate::friend_test_support::install_peer(
        &alice.app,
        &bob.mnemonic,
        &bob.device,
        bob.authority.operations(),
    );
    crate::friend_test_support::install_peer(
        &bob.app,
        &alice.mnemonic,
        &alice.device,
        alice.authority.operations(),
    );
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
            at_ms,
            &mut PatternEntropy(entropy),
        )
        .unwrap();
    let _ = crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        alice.authority.operations(),
        at_ms + 1,
    );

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
            at_ms + 300,
            &mut PatternEntropy(entropy.wrapping_add(20)),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();

    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    receive_decision(alice, decision, &decision_authority);

    for (local, peer) in [(alice, bob), (bob, alice)] {
        assert_eq!(
            contact_state(local, peer.account_id),
            Some(AccountContactState::Accepted)
        );
    }
}

/// Hands `ended`'s removal to `to`'s friend ingress as its mailbox copy
/// arrives.
fn deliver_removal(to: &LocalAccount, ended: EndedFriendship) {
    let decision = FriendControlBody::decision(ended.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &ended.authority_plan,
    );
    receive_decision(to, decision, &authority);
}

fn receive_decision(
    to: &LocalAccount,
    decision: FriendControlBody,
    authority: &hub_core::sender_authority::FinalizedArtifactAuthorityEvidence,
) {
    FriendRequestIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(decision, authority)
    .unwrap();
    to.app.rebuild_account_view(to.account_id).unwrap();
}

/// Leaves a peer-governance refresh begun and unfinished, so the peer's current manifest is
/// unavailable until the refresh completes.
fn begin_peer_refresh(local: &LocalAccount, peer: &LocalAccount) {
    let request = local
        .device
        .sign_peer_governance_request(
            hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                local_account: local.account_id,
                peer_account: peer.account_id,
                target_manifest_id: peer.authority.manifest().manifest_id,
                target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                    peer.authority
                        .manifest()
                        .id_body
                        .governance_heads
                        .as_slice()
                        .to_vec(),
                )
                .unwrap(),
                requester_device_id: local.device.device_id(),
                requester_device_generation: local.device.generation(),
                requester_manifest_id: local.authority.manifest().manifest_id,
                initiator_endpoint_id: IrohEndpointId::from_bytes([213; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([214; 32]),
                request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes([215; 32]),
                limit: 512,
            },
        )
        .unwrap();
    local
        .app
        .store()
        .peer_governance_refresh()
        .begin(request)
        .unwrap();
}

/// The state `local`'s account projection shows for its contact `peer`,
/// `None` when it lists none.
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

/// Plan slice S40c: blocking a friend ends the friendship for both sides.
/// The blocker sends an ordinary removal, which the peer's device takes
/// like any unfriend: it lists no friend and so opens no DM, and nothing it
/// holds names a block. After the unblock neither side is a friend, and a
/// second block owes the peer nothing more.
#[tokio::test]
async fn blocking_a_friend_ends_the_friendship_on_both_sides() {
    let Friends { alice, bob } = friends().await;
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.account_id, alice.account_id)
            .unwrap()
            .is_some()
    );
    let decisions = bob.app.friend_private_decisions();

    let mut blocked = decisions
        .block_ending_friendship(&bob.device, alice.account_id, 3_000)
        .unwrap();
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.account_id, alice.account_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(blocked.decision.write, FriendPrivateDecisionWrite::Inserted);
    assert_eq!(blocked.ended.len(), 1, "one friendship stood");
    let ended = blocked.ended.remove(0);
    let removal = bob
        .app
        .store()
        .mailbox()
        .load_send(hub_store::mailbox::send_intent::SendKey {
            account: bob.account_id,
            logical_id: ended.delivery.envelope.delivery_id,
            revision: 0,
            kind: hub_core::mailbox::copy::InnerKind::PACKET,
        })
        .unwrap()
        .unwrap();
    assert!(
        !removal.row.destinations.is_empty(),
        "removal retains mailbox destinations after ticket retirement"
    );

    assert_eq!(
        ended.event.unsigned.id_body.event_kind,
        RelationshipEventKind::CONTACT_REMOVED
    );
    assert_eq!(ended.delivery.envelope.to_account, alice.account_id);
    assert_eq!(
        contact_state(&bob, alice.account_id),
        Some(AccountContactState::Blocked)
    );

    deliver_removal(&alice, ended);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        None,
        "the blocked side still lists the friendship"
    );
    assert!(blocked_accounts_for_tests(&alice.app).is_empty());

    decisions
        .unblock(&bob.device, alice.account_id, 3_100)
        .unwrap();
    assert_eq!(contact_state(&bob, alice.account_id), None);
    assert_eq!(contact_state(&alice, bob.account_id), None);

    let again = decisions
        .block_ending_friendship(&bob.device, alice.account_id, 3_200)
        .unwrap();
    assert!(again.ended.is_empty(), "the friendship was already ended");
    assert_eq!(
        contact_state(&bob, alice.account_id),
        Some(AccountContactState::Blocked)
    );
}

fn share_decision_entries(app: &HubApp, account: AccountId) -> usize {
    app.store()
        .message_archive()
        .history_page(account, 0, 64, 1 << 20)
        .unwrap()
        .entries
        .iter()
        .filter(|entry| matches!(entry, MessageArchiveHistoryEntry::ShareDecision { .. }))
        .count()
}

#[tokio::test]
async fn a_peer_unfriending_removes_every_share_row_here() {
    let Friends { alice, bob } = friends().await;
    let request_id = [0x61; 16];
    let incoming = |state| IncomingShare {
        account_id: alice.account_id,
        peer_account_id: bob.account_id,
        request_id,
        days: 7,
        requester_device_id: bob.device.device_id(),
        requester_device_generation: bob.device.generation(),
        received_at_ms: 2_900,
        state,
        decided_at_ms: None,
        grant_expires_at_ms: None,
    };
    alice
        .app
        .store()
        .put_dm_history_share_incoming(&incoming(IncomingShareState::Pending))
        .unwrap();
    alice
        .app
        .store()
        .put_dm_history_share_outgoing(&OutgoingShare {
            account_id: alice.account_id,
            peer_account_id: bob.account_id,
            request_id,
            days: 7,
            asked_at_ms: 2_900,
            state: OutgoingShareState::Asked,
            grant: None,
            server_device_id: None,
            cursor: None,
            imported: 0,
            estimate: None,
        })
        .unwrap();
    crate::dm_history_share::decline(
        &alice.app,
        alice.account_id,
        bob.account_id,
        request_id,
        3_000,
    )
    .unwrap();
    // The pending row returns, while its decision stays in the log as a sibling read would
    // find it.
    alice
        .app
        .store()
        .put_dm_history_share_incoming(&incoming(IncomingShareState::Pending))
        .unwrap();
    assert_eq!(share_decision_entries(&alice.app, alice.account_id), 1);
    assert_eq!(
        alice
            .app
            .store()
            .dm_history_share_pending(alice.account_id)
            .unwrap()
            .len(),
        1
    );

    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_100)
        .unwrap();
    assert_eq!(ended.len(), 1);
    deliver_removal(&alice, ended.remove(0));
    alice
        .app
        .friend_private_decisions()
        .retire_ended(&alice.device, bob.account_id, 3_200)
        .unwrap();

    assert!(
        alice
            .app
            .store()
            .dm_history_share_incoming(alice.account_id, bob.account_id)
            .unwrap()
            .is_none()
    );
    assert!(
        alice
            .app
            .store()
            .dm_history_share_outgoing(alice.account_id, bob.account_id)
            .unwrap()
            .is_none()
    );
    assert!(
        alice
            .app
            .store()
            .dm_history_share_pending(alice.account_id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(share_decision_entries(&alice.app, alice.account_id), 0);
}

#[tokio::test]
async fn blocked_peer_receives_only_the_queued_removal_through_retry_after_restart() {
    use crate::{DeliveryRetryRoute, DeliveryRetryRuntime, DeliveryRetryRuntimeConfig};
    use hub_net::{EndpointMode, FriendRequestHandler, HubProtocol, HubRouterBuilder};
    let Friends { alice, mut bob } = friends().await;
    let now = hub_core::time::unix_now_ms_saturating();
    // Timestamp-seeded fixture IDs put a full pending page before the removal.
    let base = now - now % 251 + 1;
    let ordinary: Vec<_> = (0..101)
        .map(|offset| queue_dm(&bob, &alice, "must not be sent", base + offset))
        .collect();
    bob.app
        .friend_private_decisions()
        .block(&bob.device, alice.account_id, now + 1)
        .unwrap();
    let ended = bob
        .app
        .friend_authoring()
        .end_friendship(
            &*bob.device,
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            now + 2,
            &mut PatternEntropy(210),
        )
        .unwrap();
    let removal_id = ended[0].delivery.envelope.delivery_id;
    assert!(
        ordinary
            .iter()
            .all(|delivery| delivery.envelope.delivery_id < removal_id)
    );
    assert!(
        bob.app
            .friend_private_decisions()
            .block_ending_friendship(&bob.device, alice.account_id, now + 3)
            .unwrap()
            .ended
            .is_empty()
    );
    drop(ended);
    drop(bob.app);
    bob.app = Arc::new(HubApp::open(Some(bob._directory.path())).unwrap());
    let selected =
        crate::queued_friend_control::owned_removals(&bob.app, &bob.device, bob.account_id)
            .unwrap();
    assert_eq!(selected.get(&alice.account_id), Some(&removal_id));
    let prefix = bob
        .app
        .store()
        .outbox()
        .pending_due_for_route(u64::MAX, bob.account_id, alice.account_id, 100)
        .unwrap();
    assert_eq!(prefix.len(), 100);
    assert!(
        prefix
            .iter()
            .all(|delivery| delivery.envelope.delivery_id != removal_id)
    );
    let receiver = alice
        .app
        .unlock_local_device_password(&VaultPassword::new("s40c-alice"), now + 2)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.authority.clone(),
    )
    .unwrap();
    let router = HubRouterBuilder::new(receiver.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRequest,
            FriendRequestHandler::new(ingress),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let sender = bob
        .app
        .unlock_local_device_password(&VaultPassword::new("s40c-bob"), now + 2)
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let lookup = iroh::address_lookup::memory::MemoryLookup::new();
    lookup.add_endpoint_info(receiver.endpoint().addr());
    sender.endpoint().address_lookup().unwrap().add(lookup);
    let route = DeliveryRetryRoute::new(
        &bob.app,
        Arc::clone(&bob.device),
        bob.account_id,
        alice.account_id,
        now + 2,
    )
    .unwrap()
    .for_owned_removal(selected[&alice.account_id]);
    let mut retry = DeliveryRetryRuntime::spawn(
        Arc::clone(&bob.app),
        sender.endpoint().clone(),
        Arc::clone(&bob.device),
        vec![route],
        DeliveryRetryRuntimeConfig::default(),
    )
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), retry.wait_startup())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            let settled = bob
                .app
                .store()
                .outbox()
                .get(removal_id)
                .unwrap()
                .is_none_or(|delivery| delivery.state == hub_store::OutboxState::Delivered);
            if settled
                && contact_state(&alice, bob.account_id) != Some(AccountContactState::Accepted)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the retry actor delivers the queued removal");
    assert!(
        bob.app
            .store()
            .outbox()
            .get(removal_id)
            .unwrap()
            .is_none_or(|delivery| delivery.state == hub_store::OutboxState::Delivered)
    );
    assert!(ordinary.iter().all(|delivery| {
        bob.app
            .store()
            .outbox()
            .get(delivery.envelope.delivery_id)
            .unwrap()
            .is_none_or(|queued| queued.state != hub_store::OutboxState::Delivered)
    }));
    assert_ne!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
    assert_eq!(
        contact_state(&bob, alice.account_id),
        Some(AccountContactState::Blocked)
    );
    assert!(
        crate::queued_friend_control::owned_removals(&bob.app, &bob.device, bob.account_id)
            .unwrap()
            .is_empty()
    );
    retry.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
    receiver.shutdown().await;
    sender.shutdown().await;
}

/// Decision, 2026-09-28 ("adding a friend has no unfriend"): removing a friend
/// ends the friendship on both sides with the removal a block sends, and
/// records no block; removing again, or removing a non-friend, is refused.
#[tokio::test]
async fn removing_a_friend_ends_the_friendship_on_both_sides_without_a_block() {
    let Friends { alice, bob } = friends().await;
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.account_id, alice.account_id)
            .unwrap()
            .is_some()
    );
    let decisions = bob.app.friend_private_decisions();

    let mut ended = decisions
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap();
    assert!(
        bob.app
            .store()
            .mailbox()
            .load_ticket(bob.account_id, alice.account_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(ended.len(), 1, "one friendship stood");
    let removal = ended.remove(0);
    assert_eq!(
        removal.event.unsigned.id_body.event_kind,
        RelationshipEventKind::CONTACT_REMOVED
    );
    assert_eq!(removal.delivery.envelope.to_account, alice.account_id);
    assert_eq!(contact_state(&bob, alice.account_id), None);
    assert!(blocked_accounts_for_tests(&bob.app).is_empty());

    deliver_removal(&alice, removal);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        None,
        "the peer still lists the friendship"
    );
    assert!(blocked_accounts_for_tests(&alice.app).is_empty());

    assert!(matches!(
        decisions.remove_friend(&bob.device, alice.account_id, 3_100),
        Err(FriendPrivateDecisionError::NotFriends)
    ));
}

/// Plan slice S40c: an account with nothing between it and the blocker --
/// a Space member picked from the member list -- is blocked all the same:
/// it is listed blocked, with no request and no profile, every Space surface
/// reads it among the blocks, and no removal is owed. Its unblock leaves no
/// contact behind.
#[tokio::test]
async fn a_space_member_who_is_no_contact_can_be_blocked_and_unblocked() {
    let alice = local_account(ALICE_WORDS, "s40c-alone", 13).await;
    let carol = local_account(CAROL_WORDS, "s40c-carol", 71).await;
    // What a Space session stores of a member that is no contact.
    trust_peer_authority(&alice.app, alice.account_id, &carol.authority);
    assert_eq!(contact_state(&alice, carol.account_id), None);
    let decisions = alice.app.friend_private_decisions();

    let blocked = decisions
        .block_ending_friendship(&alice.device, carol.account_id, 3_000)
        .unwrap();
    assert_eq!(blocked.decision.write, FriendPrivateDecisionWrite::Inserted);
    assert!(blocked.ended.is_empty(), "no friendship stood");
    let contact = alice
        .app
        .project_account(alice.account_id, 9_000)
        .unwrap()
        .contacts
        .into_iter()
        .find(|contact| contact.account_id == carol.account_id)
        .expect("the blocked member is listed");
    assert_eq!(contact.state, AccountContactState::Blocked);
    assert_eq!(contact.request_id, None);
    assert!(contact.profile.is_none());
    assert!(blocked_accounts_for_tests(&alice.app).contains(&carol.account_id));
    // P-NO-CAPS D2: the block takes no contact entry, only its row of the block index.
    let view = alice.app.current_checkpoint(alice.account_id).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .all(|contact| contact.peer_account != carol.account_id)
    );
    assert_eq!(
        alice
            .app
            .store()
            .account_block(alice.account_id, carol.account_id)
            .unwrap(),
        Some(blocked.decision.operation_id)
    );

    let repeated = decisions
        .block(&alice.device, carol.account_id, 3_050)
        .unwrap();
    assert_eq!(repeated.write, FriendPrivateDecisionWrite::AlreadyApplied);

    decisions
        .unblock(&alice.device, carol.account_id, 3_100)
        .unwrap();
    assert_eq!(contact_state(&alice, carol.account_id), None);
    assert!(!blocked_accounts_for_tests(&alice.app).contains(&carol.account_id));
}

/// A block made as the network runtime starts races this device declaring itself in the
/// account core (`declare_device`). That write lands while the block's view rebuild is about to
/// publish, so the publication loses its compare-and-swap; the rebuild runs again and the block
/// is written.
#[tokio::test]
async fn a_block_whose_view_rebuild_meets_a_device_declaration_is_written() {
    let alice = local_account(ALICE_WORDS, "declaration-alice", 17).await;
    let carol = local_account(CAROL_WORDS, "declaration-carol", 77).await;
    trust_peer_authority(&alice.app, alice.account_id, &carol.authority);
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

    let blocked = alice
        .app
        .friend_private_decisions()
        .block(&alice.device, carol.account_id, 3_000)
        .unwrap();
    assert!(
        declarations.try_recv().unwrap().is_some(),
        "the declaration was written"
    );
    assert_eq!(blocked.write, FriendPrivateDecisionWrite::Inserted);
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Blocked)
    );
}

/// `from` queues a DM to `to` written at `at_ms`, as its outbox holds it.
fn queue_dm(from: &LocalAccount, to: &LocalAccount, text: &str, at_ms: u64) -> OutboxDelivery {
    queue_packet(
        from,
        to,
        ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
        &hub_core::direct_message::DirectMessage::encode_text(text, None, low_id_salt(from, at_ms))
            .unwrap(),
        at_ms,
    )
}

/// A1: a salt, seeded by `at_ms`, whose bound delivery id starts with a zero byte, so these
/// DMs sort before a pending control whose id the fixture entropy fills with a high byte.
fn low_id_salt(from: &LocalAccount, at_ms: u64) -> hub_core::direct_message::DeliveryIdSalt {
    (0_u64..)
        .map(|attempt| {
            let mut salt = [0; 16];
            salt[..8].copy_from_slice(&at_ms.to_be_bytes());
            salt[8..].copy_from_slice(&attempt.to_be_bytes());
            salt
        })
        .find(|salt| {
            hub_core::direct_message::dm_delivery_id(from.account_id, salt).as_bytes()[0] == 0
        })
        .unwrap()
}

/// `from` queues a packet of `content_type` to `to` written at `at_ms`, as its outbox holds it.
fn queue_packet(
    from: &LocalAccount,
    to: &LocalAccount,
    content_type: ContentType,
    payload: &[u8],
    at_ms: u64,
) -> OutboxDelivery {
    from.app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&from.device),
            from.authority.clone(),
            to.account_id,
            content_type,
            payload,
            at_ms,
            &mut PatternEntropy(u8::try_from(at_ms % 251).unwrap()),
        )
        .unwrap()
}

/// How `delivery` reaches its recipient.
#[derive(Clone, Copy)]
enum Path {
    /// Straight from the sender's device, at `now_ms` by the recipient's clock.
    Direct { now_ms: u64 },
    /// As its mailbox copy.
    Mailbox,
}

/// Hands `delivery`, one of `from`'s, to `to`'s packet ingress along `path`.
fn deliver_dm(
    from: &LocalAccount,
    to: &LocalAccount,
    delivery: &OutboxDelivery,
    path: Path,
) -> Result<hub_net::PreparedFriendReceipt, crate::FriendPacketIngressError> {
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
    let ingress = FriendPacketIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap();
    match path {
        Path::Direct { now_ms } => {
            let endpoint =
                from.authority.manifest().id_body.active_devices.as_slice()[0].iroh_endpoint_id;
            ingress.receive_at_with_finalized_authority_for_test(
                hub_net::AuthenticatedTransportPeer::from_endpoint_id(endpoint),
                body,
                &finalized,
                now_ms,
            )
        }
        Path::Mailbox => ingress.receive_from_mailbox_with_finalized_authority(body, &finalized),
    }
}

/// The texts of the DMs `local` shows in its conversation with `peer`, oldest first.
fn shown_dms(local: &LocalAccount, peer: AccountId) -> Vec<String> {
    let mut texts: Vec<String> = local
        .app
        .message_history()
        .page(&local.device, local.account_id, peer, None, 50)
        .unwrap()
        .messages
        .into_iter()
        .map(|message| message.text)
        .collect();
    texts.reverse();
    texts
}

/// Swarm finding (2026-10-11), as on Discord: a DM its sender wrote while the recipient blocked
/// it -- its signed time in `[block, unblock)`, no skew widening either end -- is never shown,
/// not even after the unblock and a new friendship, whether it arrives straight from the
/// sender's device or as its mailbox copy, even one written 1 s before the unblock. It is
/// receipted all the same, so neither the sender's outbox nor the mailbox offers it forever. A
/// DM written 1 s after the unblock shows as any other.
#[tokio::test]
async fn a_dm_written_during_a_block_never_shows_after_the_unblock() {
    const BLOCKED_AT: u64 = 1_000_000;
    const UNBLOCKED_AT: u64 = 1_600_000;
    let Friends { alice, bob } = friends().await;
    let decisions = alice.app.friend_private_decisions();
    let mut blocked = decisions
        .block_ending_friendship(&alice.device, bob.account_id, BLOCKED_AT)
        .unwrap();
    let removal = blocked.ended.remove(0);

    // Bob, not yet told, writes twice while Alice blocks him, the last 1 s before the unblock.
    let direct = queue_dm(
        &bob,
        &alice,
        "written while blocked, direct",
        BLOCKED_AT + 60_000,
    );
    let mailboxed = queue_dm(
        &bob,
        &alice,
        "written while blocked, mailbox",
        UNBLOCKED_AT - 1_000,
    );
    assert!(
        deliver_dm(
            &bob,
            &alice,
            &direct,
            Path::Direct {
                now_ms: BLOCKED_AT + 61_000
            }
        )
        .is_err(),
        "refused while the block stands"
    );
    deliver_removal(&bob, removal);

    decisions
        .unblock(&alice.device, bob.account_id, UNBLOCKED_AT)
        .unwrap();
    assert_eq!(
        alice
            .app
            .store()
            .account_block_intervals(alice.account_id, bob.account_id)
            .unwrap()
            .iter()
            .map(|interval| (interval.blocked_at_ms, interval.unblocked_at_ms))
            .collect::<Vec<_>>(),
        vec![(BLOCKED_AT, Some(UNBLOCKED_AT))]
    );
    befriend(&alice, &bob, UNBLOCKED_AT + 200, 150);

    // Both arrive once the two are friends again: receipted, never shown.
    deliver_dm(
        &bob,
        &alice,
        &direct,
        Path::Direct {
            now_ms: UNBLOCKED_AT + 3_000,
        },
    )
    .expect("a DM written during the block is receipted");
    deliver_dm(&bob, &alice, &direct, Path::Mailbox)
        .expect("its mailbox copy is receipted as a duplicate");
    deliver_dm(&bob, &alice, &mailboxed, Path::Mailbox)
        .expect("a mailbox copy written during the block is receipted");
    assert_eq!(shown_dms(&alice, bob.account_id), Vec::<String>::new());

    // Written 1 s after the unblock: shown.
    let after_at = UNBLOCKED_AT + 1_000;
    let after = queue_dm(&bob, &alice, "written after the unblock", after_at);
    deliver_dm(
        &bob,
        &alice,
        &after,
        Path::Direct {
            now_ms: after_at + 1_000,
        },
    )
    .unwrap();
    assert_eq!(
        shown_dms(&alice, bob.account_id),
        vec!["written after the unblock".to_owned()]
    );
}

/// External findings 5, A3: a GIF DM its sender wrote while the recipient blocked it is a DM
/// like any other -- receipted after the unblock, never shown -- whether it arrives straight
/// from the sender's device or as its mailbox copy.
#[tokio::test]
async fn a_gif_written_during_a_block_never_shows_after_the_unblock() {
    const BLOCKED_AT: u64 = 1_000_000;
    const UNBLOCKED_AT: u64 = 1_600_000;
    let Friends { alice, bob } = friends().await;
    let decisions = alice.app.friend_private_decisions();
    let mut blocked = decisions
        .block_ending_friendship(&alice.device, bob.account_id, BLOCKED_AT)
        .unwrap();
    let removal = blocked.ended.remove(0);
    let gif = hub_core::giphy::GiphyGif {
        id: hub_core::giphy::GiphyGifId::parse("abc123").unwrap(),
        title: hub_core::giphy::GiphyTitle::sanitized("A waving crab"),
        animated_url: hub_core::giphy::GiphyMediaUrl::parse(
            "https://media.giphy.com/media/abc123/giphy.gif",
        )
        .unwrap(),
        still_url: hub_core::giphy::GiphyMediaUrl::parse(
            "https://media.giphy.com/media/abc123/giphy_s.gif",
        )
        .unwrap(),
        width: 480,
        height: 270,
    };
    let draft = bob
        .app
        .message_history()
        .direct_message_gif(bob.account_id, alice.account_id, gif, None)
        .unwrap();
    let during = queue_packet(
        &bob,
        &alice,
        draft.content_type,
        &draft.payload,
        BLOCKED_AT + 60_000,
    );
    deliver_removal(&bob, removal);
    decisions
        .unblock(&alice.device, bob.account_id, UNBLOCKED_AT)
        .unwrap();
    befriend(&alice, &bob, UNBLOCKED_AT + 200, 150);

    deliver_dm(
        &bob,
        &alice,
        &during,
        Path::Direct {
            now_ms: UNBLOCKED_AT + 3_000,
        },
    )
    .expect("a GIF written during the block is receipted");
    deliver_dm(&bob, &alice, &during, Path::Mailbox)
        .expect("its mailbox copy is receipted as a duplicate");
    assert!(
        alice
            .app
            .message_history()
            .page(&alice.device, alice.account_id, bob.account_id, None, 50)
            .unwrap()
            .messages
            .is_empty(),
        "a GIF written during the block never shows"
    );
}

/// PM-16: a delete for everyone its sender wrote while the recipient blocked it is ignored like
/// any other item written then -- receipted, never applied -- whether it arrives straight from
/// the sender's device or as its mailbox copy, so the DM it names, written before the block,
/// still shows after the unblock.
#[tokio::test]
async fn a_delete_written_during_a_block_is_ignored_after_the_unblock() {
    const BLOCKED_AT: u64 = 1_000_000;
    const UNBLOCKED_AT: u64 = 1_600_000;
    let Friends { alice, bob } = friends().await;
    let before = queue_dm(
        &bob,
        &alice,
        "written before the block",
        BLOCKED_AT - 60_000,
    );
    deliver_dm(
        &bob,
        &alice,
        &before,
        Path::Direct {
            now_ms: BLOCKED_AT - 59_000,
        },
    )
    .unwrap();
    assert_eq!(
        shown_dms(&alice, bob.account_id),
        vec!["written before the block".to_owned()]
    );

    let decisions = alice.app.friend_private_decisions();
    let mut blocked = decisions
        .block_ending_friendship(&alice.device, bob.account_id, BLOCKED_AT)
        .unwrap();
    let removal = blocked.ended.remove(0);
    // Bob, not yet told, deletes it for everyone while Alice blocks him.
    let draft = bob
        .app
        .message_history()
        .prepare_delete_draft(
            bob.account_id,
            alice.account_id,
            before.envelope.delivery_id,
        )
        .unwrap();
    let delete = queue_packet(
        &bob,
        &alice,
        draft.content_type,
        &draft.payload,
        BLOCKED_AT + 60_000,
    );
    deliver_removal(&bob, removal);
    decisions
        .unblock(&alice.device, bob.account_id, UNBLOCKED_AT)
        .unwrap();
    befriend(&alice, &bob, UNBLOCKED_AT + 200, 150);

    deliver_dm(
        &bob,
        &alice,
        &delete,
        Path::Direct {
            now_ms: UNBLOCKED_AT + 3_000,
        },
    )
    .expect("a delete written during the block is receipted");
    deliver_dm(&bob, &alice, &delete, Path::Mailbox)
        .expect("its mailbox copy is receipted as a duplicate");
    assert_eq!(
        shown_dms(&alice, bob.account_id),
        vec!["written before the block".to_owned()]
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
        mnemonic,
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

#[tokio::test]
async fn failed_live_accept_and_remove_publish_projection_immediately_without_recovery_or_grant() {
    use crate::StateInvalidationScope;
    let alice = local_account(ALICE_WORDS, "8a-alice", 12).await;
    let bob = local_account(BOB_WORDS, "8a-bob", 42).await;
    crate::friend_test_support::know_peer(&alice.app, &bob.app);
    let requested = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            1200,
            &mut PatternEntropy(91),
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
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            requested.request_id,
            1500,
            &mut PatternEntropy(111),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.authority.clone(),
    )
    .unwrap();
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_some()
    );
    let mut notices = alice.app.subscribe_state_invalidations();
    let decision = FriendControlBody::decision(accepted.decision);
    let packet = match &decision {
        FriendControlBody::Decision(body) => body.packet.packet_id,
        _ => unreachable!(),
    };
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    crate::friend_test_hooks::fail_next_live_publication(packet);
    let receipt = ingress
        .receive_from_mailbox_with_finalized_authority(decision, &authority)
        .unwrap();
    assert_eq!(receipt.body.receipt.unsigned.packet_id, packet);
    assert!(
        alice
            .app
            .store()
            .relationships()
            .load_staged_publication(alice.account_id, packet)
            .unwrap()
            .is_some()
    );
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_none(),
        "durable evidence invalidation fails closed; the nudge never publishes a permission checkpoint"
    );
    let mut projection_events = 0;
    while let Ok(notice) = notices.try_recv() {
        assert_eq!(notice.account_id, alice.account_id);
        if notice.scopes.as_ref() == [StateInvalidationScope::AccountProjection] {
            projection_events += 1;
        }
        assert!(
            !notice
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::NetworkRoutes),
            "the failed publication emits no permission or route grant"
        );
    }
    assert_eq!(
        projection_events, 1,
        "durable acceptance wakes People/DM immediately with no recovery runtime"
    );

    // Recover only after proving the live-failure event. The existing ordinary
    // publication then establishes the accepted friendship needed for removal.
    alice.app.activate_local_account().unwrap().unwrap();
    assert!(
        alice
            .app
            .store()
            .relationships()
            .load_staged_publication(alice.account_id, packet)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3000)
        .unwrap();
    assert_eq!(ended.len(), 1);
    let ended = ended.remove(0);
    let packet = ended.decision.packet.packet_id;
    let decision = FriendControlBody::decision(ended.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &ended.authority_plan,
    );
    let mut notices = alice.app.subscribe_state_invalidations();
    crate::friend_test_hooks::fail_next_live_publication(packet);
    let receipt = ingress
        .receive_from_mailbox_with_finalized_authority(decision, &authority)
        .unwrap();
    assert_eq!(receipt.body.receipt.unsigned.packet_id, packet);
    assert!(
        alice
            .app
            .store()
            .relationships()
            .load_staged_publication(alice.account_id, packet)
            .unwrap()
            .is_some()
    );
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_none()
    );
    let mut projection_events = 0;
    while let Ok(notice) = notices.try_recv() {
        assert_eq!(notice.account_id, alice.account_id);
        if notice.scopes.as_ref() == [StateInvalidationScope::AccountProjection] {
            projection_events += 1;
        }
        assert!(
            !notice
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::NetworkRoutes)
        );
    }
    assert_eq!(
        projection_events, 1,
        "durable removal wakes People/DM before recovery runs"
    );
    alice.app.activate_local_account().unwrap().unwrap();
    assert!(
        alice
            .app
            .store()
            .relationships()
            .load_staged_publication(alice.account_id, packet)
            .unwrap()
            .is_none()
    );
    assert_eq!(contact_state(&alice, bob.account_id), None);
}

#[path = "block_send_request_tests.rs"]
mod send_request_tests;

/// SW-26 (seed 3): Alice declines Carol's request while Bob's acceptance
/// reaches her. The ignore is durable before Bob's acceptance is staged, and
/// that staged publication's gate then refuses the ordinary rebuild meant to
/// show the decision. The decline reports the decision it made; Bob's
/// publication publishes the view once it completes.
#[tokio::test]
async fn a_decline_reports_its_durable_ignore_while_another_publication_is_staged() {
    let alice = local_account(ALICE_WORDS, "sw26-alice", 13).await;
    let bob = local_account(BOB_WORDS, "sw26-bob", 43).await;
    let carol = local_account(CAROL_WORDS, "sw26-carol", 73).await;

    crate::friend_test_support::know_peer(&carol.app, &alice.app);
    let carols = carol
        .app
        .friend_authoring()
        .request(
            carol.device.as_ref(),
            carol.authority.clone(),
            &carol.card,
            &alice.card,
            FriendDisplayName::new("Carol".to_owned()).unwrap(),
            1_100,
            &mut PatternEntropy(61),
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &carols.request,
        carol
            .app
            .current_manifest_authority(carols.request.request.decode().unwrap().sender)
            .unwrap()
            .operations(),
        carols
            .request
            .request
            .decode()
            .unwrap()
            .created_at
            .saturating_add(1),
    )
    .unwrap();
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Pending)
    );

    crate::friend_test_support::know_peer(&alice.app, &bob.app);
    let requested = alice
        .app
        .friend_authoring()
        .request(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            &bob.card,
            FriendDisplayName::new("Alice".to_owned()).unwrap(),
            1_200,
            &mut PatternEntropy(93),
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
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            requested.request_id,
            1_500,
            &mut PatternEntropy(113),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    alice.app.rebuild_account_view(alice.account_id).unwrap();

    let decision = FriendControlBody::decision(accepted.decision);
    let packet = match &decision {
        FriendControlBody::Decision(body) => body.packet.packet_id,
        _ => unreachable!(),
    };
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.authority.clone(),
    )
    .unwrap();
    // Bob's acceptance arrives between the ignore's write and its rebuild,
    // and its live publication fails, so its gate stays held.
    crate::friend_test_hooks::set_after_decision_publish_hook(Box::new(move || {
        crate::friend_test_hooks::fail_next_live_publication(packet);
        ingress
            .receive_from_mailbox_with_finalized_authority(decision, &decision_authority)
            .unwrap();
    }));
    let outcome = alice
        .app
        .friend_private_decisions()
        .ignore(
            alice.device.as_ref(),
            carol.account_id,
            carols.request_id,
            1_600,
        )
        .unwrap();
    assert_eq!(outcome.write, FriendPrivateDecisionWrite::Inserted);
    assert!(
        alice
            .app
            .store()
            .relationships()
            .load_staged_publication(alice.account_id, packet)
            .unwrap()
            .is_some(),
        "Bob's acceptance is still staged"
    );

    assert_eq!(
        crate::relationship_publication::RelationshipPublicationRecovery::new(&alice.app)
            .reconcile_one(alice.account_id, packet)
            .unwrap(),
        crate::relationship_publication::RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Ignored)
    );
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// Hands `body` to `to`'s friend ingress and leaves its publication in flight: the live
/// publication fails, so it holds its gate, refusing ordinary rebuilds, until the publication
/// runtime finishes it. Returns its packet.
fn receive_held(
    to: &LocalAccount,
    body: FriendControlBody,
    authority: &hub_core::sender_authority::FinalizedArtifactAuthorityEvidence,
) -> hub_core::ids::PacketId {
    let packet = match &body {
        FriendControlBody::Request(_) => panic!("request nodes do not have publication packets"),
        FriendControlBody::Decision(body) => body.packet.packet_id,
    };
    crate::friend_test_hooks::fail_next_live_publication(packet);
    FriendRequestIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(body, authority)
    .unwrap();
    assert!(
        to.app
            .rebuild_account_view(to.account_id)
            .unwrap_err()
            .publication_in_flight(),
        "the publication holds its gate"
    );
    packet
}

/// The thread that finished a publication in flight while an operation waited.
type Finisher = Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>>;

/// When `local`'s next friend operation starts waiting for a publication in flight, the
/// publication runtime's work finishes `packet`'s publication on another thread.
fn finish_while_waiting(local: &LocalAccount, packet: hub_core::ids::PacketId) -> Finisher {
    let finisher = Finisher::default();
    finish_on_wait(
        Arc::clone(&local.app),
        local.account_id,
        packet,
        Arc::clone(&finisher),
    );
    finisher
}

/// [`finish_while_waiting`] for `account` on `app`, recording the finishing thread in `slot`.
fn finish_on_wait(
    app: Arc<HubApp>,
    account: AccountId,
    packet: hub_core::ids::PacketId,
    slot: Finisher,
) {
    crate::friend_test_hooks::set_before_publication_wait_hook(Box::new(move || {
        let thread = std::thread::spawn(move || {
            assert_eq!(
                    crate::relationship_publication::RelationshipPublicationRecovery::new(&app)
                        .reconcile_one(account, packet)
                        .unwrap(),
                    crate::relationship_publication::RelationshipPublicationRecoveryOutcome::StagedCompleted
                );
        });
        *slot.lock().unwrap() = Some(thread);
    }));
}

/// When `local`'s next friend operation passes between two of its reads of the view, `body`
/// reaches `local` and its publication stays in flight, as [`receive_held`] leaves it; once the
/// operation waits for it, the publication runtime's work finishes it on another thread.
fn held_between_reads(
    local: &LocalAccount,
    body: FriendControlBody,
    authority: hub_core::sender_authority::FinalizedArtifactAuthorityEvidence,
) -> Finisher {
    let app = Arc::clone(&local.app);
    let device = Arc::clone(&local.device);
    let manifest_authority = local.authority.clone();
    let account = local.account_id;
    let finisher = Finisher::default();
    let slot = Arc::clone(&finisher);
    crate::friend_test_hooks::set_between_reads_hook(Box::new(move || {
        let packet = match &body {
            FriendControlBody::Request(_) => {
                panic!("request nodes do not have publication packets")
            }
            FriendControlBody::Decision(body) => body.packet.packet_id,
        };
        crate::friend_test_hooks::fail_next_live_publication(packet);
        FriendRequestIngress::new_with_authority(Arc::clone(&app), device, manifest_authority)
            .unwrap()
            .receive_from_mailbox_with_finalized_authority(body, &authority)
            .unwrap();
        assert!(
            app.rebuild_account_view(account)
                .unwrap_err()
                .publication_in_flight(),
            "the publication holds its gate"
        );
        finish_on_wait(app, account, packet, slot);
    }));
    finisher
}

/// Asserts the operation waited and the publication it waited for finished.
fn assert_waited(finisher: &Finisher) {
    finisher
        .lock()
        .unwrap()
        .take()
        .expect("the operation waited for the publication in flight")
        .join()
        .expect("the publication in flight finished");
}

/// `from` asks `peer` at `at_ms`; returns the request.
fn request(
    from: &LocalAccount,
    peer: &LocalAccount,
    at_ms: u64,
    entropy: u8,
) -> crate::AuthoredFriendRequest {
    crate::friend_test_support::install_peer(
        &from.app,
        &peer.mnemonic,
        &peer.device,
        peer.authority.operations(),
    );
    crate::friend_test_support::install_peer(
        &peer.app,
        &from.mnemonic,
        &from.device,
        from.authority.operations(),
    );
    from.app
        .friend_authoring()
        .request(
            from.device.as_ref(),
            from.authority.clone(),
            &from.card,
            &peer.card,
            FriendDisplayName::new("Friend".to_owned()).unwrap(),
            at_ms,
            &mut PatternEntropy(entropy),
        )
        .unwrap()
}

/// An explicit retry renews expired R without changing a live request's signed bytes.
#[tokio::test]
async fn an_expired_pending_request_can_be_explicitly_sent_again() {
    let alice = local_account(ALICE_WORDS, "expired-request-alice", 17).await;
    let bob = local_account(BOB_WORDS, "expired-request-bob", 47).await;
    let first = request(&alice, &bob, 1_100, 61);
    let retry = request(&alice, &bob, 1_200, 62);
    assert_eq!(retry.node, first.node);
    assert!(retry.intent.request == first.intent.request);
    let next = request(&alice, &bob, first.intent.not_after, 63);
    assert_ne!(next.request_id, first.request_id);
    assert_ne!(next.node, first.node);
    assert_eq!(
        request(
            &alice,
            &bob,
            next.intent.request.decode().unwrap().created_at + 1,
            64
        )
        .node,
        next.node
    );
    assert_eq!(
        next.intent.not_after - next.intent.request.decode().unwrap().created_at,
        hub_crypto::mailbox::REQUEST_LIFETIME_MS
    );
    assert_eq!(
        alice
            .app
            .store()
            .mailbox()
            .request_intent(alice.account_id, first.intent.request_id)
            .unwrap()
            .unwrap()
            .phase,
        hub_core::mailbox::storage_types::client_request::RequestIntentPhase::CANCELLED,
    );
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
}

#[tokio::test]
async fn a_sibling_renews_a_synced_expired_request_without_the_creators_intent() {
    let alice = local_account(ALICE_WORDS, "sibling-renew", 17).await;
    let bob = local_account(BOB_WORDS, "sibling-renew-peer", 47).await;
    let first = request(&alice, &bob, 1_100, 61);
    let (_directory, app, device) =
        crate::paired_account_test_support::join(&alice.app, &VaultPassword::new("sibling-renew"))
            .await;
    let authority = app.current_manifest_authority(alice.account_id).unwrap();
    crate::friend_test_support::install_local(
        &app,
        &alice.mnemonic,
        &device,
        authority.operations(),
    );
    crate::friend_test_support::install_peer(
        &app,
        &bob.mnemonic,
        &bob.device,
        bob.authority.operations(),
    );
    let card = hub_card(alice.account_id, &device, &authority);
    assert!(
        app.store()
            .mailbox()
            .request_intent(alice.account_id, first.intent.request_id)
            .unwrap()
            .is_none()
    );
    let send = |at, seed| {
        app.friend_authoring().request(
            device.as_ref(),
            authority.clone(),
            &card,
            &bob.card,
            FriendDisplayName::new("Friend".to_owned()).unwrap(),
            at,
            &mut PatternEntropy(seed),
        )
    };
    assert!(matches!(
        send(first.intent.not_after - 1, 71),
        Err(crate::AcceptFriendRequestError::RequestOwnedBySibling)
    ));
    let renewed = send(first.intent.not_after, 72).unwrap();
    assert_ne!(renewed.request_id, first.request_id);
    assert_ne!(renewed.node, first.node);
    assert_eq!(
        renewed.intent.not_after - renewed.request.request.decode().unwrap().created_at,
        hub_crypto::mailbox::REQUEST_LIFETIME_MS
    );
    let (view, _) = app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let contact = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == bob.account_id)
        .unwrap();
    assert_eq!(contact.requested.as_ref().unwrap().event_id, renewed.node);
    assert!(
        alice
            .app
            .store()
            .mailbox()
            .request_intent(alice.account_id, first.intent.request_id)
            .unwrap()
            .unwrap()
            .request
            == first.intent.request
    );
}

/// Holds a real peer acceptance while unrelated account work settles the publication.
fn hold_peer_acceptance(local: &LocalAccount, peer: &LocalAccount) -> hub_core::ids::PacketId {
    let requested = request(local, peer, 1_100, 61);
    crate::friend_test_support::admit_request(
        &peer.app,
        &peer.device,
        &requested.request,
        local.authority.operations(),
        1_101,
    )
    .unwrap();
    let accepted = peer
        .app
        .friend_authoring()
        .accept(
            peer.device.as_ref(),
            peer.authority.clone(),
            &peer.card,
            local.account_id,
            requested.request_id,
            1_150,
            &mut PatternEntropy(62),
        )
        .unwrap();
    let decision = FriendControlBody::decision(accepted.decision);
    let authority = finalized_authority(decision.authority().unwrap(), &accepted.authority_plan);
    receive_held(local, decision, &authority)
}

/// Swarm s7 (a07's `request_friend` failed): Carol's request is still being published on
/// Alice's device when Alice asks Bob. Alice's request waits for that publication instead of
/// failing on its gate, and both stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_friend_request_waits_for_another_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "settle-request-alice", 17).await;
    let bob = local_account(BOB_WORDS, "settle-request-bob", 47).await;
    let carol = local_account(CAROL_WORDS, "settle-request-carol", 77).await;
    let packet = hold_peer_acceptance(&alice, &carol);
    let finisher = finish_while_waiting(&alice, packet);

    request(&alice, &bob, 1_200, 93);

    assert_waited(&finisher);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// #181: Carol's acceptance is still being published on Alice's device when a delivery to Bob,
/// an older friend, checks that Bob is still one. The check waits for that publication and
/// reads the view again, instead of failing the delivery with `PublicationInFlight` (three
/// retries of a restored device once failed at once on it).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delivery_s_contact_check_waits_for_a_publication_in_flight() {
    let Friends { alice, bob } = friends().await;
    let carol = local_account(CAROL_WORDS, "settle-delivery-carol", 85).await;
    let packet = hold_peer_acceptance(&alice, &carol);
    let finisher = finish_while_waiting(&alice, packet);

    assert!(
        crate::delivery_retry::contact_is_accepted(&alice.app, alice.account_id, bob.account_id)
            .expect("the check waits for the publication instead of failing")
    );

    assert_waited(&finisher);
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// Carol's request waits on Alice's device while Bob's acceptance of Alice's own request is
/// still being published there; returns Carol's request and who finishes that publication.
fn pending_request_while_an_acceptance_is_in_flight(
    alice: &LocalAccount,
    bob: &LocalAccount,
    carol: &LocalAccount,
) -> (hub_core::ids::FriendRequestId, Finisher) {
    let carols = request(carol, alice, 1_100, 61);
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &carols.request,
        carol.authority.operations(),
        carols.request.request.decode().unwrap().created_at + 1,
    )
    .unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &carol.authority);

    let requested = request(alice, bob, 1_200, 93);
    crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        alice.authority.operations(),
        requested.request.request.decode().unwrap().created_at + 1,
    )
    .unwrap();
    trust_peer_authority(&bob.app, bob.account_id, &alice.authority);
    let accepted = bob
        .app
        .friend_authoring()
        .accept(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            requested.request_id,
            1_500,
            &mut PatternEntropy(113),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    let packet = receive_held(alice, decision, &decision_authority);
    (carols.request_id, finish_while_waiting(alice, packet))
}

/// Bob's acceptance is still being published on Alice's device when Alice accepts Carol's
/// request: the acceptance waits for that publication, and both friendships stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepting_a_request_waits_for_another_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "settle-accept-alice", 19).await;
    let bob = local_account(BOB_WORDS, "settle-accept-bob", 49).await;
    let carol = local_account(CAROL_WORDS, "settle-accept-carol", 79).await;
    let (carols, finisher) = pending_request_while_an_acceptance_is_in_flight(&alice, &bob, &carol);

    alice
        .app
        .friend_authoring()
        .accept(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            carol.account_id,
            carols,
            1_600,
            &mut PatternEntropy(133),
        )
        .unwrap();

    assert_waited(&finisher);
    for peer in [bob.account_id, carol.account_id] {
        assert_eq!(
            contact_state(&alice, peer),
            Some(AccountContactState::Accepted)
        );
    }
}

/// Bob's acceptance is still being published on Alice's device when Alice declines Carol's
/// request: the decline waits for that publication instead of failing before it writes; the
/// declined request stays on the Ignored list (test 0.0.1 #62) until it is removed, which
/// retires it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn declining_a_request_waits_for_another_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "settle-decline-alice", 23).await;
    let bob = local_account(BOB_WORDS, "settle-decline-bob", 53).await;
    let carol = local_account(CAROL_WORDS, "settle-decline-carol", 83).await;
    let (carols, finisher) = pending_request_while_an_acceptance_is_in_flight(&alice, &bob, &carol);

    let outcome = alice
        .app
        .friend_private_decisions()
        .ignore(alice.device.as_ref(), carol.account_id, carols, 1_600)
        .unwrap();

    assert_waited(&finisher);
    assert_eq!(outcome.write, FriendPrivateDecisionWrite::Inserted);
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Ignored)
    );
    alice
        .app
        .friend_private_decisions()
        .remove_ignored(alice.device.as_ref(), carol.account_id, carols, 1_700)
        .unwrap();
    assert_eq!(contact_state(&alice, carol.account_id), None);
    assert!(
        alice
            .app
            .store()
            .relationships()
            .pair_is_retired(alice.account_id, carol.account_id)
            .unwrap(),
        "the declined request is retired and its pair deleted"
    );
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// Alice and Carol are friends, and Bob's removal of his friendship with Alice is still being
/// published on Alice's device; returns who finishes that publication.
fn friend_while_a_removal_is_in_flight(
    alice: &LocalAccount,
    bob: &LocalAccount,
    carol: &LocalAccount,
) -> Finisher {
    befriend(alice, bob, 1_200, 90);
    befriend(alice, carol, 1_600, 120);
    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap();
    let removal = ended.remove(0);
    let decision = FriendControlBody::decision(removal.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &removal.authority_plan,
    );
    let packet = receive_held(alice, decision, &authority);
    finish_while_waiting(alice, packet)
}

/// Bob's removal is still being published on Alice's device when Alice blocks Carol, a
/// friend: the block and its removal wait for that publication, and both stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocking_a_friend_waits_for_another_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "settle-block-alice", 21).await;
    let bob = local_account(BOB_WORDS, "settle-block-bob", 51).await;
    let carol = local_account(CAROL_WORDS, "settle-block-carol", 81).await;
    let finisher = friend_while_a_removal_is_in_flight(&alice, &bob, &carol);

    let blocked = alice
        .app
        .friend_private_decisions()
        .block_ending_friendship(&alice.device, carol.account_id, 3_100)
        .unwrap();

    assert_waited(&finisher);
    assert_eq!(blocked.decision.write, FriendPrivateDecisionWrite::Inserted);
    assert_eq!(blocked.ended.len(), 1, "the friendship with Carol ended");
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Blocked)
    );
    assert_eq!(contact_state(&alice, bob.account_id), None);
}

/// Bob's removal is still being published on Alice's device when Alice removes Carol, a
/// friend: the removal waits for that publication, and both friendships end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_friend_waits_for_another_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "settle-remove-alice", 25).await;
    let bob = local_account(BOB_WORDS, "settle-remove-bob", 55).await;
    let carol = local_account(CAROL_WORDS, "settle-remove-carol", 85).await;
    let finisher = friend_while_a_removal_is_in_flight(&alice, &bob, &carol);

    let ended = alice
        .app
        .friend_private_decisions()
        .remove_friend(&alice.device, carol.account_id, 3_100)
        .unwrap();

    assert_waited(&finisher);
    assert_eq!(ended.len(), 1, "the friendship with Carol ended");
    assert_eq!(contact_state(&alice, carol.account_id), None);
    assert_eq!(contact_state(&alice, bob.account_id), None);
}

/// Carol's request waits on Alice's device. Alice's acceptance of it reserves its friend slot,
/// and only then does Bob's acceptance of Alice's own request reach her, its publication still
/// in flight when the acceptance reads Carol's request: that read waits for the publication
/// instead of failing on the view it leaves unpublished, and both friendships stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepting_waits_for_a_publication_staged_after_its_reservation() {
    let alice = local_account(ALICE_WORDS, "settle-accept-late-alice", 27).await;
    let bob = local_account(BOB_WORDS, "settle-accept-late-bob", 57).await;
    let carol = local_account(CAROL_WORDS, "settle-accept-late-carol", 87).await;
    let carols = request(&carol, &alice, 1_100, 61);
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &carols.request,
        carol.authority.operations(),
        carols.request.request.decode().unwrap().created_at + 1,
    )
    .unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &carol.authority);

    let requested = request(&alice, &bob, 1_200, 93);
    crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        alice.authority.operations(),
        requested.request.request.decode().unwrap().created_at + 1,
    )
    .unwrap();
    trust_peer_authority(&bob.app, bob.account_id, &alice.authority);
    let accepted = bob
        .app
        .friend_authoring()
        .accept(
            bob.device.as_ref(),
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            requested.request_id,
            1_500,
            &mut PatternEntropy(113),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    let finisher = held_between_reads(&alice, decision, decision_authority);

    alice
        .app
        .friend_authoring()
        .accept(
            alice.device.as_ref(),
            alice.authority.clone(),
            &alice.card,
            carol.account_id,
            carols.request_id,
            1_600,
            &mut PatternEntropy(133),
        )
        .unwrap();

    assert_waited(&finisher);
    for peer in [bob.account_id, carol.account_id] {
        assert_eq!(
            contact_state(&alice, peer),
            Some(AccountContactState::Accepted)
        );
    }
}

/// Alice is friends with Bob and Carol. Her removal of Carol finds that friendship standing,
/// and only then does Bob's removal of his friendship with her reach her device, its
/// publication still in flight when the removal reads the friendships it ends: that read
/// waits for the publication instead of failing on the view it leaves unpublished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_friend_waits_for_a_publication_staged_after_its_check() {
    let alice = local_account(ALICE_WORDS, "settle-remove-late-alice", 29).await;
    let bob = local_account(BOB_WORDS, "settle-remove-late-bob", 59).await;
    let carol = local_account(CAROL_WORDS, "settle-remove-late-carol", 89).await;
    befriend(&alice, &bob, 1_200, 90);
    befriend(&alice, &carol, 1_600, 120);
    let removal = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap()
        .remove(0);
    let decision = FriendControlBody::decision(removal.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &removal.authority_plan,
    );
    let finisher = held_between_reads(&alice, decision, authority);

    let ended = alice
        .app
        .friend_private_decisions()
        .remove_friend(&alice.device, carol.account_id, 3_100)
        .unwrap();

    assert_waited(&finisher);
    assert_eq!(ended.len(), 1, "the friendship with Carol ended");
    assert_eq!(contact_state(&alice, carol.account_id), None);
    assert_eq!(contact_state(&alice, bob.account_id), None);
}

/// `local`'s request to refresh `peer`'s governance, told apart by `nonce`.
fn refresh_request(
    local: &LocalAccount,
    peer: &LocalAccount,
    nonce: u8,
) -> hub_core::peer_governance_exchange::PeerGovernanceRequest {
    let target = peer.authority.manifest();
    local
        .device
        .sign_peer_governance_request(
            hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                local_account: local.account_id,
                peer_account: peer.account_id,
                target_manifest_id: target.manifest_id,
                target_governance_op_ids: hub_core::bounded::BoundedVec::new(
                    target.id_body.governance_heads.as_slice().to_vec(),
                )
                .unwrap(),
                requester_device_id: local.device.device_id(),
                requester_device_generation: local.device.generation(),
                requester_manifest_id: local.authority.manifest().manifest_id,
                initiator_endpoint_id: IrohEndpointId::from_bytes([nonce; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([214; 32]),
                request_nonce: hub_core::wire::PeerGovernanceRequestNonce::from_bytes([nonce; 32]),
                limit: 512,
            },
        )
        .unwrap()
}

/// MEDIUM-4: Alice's last published view holds Bob and Carol as friends. A burst of refreshes of
/// Carol's governance -- each begun and abandoned, as after a network restart -- writes Carol's
/// evidence alone: Alice's view stays stale and none is published, and Bob stays Accepted by the
/// published view while Carol, whose pair the burst touched, does not. Bob's removal reaching
/// Alice, its publication still in flight, ends that for Bob too.
#[tokio::test]
async fn a_published_friend_stands_through_other_peers_evidence_until_removed() {
    let alice = local_account(ALICE_WORDS, "medium4-alice", 31).await;
    let bob = local_account(BOB_WORDS, "medium4-bob", 61).await;
    let carol = local_account(CAROL_WORDS, "medium4-carol", 91).await;
    befriend(&alice, &bob, 1_200, 90);
    befriend(&alice, &carol, 1_600, 120);
    let published = |peer| {
        alice
            .app
            .store()
            .account_views()
            .accepted_contact_since_published(alice.account_id, peer)
            .unwrap()
    };
    assert!(published(bob.account_id));
    assert!(published(carol.account_id));

    let refreshes = alice.app.store().peer_governance_refresh();
    for nonce in 1..=16 {
        let request = refresh_request(&alice, &carol, nonce);
        refreshes.begin(request.clone()).unwrap();
        assert!(
            refreshes
                .abort(alice.account_id, carol.account_id, request.request_id)
                .unwrap()
        );
        assert!(
            alice
                .app
                .store()
                .account_views()
                .materialize_current_checkpoint(alice.account_id)
                .unwrap()
                .is_none(),
            "Carol's evidence left the view stale"
        );
        assert!(published(bob.account_id), "Bob stays Accepted");
        assert!(!published(carol.account_id), "Carol's pair was touched");
    }

    let removal = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap()
        .remove(0);
    let decision = FriendControlBody::decision(removal.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &removal.authority_plan,
    );
    receive_held(&alice, decision, &authority);
    assert!(!published(bob.account_id), "Bob's removal ended it");
}

/// A burst of evidence writes of one relationship peer, `peer`, on `local`'s device: every
/// account-view rebuild `local`'s app is about to publish meets a fresh refresh of the peer's
/// governance, begun and abandoned, so it never publishes -- as while a network restart refreshes
/// every peer's governance -- until the burst is stopped.
struct EvidenceBurst {
    local: AccountId,
    device: Arc<DeviceKeyBundle>,
    request: hub_core::peer_governance_exchange::PeerGovernanceRequestUnsigned,
    writes: std::sync::atomic::AtomicU8,
    stopped: std::sync::atomic::AtomicBool,
}

impl EvidenceBurst {
    fn start(local: &LocalAccount, peer: &LocalAccount) -> Arc<Self> {
        let burst = Arc::new(Self {
            local: local.account_id,
            device: Arc::clone(&local.device),
            request: refresh_request(local, peer, 0).unsigned,
            writes: std::sync::atomic::AtomicU8::new(0),
            stopped: std::sync::atomic::AtomicBool::new(false),
        });
        burst.write(&local.app);
        Self::arm(&local.app, Arc::clone(&burst));
        burst
    }

    /// One write of the peer's evidence: a refresh of its governance, begun and abandoned.
    fn write(&self, app: &HubApp) {
        let nonce = self
            .writes
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .wrapping_add(1);
        let mut unsigned = self.request.clone();
        unsigned.initiator_endpoint_id = IrohEndpointId::from_bytes([nonce; 32]);
        unsigned.request_nonce =
            hub_core::wire::PeerGovernanceRequestNonce::from_bytes([nonce; 32]);
        let request = self.device.sign_peer_governance_request(unsigned).unwrap();
        let refreshes = app.store().peer_governance_refresh();
        refreshes.begin(request.clone()).unwrap();
        assert!(
            refreshes
                .abort(
                    self.local,
                    request.unsigned.peer_account,
                    request.request_id
                )
                .unwrap()
        );
    }

    fn arm(app: &HubApp, burst: Arc<Self>) {
        crate::account_view_publication::set_rebuilt_view_pre_publish_hook_for_app(
            app,
            Box::new(move |app| {
                if !burst.stopped.load(std::sync::atomic::Ordering::Acquire) {
                    burst.write(app);
                    Self::arm(app, burst);
                }
            }),
        );
    }

    fn writes(&self) -> u8 {
        self.writes.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Ends the burst; the next rebuild publishes.
    fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

/// `from` sends `to` a DM at `at_ms`, under the stored view only as the desktop's send does
/// (`stored`), or joining or running a rebuild.
fn send_dm(
    from: &LocalAccount,
    to: &LocalAccount,
    at_ms: u64,
    stored: bool,
) -> Result<OutboxDelivery, crate::FriendPacketAuthoringError> {
    let send = || {
        from.app.friend_packet_authoring().enqueue(
            Arc::clone(&from.device),
            from.authority.clone(),
            to.account_id,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                "sent through a burst",
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            at_ms,
            &mut PatternEntropy(u8::try_from(at_ms % 251).unwrap()),
        )
    };
    if stored {
        crate::with_stored_account_view(send)
    } else {
        send()
    }
}

/// MEDIUM-4: Alice is friends with Bob and Carol. A burst of Carol's evidence writes on Alice's
/// device meets every view refresh about to run. The per-peer refresh reads Carol's row after
/// each write, so the burst no longer keeps the view from publishing (the whole-view rebuild it
/// was written against lost every compare-and-swap); a DM to Bob is sent through it, the
/// stored-view send and the waiting one alike. Bob's removal reaches Alice during the burst, its
/// publication still in flight: the view refuses until it publishes (SW-23), a DM to Bob is
/// refused from then on, and nothing is queued.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dm_to_a_friend_is_sent_through_a_burst_of_other_peers_evidence() {
    let alice = local_account(ALICE_WORDS, "burst-alice", 33).await;
    let bob = local_account(BOB_WORDS, "burst-bob", 63).await;
    let carol = local_account(CAROL_WORDS, "burst-carol", 93).await;
    befriend(&alice, &bob, 1_200, 90);
    befriend(&alice, &carol, 1_600, 120);

    let burst = EvidenceBurst::start(&alice, &carol);
    assert!(
        alice.app.await_current_account_view(
            alice.account_id,
            std::time::Instant::now() + crate::ACCOUNT_VIEW_WAIT
        ),
        "another peer's burst does not keep the per-peer view from publishing"
    );
    let defeated = burst.writes();
    assert!(defeated >= 2, "the burst met a rebuild about to publish");
    for (at_ms, stored) in [(4_000, true), (4_100, false)] {
        send_dm(&alice, &bob, at_ms, stored).expect("the DM to Bob is sent");
    }

    let removal = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 5_000)
        .unwrap()
        .remove(0);
    let decision = FriendControlBody::decision(removal.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &removal.authority_plan,
    );
    let packet = receive_held(&alice, decision, &authority);
    let queued = alice
        .app
        .store()
        .outbox()
        .pending_account_page(alice.account_id, None, 100)
        .unwrap()
        .0
        .len();
    for (at_ms, stored) in [(5_100, true), (5_200, false)] {
        assert!(
            matches!(
                send_dm(&alice, &bob, at_ms, stored),
                Err(crate::FriendPacketAuthoringError::AccountViewUnavailable)
            ),
            "a DM to the removed contact is refused"
        );
    }
    assert_eq!(
        alice
            .app
            .store()
            .outbox()
            .pending_account_page(alice.account_id, None, 100)
            .unwrap()
            .0
            .len(),
        queued,
        "nothing is queued for the removed contact"
    );

    burst.stop();
    assert_eq!(
        crate::relationship_publication::RelationshipPublicationRecovery::new(&alice.app)
            .reconcile_one(alice.account_id, packet)
            .unwrap(),
        crate::relationship_publication::RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    assert_eq!(contact_state(&alice, bob.account_id), None);
    assert!(matches!(
        send_dm(&alice, &bob, 6_000, false),
        Err(crate::FriendPacketAuthoringError::ContactNotAccepted)
    ));
}

/// Swarm rank 45 (audit 2026-12-10): a DM to Bob sent while another peer's relationship
/// publication is in flight waits for that publication to settle, within the send's deadline,
/// instead of failing at once as `packet_delivery_failed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_waits_out_another_peers_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "inflight-alice", 35).await;
    let bob = local_account(BOB_WORDS, "inflight-bob", 65).await;
    let carol = local_account(CAROL_WORDS, "inflight-carol", 95).await;
    befriend(&alice, &bob, 1_200, 92);
    befriend(&alice, &carol, 1_600, 122);
    let removal = carol
        .app
        .friend_private_decisions()
        .remove_friend(&carol.device, alice.account_id, 5_000)
        .unwrap()
        .remove(0);
    let decision = FriendControlBody::decision(removal.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &removal.authority_plan,
    );
    let packet = receive_held(&alice, decision, &authority);
    let current = std::thread::scope(|scope| {
        let finisher = scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            crate::relationship_publication::RelationshipPublicationRecovery::new(&alice.app)
                .reconcile_one(alice.account_id, packet)
                .unwrap()
        });
        let current = alice.app.await_current_account_view(
            alice.account_id,
            std::time::Instant::now() + crate::ACCOUNT_VIEW_WAIT,
        );
        assert_eq!(
            finisher.join().unwrap(),
            crate::relationship_publication::RelationshipPublicationRecoveryOutcome::StagedCompleted
        );
        current
    });
    assert!(
        current,
        "the send gave up while another peer's publication was in flight"
    );
    send_dm(&alice, &bob, 6_000, true).expect("the DM to Bob is sent");
}

/// #37: a DM written after the friend's last one was seen sorts after it, though the writer's
/// clock is behind the friend's.
#[tokio::test]
async fn a_dm_answer_sorts_after_what_it_answers_on_a_slow_clock() {
    let Friends { alice, bob } = friends().await;
    let question = queue_dm(&bob, &alice, "lunch?", 9_000);
    deliver_dm(&bob, &alice, &question, Path::Mailbox).unwrap();
    // Alice's clock is 5 s behind Bob's.
    let answer = queue_dm(&alice, &bob, "yes", 4_000);
    assert_eq!(answer.envelope.created_at_ms, 9_001);
    assert_eq!(shown_dms(&alice, bob.account_id), ["lunch?", "yes"]);
}

/// P2 #11: a read made under the friend admission lock (`SettleWait::Skip`) meets a
/// publication in flight with its refusal at once and never waits; the waiting read, made
/// outside the lock, waits for it and reads the view.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skip_read_never_waits_for_a_publication_in_flight() {
    let alice = local_account(ALICE_WORDS, "settle-skip-alice", 29).await;
    let carol = local_account(CAROL_WORDS, "settle-skip-carol", 89).await;
    let packet = hold_peer_acceptance(&alice, &carol);
    let finisher = finish_while_waiting(&alice, packet);

    let skipped = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Skip)
        .unwrap_err();
    assert!(skipped.publication_in_flight());
    assert!(
        finisher.lock().unwrap().is_none(),
        "the skip read did not wait"
    );

    alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    assert_waited(&finisher);
}

/// P2 #10: Bob's request reaches Alice while Carol's is still being published there: the
/// ingress waits for that publication before it takes the admission lock, instead of
/// refusing Bob's request, and both requests stand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_arriving_during_another_publication_waits_for_it() {
    let alice = local_account(ALICE_WORDS, "settle-ingress-alice", 31).await;
    let bob = local_account(BOB_WORDS, "settle-ingress-bob", 59).await;
    let carol = local_account(CAROL_WORDS, "settle-ingress-carol", 91).await;
    let packet = hold_peer_acceptance(&alice, &carol);
    let finisher = finish_while_waiting(&alice, packet);

    let bobs = request(&bob, &alice, 1_200, 93);
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &bobs.request,
        bob.authority.operations(),
        bobs.request.request.decode().unwrap().created_at + 1,
    )
    .unwrap();

    assert_waited(&finisher);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Pending)
    );
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// P2 #1: accepting Carol's request reads which account sent it while Bob's acceptance is still
/// being published on Alice's device: the read waits for that publication and finds Carol.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_accepted_request_is_found_during_another_publication() {
    let alice = local_account(ALICE_WORDS, "settle-pending-alice", 37).await;
    let bob = local_account(BOB_WORDS, "settle-pending-bob", 61).await;
    let carol = local_account(CAROL_WORDS, "settle-pending-carol", 97).await;
    let (carols, finisher) = pending_request_while_an_acceptance_is_in_flight(&alice, &bob, &carol);

    let peer =
        crate::friend_request_outbound::pending_peer_account(&alice.app, alice.account_id, carols)
            .unwrap();

    assert_waited(&finisher);
    assert_eq!(peer, carol.account_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acceptance_reloads_after_an_unrelated_private_write_changes_its_cas() {
    let alice = local_account(ALICE_WORDS, "accept-cas-alice", 23).await;
    let bob = local_account(BOB_WORDS, "accept-cas-bob", 53).await;
    let requested = request(&bob, &alice, 1_100, 63);
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &requested.request,
        bob.authority.operations(),
        1_101,
    )
    .unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let device = Arc::clone(&alice.device);
    let unrelated = AccountId::from_bytes([211; 32]);
    crate::friend_test_hooks::arm(
        crate::friend_test_hooks::Keyed::BeforeDecisionEnqueue,
        crate::friend_test_hooks::app(&alice.app),
        Box::new(move |app| {
            app.friend_private_decisions()
                .block(&device, unrelated, 1_150)
                .unwrap();
        }),
    );
    let accepted = alice
        .app
        .friend_authoring()
        .accept(
            &*alice.device,
            alice.authority.clone(),
            &alice.card,
            bob.account_id,
            requested.request_id,
            1_200,
            &mut PatternEntropy(93),
        )
        .unwrap();
    assert_eq!(accepted.event.unsigned.id_body.lane_seq, 1);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
    assert!(
        alice
            .app
            .store()
            .account_block_intervals(alice.account_id, unrelated)
            .unwrap()
            .len()
            == 1
    );
}

/// Audit: a block of the requester that lands between the acceptance's view read and its
/// decision write leaves no acceptance queued for the blocked peer: the write's view CAS
/// loses, and the retry reads the block.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_block_racing_an_acceptance_queues_no_acceptance() {
    let alice = local_account(ALICE_WORDS, "accept-block-alice", 27).await;
    let bob = local_account(BOB_WORDS, "accept-block-bob", 57).await;
    let requested = request(&bob, &alice, 1_100, 67);
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &requested.request,
        bob.authority.operations(),
        1_101,
    )
    .unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let device = Arc::clone(&alice.device);
    let blocked = bob.account_id;
    crate::friend_test_hooks::arm(
        crate::friend_test_hooks::Keyed::BeforeDecisionEnqueue,
        crate::friend_test_hooks::app(&alice.app),
        Box::new(move |app| {
            app.friend_private_decisions()
                .block(&device, blocked, 1_150)
                .unwrap();
        }),
    );
    let accepted = alice.app.friend_authoring().accept(
        &*alice.device,
        alice.authority.clone(),
        &alice.card,
        bob.account_id,
        requested.request_id,
        1_200,
        &mut PatternEntropy(95),
    );
    assert!(accepted.is_err(), "an acceptance of a blocked peer stood");
    let queued =
        crate::queued_friend_control::find_pending(&alice.app, alice.account_id, |delivery| {
            Ok((delivery.envelope.to_account == bob.account_id
                && delivery.envelope.kind == hub_core::wire::PacketKind::FRIEND_DECISION)
                .then_some(()))
        })
        .unwrap();
    assert!(
        queued.is_none(),
        "an acceptance is queued for the blocked peer"
    );
    assert_ne!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// US-03 (`live_dm_rate.rs`): a contact's live DM burst past 30 is refused without a receipt --
/// deferred, not dropped -- and the refused DM is taken once the bucket refilled, as the
/// sender's outbox retries it. Its mailbox copy is not metered.
#[tokio::test]
async fn a_live_dm_burst_over_the_bucket_is_deferred_then_delivered() {
    const AT: u64 = 2_000_000;
    let Friends { alice, bob } = friends().await;
    // The bucket runs on the monotonic clock (F5): the test moves it by hand.
    tokio::time::pause();
    let burst: Vec<_> = (0..=u64::from(crate::live_dm_rate::BURST))
        .map(|index| queue_dm(&bob, &alice, &format!("burst {index}"), AT + index))
        .collect();
    let now = AT + 1_000;
    for delivery in &burst[..burst.len() - 1] {
        deliver_dm(&bob, &alice, delivery, Path::Direct { now_ms: now }).unwrap();
    }
    let last = burst.last().unwrap();
    assert!(matches!(
        deliver_dm(&bob, &alice, last, Path::Direct { now_ms: now }),
        Err(crate::FriendPacketIngressError::LiveDmRateLimited)
    ));
    let shown = shown_dms(&alice, bob.account_id);
    assert_eq!(shown.len(), burst.len() - 1, "the 31st is not taken yet");
    assert!(!shown.contains(&"burst 30".to_owned()));

    tokio::time::advance(std::time::Duration::from_millis(500)).await;
    deliver_dm(&bob, &alice, last, Path::Direct { now_ms: now + 500 })
        .expect("the retry after the refill is taken");
    assert_eq!(
        shown_dms(&alice, bob.account_id).last().map(String::as_str),
        Some("burst 30")
    );
    let mailed = queue_dm(&bob, &alice, "by mailbox", AT + 100);
    deliver_dm(&bob, &alice, &mailed, Path::Mailbox).expect("the mailbox path is not metered");
}

/// REL-2, claim 9: the acceptance that stands may belong to the peer's own lane -- Bob accepted
/// Alice's request. Alice's block written without ending it still owes its removal, exactly once,
/// so Bob shows no friend either; only an acceptance the relationship reduction accepted counts.
#[tokio::test]
async fn a_peer_acceptance_on_its_own_lane_owes_one_removal() {
    let Friends { alice, bob } = friends().await;
    let decisions = alice.app.friend_private_decisions();
    decisions
        .block(&alice.device, bob.account_id, 3_000)
        .unwrap();
    assert!(
        !crate::relationship_authoring::standing_friendships(
            &alice.app,
            alice.account_id,
            bob.account_id
        )
        .unwrap()
        .is_empty(),
        "the block alone leaves the public friendship standing"
    );
    assert_eq!(
        decisions
            .end_owed_friendships(&alice.device, bob.account_id, 3_100)
            .unwrap(),
        1,
        "the peer's standing acceptance owes its removal"
    );
    assert_eq!(
        decisions
            .end_owed_friendships(&alice.device, bob.account_id, 3_200)
            .unwrap(),
        0,
        "a removal already written is never written again"
    );
}

/// Claim 9 (external review): Alice blocks Bob while her request to him is unanswered, and Bob
/// accepts it afterwards. The block ended no friendship (none stood yet), so the acceptance that
/// reaches Alice leaves the pair accepted in public and Bob showing Alice as a friend forever.
/// The removal the block owes must be written for that acceptance too, though it sits on Bob's
/// lane, so both sides end up with no friendship.
#[tokio::test]
async fn a_block_before_the_peer_accepts_my_request_still_ends_the_friendship() {
    let alice = local_account(ALICE_WORDS, "c9-alice", 11).await;
    let bob = local_account(BOB_WORDS, "c9-bob", 41).await;
    let at_ms = 1_200;
    for account in [&alice, &bob] {
        crate::friend_test_support::publish_own_discovery(
            account.app.store(),
            &account.device,
            &account.card,
            at_ms - 1,
        );
    }
    crate::friend_test_support::install_peer(
        &alice.app,
        &bob.mnemonic,
        &bob.device,
        bob.authority.operations(),
    );
    crate::friend_test_support::install_peer(
        &bob.app,
        &alice.mnemonic,
        &alice.device,
        alice.authority.operations(),
    );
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
            at_ms,
            &mut PatternEntropy(90),
        )
        .unwrap();
    let _ = crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        alice.authority.operations(),
        at_ms + 1,
    );
    // Alice blocks Bob before he answers: no friendship stands, so nothing is removed.
    let blocked = alice
        .app
        .friend_private_decisions()
        .block_ending_friendship(&alice.device, bob.account_id, at_ms + 100)
        .unwrap();
    assert!(blocked.ended.is_empty());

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
            at_ms + 300,
            &mut PatternEntropy(110),
        )
        .unwrap();
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    assert_eq!(
        contact_state(&bob, alice.account_id),
        Some(AccountContactState::Accepted)
    );
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    receive_decision(&alice, decision, &decision_authority);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Blocked)
    );

    // The pass every applied view runs owes Bob's acceptance its removal, once.
    let decisions = alice.app.friend_private_decisions();
    assert_eq!(
        decisions
            .end_owed_friendships(&alice.device, bob.account_id, at_ms + 400)
            .unwrap(),
        1,
        "the peer's acceptance of the blocker's own request owes a removal"
    );
    assert!(
        crate::relationship_authoring::standing_friendships(
            &alice.app,
            alice.account_id,
            bob.account_id
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        decisions
            .end_owed_friendships(&alice.device, bob.account_id, at_ms + 500)
            .unwrap(),
        0,
        "a removal already written is never written again"
    );
}

/// REL-3: one pass with three blocked ex-friends loads the account evidence once and authors
/// all three owed removals; a second pass finds every removal accepted and loads nothing.
#[tokio::test]
async fn a_pass_with_three_blocked_ex_friends_authors_three_removals_and_loads_evidence_once() {
    let alice = local_account(ALICE_WORDS, "rel3-alice", 11).await;
    let bob = local_account(BOB_WORDS, "rel3-bob", 41).await;
    let carol = local_account(CAROL_WORDS, "rel3-carol", 61).await;
    let dave_words = AccountMnemonic::generate(&mut PatternEntropy(70))
        .unwrap()
        .expose_words()
        .to_string();
    let dave = local_account(&dave_words, "rel3-dave", 81).await;
    // Each peer asks and Alice accepts, so the acceptance stands on Alice's own lanes.
    for (peer, entropy) in [(&bob, 90), (&carol, 100), (&dave, 110)] {
        befriend(peer, &alice, 1_200, entropy);
    }
    let decisions = alice.app.friend_private_decisions();
    let peers = [bob.account_id, carol.account_id, dave.account_id];
    for peer in peers {
        decisions.block(&alice.device, peer, 3_000).unwrap();
    }
    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        decisions
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &peers,
                3_100,
            )
            .unwrap(),
        3,
        "every blocked ex-friend gets its removal in the one pass"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        1,
        "the pass loads the account evidence once for all three peers"
    );

    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        decisions
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &peers,
                3_200,
            )
            .unwrap(),
        0,
        "accepted removals owe nothing"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        0,
        "a peer whose removal is already accepted costs no evidence load"
    );
}

/// REL-3: one failed peer's removal never aborts the rest of the pass; the later peer still gets
/// its owed removal, and the failed peer keeps its own for the next pass.
#[tokio::test]
async fn a_failing_peer_does_not_stop_later_owed_removals() {
    let alice = local_account(ALICE_WORDS, "rel3-fail-alice", 11).await;
    let bob = local_account(BOB_WORDS, "rel3-fail-bob", 41).await;
    let carol = local_account(CAROL_WORDS, "rel3-fail-carol", 61).await;
    // Both peers ask and Alice accepts, so the acceptances stand on Alice's own lanes.
    befriend(&bob, &alice, 1_200, 90);
    befriend(&carol, &alice, 1_300, 100);
    let decisions = alice.app.friend_private_decisions();
    for peer in [bob.account_id, carol.account_id] {
        decisions.block(&alice.device, peer, 3_000).unwrap();
    }
    // Bob's manifest is behind an unfinished refresh, so ending his friendship fails; Carol's
    // must still be authored.
    begin_peer_refresh(&alice, &bob);
    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    assert_eq!(
        decisions
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id, carol.account_id],
                3_100,
            )
            .unwrap(),
        1,
        "the later peer's removal is still authored"
    );
    assert!(
        crate::relationship_authoring::standing_friendships(
            &alice.app,
            alice.account_id,
            carol.account_id
        )
        .unwrap()
        .is_empty(),
        "Carol's friendship is ended"
    );
    assert!(
        !crate::relationship_authoring::standing_friendships(
            &alice.app,
            alice.account_id,
            bob.account_id
        )
        .unwrap()
        .is_empty(),
        "Bob's removal waits for the next pass"
    );
}

/// REL-3: a removal the peer itself authored leaves the local acceptance, so the first pass
/// loads the evidence once and finds nothing; the remembered heads make the second pass free.
#[tokio::test]
async fn a_peer_authored_removal_costs_no_evidence_load_on_the_next_pass() {
    let alice = local_account(ALICE_WORDS, "rel3-peer-removal-alice", 11).await;
    let bob = local_account(BOB_WORDS, "rel3-peer-removal-bob", 41).await;
    // Bob asks and Alice accepts, so the acceptance stands on Alice's own lane.
    befriend(&bob, &alice, 1_200, 90);
    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap();
    assert_eq!(ended.len(), 1);
    deliver_removal(&alice, ended.remove(0));
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    alice
        .app
        .friend_private_decisions()
        .block(&alice.device, bob.account_id, 3_100)
        .unwrap();

    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        alice
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id],
                3_200,
            )
            .unwrap(),
        0,
        "the peer's removal already ended the friendship"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        1,
        "the first pass asks the reduction whether a friendship still stands"
    );

    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        alice
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id],
                3_300,
            )
            .unwrap(),
        0,
        "the remembered heads owe nothing"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        0,
        "unchanged heads cost no second evidence load"
    );
}

/// A new event on the peer's lane changes the remembered head ids, so the pass loads the
/// evidence again instead of trusting the earlier "nothing stands" answer.
#[tokio::test]
async fn a_new_peer_event_makes_the_pass_look_again() {
    let alice = local_account(ALICE_WORDS, "rel3-new-event-alice", 11).await;
    let bob = local_account(BOB_WORDS, "rel3-new-event-bob", 41).await;
    // Bob asks and Alice accepts, so the acceptance stands on Alice's own lane.
    befriend(&bob, &alice, 1_200, 90);
    let (accepted_event_id, request_id) = crate::relationship_authoring::standing_friendships(
        &bob.app,
        bob.account_id,
        alice.account_id,
    )
    .unwrap()
    .pop()
    .expect("the friendship stands");
    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap();
    assert_eq!(ended.len(), 1);
    deliver_removal(&alice, ended.remove(0));
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    alice
        .app
        .friend_private_decisions()
        .block(&alice.device, bob.account_id, 3_100)
        .unwrap();

    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        alice
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id],
                3_200,
            )
            .unwrap(),
        0,
        "the peer's removal already ended the friendship"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        1,
        "the first pass records the heads it found no friendship under"
    );

    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        alice
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id],
                3_300,
            )
            .unwrap(),
        0,
        "the remembered heads owe nothing"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        0,
        "unchanged heads cost no evidence load"
    );

    // Bob's second removal is a fresh head on his lane.
    let mut extra = bob
        .app
        .friend_authoring()
        .end_friendship_standing(
            &bob.device,
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            4_000,
            vec![(accepted_event_id, request_id)],
            &mut PatternEntropy(120),
        )
        .unwrap();
    assert_eq!(extra.len(), 1);
    deliver_removal(&alice, extra.remove(0));

    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        alice
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id],
                4_100,
            )
            .unwrap(),
        0,
        "the peer's second removal ends no further friendship"
    );
    assert_eq!(
        crate::account_view_publication::evidence_loads_for_test(),
        1,
        "a new head on the peer's lane misses the remembered ids"
    );
}

/// A removal the peer authored with the wrong request id is refused by the pair reduction, so
/// the friendship still stands and the blocked peer's owed removal must still be written.
#[tokio::test]
async fn a_peer_removal_the_reduction_refuses_does_not_hide_an_owed_removal() {
    let alice = local_account(ALICE_WORDS, "rel3-refused-removal-alice", 11).await;
    let bob = local_account(BOB_WORDS, "rel3-refused-removal-bob", 41).await;
    // Bob asks and Alice accepts, so the acceptance stands on Alice's own lane.
    befriend(&bob, &alice, 1_200, 90);
    let (accepted_event_id, request_id) = crate::relationship_authoring::standing_friendships(
        &bob.app,
        bob.account_id,
        alice.account_id,
    )
    .unwrap()
    .pop()
    .expect("the friendship stands");
    let wrong_request_id = FriendRequestId::from_bytes([7; 16]);
    assert_ne!(wrong_request_id, request_id);
    let mut ended = bob
        .app
        .friend_authoring()
        .end_friendship_standing(
            &bob.device,
            bob.authority.clone(),
            &bob.card,
            alice.account_id,
            3_000,
            vec![(accepted_event_id, wrong_request_id)],
            &mut PatternEntropy(130),
        )
        .unwrap();
    assert_eq!(ended.len(), 1);
    deliver_removal(&alice, ended.remove(0));

    alice
        .app
        .friend_private_decisions()
        .block(&alice.device, bob.account_id, 3_100)
        .unwrap();
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Blocked)
    );
    assert!(
        !crate::relationship_authoring::standing_friendships(
            &alice.app,
            alice.account_id,
            bob.account_id
        )
        .unwrap()
        .is_empty(),
        "the reduction refuses the wrong-request removal, so the friendship stands"
    );

    let (view, _) = alice
        .app
        .friend_view(alice.account_id, crate::SettleWait::Wait)
        .unwrap();
    let heads = crate::relationship_authoring::relationship_heads_by_peer(
        view.checkpoint(),
        alice.account_id,
    );
    crate::account_view_publication::reset_evidence_loads_for_test();
    assert_eq!(
        alice
            .app
            .friend_private_decisions()
            .author_owed_friendships_in_view(
                &alice.device,
                view.checkpoint(),
                &heads,
                &[bob.account_id],
                3_200,
            )
            .unwrap(),
        1,
        "the refused removal never hides the removal AP-1 owes"
    );
    assert!(
        crate::relationship_authoring::standing_friendships(
            &alice.app,
            alice.account_id,
            bob.account_id
        )
        .unwrap()
        .is_empty(),
        "Alice's own removal ends the friendship"
    );
}

/// Arms `losses` unrelated private writes, one before each of `losses` acceptance attempts'
/// decision writer, so each attempt's prepared account-view CAS loses.
fn lose_acceptance_view_cas(
    app: &HubApp,
    device: Arc<DeviceKeyBundle>,
    losses: u8,
    seen: Arc<std::sync::atomic::AtomicUsize>,
) {
    let next_device = Arc::clone(&device);
    let next_seen = Arc::clone(&seen);
    crate::friend_test_hooks::arm(
        crate::friend_test_hooks::Keyed::BeforeDecisionEnqueue,
        crate::friend_test_hooks::app(app),
        Box::new(move |app| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            app.friend_private_decisions()
                .block(
                    &device,
                    AccountId::from_bytes([212_u8.wrapping_add(losses); 32]),
                    1_150,
                )
                .unwrap();
            if losses > 1 {
                lose_acceptance_view_cas(app, next_device, losses - 1, next_seen);
            }
        }),
    );
}

/// An acceptance that loses its prepared view CAS more than once reads the view again and
/// still stands: a background write, not a refusal, may win more than once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_acceptance_retries_repeated_view_changes() {
    let alice = local_account(ALICE_WORDS, "accept-retry-alice", 25).await;
    let bob = local_account(BOB_WORDS, "accept-retry-bob", 55).await;
    let requested = request(&bob, &alice, 1_100, 65);
    crate::friend_test_support::admit_request(
        &alice.app,
        &alice.device,
        &requested.request,
        bob.authority.operations(),
        1_101,
    )
    .unwrap();
    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let losses = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    lose_acceptance_view_cas(
        &alice.app,
        Arc::clone(&alice.device),
        2,
        Arc::clone(&losses),
    );

    let accepted = alice
        .app
        .friend_authoring()
        .accept(
            &*alice.device,
            alice.authority.clone(),
            &alice.card,
            bob.account_id,
            requested.request_id,
            1_200,
            &mut PatternEntropy(95),
        )
        .unwrap();

    assert_eq!(losses.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(accepted.event.unsigned.id_body.lane_seq, 1);
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// One account accepts many requests at once, again and again: every acceptance must stand.
/// A refused attempt commits nothing, so a view race is read again, never a failed accept.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_accepts_of_one_account_all_stand() {
    const SENDERS: u8 = 4;
    const ROUNDS: u8 = 20;
    for round in 0..ROUNDS {
        let alice = local_account(
            ALICE_WORDS,
            &format!("accept-many-alice-{round}"),
            17 + round,
        )
        .await;
        let mut senders = Vec::new();
        let mut requests = Vec::new();
        for index in 0..SENDERS {
            let marker = 90 + round.wrapping_mul(SENDERS) + index;
            let words = AccountMnemonic::generate(&mut PatternEntropy(marker))
                .unwrap()
                .expose_words()
                .to_string();
            let sender = local_account(
                &words,
                &format!("accept-many-sender-{round}-{index}"),
                marker,
            )
            .await;
            let requested = request(&sender, &alice, 1_100 + u64::from(index), marker);
            crate::friend_test_support::admit_request(
                &alice.app,
                &alice.device,
                &requested.request,
                sender.authority.operations(),
                1_101 + u64::from(index),
            )
            .unwrap();
            trust_peer_authority(&alice.app, alice.account_id, &sender.authority);
            requests.push(requested.request_id);
            senders.push(sender);
        }
        let results = std::thread::scope(|scope| {
            let handles = requests
                .into_iter()
                .enumerate()
                .map(|(index, request_id)| {
                    let app = &alice.app;
                    let device = &alice.device;
                    let authority = alice.authority.clone();
                    let card = &alice.card;
                    let peer = senders[index].account_id;
                    scope.spawn(move || {
                        app.friend_authoring().accept(
                            device.as_ref(),
                            authority,
                            card,
                            peer,
                            request_id,
                            2_000,
                            &mut PatternEntropy(200 + u8::try_from(index).unwrap()),
                        )
                    })
                })
                .collect::<Vec<_>>();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });
        for result in &results {
            if let Err(error) = result {
                panic!("round {round}: concurrent accept failed: {error}");
            }
        }
    }
}

/// AP-1: a block written without ending the friendship -- one that beat an acceptance it had
/// not seen -- owes the removal: the next applied view writes it once, and never again.
#[tokio::test]
async fn a_block_that_left_a_friendship_standing_ends_it_once() {
    let Friends { alice, bob } = friends().await;
    let decisions = bob.app.friend_private_decisions();
    decisions
        .block(&bob.device, alice.account_id, 3_000)
        .unwrap();
    assert_eq!(
        crate::relationship_authoring::standing_friendships(
            &bob.app,
            bob.account_id,
            alice.account_id
        )
        .unwrap()
        .len(),
        1,
        "the block alone leaves the public friendship standing"
    );
    assert_eq!(
        decisions
            .end_owed_friendships(&bob.device, alice.account_id, 3_100)
            .unwrap(),
        1
    );
    assert!(
        crate::relationship_authoring::standing_friendships(
            &bob.app,
            bob.account_id,
            alice.account_id
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        decisions
            .end_owed_friendships(&bob.device, alice.account_id, 3_200)
            .unwrap(),
        0,
        "a removal already written is never written again"
    );
}

/// Review H1 (note 33): a mini app update its sender wrote while the recipient blocked it is
/// ignored like a DM written then -- receipted, never applied -- straight from the sender's
/// device or as its mailbox copy, so the instance's newest summary (the card line) stays the
/// one written before the block. An update written after the unblock is applied.
#[tokio::test]
async fn an_app_update_written_during_a_block_is_never_applied() {
    use hub_core::webxdc::{DirectMessageAppUpdate, WEBXDC_UPDATE_CONTENT_TYPE};
    const BLOCKED_AT: u64 = 1_000_000;
    const UNBLOCKED_AT: u64 = 1_600_000;
    let Friends { alice, bob } = friends().await;
    let instance = hub_core::webxdc::dm_instance_id(bob.account_id, alice.account_id, &[0x53; 32]);
    let key = hub_crypto::WebxdcStorageKey::for_device(&alice.device);
    alice
        .app
        .store()
        .webxdc_state()
        .insert_instance(
            &key,
            &hub_store::WebxdcInstance {
                account: alice.account_id,
                instance,
                created_by: bob.account_id,
                place: hub_store::WebxdcPlace::Dm {
                    peer: bob.account_id,
                    message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0x52; 16]),
                },
                salt: [0x53; 32],
                manifest_name: "Checklist".to_owned(),
                icon_hash: None,
                bundle_hash: [0x56; 32],
                bundle: hub_store::WebxdcBundleRef {
                    content_id: hub_core::ids::ContentId::from_bytes([0x54; 32]),
                    ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([0x55; 32]),
                    ciphertext_bytes: 2,
                    plaintext_bytes: 1,
                    file_name: "checklist.xdc".to_owned(),
                    media_type: "application/x-webxdc".to_owned(),
                },
                next_sequence: 1,
                next_serial: 1,
                dropped_updates: 0,
                last_seen_serial: 0,
                created_at_ms: 1,
                mode: Default::default(),
            },
        )
        .unwrap();
    let app_update = |serial: u64, summary: &str, at_ms: u64| {
        queue_packet(
            &bob,
            &alice,
            ContentType::new(WEBXDC_UPDATE_CONTENT_TYPE.to_owned()).unwrap(),
            &DirectMessageAppUpdate::encode(instance, serial, b"{}", summary, Vec::new(), 0)
                .unwrap(),
            at_ms,
        )
    };
    let summaries = || {
        alice
            .app
            .store()
            .webxdc_state()
            .updates(&key, alice.account_id, &instance, 0, 16)
            .unwrap()
            .into_iter()
            .map(|update| update.summary)
            .collect::<Vec<_>>()
    };
    let before = app_update(1, "before the block", BLOCKED_AT - 60_000);
    deliver_dm(
        &bob,
        &alice,
        &before,
        Path::Direct {
            now_ms: BLOCKED_AT - 59_000,
        },
    )
    .unwrap();
    assert_eq!(summaries(), vec!["before the block".to_owned()]);

    let decisions = alice.app.friend_private_decisions();
    let mut blocked = decisions
        .block_ending_friendship(&alice.device, bob.account_id, BLOCKED_AT)
        .unwrap();
    let removal = blocked.ended.remove(0);
    let direct = app_update(2, "written while blocked", BLOCKED_AT + 60_000);
    let mailboxed = app_update(3, "written while blocked, mailbox", UNBLOCKED_AT - 1_000);
    deliver_removal(&bob, removal);
    decisions
        .unblock(&alice.device, bob.account_id, UNBLOCKED_AT)
        .unwrap();
    befriend(&alice, &bob, UNBLOCKED_AT + 200, 150);

    deliver_dm(
        &bob,
        &alice,
        &direct,
        Path::Direct {
            now_ms: UNBLOCKED_AT + 3_000,
        },
    )
    .expect("an update written during the block is receipted");
    deliver_dm(&bob, &alice, &mailboxed, Path::Mailbox)
        .expect("a mailbox copy written during the block is receipted");
    assert_eq!(
        summaries(),
        vec!["before the block".to_owned()],
        "an update written during the block is never applied"
    );

    let after = app_update(4, "after the unblock", UNBLOCKED_AT + 1_000);
    deliver_dm(
        &bob,
        &alice,
        &after,
        Path::Direct {
            now_ms: UNBLOCKED_AT + 4_000,
        },
    )
    .unwrap();
    assert_eq!(
        summaries(),
        vec![
            "before the block".to_owned(),
            "after the unblock".to_owned()
        ]
    );
}

/// L11: one device keeps changing a relationship with one peer, and every transition still
/// lands on both sides: 33 friendships accepted and ended by Bob are 33 incarnations, each with
/// lanes of its own, and each ended one is retired, so his lanes toward Alice never pile up
/// (33 of them would overflow the direction's selectors).
#[tokio::test]
async fn one_device_keeps_changing_a_relationship_past_one_lane_epoch() {
    keep_changing_one_relationship(33).await;
}

/// Rule 2.1 (review MAJOR 1): a request to an account that is a friend already is refused with
/// its own error, and the friendship stands as it was.
#[tokio::test]
async fn a_request_to_an_account_that_is_a_friend_already_is_refused() {
    let alice = local_account(ALICE_WORDS, "friends-alice", 27).await;
    let bob = local_account(BOB_WORDS, "friends-bob", 57).await;
    befriend(&alice, &bob, 1_200, 90);
    let refused = alice.app.friend_authoring().request(
        alice.device.as_ref(),
        alice.authority.clone(),
        &alice.card,
        &bob.card,
        FriendDisplayName::new("Bob".to_owned()).unwrap(),
        5_000,
        &mut PatternEntropy(73),
    );
    assert!(
        matches!(
            refused,
            Err(crate::AcceptFriendRequestError::AlreadyFriends)
        ),
        "{:?}",
        refused.as_ref().err()
    );
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// M19 3.1: a pair whose inputs did not move is never reduced again. Alice has two friends;
/// folding her whole account twice reduces no pair the second time, and ending her friendship
/// with Bob reduces Bob's pair only: Carol's stays the view reduced before. Every cached fold
/// equals a fold that reduces each pair from its evidence, before and after Alice's restart.
#[tokio::test]
async fn an_action_on_one_friend_reduces_only_that_pair() {
    use crate::account_view_publication::{
        prepare_rebuilt_account_view, take_pair_views_reduced_for_test, without_pair_view_cache,
    };
    let alice = local_account(ALICE_WORDS, "pairs-alice", 23).await;
    let bob = local_account(BOB_WORDS, "pairs-bob", 53).await;
    let carol = local_account(CAROL_WORDS, "pairs-carol", 83).await;
    befriend(&alice, &bob, 1_200, 90);
    befriend(&alice, &carol, 1_600, 120);
    let alice_pairs = |reduced: Vec<(AccountId, AccountId)>| {
        reduced
            .into_iter()
            .filter(|(local, _)| *local == alice.account_id)
            .map(|(_, peer)| peer)
            .collect::<Vec<_>>()
    };
    let equals_full_fold = |local: &LocalAccount| {
        let cached = prepare_rebuilt_account_view(local.app.store(), local.account_id).unwrap();
        let full = without_pair_view_cache(|| {
            prepare_rebuilt_account_view(local.app.store(), local.account_id)
        })
        .unwrap();
        assert_eq!(
            cached.checkpoint.checkpoint(),
            full.checkpoint.checkpoint(),
            "the cached fold differs from the full one"
        );
    };

    prepare_rebuilt_account_view(alice.app.store(), alice.account_id).unwrap();
    let _ = take_pair_views_reduced_for_test();
    prepare_rebuilt_account_view(alice.app.store(), alice.account_id).unwrap();
    assert_eq!(
        alice_pairs(take_pair_views_reduced_for_test()),
        Vec::<AccountId>::new(),
        "a fold of unchanged pairs reduces none"
    );
    equals_full_fold(&alice);

    let _ = take_pair_views_reduced_for_test();
    let mut ended = alice
        .app
        .friend_private_decisions()
        .remove_friend(&alice.device, bob.account_id, 3_000)
        .unwrap();
    assert_eq!(ended.len(), 1, "one friendship stood");
    deliver_removal(&bob, ended.remove(0));
    assert_eq!(contact_state(&alice, bob.account_id), None);
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
    prepare_rebuilt_account_view(alice.app.store(), alice.account_id).unwrap();
    let reduced = alice_pairs(take_pair_views_reduced_for_test());
    assert!(
        reduced.contains(&bob.account_id),
        "the changed pair is reduced: {reduced:?}"
    );
    assert!(
        !reduced.contains(&carol.account_id),
        "an unchanged pair is never reduced again: {reduced:?}"
    );
    equals_full_fold(&alice);

    let LocalAccount {
        mnemonic,
        _directory,
        app,
        account_id,
        device,
        authority,
        card,
    } = alice;
    drop(app);
    let app = Arc::new(HubApp::open(Some(_directory.path())).unwrap());
    let alice = LocalAccount {
        mnemonic,
        _directory,
        app,
        account_id,
        device,
        authority,
        card,
    };
    // M19 3.5: the reopened store keeps no pair view; the first fold reduces each pair once
    // from its evidence, and the next reduces none.
    let reopened_pairs = |reduced: Vec<(AccountId, AccountId)>| {
        reduced
            .into_iter()
            .filter(|(local, _)| *local == alice.account_id)
            .count()
    };
    let _ = take_pair_views_reduced_for_test();
    prepare_rebuilt_account_view(alice.app.store(), alice.account_id).unwrap();
    assert!(
        reopened_pairs(take_pair_views_reduced_for_test()) <= 2,
        "each pair is reduced at most once after a restart"
    );
    prepare_rebuilt_account_view(alice.app.store(), alice.account_id).unwrap();
    assert_eq!(reopened_pairs(take_pair_views_reduced_for_test()), 0);
    equals_full_fold(&alice);
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// M19 3.4: while Bob's removal is still being published on Alice's device, her account
/// projection reads the published rows with the moved pair reduced again: no whole-account
/// fold, Carol's unchanged pair never reduced, and the same view the full read fold gives. The
/// staged removal is not evidence until its publication completes, so the read shows Bob as
/// the stored evidence does; once it completes, Bob is gone.
#[tokio::test]
async fn a_read_during_a_publication_in_flight_folds_no_unchanged_pair() {
    use crate::account_view_publication::{
        prepare_account_view_for_reading, read_account_view_unpublished,
        take_pair_views_reduced_for_test, take_whole_account_folds_for_test,
        without_pair_view_cache,
    };
    let alice = local_account(ALICE_WORDS, "read-held-alice", 19).await;
    let bob = local_account(BOB_WORDS, "read-held-bob", 49).await;
    let carol = local_account(CAROL_WORDS, "read-held-carol", 79).await;
    befriend(&alice, &bob, 1_200, 90);
    befriend(&alice, &carol, 1_600, 120);
    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap();
    let removal = ended.remove(0);
    let decision = FriendControlBody::decision(removal.decision);
    let authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &removal.authority_plan,
    );
    let packet = receive_held(&alice, decision, &authority);

    let _ = take_pair_views_reduced_for_test();
    let _ = take_whole_account_folds_for_test();
    let view = read_account_view_unpublished(&alice.app, alice.account_id).unwrap();
    assert_eq!(
        contact_state(&alice, bob.account_id),
        Some(AccountContactState::Accepted),
        "a staged removal is not evidence yet"
    );
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
    assert_eq!(
        take_whole_account_folds_for_test(),
        0,
        "a read never folds the whole account"
    );
    let reduced = take_pair_views_reduced_for_test()
        .into_iter()
        .filter(|(local, _)| *local == alice.account_id)
        .map(|(_, peer)| peer)
        .collect::<Vec<_>>();
    assert!(
        !reduced.contains(&carol.account_id),
        "an unchanged pair is never reduced for a read: {reduced:?}"
    );
    let full = without_pair_view_cache(|| {
        prepare_account_view_for_reading(alice.app.store(), alice.account_id, None)
    })
    .unwrap();
    assert_eq!(
        &view.materialize_checkpoint().unwrap(),
        full.checkpoint.checkpoint(),
        "the read differs from the full read fold"
    );

    assert_eq!(
        crate::relationship_publication::RelationshipPublicationRecovery::new(&alice.app)
            .reconcile_one(alice.account_id, packet)
            .unwrap(),
        crate::relationship_publication::RelationshipPublicationRecoveryOutcome::StagedCompleted
    );
    assert_eq!(contact_state(&alice, bob.account_id), None);
    assert_eq!(
        contact_state(&alice, carol.account_id),
        Some(AccountContactState::Accepted)
    );
}

/// ADR 0065 and L11 test 7: two hundred transitions with one peer, retired as they end, keep
/// the pair's storage bounded. About nine minutes in a debug build (each action reduces the whole pair history), so it runs on request.
#[tokio::test]
#[ignore = "about nine minutes in a debug build; run with --ignored"]
async fn one_device_makes_two_hundred_relationship_transitions_with_one_peer() {
    keep_changing_one_relationship(100).await;
}

/// Bob accepts and then ends (by removal, every fifth time by a block and an unblock) `cycles`
/// friendships with Alice: each its own incarnation, retired once it ended and the next one
/// began (L11). Both projections agree after every delivery, and again after Bob's app restarts
/// from disk.
async fn keep_changing_one_relationship(cycles: u64) {
    // Accounts of their own: the loaded and decoded relationship caches are process-wide and
    // keyed by the pair, so a test running beside this one with the shared Alice and Bob would
    // replace their entries with another history and make this one's work counts cold.
    let words = |marker| {
        AccountMnemonic::generate(&mut PatternEntropy(marker))
            .unwrap()
            .expose_words()
            .to_string()
    };
    let alice = local_account(&words(231), "m19-alice", 11).await;
    let bob = local_account(&words(232), "m19-bob", 41).await;
    // The signatures each cycle verifies: new events only, never the history (flat per action).
    let mut verified_per_cycle = Vec::new();
    // M19 3.1: the pairs each cycle reduces from their evidence: each new revision of the one
    // pair once on either side, never again for a fold of an unchanged pair.
    let mut pairs_reduced_per_cycle = Vec::new();
    let _ = crate::account_view_publication::take_pair_views_reduced_for_test();
    // M19 3.2: the records each cycle decodes and validates: the new ones, never the history.
    let mut decoded_per_cycle = Vec::new();
    let mut validated_per_cycle = Vec::new();
    let _ = crate::account_view_publication::take_records_decoded_for_test();
    // M19 3.3: the request verdicts each cycle computes: the new requests', never every one.
    let mut verdicts_per_cycle = Vec::new();
    let _ = crate::account_view_publication::take_request_verdicts_computed_for_test();
    for cycle in 0_u64..cycles {
        let at_ms = 10_000 + cycle * 10_000;
        let verified_before = hub_viewbase::relationship_signature_verifications();
        let validated_before = hub_viewbase::relationship_records_validated();
        befriend(
            &alice,
            &bob,
            at_ms,
            (cycle as u8).wrapping_mul(3).wrapping_add(90),
        );
        let ended = if cycle % 5 == 4 {
            let mut blocked = bob
                .app
                .friend_private_decisions()
                .block_ending_friendship(&bob.device, alice.account_id, at_ms + 2_000)
                .unwrap();
            assert_eq!(
                blocked.ended.len(),
                1,
                "cycle {cycle}: one friendship stood"
            );
            blocked.ended.remove(0)
        } else {
            let mut ended = bob
                .app
                .friend_private_decisions()
                .remove_friend(&bob.device, alice.account_id, at_ms + 2_000)
                .unwrap();
            assert_eq!(ended.len(), 1, "cycle {cycle}: one friendship stood");
            ended.remove(0)
        };
        deliver_removal(&alice, ended);
        if cycle % 5 == 4 {
            bob.app
                .friend_private_decisions()
                .unblock(&bob.device, alice.account_id, at_ms + 3_000)
                .unwrap();
        }
        assert_eq!(contact_state(&bob, alice.account_id), None, "cycle {cycle}");
        assert_eq!(contact_state(&alice, bob.account_id), None, "cycle {cycle}");
        verified_per_cycle
            .push(hub_viewbase::relationship_signature_verifications() - verified_before);
        pairs_reduced_per_cycle
            .push(crate::account_view_publication::take_pair_views_reduced_for_test().len());
        decoded_per_cycle.push(crate::account_view_publication::take_records_decoded_for_test());
        validated_per_cycle.push(hub_viewbase::relationship_records_validated() - validated_before);
        verdicts_per_cycle.push(
            crate::account_view_publication::take_request_verdicts_computed_for_test() as u64,
        );
    }
    eprintln!("signature verifications per cycle: {verified_per_cycle:?}");
    eprintln!("pair reductions per cycle: {pairs_reduced_per_cycle:?}");
    let early_pairs = pairs_reduced_per_cycle[1..6].iter().copied().max().unwrap();
    assert!(
        pairs_reduced_per_cycle[6..]
            .iter()
            .all(|later| *later <= early_pairs + 2),
        "pair reductions per action grow with history: {pairs_reduced_per_cycle:?}"
    );
    eprintln!("records decoded per cycle: {decoded_per_cycle:?}");
    eprintln!("records validated per cycle: {validated_per_cycle:?}");
    eprintln!("request verdicts computed per cycle: {verdicts_per_cycle:?}");
    for (work, per_cycle) in [
        (
            "decoded",
            decoded_per_cycle
                .iter()
                .map(|n| *n as u64)
                .collect::<Vec<_>>(),
        ),
        ("validated", validated_per_cycle),
        ("verdicts", verdicts_per_cycle),
    ] {
        let early = per_cycle[1..6].iter().copied().max().unwrap();
        // M4: a kept request node's verdict is reused while its author device's authority
        // stands, so a reduction computes only the new requests' verdicts.
        assert!(
            per_cycle[6..].iter().all(|later| *later <= early + 8),
            "{work} work per action grows with history: {per_cycle:?}"
        );
    }
    let early = verified_per_cycle[1..6].iter().copied().max().unwrap();
    assert!(
        early > 0,
        "the cycles verify their signatures on this thread"
    );
    assert!(
        verified_per_cycle[6..]
            .iter()
            .all(|later| *later <= early + 8),
        "signature work per action grows with history: {verified_per_cycle:?}"
    );
    // L11: every ended friendship's incarnation is retired once the next one starts, so the
    // pair keeps its live incarnations only, whatever the history.
    let retired = bob
        .app
        .store()
        .relationships()
        .retired_incarnations(bob.account_id, alice.account_id)
        .unwrap();
    assert!(
        retired.len() as u64 + 2 >= cycles,
        "every ended incarnation but the newest is retired: {} of {cycles}",
        retired.len()
    );
    // M4: the reused verdicts give the same views a fold that computes every verdict gives.
    for local in [&alice, &bob] {
        let cached = crate::account_view_publication::prepare_rebuilt_account_view(
            local.app.store(),
            local.account_id,
        )
        .unwrap();
        let full = crate::account_view_publication::without_pair_view_cache(|| {
            crate::account_view_publication::prepare_rebuilt_account_view(
                local.app.store(),
                local.account_id,
            )
        })
        .unwrap();
        assert_eq!(
            cached.checkpoint.checkpoint(),
            full.checkpoint.checkpoint(),
            "the reused verdicts differ from computed ones"
        );
    }

    befriend(&alice, &bob, 2_000_000, 7);
    let LocalAccount {
        mnemonic,
        _directory,
        app,
        account_id,
        device,
        authority,
        card,
    } = bob;
    drop(app);
    let app = Arc::new(HubApp::open(Some(_directory.path())).unwrap());
    let bob = LocalAccount {
        mnemonic,
        _directory,
        app,
        account_id,
        device,
        authority,
        card,
    };
    bob.app.rebuild_account_view(bob.account_id).unwrap();
    alice.app.rebuild_account_view(alice.account_id).unwrap();
    for (local, peer) in [(&alice, &bob), (&bob, &alice)] {
        assert_eq!(
            contact_state(local, peer.account_id),
            Some(AccountContactState::Accepted)
        );
    }
}

/// External findings 5, A7: a live request with work takes a device-wide verification start
/// only when its sender signed it to this account and work is asked at all, so forged requests
/// (or work sent while none is asked) never use up the starts honest requests wait for.
#[tokio::test]
async fn a_live_request_takes_a_verification_start_only_when_signed_and_work_is_asked() {
    use hub_net::FriendRequestService as _;
    let alice = local_account(ALICE_WORDS, "verification-start-alice", 17).await;
    let bob = local_account(BOB_WORDS, "verification-start-bob", 47).await;
    let authored = request(&alice, &bob, 1_100, 61);
    let work = Some(hub_core::request_work::RequestWork {
        nonce: [0; hub_core::request_work::REQUEST_WORK_NONCE_BYTES],
    });
    let mut forged = authored.request.request.decode().unwrap();
    forged.signature = hub_core::wire::Ed25519Signature::from_bytes([7; 64]);
    let forged = hub_core::friend::FriendRequestBody {
        request: hub_core::codec::CanonicalBytes::from_value(&forged).unwrap(),
        ext: hub_core::friend::FriendRequestBodyExtensions {
            work,
            ..Default::default()
        },
    };
    let signed = hub_core::friend::FriendRequestBody {
        request: authored.request.request.clone(),
        ext: hub_core::friend::FriendRequestBodyExtensions {
            work,
            ..Default::default()
        },
    };
    let ingress = FriendRequestIngress::new_with_authority(
        Arc::clone(&bob.app),
        Arc::clone(&bob.device),
        bob.authority.clone(),
    )
    .unwrap();
    let peer = hub_net::AuthenticatedTransportPeer::from_endpoint_id(
        alice.authority.manifest().id_body.active_devices.as_slice()[0].iroh_endpoint_id,
    );
    let starts = bob.app.friend_request_verification_starts_left();
    assert!(ingress.stage_request(peer, forged.clone()).await.is_err());
    assert_eq!(
        bob.app.friend_request_verification_starts_left(),
        starts,
        "a forged request takes no start"
    );
    let _ = ingress.stage_request(peer, signed).await;
    assert_eq!(
        bob.app.friend_request_verification_starts_left(),
        starts,
        "no start is taken while no work is asked"
    );
    bob.app.note_friend_request_work_published(8, 0);
    assert!(ingress.stage_request(peer, forged).await.is_err());
    assert_eq!(
        bob.app.friend_request_verification_starts_left(),
        starts,
        "a forged request takes no start while work is asked"
    );
}

/// External findings 5, A3: a contact's live GIF DMs are paced like any other DM: a burst past
/// the bucket is refused without a receipt.
#[tokio::test]
async fn a_live_gif_burst_over_the_bucket_is_deferred() {
    const AT: u64 = 2_000_000;
    let Friends { alice, bob } = friends().await;
    tokio::time::pause();
    let gif = hub_core::giphy::GiphyGif {
        id: hub_core::giphy::GiphyGifId::parse("abc123").unwrap(),
        title: hub_core::giphy::GiphyTitle::sanitized("A waving crab"),
        animated_url: hub_core::giphy::GiphyMediaUrl::parse(
            "https://media.giphy.com/media/abc123/giphy.gif",
        )
        .unwrap(),
        still_url: hub_core::giphy::GiphyMediaUrl::parse(
            "https://media.giphy.com/media/abc123/giphy_s.gif",
        )
        .unwrap(),
        width: 480,
        height: 270,
    };
    let burst: Vec<_> = (0..=u64::from(crate::live_dm_rate::BURST))
        .map(|index| {
            let draft = bob
                .app
                .message_history()
                .direct_message_gif(bob.account_id, alice.account_id, gif.clone(), None)
                .unwrap();
            queue_packet(&bob, &alice, draft.content_type, &draft.payload, AT + index)
        })
        .collect();
    let now = AT + 1_000;
    for delivery in &burst[..burst.len() - 1] {
        deliver_dm(&bob, &alice, delivery, Path::Direct { now_ms: now }).unwrap();
    }
    assert!(matches!(
        deliver_dm(
            &bob,
            &alice,
            burst.last().unwrap(),
            Path::Direct { now_ms: now }
        ),
        Err(crate::FriendPacketIngressError::LiveDmRateLimited)
    ));
}

/// REL-3: a decision from an account this device holds no request with takes no row. The same
/// account and device twice: `elsewhere` asks bob and bob accepts, but bob's decision reaches
/// `alice`, which never heard of the request (a hostile client signs any lane event; a real
/// acceptance stands in for it here).
#[tokio::test]
async fn a_decision_with_no_request_here_reserves_no_row() {
    let alice = local_account(ALICE_WORDS, "rel3-alice", 11).await;
    let elsewhere = local_account(ALICE_WORDS, "rel3-alice-2", 11).await;
    let bob = local_account(BOB_WORDS, "rel3-bob", 41).await;
    let at_ms = 1_200;
    for account in [&elsewhere, &bob] {
        crate::friend_test_support::publish_own_discovery(
            account.app.store(),
            &account.device,
            &account.card,
            at_ms - 1,
        );
    }
    crate::friend_test_support::know_peer(&elsewhere.app, &bob.app);
    let requested = request(&elsewhere, &bob, at_ms, 90);
    let _ = crate::friend_test_support::admit_request(
        &bob.app,
        &bob.device,
        &requested.request,
        elsewhere.authority.operations(),
        at_ms + 1,
    );
    trust_peer_authority(&bob.app, bob.account_id, &elsewhere.authority);
    let accepted = bob
        .app
        .friend_authoring()
        .accept(
            &*bob.device,
            bob.authority.clone(),
            &bob.card,
            elsewhere.account_id,
            requested.request_id,
            at_ms + 300,
            &mut PatternEntropy(110),
        )
        .unwrap();

    trust_peer_authority(&alice.app, alice.account_id, &bob.authority);
    let before = alice
        .app
        .store()
        .relationships()
        .usage(alice.account_id)
        .unwrap();
    let decision = FriendControlBody::decision(accepted.decision);
    let decision_authority = finalized_authority(
        decision.authority().expect("decision authority carrier"),
        &accepted.authority_plan,
    );
    let _ = FriendRequestIngress::new_with_authority(
        Arc::clone(&alice.app),
        Arc::clone(&alice.device),
        alice.authority.clone(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(decision, &decision_authority);
    let after = alice
        .app
        .store()
        .relationships()
        .usage(alice.account_id)
        .unwrap();
    assert_eq!(
        after.peer_reservation_count, before.peer_reservation_count,
        "a decision with no request behind it must not take a row"
    );
}

/// Busy run 3 (Cross-machine #6): a block of an ex-friend stands once the ended pair is
/// retired and deleted after the block. The block is the blocker's private policy, never the
/// pair's, so it stays in the block index with no pair and lifts only by an explicit unblock.
#[tokio::test]
async fn a_block_stands_after_the_ended_pair_is_retired() {
    let Friends { alice, bob } = friends().await;
    let mut ended = bob
        .app
        .friend_private_decisions()
        .remove_friend(&bob.device, alice.account_id, 3_000)
        .unwrap();
    deliver_removal(&alice, ended.remove(0));
    let decisions = alice.app.friend_private_decisions();
    decisions
        .block(&alice.device, bob.account_id, 3_100)
        .unwrap();
    assert!(
        alice
            .app
            .store()
            .account_block(alice.account_id, bob.account_id)
            .unwrap()
            .is_some()
    );
    decisions
        .retire_ended(&alice.device, bob.account_id, 3_200)
        .unwrap();
    assert!(
        alice
            .app
            .store()
            .relationships()
            .pair_is_retired(alice.account_id, bob.account_id)
            .unwrap()
    );
    assert!(
        alice
            .app
            .store()
            .account_block(alice.account_id, bob.account_id)
            .unwrap()
            .is_some(),
        "the block stands without the pair"
    );
    decisions
        .unblock(&alice.device, bob.account_id, 3_300)
        .expect("only an explicit unblock lifts the block");
}
