//! The DM generator: an account with one accepted friend and DM history,
//! sent and received through the same public paths the app's own
//! integration tests use (`crates/hub-app/tests/message_history.rs` and
//! `support/content_friend.rs`): a sent DM is queued for delivery
//! (`FriendPacketAuthoring::enqueue`), a received one goes through friend
//! packet ingress from a live, authenticated local transport peer.
//!
//! Both accounts come from fixed mnemonics, so every run builds the same
//! pair of accounts; the local one holds a real password vault, which a
//! start unlocks.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use hub_app::{FriendPacketIngress, FriendRequestIngress, HubApp};
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    friend::{
        FRIEND_REQUEST_CONTENT_TYPE, FriendDisplayName, FriendPacketBody, FriendRequestBody,
        FriendRequestPayload,
    },
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DeviceManifest, DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof,
        ManifestProofBytes, RelayUrls,
    },
    packet::PacketEnvelope,
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, RelationshipLaneEvents, RelationshipLaneProof,
        derive_relationship_event_id,
    },
    relationship_proof::RelationshipLaneProofCarrier,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactAuthorityPageSequence, ArtifactSubject, CurrentCarriageProofUnsigned,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::{
        ContentType, FriendSubmissionSecret, PacketKind, PayloadClass, RelationshipEventKind,
        WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, PacketMetadata, RootSigningKey,
    VaultPassword, VaultRecord, encrypt_packet,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, FriendControlBody, HubConnection,
    HubDialer, HubProtocol, HubProtocolHandler, HubRouterBuilder, IrohEndpoint,
};
use hub_store::{InitialIdentity, MESSAGE_ARCHIVE_CONTENT_TYPE};
use iroh::{SecretKey, protocol::Router};

use crate::{LabContext, LabEntropy, LabError, LabResult, device::LabDevice, disk};

const LOCAL_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const PASSWORD: &str = "scale-lab-dm";
const FRIEND_REQUEST_MARKER: u8 = 41;
const FRIEND_ACCEPTED_AT_MS: u64 = 2_500;

/// Every received DM is received at this time, and created before it.
const RECEIVE_TIME_MS: u64 = 3_000;

fn receive_time() -> u64 {
    RECEIVE_TIME_MS
}

/// An account of the pair: its root, its one device and that device's
/// authorization.
struct DmAccount {
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    manifest: DeviceManifest,
    authorization: GovernanceEnvelope,
    endpoint_bytes: [u8; 32],
}

