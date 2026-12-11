//! Note 33, S3: mini app state in a DM, at the friend-packet ingress.
//!
//! A peer sends the instance message and updates; the local app stores them,
//! dedupes and orders them, verifies the author, parks an unknown build's
//! update, and drops everything when the instance message is deleted.

#[path = "support/content_friend.rs"]
#[allow(dead_code)]
mod content_friend;
mod support;

use std::sync::Arc;

use hub_app::{FriendPacketIngress, HubApp};
use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    content::ContentFileName,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DirectMessageAttachment, DirectMessageAttachments,
        DirectMessageAttachmentsExt, DirectMessageAttachmentsText, DirectMessageContentKey,
        DirectMessageDelete,
    },
    friend::FriendPacketBody,
    governance::GovernanceRefs,
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, IrohEndpointId},
    manifest::{GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes},
    webxdc::{DirectMessageAppUpdate, WEBXDC_UPDATE_CONTENT_TYPE, WebxdcAppMeta},
    wire::{ContentType, PacketKind, PayloadClass, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
    PacketMetadata, RootSigningKey, VaultPassword, VaultRecord, encrypt_packet,
};
use hub_store::{InitialIdentity, ParkedUnknownCategory, WebxdcContext};
use hub_viewbase::validate_complete_governance;
use iroh::SecretKey;

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const PEER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";
#[allow(dead_code)]
const SECOND_MNEMONIC: &str = PEER_MNEMONIC;

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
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
        let password = VaultPassword::new("webxdc-dm-test");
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
        let peer = content_friend::establish_accepted_peer_account_with(
            &app,
            &local,
            PEER_MNEMONIC,
            70,
            41,
        )
        .await;
        Self {
            _directory: directory,
            app,
            local,
            peer,
        }
    }

    /// The local device's mini app key, as the host derives it where it reads. No
    /// process-wide key is ever installed: receive, copy and history serving hold
    /// their own device (review H4).
    fn key(&self) -> hub_crypto::WebxdcStorageKey {
        hub_crypto::WebxdcStorageKey::for_device(&self.local.device)
    }

    fn local_account(&self) -> AccountId {
        self.local.root.account_id()
    }

    fn peer_account(&self) -> AccountId {
        self.peer.root.account_id()
    }

    /// The instance the peer starts with `SALT`: bound to this conversation (HUNT-apps-6).
    fn dm_instance(&self) -> [u8; 16] {
        hub_core::webxdc::dm_instance_id(self.peer_account(), self.local_account(), &SALT)
    }

    fn instance_message(&self, instance: [u8; 16], salt: [u8; 32]) -> Vec<u8> {
        let attachment = DirectMessageAttachment {
            content_id: ContentId::from_bytes([0x91; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x92; 32]),
            ciphertext_bytes: 400,
            plaintext_bytes: 100,
            content_key: DirectMessageContentKey::from_bytes([0x93; 32]),
            file_name: ContentFileName::new("shared-list.xdc".to_owned()).unwrap(),
            media_type: ContentType::new("application/x-webxdc".to_owned()).unwrap(),
            provider_device_id: self.peer.device.device_id(),
            provider_device_generation: self.peer.device.generation(),
            ext: Default::default(),
        };
        encode_canonical_body(&DirectMessageAttachments {
            version: WireVersion::new(),
            id_salt: hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            reply_to: None,
            text: DirectMessageAttachmentsText::new(String::new()).unwrap(),
            attachments: BoundedVec::new(vec![attachment.clone()]).unwrap(),
            ext: DirectMessageAttachmentsExt {
                app: Some(WebxdcAppMeta {
                    instance,
                    salt,
                    content_id: attachment.content_id,
                    manifest_name: hub_core::bounded::BoundedString::new("Shared list".to_owned())
                        .unwrap(),
                    icon_hash: Some([0x94; 32]),
                    bundle_hash: [0x95; 32],
                }),
                ..Default::default()
            },
        })
        .unwrap()
    }

    fn update(&self, instance: [u8; 16], serial: u64, payload: &str) -> Vec<u8> {
        DirectMessageAppUpdate::encode(instance, serial, payload.as_bytes(), "", Vec::new(), 0)
            .unwrap()
    }

    async fn receive(
        &self,
        content_type: &str,
        payload: &[u8],
        schema_version: u16,
        marker: u8,
        now_ms: u64,
    ) -> Result<hub_core::ids::PacketId, hub_app::FriendPacketIngressError> {
        // A1: a message-creating DM carries the peer's salt for this marker and its bound id.
        let delivery_id = hub_store::dm_id_fixtures::fixture_delivery(
            self.peer.root.account_id(),
            content_type,
            [marker; 16],
        );
        let payload = &hub_store::dm_id_fixtures::salted(delivery_id, content_type, payload);
        let packet = encrypt_packet(
            &self.peer.device,
            &self.peer.manifest,
            &self.local.manifest,
            PacketMetadata {
                delivery_id,
                delivery_revision: 0,
                packet_seq: u64::from(marker),
                created_at_ms: now_ms,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(content_type.to_owned()).unwrap(),
                schema_version,
                payload_class: PayloadClass::INLINE,
            },
            payload,
            &mut PatternEntropy(marker.wrapping_add(40)),
        )
        .unwrap();
        let (authority, authority_plan) = content_friend::packet_authority(&self.peer, &packet);
        let body = FriendPacketBody {
            ext: Default::default(),
            version: WireVersion::new(),
            authority,
            packet,
        };
        let evidence = content_friend::finalize_authority(&body.authority, &authority_plan);
        let live = support::live_authenticated_peer(self.peer.endpoint_secret.clone()).await;
        FriendPacketIngress::with_clock(
            Arc::clone(&self.app),
            Arc::clone(&self.local.device),
            proof_bytes(&self.local),
            receive_time,
        )
        .unwrap()
        .receive_with_finalized_authority(live.peer(), body.clone(), &evidence)
        .map(|_| body.packet.packet_id)
    }

    fn instance(&self, instance: [u8; 16]) -> Option<hub_store::WebxdcInstance> {
        self.app
            .webxdc()
            .instance(self.local_account(), &instance)
            .unwrap()
    }

    fn updates(&self, instance: [u8; 16]) -> Vec<HubUpdate> {
        let Some(record) = self.instance(instance) else {
            return Vec::new();
        };
        self.app
            .webxdc()
            .updates(&self.key(), &record, 0, 100)
            .unwrap()
            .into_iter()
            .map(|update| HubUpdate {
                serial: update.serial,
                sequence: update.sequence,
                payload: update.payload,
                sender: update.sender,
            })
            .collect()
    }

    fn deleted(target: DeliveryId) -> Vec<u8> {
        encode_canonical_body(&DirectMessageDelete {
            version: WireVersion::new(),
            target,
            ext: Default::default(),
        })
        .unwrap()
    }
}

