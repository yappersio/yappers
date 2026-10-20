use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE, AudioAccept, AudioCodecProfile, AudioOffer, AudioParticipant,
        AudioReject, AudioScope, AudioScopeKind, AudioSessionContext, AudioStop,
    },
    bounded::{BoundedBytes, BoundedVec},
    ids::{AccountId, AudioSessionId, DeliveryId, DeviceId, EncryptionKeyId, ManifestId, PacketId},
    packet::{PacketEnvelope, RecipientKeySlot},
    wire::{
        AudioAdmissionSecret, AudioRejectReason, AudioStopReason, ContentType, Ed25519Signature,
        HpkeEncapsulation, KeyWrapSuite, PacketKind, PacketNonce, PayloadClass, WireVersion,
        WrappedKeyCiphertext,
    },
};
use redb::{ReadableDatabase, ReadableTable};

use super::*;

struct Fixture {
    context: AudioSessionContext,
    offer: AudioOffer,
    offer_envelope: PacketEnvelope,
}

impl Fixture {
    fn new(marker: u8) -> Self {
        let offerer = participant(1, 3, 5, 7);
        let answerer = participant(2, 4, 6, 9);
        let context = AudioSessionContext {
            session_id: AudioSessionId::from_bytes([marker; 16]),
            offerer,
            answerer,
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
        };
        let offer = AudioOffer {
            ext: Default::default(),
            version: WireVersion::new(),
            context,
            created_at_ms: 1_000,
            expires_at_ms: 20_000,
        };
        let offer_envelope = envelope(
            10,
            offerer,
            answerer.account_id,
            AUDIO_OFFER_CONTENT_TYPE,
            offer.created_at_ms,
            offer.expires_at_ms,
        );
        Self {
            context,
            offer,
            offer_envelope,
        }
    }

    fn accept(&self, marker: u8, secret: [u8; 32]) -> (PacketEnvelope, AudioAccept) {
        let value = AudioAccept {
            ext: Default::default(),
            version: WireVersion::new(),
            context: self.context,
            offer_packet_id: self.offer_envelope.packet_id,
            selected_bitrate_bps: 24_000,
            admission_secret: AudioAdmissionSecret::from_bytes(secret),
            created_at_ms: 2_000,
            expires_at_ms: 21_000,
        };
        (
            envelope(
                marker,
                self.context.answerer,
                self.context.offerer.account_id,
                AUDIO_ACCEPT_CONTENT_TYPE,
                value.created_at_ms,
                value.expires_at_ms,
            ),
            value,
        )
    }

    fn reject(&self, marker: u8) -> (PacketEnvelope, AudioReject) {
        let value = AudioReject {
            ext: Default::default(),
            version: WireVersion::new(),
            context: self.context,
            offer_packet_id: self.offer_envelope.packet_id,
            actor: self.context.answerer,
            reason: AudioRejectReason::BUSY,
            created_at_ms: 2_000,
            expires_at_ms: 21_000,
        };
        (
            envelope(
                marker,
                self.context.answerer,
                self.context.offerer.account_id,
                AUDIO_REJECT_CONTENT_TYPE,
                value.created_at_ms,
                value.expires_at_ms,
            ),
            value,
        )
    }

    fn stop(&self, marker: u8, created_at_ms: u64) -> (PacketEnvelope, AudioStop) {
        let value = AudioStop {
            ext: Default::default(),
            version: WireVersion::new(),
            context: self.context,
            offer_packet_id: self.offer_envelope.packet_id,
            actor: self.context.offerer,
            reason: AudioStopReason::CANCELLED,
            created_at_ms,
            expires_at_ms: created_at_ms + 10_000,
        };
        (
            envelope(
                marker,
                self.context.offerer,
                self.context.answerer.account_id,
                AUDIO_STOP_CONTENT_TYPE,
                value.created_at_ms,
                value.expires_at_ms,
            ),
            value,
        )
    }
}

