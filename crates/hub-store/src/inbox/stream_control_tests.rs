use crate::{
    AudioControl, AudioSessionState, InboxReceiveContext, InboxReceiveKind, InboxStoreError,
    OutboxAllocation, OutboxStoreError, SenderSelector, Store, StreamControl, StreamSessionState,
    StreamSessionStoreError,
};
use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountPeerGovernanceFrontiers, AccountViewCheckpoint, AccountViewIdBody,
        AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    audio::{
        AUDIO_OFFER_CONTENT_TYPE, AudioCodecProfile, AudioOffer, AudioParticipant, AudioScope,
        AudioScopeKind, AudioSessionContext,
    },
    bounded::BoundedVec,
    codec::encode_canonical_body as encode,
    device_sync::SyncHeads,
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{
        AccountId, AudioSessionId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId,
        ManifestId, RelationshipEventId, StreamSessionId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    peer_governance::{
        PeerGovernanceEvidenceSetHashBody, PeerGovernanceFrontier,
        derive_peer_governance_evidence_set_hash,
    },
    receipt::ReceiptUnsigned,
    relationship_store::RelationshipQuarantineFrontier,
    stream::{
        STREAM_ACCEPT_CONTENT_TYPE, STREAM_OFFER_CONTENT_TYPE, StreamAccept, StreamFeatureId,
        StreamOffer,
    },
    view::{
        ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
        RelationshipGovernanceHeads,
    },
    wire::{
        ContactState, ContentType, PacketKind, PayloadClass, ReceiptStatus, StreamAdmissionSecret,
        StreamContentBinding, StreamDirection, WireVersion,
    },
};
use hub_crypto::{
    AccountMnemonic, CryptoError, DeviceKeyBundle, EntropyError, EntropySource, PacketMetadata,
    RootSigningKey, VerifiedPacket, VerifiedReceipt, decrypt_verified_packet, encrypt_packet,
    encrypt_packet_with_nonce, verify_receipt_for_manifest,
};
use hub_viewbase::validate_complete_governance;
const OFFERER_MNEMONIC: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct Fixture {
    offerer_account: AccountId,
    answerer_account: AccountId,
    offerer: DeviceKeyBundle,
    offerer_root: RootSigningKey,
    offerer_governance: Vec<RootGovernanceEnvelope>,
    answerer: DeviceKeyBundle,
    offerer_manifest: DeviceManifest,
    answerer_manifest: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let offerer_root = AccountMnemonic::import(OFFERER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let offerer_account = offerer_root.account_id();
        let answerer_account = AccountId::from_bytes([2; 32]);
        let offerer = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let answerer = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let authorization = offerer_root
            .authorize_device(
                &offerer,
                IrohEndpointId::from_bytes([1; 32]),
                MailboxInboxId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let offerer_governance = vec![authorization];
        let offerer_manifest = validate_complete_governance(offerer_account, &offerer_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let answerer_manifest = manifest(answerer_account, &answerer, 2);
        Self {
            offerer_account,
            answerer_account,
            offerer,
            offerer_root,
            offerer_governance,
            answerer,
            offerer_manifest,
            answerer_manifest,
        }
    }

    fn governance_after_offerer_revoke(&self) -> Vec<RootGovernanceEnvelope> {
        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(130)).unwrap();
        let authorization = self
            .offerer_root
            .authorize_device(
                &replacement,
                IrohEndpointId::from_bytes([3; 32]),
                self.offerer_manifest.id_body.mailbox_inbox_id,
                GovernanceRefs::new(vec![self.offerer_governance[0].unsigned.governance_op_id])
                    .unwrap(),
                1,
            )
            .unwrap();
        let revoke = self
            .offerer_root
            .revoke_device(
                self.offerer.device_id(),
                self.offerer.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        vec![self.offerer_governance[0].clone(), authorization, revoke]
    }

    fn offer(&self, session_marker: u8, created_at_ms: u64, expires_at_ms: u64) -> StreamOffer {
        StreamOffer {
            version: WireVersion::new(),
            session_id: StreamSessionId::from_bytes([session_marker; 16]),
            offerer_account_id: self.offerer_account,
            offerer_device_id: self.offerer.device_id(),
            offerer_device_generation: self.offerer.generation(),
            offerer_manifest_id: self.offerer_manifest.manifest_id,
            answerer_account_id: self.answerer_account,
            feature_id: StreamFeatureId::new("test.bytes".to_owned()).unwrap(),
            content_binding: StreamContentBinding::from_bytes([session_marker; 32]),
            direction: StreamDirection::BIDIRECTIONAL,
            max_bytes_per_lane: 4_096,
            max_duration_ms: 20_000,
            created_at_ms,
            expires_at_ms,
        }
    }

    fn incoming_offer(
        &self,
        offer: &StreamOffer,
        delivery_marker: u8,
        packet_seq: u64,
        decrypt_at_ms: u64,
    ) -> (VerifiedPacket, Vec<u8>) {
        let plaintext = encode(offer).unwrap();
        let envelope = encrypt_packet(
            &self.offerer,
            &self.offerer_manifest,
            &self.answerer_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([delivery_marker; 16]),
                delivery_revision: 0,
                packet_seq,
                created_at_ms: offer.created_at_ms,
                expires_at_ms: Some(offer.expires_at_ms),
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(STREAM_OFFER_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::SESSION_CONTROL,
            },
            &plaintext,
            &mut PatternEntropy(delivery_marker),
        )
        .unwrap();
        let (verified, opened) = decrypt_verified_packet(
            &self.answerer,
            &self.answerer_manifest,
            &self.offerer_manifest,
            &envelope,
            decrypt_at_ms,
        )
        .unwrap();
        assert_eq!(opened, plaintext);
        (verified, plaintext)
    }

    fn audio_offer(
        &self,
        session_marker: u8,
        created_at_ms: u64,
        expires_at_ms: u64,
    ) -> AudioOffer {
        AudioOffer {
            version: WireVersion::new(),
            context: AudioSessionContext {
                session_id: AudioSessionId::from_bytes([session_marker; 16]),
                offerer: AudioParticipant {
                    account_id: self.offerer_account,
                    device_id: self.offerer.device_id(),
                    device_generation: self.offerer.generation(),
                    manifest_id: self.offerer_manifest.manifest_id,
                },
                answerer: AudioParticipant {
                    account_id: self.answerer_account,
                    device_id: self.answerer.device_id(),
                    device_generation: self.answerer.generation(),
                    manifest_id: self.answerer_manifest.manifest_id,
                },
                scope: AudioScope {
                    kind: AudioScopeKind::DIRECT,
                    room_id: None,
                    room_authority: None,
                },
                codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
                channels: hub_core::limits::AUDIO_CHANNELS,
                sample_rate_hz: hub_core::limits::AUDIO_SAMPLE_RATE_HZ,
                frame_duration_ms: hub_core::limits::AUDIO_FRAME_DURATION_MS,
                min_bitrate_bps: 16_000,
                max_bitrate_bps: 48_000,
                max_duration_ms: 20_000,
            },
            created_at_ms,
            expires_at_ms,
        }
    }

    fn incoming_audio_offer(
        &self,
        offer: &AudioOffer,
        delivery_marker: u8,
        packet_seq: u64,
        decrypt_at_ms: u64,
    ) -> (VerifiedPacket, Vec<u8>) {
        let plaintext = encode(offer).unwrap();
        let envelope = encrypt_packet(
            &self.offerer,
            &self.offerer_manifest,
            &self.answerer_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([delivery_marker; 16]),
                delivery_revision: 0,
                packet_seq,
                created_at_ms: offer.created_at_ms,
                expires_at_ms: Some(offer.expires_at_ms),
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(AUDIO_OFFER_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::SESSION_CONTROL,
            },
            &plaintext,
            &mut PatternEntropy(delivery_marker),
        )
        .unwrap();
        let (verified, opened) = decrypt_verified_packet(
            &self.answerer,
            &self.answerer_manifest,
            &self.offerer_manifest,
            &envelope,
            decrypt_at_ms,
        )
        .unwrap();
        assert_eq!(opened, plaintext);
        (verified, plaintext)
    }

    fn receipt(&self, context: InboxReceiveContext<'_>, received_at_ms: u64) -> VerifiedReceipt {
        let receipt = self
            .answerer
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.answerer.device_id(),
                receiving_device_generation: self.answerer.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms,
            })
            .unwrap();
        verify_receipt_for_manifest(&receipt, &self.answerer_manifest).unwrap()
    }

    fn authority_guard(&self, store: &Store) -> crate::PeerGovernanceFrontierGuard {
        store
            .peer_governance()
            .snapshot_with_guard(self.answerer_account, self.offerer_account)
            .unwrap()
            .1
    }
}