struct HubUpdate {
    serial: u64,
    sequence: u64,
    payload: Vec<u8>,
    sender: hub_app::webxdc::WebxdcSender,
}

fn receive_time() -> u64 {
    3_000
}

fn proof_bytes(account: &LocalAccount) -> ManifestProofBytes {
    ManifestProofBytes::new(
        encode_canonical_body(&ManifestGovernanceProof {
            ext: Default::default(),
            version: WireVersion::new(),
            manifest: hub_core::codec::CanonicalBytes::from_value(&(account.manifest.clone()))
                .unwrap(),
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

const SALT: [u8; 32] = [0x22; 32];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_meta_without_the_bundle_hash_is_dropped_alone() {
    let fixture = Fixture::new().await;
    let mut old = fixture.instance_message(fixture.dm_instance(), SALT);
    old.truncate(old.len() - 32);
    assert!(
        fixture
            .receive(DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, &old, 1, 1, 1_000,)
            .await
            .is_err(),
        "a meta without its bundle hash is not a message this build opens"
    );
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            2,
            1_100,
        )
        .await
        .unwrap();
    assert!(fixture.instance(fixture.dm_instance()).is_some());
    let page = fixture
        .app
        .store()
        .message_archive()
        .page(fixture.local_account(), fixture.peer_account(), None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1, "the valid message still loads");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_peer_creates_the_instance_and_its_updates_are_verified_deduped_and_ordered() {
    let fixture = Fixture::new().await;
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            1,
            1_000,
        )
        .await
        .unwrap();
    let record = fixture
        .instance(fixture.dm_instance())
        .expect("the instance row");
    assert_eq!(record.account, fixture.local_account());
    assert_eq!(record.dm_peer(), Some(fixture.peer_account()));
    assert_eq!(record.created_by, fixture.peer_account());
    assert_eq!(record.context(), WebxdcContext::Dm);
    assert_eq!(record.salt, SALT);
    assert_eq!(record.manifest_name, "Shared list");
    assert_eq!(record.icon_hash, Some([0x94; 32]));
    assert_eq!(record.next_sequence, 1);

    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 1, r#"{"n":1}"#),
            1,
            2,
            1_100,
        )
        .await
        .unwrap();
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 2, r#"{"n":2}"#),
            1,
            3,
            1_200,
        )
        .await
        .unwrap();
    // The same author sequence and body, delivered again: no second row.
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 2, r#"{"n":2}"#),
            1,
            4,
            1_300,
        )
        .await
        .unwrap();
    let updates = fixture.updates(fixture.dm_instance());
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0].serial, 1);
    assert_eq!(updates[0].sequence, 1);
    assert_eq!(updates[1].serial, 2);
    assert_eq!(updates[1].sequence, 2);
    assert_eq!(updates[1].payload, br#"{"n":2}"#.to_vec());

    // The app's sender metadata is the peer's per-instance address, and the
    // author's own `selfAddr` view of the same account is the same string.
    let address_key = hub_crypto::WebxdcAddressKey::for_instance_salt(&SALT);
    assert_eq!(
        updates[0].sender.addr,
        address_key.account_addr(fixture.peer_account())
    );
    assert_eq!(
        updates[0].sender.device,
        address_key.device_addr(fixture.peer.device.device_id())
    );
    // A conflict on the same author sequence changes nothing.
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 2, r#"{"n":9}"#),
            1,
            5,
            1_400,
        )
        .await
        .unwrap();
    assert_eq!(fixture.updates(fixture.dm_instance()).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_build_that_does_not_know_the_update_parks_it() {
    let fixture = Fixture::new().await;
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            1,
            1_000,
        )
        .await
        .unwrap();
    // A later build's update type is unknown here and is parked: an older
    // build must not crash and must keep the packet for a newer one.
    fixture
        .receive(
            "application/vnd.hub.direct-message-app-update.v2",
            &fixture.update(fixture.dm_instance(), 1, r#"{"n":1}"#),
            1,
            2,
            1_100,
        )
        .await
        .unwrap();
    assert!(fixture.updates(fixture.dm_instance()).is_empty());
    let parked = fixture
        .app
        .store()
        .parked_unknown(
            ParkedUnknownCategory::DirectMessageContent,
            fixture.peer_account(),
        )
        .unwrap();
    assert_eq!(parked.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_that_arrives_before_its_instance_is_applied_when_the_instance_lands() {
    let fixture = Fixture::new().await;
    // The mailbox or a sibling's live history can deliver an update before the
    // instance message. The packet is receipted and the update waits.
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 1, r#"{"n":1}"#),
            1,
            1,
            1_000,
        )
        .await
        .expect("the packet must still be receipted");
    assert!(fixture.instance(fixture.dm_instance()).is_none());
    assert!(fixture.updates(fixture.dm_instance()).is_empty());
    assert_eq!(
        fixture
            .app
            .store()
            .webxdc_state()
            .pending_updates(
                &fixture.key(),
                fixture.local_account(),
                &fixture.dm_instance()
            )
            .unwrap()
            .len(),
        1,
        "the update waits for its instance"
    );

    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            2,
            1_100,
        )
        .await
        .unwrap();
    let updates = fixture.updates(fixture.dm_instance());
    assert_eq!(updates.len(), 1, "the waiting update is applied");
    assert_eq!(updates[0].payload, br#"{"n":1}"#.to_vec());
}

/// Review H3: the seen mark is the card's unread state only. An app that keeps
/// no state of its own rebuilds it from serial 0 on every open, so a reopen after
/// the view marked every update seen still hands it every stored update.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reopen_after_the_seen_mark_still_delivers_every_update() {
    let fixture = Fixture::new().await;
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            1,
            1_000,
        )
        .await
        .unwrap();
    for (marker, serial) in [(2_u8, 1_u64), (3, 2), (4, 3)] {
        fixture
            .receive(
                WEBXDC_UPDATE_CONTENT_TYPE,
                &fixture.update(fixture.dm_instance(), serial, r#"{"item":1}"#),
                1,
                marker,
                1_000 + serial,
            )
            .await
            .unwrap();
    }
    let record = fixture.instance(fixture.dm_instance()).unwrap();
    let first = fixture
        .app
        .webxdc()
        .updates(&fixture.key(), &record, 0, 64)
        .unwrap();
    assert_eq!(first.len(), 3);
    fixture
        .app
        .webxdc()
        .mark_seen(
            fixture.local_account(),
            &fixture.dm_instance(),
            first[2].max_serial,
        )
        .unwrap();
    let record = fixture.instance(fixture.dm_instance()).unwrap();
    let reopened = fixture
        .app
        .webxdc()
        .updates(&fixture.key(), &record, 0, 64)
        .unwrap();
    assert_eq!(
        reopened
            .iter()
            .map(|update| update.serial)
            .collect::<Vec<_>>(),
        vec![1, 2, 3],
        "a reopen asking from 0 gets every stored update, whatever the seen mark"
    );
    assert_eq!(record.last_seen_serial, 3);
}

/// HUNT-apps-6: a friend's DM naming an instance id its conversation does not derive (here
/// one taken from elsewhere) still lands as a DM, but starts no app.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dm_naming_an_id_its_conversation_does_not_derive_starts_no_app() {
    let fixture = Fixture::new().await;
    let foreign = [0x21; 16];
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(foreign, SALT),
            1,
            1,
            1_000,
        )
        .await
        .expect("the DM lands");
    assert!(fixture.instance(foreign).is_none());
    assert!(
        fixture
            .app
            .webxdc()
            .instances(fixture.local_account())
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_non_json_update_is_receipted_but_not_stored() {
    let fixture = Fixture::new().await;
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            1,
            1_000,
        )
        .await
        .unwrap();
    // The app update contract says the payload is JSON text; a friend's
    // non-JSON body must not be stored as a row that later wedges opening.
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 1, "hello"),
            1,
            2,
            1_100,
        )
        .await
        .expect("the packet must still be receipted");
    assert!(
        fixture.updates(fixture.dm_instance()).is_empty(),
        "a non-JSON payload must not be stored"
    );
    let record = fixture
        .instance(fixture.dm_instance())
        .expect("the instance is unchanged");
    assert_eq!(record.dropped_updates, 1, "the drop is counted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_the_conversation_removes_the_instance_and_its_updates() {
    let fixture = Fixture::new().await;
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            1,
            1_000,
        )
        .await
        .unwrap();
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 1, r#"{"n":1}"#),
            1,
            2,
            1_100,
        )
        .await
        .unwrap();
    assert_eq!(fixture.updates(fixture.dm_instance()).len(), 1);
    let (removed, _) = fixture
        .app
        .store()
        .message_archive()
        .clear_conversation_with_outcome_at(fixture.local_account(), fixture.peer_account(), 1_200)
        .unwrap();
    assert!(removed >= 1, "the conversation had a message to clear");
    assert!(
        fixture.instance(fixture.dm_instance()).is_none(),
        "the cleared conversation's mini app instance is gone"
    );
    assert!(
        fixture.updates(fixture.dm_instance()).is_empty(),
        "the cleared conversation's updates are gone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_the_instance_message_removes_the_instance_and_its_updates() {
    let fixture = Fixture::new().await;
    fixture
        .receive(
            DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
            &fixture.instance_message(fixture.dm_instance(), SALT),
            1,
            1,
            1_000,
        )
        .await
        .unwrap();
    fixture
        .receive(
            WEBXDC_UPDATE_CONTENT_TYPE,
            &fixture.update(fixture.dm_instance(), 1, r#"{"n":1}"#),
            1,
            2,
            1_100,
        )
        .await
        .unwrap();
    assert_eq!(fixture.updates(fixture.dm_instance()).len(), 1);
    let instance_delivery = fixture
        .instance(fixture.dm_instance())
        .unwrap()
        .dm_delivery()
        .unwrap();
    fixture
        .receive(
            hub_core::direct_message::DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
            &Fixture::deleted(instance_delivery),
            1,
            3,
            1_200,
        )
        .await
        .unwrap();
    assert!(fixture.instance(fixture.dm_instance()).is_none());
    assert!(fixture.updates(fixture.dm_instance()).is_empty());
}
