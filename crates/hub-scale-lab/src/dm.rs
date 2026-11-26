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

use hub_app::{FriendPacketIngress, HubApp};
use hub_core::{
    codec::encode_canonical_body,
    direct_message::{DIRECT_MESSAGE_CONTENT_TYPE, DirectMessage},
    friend::{FriendDisplayName, FriendPacketBody},
    governance::{GovernanceEnvelope, GovernanceRefs},
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, IrohEndpointId},
    manifest::{
        DeviceManifest, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
    },
    packet::PacketEnvelope,
    sender_authority::{
        ArtifactAuthorityCarrier, ArtifactAuthorityEvidenceSource, ArtifactAuthorityPagePlan,
        ArtifactAuthorityPageSequence, ArtifactSubject, CurrentCarriageProofUnsigned,
        FinalizedArtifactAuthorityEvidence, prepare_packet_authority,
    },
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, IrohEndpointSecret, PacketMetadata, RootSigningKey,
    VaultPassword, VaultRecord, encrypt_packet,
};
use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, IrohEndpoint,
};
use hub_store::InitialIdentity;
use iroh::{SecretKey, protocol::Router};

use crate::{LabContext, LabEntropy, LabError, LabResult, device::LabDevice, disk};

const LOCAL_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const PASSWORD: &str = "scale-lab-dm";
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
    fn install(&self, app: &HubApp, words: &str) -> LabResult<()> {
        let mnemonic = AccountMnemonic::import(words).lab("import the local mnemonic")?;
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
        hub_app::friend_test_support::install_local(
            app,
            &mnemonic,
            &self.device,
            std::slice::from_ref(&self.authorization),
        );
        Ok(())
    }

    fn proof(&self) -> LabResult<ManifestGovernanceProof> {
        Ok(ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&self.manifest)
                .lab("bound the proof manifest")?,
            governance_operations: GovernanceProofOperations::new(vec![self.authorization.clone()])
                .lab("bound the proof operations")?,
            checkpoint: None,
        })
    }

    fn proof_bytes(&self) -> LabResult<ManifestProofBytes> {
        let encoded = encode_canonical_body(&self.proof()?).lab("encode a manifest proof")?;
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
        local.install(&app, LOCAL_MNEMONIC)?;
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
            ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).lab("the DM content type")?;
        let text = DirectMessage::encode_text(
            &format!("lab dm out {sequence}"),
            None,
            lab_id_salt(0xa5, sequence),
        )
        .lab("frame the DM")?;
        let mut entropy = LabEntropy::new("dm send", sequence);
        let start = Instant::now();
        app.friend_packet_authoring()
            .enqueue(
                Arc::clone(&self.local.device),
                proof,
                self.peer.account_id(),
                content_type,
                &text,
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
        let id_salt = lab_id_salt(0x5a, sequence);
        let delivery_id =
            hub_core::direct_message::dm_delivery_id(self.peer.account_id(), &id_salt);
        let content_type =
            ContentType::new(DIRECT_MESSAGE_CONTENT_TYPE.to_owned()).lab("the DM content type")?;
        let text = DirectMessage::encode_text(&format!("lab dm in {sequence}"), None, id_salt)
            .lab("frame the DM")?;
        let packet = encrypt_packet(
            &self.peer.device,
            &self.peer.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id,
                delivery_revision: 0,
                packet_seq: sequence,
                created_at_ms: RECEIVE_TIME_MS - 1_000 + sequence % 1_000,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type,
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            &text,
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
    let directory = tempfile::tempdir().lab("create the request author store")?;
    let peer_app = HubApp::open(Some(directory.path())).lab("open the request author store")?;
    peer.install(&peer_app, PEER_MNEMONIC)?;
    hub_app::friend_test_support::know_peer(app, &peer_app);
    hub_app::friend_test_support::know_peer(&peer_app, app);
    let requested = peer_app
        .friend_authoring()
        .request(
            peer.device.as_ref(),
            peer_app
                .current_manifest_authority(peer.account_id())
                .lab("requester authority")?,
            &peer.card()?,
            &local.card()?,
            FriendDisplayName::new("Lab friend".to_owned()).lab("a friend display name")?,
            1_000,
            &mut LabEntropy::new("friend request", 0),
        )
        .lab("author the signed request node")?;
    hub_app::friend_test_support::admit_request(
        app,
        &local.device,
        &requested.request,
        std::slice::from_ref(&peer.authorization),
        2_000,
    );
    app.friend_authoring()
        .accept(
            Arc::clone(&local.device),
            local.proof_bytes()?,
            &local.card()?,
            peer.account_id(),
            requested.request_id,
            FRIEND_ACCEPTED_AT_MS,
            &mut LabEntropy::new("friend accept", 0),
        )
        .lab("accept the friend request")?;
    Ok(())
}

/// A deterministic id salt for the lab's DM `sequence` in one direction (A1).
fn lab_id_salt(direction: u8, sequence: u64) -> hub_core::direct_message::DeliveryIdSalt {
    let mut salt = [direction; hub_core::direct_message::DELIVERY_ID_SALT_BYTES];
    salt[..8].copy_from_slice(&sequence.to_be_bytes());
    salt
}