#[test]
fn accept_restart_persists_capability_only() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Fixture::new(20);
    let secret = [0xD1; 32];
    let capability;
    {
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            write_control(
                &store,
                fixture.context.offerer.account_id,
                &fixture.offer_envelope,
                AudioControl::Offer(&fixture.offer),
            )
            .unwrap(),
            AudioSessionWriteOutcome::Inserted
        );
        let (accept_envelope, accept) = fixture.accept(11, secret);
        capability = accept.admission_capability_id();
        assert_eq!(
            write_control(
                &store,
                fixture.context.offerer.account_id,
                &accept_envelope,
                AudioControl::Accept(&accept),
            )
            .unwrap(),
            AudioSessionWriteOutcome::Updated
        );
        let record = store
            .audio_sessions()
            .get(
                fixture.context.offerer.account_id,
                fixture.context.session_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(record.state, AudioSessionState::Accepted);
        assert_eq!(
            record.acceptance.unwrap().admission_capability_id,
            capability
        );

        let read = store.database().begin_read().unwrap();
        let table = read.open_table(schema::AUDIO_SESSIONS).unwrap();
        let (_, value) = table.iter().unwrap().next().unwrap().unwrap();
        let bytes = value.value();
        assert!(!bytes.windows(secret.len()).any(|window| window == secret));
        assert!(!bytes.windows(16).any(|window| window == [0xA5; 16]));
        assert!(!bytes.windows(16).any(|window| window == [0xB6; 16]));
    }

    let reopened = Store::open(Some(directory.path())).unwrap();
    let record = reopened
        .audio_sessions()
        .get(
            fixture.context.offerer.account_id,
            fixture.context.session_id,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        record.acceptance.unwrap().admission_capability_id,
        capability
    );
}

#[test]
fn duplicate_conflict_and_exact_offer_binding_fail_closed() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new(30);
    let local = fixture.context.answerer.account_id;
    assert_eq!(
        write_control(
            &store,
            local,
            &fixture.offer_envelope,
            AudioControl::Offer(&fixture.offer),
        )
        .unwrap(),
        AudioSessionWriteOutcome::Inserted
    );
    assert_eq!(
        write_control(
            &store,
            local,
            &fixture.offer_envelope,
            AudioControl::Offer(&fixture.offer),
        )
        .unwrap(),
        AudioSessionWriteOutcome::Unchanged
    );

    let mut conflicting = fixture.offer.clone();
    conflicting.context.max_duration_ms = 19_000;
    let error = write_control(
        &store,
        local,
        &fixture.offer_envelope,
        AudioControl::Offer(&conflicting),
    )
    .unwrap_err();
    assert!(matches!(error, AudioSessionStoreError::Conflict));

    let (reject_envelope, mut reject) = fixture.reject(12);
    reject.offer_packet_id = PacketId::from_bytes([0xEE; 32]);
    assert!(matches!(
        write_control(
            &store,
            local,
            &reject_envelope,
            AudioControl::Reject(&reject),
        ),
        Err(AudioSessionStoreError::OfferMismatch)
    ));
}

