//! Every device of an account gets the DM files it sent (owner decision of
//! 2026-10-05): over real `LocalOnly` endpoints, the sender account S has two
//! devices, A (which sends) and B, and the peer account R one. R downloads
//! both files from A; B then fetches the first from its sibling A, and once A
//! is offline, the second from R, whose received copy serves the sender's
//! own account.

use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, MailboxInboxId, PacketId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectAddresses, DirectRouteAddress, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes, RelayUrls,
    },
    wire::{ContentType, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, LocalMessageDirection, OsEntropy,
    VaultPassword, VaultRecord,
};
use hub_net::{EndpointConfig, EndpointMode, FilesystemBlobStore, HubRouterBuilder, IrohEndpoint};
use hub_store::{ContentPinReason, CopiedArchiveMessage, InitialIdentity};
use hub_viewbase::validate_complete_governance;

use super::*;
use crate::{
    AttachmentFetchMetadata, ContentResourceCondition, ContentResourceSignals,
    ContentServePolicyRuntime, scoped_attachment_fetch::ScopedAttachmentFetchGuards,
    sync::AccountDocumentDescriptor,
};

const SENDER_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

fn now_ms() -> u64 {
    system_now_ms()
}

/// One device: its own store, blob store and real `LocalOnly` endpoint.
struct Device {
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    account: AccountId,
    endpoint: IrohEndpoint,
    blobs: FilesystemBlobStore,
    dir: tempfile::TempDir,
    /// Signed once: a route generation names one route.
    route: DeviceRouteEnvelope,
}

impl Device {
    fn endpoint_id(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.endpoint.id().as_bytes())
    }

    fn route(&self) -> DeviceRouteEnvelope {
        self.route.clone()
    }

    /// This device's hub card, carrying its route and its account's current
    /// manifest.
    fn card(&self) -> HubCard {
        let authority = self.app.current_manifest_authority(self.account).unwrap();
        let mut operations = authority.operations().to_vec();
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account,
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: self.endpoint_id(),
                route: Some(self.route()),
                manifest_id: authority.manifest().manifest_id,
                manifest_generation: authority.manifest().id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(
                        encode_canonical_body(&ManifestGovernanceProof {
                            ext: Default::default(),
                            version: WireVersion::new(),
                            manifest: authority.manifest().clone(),
                            governance_operations: GovernanceProofOperations::new(operations)
                                .unwrap(),
                            checkpoint: None,
                        })
                        .unwrap(),
                    )
                    .unwrap(),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([100; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: authority.manifest().id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([101; 16]),
            })
            .unwrap()
    }

    fn authority(&self) -> crate::CurrentManifestAuthority {
        self.app.current_manifest_authority(self.account).unwrap()
    }
}

