//! P-ACCOUNT-LOG AL2 over two apps: a DM is an activity row on each side and never an account
//! operation, and its cost does not grow with the account's history. The fixture is a trimmed
//! copy of `profile_publication::tests`' own, per the convention of copying rather than sharing
//! across sibling test modules.

use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    friend::{FriendDisplayName, FriendPacketBody},
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId},
    manifest::ManifestProofBytes,
    wire::{ActivityDirection, ContentType, WireVersion},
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
    HubApp, NetworkActivityState,
};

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

struct LocalAccount {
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
    let alice = local_account(ALICE_WORDS, "al2-alice", 11).await;
    let bob = local_account(BOB_WORDS, "al2-bob", 41).await;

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

/// `from` sends `to` a DM at `at_ms`, and its mailbox copy reaches `to`.
fn exchange(from: &LocalAccount, to: &LocalAccount, at_ms: u64) -> OutboxDelivery {
    let delivery = from
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&from.device),
            from.authority.clone(),
            to.account_id,
            ContentType::new(hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned())
                .unwrap(),
            &hub_core::direct_message::DirectMessage::encode_text(
                &format!("message at {at_ms}"),
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            at_ms,
            &mut PatternEntropy(u8::try_from(at_ms % 251).unwrap()),
        )
        .unwrap();
    deliver(from, to, &delivery);
    delivery
}

/// Hands `delivery`, one of `from`'s, to `to`'s packet ingress as its mailbox copy arrives.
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

/// What a DM may change on one side: the account log (its own source operations and its
/// documents' revisions), the activity rows, the stored view and the rebuilds run.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Footprint {
    source_operations: u64,
    document_revisions: Vec<u64>,
    activity_rows: u64,
    view_current: bool,
    rebuilds: u64,
}

fn footprint(account: &LocalAccount) -> Footprint {
    let store = account.app.store();
    Footprint {
        source_operations: store
            .local_sources()
            .usage(account.account_id)
            .unwrap()
            .operation_count,
        document_revisions: store
            .documents()
            .catalog_entries(account.account_id)
            .unwrap()
            .into_iter()
            .map(|entry| entry.revision)
            .collect(),
        activity_rows: store.packet_activity().count(account.account_id).unwrap(),
        view_current: store
            .account_views()
            .materialize_current_checkpoint(account.account_id)
            .unwrap()
            .is_some(),
        rebuilds: account.app.account_view_refreshes_for_test(),
    }
}

/// The change one DM from Alice to Bob makes on each side, after `history` DMs each way.
async fn per_dm_change(history: u64) -> [(Footprint, Footprint); 2] {
    let Friends { alice, bob } = friends().await;
    for index in 0..history {
        exchange(&alice, &bob, 2_000 + 2 * index);
        exchange(&bob, &alice, 2_001 + 2 * index);
    }
    let before = [footprint(&alice), footprint(&bob)];
    exchange(&alice, &bob, 2_000 + 2 * history);
    let after = [footprint(&alice), footprint(&bob)];
    [
        (before[0].clone(), after[0].clone()),
        (before[1].clone(), after[1].clone()),
    ]
}

#[tokio::test]
async fn dm_send_and_receive_append_no_source_operation() {
    let Friends { alice, bob } = friends().await;
    let before = [footprint(&alice), footprint(&bob)];
    let delivery = exchange(&alice, &bob, 2_000);
    let after = [footprint(&alice), footprint(&bob)];

    for (before, after) in before.iter().zip(&after) {
        assert_eq!(after.source_operations, before.source_operations);
        assert_eq!(after.document_revisions, before.document_revisions);
        assert_eq!(after.activity_rows, before.activity_rows + 1);
    }
    let item = |account: &LocalAccount| {
        account
            .app
            .activity()
            .recent(account.account_id, 50)
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == delivery.envelope.delivery_id)
            .unwrap()
    };
    let sent = item(&alice);
    assert_eq!(sent.direction, ActivityDirection::SENT);
    assert_eq!(sent.peer_account, bob.account_id);
    assert_eq!(sent.author_device_id, alice.device.device_id());
    assert_eq!(sent.state, NetworkActivityState::Pending);
    let received = item(&bob);
    assert_eq!(received.direction, ActivityDirection::RECEIVED);
    assert_eq!(received.peer_account, alice.account_id);
    assert_eq!(received.author_device_id, bob.device.device_id());
    assert_eq!(received.state, NetworkActivityState::Received);
}

