//! Every device of an account gets the DM files it sent (decision of
//! 2026-10-05): over real `LocalOnly` endpoints, the sender account S has two
//! devices, A (which sends) and B, and the peer account R one. R downloads
//! both files from A; B then fetches the first from its sibling A, and once A
//! is offline, the second from R, whose received copy serves the sender's
//! own account.

use std::sync::Arc;

use hub_core::{
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage,
        DirectMessageText,
    },
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId, PacketId},
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    wire::{ContentType, WireVersion},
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
                            manifest: hub_core::codec::CanonicalBytes::from_value(
                                &(authority.manifest().clone()),
                            )
                            .expect("canonical manifest fixture"),
                            governance_operations: GovernanceProofOperations::new(operations)
                                .unwrap(),
                            checkpoint: None,
                        })
                        .unwrap(),
                    )
                    .unwrap(),
                ),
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
        app.rebuild_current_account_authority(account).unwrap();
        crate::friend_test_support::install_local(&app, &mnemonic, &device, &operations);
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
    crate::friend_test_support::know_peer(&requester.app, &accepters[0].app);
    let requested = requester
        .app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester.authority(),
            &requester.card(),
            &accepters[0].card(),
            hub_core::friend::FriendDisplayName::new("Peer".to_owned()).unwrap(),
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let mut decision = None;
    for accepter in accepters {
        crate::friend_test_support::install_peer_card(
            &accepter.app,
            &requester.card(),
            requester.authority().operations(),
        );
        crate::friend_test_support::admit_request(
            &accepter.app,
            &accepter.device,
            &requested.request,
            requester.authority().operations(),
            now_ms(),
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
        now_ms(),
        None,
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
    let asked = std::time::Instant::now();
    let outcome = fetch(&sibling, r, delivery, &attachments[1]).await.unwrap();
    assert_eq!(outcome.provider_endpoint_id, Some(peer.endpoint_id()));
    // The offline device the DM names no longer costs its whole connect timeout first.
    assert!(
        asked.elapsed() < PROVIDER_CONNECT_TIMEOUT / 2,
        "{:?}",
        asked.elapsed()
    );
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

/// A 1 x 1 RGBA PNG, a sticker source.
const STICKER_PNG: [u8; 70] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 218, 99, 100, 96, 248, 95, 15, 0, 2,
    135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// Once a conversation's sticker index is loaded, incoming messages never
/// make the next sticker send scan and decrypt its whole archive again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loaded_sticker_index_does_not_rescan_after_incoming_messages() {
    let mut sender = account(SENDER_WORDS, &[0x91]).await;
    let sending = sender.pop().unwrap();
    let mut peer = account(PEER_WORDS, &[0x92]).await;
    let peer = peer.pop().unwrap();
    befriend(&peer, &[&sending]);
    let sticker = crate::import_sticker(&STICKER_PNG, "wave").unwrap();
    let marker = || hub_core::sticker::StickerMarker {
        title: sticker.title.clone(),
        width: sticker.width,
        height: sticker.height,
        sticker_id: sticker.sticker_id,
        pack_item: None,
        ext: Default::default(),
    };
    let first = stage_direct_message_sticker(
        &sending.app,
        &sending.blobs,
        &sending.device,
        sending.account,
        peer.account,
        sticker.bytes.clone(),
        now_ms(),
    )
    .await
    .unwrap();
    let draft = sending
        .app
        .message_history()
        .direct_message_sticker(
            sending.account,
            peer.account,
            first.attachment.clone(),
            marker(),
            None,
        )
        .unwrap();
    sending
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sending.device),
            sending.authority(),
            peer.account,
            draft.content_type,
            &draft.payload,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let again = stage_direct_message_sticker(
        &sending.app,
        &sending.blobs,
        &sending.device,
        sending.account,
        peer.account,
        sticker.bytes.clone(),
        now_ms(),
    )
    .await
    .unwrap();
    assert!(again.reused, "the first send is already in the index");
    super::begin_reuse_index_page_count();

    for index in 0..1_000_u16 {
        let mut salt = [0_u8; 16];
        salt[0] = 1;
        salt[1..3].copy_from_slice(&index.to_be_bytes());
        let payload = encode_canonical_body(&DirectMessage {
            version: WireVersion::new(),
            id_salt: salt,
            reply_to: None,
            text: DirectMessageText::new("incoming".to_owned()).unwrap(),
            ext: Default::default(),
        })
        .unwrap();
        let mut packet = [0_u8; 32];
        packet[0] = 1;
        packet[1..3].copy_from_slice(&index.to_be_bytes());
        let at = now_ms() + u64::from(index);
        sending
            .app
            .store()
            .message_archive()
            .admit_copied(
                &sending.device,
                sending.account,
                CopiedArchiveMessage {
                    sibling_device_id: sending.device.device_id(),
                    sibling_device_generation: sending.device.generation(),
                    peer_account_id: peer.account,
                    direction: LocalMessageDirection::Incoming,
                    delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(peer.account, salt),
                    packet_id: PacketId::from_bytes(packet),
                    created_at_ms: at,
                    content_type: DIRECT_MESSAGE_CONTENT_TYPE,
                    body: &payload,
                },
                at,
                &mut OsEntropy,
            )
            .unwrap();
    }
    let after = stage_direct_message_sticker(
        &sending.app,
        &sending.blobs,
        &sending.device,
        sending.account,
        peer.account,
        sticker.bytes,
        now_ms(),
    )
    .await
    .unwrap();
    assert!(after.reused, "the old sticker is still indexed");
    assert_eq!(
        super::take_reuse_index_page_reads(),
        0,
        "a loaded conversation index performs no archive scan after new messages"
    );
}