/// A route naming `device`'s real loopback port, signed by it.
fn signed_route(
    account: AccountId,
    device: &DeviceKeyBundle,
    endpoint: &IrohEndpoint,
) -> DeviceRouteEnvelope {
    let port = endpoint
        .bound_sockets()
        .into_iter()
        .find(std::net::SocketAddr::is_ipv4)
        .expect("an IPv4 socket")
        .port();
    let now = now_ms();
    device
        .sign_device_route(DeviceRouteUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            device_id: device.device_id(),
            device_generation: device.generation(),
            route_generation: 1,
            issued_at_ms: now,
            expires_at_ms: now + 600_000,
            hint_mode: DeviceRouteHintMode::DIRECT_ONLY,
            direct_addresses: DeviceRouteDirectAddresses::new(vec![DirectRouteAddress::Ipv4 {
                octets: [127, 0, 0, 1],
                port,
            }])
            .unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}

/// Every device of one account, each authorized by the account's root, each
/// store holding the account's whole governance.
async fn account(words: &str, markers: &[u8]) -> Vec<Device> {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let account = root.account_id();
    let mut bound = Vec::new();
    for marker in markers {
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap());
        let endpoint = EndpointConfig::new(
            hub_net::IrohSecretKey::from_bytes(&[*marker; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        bound.push((*marker, device, endpoint));
    }
    let operations: Vec<_> = bound
        .iter()
        .map(|(_, device, endpoint)| {
            root.authorize_device(
                device,
                IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
                MailboxInboxId::from_bytes([markers[0]; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap()
        })
        .collect();
    let complete = validate_complete_governance(account, &operations).unwrap();
    let frontier = complete.reduction().governance_heads.clone();
    let mut devices = Vec::new();
    for (index, (marker, device, endpoint)) in bound.into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        let password = VaultPassword::new("dm-sibling-fetch-test");
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut OsEntropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            account,
            &device,
            &IrohEndpointSecret::from_bytes([marker; 32]),
            &password,
            &mut OsEntropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, operations[index].clone()).unwrap(),
            )
            .unwrap();
        app.store()
            .governance()
            .merge_closure(&operations, &frontier)
            .unwrap();
        let descriptor = AccountDocumentDescriptor::account_core(account).unwrap();
        app.rebuild_account(account, &[descriptor.body]).unwrap();
        app.rebuild_account_view(account).unwrap();
        // The whole account's manifest, as its own devices hold it once synced.
        let current = app.current_manifest_authority(account).unwrap();
        app.store()
            .manifests()
            .put_trusted(
                &current
                    .catalog()
                    .validated_manifest(current.manifest().manifest_id)
                    .unwrap(),
            )
            .unwrap();
        app.rebuild_account_view(account).unwrap();
        let blobs = FilesystemBlobStore::load(dir.path().join("blobs"))
            .await
            .unwrap();
        let route = signed_route(account, &device, &endpoint);
        devices.push(Device {
            app,
            device,
            account,
            endpoint,
            blobs,
            dir,
            route,
        });
    }
    devices
}

fn finalize(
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

/// `requester` asks `accepters[0]`'s account for friendship; every device
/// in `accepters` takes the request and accepts it, and the requester takes
/// the first acceptance. Both accounts then hold each other's cards, routes
/// and governance, and see each other as accepted contacts.
fn befriend(requester: &Device, accepters: &[&Device]) {
    let requested = requester
        .app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester.authority(),
            &requester.card(),
            &accepters[0].card(),
            hub_core::friend::FriendDisplayName::new("Peer".to_owned()).unwrap(),
            None,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let authority = finalize(&requested.request.authority, &requested.authority_plan);
    let mut decision = None;
    for accepter in accepters {
        crate::FriendRequestIngress::new_with_authority(
            Arc::clone(&accepter.app),
            Arc::clone(&accepter.device),
            accepter.authority(),
        )
        .unwrap()
        .receive_with_finalized_authority(
            hub_net::AuthenticatedTransportPeer::from_endpoint_id(requester.endpoint_id()),
            hub_net::FriendControlBody::Request(requested.request.clone()),
            &authority,
        )
        .unwrap();
        let accepted = accepter
            .app
            .friend_authoring()
            .accept(
                Arc::clone(&accepter.device),
                accepter.authority(),
                &accepter.card(),
                requester.account,
                requested.request_id,
                now_ms(),
                &mut OsEntropy,
            )
            .unwrap();
        decision.get_or_insert((accepter.endpoint_id(), accepted));
    }
    let (accepter_endpoint, accepted) = decision.unwrap();
    crate::FriendRequestIngress::new_with_authority(
        Arc::clone(&requester.app),
        Arc::clone(&requester.device),
        requester.authority(),
    )
    .unwrap()
    .receive_with_finalized_authority(
        hub_net::AuthenticatedTransportPeer::from_endpoint_id(accepter_endpoint),
        hub_net::FriendControlBody::decision(accepted.decision.clone()),
        &finalize(&accepted.decision.authority, &accepted.authority_plan),
    )
    .unwrap();
}

/// The content server a running account network gives a device: its blob
/// store behind managed admission, on its endpoint.
struct Server {
    router: iroh::protocol::Router,
    runtime: ContentServePolicyRuntime,
    _signals: tokio::sync::watch::Sender<ContentResourceSignals>,
}

fn serve(device: &Device) -> Server {
    let (signals, receiver) = tokio::sync::watch::channel(ContentResourceSignals {
        network: ContentResourceCondition::Allowed,
        battery: ContentResourceCondition::Allowed,
    });
    let runtime = ContentServePolicyRuntime::spawn(
        Arc::clone(&device.app),
        device.account,
        Arc::clone(&device.device),
        device.endpoint_id(),
        device.blobs.clone(),
        receiver,
    );
    let router = HubRouterBuilder::new(device.endpoint.clone())
        .accept_blob_protocol(
            device
                .blobs
                .protocol_with_managed_admission(runtime.events()),
        )
        .unwrap()
        .spawn()
        .unwrap();
    Server {
        router,
        runtime,
        _signals: signals,
    }
}

impl Server {
    async fn shutdown(self) {
        self.runtime.shutdown().await;
        let _ = self.router.shutdown().await;
    }
}

fn intent(attachment: &DirectMessageAttachment) -> AttachmentFetchIntent {
    AttachmentFetchIntent::manual(AttachmentFetchMetadata {
        file_name: attachment.file_name.as_str().to_owned(),
        media_type: attachment.media_type.as_str().to_owned(),
        plaintext_bytes: attachment.plaintext_bytes,
    })
}

async fn fetch(
    device: &Device,
    peer: AccountId,
    delivery: DeliveryId,
    attachment: &DirectMessageAttachment,
) -> Result<DirectMessageAttachmentFetchOutcome, DirectMessageAttachmentFetchError> {
    tokio::time::timeout(
        Duration::from_secs(90),
        fetch_direct_message_attachment(
            &device.app,
            &device.endpoint,
            &device.blobs,
            &ScopedAttachmentFetchGuards::default(),
            &device.device,
            device.account,
            peer,
            delivery,
            attachment.content_id,
            &intent(attachment),
        ),
    )
    .await
    .expect("a fetch ends within its connect and transfer bounds")
}

async fn exported(
    device: &Device,
    peer: AccountId,
    delivery: DeliveryId,
    attachment: &DirectMessageAttachment,
) -> Vec<u8> {
    let destination = device
        .dir
        .path()
        .join(format!("saved-{}", attachment.file_name.as_str()));
    export_direct_message_attachment(
        &device.app,
        &device.device,
        &device.blobs,
        device.account,
        peer,
        delivery,
        attachment.content_id,
        &destination,
    )
    .await
    .unwrap();
    std::fs::read(destination).unwrap()
}

fn pin_reasons(device: &Device, attachment: &DirectMessageAttachment) -> Vec<ContentPinReason> {
    device
        .app
        .store()
        .content_pins()
        .get(attachment.content_id)
        .unwrap()
        .map(|record| {
            record
                .references
                .iter()
                .map(|reference| reference.reason)
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sibling_fetches_a_sent_file_from_the_sending_device_then_from_the_peer() {
    let mut sender = account(SENDER_WORDS, &[0x51, 0x52]).await;
    let sibling = sender.pop().unwrap();
    let sending = sender.pop().unwrap();
    let mut peer = account(PEER_WORDS, &[0x53]).await;
    let peer = peer.pop().unwrap();
    let (s, r) = (sending.account, peer.account);
    befriend(&peer, &[&sending, &sibling]);
    // The sibling knows where the sending device answers, as route
    // publication leaves it in production.
    let authority = sibling
        .authority()
        .governance()
        .authority_snapshot()
        .unwrap();
    sibling
        .app
        .store()
        .device_routes()
        .admit(&authority, &sending.route(), now_ms())
        .unwrap();

    // A sends two files. Its own archive and outbox hold the DM.
    let contents: [Vec<u8>; 2] = [
        (0..70_000_u32).map(|i| (i % 251) as u8).collect(),
        (0..90_000_u32).map(|i| (i % 241) as u8).collect(),
    ];
    let files = contents
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            let source_path = sending.dir.path().join(format!("source-{index}.bin"));
            std::fs::write(&source_path, bytes).unwrap();
            DirectMessageOutgoingAttachment {
                source_path,
                file_name: ContentFileName::new(format!("file-{index}.bin")).unwrap(),
                media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
            }
        })
        .collect();
    let attachments = stage_direct_message_attachments(
        &sending.app,
        &sending.blobs,
        &sending.device,
        s,
        r,
        files,
        sending.dir.path(),
        now_ms(),
    )
    .await
    .unwrap();
    let draft = sending
        .app
        .message_history()
        .direct_message_with_attachments(s, r, "two files", None, attachments.clone())
        .unwrap();
    let delivery = sending
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sending.device),
            sending.authority(),
            r,
            draft.content_type,
            &draft.payload,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap()
        .envelope
        .delivery_id;
    // The sibling holds the DM as sent (the DM history log's copy), the peer
    // as received.
    for (holder, peer_account, direction) in [
        (&sibling, r, LocalMessageDirection::Outgoing),
        (&peer, s, LocalMessageDirection::Incoming),
    ] {
        holder
            .app
            .store()
            .message_archive()
            .admit_copied(
                &holder.device,
                holder.account,
                CopiedArchiveMessage {
                    sibling_device_id: holder.device.device_id(),
                    sibling_device_generation: holder.device.generation(),
                    peer_account_id: peer_account,
                    direction,
                    delivery_id: delivery,
                    packet_id: PacketId::from_bytes([0x5a; 32]),
                    created_at_ms: now_ms(),
                    content_type: DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
                    body: &draft.payload,
                },
                now_ms(),
                &mut OsEntropy,
            )
            .unwrap();
    }
    let sending_server = serve(&sending);
    let peer_server = serve(&peer);

    // The peer downloads both files from the sending device.
    for attachment in &attachments {
        let outcome = fetch(&peer, s, delivery, attachment).await.unwrap();
        assert_eq!(outcome.provider_endpoint_id, Some(sending.endpoint_id()));
        assert_eq!(
            pin_reasons(&peer, attachment),
            [ContentPinReason::ReceivedCopy]
        );
    }

    downloads::received(&peer, &sending, delivery, &attachments[0]).await;

    // Before: a sibling refused its own account's sent file as
    // `OwnCopyMissing`. It now fetches it from the sending device.
    assert!(
        !preflight_direct_message_attachment_fetch(
            &sibling.app,
            &sibling.device,
            s,
            r,
            delivery,
            attachments[0].content_id,
            &intent(&attachments[0]),
        )
        .unwrap()
    );
    let outcome = fetch(&sibling, r, delivery, &attachments[0]).await.unwrap();
    assert_eq!(outcome.provider_endpoint_id, Some(sending.endpoint_id()));
    // Kept as a sent file, so pin reconciliation keeps it with its DM.
    assert_eq!(
        pin_reasons(&sibling, &attachments[0]),
        [ContentPinReason::OutgoingTransfer]
    );
    assert_eq!(
        exported(&sibling, r, delivery, &attachments[0]).await,
        contents[0]
    );
    assert!(matches!(
        fetch(&sibling, r, delivery, &attachments[0]).await,
        Err(DirectMessageAttachmentFetchError::AlreadyAvailable)
    ));

    downloads::own(&sending, r, delivery, &attachments[0]).await;
    downloads::own(&sibling, r, delivery, &attachments[0]).await;

    // The sending device goes offline: the second file comes from the peer's
    // received copy, which serves the sender's own account.
    sending_server.shutdown().await;
    sending.endpoint.close().await;
    let outcome = fetch(&sibling, r, delivery, &attachments[1]).await.unwrap();
    assert_eq!(outcome.provider_endpoint_id, Some(peer.endpoint_id()));
    assert_eq!(
        pin_reasons(&sibling, &attachments[1]),
        [ContentPinReason::OutgoingTransfer]
    );
    assert_eq!(
        exported(&sibling, r, delivery, &attachments[1]).await,
        contents[1]
    );

    downloads::remove_before_restart(&peer, s, delivery, &attachments[0]).await;
    peer_server.shutdown().await;
    sibling.endpoint.close().await;
    for device in [&sending, &sibling, &peer] {
        device.blobs.shutdown().await.unwrap();
    }
    let Device {
        app, dir, device, ..
    } = peer;
    drop(app);
    let reopened = HubApp::open(Some(dir.path())).unwrap();
    assert!(!direct_message_attachment_is_local(
        &reopened,
        &attachments[0]
    ));
    assert!(
        !direct_message_attachment(
            &reopened,
            &device,
            r,
            s,
            delivery,
            attachments[0].content_id
        )
        .unwrap()
        .available
    );
}

#[path = "sibling_fetch_tests/downloads.rs"]
mod downloads;

#[path = "sibling_fetch_tests/new_device.rs"]
mod new_device;