impl DmAccount {
    fn new(mnemonic: &str, marker: u8) -> LabResult<Self> {
        let root = AccountMnemonic::import(mnemonic)
            .lab("import a DM mnemonic")?
            .derive_root_signing_key()
            .lab("derive a DM root key")?;
        let mut entropy = LabEntropy::new("dm device", u64::from(marker));
        let device =
            Arc::new(DeviceKeyBundle::generate(1, &mut entropy).lab("generate a DM device")?);
        let endpoint_bytes = [marker.wrapping_add(20); 32];
        let endpoint = SecretKey::from_bytes(&endpoint_bytes).public();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*endpoint.as_bytes()),
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).lab("empty governance refs")?,
                0,
            )
            .lab("authorize a DM device")?;
        let governance = hub_viewbase::validate_complete_governance(
            root.account_id(),
            std::slice::from_ref(&authorization),
        )
        .lab("validate a DM account's governance")?;
        let manifest = governance
            .authority_snapshot()
            .lab("reduce a DM account's manifest")?
            .manifest()
            .clone();
        Ok(Self {
            root,
            device,
            manifest,
            authorization,
            endpoint_bytes,
        })
    }

    fn account_id(&self) -> AccountId {
        self.root.account_id()
    }

    fn endpoint_secret(&self) -> SecretKey {
        SecretKey::from_bytes(&self.endpoint_bytes)
    }

    /// Installs this account as `app`'s own, its vaults sealed with
    /// [`PASSWORD`].
    fn install(&self, app: &HubApp) -> LabResult<()> {
        let mnemonic = AccountMnemonic::import(LOCAL_MNEMONIC).lab("import the local mnemonic")?;
        let password = VaultPassword::new(PASSWORD);
        let mut entropy = LabEntropy::new("dm vault", 0);
        let root_vault = VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy)
            .lab("seal the root vault")?;
        let device_vault = VaultRecord::seal_device_password(
            self.account_id(),
            &self.device,
            &IrohEndpointSecret::from_bytes(self.endpoint_bytes),
            &password,
            &mut entropy,
        )
        .lab("seal the device vault")?;
        let identity = InitialIdentity::new(root_vault, device_vault, self.authorization.clone())
            .lab("assemble the initial identity")?;
        app.store()
            .install_initial_identity(&identity)
            .lab("install the initial identity")?;
        app.rebuild_account_view(self.account_id())
            .lab("build the first account view")?;
        Ok(())
    }

    fn proof(&self) -> ManifestGovernanceProof {
        ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: self.manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![self.authorization.clone()])
                .expect("one governance operation fits a proof"),
            checkpoint: None,
        }
    }

    fn proof_bytes(&self) -> LabResult<ManifestProofBytes> {
        let encoded = encode_canonical_body(&self.proof()).lab("encode a manifest proof")?;
        ManifestProofBytes::new(encoded).lab("bound a manifest proof")
    }

    fn card(&self) -> LabResult<HubCard> {
        let entry = self
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .first()
            .cloned()
            .ok_or_else(|| LabError::new("a DM manifest without a device"))?;
        self.device
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: self.account_id(),
                rotation_epoch: 1,
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                signer_public_key: self.device.signing_key().public_key(),
                iroh_endpoint_id: entry.iroh_endpoint_id,
                route: None,
                manifest_id: self.manifest.manifest_id,
                manifest_generation: self.manifest.id_body.generation,
                inline_manifest_proof: Some(self.proof_bytes()?),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new())
                    .lab("no direct addresses")?,
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).lab("no relay urls")?,
                mailbox_inbox_id: self.manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([91; 16]),
            })
            .lab("sign a hub card")
    }

    /// The sender authority `packet` travels with, and the plan its pages
    /// follow.
    fn packet_authority(
        &self,
        packet: &PacketEnvelope,
    ) -> LabResult<(ArtifactAuthorityCarrier, ArtifactAuthorityPagePlan)> {
        let source = ArtifactAuthorityEvidenceSource::new(
            self.manifest.clone(),
            Arc::from(vec![self.authorization.clone()]),
            None,
        )
        .lab("assemble the sender's evidence")?;
        let current = self
            .device
            .sign_current_carriage_proof(CurrentCarriageProofUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ArtifactSubject::packet(packet.packet_id),
                signer_device_id: self.device.device_id(),
                signer_device_generation: self.device.generation(),
                current_authority: source.commitment().clone(),
            })
            .lab("sign the carriage proof")?;
        Ok(
            prepare_packet_authority(packet, source.clone(), Some((current, source)))
                .lab("prepare the packet authority")?
                .into_parts(),
        )
    }
}

/// The evidence a receiver assembles from `carrier`'s pages.
fn finalize_authority(
    carrier: &ArtifactAuthorityCarrier,
    plan: &ArtifactAuthorityPagePlan,
) -> LabResult<FinalizedArtifactAuthorityEvidence> {
    plan.validate_for_carrier(carrier)
        .lab("validate the authority plan")?;
    let mut sequence =
        ArtifactAuthorityPageSequence::new(carrier).lab("start the page sequence")?;
    let mut cursor = plan.cursor();
    while let Some(page) = cursor.next_page().lab("read an authority page")? {
        sequence
            .accept_page(&page)
            .lab("accept an authority page")?;
    }
    sequence.accept_eof().lab("end the page sequence")?;
    sequence.finalize().lab("finalize the authority")
}

#[derive(Debug)]
struct AcceptConnection;

impl HubProtocolHandler for AcceptConnection {
    async fn accept(&self, _connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        Ok(())
    }
}

/// A live, authenticated local connection from the peer's endpoint: what
/// friend ingress takes as the transport a packet arrived on.
struct LivePeer {
    peer: AuthenticatedTransportPeer,
    _connection: HubConnection,
    _client: IrohEndpoint,
    _router: Router,
}

impl LivePeer {
    async fn connect(server_secret: SecretKey) -> LabResult<Self> {
        let server = EndpointConfig::new(server_secret, EndpointMode::LocalOnly)
            .bind()
            .await
            .lab("bind the peer endpoint")?;
        let router = HubRouterBuilder::new(server)
            .accept_handler(HubProtocol::Pairing, AcceptConnection)
            .lab("register the peer handler")?
            .spawn()
            .lab("spawn the peer router")?;
        let client =
            EndpointConfig::new(SecretKey::from_bytes(&[250; 32]), EndpointMode::LocalOnly)
                .bind()
                .await
                .lab("bind the local endpoint")?;
        let connection = HubDialer::new(HubProtocol::Pairing)
            .connect(&client, router.endpoint().addr())
            .await
            .lab("connect to the peer")?;
        Ok(Self {
            peer: AuthenticatedTransportPeer::from_connection(&connection),
            _connection: connection,
            _client: client,
            _router: router,
        })
    }
}