/// A canonical sticker distinct per `shade`, for tests that need several.
fn shaded_sticker(shade: u8) -> crate::ImportedSticker {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([shade, 40, 90, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    crate::import_sticker(&png, "dot").unwrap()
}

async fn stage_sticker(
    sending: &Device,
    peer: AccountId,
    sticker: &crate::ImportedSticker,
) -> StagedDirectMessageSticker {
    stage_direct_message_sticker(
        &sending.app,
        &sending.blobs,
        &sending.device,
        sending.account,
        peer,
        sticker.bytes.clone(),
        now_ms(),
    )
    .await
    .unwrap()
}

/// Stages `sticker`, sends it and finishes the send as delivered.
async fn send_sticker(
    sending: &Device,
    peer: AccountId,
    sticker: &crate::ImportedSticker,
) -> StagedDirectMessageSticker {
    let staged = stage_sticker(sending, peer, sticker).await;
    let draft = sending
        .app
        .message_history()
        .direct_message_sticker(
            sending.account,
            peer,
            staged.attachment.clone(),
            hub_core::sticker::StickerMarker {
                title: sticker.title.clone(),
                width: sticker.width,
                height: sticker.height,
                sticker_id: sticker.sticker_id,
                pack_item: None,
                ext: Default::default(),
            },
            None,
        )
        .unwrap();
    let delivery = sending
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sending.device),
            sending.authority(),
            peer,
            draft.content_type,
            &draft.payload,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    finish_direct_message_sticker_send(&staged, Some(delivery.envelope.delivery_id), now_ms());
    staged
}

/// A failed sticker send forgets only that sticker: the conversation's other
/// delivered stickers stay indexed, with no archive rescan.
#[tokio::test]
async fn a_failed_sticker_send_keeps_the_other_stickers_indexed() {
    let sending = account(SENDER_WORDS, &[0xa1]).await.pop().unwrap();
    let peer = account(PEER_WORDS, &[0xa2]).await.pop().unwrap();
    befriend(&peer, &[&sending]);
    let first = shaded_sticker(10);
    let second = shaded_sticker(200);
    send_sticker(&sending, peer.account, &first).await;
    send_sticker(&sending, peer.account, &second).await;

    let failing = stage_sticker(&sending, peer.account, &first).await;
    assert!(failing.reused);
    finish_direct_message_sticker_send(&failing, None, now_ms());
    super::begin_reuse_index_page_count();
    let again = stage_sticker(&sending, peer.account, &second).await;
    assert!(again.reused, "the other sticker is still indexed");
    assert_eq!(super::take_reuse_index_page_reads(), 0, "no rescan");
    let resent = stage_sticker(&sending, peer.account, &first).await;
    assert!(
        resent.reused,
        "a delivered sticker stays reusable after a failed resend"
    );
    assert!(direct_message_attachment_is_local(
        &sending.app,
        &resent.attachment
    ));
}

/// A staged sticker's pin is one per file: a failed send does not release it
/// while another send that reused the file is still live, and a staged file
/// no live send holds is never reused.
#[tokio::test]
async fn a_failed_staging_send_keeps_the_pin_another_send_uses() {
    let sending = account(SENDER_WORDS, &[0xa3]).await.pop().unwrap();
    let peer = account(PEER_WORDS, &[0xa4]).await.pop().unwrap();
    befriend(&peer, &[&sending]);
    let sticker = shaded_sticker(77);

    let staging = stage_sticker(&sending, peer.account, &sticker).await;
    assert!(!staging.reused);
    let reusing = stage_sticker(&sending, peer.account, &sticker).await;
    assert!(reusing.reused, "a live staging send's file is reused");
    finish_direct_message_sticker_send(&staging, None, now_ms());
    assert!(
        direct_message_attachment_is_local(&sending.app, &reusing.attachment),
        "the reusing send still holds the pin"
    );
    finish_direct_message_sticker_send(&reusing, None, now_ms());
    assert!(
        !direct_message_attachment_is_local(&sending.app, &reusing.attachment),
        "the last failed send releases a file no DM went out with"
    );
    let fresh = stage_sticker(&sending, peer.account, &sticker).await;
    assert!(!fresh.reused, "a released staged file is never reused");
    assert_ne!(fresh.attachment.content_id, staging.attachment.content_id);
}

/// Round-1 review: a staged sticker holds its claim as a guard, so a send
/// cancelled or panicked before it finished still lets its staged file go
/// and is never reused from memory.
#[tokio::test]
async fn a_dropped_sticker_send_releases_its_staged_file() {
    let sending = account(SENDER_WORDS, &[0xa5]).await.pop().unwrap();
    let peer = account(PEER_WORDS, &[0xa6]).await.pop().unwrap();
    befriend(&peer, &[&sending]);
    let sticker = shaded_sticker(33);
    let staged = stage_sticker(&sending, peer.account, &sticker).await;
    assert!(!staged.reused);
    let attachment = staged.attachment.clone();
    drop(staged);
    assert!(
        !direct_message_attachment_is_local(&sending.app, &attachment),
        "an unfinished send releases the file no DM went out with"
    );
    let fresh = stage_sticker(&sending, peer.account, &sticker).await;
    assert!(!fresh.reused, "a released staged file is never reused");
}

/// Round-1 review: a claim refused while the file's staging send is still
/// live leaves the entry to that send, so its failure still releases the pin
/// (removing the entry at the refusal left the pin held for good).
#[tokio::test]
async fn a_refused_claim_keeps_a_live_staging_sends_entry() {
    let sending = account(SENDER_WORDS, &[0xa7]).await.pop().unwrap();
    let peer = account(PEER_WORDS, &[0xa8]).await.pop().unwrap();
    befriend(&peer, &[&sending]);
    let sticker = shaded_sticker(51);
    let staging = stage_sticker(&sending, peer.account, &sticker).await;
    assert!(!staging.reused);
    let index = &sending.app.dm_sticker_reuse;
    let claimed = index
        .claim(sending.account, peer.account, &staging.sticker_id)
        .expect("a live staging send's file is claimable");
    assert!(
        !index.refuse(
            sending.account,
            peer.account,
            &staging.sticker_id,
            claimed.attachment.content_id
        ),
        "the staging send still holds it"
    );
    finish_direct_message_sticker_send(&staging, None, now_ms());
    assert!(
        !direct_message_attachment_is_local(&sending.app, &staging.attachment),
        "the staging send's failure still releases the pin"
    );
}

#[path = "sibling_fetch_tests/downloads.rs"]
mod downloads;

#[path = "sibling_fetch_tests/new_device.rs"]
mod new_device;

#[path = "sibling_fetch_tests/retries.rs"]
mod retries;

/// A real signed DM can lie about size while naming the genuine hash of a large blob.
#[tokio::test]
async fn small_signed_attachment_cannot_import_a_large_blob() {
    let sending = account(SENDER_WORDS, &[0x71]).await.pop().unwrap();
    let peer = account(PEER_WORDS, &[0x72]).await.pop().unwrap();
    befriend(&peer, &[&sending]);
    let source_path = sending.dir.path().join("large.png");
    std::fs::write(&source_path, vec![0x5a; 8 * 1024 * 1024]).unwrap();
    let mut attachments = stage_direct_message_attachments(
        &sending.app,
        &sending.blobs,
        &sending.device,
        sending.account,
        peer.account,
        vec![DirectMessageOutgoingAttachment {
            source_path,
            file_name: ContentFileName::new("image.png".to_owned()).unwrap(),
            media_type: ContentType::new("image/png".to_owned()).unwrap(),
        }],
        now_ms(),
        None,
    )
    .await
    .unwrap();
    let attachment = &mut attachments[0];
    assert!(attachment.ciphertext_bytes > 8 * 1024 * 1024);
    assert_eq!(
        sending
            .blobs
            .ciphertext_status(attachment.ciphertext_blob_hash)
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Complete {
            size: attachment.ciphertext_bytes
        }
    );
    attachment.plaintext_bytes = 1024;
    attachment.ciphertext_bytes = hub_core::content::ContentContainerHeader::new(
        attachment.content_id,
        [0; 16],
        attachment.plaintext_bytes,
    )
    .unwrap()
    .ciphertext_bytes()
    .unwrap();
    let draft = sending
        .app
        .message_history()
        .direct_message_with_attachments(
            sending.account,
            peer.account,
            "small image",
            None,
            attachments.clone(),
        )
        .unwrap();
    let delivery = sending
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&sending.device),
            sending.authority(),
            peer.account,
            draft.content_type,
            &draft.payload,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap()
        .envelope
        .delivery_id;
    peer.app
        .store()
        .message_archive()
        .admit_copied(
            &peer.device,
            peer.account,
            CopiedArchiveMessage {
                sibling_device_id: peer.device.device_id(),
                sibling_device_generation: peer.device.generation(),
                peer_account_id: sending.account,
                direction: LocalMessageDirection::Incoming,
                delivery_id: delivery,
                packet_id: PacketId::from_bytes([0x73; 32]),
                created_at_ms: now_ms(),
                content_type: DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
                body: &draft.payload,
            },
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    // A malicious provider serves its actual bytes without the honest app's permit checks.
    let router = HubRouterBuilder::new(sending.endpoint.clone())
        .accept_blob_protocol(sending.blobs.protocol())
        .unwrap()
        .spawn()
        .unwrap();
    // Metadata database allocation may change while recording the pre-GET lease.
    // Keep ciphertext, outboard and staging bytes separate from that bookkeeping.
    fn payload_bytes(path: &std::path::Path) -> u64 {
        std::fs::read_dir(path)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name();
                if name == "blobs.db" || name == "pin-journal-v1.redb" {
                    0
                } else if entry.file_type().unwrap().is_dir() {
                    payload_bytes(&entry.path())
                } else {
                    entry.metadata().unwrap().len()
                }
            })
            .sum()
    }
    let blob_root = peer.dir.path().join("blobs");
    let before = payload_bytes(&blob_root);
    let attachment = &attachments[0];
    assert!(
        fetch(&peer, sending.account, delivery, attachment)
            .await
            .is_err()
    );
    // Not merely a final size error: no import/partial state, hence zero blob bytes written.
    assert_eq!(
        peer.blobs
            .ciphertext_status(attachment.ciphertext_blob_hash)
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Missing
    );
    // The swarm path must reject the same header before any range is imported too.
    let hub_net::SpaceBlobRangesPreparation::Remote(parts) = peer
        .blobs
        .prepare_space_blob_ranges(
            attachment.ciphertext_blob_hash,
            attachment.ciphertext_bytes,
            256 * 1024,
        )
        .await
        .unwrap()
    else {
        panic!("no local blob");
    };
    for part in parts {
        let connection = peer
            .endpoint
            .connect(sending.endpoint.addr(), iroh_blobs::ALPN)
            .await
            .unwrap();
        assert!(
            peer.blobs
                .execute_space_blob_range(connection, part)
                .await
                .is_err()
        );
    }
    assert_eq!(
        peer.blobs
            .ciphertext_status(attachment.ciphertext_blob_hash)
            .await
            .unwrap(),
        hub_net::CiphertextBlobStatus::Missing
    );
    assert!(
        peer.blobs
            .download_lease(attachment.ciphertext_blob_hash)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        payload_bytes(&blob_root),
        before,
        "mismatch must write zero payload bytes"
    );
    let _ = router.shutdown().await;
    peer.endpoint.close().await;
    sending.blobs.shutdown().await.unwrap();
    peer.blobs.shutdown().await.unwrap();
}
