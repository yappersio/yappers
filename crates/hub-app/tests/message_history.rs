//! Message history regressions share real current request/consent and account credentials.
use std::{collections::BTreeSet, sync::Arc};

#[path = "support/content_friend.rs"]
mod content_friend;
#[path = "support/paired_account.rs"]
mod paired;
mod support;

use hub_app::{
    ConversationAttachment, ConversationMessage, ConversationReply, ConversationReplyState,
    DirectMessageAttachmentError, DirectMessageOutgoingAttachment, DirectMessageSharedItem,
    FriendPacketAuthoringError, FriendPacketIngress, HubApp, MessageHistoryError,
    PacketRetryAuthorityError, SharedContentKind, export_direct_message_attachment,
    preview_direct_message_attachment, release_direct_message_attachments,
    stage_direct_message_attachments,
};
use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE,
        DIRECT_MESSAGE_GIF_CONTENT_TYPE, DirectMessage, DirectMessageAttachment,
        DirectMessageAttachments, DirectMessageAttachmentsText, DirectMessageContentKey,
        DirectMessageGif, DirectMessageText,
    },
    friend::FriendPacketBody,
    giphy::{GiphyGif, GiphyGifId, GiphyMediaUrl, GiphyTitle},
    governance::GovernanceRefs,
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    LocalMessageDirection, PacketMetadata, RootSigningKey, VaultPassword, VaultRecord,
    VaultRecordKind, decrypt_packet, encrypt_packet,
};
use hub_net::FilesystemBlobStore;
use hub_store::{
    InitialIdentity, MessageArchiveStoreError, OutboxState, ParkedUnknownCategory, SourceSelector,
    VaultKey,
};
use hub_viewbase::{HistoricalPacketAuthorError, validate_complete_governance};
use iroh::SecretKey;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const SECOND_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
const THIRD_MNEMONIC: &str =
    "letter advice cage absurd amount doctor acoustic avoid letter advice cage above";

/// The two open packet selectors a test can vary.
#[derive(Clone, Copy)]
struct PacketRole {
    kind: PacketKind,
    payload_class: PayloadClass,
}

struct PatternEntropy(u8);

struct FailOnSecondEntropy {
    calls: usize,
}

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

impl EntropySource for FailOnSecondEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.calls += 1;
        // The intent seed is the first draw; a bound DM's id draws nothing (A1), so the second
        // is the outbox nonce, before anything is written.
        if self.calls == 2 {
            return Err(EntropyError::Unavailable);
        }
        destination.fill(u8::try_from(self.calls).unwrap());
        Ok(())
    }
}

struct LocalAccount {
    mnemonic: AccountMnemonic,
    root: RootSigningKey,
    device: Arc<DeviceKeyBundle>,
    manifest: hub_core::manifest::DeviceManifest,
    authorization: hub_core::governance::GovernanceEnvelope,
    endpoint_secret: SecretKey,
}

impl LocalAccount {
    fn new_with(mnemonic: &str, marker: u8) -> Self {
        let mnemonic = AccountMnemonic::import(mnemonic).unwrap();
        let root = mnemonic.derive_root_signing_key().unwrap();
        let device = Arc::new(DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap());
        let endpoint_secret = SecretKey::from_bytes(&[marker.wrapping_add(20); 32]);
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes(*endpoint_secret.public().as_bytes()),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap();
        let manifest = governance.authority_snapshot().unwrap().manifest().clone();
        Self {
            mnemonic,
            root,
            device,
            manifest,
            authorization,
            endpoint_secret,
        }
    }