/// A Yapp update whose packet could not be queued when it was written still reaches the friend,
/// before the next one and once.
#[tokio::test]
async fn an_owed_yapp_packet_reaches_the_friend_in_order_and_once() {
    let Friends { alice, bob } = friends().await;
    let salt = [0x15; 32];
    let instance = hub_core::webxdc::dm_instance_id(alice.account_id, bob.account_id, &salt);
    for (local, peer) in [(&alice, &bob), (&bob, &alice)] {
        let record = hub_store::WebxdcInstance {
            account: local.account_id,
            instance,
            created_by: alice.account_id,
            place: hub_store::WebxdcPlace::Dm {
                peer: peer.account_id,
                message_delivery_id: hub_core::ids::DeliveryId::from_bytes([4; 16]),
            },
            salt,
            manifest_name: "App".to_owned(),
            icon_hash: None,
            bundle_hash: [5; 32],
            bundle: hub_store::WebxdcBundleRef {
                content_id: hub_core::ids::ContentId::from_bytes([6; 32]),
                ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([7; 32]),
                ciphertext_bytes: 2,
                plaintext_bytes: 1,
                file_name: "app.xdc".to_owned(),
                media_type: "application/x-webxdc".to_owned(),
            },
            next_sequence: 1,
            next_serial: 1,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms: 1,
            mode: Default::default(),
        };
        assert!(
            local
                .app
                .store()
                .webxdc_state()
                .insert_instance(
                    &hub_crypto::WebxdcStorageKey::for_device(&local.device),
                    &record,
                )
                .unwrap()
        );
    }
    let key = hub_crypto::WebxdcStorageKey::for_device(&alice.device);
    // Two updates are written; the packet of neither was queued before the app ended.
    for payload in [r#"{"n":1}"#, r#"{"n":2}"#] {
        alice
            .app
            .webxdc()
            .author_update(
                alice.account_id,
                &instance,
                alice.device.device_id(),
                &key,
                payload,
                "",
                false,
            )
            .unwrap();
    }
    let outbox = || {
        let (mut pending, _) = alice
            .app
            .store()
            .outbox()
            .pending_account_page(alice.account_id, None, 100)
            .unwrap();
        pending.retain(|delivery| {
            delivery.envelope.content_type.as_str() == hub_core::webxdc::WEBXDC_UPDATE_CONTENT_TYPE
        });
        pending.sort_by_key(|delivery| delivery.envelope.packet_seq);
        pending
    };
    assert!(outbox().is_empty());
    let webxdc = alice.app.store().webxdc_state();
    let mut after = None;
    while let Some(packet) = webxdc
        .next_owed_packet(&key, alice.account_id, after.as_ref())
        .unwrap()
    {
        assert!(crate::enqueue_owed_app_update(&alice.app, &alice.device, &packet).unwrap());
        // A second pass that read the same row queues nothing.
        assert!(!crate::enqueue_owed_app_update(&alice.app, &alice.device, &packet).unwrap());
        after = Some(packet.next());
    }
    let queued = outbox();
    assert_eq!(queued.len(), 2);
    for delivery in &queued {
        deliver(&alice, &bob, delivery);
    }
    let held: Vec<(u64, Vec<u8>)> = bob
        .app
        .store()
        .webxdc_state()
        .updates(
            &hub_crypto::WebxdcStorageKey::for_device(&bob.device),
            bob.account_id,
            &instance,
            0,
            10,
        )
        .unwrap()
        .into_iter()
        .map(|update| (update.author_serial, update.payload))
        .collect();
    assert_eq!(
        held,
        [(1, br#"{"n":1}"#.to_vec()), (2, br#"{"n":2}"#.to_vec())]
    );
    assert!(!webxdc.outgoing_waits(alice.account_id).unwrap());
}

#[tokio::test]
async fn activity_exposes_mailbox_custody_and_exact_device_read_progress() {
    use hub_core::mailbox::{copy::InnerKind, storage_types::client_send::DeliveryProgress};
    use hub_store::mailbox::{
        receipt_intent::ReceiptPreference,
        send_intent::{SendEvidence, SendKey},
    };
    let Friends { alice, bob } = friends().await;
    let delivery = exchange(&alice, &bob, 2_000);
    let key = SendKey {
        account: alice.account_id,
        logical_id: delivery.envelope.delivery_id,
        revision: delivery.envelope.delivery_revision,
        kind: InnerKind::PACKET,
    };
    let progress = || {
        alice
            .app
            .activity()
            .message_deliveries(alice.account_id, bob.account_id, &[key.logical_id])
            .unwrap()
            .into_iter()
            .find(|item| item.delivery_id == key.logical_id)
            .unwrap()
            .local_delivery
            .unwrap()
            .progress
    };
    assert_eq!(progress(), Some(DeliveryProgress::SENDING));
    let repo = alice.app.store().mailbox();
    let row = repo.load_send(key).unwrap().unwrap().row;
    let service = hub_core::mailbox::ids::StoreId::from_bytes([1; 16]);
    let ticket = hub_core::mailbox::ticket::StoreTicket {
        store_id: service,
        grant_id: hub_core::mailbox::ids::GrantId::from_bytes([2; 16]),
        grant_revision: 1,
        write_seed: [3; 32],
        outer_key: [4; 32],
        epoch: 1,
        copy_key: [5; 32],
        retention_seconds: 3600,
        ext: Default::default(),
    };
    repo.prepare_send(key, row.generation, &[ticket]).unwrap();
    repo.apply_send_evidence(
        key,
        SendEvidence::StoreCommitted {
            store: service,
            observed_at_ms: 2100,
        },
    )
    .unwrap();
    assert_eq!(progress(), Some(DeliveryProgress::SENT));
    for (read, expected) in [
        (false, DeliveryProgress::DELIVERED),
        (true, DeliveryProgress::READ),
    ] {
        repo.set_receipt_preference(alice.account_id, ReceiptPreference::Enabled)
            .unwrap();
        repo.apply_send_evidence(
            key,
            SendEvidence::Device {
                peer: bob.account_id,
                device: bob.device.device_id(),
                generation: bob.device.generation(),
                read,
            },
        )
        .unwrap();
        assert_eq!(progress(), Some(expected));
        let start = if read { 2_200 } else { 2_100 };
        for time in start..start + 51 {
            exchange(&alice, &bob, time);
        }
        assert!(
            !alice
                .app
                .activity()
                .recent(alice.account_id, 50)
                .unwrap()
                .iter()
                .any(|item| item.delivery_id == key.logical_id)
        );
        assert_eq!(progress(), Some(expected));
    }
    repo.set_receipt_preference(alice.account_id, ReceiptPreference::Disabled)
        .unwrap();
    assert_eq!(
        progress(),
        Some(DeliveryProgress::SENT),
        "receipts off does not show a delivered or read receipt either"
    );
}

/// Test round #33 (the owner's snapshot: row 9 of 29): a received row synced from a sibling
/// names that sibling as its author while the receipt held here is this device's own. It still
/// projects; a receipt a device outside the account signed is still refused.
#[tokio::test]
async fn a_receipt_by_another_own_device_verifies_and_a_foreign_one_does_not() {
    let Friends { alice, bob } = friends().await;
    let delivery = exchange(&alice, &bob, 2_000);
    let store = bob.app.store();
    let mut record = store
        .packet_activity()
        .page(bob.account_id, None, 50)
        .unwrap()
        .records
        .into_iter()
        .find(|record| record.delivery_id == delivery.envelope.delivery_id)
        .unwrap();
    let receipt = store
        .inbox()
        .lookup_activity_display_receipt(record.packet_id)
        .unwrap()
        .unwrap();
    let trusted = |manifest_id| store.manifests().get_trusted(bob.account_id, manifest_id);
    record.author_device_id = hub_core::ids::DeviceId::from_bytes([0x5a; 32]);
    super::verify_received_receipt(bob.account_id, &record, &receipt, trusted).unwrap();

    let mut foreign_selector = receipt.unsigned.clone();
    foreign_selector.receiving_device = alice.device.device_id();
    foreign_selector.receiving_device_generation = alice.device.generation();
    // Signed by a device of another account: naming it, or claiming Bob's device.
    let foreign = alice.device.sign_receipt(foreign_selector).unwrap();
    let mut claimed = foreign.clone();
    claimed.unsigned = receipt.unsigned.clone();
    for forged in [foreign, claimed] {
        assert!(matches!(
            super::verify_received_receipt(bob.account_id, &record, &forged, trusted),
            Err(crate::NetworkActivityError::InvalidReceiptEvidence)
        ));
    }
}

#[tokio::test]
async fn recent_activity_reads_one_page_without_a_rebuild() {
    let Friends { alice, bob } = friends().await;
    let deliveries = (0..3)
        .map(|index| exchange(&alice, &bob, 2_000 + index))
        .collect::<Vec<_>>();
    // A stale view stays stale: the activity page reads the local index, not the account view.
    invalidate_account_view(&alice.app, alice.account_id);
    let rebuilds = alice.app.account_view_refreshes_for_test();

    let all = alice
        .app
        .activity()
        .history_page(alice.account_id, None, 100)
        .unwrap();
    assert!(all.next_cursor.is_none());
    let all = all
        .items
        .iter()
        .map(|item| item.delivery_id)
        .collect::<Vec<_>>();
    let sent = deliveries
        .iter()
        .rev()
        .map(|delivery| delivery.envelope.delivery_id)
        .collect::<Vec<_>>();
    assert_eq!(
        all.iter()
            .copied()
            .filter(|delivery_id| sent.contains(delivery_id))
            .collect::<Vec<_>>(),
        sent,
        "newest first"
    );
    // Pages of one walk the same items in the same order.
    let mut walked = Vec::new();
    let mut cursor = None;
    loop {
        let page = alice
            .app
            .activity()
            .history_page(alice.account_id, cursor, 1)
            .unwrap();
        walked.extend(page.items.iter().map(|item| item.delivery_id));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(walked, all);
    assert_eq!(alice.app.account_view_refreshes_for_test(), rebuilds);
    assert!(
        alice
            .app
            .store()
            .account_views()
            .materialize_current_checkpoint(alice.account_id)
            .unwrap()
            .is_none()
    );
}

/// The budget test (ADR 0056): one DM writes the same rows and runs no account-view rebuild,
/// whether the account holds a short or a ten times longer history.
#[tokio::test]
async fn dm_cost_is_flat_with_history() {
    let short = per_dm_change(1).await;
    let long = per_dm_change(10).await;
    for (side, ((short_before, short_after), (long_before, long_after))) in ["sender", "receiver"]
        .into_iter()
        .zip(short.iter().zip(&long))
    {
        for (before, after) in [(short_before, short_after), (long_before, long_after)] {
            assert_eq!(after.source_operations, before.source_operations, "{side}");
            assert_eq!(
                after.document_revisions, before.document_revisions,
                "{side}"
            );
            assert_eq!(after.activity_rows, before.activity_rows + 1, "{side}");
            assert_eq!(after.rebuilds, before.rebuilds, "{side}");
            assert!(after.view_current, "{side}");
        }
        assert_eq!(
            long_before.activity_rows,
            short_before.activity_rows + 18,
            "{side}"
        );
    }
}

/// Leaves `account_id`'s stored view stale: a note document is written, and every account
/// document is account-view evidence. The fixture's accounts hold no account core to rewrite.
fn invalidate_account_view(app: &HubApp, account_id: AccountId) {
    let descriptor = hub_store::DocumentDescriptor::new(
        account_id,
        hub_core::governance::DocumentIdBody {
            version: WireVersion::new(),
            scope_id: hub_core::governance::derive_scope_id(
                &hub_core::governance::ScopeIdBody::account(account_id),
            )
            .unwrap(),
            document_kind: hub_core::wire::DocumentKind::NOTE,
            partition: 1,
            generation: 1,
        },
    )
    .unwrap();
    app.store()
        .documents()
        .compare_and_replace(&descriptor, None, &[], b"note")
        .unwrap();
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