/// An account with one friend and DM history. `device` is the local
/// account's own device, the one every DM scenario measures.
pub struct DmFixture {
    pub device: LabDevice,
    local: DmAccount,
    peer: DmAccount,
    live: LivePeer,
    sent: u64,
    received: u64,
    /// How long building the history took.
    pub build_time: Duration,
}

impl DmFixture {
    /// The account, its accepted friend, and `history` DMs, half sent and
    /// half received.
    pub async fn build(label: &str, history: usize) -> LabResult<Self> {
        let start = Instant::now();
        let dir = disk::store_dir(label)?;
        let app = Arc::new(HubApp::open(Some(dir.path())).lab("open the DM app")?);
        let local = DmAccount::new(LOCAL_MNEMONIC, 10)?;
        local.install(&app)?;
        let peer = DmAccount::new(PEER_MNEMONIC, 70)?;
        accept_friend(&app, &local, &peer).await?;
        let live = LivePeer::connect(peer.endpoint_secret()).await?;
        let device = LabDevice::adopt(
            dir,
            app,
            Arc::clone(&local.device),
            local.account_id(),
            PASSWORD.to_owned(),
        );
        let mut fixture = Self {
            device,
            local,
            peer,
            live,
            sent: 0,
            received: 0,
            build_time: Duration::ZERO,
        };
        for index in 0..history {
            let app = Arc::clone(fixture.device.app()?);
            if index % 2 == 0 {
                fixture.send(&app)?;
            } else {
                fixture.receive(&app)?;
            }
        }
        fixture.build_time = start.elapsed();
        disk::sample_peak();
        Ok(fixture)
    }

    /// The local account's own device and the parts a measured event needs
    /// beside it.
    pub fn split(&mut self) -> (&mut LabDevice, DmSender<'_>) {
        (
            &mut self.device,
            DmSender {
                local: &self.local,
                peer: &self.peer,
                live: &self.live,
                sent: &mut self.sent,
                received: &mut self.received,
            },
        )
    }

    fn send(&mut self, app: &Arc<HubApp>) -> LabResult<Duration> {
        self.split().1.send(app)
    }

    fn receive(&mut self, app: &Arc<HubApp>) -> LabResult<Duration> {
        self.split().1.receive(app)
    }
}

/// Sends and receives DMs on the local account's open app.
pub struct DmSender<'fixture> {
    local: &'fixture DmAccount,
    peer: &'fixture DmAccount,
    live: &'fixture LivePeer,
    sent: &'fixture mut u64,
    received: &'fixture mut u64,
}

impl DmSender<'_> {
    /// The friend's account.
    #[must_use]
    pub fn peer_account(&self) -> AccountId {
        self.peer.account_id()
    }

    /// Queues one DM to the friend; returns the time the app took.
    pub fn send(&mut self, app: &Arc<HubApp>) -> LabResult<Duration> {
        *self.sent += 1;
        let sequence = *self.sent;
        let proof = self.local.proof_bytes()?;
        let content_type =
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).lab("the DM content type")?;
        let text = format!("lab dm out {sequence}");
        let mut entropy = LabEntropy::new("dm send", sequence);
        let start = Instant::now();
        app.friend_packet_authoring()
            .enqueue(
                Arc::clone(&self.local.device),
                proof,
                self.peer.account_id(),
                content_type,
                text.as_bytes(),
                RECEIVE_TIME_MS + sequence,
                &mut entropy,
            )
            .lab("queue a DM")?;
        Ok(start.elapsed())
    }

    /// Receives one DM from the friend; returns the time the app took, the
    /// packet's encryption and authority, which the sender does, excluded.
    pub fn receive(&mut self, app: &Arc<HubApp>) -> LabResult<Duration> {
        *self.received += 1;
        let sequence = *self.received;
        let mut delivery_id = [0_u8; 16];
        delivery_id[..8].copy_from_slice(&sequence.to_be_bytes());
        delivery_id[8..].fill(0x5a);
        let content_type =
            ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).lab("the DM content type")?;
        let text = format!("lab dm in {sequence}");
        let packet = encrypt_packet(
            &self.peer.device,
            &self.peer.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes(delivery_id),
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: RECEIVE_TIME_MS - 1_000 + sequence % 1_000,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type,
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            text.as_bytes(),
            &mut LabEntropy::new("dm receive", sequence),
        )
        .lab("encrypt a DM")?;
        let (authority, plan) = self.peer.packet_authority(&packet)?;
        let body = FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority,
            packet,
        };
        let evidence = finalize_authority(&body.authority, &plan)?;
        let proof = self.local.proof_bytes()?;
        let start = Instant::now();
        FriendPacketIngress::with_clock(
            Arc::clone(app),
            Arc::clone(&self.local.device),
            proof,
            receive_time,
        )
        .lab("start friend packet ingress")?
        .receive_with_finalized_authority(self.live.peer, body, &evidence)
        .lab("receive a DM")?;
        Ok(start.elapsed())
    }
}

