use std::{
    future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    friend::FriendDisplayName,
    governance::GovernanceRefs,
    hub_card::HubCardUnsigned,
    ids::{AccountId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    wire::{ContactState, ContentType, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    RootSigningKey, VaultPassword, VaultRecord,
};
use hub_net::{
    EndpointConfig, EndpointMode, FriendControlBody, HubConnection, HubProtocol,
    HubProtocolHandler, HubRouterBuilder, IrohEndpoint, IrohEndpointAddr, IrohSecretKey,
};
use hub_store::{InitialIdentity, OutboxDelivery, OutboxState};
use hub_viewbase::{ExternalContactEvidenceCatalog, ManifestCatalog, validate_complete_governance};
use iroh::protocol::Router;
use tokio::{sync::oneshot, task::JoinHandle};

use crate::{
    DeliveryRetryError, DeliveryRetryReport, DeliveryRetryTarget, FriendPrivateDecisionError,
    FriendPrivateDecisionWrite, FriendRequestIngress, HubApp, RelationshipDeliveryClosed,
    RelationshipDeliveryKey, StateInvalidationScope,
    scoped_room::test_support::blocked_accounts_for_tests, sync::AccountDocumentDescriptor,
};

const LOCAL_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

pub(crate) struct PatternEntropy(pub(crate) u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

pub(crate) struct AccountFixture {
    pub(crate) root: RootSigningKey,
    pub(crate) devices: Vec<Arc<DeviceKeyBundle>>,
    pub(crate) endpoint_secrets: Vec<IrohSecretKey>,
    governance: Vec<hub_core::governance::RootGovernanceEnvelope>,
    pub(crate) proof: ManifestGovernanceProof,
}

impl AccountFixture {
    fn new(mnemonic: &str, marker: u8, device_count: usize) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let mut devices = Vec::with_capacity(device_count);
        let mut endpoint_secrets = Vec::with_capacity(device_count);
        let mut governance = Vec::with_capacity(device_count);
        let mut parents = GovernanceRefs::new(Vec::new()).unwrap();
        for index in 0..device_count {
            let offset = u8::try_from(index).unwrap();
            let device = Arc::new(
                DeviceKeyBundle::generate(
                    1,
                    &mut PatternEntropy(marker.wrapping_add(offset.wrapping_mul(7))),
                )
                .unwrap(),
            );
            let endpoint_secret =
                IrohSecretKey::from_bytes(&[marker.wrapping_add(20).wrapping_add(offset); 32]);
            let authorization = root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
                    MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                    parents,
                    u64::try_from(index).unwrap(),
                )
                .unwrap();
            parents = GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap();
            governance.push(authorization);
            devices.push(device);
            endpoint_secrets.push(endpoint_secret);
        }
        let complete = validate_complete_governance(root.account_id(), &governance).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut proof_operations = governance.clone();
        proof_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        Self {
            root,
            devices,
            endpoint_secrets,
            governance,
            proof: ManifestGovernanceProof {
                version: WireVersion::new(),
                manifest,
                governance_operations: GovernanceProofOperations::new(proof_operations).unwrap(),
                checkpoint: None,
            },
        }
    }

    pub(crate) fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    pub(crate) fn device(&self, index: usize) -> Arc<DeviceKeyBundle> {
        Arc::clone(&self.devices[index])
    }

    pub(crate) fn endpoint_id(&self, index: usize) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.endpoint_secrets[index].public().as_bytes())
    }

    fn proof_bytes(&self) -> ManifestProofBytes {
        ManifestProofBytes::new(encode_canonical_body(&self.proof).unwrap()).unwrap()
    }

    fn card(&self) -> hub_core::hub_card::HubCard {
        let device = &self.devices[0];
        let entry = self
            .proof
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| entry.device_id == device.device_id())
            .unwrap()
            .clone();
        device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.proof.manifest.manifest_id,
                manifest_generation: self.proof.manifest.id_body.generation,
                inline_manifest_proof: Some(self.proof_bytes()),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    *IrohSecretKey::from_bytes(&[90; 32]).public().as_bytes(),
                ),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: self.proof.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
            })
            .unwrap()
    }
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