    fn install(&self, app: &HubApp) {
        let password = VaultPassword::new("message-history-test");
        let mut entropy = PatternEntropy(80);
        let root_vault =
            VaultRecord::seal_root_password(&self.mnemonic, &password, &mut entropy).unwrap();
        let device_vault = VaultRecord::seal_device_password(
            self.root.account_id(),
            &self.device,
            &IrohEndpointSecret::from_bytes(self.endpoint_secret.to_bytes()),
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
        app.activate_local_account().unwrap().unwrap();
        content_friend::install_current(app, self);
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

    fn send_outgoing(&self, text: &str, now_ms: u64, entropy: u8) {
        self.send_outgoing_as(
            DIRECT_MESSAGE_CONTENT_TYPE,
            &DirectMessage::encode_text(
                text,
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            now_ms,
            entropy,
        );
    }

    fn send_outgoing_as(&self, content_type: &str, payload: &[u8], now_ms: u64, entropy: u8) {
        self.app
            .friend_packet_authoring()
            .enqueue(
                Arc::clone(&self.local.device),
                proof_bytes(&self.local),
                self.peer_account_id(),
                ContentType::new(content_type.to_owned()).unwrap(),
                payload,
                now_ms,
                &mut PatternEntropy(entropy),
            )
            .unwrap();
    }

    async fn receive_incoming(&self, text: &str, marker: u8, now_ms: u64) {
        self.receive_from(
            &self.peer,
            DIRECT_MESSAGE_CONTENT_TYPE,
            &DirectMessage::encode_text(
                text,
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            marker,
            now_ms,
        )
        .await;
    }

    async fn receive_from(
        &self,
        sender: &LocalAccount,
        content_type: &str,
        payload: &[u8],
        marker: u8,
        now_ms: u64,
    ) -> hub_core::ids::PacketId {
        self.try_receive_from(sender, content_type, payload, marker, now_ms)
            .await
            .unwrap()
    }

    async fn try_receive_from(
        &self,
        sender: &LocalAccount,
        content_type: &str,
        payload: &[u8],
        marker: u8,
        now_ms: u64,
    ) -> Result<hub_core::ids::PacketId, hub_app::FriendPacketIngressError> {
        self.try_receive_from_kind(
            sender,
            PacketKind::GENERIC,
            content_type,
            payload,
            marker,
            now_ms,
        )
        .await
        .map(|body| body.packet.packet_id)
    }

    async fn try_receive_from_kind(
        &self,
        sender: &LocalAccount,
        kind: PacketKind,
        content_type: &str,
        payload: &[u8],
        marker: u8,
        now_ms: u64,
    ) -> Result<FriendPacketBody, hub_app::FriendPacketIngressError> {
        self.try_receive_from_role(
            sender,
            PacketRole {
                kind,
                payload_class: PayloadClass::INLINE,
            },
            content_type,
            payload,
            marker,
            now_ms,
        )
        .await
    }

    async fn try_receive_from_role(
        &self,
        sender: &LocalAccount,
        role: PacketRole,
        content_type: &str,
        payload: &[u8],
        marker: u8,
        now_ms: u64,
    ) -> Result<FriendPacketBody, hub_app::FriendPacketIngressError> {
        let PacketRole {
            kind,
            payload_class,
        } = role;
        // A1: a message-creating DM carries the sender's salt for this marker and its bound id.
        let delivery_id = hub_store::dm_id_fixtures::fixture_delivery(
            sender.root.account_id(),
            content_type,
            [marker; 16],
        );
        let payload = &hub_store::dm_id_fixtures::salted(delivery_id, content_type, payload);
        let packet = encrypt_packet(
            &sender.device,
            &sender.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id,
                delivery_revision: 0,
                packet_seq: u64::from(marker),
                created_at_ms: now_ms,
                expires_at_ms: None,
                kind,
                content_type: ContentType::new(content_type.to_owned()).unwrap(),
                schema_version: 1,
                payload_class,
            },
            payload,
            &mut PatternEntropy(marker.wrapping_add(40)),
        )
        .unwrap();
        let (authority, authority_plan) = content_friend::packet_authority(sender, &packet);
        let body = FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority,
            packet,
        };
        let evidence = content_friend::finalize_authority(&body.authority, &authority_plan);
        let live = support::live_authenticated_peer(sender.endpoint_secret.clone()).await;
        FriendPacketIngress::with_clock(
            Arc::clone(&self.app),
            Arc::clone(&self.local.device),
            proof_bytes(&self.local),
            receive_time,
        )
        .unwrap()
        .receive_with_finalized_authority(live.peer(), body.clone(), &evidence)
        .map(|_| body)
    }
}

/// Test round 1, T20: every DM of the conversation, newest first.
fn conversation(fixture: &Fixture) -> Vec<ConversationMessage> {
    fixture
        .app
        .message_history()
        .page(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            50,
        )
        .unwrap()
        .messages
}

fn reply_body(reply_to: DeliveryId, text: &str) -> Vec<u8> {
    encode_canonical_body(&DirectMessage {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to: Some(reply_to),
        text: DirectMessageText::new(text.to_owned()).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

fn gif(reply_to: Option<DeliveryId>) -> DirectMessageGif {
    DirectMessageGif {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to,
        gif: GiphyGif {
            id: GiphyGifId::parse("abc123").unwrap(),
            title: GiphyTitle::sanitized("A waving crab"),
            animated_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy.gif")
                .unwrap(),
            still_url: GiphyMediaUrl::parse("https://media.giphy.com/media/abc123/giphy_s.gif")
                .unwrap(),
            width: 480,
            height: 270,
        },
        ext: Default::default(),
    }
}

fn gif_body(reply_to: Option<DeliveryId>) -> Vec<u8> {
    encode_canonical_body(&gif(reply_to)).unwrap()
}

/// Test round 1, T29h: the files one incoming DM carries, which this device
/// has not downloaded.
fn picture_body(fixture: &Fixture) -> Vec<u8> {
    encode_canonical_body(&DirectMessageAttachments {
        version: WireVersion::new(),
        id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        reply_to: None,
        text: DirectMessageAttachmentsText::new(String::new()).unwrap(),
        attachments: BoundedVec::new(vec![DirectMessageAttachment {
            content_id: ContentId::from_bytes([0x91; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x92; 32]),
            ciphertext_bytes: 400,
            plaintext_bytes: 100,
            content_key: DirectMessageContentKey::from_bytes([0x93; 32]),
            file_name: ContentFileName::new("photo.png".to_owned()).unwrap(),
            media_type: ContentType::new("image/png".to_owned()).unwrap(),
            provider_device_id: fixture.peer.device.device_id(),
            provider_device_generation: fixture.peer.device.generation(),
            ext: Default::default(),
        }])
        .unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

fn pending_identity_set(app: &HubApp) -> BTreeSet<([u8; 16], u32, [u8; 32])> {
    app.store()
        .outbox()
        .pending_due(u64::MAX, 100)
        .unwrap()
        .into_iter()
        .map(|delivery| {
            (
                *delivery.envelope.delivery_id.as_bytes(),
                delivery.envelope.delivery_revision,
                *delivery.envelope.packet_id.as_bytes(),
            )
        })
        .collect()
}

fn archive_identity_set(
    app: &HubApp,
    account_id: AccountId,
    peer_account_id: AccountId,
) -> BTreeSet<([u8; 16], [u8; 32], u8)> {
    app.store()
        .message_archive()
        .page(account_id, peer_account_id, None, 100)
        .unwrap()
        .messages
        .into_iter()
        .map(|message| {
            (
                *message.delivery_id().as_bytes(),
                *message.packet_id().as_bytes(),
                message.direction() as u8,
            )
        })
        .collect()
}

fn proof_bytes(account: &LocalAccount) -> ManifestProofBytes {
    ManifestProofBytes::new(
        encode_canonical_body(&ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(account.manifest.clone()))
                .expect("canonical manifest fixture"),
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

#[path = "message_history/attachments.rs"]
mod attachments;
#[path = "message_history/content.rs"]
mod content;
#[path = "message_history/paging.rs"]
mod paging;
#[path = "message_history/pins.rs"]
mod pins;
#[path = "message_history/polls.rs"]
mod polls;
#[path = "message_history/reactions.rs"]
mod reactions;
#[path = "message_history/replay.rs"]
mod replay;
#[path = "message_history/retry.rs"]
mod retry;
