use std::sync::Arc;

#[path = "support/content_friend.rs"]
mod content_friend;
mod support;

use hub_app::{FriendPacketIngress, HubApp, MessageHistoryError};
use hub_core::{
    codec::encode_canonical_body,
    friend::FriendPacketBody,
    governance::GovernanceRefs,
    ids::{AccountId, DeliveryId, IrohEndpointId, MailboxInboxId},
    manifest::{
        DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
        RelayUrls, TransportBindingUnsigned,
    },
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    LocalMessageDirection, PacketMetadata, RootSigningKey, VaultPassword, VaultRecord,
    encrypt_packet,
};
use hub_store::{InitialIdentity, MESSAGE_ARCHIVE_CONTENT_TYPE, MessageArchiveStoreError};
use hub_viewbase::validate_complete_governance;
use iroh::SecretKey;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SECOND_MNEMONIC: &str =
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
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    manifest: hub_core::manifest::DeviceManifest,
    authorization: hub_core::governance::RootGovernanceEnvelope,
    endpoint_secret: SecretKey,
}

impl LocalAccount {
    fn new_with(mnemonic: &str, marker: u8) -> Self {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap());
        let endpoint_secret = SecretKey::from_bytes(&[marker.wrapping_add(20); 32]);
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([marker.wrapping_add(1); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            root,
            device,
            manifest,
            authorization,
            endpoint_secret,
        }
    }

    fn install(&self, app: &HubApp) {
        let mnemonic = AccountMnemonic::import(MNEMONIC).unwrap();
        let password = VaultPassword::new("message-history-test");
        let mut entropy = PatternEntropy(80);
        let root_vault =
            VaultRecord::seal_root_password(&mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            self.root.account_id(),
            &self.device,
            &IrohEndpointSecret::from_bytes([30; 32]),
            &password,
            &mut entropy,
        )
        .unwrap();
        app.store()
            .install_initial_identity(
                &InitialIdentity::new(root_vault, device_vault, self.authorization.clone())
                    .unwrap(),
            )
            .unwrap();
        app.rebuild_account_view(self.root.account_id()).unwrap();
    }

    fn authority(
        &self,
        packet: &hub_core::packet::PacketEnvelope,
    ) -> hub_core::manifest_authority::ManifestAuthorityCarrier {
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: self.manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![self.authorization.clone()])
                .unwrap(),
            checkpoint: None,
        };
        let commitment =
            hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &proof.manifest,
                proof.governance_operations.as_slice(),
            )
            .unwrap();
        let binding = self
            .device
            .sign_manifest_authority_binding(
                hub_core::manifest_authority::ManifestAuthorityBindingUnsigned {
                    version: WireVersion::new(),
                    subject: hub_core::manifest_authority::ManifestAuthoritySubject::Packet(
                        packet.packet_id,
                    ),
                    signer_device_id: packet.from_device,
                    signer_device_generation: packet.from_device_generation,
                    commitment,
                },
            )
            .unwrap();
        hub_core::manifest_authority::ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding,
            inline_manifest_proof: Some(
                ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ),
        }
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    app: Arc<HubApp>,
    local: LocalAccount,
    peer: LocalAccount,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let local = LocalAccount::new_with(MNEMONIC, 10);
        local.install(&app);
        let peer = content_friend::establish_accepted_peer_account(&app, &local).await;
        Self {
            _directory: directory,
            app,
            local,
            peer,
        }
    }

    fn local_account_id(&self) -> AccountId {
        self.local.root.account_id()
    }

    fn peer_account_id(&self) -> AccountId {
        self.peer.root.account_id()
    }

    fn send_outgoing(&self, text: &[u8], now_ms: u64, entropy: u8) {
        self.app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&self.local.device),
                proof_bytes(&self.local),
                self.peer_account_id(),
                ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
                text,
                now_ms,
                &mut PatternEntropy(entropy),
            )
            .unwrap();
    }

    async fn receive_incoming(&self, text: &[u8], marker: u8, now_ms: u64) {
        let packet = encrypt_packet(
            &self.peer.device,
            &self.peer.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: u64::from(marker),
                created_at_ms: now_ms,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(MESSAGE_ARCHIVE_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            text,
            &mut PatternEntropy(marker.wrapping_add(40)),
        )
        .unwrap();
        let live = support::live_authenticated_peer(self.peer.endpoint_secret.clone()).await;
        FriendPacketIngress::with_clock(
            Arc::clone(&self.app),
            Arc::clone(&self.local.device),
            proof_bytes(&self.local),
            receive_time,
        )
        .unwrap()
        .receive(
            live.peer(),
            FriendPacketBody {
                version: WireVersion::new(),
                sender_manifest_governance_proof: self.peer.authority(&packet),
                packet,
            },
        )
        .unwrap();
    }
}

