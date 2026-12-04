//! P-SIBLING-MAILBOX-CARRIER SC4: the authoring device's carrier worker. The worker runs on a
//! clock that follows tokio's (paused) time and submits to a hook in place of the mailbox; live
//! DM history sessions run over real local endpoints before time is paused.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use hub_core::{
    channel_reaction::ChannelReactionEmoji,
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::{
        DIRECT_MESSAGE_DELETE_CONTENT_TYPE, DIRECT_MESSAGE_EDIT_CONTENT_TYPE,
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE, DirectMessageDelete, DirectMessageEdit,
        DirectMessageReaction, DirectMessageText,
    },
    dm_history::{
        DM_SIBLING_COPY_CONTENT_TYPE, DecodedDmHistoryEntry, DmHistoryEntryKind, DmSiblingCopy,
    },
    governance::{GovernanceEnvelope, GovernanceRefs},
    ids::{AccountId, DeviceId, IrohEndpointId, PacketId},
    limits::DM_HISTORY_PAGE_BODY_BYTES,
    manifest::DeviceManifest,
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    LocalMessageDirection, RootSigningKey, VaultPassword, VaultRecord, decrypt_packet,
};
use hub_net::{
    EndpointConfig, EndpointMode, HubProtocol, HubRouterBuilder, IrohEndpoint, IrohSecretKey,
};
use hub_store::{
    CopiedArchiveMessage, DM_SIBLING_CARRIER_MAX_INTENTS, DmSiblingCarrierIntent, InitialIdentity,
    MessageArchiveInsertOutcome,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use tokio::{sync::oneshot, task::JoinHandle, time::Instant};
use tokio_util::sync::CancellationToken;

use super::{
    carrier::{
        CARRIER_GRACE_MS, CarrierClock, CarrierTestConfig, PACE_SUBMITS, PACE_WINDOW,
        SHUTDOWN_FLUSH, SubmitHook, SubmitOutcome, SubmittedCopy, configure_for_test,
    },
    *,
};
use crate::{
    HubApp, StateInvalidationScope, friend_private_decision::lifecycle_tests::AcceptedFixture,
    sync::AccountDocumentDescriptor,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER: AccountId = AccountId::from_bytes([99; 32]);
const GRACE: Duration = Duration::from_millis(CARRIER_GRACE_MS);

struct Entropy(u8);

impl EntropySource for Entropy {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

fn wall_now_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// The worker's clock in these tests: the wall clock now, then tokio's time.
fn test_clock() -> CarrierClock {
    CarrierClock::Tokio {
        wall_ms: wall_now_ms(),
        at: Instant::now(),
    }
}

fn endpoint_secret(index: u8) -> [u8; 32] {
    [60 + index; 32]
}

fn endpoint_id(index: u8) -> IrohEndpointId {
    IrohEndpointId::from_bytes(
        *IrohSecretKey::from_bytes(&endpoint_secret(index))
            .public()
            .as_bytes(),
    )
}

async fn bind(secret: IrohSecretKey) -> IrohEndpoint {
    EndpointConfig::new(secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap()
}

/// One account whose devices `0..count` the root authorized; device `i` uses endpoint secret
/// `endpoint_secret(i)`.
struct Account {
    root: RootSigningKey,
    devices: Vec<Arc<DeviceKeyBundle>>,
    governance: Vec<GovernanceEnvelope>,
}

impl Account {
    fn new(count: u8) -> Self {
        let root = AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let devices = (0..count)
            .map(|index| Arc::new(device(10 + 20 * index)))
            .collect::<Vec<_>>();
        let governance = devices
            .iter()
            .zip(0_u8..)
            .map(|(device, index)| {
                root.authorize_device(
                    device,
                    endpoint_id(index),
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap()
            })
            .collect();
        Self {
            root,
            devices,
            governance,
        }
    }

    fn id(&self) -> AccountId {
        self.root.account_id()
    }

    fn key(&self, index: usize) -> (DeviceId, u32) {
        (self.devices[index].device_id(), 1)
    }

    /// Device `index`'s app in `dir`, holding the account's governance and trusting its manifest.
    fn install(&self, index: u8, dir: &Path) -> Arc<HubApp> {
        let app = Arc::new(HubApp::open(Some(dir)).unwrap());
        let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
        let password = VaultPassword::new("dm-sibling-carrier-test");
        let mut entropy = Entropy(80 + index);
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            self.id(),
            &self.devices[usize::from(index)],
            &IrohEndpointSecret::from_bytes(endpoint_secret(index)),
            &password,
            &mut entropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(
                    root_vault,
                    device_vault,
                    self.governance[usize::from(index)].clone(),
                )
                .unwrap(),
            )
            .unwrap();
        let frontier = validate_complete_governance(self.id(), &self.governance)
            .unwrap()
            .reduction()
            .governance_heads
            .clone();
        app.store()
            .governance()
            .merge_closure(&self.governance, &frontier)
            .unwrap();
        refresh(&app, self.id());
        app
    }
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
}

/// Rebuilds the account and its view after a governance change, and trusts its manifest.
fn refresh(app: &HubApp, account: AccountId) {
    let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
    app.rebuild_account(account, std::slice::from_ref(&descriptor.body))
        .unwrap();
    app.rebuild_account_view(account).unwrap();
    let authority = app.current_manifest_authority(account).unwrap();
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(authority.manifest(), authority.operations())
        .unwrap();
    app.persist_validated_manifest(&catalog, authority.manifest().manifest_id)
        .unwrap();
}

fn manifest(app: &HubApp, account: AccountId) -> DeviceManifest {
    app.current_manifest_authority(account)
        .unwrap()
        .manifest()
        .clone()
}

fn heads(app: &HubApp, account: AccountId) -> Vec<hub_core::ids::GovernanceOpId> {
    manifest(app, account)
        .id_body
        .governance_heads
        .as_slice()
        .to_vec()
}

/// Appends `operation` at the account's current heads and rebuilds.
fn govern(app: &HubApp, account: AccountId, operation: &GovernanceEnvelope) {
    let heads = heads(app, account);
    app.store().governance().append(operation, &heads).unwrap();
    refresh(app, account);
}

/// Installs real root/service control, the author slot and completed current publications.
fn install_own_route(app: &HubApp, endpoint: &IrohEndpoint, device: &DeviceKeyBundle) {
    use hub_core::{bounded::BoundedVec, codec::CanonicalBytes, mailbox::provisioning::RosterSlot};
    use hub_store::mailbox::test_support::{
        certificate, owner_publication_image_for, owner_service,
    };
    let identity = app.store().local_identity().unwrap().unwrap();
    let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    assert_eq!(root.account_id(), identity.account_id());
    let authority = app
        .current_manifest_authority(identity.account_id())
        .unwrap();
    let current = hub_viewbase::ValidatedMailboxAuthority::validate(
        identity.account_id(),
        authority.operations().to_vec(),
    )
    .unwrap();
    let author = authority
        .operations()
        .iter()
        .find(|operation| {
            operation.unsigned.id_body.action_kind
                == hub_core::wire::GovernanceActionKind::AUTHORIZE
                && hub_core::codec::decode_canonical_body::<
                    hub_core::governance::DeviceAuthorizedPayload,
                >(operation.unsigned.id_body.action_payload.as_slice())
                .is_ok_and(|payload| payload.device_id == device.device_id())
        })
        .unwrap();
    let certificate = certificate(&root, device, author.unsigned.governance_op_id.into_bytes());
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_authority(identity.account_id(), current)
        .unwrap();
    app.store()
        .mailbox()
        .install_control_authority(prepared)
        .unwrap();
    let mut image = owner_publication_image_for(&mnemonic, &root, &certificate, 1, 1, 1);
    image.rosters = BoundedVec::new(
        image
            .rosters
            .as_slice()
            .iter()
            .map(|exact| {
                let mut roster = exact.decode().unwrap();
                let slot = device
                    .derive_mailbox_slot(roster.store_id, roster.allocation)
                    .unwrap();
                roster.slots = BoundedVec::new(vec![
                    CanonicalBytes::from_value(&RosterSlot {
                        slot: hub_crypto::mailbox::slot_id(slot.public_key(), roster.store_id)
                            .unwrap(),
                        slot_key: slot.public_key().into_bytes(),
                        pending: false,
                        activation_rule: None,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ])
                .unwrap();
                let root = mnemonic.derive_mailbox_root(roster.store_id).unwrap();
                CanonicalBytes::from_value(
                    &root
                        .recovery_signing()
                        .sign_root_slot_roster(owner_service().public_key(), roster)
                        .unwrap(),
                )
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    let prepared = app
        .store()
        .mailbox()
        .prepare_control_image(identity.account_id(), image, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    app.store()
        .mailbox()
        .install_control_image(prepared)
        .unwrap();
    let card = app
        .prepare_local_hub_card_for_active_device(identity, endpoint, device, wall_now_ms())
        .unwrap();
    let publications = crate::mailbox::authority::current::prepare_for_test(
        app.store(),
        device,
        card.card(),
        wall_now_ms(),
    )
    .unwrap();
    for publication in &publications {
        if publication.published() {
            continue;
        }
        let count = publication.head().decode().unwrap().page_count;
        for index in 0..count {
            app.store()
                .mailbox()
                .record_publication_result(publication, index, index + 1 == count)
                .unwrap();
        }
    }
    app.store()
        .mailbox()
        .select_authority_publications(
            card.card().unsigned.account_id,
            &publications.iter().collect::<Vec<_>>(),
        )
        .unwrap();
}

fn intents(app: &HubApp, account: AccountId) -> Vec<DmSiblingCarrierIntent> {
    app.store()
        .message_archive()
        .carrier_intents(account, 0, DM_SIBLING_CARRIER_MAX_INTENTS)
        .unwrap()
}

fn own_sends(
    app: &HubApp,
    account: AccountId,
) -> Vec<hub_core::mailbox::storage_types::client_send::ClientSendRow> {
    let page = app
        .store()
        .mailbox()
        .due_sends(account, u64::MAX, None, 64)
        .unwrap();
    assert!(!page.more, "the fixture fits one bounded index page");
    page.rows
        .into_iter()
        .filter(|row| row.kind == hub_core::mailbox::copy::InnerKind::OWN_HISTORY)
        .collect()
}

/// A DM `peer` sent the account, copied into `app`'s archive; its archive sequence.
fn incoming(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    peer: AccountId,
    marker: u8,
) -> u64 {
    match app
        .store()
        .message_archive()
        .admit_copied(
            device,
            account,
            CopiedArchiveMessage {
                sibling_device_id: device.device_id(),
                sibling_device_generation: 1,
                peer_account_id: peer,
                direction: LocalMessageDirection::Incoming,
                delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(peer, [marker; 16]),
                packet_id: PacketId::from_bytes([marker; 32]),
                created_at_ms: 1_000 + u64::from(marker),
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    hub_store::dm_id_fixtures::bound_id_with_salt(peer, [marker; 16]),
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "carrier test message",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            2_000,
            &mut Entropy(marker),
        )
        .unwrap()
    {
        MessageArchiveInsertOutcome::Inserted { archive_seq }
        | MessageArchiveInsertOutcome::AlreadyPresent { archive_seq } => archive_seq,
        MessageArchiveInsertOutcome::Deleted => panic!("copied DM was kept out"),
    }
}

/// A read marker on `peer`'s conversation written at `now_ms`, carried as on an account with a
/// sibling.
fn read(app: &HubApp, account: AccountId, peer: AccountId, archive_seq: u64, now_ms: u64) {
    let (_, changed) = app
        .store()
        .message_archive()
        .mark_read_through_with_outcome_at(account, peer, archive_seq, now_ms, true)
        .unwrap();
    assert!(changed);
    app.notify_dm_history_changed(account);
}

/// Exact copy observations with scripted custody outcomes and default committed replies.
#[derive(Clone, Default)]
struct Mailbox {
    copies: Arc<Mutex<Vec<(Instant, SubmittedCopy)>>>,
    outcomes: Arc<Mutex<VecDeque<SubmitOutcome>>>,
}

impl Mailbox {
    fn answering(outcomes: impl IntoIterator<Item = SubmitOutcome>) -> Self {
        let mailbox = Self::default();
        mailbox.outcomes.lock().unwrap().extend(outcomes);
        mailbox
    }

    fn hook(&self) -> SubmitHook {
        let mailbox = self.clone();
        Arc::new(move |copy| {
            mailbox.copies.lock().unwrap().push((Instant::now(), copy));
            let outcome = mailbox
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(SubmitOutcome::Committed);
            Box::pin(async move { outcome })
        })
    }

    fn count(&self) -> usize {
        self.copies.lock().unwrap().len()
    }

    fn copies(&self) -> Vec<SubmittedCopy> {
        self.copies
            .lock()
            .unwrap()
            .iter()
            .map(|(_, copy)| copy.clone())
            .collect()
    }

    fn times(&self) -> Vec<Instant> {
        self.copies
            .lock()
            .unwrap()
            .iter()
            .map(|(at, _)| *at)
            .collect()
    }

    /// Lets (paused) time run until `count` copies arrived.
    async fn wait_for(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(900), async {
            while self.count() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the worker submitted in time");
    }
}

struct Worker {
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

impl Worker {
    fn start(
        app: &Arc<HubApp>,
        endpoint: &IrohEndpoint,
        device: &Arc<DeviceKeyBundle>,
        clock: CarrierClock,
        hook: SubmitHook,
    ) -> Self {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(std::env::var("CARRIER_TEST_LOG").unwrap_or_else(|_| "error".into()))
            .with_test_writer()
            .try_init();
        configure_for_test(app, CarrierTestConfig { clock, hook });
        let cancel = CancellationToken::new();
        let join = super::carrier::spawn(
            Arc::clone(app),
            endpoint.clone(),
            app.store().local_identity().unwrap().unwrap(),
            Arc::clone(device),
            cancel.clone(),
        );
        Self { cancel, join }
    }

    async fn stop(self) {
        self.cancel.cancel();
        self.join.await.unwrap();
    }
}

/// `app`'s device serving DM history on `endpoint`.
fn serve(
    app: &Arc<HubApp>,
    endpoint: IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
) -> iroh::protocol::Router {
    HubRouterBuilder::new(endpoint)
        .accept_handler(
            HubProtocol::DmHistory,
            DmHistoryHandler::new(
                Arc::clone(app),
                app.store().local_identity().unwrap().unwrap(),
                Arc::clone(device),
                DmHistorySessionConfig::production(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap()
}

/// One live DM history session from `app` to the sibling `peer` served by `router`.
async fn sync(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    device: &Arc<DeviceKeyBundle>,
    peer: (DeviceId, u32),
    router: &iroh::protocol::Router,
    config: DmHistorySessionConfig,
) -> Result<DmHistorySyncReport, DmHistoryError> {
    sync_dm_history_peer(
        app,
        endpoint,
        app.store().local_identity().unwrap().unwrap(),
        Arc::clone(device),
        peer.0,
        peer.1,
        router.endpoint().addr(),
        config,
    )
    .await
}

fn slots(copy: &SubmittedCopy) -> Vec<(DeviceId, u32)> {
    let mut slots = copy
        .envelope
        .recipient_key_slots
        .as_slice()
        .iter()
        .map(|slot| (slot.target_device, slot.target_device_generation))
        .collect::<Vec<_>>();
    slots.sort();
    slots
}

/// The copy `device` opens from `copy`.
fn open(
    copy: &SubmittedCopy,
    device: &DeviceKeyBundle,
    manifest: &DeviceManifest,
) -> DmSiblingCopy {
    let plaintext = decrypt_packet(device, manifest, manifest, &copy.envelope).unwrap();
    let opened: DmSiblingCopy = decode_canonical_body(&plaintext).unwrap();
    opened.validate_shape().unwrap();
    opened
}

/// The entry a live page serves for the log row at `seq` of `app`'s log.
fn live_entry(
    app: &HubApp,
    device: &DeviceKeyBundle,
    account: AccountId,
    seq: u64,
) -> hub_core::dm_history::DmHistoryEntry {
    let page = app
        .store()
        .message_archive()
        .history_page(account, seq - 1, 1, DM_HISTORY_PAGE_BODY_BYTES)
        .unwrap();
    assert_eq!(page.entries[0].history_seq(), seq);
    app.message_history()
        .history_entry(device, &page.entries[0])
        .unwrap()
}

/// A sibling that took the change over live sync within the grace is never sent a mailbox copy:
/// the session proved it holds the row, so after the grace the intent is dropped unsubmitted.
#[tokio::test]
async fn sibling_that_confirmed_live_within_the_grace_gets_no_mailbox_copy() {
    let account = Account::new(2);
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let author = account.install(0, dirs[0].path());
    let sibling = account.install(1, dirs[1].path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    let router = serve(
        &sibling,
        bind(IrohSecretKey::from_bytes(&endpoint_secret(1))).await,
        &account.devices[1],
    );
    install_own_route(&author, &endpoint, &account.devices[0]);
    // Read markers carry to the sibling; a local clear does not.
    let seq = incoming(&author, &account.devices[0], account.id(), PEER, 11);
    author
        .message_history()
        .mark_read_through(account.id(), PEER, seq)
        .unwrap();
    let other = AccountId::from_bytes([98; 32]);
    incoming(&author, &account.devices[0], account.id(), other, 12);
    author
        .message_history()
        .clear_conversation(account.id(), other)
        .unwrap();
    let written = intents(&author, account.id());
    assert_eq!(
        written
            .iter()
            .map(|intent| intent.subject.kind())
            .collect::<Vec<_>>(),
        vec![DmHistoryEntryKind::READ]
    );

    let report = sync(
        &author,
        &endpoint,
        &account.devices[0],
        account.key(1),
        &router,
        DmHistorySessionConfig::production(),
    )
    .await
    .unwrap();
    assert!(report.converged);
    router.shutdown().await.unwrap();

    tokio::time::pause();
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        test_clock(),
        mailbox.hook(),
    );
    tokio::time::sleep(GRACE * 6).await;
    assert_eq!(mailbox.count(), 0, "a confirmed sibling gets no copy");
    assert!(intents(&author, account.id()).is_empty());
    worker.stop().await;
    assert_eq!(mailbox.count(), 0);
}

/// A sibling that did not take the change live gets one copy after the grace: an own-addressed
/// GENERIC packet of the sibling-copy type, slotted to it alone (not the author, not a sibling
/// that confirmed), carrying the row exactly as a live page serves it, under the intent's
/// delivery id and revision. The mailbox's acceptance settles the intent.
#[tokio::test]
async fn unconfirmed_sibling_gets_one_copy_after_the_grace_slotted_to_it_alone() {
    let account = Account::new(3);
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let author = account.install(0, dirs[0].path());
    let confirmed = account.install(1, dirs[1].path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    let router = serve(
        &confirmed,
        bind(IrohSecretKey::from_bytes(&endpoint_secret(1))).await,
        &account.devices[1],
    );
    install_own_route(&author, &endpoint, &account.devices[0]);
    let seq = incoming(&author, &account.devices[0], account.id(), PEER, 21);
    author
        .message_history()
        .mark_read_through(account.id(), PEER, seq)
        .unwrap();
    let [intent] = intents(&author, account.id())[..] else {
        panic!("one read intent");
    };
    let expected = live_entry(
        &author,
        &account.devices[0],
        account.id(),
        intent.history_seq,
    );
    assert!(
        sync(
            &author,
            &endpoint,
            &account.devices[0],
            account.key(1),
            &router,
            DmHistorySessionConfig::production(),
        )
        .await
        .unwrap()
        .converged
    );
    router.shutdown().await.unwrap();

    tokio::time::pause();
    let clock = CarrierClock::Tokio {
        wall_ms: intent.created_at_ms,
        at: Instant::now(),
    };
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    tokio::time::sleep(GRACE - Duration::from_millis(100)).await;
    assert_eq!(mailbox.count(), 0, "nothing goes out within the grace");
    tokio::time::sleep(Duration::from_millis(200)).await;
    mailbox.wait_for(1).await;
    assert_eq!(mailbox.count(), 1);
    let copy = mailbox.copies().remove(0);
    let current = manifest(&author, account.id());
    let envelope = &copy.envelope;
    assert_eq!(envelope.from_account, account.id());
    assert_eq!(envelope.to_account, account.id());
    assert_eq!(envelope.from_device, account.devices[0].device_id());
    assert_eq!(envelope.sender_manifest_id, current.manifest_id);
    assert_eq!(envelope.recipient_manifest_id, current.manifest_id);
    assert_eq!(envelope.kind, PacketKind::GENERIC);
    assert_eq!(envelope.content_type.as_str(), DM_SIBLING_COPY_CONTENT_TYPE);
    assert_eq!(envelope.schema_version, 1);
    assert_eq!(envelope.payload_class, PayloadClass::INLINE);
    assert_eq!(envelope.expires_at_ms, None);
    assert_eq!(envelope.delivery_id, intent.delivery_id);
    assert_eq!(envelope.delivery_revision, intent.revision);
    assert_eq!(envelope.packet_seq, u64::from(intent.revision));
    assert_eq!(slots(&copy), vec![account.key(1), account.key(2)]);
    assert_eq!(
        copy.store,
        hub_store::mailbox::test_support::Fixture::stores()[0]
    );
    assert!(copy.header.grant_id.is_zero());
    assert_eq!(
        copy.header.wake,
        hub_core::mailbox::copy::Wake::NONE,
        "own history never wakes a sibling"
    );
    let now_ms = clock.now_ms(&author).unwrap();
    assert!(copy.header.not_after > now_ms);
    assert!(
        copy.header.not_after
            <= now_ms + hub_core::mailbox::provisioning::MAX_RETENTION_MS
                - hub_core::limits::ALLOWED_CLOCK_SKEW_MS
    );
    let opened = open(&copy, &account.devices[2], &current);
    assert_eq!(opened.version, WireVersion::new());
    assert_eq!(opened.entry, expected);
    assert!(matches!(
        opened.entry.decode().unwrap(),
        DecodedDmHistoryEntry::Read(read) if read.through_created_at_ms == 1_021
    ));
    assert!(
        decrypt_packet(&account.devices[1], &current, &current, envelope).is_ok(),
        "the exact staged snapshot keeps every non-author slot even after live confirmation"
    );
    assert!(
        intents(&author, account.id()).is_empty(),
        "accepted settles"
    );
    tokio::time::sleep(PACE_WINDOW).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 1, "the primary copy");
}

/// On a one-device account no local change notes an intent, and the worker submits nothing; an
/// intent written while a sibling existed is dropped unsubmitted once none does.
#[tokio::test]
async fn single_device_account_writes_and_submits_nothing() {
    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let device = fixture.local.device(0);
    let send = |content_type: &str, body: &[u8], at_ms: u64, seed: u8| {
        fixture
            .app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&device),
                fixture.app.current_manifest_authority(account).unwrap(),
                peer,
                ContentType::new(content_type.to_owned()).unwrap(),
                body,
                at_ms,
                &mut Entropy(seed),
            )
            .unwrap()
            .envelope
            .delivery_id
    };
    // With the sibling still active, a sent DM notes its intent.
    send(
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "two devices",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        3_000,
        1,
    );
    let carried = own_sends(&fixture.app, account);
    assert_eq!(carried.len(), 1);
    assert_eq!(
        carried[0].kind,
        hub_core::mailbox::copy::InnerKind::OWN_HISTORY
    );

    let revoked = fixture
        .local
        .root
        .revoke_device(
            fixture.local.device(1).device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(heads(&fixture.app, account)).unwrap(),
            2,
        )
        .unwrap();
    govern(&fixture.app, account, &revoked);
    assert_eq!(
        manifest(&fixture.app, account)
            .id_body
            .active_devices
            .as_slice()
            .len(),
        1
    );

    let second = send(
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "one device",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        3_100,
        2,
    );
    let edit = encode_canonical_body(&DirectMessageEdit {
        version: WireVersion::new(),
        target: second,
        text: DirectMessageText::new("edited".to_owned()).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    send(DIRECT_MESSAGE_EDIT_CONTENT_TYPE, &edit, 3_200, 3);
    let reaction = encode_canonical_body(&DirectMessageReaction {
        version: WireVersion::new(),
        target: second,
        emojis: vec![ChannelReactionEmoji::new("\u{1f44d}".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 1,
        ext: Default::default(),
    })
    .unwrap();
    send(DIRECT_MESSAGE_REACTION_CONTENT_TYPE, &reaction, 3_300, 4);
    let delete = encode_canonical_body(&DirectMessageDelete {
        version: WireVersion::new(),
        target: second,
        ext: Default::default(),
    })
    .unwrap();
    send(DIRECT_MESSAGE_DELETE_CONTENT_TYPE, &delete, 3_400, 5);
    let seq = incoming(&fixture.app, &device, account, peer, 31);
    fixture
        .app
        .message_history()
        .mark_read_through(account, peer, seq)
        .unwrap();
    let other = AccountId::from_bytes([98; 32]);
    incoming(&fixture.app, &device, account, other, 32);
    fixture
        .app
        .message_history()
        .clear_conversation(account, other)
        .unwrap();
    assert!(
        own_sends(&fixture.app, account) == carried,
        "no new own copies after device removal"
    );

    let endpoint = bind(fixture.local.endpoint_secrets[0].clone()).await;
    install_own_route(&fixture.app, &endpoint, &device);
    tokio::time::pause();
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &fixture.app,
        &endpoint,
        &device,
        test_clock(),
        mailbox.hook(),
    );
    tokio::time::sleep(PACE_WINDOW).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 0);
    assert!(
        intents(&fixture.app, account).is_empty(),
        "no sibling: dropped"
    );
}

/// Copies are slotted to the active devices of the current own manifest: a revoked sibling and a
/// device still pending activation never, one paired after the change was written does.
#[tokio::test]
async fn revoked_sibling_is_never_slotted_and_a_newly_paired_one_is() {
    let account = Account::new(3);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    let seq = incoming(&author, &account.devices[0], account.id(), PEER, 41);
    read(&author, account.id(), PEER, seq, wall_now_ms());

    let revoked = account
        .root
        .revoke_device(
            account.devices[2].device_id(),
            1,
            0,
            None,
            GovernanceRefs::new(heads(&author, account.id())).unwrap(),
            1,
        )
        .unwrap();
    govern(&author, account.id(), &revoked);
    let paired = device(200);
    let authorization = account
        .root
        .authorize_device(
            &paired,
            endpoint_id(7),
            GovernanceRefs::new(heads(&author, account.id())).unwrap(),
            2,
        )
        .unwrap();
    govern(&author, account.id(), &authorization);
    let pending = device(220);
    let pending_authorization = account
        .root
        .authorize_pending_device(
            &pending,
            endpoint_id(8),
            GovernanceRefs::new(heads(&author, account.id())).unwrap(),
            3,
        )
        .unwrap();
    govern(&author, account.id(), &pending_authorization);
    // The own card follows the current manifest, as the network runtime keeps it.
    install_own_route(&author, &endpoint, &account.devices[0]);
    let current = manifest(&author, account.id());
    let mut active = current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .map(|entry| (entry.device_id, entry.device_generation))
        .collect::<Vec<_>>();
    active.sort();
    let mut expected_active = vec![account.key(0), account.key(1), (paired.device_id(), 1)];
    expected_active.sort();
    assert_eq!(
        active, expected_active,
        "revoked and pending are not active"
    );

    tokio::time::pause();
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        test_clock(),
        mailbox.hook(),
    );
    mailbox.wait_for(1).await;
    worker.stop().await;
    let copies = mailbox.copies();
    assert_eq!(copies.len(), 1);
    let mut expected = vec![account.key(1), (paired.device_id(), 1)];
    expected.sort();
    assert_eq!(slots(&copies[0]), expected);
    assert!(matches!(
        open(&copies[0], &paired, &current).entry.decode().unwrap(),
        DecodedDmHistoryEntry::Read(_)
    ));
}

/// A copy the mailbox does not take stays owed: no own route, `RETRY_LATER` or a transport error
/// retain their exact copy with the current 30-second retry; newly installed control wakes deferred source work, an unchanged route
/// does not; `ACCEPTED` settles the intent and nothing more goes out.
#[tokio::test]
async fn retry_later_backs_off_and_accept_settles_the_intent() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    tokio::time::pause();
    let clock = test_clock();
    let seq = incoming(&author, &account.devices[0], account.id(), PEER, 51);
    read(
        &author,
        account.id(),
        PEER,
        seq,
        clock.now_ms(&author).unwrap(),
    );
    let mailbox = Mailbox::answering([
        SubmitOutcome::RetryLater,
        SubmitOutcome::RetryLater,
        SubmitOutcome::Uncertain,
        SubmitOutcome::Committed,
    ]);
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    // No own route yet: the worker backs off without a submit.
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(mailbox.count(), 0);
    assert_eq!(intents(&author, account.id()).len(), 1);

    install_own_route(&author, &endpoint, &account.devices[0]);
    let routed = Instant::now();
    author
        .publish_state_invalidation(account.id(), [StateInvalidationScope::NetworkRoutes])
        .unwrap();
    mailbox.wait_for(3).await;
    let times = mailbox.times();
    assert!(
        times[0] - routed < Duration::from_millis(50),
        "a new route ends the backoff"
    );
    let first = times[1] - times[0];
    let second = times[2] - times[1];
    assert!(
        (Duration::from_millis(30_000)..=Duration::from_millis(30_100)).contains(&first),
        "{first:?}"
    );
    assert!(
        (Duration::from_millis(30_000)..=Duration::from_millis(30_100)).contains(&second),
        "{second:?}"
    );
    assert!(
        own_sends(&author, account.id())
            .iter()
            .any(|row| row.soft_pending != 0),
        "custody remains owed after a lost reply"
    );
    // The same route again does not end the backoff the transport error began.
    author
        .publish_state_invalidation(account.id(), [StateInvalidationScope::NetworkRoutes])
        .unwrap();
    mailbox.wait_for(4).await;
    let later = mailbox.times();
    let third = later[3] - times[2];
    assert!(
        (Duration::from_millis(30_000)..=Duration::from_millis(30_100)).contains(&third),
        "{third:?}"
    );
    assert!(
        intents(&author, account.id()).is_empty(),
        "accepted settles"
    );
    tokio::time::sleep(Duration::from_secs(600)).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 4);
    let copies = mailbox.copies();
    assert!(copies.iter().all(
        |copy| copy.envelope.delivery_id == copies[0].envelope.delivery_id
            && copy.envelope.delivery_revision == copies[0].envelope.delivery_revision
    ));
}

/// The mailbox accepting an older revision never settles the newer local event for the same
/// subject written meanwhile: that one is carried after its own grace.
#[tokio::test]
async fn a_newer_local_event_during_submission_is_not_settled_away() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    tokio::time::pause();
    let clock = test_clock();
    let first = incoming(&author, &account.devices[0], account.id(), PEER, 61);
    let second = incoming(&author, &account.devices[0], account.id(), PEER, 62);
    read(
        &author,
        account.id(),
        PEER,
        first,
        clock.now_ms(&author).unwrap(),
    );
    let [older] = intents(&author, account.id())[..] else {
        panic!("one read intent");
    };

    let mailbox = Mailbox::default();
    let (entered, entered_waiter) = oneshot::channel();
    let entered = Arc::new(Mutex::new(Some(entered)));
    let release = Arc::new(tokio::sync::Notify::new());
    let hook: SubmitHook = {
        let mailbox = mailbox.clone();
        let release = Arc::clone(&release);
        Arc::new(move |copy| {
            mailbox.copies.lock().unwrap().push((Instant::now(), copy));
            let first = entered.lock().unwrap().take();
            let release = Arc::clone(&release);
            Box::pin(async move {
                if let Some(entered) = first {
                    entered.send(()).unwrap();
                    release.notified().await;
                }
                SubmitOutcome::Committed
            })
        })
    };
    let worker = Worker::start(&author, &endpoint, &account.devices[0], clock, hook);
    tokio::time::timeout(GRACE * 2, entered_waiter)
        .await
        .expect("the first copy went out after the grace")
        .unwrap();
    read(
        &author,
        account.id(),
        PEER,
        second,
        clock.now_ms(&author).unwrap(),
    );
    let [newer] = intents(&author, account.id())[..] else {
        panic!("one read intent");
    };
    assert_eq!(newer.subject, older.subject);
    assert!(newer.revision > older.revision);
    release.notify_one();
    mailbox.wait_for(2).await;
    let copies = mailbox.copies();
    assert_eq!(
        copies
            .iter()
            .map(|copy| copy.envelope.delivery_revision)
            .collect::<Vec<_>>(),
        vec![older.revision, newer.revision],
        "both exact revisions survive the older commitment"
    );
    assert_eq!(copies[0].envelope.delivery_revision, older.revision);
    let latest = copies
        .iter()
        .filter(|copy| copy.envelope.delivery_revision == newer.revision)
        .collect::<Vec<_>>();
    assert_eq!(latest.len(), 1);
    assert!(
        latest
            .iter()
            .all(|copy| copy.envelope.delivery_id == older.delivery_id)
    );
    let current = manifest(&author, account.id());
    assert!(matches!(
        open(latest[0], &account.devices[1], &current).entry.decode().unwrap(),
        DecodedDmHistoryEntry::Read(read) if read.through_created_at_ms == 1_062
    ));
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(intents(&author, account.id()).is_empty());
    worker.stop().await;
}

/// At most thirty copies go out in any sixty seconds; the rest wait for the window.
#[tokio::test]
async fn submissions_are_paced_to_thirty_per_minute() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    tokio::time::pause();
    let clock = test_clock();
    for index in 0..40_u8 {
        let peer = AccountId::from_bytes([100 + index; 32]);
        let seq = incoming(
            &author,
            &account.devices[0],
            account.id(),
            peer,
            100 + index,
        );
        read(
            &author,
            account.id(),
            peer,
            seq,
            clock.now_ms(&author).unwrap(),
        );
    }
    assert_eq!(intents(&author, account.id()).len(), 40);
    let started = Instant::now();
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    tokio::time::sleep(GRACE + Duration::from_secs(1)).await;
    assert_eq!(
        mailbox.count(),
        PACE_SUBMITS,
        "frozen={}, source={}",
        own_sends(&author, account.id()).len(),
        intents(&author, account.id()).len()
    );
    tokio::time::sleep_until(started + GRACE + PACE_WINDOW - Duration::from_millis(100)).await;
    assert_eq!(mailbox.count(), PACE_SUBMITS, "the window is still full");
    tokio::time::sleep_until(started + GRACE + PACE_WINDOW + Duration::from_millis(100)).await;
    assert_eq!(mailbox.count(), 40);
    let times = mailbox.times();
    assert!(times[PACE_SUBMITS] - times[0] >= PACE_WINDOW);
    assert!(intents(&author, account.id()).is_empty());
    worker.stop().await;
}

/// An intent committed before a restart, never submitted, survives it and goes out once, a grace
/// after the new worker started, under the same delivery id and revision.
#[tokio::test]
async fn restart_between_commit_and_submit_submits_once_after_the_grace() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    let before = {
        let author = account.install(0, dir.path());
        install_own_route(&author, &endpoint, &account.devices[0]);
        let seq = incoming(&author, &account.devices[0], account.id(), PEER, 71);
        // Written a minute before the crash.
        read(&author, account.id(), PEER, seq, wall_now_ms() - 60_000);
        let [intent] = intents(&author, account.id())[..] else {
            panic!("one read intent");
        };
        intent
    };
    let author = Arc::new(HubApp::open(Some(dir.path())).unwrap());
    refresh(&author, account.id());
    assert_eq!(intents(&author, account.id()), vec![before]);

    tokio::time::pause();
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        CarrierClock::Tokio {
            wall_ms: before.created_at_ms,
            at: Instant::now(),
        },
        mailbox.hook(),
    );
    tokio::time::sleep(GRACE - Duration::from_millis(100)).await;
    assert_eq!(mailbox.count(), 0, "the original grace is still pending");
    tokio::time::sleep(Duration::from_millis(200)).await;
    mailbox.wait_for(1).await;
    assert_eq!(mailbox.count(), 1);
    tokio::time::sleep(PACE_WINDOW).await;
    worker.stop().await;
    let copies = mailbox.copies();
    assert_eq!(copies.len(), 1, "the primary copy");
    assert_eq!(copies[0].envelope.delivery_id, before.delivery_id);
    assert_eq!(copies[0].envelope.delivery_revision, before.revision);
    assert!(intents(&author, account.id()).is_empty());
}

/// Stopping the DM history runtime flushes due work a sibling still lacks and drops work
/// already held. Young intents retain their five-second grace; a silent mailbox cannot hold the
/// stop past three seconds.
#[tokio::test]
async fn graceful_shutdown_flushes_pending_intents_within_three_seconds() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    let identity = author.store().local_identity().unwrap().unwrap();
    let written_ms = wall_now_ms().saturating_sub(CARRIER_GRACE_MS + 1_000);
    for (index, marker) in [81_u8, 82, 83].into_iter().enumerate() {
        let peer = AccountId::from_bytes([marker; 32]);
        let seq = incoming(&author, &account.devices[0], account.id(), peer, marker);
        read(&author, account.id(), peer, seq, written_ms + index as u64);
    }
    let written = intents(&author, account.id());
    assert_eq!(written.len(), 3);
    // The sibling holds the oldest one.
    let (log_id, _) = author.store().message_archive().history_log().unwrap();
    author
        .dm_sibling_confirmations
        .record(log_id, account.key(1), written[0].history_seq);

    let mailbox = Mailbox::default();
    configure_for_test(
        &author,
        CarrierTestConfig {
            clock: CarrierClock::System,
            hook: mailbox.hook(),
        },
    );
    let runtime = DmHistoryRuntime::spawn(
        Arc::clone(&author),
        endpoint.clone(),
        identity,
        Arc::clone(&account.devices[0]),
        DmHistorySessionConfig::production(),
    );
    let stopping = std::time::Instant::now();
    runtime.shutdown().await.unwrap();
    assert!(stopping.elapsed() < SHUTDOWN_FLUSH);
    let copies = mailbox.copies();
    assert_eq!(
        copies
            .iter()
            .map(|copy| copy.envelope.delivery_id)
            .collect::<Vec<_>>(),
        vec![written[1].delivery_id, written[2].delivery_id],
        "the primary copy for each due unconfirmed source"
    );
    assert!(intents(&author, account.id()).is_empty());

    // A mailbox that never answers.
    let peer = AccountId::from_bytes([84; 32]);
    let seq = incoming(&author, &account.devices[0], account.id(), peer, 84);
    read(
        &author,
        account.id(),
        peer,
        seq,
        wall_now_ms().saturating_sub(CARRIER_GRACE_MS + 1_000),
    );
    let entered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hook: SubmitHook = {
        let entered = Arc::clone(&entered);
        Arc::new(move |_| {
            entered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(std::future::pending::<SubmitOutcome>())
        })
    };
    // Cancel before the background turn so the stalled attempt belongs to the shutdown flush.
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        CarrierClock::System,
        hook,
    );
    let stopping = std::time::Instant::now();
    worker.stop().await;
    let elapsed = stopping.elapsed();
    assert_eq!(entered.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        elapsed >= SHUTDOWN_FLUSH - Duration::from_millis(100),
        "{elapsed:?}"
    );
    assert!(
        elapsed < SHUTDOWN_FLUSH + Duration::from_secs(2),
        "{elapsed:?}"
    );
    assert!(
        own_sends(&author, account.id())
            .iter()
            .any(|row| row.soft_pending != 0),
        "the exact frozen copy is still owed"
    );
}

/// The session writes the confirmation map: each Want names the sibling's durable cursor in this
/// device's log, and a converged session proves it holds everything through this side's head.
#[tokio::test]
async fn session_records_want_cursors_and_converged_heads_as_confirmations() {
    let account = Account::new(2);
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let author = account.install(0, dirs[0].path());
    let sibling = account.install(1, dirs[1].path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    let router = serve(
        &sibling,
        bind(IrohSecretKey::from_bytes(&endpoint_secret(1))).await,
        &account.devices[1],
    );
    for marker in 1..=70_u8 {
        incoming(&author, &account.devices[0], account.id(), PEER, marker);
    }
    incoming(&sibling, &account.devices[1], account.id(), PEER, 150);
    let (author_log, author_head) = author.store().message_archive().history_log().unwrap();
    let (sibling_log, _) = sibling.store().message_archive().history_log().unwrap();
    assert_eq!(author_head, 70);
    let held = |app: &HubApp, log, index| {
        app.dm_sibling_confirmations
            .confirmed(log, account.key(index))
    };
    assert_eq!(held(&author, author_log, 1), 0);

    // The author serves one page, then its budget ends the session: the sibling's next Want
    // names the cursor it made durable, and nothing converged.
    let one_page = DmHistorySessionConfig {
        max_pages: 1,
        ..DmHistorySessionConfig::production()
    };
    assert!(matches!(
        sync(
            &author,
            &endpoint,
            &account.devices[0],
            account.key(1),
            &router,
            one_page
        )
        .await,
        Err(DmHistoryError::BudgetExhausted(_))
    ));
    sibling.dm_history_sessions.wait_idle().await;
    assert_eq!(held(&author, author_log, 1), 64);
    assert_eq!(
        sibling
            .store()
            .message_archive()
            .history_cursor(account.id(), account.devices[0].device_id(), 1, author_log)
            .unwrap(),
        64
    );

    // A converged session: each side holds the other's log through its Hello head.
    let report = sync(
        &author,
        &endpoint,
        &account.devices[0],
        account.key(1),
        &router,
        DmHistorySessionConfig::production(),
    )
    .await
    .unwrap();
    assert!(report.converged);
    // The sibling records its own side once it read the author's stream end, which can be after
    // the author's session returned.
    sibling.dm_history_sessions.wait_idle().await;
    // The author's head as the session began (session 1 appended the sibling's DM to it), and
    // the sibling's (the author's DMs it copied in session 1): each is the other's durable cursor.
    let author_head = author.store().message_archive().history_log().unwrap().1;
    assert_eq!(held(&author, author_log, 1), author_head);
    assert_eq!(
        sibling
            .store()
            .message_archive()
            .history_cursor(account.id(), account.devices[0].device_id(), 1, author_log)
            .unwrap(),
        author_head
    );
    assert_eq!(held(&sibling, sibling_log, 0), report.head);
    assert_eq!(report.cursor, report.head);
    // Positions name one log: under another, nothing is held; a lower one never lowers it.
    assert_eq!(held(&author, [0xEE; 16], 1), 0);
    author
        .dm_sibling_confirmations
        .record(author_log, account.key(1), 3);
    assert_eq!(held(&author, author_log, 1), author_head);
    router.shutdown().await.unwrap();
}

/// Code review app-sync-dm #7: a copy the mailbox refuses is dropped and the round carries the
/// next intent at once; it never holds the intents behind it.
#[tokio::test]
async fn a_refused_copy_is_dropped_and_the_next_intent_goes_out_in_the_same_round() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    tokio::time::pause();
    let clock = test_clock();
    let other = AccountId::from_bytes([98; 32]);
    let first = incoming(&author, &account.devices[0], account.id(), PEER, 71);
    let second = incoming(&author, &account.devices[0], account.id(), other, 72);
    read(
        &author,
        account.id(),
        PEER,
        first,
        clock.now_ms(&author).unwrap(),
    );
    read(
        &author,
        account.id(),
        other,
        second,
        clock.now_ms(&author).unwrap(),
    );
    assert_eq!(intents(&author, account.id()).len(), 2);
    let mailbox = Mailbox::answering([SubmitOutcome::Refused]);
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    mailbox.wait_for(2).await;
    let times = mailbox.times();
    assert!(
        times[1] - times[0] < Duration::from_millis(50),
        "no backoff"
    );
    let copies = mailbox.copies();
    assert_ne!(
        copies[0].envelope.delivery_id,
        copies[1].envelope.delivery_id
    );
    assert!(intents(&author, account.id()).is_empty());
    tokio::time::sleep(Duration::from_secs(600)).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 2);
}

/// Code review app-sync-dm #7: an intent older than a mailbox copy's lifetime ends unsent.
#[tokio::test]
async fn an_intent_past_the_copy_lifetime_is_dropped_without_a_submit() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    tokio::time::pause();
    let written_ms = wall_now_ms();
    let seq = incoming(&author, &account.devices[0], account.id(), PEER, 81);
    read(&author, account.id(), PEER, seq, written_ms);
    assert_eq!(intents(&author, account.id()).len(), 1);
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        CarrierClock::Tokio {
            wall_ms: written_ms + hub_store::mailbox::send_intent::MAX_UNFROZEN_AGE_MS + 1,
            at: Instant::now(),
        },
        mailbox.hook(),
    );
    tokio::time::sleep(Duration::from_secs(60)).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 0);
    assert!(intents(&author, account.id()).is_empty());
}

#[path = "carrier_tests/fairness.rs"]
mod fairness;

#[tokio::test]
async fn a_future_own_marker_remains_pending_until_the_carrier_clock_catches_up() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    let marker_at = 600_000;
    let archive_seq = match author
        .store()
        .message_archive()
        .admit_copied(
            &account.devices[0],
            account.id(),
            CopiedArchiveMessage {
                sibling_device_id: account.devices[0].device_id(),
                sibling_device_generation: 1,
                peer_account_id: PEER,
                direction: LocalMessageDirection::Incoming,
                delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(PEER, [213; 16]),
                packet_id: PacketId::from_bytes([213; 32]),
                created_at_ms: marker_at,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    hub_store::dm_id_fixtures::bound_id_with_salt(PEER, [213; 16]),
                    hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                    &hub_core::direct_message::DirectMessage::encode_text(
                        "future marker",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            marker_at,
            &mut Entropy(213),
        )
        .unwrap()
    {
        MessageArchiveInsertOutcome::Inserted { archive_seq } => archive_seq,
        other => panic!("expected a new message: {other:?}"),
    };
    read(&author, account.id(), PEER, archive_seq, marker_at);
    tokio::time::pause();
    let clock = CarrierClock::Tokio {
        wall_ms: 100_000,
        at: Instant::now(),
    };
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        clock,
        mailbox.hook(),
    );
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    assert_eq!(mailbox.count(), 0);
    assert_eq!(intents(&author, account.id()).len(), 1);
    mailbox.wait_for(1).await;
    assert!(clock.now_ms(&author).unwrap() >= marker_at - hub_core::limits::ALLOWED_CLOCK_SKEW_MS);
    worker.stop().await;
    endpoint.close().await;
}

#[tokio::test]
async fn the_running_carrier_freezes_deadlines_with_the_agreed_message_clock_offset() {
    let account = Account::new(2);
    let dir = tempfile::tempdir().unwrap();
    let author = account.install(0, dir.path());
    let endpoint = bind(IrohSecretKey::from_bytes(&endpoint_secret(0))).await;
    install_own_route(&author, &endpoint, &account.devices[0]);
    let raw = hub_core::time::unix_now_ms_saturating();
    author.message_clock().set_for_test(-600_000, raw);
    let stamp = author.message_clock().now_ms(raw);
    let seq = incoming(&author, &account.devices[0], account.id(), PEER, 214);
    read(&author, account.id(), PEER, seq, stamp);
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &author,
        &endpoint,
        &account.devices[0],
        CarrierClock::System,
        mailbox.hook(),
    );
    mailbox.wait_for(1).await;
    let copy = mailbox.copies().remove(0);
    let retention =
        hub_core::mailbox::provisioning::MAX_RETENTION_MS - hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert!(copy.header.not_after <= raw - 590_000 + retention);
    assert!(copy.header.not_after >= stamp + retention);
    worker.stop().await;
    endpoint.close().await;
}

#[tokio::test]
async fn a_pin_reaches_an_offline_sibling_through_the_own_mailbox_carrier() {
    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let device = fixture.local.device(0);
    let target = hub_store::dm_id_fixtures::bound_id(peer, 41);
    incoming(&fixture.app, &device, account, peer, 41);
    let authority = fixture
        .app
        .current_manifest_authority(account)
        .expect("the local authority");
    assert!(
        fixture
            .app
            .friend_packet_authoring()
            .pin_direct_message(
                &device,
                authority,
                peer,
                target,
                true,
                4_000,
                &mut Entropy(51),
            )
            .unwrap(),
        "the pin was sent"
    );
    let queued = own_sends(&fixture.app, account);
    assert_eq!(queued.len(), 1, "one own-history copy for the pin");
    assert_eq!(
        queued[0].kind,
        hub_core::mailbox::copy::InnerKind::OWN_HISTORY
    );
    assert!(
        fixture
            .app
            .store()
            .message_archive()
            .pin(account, peer, target)
            .unwrap()
            .is_some_and(|pin| pin.pinned)
    );

    // Without a live sibling session the carrier submits the copy to the mailbox.
    let endpoint = bind(fixture.local.endpoint_secrets[0].clone()).await;
    install_own_route(&fixture.app, &endpoint, &device);
    tokio::time::pause();
    let mailbox = Mailbox::default();
    let worker = Worker::start(
        &fixture.app,
        &endpoint,
        &device,
        test_clock(),
        mailbox.hook(),
    );
    mailbox.wait_for(1).await;
    worker.stop().await;
    assert_eq!(mailbox.count(), 1);
    endpoint.close().await;
}

#[path = "carrier_tests/shutdown.rs"]
mod shutdown;

#[test]
fn a_reaction_after_clock_correction_supersedes_the_held_set_by_revision() {
    let fixture = AcceptedFixture::new();
    let account = fixture.local.account_id();
    let peer = fixture.peer.account_id();
    let device = fixture.local.device(0);
    let send = |content_type: &str, body: &[u8], at_ms, seed| {
        fixture
            .app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&device),
                fixture.app.current_manifest_authority(account).unwrap(),
                peer,
                ContentType::new(content_type.to_owned()).unwrap(),
                body,
                at_ms,
                &mut Entropy(seed),
            )
            .unwrap()
            .envelope
    };
    let target = send(
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "clock",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
        3_000,
        80,
    )
    .delivery_id;
    let mut reaction = DirectMessageReaction {
        version: WireVersion::new(),
        target,
        emojis: vec![ChannelReactionEmoji::new("\u{1f44d}".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 1,
        ext: Default::default(),
    };
    let ahead = 20_000 + hub_core::message_clock::FLOOR_AHEAD_MS;
    send(
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        &encode_canonical_body(&reaction).unwrap(),
        ahead,
        81,
    );
    fixture.app.message_clock.set_for_test(1_000, 4_000);
    // The withdrawal is stamped by the corrected clock, far below the held set's time, yet
    // supersedes it: sets order by revision, never by time.
    reaction.emojis = Default::default();
    reaction.revision = 2;
    send(
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        &encode_canonical_body(&reaction).unwrap(),
        4_000,
        82,
    );
    let rows = fixture
        .app
        .store()
        .message_archive()
        .reactions(account, peer, target)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].open(&device).unwrap().emojis.is_empty());
    reaction.emojis = vec![ChannelReactionEmoji::new("\u{1f389}".to_owned()).unwrap()]
        .try_into()
        .unwrap();
    reaction.revision = 3;
    fixture.app.message_clock.set_for_test(1_000, 4_000);
    send(
        DIRECT_MESSAGE_REACTION_CONTENT_TYPE,
        &encode_canonical_body(&reaction).unwrap(),
        4_000,
        83,
    );
    let rows = fixture
        .app
        .store()
        .message_archive()
        .reactions(account, peer, target)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].open(&device).unwrap().emojis.as_slice(),
        [ChannelReactionEmoji::new("\u{1f389}".to_owned()).unwrap()]
    );
}