#[test]
fn outbound_conflict_rolls_back_allocator_and_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_outbound_accepted_checkpoint(&store, &fixture);
    let offer = fixture.offer(10, 1_000, 20_000);
    let first = enqueue_offer(&store, &fixture, &offer, &mut PatternEntropy(70)).unwrap();
    assert_eq!(first.envelope.packet_seq, 1);

    let error = enqueue_offer(&store, &fixture, &offer, &mut PatternEntropy(80)).unwrap_err();
    assert!(matches!(
        error,
        OutboxStoreError::StreamSession(StreamSessionStoreError::Conflict)
    ));
    assert_eq!(store.outbox().pending_due(u64::MAX, 10).unwrap().len(), 1);

    let next = fixture.offer(11, 1_100, 20_100);
    let second = enqueue_offer(&store, &fixture, &next, &mut PatternEntropy(90)).unwrap();
    assert_eq!(second.envelope.packet_seq, 2);
}

#[test]
fn outbound_accept_is_ciphertext_only() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let offer = fixture.offer(20, 1_000, 20_000);
    let (verified, plaintext) = fixture.incoming_offer(&offer, 21, 1, 1_500);
    store
        .inbox()
        .receive_stream_offer(
            &verified,
            &fixture.authority_guard(&store),
            &plaintext,
            1_500,
            |context| Ok(fixture.receipt(context, 1_500)),
        )
        .unwrap();

    let accept = StreamAccept {
        version: WireVersion::new(),
        session_id: offer.session_id,
        offer_packet_id: verified.envelope().packet_id,
        offerer_account_id: offer.offerer_account_id,
        offerer_device_id: offer.offerer_device_id,
        offerer_device_generation: offer.offerer_device_generation,
        answerer_account_id: offer.answerer_account_id,
        answerer_device_id: fixture.answerer.device_id(),
        answerer_device_generation: fixture.answerer.generation(),
        answerer_manifest_id: fixture.answerer_manifest.manifest_id,
        feature_id: offer.feature_id.clone(),
        content_binding: offer.content_binding,
        direction: offer.direction,
        accepted_bytes_per_lane: 2_048,
        accepted_duration_ms: 10_000,
        admission_secret: StreamAdmissionSecret::from_bytes([0xD1; 32]),
        created_at_ms: 2_000,
        expires_at_ms: 21_000,
    };
    let payload = encode(&accept).unwrap();
    let delivery = store
        .outbox()
        .enqueue_new_stream_control(
            SenderSelector {
                account_id: fixture.answerer_account,
                device_id: fixture.answerer.device_id(),
                device_generation: fixture.answerer.generation(),
            },
            fixture.offerer_account,
            &[],
            StreamControl::Accept(&accept),
            &mut PatternEntropy(100),
            |allocation, entropy| {
                encrypt_control(
                    allocation,
                    &fixture.answerer,
                    &fixture.answerer_manifest,
                    &fixture.offerer_manifest,
                    STREAM_ACCEPT_CONTENT_TYPE,
                    accept.created_at_ms,
                    accept.expires_at_ms,
                    &payload,
                    entropy,
                )
            },
        )
        .unwrap();

    assert_eq!(
        store
            .outbox()
            .payload_source(delivery.envelope.delivery_id)
            .unwrap(),
        None
    );
    let record = store
        .stream_sessions()
        .get(fixture.answerer_account, offer.session_id)
        .unwrap()
        .unwrap();
    assert_eq!(record.state, StreamSessionState::Accepted);
    assert_eq!(
        record.acceptance.unwrap().admission_capability_id,
        accept.admission_capability_id()
    );
}

