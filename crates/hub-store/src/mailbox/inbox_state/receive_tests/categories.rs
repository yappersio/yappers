//! Existing friend category reducers participate in the same receive and ACK commit.
use super::*;
use hub_core::{
    audio::*,
    ids::{AudioSessionId, StreamSessionId},
    stream::*,
    wire::{PayloadClass, StreamContentBinding, StreamDirection, WireVersion},
};

pub(super) fn control(f: &Fixture, id: u8, content: &str, body: &[u8]) -> PacketCase {
    let mut metadata = metadata(id, content);
    metadata.payload_class = PayloadClass::SESSION_CONTROL;
    metadata.expires_at_ms = Some(20_000);
    PacketCase::from_packet(
        f,
        hub_crypto::encrypt_mailbox_packet(
            &f.peer.device,
            f.peer.manifest(),
            f.local.manifest(),
            metadata,
            body,
            &mut Entropy(id),
        )
        .unwrap(),
    )
}

pub(super) fn audio_offer(f: &Fixture) -> AudioOffer {
    AudioOffer {
        version: WireVersion::new(),
        context: AudioSessionContext {
            session_id: AudioSessionId::from_bytes([60; 16]),
            offerer: AudioParticipant {
                account_id: f.peer.account(),
                device_id: f.peer.device.device_id(),
                device_generation: 1,
                manifest_id: f.peer.manifest().manifest_id,
            },
            answerer: AudioParticipant {
                account_id: f.local.account(),
                device_id: f.local.device.device_id(),
                device_generation: 1,
                manifest_id: f.local.manifest().manifest_id,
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
            min_bitrate_bps: 16000,
            max_bitrate_bps: 48000,
            max_duration_ms: 20_000,
        },
        created_at_ms: 1000,
        expires_at_ms: 20_000,
        ext: Default::default(),
    }
}

#[test]
fn direct_audio_and_stream_offers_commit_existing_session_rows_with_ack_custody() {
    let f = Fixture::new();
    let audio = audio_offer(&f);
    let case = control(
        &f,
        60,
        AUDIO_OFFER_CONTENT_TYPE,
        &encode_canonical_body(&audio).unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::OtherKnown),
            &f.local.device,
            &mut Entropy(160),
        )
        .unwrap();
    assert!(
        f.store
            .audio_sessions()
            .get(f.local.account(), audio.context.session_id)
            .unwrap()
            .is_none()
    );
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(
        f.store
            .audio_sessions()
            .get(f.local.account(), audio.context.session_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
    let stream = StreamOffer {
        version: WireVersion::new(),
        session_id: StreamSessionId::from_bytes([61; 16]),
        offerer_account_id: f.peer.account(),
        offerer_device_id: f.peer.device.device_id(),
        offerer_device_generation: 1,
        offerer_manifest_id: f.peer.manifest().manifest_id,
        answerer_account_id: f.local.account(),
        feature_id: StreamFeatureId::new("mailbox-direct-test".to_owned()).unwrap(),
        content_binding: StreamContentBinding::from_bytes([62; 32]),
        direction: StreamDirection::BIDIRECTIONAL,
        max_bytes_per_lane: 4096,
        max_duration_ms: 20_000,
        created_at_ms: 1000,
        expires_at_ms: 20_000,
        ext: Default::default(),
    };
    let case = control(
        &f,
        61,
        STREAM_OFFER_CONTENT_TYPE,
        &encode_canonical_body(&stream).unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::OtherKnown),
            &f.local.device,
            &mut Entropy(161),
        )
        .unwrap();
    assert!(
        f.store
            .stream_sessions()
            .get(f.local.account(), stream.session_id)
            .unwrap()
            .is_none()
    );
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(
        f.store
            .stream_sessions()
            .get(f.local.account(), stream.session_id)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
}

#[test]
fn root_signed_restore_grants_and_profile_carriers_use_existing_friend_rules() {
    use hub_core::{
        profile_card::{PROFILE_CARD_CONTENT_TYPE, ProfileCardUnsigned},
        restore_locator::{RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE, RestoreRendezvousGrant},
    };
    let f = Fixture::new();
    let grant = f
        .peer
        .root
        .sign_restore_rendezvous_grant(RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: f.peer.account(),
            holder: f.local.account(),
            locator_key: [70; 32],
            seal_key: [71; 32],
            holder_secret: [72; 32],
            ext: Default::default(),
        })
        .unwrap();
    let case = PacketCase::new(
        &f,
        62,
        RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE,
        &encode_canonical_body(&grant).unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::OtherKnown),
            &f.local.device,
            &mut Entropy(162),
        )
        .unwrap();
    assert!(
        f.store
            .restore_rendezvous_grant(f.local.account(), f.peer.account())
            .unwrap()
            .is_none()
    );
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert!(
        f.store
            .restore_rendezvous_grant(f.local.account(), f.peer.account())
            .unwrap()
            .is_some()
    );
    let card = f
        .peer
        .device
        .sign_profile_card(ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: f.peer.account(),
            manifest_id: f.peer.manifest().manifest_id,
            manifest_generation: f.peer.manifest().id_body.generation,
            signer_device_id: f.peer.device.device_id(),
            signer_device_generation: 1,
            signer_public_key: f.peer.device.signing_key().public_key(),
            profile_revision: 1,
            display_name: hub_core::domain::ProfileDisplayName::new("Peer".to_owned()).unwrap(),
            about: None,
            status: None,
            issued_at_ms: 1000,
            ext: Default::default(),
        })
        .unwrap();
    let case = PacketCase::new(
        &f,
        63,
        PROFILE_CARD_CONTENT_TYPE,
        &encode_canonical_body(&card).unwrap(),
    );
    let prepared = f
        .store
        .mailbox()
        .prepare_receive(
            case.input(&f, ReceiveContent::OtherKnown),
            &f.local.device,
            &mut Entropy(163),
        )
        .unwrap();
    assert_eq!(prepared.profile_card(), Some(&card));
    f.store.mailbox().commit_receive(prepared).unwrap();
    assert_eq!(
        f.store
            .mailbox()
            .held_disposition(f.local.account(), Fixture::stores()[0], case.header.copy_id)
            .unwrap(),
        Some(AckDisposition::STORED)
    );
}