#[test]
fn reject_and_stop_are_terminal_and_expiry_is_enforced() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();

    let rejected = Fixture::new(40);
    let local = rejected.context.offerer.account_id;
    write_control(
        &store,
        local,
        &rejected.offer_envelope,
        AudioControl::Offer(&rejected.offer),
    )
    .unwrap();
    let (reject_envelope, reject) = rejected.reject(13);
    write_control(
        &store,
        local,
        &reject_envelope,
        AudioControl::Reject(&reject),
    )
    .unwrap();
    let (stop_envelope, stop) = rejected.stop(14, 3_000);
    assert!(matches!(
        write_control(&store, local, &stop_envelope, AudioControl::Stop(&stop),),
        Err(AudioSessionStoreError::InvalidTransition)
    ));

    let stopped = Fixture::new(41);
    write_control(
        &store,
        local,
        &stopped.offer_envelope,
        AudioControl::Offer(&stopped.offer),
    )
    .unwrap();
    let (stop_envelope, stop) = stopped.stop(15, 2_000);
    assert_eq!(
        write_control(&store, local, &stop_envelope, AudioControl::Stop(&stop),).unwrap(),
        AudioSessionWriteOutcome::Updated
    );
    assert_eq!(
        write_control(&store, local, &stop_envelope, AudioControl::Stop(&stop),).unwrap(),
        AudioSessionWriteOutcome::Unchanged
    );
    let (conflict_envelope, mut conflict) = stopped.stop(16, 2_001);
    conflict.reason = AudioStopReason::PROTOCOL_ERROR;
    assert!(matches!(
        write_control(
            &store,
            local,
            &conflict_envelope,
            AudioControl::Stop(&conflict),
        ),
        Err(AudioSessionStoreError::Conflict)
    ));

    let expired = Fixture::new(42);
    write_control(
        &store,
        local,
        &expired.offer_envelope,
        AudioControl::Offer(&expired.offer),
    )
    .unwrap();
    let (_, mut late) = expired.accept(17, [0xC2; 32]);
    late.created_at_ms = expired.offer.expires_at_ms + 1;
    late.expires_at_ms = late.created_at_ms + 10_000;
    let late_envelope = envelope(
        17,
        expired.context.answerer,
        expired.context.offerer.account_id,
        AUDIO_ACCEPT_CONTENT_TYPE,
        late.created_at_ms,
        late.expires_at_ms,
    );
    assert!(matches!(
        write_control(&store, local, &late_envelope, AudioControl::Accept(&late),),
        Err(AudioSessionStoreError::InvalidTransition)
    ));
}

fn write_control(
    store: &Store,
    local_account_id: AccountId,
    envelope: &PacketEnvelope,
    control: AudioControl<'_>,
) -> Result<AudioSessionWriteOutcome, AudioSessionStoreError> {
    let write = store.database().begin_write().unwrap();
    let outcome = record_control_in_write(
        &write,
        local_account_id,
        envelope,
        control,
        envelope.created_at_ms,
    )?;
    write.commit().unwrap();
    Ok(outcome)
}

fn participant(account: u8, device: u8, manifest: u8, generation: u32) -> AudioParticipant {
    AudioParticipant {
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: generation,
        manifest_id: ManifestId::from_bytes([manifest; 32]),
    }
}

fn envelope(
    marker: u8,
    sender: AudioParticipant,
    recipient: AccountId,
    content_type: &str,
    created_at_ms: u64,
    expires_at_ms: u64,
) -> PacketEnvelope {
    PacketEnvelope {
        aad_ext: Default::default(),
        version: WireVersion::new(),
        delivery_id: DeliveryId::from_bytes([marker; 16]),
        delivery_revision: 0,
        from_account: sender.account_id,
        from_device: sender.device_id,
        from_device_generation: sender.device_generation,
        to_account: recipient,
        packet_seq: u64::from(marker),
        nonce: PacketNonce::from_bytes([marker; 24]),
        created_at_ms,
        expires_at_ms: Some(expires_at_ms),
        sender_manifest_id: sender.manifest_id,
        recipient_manifest_id: ManifestId::from_bytes([0x77; 32]),
        kind: PacketKind::GENERIC,
        content_type: ContentType::new(content_type.to_owned()).unwrap(),
        schema_version: 1,
        payload_class: PayloadClass::SESSION_CONTROL,
        key_wrap_suite: KeyWrapSuite::new(),
        recipient_key_slots: BoundedVec::new(vec![RecipientKeySlot {
            target_device: DeviceId::from_bytes([0x78; 32]),
            target_device_generation: 1,
            encryption_key_id: EncryptionKeyId::from_bytes([0x79; 32]),
            hpke_enc: HpkeEncapsulation::from_bytes([0x7A; 32]),
            wrapped_key_ciphertext: WrappedKeyCiphertext::from_bytes([0x7B; 48]),
        }])
        .unwrap(),
        ciphertext: BoundedBytes::new(vec![0xA5; 16]).unwrap(),
        packet_id: PacketId::from_bytes([marker; 32]),
        device_signature: Ed25519Signature::from_bytes([0x7C; 64]),
    }
}

mod retention;