#[test]
fn inbound_conflict_duplicate_expiry_and_lookup_are_durable() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let original_envelope;
    let original_packet_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        install_accepted_checkpoint(&store, &fixture);
        let offer = fixture.offer(30, 1_000, 20_000);
        let (verified, plaintext) = fixture.incoming_offer(&offer, 31, 1, 1_500);
        original_envelope = verified.envelope().clone();
        original_packet_id = original_envelope.packet_id;
        let first = store
            .inbox()
            .receive_stream_offer(
                &verified,
                &fixture.authority_guard(&store),
                &plaintext,
                1_500,
                |context| Ok(fixture.receipt(context, 1_500)),
            )
            .unwrap();
        assert_eq!(first.kind, InboxReceiveKind::NewDelivery);
        let duplicate = store
            .inbox()
            .receive_stream_offer(
                &verified,
                &fixture.authority_guard(&store),
                &plaintext,
                1_500,
                |_| panic!("duplicate must reuse durable receipt"),
            )
            .unwrap();
        assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
        assert_eq!(duplicate.receipt, first.receipt);

        let conflicting = fixture.offer(30, 1_100, 20_100);
        let (conflict_packet, conflict_plaintext) =
            fixture.incoming_offer(&conflicting, 32, 2, 1_500);
        let conflict_packet_id = conflict_packet.envelope().packet_id;
        let error = store
            .inbox()
            .receive_stream_offer(
                &conflict_packet,
                &fixture.authority_guard(&store),
                &conflict_plaintext,
                1_500,
                |context| Ok(fixture.receipt(context, 1_500)),
            )
            .unwrap_err();
        assert!(matches!(
            error,
            InboxStoreError::StreamSession(StreamSessionStoreError::Conflict)
        ));
        assert_eq!(
            store.inbox().lookup_packet(conflict_packet_id).unwrap(),
            None
        );
        assert_eq!(
            store.inbox().lookup_receipt(conflict_packet_id).unwrap(),
            None
        );

        let expired = fixture.offer(31, 1_000, 2_000);
        let (expired_packet, expired_plaintext) = fixture.incoming_offer(&expired, 33, 3, 1_999);
        let expired_packet_id = expired_packet.envelope().packet_id;
        assert!(matches!(
            store.inbox().receive_stream_offer(
                &expired_packet,
                &fixture.authority_guard(&store),
                &expired_plaintext,
                2_000,
                |context| Ok(fixture.receipt(context, 2_000)),
            ),
            Err(InboxStoreError::StreamControlExpired)
        ));
        assert_eq!(
            store.inbox().lookup_packet(expired_packet_id).unwrap(),
            None
        );
    }

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened.inbox().lookup_packet(original_packet_id).unwrap(),
        Some(original_envelope)
    );
}

