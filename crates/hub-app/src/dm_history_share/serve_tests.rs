//! #182 serving tests: two real accounts with real stores over real local endpoints, and a
//! hand-built `/hub/dm-history-share/1` client that sends HELLO / WANT frames.

use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use hub_core::{
    bounded::BoundedBytes,
    channel_reaction::ChannelReactionEmoji,
    codec::encode_canonical_body,
    direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage, DirectMessageText},
    dm_history::{DmHistoryEdit, DmHistoryEditExt, DmHistoryReaction},
    dm_history_share::{
        DM_HISTORY_SHARE_GRANT_CONTENT_TYPE, DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE,
        DmHistoryShareDecision, DmHistoryShareDecisionCode, DmHistoryShareFrame,
        DmHistoryShareGrantPacket, DmHistoryShareGrantUnsigned, DmHistoryShareHello,
        DmHistoryShareKind, DmHistorySharePayload, DmHistoryShareRequest, DmHistoryShareWant,
        SignedDmHistoryShareGrant,
    },
    friend::FriendPacketBody,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeliveryId, IrohEndpointId, PacketId},
    limits::DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
    manifest::{
        DeviceRouteDirectAddresses, DeviceRouteEnvelope, DeviceRouteHintMode, DeviceRouteUnsigned,
        DirectRouteAddress, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls,
    },
    message::MessageType,
    wire::{ActivityDirection, ContentType, Ed25519Signature, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    LocalMessageDirection, OsEntropy, VaultPassword, VaultRecord,
};
use hub_net::{
    EndpointConfig, EndpointMode, HubDialer, HubProtocol, HubRouterBuilder, IrohEndpoint,
    read_frame, write_frame,
};
use hub_store::{
    CopiedArchiveMessage, IncomingShare, IncomingShareState, InitialIdentity, LocalIdentity,
    OutboxDelivery, OutgoingShare, OutgoingShareState,
};
use hub_viewbase::validate_complete_governance;

use super::DmHistoryShareHandler;
use crate::{HubApp, responder_work::ResponderProtocol, sync::AccountDocumentDescriptor};

pub(super) const REQUESTER_WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
pub(super) const FRIEND_WORDS: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const STRANGER_WORDS: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);
const GRANT_ID: [u8; 16] = [0x71; 16];

pub(super) struct PatternEntropy(pub(super) u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}

pub(super) struct TestDevice {
    pub(super) app: Arc<HubApp>,
    pub(super) device: Arc<DeviceKeyBundle>,
    pub(super) account: AccountId,
    pub(super) endpoint: IrohEndpoint,
    _directory: tempfile::TempDir,
    route: DeviceRouteEnvelope,
}

impl TestDevice {
    /// Wraps an app that already holds its identity, as a restored device does.
    #[cfg(windows)]
    pub(super) fn from_app(
        app: Arc<HubApp>,
        device: Arc<DeviceKeyBundle>,
        endpoint: IrohEndpoint,
    ) -> Self {
        let identity = app.store().local_identity().unwrap().unwrap();
        let route = signed_route(identity.account_id(), &device, &endpoint);
        Self {
            app,
            device,
            account: identity.account_id(),
            endpoint,
            _directory: tempfile::tempdir().unwrap(),
            route,
        }
    }

    pub(super) fn endpoint_id(&self) -> IrohEndpointId {
        IrohEndpointId::from_bytes(*self.endpoint.id().as_bytes())
    }

    pub(super) fn identity(&self) -> LocalIdentity {
        self.app.store().local_identity().unwrap().unwrap()
    }

    pub(super) fn authority(&self) -> crate::CurrentManifestAuthority {
        self.app.current_manifest_authority(self.account).unwrap()
    }

    fn route(&self) -> DeviceRouteEnvelope {
        self.route.clone()
    }

    /// This device's hub card, carrying its route and its account's current manifest.
    pub(super) fn card(&self) -> HubCard {
        let authority = self.authority();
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
}

/// Every device of one account, each authorized by the account root and holding the account's
/// whole governance in its own real store.
pub(super) async fn account(words: &str, markers: &[u8]) -> Vec<TestDevice> {
    let mnemonic = AccountMnemonic::import(words).unwrap();
    let root = mnemonic.derive_root_signing_key().unwrap();
    let account = root.account_id();
    let mut bound = Vec::new();
    for marker in markers {
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(*marker)).unwrap());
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
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = VaultPassword::new("dm-history-share-serving-test");
        let mut entropy = PatternEntropy(marker.wrapping_add(10));
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            account,
            &device,
            &IrohEndpointSecret::from_bytes([marker; 32]),
            &password,
            &mut entropy,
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
        let route = signed_route(account, &device, &endpoint);
        devices.push(TestDevice {
            app,
            device,
            account,
            endpoint,
            _directory: directory,
            route,
        });
    }
    devices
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

/// `requester` asks `accepter` for friendship and takes the acceptance; both hold each other's
/// cards, routes and governance and see an accepted contact.
pub(super) fn befriend(requester: &TestDevice, accepter: &TestDevice) {
    befriend_all(requester, &[accepter]);
}

/// Every device of the accepting account takes the request and accepts it, so each knows the
/// friendship; the requester takes the first decision.
fn befriend_all(requester: &TestDevice, accepters: &[&TestDevice]) {
    // #182: every grant in these tests was issued after the friendship; accepting eight days
    // back keeps that true for grants whose seven-day life is already over.
    befriend_all_at(
        requester,
        accepters,
        now_ms().saturating_sub(8 * 24 * 60 * 60 * 1_000),
    );
}

pub(super) fn befriend_all_at(requester: &TestDevice, accepters: &[&TestDevice], now: u64) {
    crate::friend_test_support::know_peer(&requester.app, &accepters[0].app);
    for accepter in accepters {
        crate::friend_test_support::know_peer(&accepter.app, &requester.app);
    }
    befriend_installed(requester, accepters, now);
}