fn authored_friend_request(
    sender: &AccountFixture,
    receiver: &AccountFixture,
) -> crate::AuthoredFriendRequest {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    install_initial_account(&app, sender, PEER_MNEMONIC, 81);
    app.friend_authoring()
        .request(
            sender.device(0),
            app.current_manifest_authority(sender.account_id()).unwrap(),
            &sender.card(),
            &receiver.card(),
            FriendDisplayName::new("Peer".to_owned()).unwrap(),
            None,
            1_000,
            &mut PatternEntropy(151),
        )
        .unwrap()
}

pub(crate) struct AcceptedFixture {
    pub(crate) app: Arc<HubApp>,
    pub(crate) local: AccountFixture,
    pub(crate) peer: AccountFixture,
    pub(crate) descriptor: AccountDocumentDescriptor,
    _directory: tempfile::TempDir,
}

impl AcceptedFixture {
    pub(crate) fn new() -> Self {
        let local = AccountFixture::new(LOCAL_MNEMONIC, 101, 2);
        let peer = AccountFixture::new(PEER_MNEMONIC, 81, 1);
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        install_initial_account(&app, &local, LOCAL_MNEMONIC, 101);
        let descriptor = AccountDocumentDescriptor::account_core(local.account_id()).unwrap();
        let requested = authored_friend_request(&peer, &local);
        let request_id = requested.request_id;
        let request_authority =
            finalized_authority(&requested.request.authority, &requested.authority_plan);
        FriendRequestIngress::with_clock(
            Arc::clone(&app),
            local.device(0),
            local.proof_bytes(),
            || 2_000,
        )
        .unwrap()
        .receive_from_mailbox_with_finalized_authority(
            FriendControlBody::Request(requested.request),
            &request_authority,
        )
        .unwrap();
        let authority = app.current_manifest_authority(local.account_id()).unwrap();
        let accepted = app
            .friend_authoring()
            .accept(
                local.device(0),
                authority,
                &local.card(),
                peer.account_id(),
                request_id,
                2_500,
                &mut PatternEntropy(131),
            )
            .unwrap();
        app.deliveries()
            .cancel(accepted.delivery.envelope.delivery_id, 2_501)
            .unwrap();
        Self {
            app,
            local,
            peer,
            descriptor,
            _directory: directory,
        }
    }

    pub(crate) fn enqueue_generic(&self, marker: u8) -> OutboxDelivery {
        let authority = self
            .app
            .current_manifest_authority(self.local.account_id())
            .unwrap();
        self.app
            .friend_packet_authoring()
            .enqueue(
                self.local.device(0),
                authority,
                self.peer.account_id(),
                ContentType::new("application/octet-stream".to_owned()).unwrap(),
                b"relationship lifecycle",
                3_000,
                &mut PatternEntropy(marker),
            )
            .unwrap()
    }

    pub(crate) fn install_second_device_app(&self) -> (tempfile::TempDir, Arc<HubApp>) {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        install_replica_account(&app, &self.local, &self.descriptor);
        (directory, app)
    }

    pub(crate) fn install_second_device_accepted_app(&self) -> (tempfile::TempDir, Arc<HubApp>) {
        let (directory, app) = self.install_second_device_app();
        let requested = authored_friend_request(&self.peer, &self.local);
        let request_id = requested.request_id;
        let request_authority =
            finalized_authority(&requested.request.authority, &requested.authority_plan);
        FriendRequestIngress::with_clock(
            Arc::clone(&app),
            self.local.device(1),
            self.local.proof_bytes(),
            || 2_000,
        )
        .unwrap()
        .receive_from_mailbox_with_finalized_authority(
            FriendControlBody::Request(requested.request),
            &request_authority,
        )
        .unwrap();
        let authority = app
            .current_manifest_authority(self.local.account_id())
            .unwrap();
        let accepted = app
            .friend_authoring()
            .accept(
                self.local.device(1),
                authority,
                &self.local.card(),
                self.peer.account_id(),
                request_id,
                2_500,
                &mut PatternEntropy(181),
            )
            .unwrap();
        app.deliveries()
            .cancel(accepted.delivery.envelope.delivery_id, 2_501)
            .unwrap();
        (directory, app)
    }