#[test]
fn revoked_sender_manifest_rejects_stream_control_without_inbox_effects() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.answerer_account,
            fixture.offerer_account,
            &fixture.governance_after_offerer_revoke(),
        )
        .unwrap();
    let offer = fixture.offer(40, 1_000, 20_000);
    let (packet, plaintext) = fixture.incoming_offer(&offer, 41, 1, 1_500);

    let error = store
        .inbox()
        .receive_stream_offer(
            &packet,
            &fixture.authority_guard(&store),
            &plaintext,
            1_500,
            |_| panic!("stale sender must not build a receipt"),
        )
        .unwrap_err();

    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .replay_snapshot(
                fixture.offerer_account,
                fixture.offerer.device_id(),
                fixture.offerer.generation(),
            )
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .stream_sessions()
            .get(fixture.answerer_account, offer.session_id)
            .unwrap(),
        None
    );
}

#[test]
fn audio_inbox_duplicate_expiry_restart_and_outbox_atomicity() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new();
    let offer = fixture.audio_offer(60, 1_000, 20_000);
    let packet_id;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        install_accepted_checkpoint(&store, &fixture);
        let (verified, plaintext) = fixture.incoming_audio_offer(&offer, 61, 1, 1_500);
        packet_id = verified.envelope().packet_id;
        let first = store
            .inbox()
            .receive_audio_offer(
                &verified,
                &fixture.authority_guard(&store),
                &plaintext,
                1_500,
                |context| Ok(fixture.receipt(context, 1_500)),
            )
            .unwrap();
        assert_eq!(first.kind, InboxReceiveKind::NewDelivery);
        let duplicate = store
            .inbox()
            .receive_audio_offer(
                &verified,
                &fixture.authority_guard(&store),
                &plaintext,
                1_500,
                |_| panic!("duplicate must reuse durable receipt"),
            )
            .unwrap();
        assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);
        assert_eq!(duplicate.receipt, first.receipt);
        assert_eq!(
            store
                .audio_sessions()
                .get(fixture.answerer_account, offer.context.session_id)
                .unwrap()
                .unwrap()
                .state,
            AudioSessionState::Offered
        );

        let expired = fixture.audio_offer(62, 1_000, 2_000);
        let (expired_packet, expired_plaintext) =
            fixture.incoming_audio_offer(&expired, 63, 2, 1_999);
        assert!(matches!(
            store.inbox().receive_audio_offer(
                &expired_packet,
                &fixture.authority_guard(&store),
                &expired_plaintext,
                2_000,
                |context| Ok(fixture.receipt(context, 2_000)),
            ),
            Err(InboxStoreError::AudioControlExpired)
        ));
        assert_eq!(
            store
                .audio_sessions()
                .get(fixture.answerer_account, expired.context.session_id)
                .unwrap(),
            None
        );
    }

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert!(reopened.inbox().lookup_packet(packet_id).unwrap().is_some());
    drop(reopened);

    let outgoing_directory = tempfile::tempdir().unwrap();
    let outgoing = Store::open(Some(outgoing_directory.path())).unwrap();
    install_outbound_accepted_checkpoint(&outgoing, &fixture);
    let first = enqueue_audio_offer(&outgoing, &fixture, &offer, &mut PatternEntropy(70)).unwrap();
    assert_eq!(first.envelope.packet_seq, 1);
    let error =
        enqueue_audio_offer(&outgoing, &fixture, &offer, &mut PatternEntropy(80)).unwrap_err();
    assert!(matches!(
        error,
        OutboxStoreError::AudioSession(crate::AudioSessionStoreError::Conflict)
    ));
    assert_eq!(
        outgoing.outbox().pending_due(u64::MAX, 10).unwrap().len(),
        1
    );
}