/// [`befriend_all_at`] once both sides' cards and authority are installed, for an app that
/// cannot publish its own discovery, such as a restored store.
pub(super) fn befriend_installed(requester: &TestDevice, accepters: &[&TestDevice], now: u64) {
    let requested = requester
        .app
        .friend_authoring()
        .request(
            Arc::clone(&requester.device),
            requester.authority(),
            &requester.card(),
            &accepters[0].card(),
            hub_core::friend::FriendDisplayName::new("Peer".to_owned()).unwrap(),
            now,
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
            now,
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
                now,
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

/// One message in the friend's archive, as their own device holds the conversation.
pub(super) fn archive_message_at(
    friend: &TestDevice,
    requester: AccountId,
    marker: u8,
    created_at_ms: u64,
) {
    friend
        .app
        .store()
        .message_archive()
        .admit_copied(
            &friend.device,
            friend.account,
            CopiedArchiveMessage {
                sibling_device_id: friend.device.device_id(),
                sibling_device_generation: friend.device.generation(),
                peer_account_id: requester,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(
                    friend.account,
                    [marker; 16],
                ),
                packet_id: PacketId::from_bytes([marker; 32]),
                created_at_ms,
                content_type: DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_store::dm_id_fixtures::salted(
                    hub_store::dm_id_fixtures::bound_id_with_salt(friend.account, [marker; 16]),
                    DIRECT_MESSAGE_CONTENT_TYPE,
                    &DirectMessage::encode_text(
                        "share serving test",
                        None,
                        hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                    )
                    .unwrap(),
                ),
            },
            now_ms(),
            &mut PatternEntropy(marker),
        )
        .unwrap();
}

fn archive_message(friend: &TestDevice, requester: AccountId, marker: u8) {
    archive_message_at(
        friend,
        requester,
        marker,
        now_ms().saturating_sub(60_000) + u64::from(marker),
    );
}

/// One edit and two present reactions on `marker`'s message, as the friend's device holds them.
pub(super) fn archive_edit_and_reactions(
    friend: &TestDevice,
    requester: AccountId,
    marker: u8,
    created_at_ms: u64,
) {
    let archive = friend.app.store().message_archive();
    let target = hub_store::dm_id_fixtures::bound_id(friend.account, marker);
    assert!(
        archive
            .admit_copied_edit(
                &friend.device,
                friend.account,
                requester,
                &DmHistoryEdit {
                    target,
                    edit_delivery_id: DeliveryId::from_bytes([marker.wrapping_add(0x40); 16]),
                    edit_packet_id: PacketId::from_bytes([marker.wrapping_add(0x40); 32]),
                    edited_at_ms: created_at_ms + 1,
                    text: DirectMessageText::new("edited share message".to_owned()).unwrap(),
                    ext: DmHistoryEditExt {
                        direction: Some(ActivityDirection::SENT),
                        ..DmHistoryEditExt::default()
                    },
                },
                now_ms(),
                &mut PatternEntropy(marker.wrapping_add(1)),
            )
            .unwrap()
    );
    for (index, emoji) in ["\u{1f44d}", "\u{1f389}"].into_iter().enumerate() {
        let marker = marker.wrapping_add(0x50 + u8::try_from(index).unwrap() * 0x10);
        assert!(
            archive
                .admit_copied_reaction(
                    &friend.device,
                    friend.account,
                    requester,
                    &DmHistoryReaction {
                        target,
                        reaction_delivery_id: DeliveryId::from_bytes([marker; 16]),
                        reactor: if index == 0 {
                            friend.account
                        } else {
                            requester
                        },
                        emojis: vec![ChannelReactionEmoji::new(emoji.to_owned()).unwrap()]
                            .try_into()
                            .unwrap(),
                        revision: 1,
                        reacted_at_ms: created_at_ms + 2 + u64::try_from(index).unwrap(),
                        ext: Default::default(),
                    },
                    now_ms(),
                    &mut PatternEntropy(marker),
                )
                .unwrap()
        );
    }
}

/// `from` queues one friend packet to `to`, as its outbox holds it.
fn queue_share_payload(
    from: &TestDevice,
    to: &TestDevice,
    content_type: &str,
    plaintext: &[u8],
    at_ms: u64,
    expires_at_ms: Option<u64>,
    entropy: u8,
) -> OutboxDelivery {
    let content_type = ContentType::new(content_type.to_owned()).unwrap();
    let authoring = from.app.friend_packet_authoring();
    if let Some(expires_at_ms) = expires_at_ms {
        authoring
            .enqueue_expiring(
                &from.device,
                from.authority(),
                to.account,
                content_type,
                plaintext,
                at_ms,
                expires_at_ms,
                &mut PatternEntropy(entropy),
            )
            .unwrap()
    } else {
        authoring
            .enqueue(
                Arc::clone(&from.device),
                from.authority(),
                to.account,
                content_type,
                plaintext,
                at_ms,
                &mut PatternEntropy(entropy),
            )
            .unwrap()
    }
}

/// `from` queues one history request to `to`, as its outbox holds it.
fn queue_share_request(
    from: &TestDevice,
    to: &TestDevice,
    request_id: [u8; 16],
    days: u32,
    at_ms: u64,
    entropy: u8,
) -> OutboxDelivery {
    let plaintext = encode_canonical_body(&DmHistoryShareRequest {
        version: WireVersion::new(),
        request_id,
        days,
        ext: Default::default(),
    })
    .unwrap();
    queue_share_payload(
        from,
        to,
        DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE,
        &plaintext,
        at_ms,
        None,
        entropy,
    )
}

/// Hands `delivery` from `from` to `to`'s packet ingress as a direct packet.
fn deliver_share_request(
    from: &TestDevice,
    to: &TestDevice,
    delivery: &OutboxDelivery,
    now_ms: u64,
) -> Result<hub_net::PreparedFriendReceipt, crate::FriendPacketIngressError> {
    deliver_share_request_with(from, to, delivery, now_ms, |_| {})
}

/// [`deliver_share_request`] with a last change to the packet, after its authority proof was
/// prepared: a forged signature still has valid sender authority.
fn deliver_share_request_with(
    from: &TestDevice,
    to: &TestDevice,
    delivery: &OutboxDelivery,
    now_ms: u64,
    change: impl FnOnce(&mut FriendPacketBody),
) -> Result<hub_net::PreparedFriendReceipt, crate::FriendPacketIngressError> {
    let authority = from
        .app
        .prepare_packet_authority(&delivery.envelope, &from.device)
        .unwrap();
    let mut body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
    };
    change(&mut body);
    let finalized = finalize(&body.authority, &authority.page_plan);
    let ingress = crate::FriendPacketIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority(),
    )
    .unwrap();
    ingress.receive_at_with_finalized_authority_for_test(
        hub_net::AuthenticatedTransportPeer::from_endpoint_id(from.endpoint_id()),
        body,
        &finalized,
        now_ms,
    )
}

pub(super) fn signed_grant_range(
    friend: &TestDevice,
    requester: &TestDevice,
    grant_id: [u8; 16],
    since_ms: u64,
    until_ms: u64,
) -> SignedDmHistoryShareGrant {
    friend
        .device
        .sign_dm_history_share_grant(DmHistoryShareGrantUnsigned {
            version: WireVersion::new(),
            grant_id,
            owner_account_id: friend.account,
            signer_device_id: friend.device.device_id(),
            signer_device_generation: friend.device.generation(),
            requester_account_id: requester.account,
            requester_device_id: requester.device.device_id(),
            requester_device_generation: requester.device.generation(),
            since_ms,
            until_ms,
            issued_at_ms: until_ms,
            expires_at_ms: until_ms.saturating_add(DM_HISTORY_SHARE_GRANT_LIFETIME_MS),
            ext: Default::default(),
        })
        .unwrap()
}

fn signed_grant_until(
    friend: &TestDevice,
    requester: &TestDevice,
    until_ms: u64,
) -> SignedDmHistoryShareGrant {
    signed_grant_range(friend, requester, GRANT_ID, 0, until_ms)
}

fn resign(friend: &TestDevice, unsigned: DmHistoryShareGrantUnsigned) -> SignedDmHistoryShareGrant {
    friend.device.sign_dm_history_share_grant(unsigned).unwrap()
}

fn signed_grant(
    friend: &TestDevice,
    requester: &TestDevice,
    now_ms: u64,
) -> SignedDmHistoryShareGrant {
    signed_grant_until(friend, requester, now_ms)
}

pub(super) struct FriendServer {
    router: iroh::protocol::Router,
}

impl FriendServer {
    pub(super) fn start(friend: &TestDevice) -> Self {
        Self::start_with_max_pages(friend, None)
    }

    /// A server that drops the link after `max_pages` pages, as a lost connection does.
    pub(super) fn start_limited(friend: &TestDevice, max_pages: usize) -> Self {
        Self::start_with_max_pages(friend, Some(max_pages))
    }

    fn start_with_max_pages(friend: &TestDevice, max_pages: Option<usize>) -> Self {
        let mut limits = hub_net::ProtocolLimits::for_protocol(HubProtocol::DmHistoryShare);
        // The session-key test holds one live connection while a second one from the same
        // endpoint asks again.
        limits.max_inbound_connections_per_endpoint = 2;
        let handler = DmHistoryShareHandler::new(
            Arc::clone(&friend.app),
            friend.identity(),
            Arc::clone(&friend.device),
        );
        let handler = match max_pages {
            Some(max_pages) => handler.with_max_pages(max_pages),
            None => handler,
        };
        let router = HubRouterBuilder::new(friend.endpoint.clone())
            .accept_handler_with_limits(HubProtocol::DmHistoryShare, handler, limits)
            .unwrap()
            .spawn()
            .unwrap();
        Self { router }
    }

    pub(super) async fn shutdown(self) {
        let _ = self.router.shutdown().await;
    }
}

/// A frame of an unknown kind, as its postcard body: the canonical body leaves an empty
/// extension region off the end.
fn raw_frame_body(kind: u16, grant_id: [u8; 16], payload: &[u8]) -> Vec<u8> {
    let frame = DmHistoryShareFrame {
        version: WireVersion::new(),
        kind: DmHistoryShareKind::from_code(kind).unwrap(),
        grant_id,
        payload: BoundedBytes::new(payload.to_vec()).unwrap(),
        ext: Default::default(),
    };
    let mut body = postcard::to_allocvec(&frame).unwrap();
    assert_eq!(body.pop(), Some(0));
    body
}

pub(super) struct ShareClient {
    send: hub_net::HubSendStream,
    recv: hub_net::HubRecvStream,
}

impl ShareClient {
    pub(super) async fn connect(requester: &TestDevice, friend: &TestDevice) -> Self {
        let connection = HubDialer::new(HubProtocol::DmHistoryShare)
            .connect(&requester.endpoint, friend.endpoint.addr())
            .await
            .unwrap();
        let (send, recv) = connection.open_bi().await.unwrap().into_parts();
        Self { send, recv }
    }

    pub(super) async fn send(&mut self, frame: &DmHistoryShareFrame) {
        let body = encode_canonical_body(frame).unwrap();
        write_frame(
            self.send.send_mut(),
            MessageType::DmHistoryShare,
            &body,
            FRAME_TIMEOUT,
        )
        .await
        .unwrap();
    }