    pub(crate) async fn start_stalled_retry(self: &Arc<Self>) -> StalledRetry {
        let (entered, entered_waiter) = oneshot::channel();
        let accepts = Arc::new(AtomicUsize::new(0));
        let peer_endpoint = EndpointConfig::new(
            self.peer.endpoint_secrets[0].clone(),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let router = HubRouterBuilder::new(peer_endpoint)
            .accept_handler(
                HubProtocol::FriendPacket,
                HoldPacket {
                    entered: Mutex::new(Some(entered)),
                    accepts: Arc::clone(&accepts),
                },
            )
            .unwrap()
            .spawn()
            .unwrap();
        let endpoint = EndpointConfig::new(
            self.local.endpoint_secrets[0].clone(),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        let destination = router.endpoint().addr();
        let fixture = Arc::clone(self);
        let task_endpoint = endpoint.clone();
        let task = tokio::spawn(async move {
            fixture
                .app
                .delivery_retry()
                .flush_route(
                    &task_endpoint,
                    DeliveryRetryTarget {
                        destination: &destination,
                        mailbox: None,
                        local_device: fixture.local.devices[0].as_ref(),
                        local_account: fixture.local.account_id(),
                        peer_account: fixture.peer.account_id(),
                    },
                    3_000,
                    10,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), entered_waiter)
            .await
            .expect("retry reached network boundary")
            .unwrap();
        StalledRetry {
            endpoint,
            router,
            task: Some(task),
            accepts,
        }
    }

    pub(crate) fn spawn_retry_to(
        self: &Arc<Self>,
        endpoint: IrohEndpoint,
        destination: IrohEndpointAddr,
        now_ms: u64,
    ) -> JoinHandle<Result<DeliveryRetryReport, DeliveryRetryError>> {
        let fixture = Arc::clone(self);
        tokio::spawn(async move {
            fixture
                .app
                .delivery_retry()
                .flush_route(
                    &endpoint,
                    DeliveryRetryTarget {
                        destination: &destination,
                        mailbox: None,
                        local_device: fixture.local.devices[0].as_ref(),
                        local_account: fixture.local.account_id(),
                        peer_account: fixture.peer.account_id(),
                    },
                    now_ms,
                    10,
                )
                .await
        })
    }
}

#[derive(Debug)]
struct HoldPacket {
    entered: Mutex<Option<oneshot::Sender<()>>>,
    accepts: Arc<AtomicUsize>,
}

impl HubProtocolHandler for HoldPacket {
    async fn accept(&self, _connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        self.accepts.fetch_add(1, Ordering::AcqRel);
        if let Some(entered) = self.entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        future::pending().await
    }
}

pub(crate) struct StalledRetry {
    pub(crate) endpoint: IrohEndpoint,
    pub(crate) router: Router,
    task: Option<JoinHandle<Result<DeliveryRetryReport, DeliveryRetryError>>>,
    pub(crate) accepts: Arc<AtomicUsize>,
}

impl StalledRetry {
    pub(crate) async fn finish_cancelled(&mut self) -> DeliveryRetryReport {
        tokio::time::timeout(
            Duration::from_secs(10),
            self.task.take().expect("retry task available"),
        )
        .await
        .expect("retry stopped after relationship close")
        .unwrap()
        .unwrap()
    }

    pub(crate) async fn shutdown(mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.endpoint.close().await;
        self.router.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn local_block_cancels_real_retry_and_keeps_outbox_pending() {
    let fixture = Arc::new(AcceptedFixture::new());
    let queued = fixture.enqueue_generic(151);
    let before = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    let key = RelationshipDeliveryKey::new(fixture.local.account_id(), fixture.peer.account_id());
    let observer = fixture.app.relationship_delivery().acquire(key).unwrap();
    let (started, started_waiter) = oneshot::channel();
    let classification = tokio::spawn(async move {
        observer
            .run(async move {
                started.send(()).unwrap();
                future::pending::<()>().await;
            })
            .await
    });
    started_waiter.await.unwrap();
    let mut stalled = fixture.start_stalled_retry().await;

    let blocked = fixture
        .app
        .friend_private_decisions()
        .block(&fixture.local.devices[0], fixture.peer.account_id(), 3_500)
        .unwrap();

    assert_eq!(blocked.write, FriendPrivateDecisionWrite::Inserted);
    assert_eq!(
        classification.await.unwrap(),
        Err(RelationshipDeliveryClosed::StartedThenCancelled)
    );
    assert_eq!(
        stalled.finish_cancelled().await,
        DeliveryRetryReport::default()
    );
    let after = fixture
        .app
        .store()
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(after.state, OutboxState::Pending);
    assert_eq!(after.attempt_count, before.attempt_count);
    assert_eq!(after.next_retry_at_ms, before.next_retry_at_ms);
    assert_eq!(stalled.accepts.load(Ordering::Acquire), 1);

    let destination = stalled.router.endpoint().addr();
    let second = fixture
        .app
        .delivery_retry()
        .flush_route(
            &stalled.endpoint,
            DeliveryRetryTarget {
                destination: &destination,
                mailbox: None,
                local_device: fixture.local.devices[0].as_ref(),
                local_account: fixture.local.account_id(),
                peer_account: fixture.peer.account_id(),
            },
            3_500,
            10,
        )
        .await
        .unwrap();
    assert_eq!(second, DeliveryRetryReport::default());
    assert_eq!(stalled.accepts.load(Ordering::Acquire), 1);
    stalled.endpoint.close().await;
    stalled.router.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_block_publication_releases_intent_for_fresh_real_retry() {
    let fixture = Arc::new(AcceptedFixture::new());
    fixture.enqueue_generic(152);
    let key = RelationshipDeliveryKey::new(fixture.local.account_id(), fixture.peer.account_id());
    let old = fixture.app.relationship_delivery().acquire(key).unwrap();
    let owner = fixture
        .app
        .document_owners
        .owner(fixture.local.account_id(), fixture.descriptor.document_id)
        .unwrap();
    let poison_target = Arc::clone(&owner);
    let _ = std::thread::spawn(move || {
        let _guard = poison_target.lock().unwrap();
        panic!("poison account-core owner");
    })
    .join();

    assert!(
        fixture
            .app
            .friend_private_decisions()
            .block(&fixture.local.devices[0], fixture.peer.account_id(), 3_500)
            .is_err()
    );
    assert!(old.is_cancelled());

    let stalled = fixture.start_stalled_retry().await;
    assert_eq!(stalled.accepts.load(Ordering::Acquire), 1);
    stalled.shutdown().await;
}

/// The local account's contact of `peer` in `app`'s current account view,
/// `None` when it has none.
fn contact_state(app: &HubApp, local: AccountId, peer: AccountId) -> Option<ContactState> {
    app.current_account_view(local)
        .unwrap()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .map(|contact| contact.state)
}

/// Plan slice S40b: unblocking a blocked friend restores no friendship --
/// the peer has no contact left, as on Discord -- lifts the block from the
/// blocks every Space surface reads, and announces it with the account's
/// `AccountProjection` invalidation, which the Space session runtime and the
/// voice links follow.
#[tokio::test]
async fn unblock_lifts_the_block_without_restoring_the_friendship() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    assert_eq!(
        contact_state(app, local, peer),
        Some(ContactState::ACCEPTED)
    );
    assert!(blocked_accounts_for_tests(app).is_empty());

    let blocked = app
        .friend_private_decisions()
        .block(&fixture.local.devices[0], peer, 3_500)
        .unwrap();
    assert_eq!(contact_state(app, local, peer), Some(ContactState::BLOCKED));
    assert!(blocked_accounts_for_tests(app).contains(&peer));

    let mut invalidations = app.subscribe_state_invalidations();
    let unblocked = app
        .friend_private_decisions()
        .unblock(&fixture.local.devices[0], peer, 3_600)
        .unwrap();
    assert_eq!(unblocked.peer_account, peer);
    assert_eq!(unblocked.blocked_operation_id, blocked.operation_id);
    assert_eq!(contact_state(app, local, peer), None);
    assert!(!blocked_accounts_for_tests(app).contains(&peer));
    let mut announced = false;
    while let Ok(invalidation) = invalidations.try_recv() {
        announced |= invalidation.account_id == local
            && invalidation
                .scopes
                .as_slice()
                .contains(&StateInvalidationScope::AccountProjection);
    }
    assert!(
        announced,
        "the unblock was not announced to the Space surfaces"
    );
}

/// Plan slice S40b: once unblocked, the two may become friends again -- a
/// new request goes out and shows pending.
#[tokio::test]
async fn an_unblocked_person_can_be_sent_a_friend_request_again() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let app = &fixture.app;
    let decisions = app.friend_private_decisions();
    let device = &fixture.local.devices[0];
    decisions.block(device, peer, 3_500).unwrap();
    decisions.unblock(device, peer, 3_600).unwrap();

    let requested = app
        .friend_authoring()
        .request(
            fixture.local.device(0),
            app.current_manifest_authority(local).unwrap(),
            &fixture.local.card(),
            &fixture.peer.card(),
            FriendDisplayName::new("Local".to_owned()).unwrap(),
            None,
            3_700,
            &mut PatternEntropy(171),
        )
        .unwrap();
    assert_eq!(contact_state(app, local, peer), Some(ContactState::PENDING));
    let checkpoint = app.current_account_view(local).unwrap();
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .find(|contact| contact.peer_account == peer)
        .unwrap();
    assert_eq!(contact.request_id, Some(requested.request_id));
}

/// Plan slice S40b: unblocking a contact that is not blocked -- a friend, or
/// one already unblocked -- is refused with a typed error, and writes
/// nothing.
#[tokio::test]
async fn unblock_of_a_contact_that_is_not_blocked_is_refused() {
    let fixture = AcceptedFixture::new();
    let (local, peer) = (fixture.local.account_id(), fixture.peer.account_id());
    let decisions = fixture.app.friend_private_decisions();
    let device = &fixture.local.devices[0];
    assert!(matches!(
        decisions.unblock(device, peer, 3_400),
        Err(FriendPrivateDecisionError::NotBlocked)
    ));
    assert_eq!(
        contact_state(&fixture.app, local, peer),
        Some(ContactState::ACCEPTED)
    );

    decisions.block(device, peer, 3_500).unwrap();
    decisions.unblock(device, peer, 3_600).unwrap();
    assert!(matches!(
        decisions.unblock(device, peer, 3_700),
        Err(FriendPrivateDecisionError::NotBlocked)
    ));
}

fn install_initial_account(
    app: &HubApp,
    account: &AccountFixture,
    mnemonic_words: &str,
    marker: u8,
) {
    let mnemonic = AccountMnemonic::import(mnemonic_words).unwrap();
    let password = VaultPassword::new("relationship-lifecycle-test");
    let mut entropy = PatternEntropy(marker.wrapping_add(80));
    let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
    let endpoint_secret = IrohEndpointSecret::from_bytes([marker.wrapping_add(20); 32]);
    let device_vault = VaultRecord::seal_device_password(
        account.account_id(),
        &account.devices[0],
        &endpoint_secret,
        &password,
        &mut entropy,
    )
    .unwrap();
    app.store()
        .install_initial_identity(
            &InitialIdentity::new(root_vault, device_vault, account.governance[0].clone()).unwrap(),
        )
        .unwrap();
    let first = account.governance[0].unsigned.governance_op_id;
    for authorization in account.governance.iter().skip(1) {
        app.store()
            .governance()
            .append(authorization, &[first])
            .unwrap();
    }
    install_manifest(app, account);
    let descriptor = AccountDocumentDescriptor::account_core(account.account_id()).unwrap();
    app.rebuild_account(
        account.account_id(),
        std::slice::from_ref(&descriptor.body),
        &ExternalContactEvidenceCatalog::empty(),
    )
    .unwrap();
    app.rebuild_account_view(account.account_id()).unwrap();
}

fn install_replica_account(
    app: &HubApp,
    account: &AccountFixture,
    descriptor: &AccountDocumentDescriptor,
) {
    let mut frontier = Vec::new();
    for authorization in &account.governance {
        frontier = app
            .store()
            .governance()
            .append(authorization, &frontier)
            .unwrap();
    }
    install_manifest(app, account);
    app.rebuild_account(
        account.account_id(),
        std::slice::from_ref(&descriptor.body),
        &ExternalContactEvidenceCatalog::empty(),
    )
    .unwrap();
    app.rebuild_account_view(account.account_id()).unwrap();
}

fn install_manifest(app: &HubApp, account: &AccountFixture) {
    let mut catalog = ManifestCatalog::new();
    catalog
        .validate_and_insert(
            &account.proof.manifest,
            account.proof.governance_operations.as_slice(),
        )
        .unwrap();
    app.persist_validated_manifest(&catalog, account.proof.manifest.manifest_id)
        .unwrap();
}