/// `peer` asks `local` for friendship and `local` accepts, as
/// `support/content_friend.rs` does.
async fn accept_friend(app: &Arc<HubApp>, local: &DmAccount, peer: &DmAccount) -> LabResult<()> {
    let live = LivePeer::connect(peer.endpoint_secret()).await?;
    let request_id = FriendRequestId::from_bytes([FRIEND_REQUEST_MARKER; 16]);
    let recipient_authority = app
        .current_manifest_authority(local.account_id())
        .lab("the local manifest authority")?;
    let (body, plan) = friend_request(peer, local, request_id)?;
    let sender_authority = finalize_authority(&body.authority, &plan)?;
    FriendRequestIngress::new_with_authority(
        Arc::clone(app),
        Arc::clone(&local.device),
        recipient_authority,
    )
    .lab("start friend request ingress")?
    .receive_with_finalized_authority(
        live.peer,
        FriendControlBody::Request(body),
        &sender_authority,
    )
    .lab("receive the friend request")?;
    app.friend_authoring()
        .accept(
            Arc::clone(&local.device),
            local.proof_bytes()?,
            &local.card()?,
            peer.account_id(),
            request_id,
            FRIEND_ACCEPTED_AT_MS,
            &mut LabEntropy::new("friend accept", 0),
        )
        .lab("accept the friend request")?;
    Ok(())
}

/// `sender`'s signed friend request to `receiver`.
fn friend_request(
    sender: &DmAccount,
    receiver: &DmAccount,
    request_id: FriendRequestId,
) -> LabResult<(FriendRequestBody, ArtifactAuthorityPagePlan)> {
    let display_name =
        || FriendDisplayName::new("Lab friend".to_owned()).lab("a friend display name");
    let event_body = RelationshipContactRequested {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id,
        peer_account: receiver.account_id(),
        display_name: display_name()?,
        avatar_included: false,
    };
    let id_body = RelationshipEventIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: sender.account_id(),
        peer_account: receiver.account_id(),
        author_device_id: sender.device.device_id(),
        author_device_generation: sender.device.generation(),
        author_manifest_id: sender.manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new())
            .lab("no relationship parents")?,
        created_at_ms: 1_000,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(
            encode_canonical_body(&event_body).lab("encode the contact request")?,
        )
        .lab("bound the contact request")?,
    };
    let event = sender
        .device
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&id_body).lab("derive the event id")?,
            id_body,
        })
        .lab("sign the contact request")?;
    let payload = FriendRequestPayload {
        version: WireVersion::new(),
        request_id,
        proof: RelationshipLaneProofCarrier::active(RelationshipLaneProof {
            version: WireVersion::new(),
            target_event_id: event.unsigned.event_id,
            events: RelationshipLaneEvents::new(vec![event]).lab("one lane event")?,
        }),
        return_hub_card: sender.card()?,
        display_name: display_name()?,
        small_avatar: None,
        ext: Default::default(),
    };
    let plaintext = encode_canonical_body(&payload).lab("encode the friend request")?;
    let packet = encrypt_packet(
        &sender.device,
        &sender.manifest,
        &receiver.manifest,
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([FRIEND_REQUEST_MARKER.wrapping_add(1); 16]),
            delivery_revision: 0,
            packet_seq: 1,
            created_at_ms: 1_000,
            expires_at_ms: None,
            kind: PacketKind::FRIEND_REQUEST,
            content_type: ContentType::new(FRIEND_REQUEST_CONTENT_TYPE.to_owned())
                .lab("the friend request content type")?,
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut LabEntropy::new("friend request", 0),
    )
    .lab("encrypt the friend request")?;
    let (authority, plan) = sender.packet_authority(&packet)?;
    Ok((
        FriendRequestBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority,
            packet,
        },
        plan,
    ))
}