    /// Writes a frame of a kind this build does not know; only the peer's decoder validates it.
    async fn send_raw(&mut self, kind: u16, grant_id: [u8; 16], payload: &[u8]) {
        let body = raw_frame_body(kind, grant_id, payload);
        write_frame(
            self.send.send_mut(),
            MessageType::DmHistoryShare,
            &body,
            FRAME_TIMEOUT,
        )
        .await
        .unwrap();
    }

    async fn read(&mut self) -> DmHistoryShareFrame {
        read_frame(
            self.recv.recv_mut(),
            &[MessageType::DmHistoryShare],
            FRAME_TIMEOUT,
        )
        .await
        .unwrap()
        .decode()
        .unwrap()
    }

    pub(super) async fn read_close(&mut self) -> hub_core::dm_history_share::DmHistoryShareClose {
        let frame = self.read().await;
        let DmHistorySharePayload::Close(close) = frame.payload().unwrap() else {
            panic!("expected CLOSE");
        };
        close
    }

    fn finish_send(&mut self) {
        self.send.send_mut().finish().unwrap();
    }
}

pub(super) fn hello(grant: &SignedDmHistoryShareGrant) -> DmHistoryShareFrame {
    DmHistoryShareFrame::hello(
        grant.unsigned.grant_id,
        &DmHistoryShareHello {
            grant: grant.clone(),
            ext: Default::default(),
        },
    )
    .unwrap()
}

fn want_for(
    grant_id: [u8; 16],
    after: Option<hub_core::dm_history_share::DmHistoryShareCursor>,
    max_entries: u16,
) -> DmHistoryShareFrame {
    DmHistoryShareFrame::want(
        grant_id,
        &DmHistoryShareWant {
            after,
            max_entries,
            ext: Default::default(),
        },
    )
    .unwrap()
}

fn want_with(
    after: Option<hub_core::dm_history_share::DmHistoryShareCursor>,
    max_entries: u16,
) -> DmHistoryShareFrame {
    want_for(GRANT_ID, after, max_entries)
}

fn want(after: Option<hub_core::dm_history_share::DmHistoryShareCursor>) -> DmHistoryShareFrame {
    want_with(after, 1)
}