#[tokio::test]
async fn page_decrypts_outgoing_and_incoming_in_newest_first_pages() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"old outgoing", 2_800, 100);
    fixture
        .receive_incoming(b"middle incoming", 41, 2_900)
        .await;
    fixture.send_outgoing(b"new outgoing", 3_000, 110);

    let first = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            2,
        )
        .unwrap();
    assert_eq!(
        first
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["new outgoing", "middle incoming"]
    );
    assert_eq!(first.messages[0].direction, LocalMessageDirection::Outgoing);
    assert_eq!(first.messages[1].direction, LocalMessageDirection::Incoming);
    assert_eq!(first.next_before_seq, Some(first.messages[1].archive_seq));

    let second = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            first.next_before_seq,
            2,
        )
        .unwrap();
    assert_eq!(second.messages.len(), 1);
    assert_eq!(second.messages[0].text, "old outgoing");
    assert_eq!(
        second.messages[0].direction,
        LocalMessageDirection::Outgoing
    );
    assert_eq!(second.next_before_seq, None);
}

#[tokio::test]
async fn page_rejects_a_different_local_device() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"device-bound message", 2_800, 120);
    let wrong_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(121)).unwrap();

    let result = fixture.app.message_history().page(
        &wrong_device,
        fixture.local_account_id(),
        fixture.peer_account_id(),
        None,
        10,
    );
    assert!(matches!(
        result,
        Err(MessageHistoryError::Store(
            MessageArchiveStoreError::WrongDevice
        ))
    ));
}

#[tokio::test]
async fn read_cursor_accepts_only_incoming_and_never_moves_back() {
    let fixture = Fixture::new().await;
    fixture.receive_incoming(b"first incoming", 51, 2_800).await;
    fixture.send_outgoing(b"outgoing", 2_900, 130);
    fixture
        .receive_incoming(b"second incoming", 52, 3_000)
        .await;
    let page = fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            10,
        )
        .unwrap();
    let first_incoming = page
        .messages
        .iter()
        .find(|message| message.text == "first incoming")
        .unwrap()
        .archive_seq;
    let outgoing = page
        .messages
        .iter()
        .find(|message| message.text == "outgoing")
        .unwrap()
        .archive_seq;
    let second_incoming = page.messages[0].archive_seq;

    assert!(matches!(
        fixture.app.message_history().mark_read_through(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            outgoing,
        ),
        Err(MessageHistoryError::Store(
            MessageArchiveStoreError::InvalidCursor
        ))
    ));
    assert_eq!(
        fixture
            .app
            .message_history()
            .mark_read_through(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                second_incoming,
            )
            .unwrap(),
        second_incoming
    );
    assert_eq!(
        fixture
            .app
            .message_history()
            .mark_read_through(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                first_incoming,
            )
            .unwrap(),
        second_incoming
    );
}

#[tokio::test]
async fn clear_removes_conversation_rows_and_usage() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing(b"outgoing", 2_800, 140);
    fixture.receive_incoming(b"incoming", 61, 2_900).await;

    let usage = fixture
        .app
        .message_history()
        .usage(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(usage.conversation_messages, 2);
    assert!(usage.conversation_encoded_bytes > 0);
    assert_eq!(
        fixture
            .app
            .message_history()
            .clear_conversation(fixture.local_account_id(), fixture.peer_account_id())
            .unwrap(),
        2
    );
    let cleared = fixture
        .app
        .message_history()
        .usage(fixture.local_account_id(), fixture.peer_account_id())
        .unwrap();
    assert_eq!(cleared.conversation_messages, 0);
    assert_eq!(cleared.conversation_encoded_bytes, 0);
    assert_eq!(cleared.total_messages, 0);
    assert_eq!(cleared.total_encoded_bytes, 0);
}

fn proof_bytes(account: &LocalAccount) -> ManifestProofBytes {
    ManifestProofBytes::new(
        encode_canonical_body(&ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: account.manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![
                account.authorization.clone(),
            ])
            .unwrap(),
            checkpoint: None,
        })
        .unwrap(),
    )
    .unwrap()
}

fn receive_time() -> u64 {
    3_000
}