fn enqueue_offer(
    store: &Store,
    fixture: &Fixture,
    offer: &StreamOffer,
    entropy: &mut impl EntropySource,
) -> Result<crate::OutboxDelivery, OutboxStoreError> {
    let payload = encode(offer)?;
    store.outbox().enqueue_new_stream_control(
        SenderSelector {
            account_id: fixture.offerer_account,
            device_id: fixture.offerer.device_id(),
            device_generation: fixture.offerer.generation(),
        },
        fixture.answerer_account,
        &[],
        StreamControl::Offer(offer),
        entropy,
        |allocation, entropy| {
            encrypt_control(
                allocation,
                &fixture.offerer,
                &fixture.offerer_manifest,
                &fixture.answerer_manifest,
                STREAM_OFFER_CONTENT_TYPE,
                offer.created_at_ms,
                offer.expires_at_ms,
                &payload,
                entropy,
            )
        },
    )
}

fn enqueue_audio_offer(
    store: &Store,
    fixture: &Fixture,
    offer: &AudioOffer,
    entropy: &mut impl EntropySource,
) -> Result<crate::OutboxDelivery, OutboxStoreError> {
    let payload = encode(offer)?;
    store.outbox().enqueue_new_audio_control(
        SenderSelector {
            account_id: fixture.offerer_account,
            device_id: fixture.offerer.device_id(),
            device_generation: fixture.offerer.generation(),
        },
        fixture.answerer_account,
        &[],
        AudioControl::Offer(offer),
        entropy,
        |allocation, entropy| {
            encrypt_control(
                allocation,
                &fixture.offerer,
                &fixture.offerer_manifest,
                &fixture.answerer_manifest,
                AUDIO_OFFER_CONTENT_TYPE,
                offer.created_at_ms,
                offer.expires_at_ms,
                &payload,
                entropy,
            )
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn encrypt_control(
    allocation: OutboxAllocation,
    sender: &DeviceKeyBundle,
    sender_manifest: &DeviceManifest,
    recipient_manifest: &DeviceManifest,
    content_type: &str,
    created_at_ms: u64,
    expires_at_ms: u64,
    plaintext: &[u8],
    entropy: &mut impl EntropySource,
) -> Result<hub_core::packet::PacketEnvelope, CryptoError> {
    encrypt_packet_with_nonce(
        sender,
        sender_manifest,
        recipient_manifest,
        PacketMetadata {
            delivery_id: allocation.delivery_id,
            delivery_revision: allocation.delivery_revision,
            packet_seq: allocation.packet_seq,
            created_at_ms,
            expires_at_ms: Some(expires_at_ms),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(content_type.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::SESSION_CONTROL,
        },
        allocation.nonce,
        plaintext,
        entropy,
    )
}

fn install_accepted_checkpoint(store: &Store, fixture: &Fixture) {
    let local = fixture.answerer_account;
    let peer = fixture.offerer_account;
    let peer_frontier = store
        .peer_governance()
        .merge_verified_closure(local, peer, &fixture.offerer_governance)
        .unwrap();
    put_accepted_checkpoint(
        store,
        &fixture.answerer_manifest,
        peer_frontier,
        provenance(51, peer, fixture.offerer_manifest.manifest_id),
        provenance(52, local, fixture.answerer_manifest.manifest_id),
    );
}

/// Outbound GENERIC controls require the offerer's own view of the answerer as an accepted
/// contact. The answerer has no signed governance here, so its peer frontier is empty.
fn install_outbound_accepted_checkpoint(store: &Store, fixture: &Fixture) {
    let local = fixture.offerer_account;
    let peer = fixture.answerer_account;
    let evidence = PeerGovernanceEvidenceSetHashBody::new(local, peer, Vec::new()).unwrap();
    let peer_frontier = PeerGovernanceFrontier {
        version: WireVersion::new(),
        local_account: local,
        peer_account: peer,
        revision: 0,
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&evidence).unwrap(),
        record_count: 0,
        canonical_bytes: 0,
        refresh_required: false,
    };
    put_accepted_checkpoint(
        store,
        &fixture.offerer_manifest,
        peer_frontier,
        provenance(53, peer, fixture.answerer_manifest.manifest_id),
        provenance(54, local, fixture.offerer_manifest.manifest_id),
    );
}

fn put_accepted_checkpoint(
    store: &Store,
    local_manifest: &DeviceManifest,
    peer_frontier: PeerGovernanceFrontier,
    requested: RelationshipEventProvenance,
    accepted: RelationshipEventProvenance,
) {
    let local = local_manifest.id_body.account_id;
    let peer = peer_frontier.peer_account;
    let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: local,
        peer_account: peer,
        generation: 1,
    });
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: local,
        manifest: local_manifest.clone(),
        source_heads: BoundedVec::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(vec![ContactView {
            version: WireVersion::new(),
            peer_account: peer,
            state: ContactState::ACCEPTED,
            request_id: Some(FriendRequestId::from_bytes([50; 16])),
            requested: Some(requested),
            accepted: Some(accepted),
            private_policy_operation_id: None,
        }])
        .unwrap(),
        created_rooms: BoundedVec::new(Vec::new()).unwrap(),
        room_memberships: BoundedVec::new(Vec::new()).unwrap(),
        activity_retention: None,
        activity: BoundedVec::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: local,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: local,
            governance_heads: local_manifest.id_body.governance_heads.clone(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(local).unwrap(),
            documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                document_id: descriptor.derive_document_id().unwrap(),
                descriptor,
                revision: 1,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }])
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![peer_frontier]).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();
    crate::account_view::put_trusted_checkpoint_for_test(store, &checkpoint);
}

fn provenance(
    marker: u8,
    event_account: AccountId,
    author_manifest_id: ManifestId,
) -> RelationshipEventProvenance {
    RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id,
        governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
    }
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle, marker: u8) -> DeviceManifest {
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([marker; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