async fn expect_gone(
    friend: &TestDevice,
    requester: &TestDevice,
    grant: &SignedDmHistoryShareGrant,
) {
    let mut client = ShareClient::connect(requester, friend).await;
    client.send(&hello(grant)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_even_frame_is_skipped_before_hello_and_between_wants() {
    let requester = account(REQUESTER_WORDS, &[21]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[31]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    archive_message(&friend, requester.account, 2);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);
    let mut client = ShareClient::connect(&requester, &friend).await;

    // Before HELLO: an optional later frame changes nothing.
    client.send_raw(2, GRANT_ID, &[]).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let first = client.read().await;
    let DmHistorySharePayload::Page(first) = first.payload().unwrap() else {
        panic!("expected the first page");
    };
    assert_eq!(first.entries.len(), 1);
    assert!(!first.done);
    assert_eq!(
        first.entries.as_slice()[0].peer,
        requester.account,
        "the conversation is the requester's"
    );
    let next = first.next.expect("a page that is not done has a cursor");

    // Between two WANTs: the skipped frame neither ends the session nor moves the cursor.
    client.send_raw(2, GRANT_ID, &[]).await;
    client.send(&want(Some(next))).await;
    let second = client.read().await;
    let DmHistorySharePayload::Page(second) = second.payload().unwrap() else {
        panic!("expected the second page");
    };
    assert_eq!(second.entries.len(), 1);
    assert!(second.done);

    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cursor_past_the_grant_never_reads_messages_newer_than_until() {
    let requester = account(REQUESTER_WORDS, &[23]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[33]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let until = now.saturating_sub(10_000);
    archive_message_at(&friend, requester.account, 1, until - 10_000);
    archive_message_at(&friend, requester.account, 2, until + 1_000);
    archive_message_at(&friend, requester.account, 3, until + 2_000);
    let server = FriendServer::start(&friend);
    let grant = signed_grant_until(&friend, &requester, until);
    let mut client = ShareClient::connect(&requester, &friend).await;

    client.send(&hello(&grant)).await;
    client
        .send(&want_with(
            Some(hub_core::dm_history_share::DmHistoryShareCursor {
                created_at_ms: u64::MAX,
                seq: u64::MAX,
                app: None,
            }),
            64,
        ))
        .await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert_eq!(page.entries.len(), 1, "only the message at or before until");
    let message = match page.entries.as_slice()[0].decode().unwrap() {
        hub_core::dm_history::DecodedDmHistoryEntry::Message(message) => message,
        other => panic!("expected a message entry, got {other:?}"),
    };
    assert!(message.created_at_ms <= until);
    assert!(page.done);

    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pages_hold_whole_groups_up_to_the_entry_cap_and_end_done() {
    let requester = account(REQUESTER_WORDS, &[24]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[34]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let base = now.saturating_sub(1_000_000);
    for marker in 1..=70 {
        let created_at_ms = base + u64::from(marker);
        archive_message_at(&friend, requester.account, marker, created_at_ms);
        archive_edit_and_reactions(&friend, requester.account, marker, created_at_ms);
    }
    let server = FriendServer::start(&friend);
    let grant = signed_grant_until(&friend, &requester, now);
    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;

    let mut cursor = None;
    let mut delivery_ids = Vec::new();
    let mut page_sizes = Vec::new();
    loop {
        client.send(&want_with(cursor, 64)).await;
        let frame = client.read().await;
        let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
            panic!("expected a page");
        };
        assert!(
            page.entries.len() <= 64,
            "a page holds at most the entry cap"
        );
        let kinds = page
            .entries
            .as_slice()
            .iter()
            .map(|entry| entry.kind)
            .collect::<Vec<_>>();
        assert_eq!(kinds.len() % 4, 0, "whole four-entry groups only");
        for group in kinds.chunks(4) {
            assert_eq!(
                group,
                &[
                    hub_core::dm_history::DmHistoryEntryKind::MESSAGE,
                    hub_core::dm_history::DmHistoryEntryKind::EDIT,
                    hub_core::dm_history::DmHistoryEntryKind::REACTION,
                    hub_core::dm_history::DmHistoryEntryKind::REACTION,
                ]
            );
        }
        for entry in page.entries.as_slice() {
            if let hub_core::dm_history::DecodedDmHistoryEntry::Message(message) =
                entry.decode().unwrap()
            {
                delivery_ids.push(message.delivery_id);
            }
        }
        page_sizes.push(page.entries.len());
        if page.done {
            assert!(page.next.is_none());
            break;
        }
        cursor = page.next;
        assert!(cursor.is_some(), "a page that is not done names its cursor");
    }

    assert_eq!(page_sizes, vec![64, 64, 64, 64, 24]);
    assert_eq!(
        delivery_ids,
        (1..=70_u8)
            .rev()
            .map(|marker| hub_store::dm_id_fixtures::bound_id(friend.account, marker))
            .collect::<Vec<_>>(),
        "newest first, no gap and no duplicate"
    );

    drop(client);
    server.shutdown().await;
}

fn session_count(app: &HubApp) -> usize {
    app.dm_history_share_sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .len()
}

async fn wait_for_sessions(app: &HubApp, expected: usize) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while session_count(app) != expected {
        assert!(
            tokio::time::Instant::now() < deadline,
            "session count never reached {expected}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[test]
fn dropping_a_session_guard_frees_its_key() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let key = (
        AccountId::from_bytes([0x81; 32]),
        AccountId::from_bytes([0x82; 32]),
        [0x83; 16],
    );
    {
        let _guard = super::serve::SessionGuard::reserve(&app.dm_history_share_sessions, key)
            .expect("the first reservation is free");
        assert_eq!(session_count(&app), 1);
    }
    assert_eq!(session_count(&app), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unauthorized_second_session_is_gone_and_an_authorized_one_retries_later() {
    let requesters = account(REQUESTER_WORDS, &[29, 30]).await;
    let requester = &requesters[0];
    let other_device = &requesters[1];
    let friend = account(FRIEND_WORDS, &[39]).await.pop().unwrap();
    befriend(requester, &friend);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, requester, now);

    let mut first = ShareClient::connect(requester, &friend).await;
    first.send(&hello(&grant)).await;
    wait_for_sessions(&friend.app, 1).await;

    let mut unauthorized = ShareClient::connect(other_device, &friend).await;
    unauthorized.send(&hello(&grant)).await;
    assert_eq!(
        unauthorized.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    assert_eq!(session_count(&friend.app), 1);
    drop(unauthorized);

    let mut authorized = ShareClient::connect(requester, &friend).await;
    authorized.send(&hello(&grant)).await;
    assert_eq!(
        authorized.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::RETRY_LATER
    );
    drop(authorized);

    drop(first);
    wait_for_sessions(&friend.app, 0).await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_page_waits_for_a_responder_work_permit() {
    let requester = account(REQUESTER_WORDS, &[31]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[41]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);
    let held = friend
        .app
        .responder_work
        .hold_all_for_test(ResponderProtocol::DmHistoryShare);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(500), client.read())
            .await
            .is_err(),
        "the page waits while every share permit is held"
    );
    drop(held);
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert_eq!(page.entries.len(), 1);
    assert!(page.done);

    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_that_expires_between_pages_ends_gone() {
    let requester = account(REQUESTER_WORDS, &[32]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[42]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let until = now
        .saturating_sub(DM_HISTORY_SHARE_GRANT_LIFETIME_MS)
        .saturating_add(2_000);
    archive_message_at(&friend, requester.account, 1, until - 2_000);
    archive_message_at(&friend, requester.account, 2, until - 1_000);
    let server = FriendServer::start(&friend);
    let grant = signed_grant_until(&friend, &requester, until);
    let mut client = ShareClient::connect(&requester, &friend).await;

    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected the first page before the expiry");
    };
    assert!(!page.done);
    let cursor = page.next.expect("a first page has a cursor");

    tokio::time::sleep(Duration::from_millis(2_500)).await;
    client.send(&want_with(Some(cursor), 64)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );

    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_served_grant_is_gone_when_the_same_device_asks_again() {
    let requester = account(REQUESTER_WORDS, &[25]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[35]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert!(page.done);
    // A WANT after the done page ends the grant instead of building another page.
    client.send(&want(None)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, IncomingShareState::Served);
    drop(client);

    let mut again = ShareClient::connect(&requester, &friend).await;
    again.send(&hello(&grant)).await;
    assert_eq!(
        again.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    drop(again);

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_with_an_older_other_request_row_serves_a_newer_grant_once() {
    let requester = account(REQUESTER_WORDS, &[26]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[36]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    let now = now_ms();
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&IncomingShare {
            account_id: friend.account,
            peer_account_id: requester.account,
            request_id: [0x99; 16],
            days: 7,
            requester_device_id: hub_core::ids::DeviceId::from_bytes([0x66; 32]),
            requester_device_generation: 1,
            received_at_ms: now.saturating_sub(600_000),
            state: IncomingShareState::Pending,
            decided_at_ms: None,
            grant_expires_at_ms: None,
        })
        .unwrap();
    let server = FriendServer::start(&friend);
    let grant = signed_grant(&friend, &requester, now);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert!(page.done);
    client.send(&want(None)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.request_id, GRANT_ID);
    assert_eq!(row.requester_device_id, requester.device.device_id());
    assert_eq!(row.state, IncomingShareState::Served);
    drop(client);

    let mut again = ShareClient::connect(&requester, &friend).await;
    again.send(&hello(&grant)).await;
    assert_eq!(
        again.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    drop(again);

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_close_after_done_marks_the_grant_served() {
    let requester = account(REQUESTER_WORDS, &[27]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[37]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert!(page.done);
    client.finish_send();
    drop(client);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let state = friend
            .app
            .store()
            .dm_history_share_incoming(friend.account, requester.account)
            .unwrap()
            .map(|row| row.state);
        if state == Some(IncomingShareState::Served) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the clean close never marked the grant served"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_done_page_then_an_unknown_odd_frame_still_marks_the_grant_served() {
    let requester = account(REQUESTER_WORDS, &[85]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[86]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a done page");
    };
    assert!(page.done);
    client.send_raw(9, GRANT_ID, &[]).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::UNSUPPORTED
    );
    assert_eq!(
        friend
            .app
            .store()
            .dm_history_share_incoming(friend.account, requester.account)
            .unwrap()
            .unwrap()
            .state,
        IncomingShareState::Served
    );
    drop(client);

    expect_gone(&friend, &requester, &grant).await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_done_page_then_another_grants_want_still_marks_the_grant_served() {
    let requester = account(REQUESTER_WORDS, &[87]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[88]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a done page");
    };
    assert!(page.done);
    client.send(&want_for([0x99; 16], None, 1)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    assert_eq!(
        friend
            .app
            .store()
            .dm_history_share_incoming(friend.account, requester.account)
            .unwrap()
            .unwrap()
            .state,
        IncomingShareState::Served
    );
    drop(client);

    expect_gone(&friend, &requester, &grant).await;
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_during_a_transfer_ends_it_at_the_next_want_and_stays_stopped() {
    let requester = account(REQUESTER_WORDS, &[28]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[38]).await.pop().unwrap();
    befriend(&requester, &friend);
    archive_message(&friend, requester.account, 1);
    archive_message(&friend, requester.account, 2);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);

    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert!(!page.done);
    let cursor = page.next.expect("a first page has a cursor");

    super::stop(&friend.app, friend.account, requester.account, now).unwrap();
    client.send(&want_with(Some(cursor), 64)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, IncomingShareState::Stopped);
    drop(client);

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_siblings_earlier_stop_ends_a_serving_transfer() {
    let requester = account(REQUESTER_WORDS, &[82]).await.pop().unwrap();
    let friends = account(FRIEND_WORDS, &[83, 84]).await;
    let first = &friends[0];
    let second = &friends[1];
    befriend_all(&requester, &[first, second]);
    archive_message(first, requester.account, 1);
    archive_message(first, requester.account, 2);
    let server = FriendServer::start(first);
    let now = now_ms();
    let grant = signed_grant(first, &requester, now);
    // This device's row already carries a decision time ahead of the sibling's, as two
    // devices' skewed clocks can leave it. The sibling's earlier stop still wins.
    first
        .app
        .store()
        .put_dm_history_share_incoming(&IncomingShare {
            account_id: first.account,
            peer_account_id: requester.account,
            request_id: grant.unsigned.grant_id,
            days: 7,
            requester_device_id: requester.device.device_id(),
            requester_device_generation: requester.device.generation(),
            received_at_ms: now.saturating_sub(1_000),
            state: IncomingShareState::Pending,
            decided_at_ms: Some(now.saturating_add(10_000)),
            grant_expires_at_ms: None,
        })
        .unwrap();
    second
        .app
        .store()
        .put_dm_history_share_incoming(&IncomingShare {
            account_id: second.account,
            peer_account_id: requester.account,
            request_id: grant.unsigned.grant_id,
            days: 7,
            requester_device_id: requester.device.device_id(),
            requester_device_generation: requester.device.generation(),
            received_at_ms: now.saturating_sub(1_000),
            state: IncomingShareState::Approved,
            decided_at_ms: Some(now.saturating_add(5_000)),
            grant_expires_at_ms: Some(grant.unsigned.expires_at_ms),
        })
        .unwrap();

    let mut client = ShareClient::connect(&requester, first).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page");
    };
    assert!(!page.done);
    let cursor = page.next.expect("a first page has a cursor");

    let stopped = super::stop(
        &second.app,
        second.account,
        requester.account,
        now.saturating_sub(1_000),
    )
    .unwrap();
    assert_eq!(stopped.state, IncomingShareState::Stopped);
    assert!(
        first
            .app
            .store()
            .admit_dm_history_share_decision(
                first.account,
                requester.account,
                &DmHistoryShareDecision {
                    request_id: grant.unsigned.grant_id,
                    decision: DmHistoryShareDecisionCode::STOPPED,
                    decided_at_ms: now.saturating_sub(1_000),
                    ext: Default::default(),
                },
            )
            .unwrap()
    );

    client.send(&want_with(Some(cursor), 64)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    assert_eq!(
        first
            .app
            .store()
            .dm_history_share_incoming(first.account, requester.account)
            .unwrap()
            .unwrap()
            .state,
        IncomingShareState::Stopped
    );
    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_range_serves_only_its_window_newest_first() {
    let requester = account(REQUESTER_WORDS, &[34]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[45]).await.pop().unwrap();
    befriend(&requester, &friend);
    let day = 86_400_000_u64;
    let base = now_ms();
    archive_message_at(&friend, requester.account, 1, base - 100 * day);
    archive_message_at(&friend, requester.account, 2, base - 60 * day);
    archive_message_at(&friend, requester.account, 3, base - 20 * day);
    archive_message_at(&friend, requester.account, 4, base - 3 * day);
    let server = FriendServer::start(&friend);

    for (index, (days, expected)) in [
        (7_u32, vec![4_u8]),
        (30, vec![4, 3]),
        (90, vec![4, 3, 2]),
        (0, vec![4, 3, 2, 1]),
    ]
    .into_iter()
    .enumerate()
    {
        let until = now_ms();
        let since = super::grant_since_ms(days, until);
        let grant_id = [0x60 + u8::try_from(index).unwrap(); 16];
        let grant = signed_grant_range(&friend, &requester, grant_id, since, until);
        let mut client = ShareClient::connect(&requester, &friend).await;
        client.send(&hello(&grant)).await;
        client.send(&want_for(grant_id, None, 64)).await;
        let frame = client.read().await;
        let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
            panic!("expected a page for {days} days");
        };
        assert!(page.done, "{days} days");
        let delivery_ids = page
            .entries
            .as_slice()
            .iter()
            .filter_map(|entry| match entry.decode().unwrap() {
                hub_core::dm_history::DecodedDmHistoryEntry::Message(message) => {
                    Some(message.delivery_id)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            delivery_ids,
            expected
                .into_iter()
                .map(|marker| hub_store::dm_id_fixtures::bound_id(friend.account, marker))
                .collect::<Vec<_>>(),
            "{days} days, newest first"
        );
        // A WANT after done marks the grant served before the next range's grant.
        client.send(&want_for(grant_id, None, 64)).await;
        assert_eq!(
            client.read_close().await.code,
            hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
        );
        drop(client);
    }

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_refused_grant_is_answered_gone() {
    let requester = account(REQUESTER_WORDS, &[35]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[46]).await.pop().unwrap();
    befriend(&requester, &friend);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let base = signed_grant(&friend, &requester, now);

    let mut wrong_device = base.clone();
    wrong_device.unsigned.requester_device_id = hub_core::ids::DeviceId::from_bytes([0x77; 32]);
    wrong_device.unsigned.requester_device_generation = 9;
    expect_gone(&friend, &requester, &resign(&friend, wrong_device.unsigned)).await;

    let mut wrong_account = base.clone();
    wrong_account.unsigned.requester_account_id = AccountId::from_bytes([0x77; 32]);
    expect_gone(
        &friend,
        &requester,
        &resign(&friend, wrong_account.unsigned),
    )
    .await;

    let expired = signed_grant_until(
        &friend,
        &requester,
        now.saturating_sub(DM_HISTORY_SHARE_GRANT_LIFETIME_MS + 86_400_000),
    );
    expect_gone(&friend, &requester, &expired).await;

    let mut bad_signature = base.clone();
    bad_signature.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    expect_gone(&friend, &requester, &bad_signature).await;

    let outsider = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x91)).unwrap();
    let mut removed_signer = base.unsigned.clone();
    removed_signer.signer_device_id = outsider.device_id();
    removed_signer.signer_device_generation = outsider.generation();
    let removed_signer = outsider
        .sign_dm_history_share_grant(removed_signer)
        .unwrap();
    expect_gone(&friend, &requester, &removed_signer).await;

    for state in [
        IncomingShareState::Served,
        IncomingShareState::Stopped,
        IncomingShareState::Declined,
    ] {
        friend
            .app
            .store()
            .put_dm_history_share_incoming(&IncomingShare {
                account_id: friend.account,
                peer_account_id: requester.account,
                request_id: GRANT_ID,
                days: 7,
                requester_device_id: requester.device.device_id(),
                requester_device_generation: requester.device.generation(),
                received_at_ms: now,
                state,
                decided_at_ms: Some(now),
                grant_expires_at_ms: Some(now + 1_000),
            })
            .unwrap();
        expect_gone(&friend, &requester, &base).await;
    }

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_friend_device_that_never_saw_the_request_serves() {
    let requester = account(REQUESTER_WORDS, &[36]).await.pop().unwrap();
    let friends = account(FRIEND_WORDS, &[47, 48]).await;
    let first = &friends[0];
    let second = &friends[1];
    befriend_all(&requester, &[first, second]);
    archive_message(second, requester.account, 1);
    let server = FriendServer::start(second);
    let now = now_ms();
    let grant = signed_grant(second, &requester, now);

    let mut client = ShareClient::connect(&requester, second).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a page from the second device");
    };
    assert_eq!(page.entries.len(), 1);
    assert!(page.done);
    assert!(
        first
            .app
            .store()
            .dm_history_share_incoming(first.account, requester.account)
            .unwrap()
            .is_none(),
        "the first device never saw the request either"
    );

    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocking_or_unfriending_mid_transfer_ends_the_next_page_gone() {
    for unfriend in [false, true] {
        let requester = account(REQUESTER_WORDS, &[37]).await.pop().unwrap();
        let friend = account(FRIEND_WORDS, &[49]).await.pop().unwrap();
        befriend(&requester, &friend);
        archive_message(&friend, requester.account, 1);
        archive_message(&friend, requester.account, 2);
        let server = FriendServer::start(&friend);
        let now = now_ms();
        let grant = signed_grant(&friend, &requester, now);
        let mut client = ShareClient::connect(&requester, &friend).await;
        client.send(&hello(&grant)).await;
        client.send(&want(None)).await;
        let frame = client.read().await;
        let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
            panic!("expected a first page");
        };
        assert!(!page.done);
        let cursor = page.next.expect("a first page has a cursor");
        friend
            .app
            .store()
            .put_dm_history_share_outgoing(&OutgoingShare {
                account_id: friend.account,
                peer_account_id: requester.account,
                request_id: [0x8c; 16],
                days: 7,
                asked_at_ms: now,
                state: OutgoingShareState::Asked,
                grant: None,
                server_device_id: None,
                cursor: None,
                imported: 0,
                estimate: None,
            })
            .unwrap();
        if unfriend {
            friend
                .app
                .friend_private_decisions()
                .remove_friend(&friend.device, requester.account, now)
                .unwrap();
        } else {
            friend
                .app
                .friend_private_decisions()
                .block(&friend.device, requester.account, now)
                .unwrap();
        }
        friend.app.rebuild_account_view(friend.account).unwrap();

        client.send(&want_with(Some(cursor), 64)).await;
        assert_eq!(
            client.read_close().await.code,
            hub_core::dm_history_share::DmHistoryShareCloseCode::GONE,
            "unfriend = {unfriend}"
        );
        assert!(
            friend
                .app
                .store()
                .dm_history_share_incoming(friend.account, requester.account)
                .unwrap()
                .is_none()
        );
        assert!(
            friend
                .app
                .store()
                .dm_history_share_outgoing(friend.account, requester.account)
                .unwrap()
                .is_none()
        );
        drop(client);
        server.shutdown().await;
    }
}

/// The requester's account revokes `requester`'s device, and the friend learns the new manifest.
fn remove_requesting_device(requester: &TestDevice, friend: &TestDevice) {
    let root = AccountMnemonic::import(REQUESTER_WORDS)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let before = requester
        .app
        .current_manifest_authority(requester.account)
        .unwrap();
    let heads = before
        .manifest()
        .id_body
        .governance_heads
        .as_slice()
        .to_vec();
    let revoked = root
        .revoke_device(
            requester.device.device_id(),
            requester.device.generation(),
            0,
            None,
            GovernanceRefs::new(heads.clone()).unwrap(),
            1,
        )
        .unwrap();
    requester
        .app
        .store()
        .governance()
        .append(&revoked, &heads)
        .unwrap();
    let descriptor = AccountDocumentDescriptor::account_core(requester.account).unwrap();
    requester
        .app
        .rebuild_account(requester.account, &[descriptor.body])
        .unwrap();
    requester
        .app
        .rebuild_account_view(requester.account)
        .unwrap();
    let current = requester
        .app
        .current_manifest_authority(requester.account)
        .unwrap();
    crate::friend_test_support::install_peer_authority(
        &friend.app,
        requester.account,
        current.operations(),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_the_requesting_device_mid_transfer_ends_the_next_page_gone() {
    let requesters = account(REQUESTER_WORDS, &[78, 79]).await;
    let requester = &requesters[0];
    let friend = account(FRIEND_WORDS, &[80]).await.pop().unwrap();
    befriend(requester, &friend);
    archive_message(&friend, requester.account, 1);
    archive_message(&friend, requester.account, 2);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, requester, now);
    let mut client = ShareClient::connect(requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send(&want(None)).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Page(page) = frame.payload().unwrap() else {
        panic!("expected a first page");
    };
    assert!(!page.done);
    let cursor = page.next.expect("a first page has a cursor");

    remove_requesting_device(requester, &friend);

    client.send(&want_with(Some(cursor), 64)).await;
    assert_eq!(
        client.read_close().await.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::GONE
    );
    drop(client);
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_flood_guard_runs_only_after_the_gates() {
    let sender = account(STRANGER_WORDS, &[51]).await.pop().unwrap();
    let recipient = account(FRIEND_WORDS, &[52]).await.pop().unwrap();
    befriend(&sender, &recipient);
    let now = now_ms();

    let delivery = queue_share_request(&sender, &recipient, [0x11; 16], 7, now, 51);
    assert!(
        deliver_share_request_with(&sender, &recipient, &delivery, now, |body| {
            body.packet.device_signature = Ed25519Signature::from_bytes([0; 64]);
        })
        .is_err(),
        "a bad signature is refused"
    );
    assert!(
        !recipient
            .app
            .dm_history_share_rate
            .is_spent_for_test(recipient.account, sender.account),
        "the signature gate runs before the guard"
    );

    let delivery = queue_share_request(&sender, &recipient, [0x12; 16], 7, now + 1, 52);
    recipient
        .app
        .friend_private_decisions()
        .remove_friend(&recipient.device, sender.account, now + 1)
        .unwrap();
    recipient
        .app
        .rebuild_account_view(recipient.account)
        .unwrap();
    assert!(
        deliver_share_request(&sender, &recipient, &delivery, now + 1).is_err(),
        "a non-contact is refused at the contact gate"
    );
    assert!(
        !recipient
            .app
            .dm_history_share_rate
            .is_spent_for_test(recipient.account, sender.account),
        "the contact gate runs before the guard"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_requests_in_a_minute_leave_one_row_and_one_prompt() {
    let requester = account(REQUESTER_WORDS, &[53]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[54]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    for index in 0..20 {
        let marker = u8::try_from(index + 1).unwrap();
        let delivery = queue_share_request(
            &requester,
            &friend,
            [marker; 16],
            7,
            now + u64::from(marker),
            60 + marker,
        );
        deliver_share_request(&requester, &friend, &delivery, now + u64::from(marker)).unwrap();
    }
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(
        row.request_id, [1; 16],
        "the first request owns the one row"
    );
    assert_eq!(row.state, IncomingShareState::Pending);
    assert!(super::prompt_is_live(&row, now + 1_000));
    assert!(
        friend
            .app
            .dm_history_share_rate
            .is_spent_for_test(friend.account, requester.account)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_malformed_share_request_is_receipted_without_a_row() {
    let requester = account(REQUESTER_WORDS, &[72]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[73]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let delivery = queue_share_payload(
        &requester,
        &friend,
        DM_HISTORY_SHARE_REQUEST_CONTENT_TYPE,
        b"not a request",
        now,
        None,
        74,
    );
    deliver_share_request(&requester, &friend, &delivery, now).unwrap();
    assert!(
        friend
            .app
            .store()
            .dm_history_share_incoming(friend.account, requester.account)
            .unwrap()
            .is_none(),
        "a malformed request receipts and leaves no row"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_grant_row_commits_with_its_receipt() {
    let requester = account(REQUESTER_WORDS, &[76]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[77]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let request_id = [0x92; 16];
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&OutgoingShare {
            account_id: requester.account,
            peer_account_id: friend.account,
            request_id,
            days: 7,
            asked_at_ms: now,
            state: OutgoingShareState::Asked,
            grant: None,
            server_device_id: None,
            cursor: None,
            imported: 0,
            estimate: None,
        })
        .unwrap();
    let grant = signed_grant_range(&friend, &requester, request_id, 0, now);
    let expires_at_ms = grant.unsigned.expires_at_ms;
    let plaintext = encode_canonical_body(&DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant,
        estimated_entries: 9,
        ext: Default::default(),
    })
    .unwrap();
    let delivery = queue_share_payload(
        &friend,
        &requester,
        DM_HISTORY_SHARE_GRANT_CONTENT_TYPE,
        &plaintext,
        now,
        Some(expires_at_ms),
        75,
    );
    deliver_share_request(&friend, &requester, &delivery, now).unwrap();
    let row = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutgoingShareState::Getting);
    assert_eq!(row.estimate, Some(9));
    assert!(
        row.grant.is_some(),
        "the grant row committed with the receipt"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_signed_by_a_removed_device_is_dropped_and_the_row_stays_asked() {
    let requester = account(REQUESTER_WORDS, &[55]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[56]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let grant_id = [0x88; 16];
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&OutgoingShare {
            account_id: requester.account,
            peer_account_id: friend.account,
            request_id: grant_id,
            days: 7,
            asked_at_ms: now,
            state: OutgoingShareState::Asked,
            grant: None,
            server_device_id: None,
            cursor: None,
            imported: 0,
            estimate: None,
        })
        .unwrap();
    let removed = DeviceKeyBundle::generate(1, &mut PatternEntropy(0x92)).unwrap();
    let grant = removed
        .sign_dm_history_share_grant(DmHistoryShareGrantUnsigned {
            version: WireVersion::new(),
            grant_id,
            owner_account_id: friend.account,
            signer_device_id: removed.device_id(),
            signer_device_generation: removed.generation(),
            requester_account_id: requester.account,
            requester_device_id: requester.device.device_id(),
            requester_device_generation: requester.device.generation(),
            since_ms: 0,
            until_ms: now,
            issued_at_ms: now,
            expires_at_ms: now + DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
            ext: Default::default(),
        })
        .unwrap();
    let packet = DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant,
        estimated_entries: 0,
        ext: Default::default(),
    };
    let plaintext = encode_canonical_body(&packet).unwrap();

    let outcome = super::plan_grant(
        &requester.app,
        requester.account,
        requester.device.device_id(),
        requester.device.generation(),
        friend.account,
        friend.authority().manifest(),
        &plaintext,
        now,
    )
    .unwrap();
    assert_eq!(outcome, super::GrantOutcome::Dropped);
    let row = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutgoingShareState::Asked);
    assert!(row.grant.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approving_for_a_requester_generation_not_in_the_manifest_is_refused() {
    let requester = account(REQUESTER_WORDS, &[57]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[58]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let request_id = [0x8a; 16];
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&IncomingShare {
            account_id: friend.account,
            peer_account_id: requester.account,
            request_id,
            days: 7,
            requester_device_id: requester.device.device_id(),
            requester_device_generation: requester.device.generation() + 1,
            received_at_ms: now,
            state: IncomingShareState::Pending,
            decided_at_ms: None,
            grant_expires_at_ms: None,
        })
        .unwrap();
    let error = super::approve(
        &friend.app,
        &friend.device,
        friend.account,
        friend.endpoint_id(),
        requester.account,
        request_id,
        now,
        &mut PatternEntropy(0x70),
    )
    .unwrap_err();
    assert!(matches!(error, super::DmHistoryShareError::Gone));
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, IncomingShareState::Pending);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_decline_writes_its_row_and_decision_together() {
    let requester = account(REQUESTER_WORDS, &[59]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[60]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let request_id = [0x8b; 16];
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&IncomingShare {
            account_id: friend.account,
            peer_account_id: requester.account,
            request_id,
            days: 7,
            requester_device_id: requester.device.device_id(),
            requester_device_generation: requester.device.generation(),
            received_at_ms: now,
            state: IncomingShareState::Pending,
            decided_at_ms: None,
            grant_expires_at_ms: None,
        })
        .unwrap();
    let before = friend
        .app
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;
    super::decline(
        &friend.app,
        friend.account,
        requester.account,
        request_id,
        now,
    )
    .unwrap();
    let after = friend
        .app
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;
    assert_eq!(after, before + 1, "the decision log entry committed");
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, IncomingShareState::Declined);
}

fn pending_share_row(
    friend: &TestDevice,
    requester: &TestDevice,
    request_id: [u8; 16],
    now: u64,
) -> IncomingShare {
    IncomingShare {
        account_id: friend.account,
        peer_account_id: requester.account,
        request_id,
        days: 7,
        requester_device_id: requester.device.device_id(),
        requester_device_generation: requester.device.generation(),
        received_at_ms: now,
        state: IncomingShareState::Pending,
        decided_at_ms: None,
        grant_expires_at_ms: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_approval_commits_its_row_decision_and_grant_together() {
    let requester = account(REQUESTER_WORDS, &[68]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[69]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let request_id = [0x8f; 16];
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&pending_share_row(&friend, &requester, request_id, now))
        .unwrap();
    let before = friend
        .app
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;

    let row = super::approve(
        &friend.app,
        &friend.device,
        friend.account,
        friend.endpoint_id(),
        requester.account,
        request_id,
        now,
        &mut PatternEntropy(0x73),
    )
    .unwrap();

    assert_eq!(row.state, IncomingShareState::Approved);
    assert_eq!(row.request_id, request_id);
    let after = friend
        .app
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;
    assert_eq!(after, before + 1, "the decision log entry committed");
    let (pending, _) = friend
        .app
        .store()
        .outbox()
        .pending_account_page(friend.account, None, 10)
        .unwrap();
    let grants = pending
        .iter()
        .filter(|delivery| {
            delivery.envelope.content_type.as_str()
                == hub_core::dm_history_share::DM_HISTORY_SHARE_GRANT_CONTENT_TYPE
        })
        .collect::<Vec<_>>();
    assert_eq!(grants.len(), 1, "the grant packet committed");
    assert_eq!(grants[0].envelope.to_account, requester.account);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_approval_that_loses_its_pending_row_commits_nothing() {
    let requester = account(REQUESTER_WORDS, &[70]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[71]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let request_id = [0x90; 16];
    let pending = pending_share_row(&friend, &requester, request_id, now);
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&pending)
        .unwrap();
    let before = friend
        .app
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;
    let mut declined = pending;
    declined.state = IncomingShareState::Declined;
    declined.decided_at_ms = Some(now + 1);
    crate::friend_test_hooks::set_before_generic_enqueue_hook(
        &friend.app,
        Box::new(move |app| {
            app.store()
                .put_dm_history_share_incoming(&declined)
                .unwrap();
        }),
    );

    let error = super::approve(
        &friend.app,
        &friend.device,
        friend.account,
        friend.endpoint_id(),
        requester.account,
        request_id,
        now,
        &mut PatternEntropy(0x74),
    )
    .unwrap_err();
    assert!(matches!(error, super::DmHistoryShareError::Authoring(_)));
    let after = friend
        .app
        .store()
        .message_archive()
        .history_log()
        .unwrap()
        .1;
    assert_eq!(after, before, "the losing approval wrote no decision");
    let (pending, _) = friend
        .app
        .store()
        .outbox()
        .pending_account_page(friend.account, None, 10)
        .unwrap();
    assert!(
        pending.iter().all(|delivery| {
            delivery.envelope.content_type.as_str()
                != hub_core::dm_history_share::DM_HISTORY_SHARE_GRANT_CONTENT_TYPE
        }),
        "the losing approval sent no grant"
    );
    let row = friend
        .app
        .store()
        .dm_history_share_incoming(friend.account, requester.account)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, IncomingShareState::Declined);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_for_another_device_needs_the_matching_generation() {
    let requesters = account(REQUESTER_WORDS, &[63, 64]).await;
    let local = &requesters[0];
    let other = &requesters[1];
    let friend = account(FRIEND_WORDS, &[65]).await.pop().unwrap();
    let now = now_ms();
    let grant = friend
        .device
        .sign_dm_history_share_grant(DmHistoryShareGrantUnsigned {
            version: WireVersion::new(),
            grant_id: [0x8e; 16],
            owner_account_id: friend.account,
            signer_device_id: friend.device.device_id(),
            signer_device_generation: friend.device.generation(),
            requester_account_id: local.account,
            requester_device_id: other.device.device_id(),
            requester_device_generation: other.device.generation() + 1,
            since_ms: 0,
            until_ms: now,
            issued_at_ms: now,
            expires_at_ms: now + DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
            ext: Default::default(),
        })
        .unwrap();
    let plaintext = encode_canonical_body(&DmHistoryShareGrantPacket {
        version: WireVersion::new(),
        grant,
        estimated_entries: 0,
        ext: Default::default(),
    })
    .unwrap();
    let outcome = super::plan_grant(
        &local.app,
        local.account,
        local.device.device_id(),
        local.device.generation(),
        friend.account,
        friend.authority().manifest(),
        &plaintext,
        now,
    )
    .unwrap();
    assert_eq!(outcome, super::GrantOutcome::Dropped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unanswered_ask_expires_after_seven_days_and_no_longer_refuses() {
    let requester = account(REQUESTER_WORDS, &[61]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[62]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let old_id = [0x8d; 16];
    requester
        .app
        .store()
        .put_dm_history_share_outgoing(&OutgoingShare {
            account_id: requester.account,
            peer_account_id: friend.account,
            request_id: old_id,
            days: 7,
            asked_at_ms: now.saturating_sub(super::ASK_LIFETIME_MS + 1),
            state: OutgoingShareState::Asked,
            grant: None,
            server_device_id: None,
            cursor: None,
            imported: 0,
            estimate: None,
        })
        .unwrap();
    let old = requester
        .app
        .store()
        .dm_history_share_outgoing(requester.account, friend.account)
        .unwrap()
        .unwrap();
    assert_eq!(
        super::outgoing_state_at(&old, now),
        OutgoingShareState::Expired
    );

    let new = super::ask(
        &requester.app,
        &requester.device,
        requester.account,
        friend.account,
        7,
        now,
        &mut PatternEntropy(0x71),
    )
    .unwrap();
    assert_eq!(new.state, OutgoingShareState::Asked);
    assert_ne!(new.request_id, old_id);

    let error = super::ask(
        &requester.app,
        &requester.device,
        requester.account,
        friend.account,
        7,
        now + 1,
        &mut PatternEntropy(0x72),
    )
    .unwrap_err();
    assert!(matches!(error, super::DmHistoryShareError::Pending));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_odd_frame_is_answered_unsupported() {
    let requester = account(REQUESTER_WORDS, &[22]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[32]).await.pop().unwrap();
    befriend(&requester, &friend);
    let server = FriendServer::start(&friend);
    let now = now_ms();
    let grant = signed_grant(&friend, &requester, now);

    // A required kind this build does not know, after HELLO.
    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send(&hello(&grant)).await;
    client.send_raw(9, GRANT_ID, &[]).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Close(close) = frame.payload().unwrap() else {
        panic!("expected CLOSE");
    };
    assert_eq!(
        close.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::UNSUPPORTED
    );
    drop(client);

    // The same refusal for the first frame, before any HELLO.
    let mut client = ShareClient::connect(&requester, &friend).await;
    client.send_raw(9, GRANT_ID, &[]).await;
    let frame = client.read().await;
    let DmHistorySharePayload::Close(close) = frame.payload().unwrap() else {
        panic!("expected CLOSE");
    };
    assert_eq!(
        close.code,
        hub_core::dm_history_share::DmHistoryShareCloseCode::UNSUPPORTED
    );
    drop(client);

    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn skipped_frames_do_not_restart_the_handshake_deadline() {
    let requester = account(REQUESTER_WORDS, &[66]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[67]).await.pop().unwrap();
    befriend(&requester, &friend);
    let server = FriendServer::start(&friend);
    let ShareClient { mut send, mut recv } = ShareClient::connect(&requester, &friend).await;
    let sender = tokio::spawn(async move {
        for _ in 0..12 {
            let body = raw_frame_body(2, GRANT_ID, &[]);
            if write_frame(
                send.send_mut(),
                MessageType::DmHistoryShare,
                &body,
                FRAME_TIMEOUT,
            )
            .await
            .is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    let started = tokio::time::Instant::now();
    let read = read_frame(
        recv.recv_mut(),
        &[MessageType::DmHistoryShare],
        Duration::from_secs(15),
    )
    .await;
    let elapsed = started.elapsed();
    assert!(read.is_err(), "the server closes at the handshake deadline");
    assert!(
        elapsed >= Duration::from_secs(9),
        "closed before the handshake deadline: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(13),
        "a skipped frame restarted the handshake deadline: {elapsed:?}"
    );
    assert!(
        friend
            .app
            .store()
            .dm_history_share_incoming(friend.account, requester.account)
            .unwrap()
            .is_none(),
        "the handshake never reached authorize"
    );
    sender.abort();
    server.shutdown().await;
}

/// A DM app instance `creator` started on the message `marker`, as `owner`'s device holds it
/// in its conversation with `peer`.
fn dm_app(
    owner: &TestDevice,
    peer: AccountId,
    creator: AccountId,
    marker: u8,
    created_at_ms: u64,
) -> [u8; 16] {
    let salt = [marker; 32];
    let other = if creator == owner.account {
        peer
    } else {
        owner.account
    };
    let instance = hub_core::webxdc::dm_instance_id(creator, other, &salt);
    let record = hub_store::WebxdcInstance {
        account: owner.account,
        instance,
        created_by: creator,
        place: hub_store::WebxdcPlace::Dm {
            peer,
            // A1: the message's id is bound to its author, as `archive_message_at` binds it.
            message_delivery_id: hub_store::dm_id_fixtures::bound_id_with_salt(
                creator,
                [marker; 16],
            ),
        },
        salt,
        manifest_name: "Board".to_owned(),
        icon_hash: None,
        bundle_hash: [0x12; 32],
        bundle: hub_store::WebxdcBundleRef {
            content_id: hub_core::ids::ContentId::from_bytes([0x13; 32]),
            ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([0x14; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "app.xdc".to_owned(),
            media_type: "application/x-webxdc".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms,
        mode: Default::default(),
    };
    assert!(
        owner
            .app
            .store()
            .webxdc_state()
            .insert_instance(
                &hub_crypto::WebxdcStorageKey::for_device(&owner.device),
                &record,
            )
            .unwrap()
    );
    instance
}

/// Yapps lane 2: a share serves one app's 5,000 updates across pages, after its message and
/// before any older message, and the message paging never cuts them off: every update comes
/// once, with its author, and the requester keeps every one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_delivers_five_thousand_updates_of_one_app_across_pages() {
    let requester = account(REQUESTER_WORDS, &[27]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[37]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let base = now.saturating_sub(10_000_000);
    // An older plain message, the app's message, then a newer plain message.
    archive_message_at(&friend, requester.account, 1, base);
    archive_message_at(&friend, requester.account, 2, base + 10);
    archive_message_at(&friend, requester.account, 3, base + 20);
    let instance = dm_app(&friend, requester.account, friend.account, 2, base + 10);
    let key = hub_crypto::WebxdcStorageKey::for_device(&friend.device);
    for serial in 1..=5_000_u64 {
        let signed_at_ms =
            base + 10 + serial * hub_core::webxdc_records::APP_UPDATE_PACE.spacing_ms;
        assert!(matches!(
            friend
                .app
                .store()
                .webxdc_state()
                .append_update(
                    &key,
                    friend.account,
                    &instance,
                    friend.account,
                    friend.device.device_id(),
                    serial,
                    format!(r#"{{"n":{serial}}}"#).into_bytes(),
                    String::new(),
                    Vec::new(),
                    signed_at_ms,
                    None,
                )
                .unwrap(),
            hub_store::WebxdcUpdateOutcome::Inserted { .. }
        ));
    }
    // The requester holds the same app (its own copy of the message's instance).
    let requester_instance = dm_app(&requester, friend.account, friend.account, 2, base + 10);
    assert_eq!(requester_instance, instance);
    let grant = signed_grant_until(&friend, &requester, now);
    let identity = requester.app.store().local_identity().unwrap().unwrap();

    let mut cursor = None;
    let mut messages = Vec::new();
    let mut serials = Vec::new();
    let mut pages = 0;
    loop {
        let page = super::serve::page(
            &friend.app,
            friend.account,
            &friend.device,
            &grant,
            &DmHistoryShareWant {
                after: cursor,
                max_entries: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
        pages += 1;
        assert!(pages < 1_000, "the share ends");
        for entry in page.entries.as_slice() {
            match entry.decode().unwrap() {
                hub_core::dm_history::DecodedDmHistoryEntry::Message(message) => {
                    messages.push(message.delivery_id);
                }
                hub_core::dm_history::DecodedDmHistoryEntry::AppUpdate(update) => {
                    assert_eq!(update.author_account, friend.account);
                    serials.push(update.update().unwrap().serial);
                }
                other => panic!("unexpected entry {other:?}"),
            }
            crate::dm_history::admission::apply_friend_entry(
                &requester.app,
                identity,
                &requester.device,
                &grant,
                entry,
            )
            .await
            .unwrap();
        }
        if page.done {
            break;
        }
        let next = page.next.expect("a page that is not done names its cursor");
        if let Some(after) = cursor {
            assert!(next.moves_past(after), "every page moves on");
        }
        cursor = Some(next);
    }
    assert_eq!(
        messages,
        [3_u8, 2, 1].map(|marker| hub_store::dm_id_fixtures::bound_id_with_salt(
            friend.account,
            [marker; 16]
        )),
        "newest first"
    );
    assert_eq!(
        serials,
        (1..=5_000).collect::<Vec<_>>(),
        "every update once, oldest first"
    );
    assert!(pages > 5_000 / 64, "the updates span many pages");
    let held = requester
        .app
        .store()
        .webxdc_state()
        .updates(
            &hub_crypto::WebxdcStorageKey::for_device(&requester.device),
            requester.account,
            &instance,
            0,
            hub_core::webxdc::WEBXDC_UPDATE_PAGE,
        )
        .unwrap();
    assert_eq!(
        held.len(),
        2_000,
        "a full first page of the requester's copy"
    );
    let mut count = 0;
    let mut after = 0;
    loop {
        let page = requester
            .app
            .store()
            .webxdc_state()
            .updates(
                &hub_crypto::WebxdcStorageKey::for_device(&requester.device),
                requester.account,
                &instance,
                after,
                hub_core::webxdc::WEBXDC_UPDATE_PAGE,
            )
            .unwrap();
        let Some(last) = page.last() else {
            break;
        };
        after = last.local_serial;
        count += page.len();
        assert!(
            page.iter()
                .all(|update| update.author_account == friend.account)
        );
    }
    assert_eq!(count, 5_000, "the requester keeps every update");
}

/// A prompt shows only while Send can answer it: not past its seven days, and not once the friend
/// has removed the device that asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prompt_stands_only_while_it_can_be_approved() {
    let requesters = account(REQUESTER_WORDS, &[90, 91]).await;
    let requester = &requesters[0];
    let friend = account(FRIEND_WORDS, &[92]).await.pop().unwrap();
    befriend(requester, &friend);
    let now = now_ms();
    let row = pending_share_row(&friend, requester, [0x90; 16], now);
    assert!(super::prompt_stands(&friend.app, &row, now).unwrap());
    assert!(!super::prompt_stands(&friend.app, &row, now + super::PROMPT_LIFETIME_MS).unwrap());
    remove_requesting_device(requester, &friend);
    assert!(!super::prompt_stands(&friend.app, &row, now).unwrap());
}

/// A request left by a removed device does not hold back the next device's request, while one of
/// a standing device still does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_devices_request_makes_way_for_the_next_devices() {
    let requesters = account(REQUESTER_WORDS, &[93, 94]).await;
    let friend = account(FRIEND_WORDS, &[95]).await.pop().unwrap();
    befriend(&requesters[0], &friend);
    let now = now_ms();
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&pending_share_row(&friend, &requesters[0], [0x91; 16], now))
        .unwrap();
    let ask = encode_canonical_body(&hub_core::dm_history_share::DmHistoryShareRequest {
        version: WireVersion::new(),
        request_id: [0x92; 16],
        days: 30,
        ext: Default::default(),
    })
    .unwrap();
    let plan = || {
        super::plan_request(
            &friend.app,
            friend.account,
            requesters[1].account,
            requesters[1].device.device_id(),
            requesters[1].device.generation(),
            &ask,
            now + 1,
        )
        .unwrap()
    };
    assert!(plan().is_none(), "a standing device's request still blocks");
    remove_requesting_device(&requesters[0], &friend);
    let planned = plan().expect("the removed device's request no longer blocks");
    assert_eq!(planned.request_id, [0x92; 16]);
    assert!(
        friend
            .app
            .store()
            .dm_history_share_incoming(friend.account, requesters[1].account)
            .unwrap()
            .is_none(),
        "the old row is gone, so the receipt's own check lets the new one in"
    );
}

/// A standing friendship whose stored acceptance is missing here (a device paired later) does not
/// refuse a request the person approves now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_approval_does_not_need_the_friendships_stored_acceptance() {
    let requester = account(REQUESTER_WORDS, &[96]).await.pop().unwrap();
    let friend = account(FRIEND_WORDS, &[97]).await.pop().unwrap();
    befriend(&requester, &friend);
    let now = now_ms();
    let request_id = [0x93; 16];
    friend
        .app
        .store()
        .put_dm_history_share_incoming(&pending_share_row(&friend, &requester, request_id, now))
        .unwrap();
    for (event_id, _) in crate::relationship_authoring::standing_friendships(
        &friend.app,
        friend.account,
        requester.account,
    )
    .unwrap()
    {
        friend
            .app
            .store()
            .relationships()
            .remove_event_for_test(friend.account, event_id)
            .unwrap();
    }
    assert!(
        !super::grant_after_friendship(&friend.app, friend.account, requester.account, now)
            .unwrap()
    );
    let row = super::approve(
        &friend.app,
        &friend.device,
        friend.account,
        friend.endpoint_id(),
        requester.account,
        request_id,
        now,
        &mut PatternEntropy(0x74),
    )
    .unwrap();
    assert_eq!(row.state, IncomingShareState::Approved);
}
