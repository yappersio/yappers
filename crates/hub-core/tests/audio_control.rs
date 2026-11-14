#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use data_encoding::HEXLOWER;
use hub_core::{
    audio::{
        AUDIO_ACCEPT_CONTENT_TYPE, AUDIO_OFFER_CONTENT_TYPE, AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE, AudioAccept, AudioAdmissionSecret, AudioCodecProfile,
        AudioControlShapeError, AudioOffer, AudioParticipant, AudioReject, AudioRejectReason,
        AudioScope, AudioScopeKind, AudioSessionContext, AudioStop, AudioStopReason,
        derive_audio_admission_capability_id, is_audio_control_content_type,
    },
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    ids::{AccountId, AudioSessionId, DeviceId, ManifestId, PacketId, RoomId, RoomOperationId},
    limits::{
        AUDIO_CHANNELS, AUDIO_CONTROL_BODY_BYTES, AUDIO_CONTROL_TTL_MS, AUDIO_FRAME_DURATION_MS,
        AUDIO_MAX_BITRATE_BPS, AUDIO_MAX_DURATION_MS, AUDIO_MIN_BITRATE_BPS, AUDIO_SAMPLE_RATE_HZ,
    },
    room_operation::RoomAuthorityReference,
    wire::{
        CapabilitySecret, StreamAdmissionSecret, WireVersion, derive_capability_id,
        derive_stream_admission_capability_id,
    },
};

const CREATED_AT_MS: u64 = 1_000;

#[test]
fn audio_controls_round_trip_with_exact_roles() {
    round_trip(&offer());

    let accept = accept();
    round_trip(&accept);
    assert_eq!(
        accept.admission_capability_id(),
        derive_audio_admission_capability_id(&accept.admission_secret)
    );

    round_trip(&reject());
    round_trip(&stop());
}

#[test]
fn audio_primitives_and_open_registries_are_exact() {
    assert_eq!(AudioSessionId::BYTE_LEN, 16);
    assert_eq!(AudioAdmissionSecret::BYTE_LEN, 32);
    assert_eq!(AudioScopeKind::DIRECT.code(), 1);
    // Code 2, the retired legacy room audio, is reserved: it never decodes and is never reused.
    assert_eq!(AudioScopeKind::RESERVED, &[2]);
    assert!(AudioScopeKind::is_reserved(2));
    assert_eq!(AudioScopeKind::from_code(2), None);
    assert!(postcard::from_bytes::<AudioScopeKind>(&[2]).is_err());
    assert_eq!(AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS.code(), 1);
    assert_eq!(AudioCodecProfile::H264_ANNEXB.code(), 2);
    assert_eq!(AudioCodecProfile::VP8.code(), 3);
    assert_eq!(AudioCodecProfile::OPUS_STEREO_48K_20MS.code(), 4);
    assert!(!AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS.is_video());
    assert!(AudioCodecProfile::H264_ANNEXB.is_video() && AudioCodecProfile::VP8.is_video());
    assert!(!AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS.is_share_media());
    assert!(AudioCodecProfile::OPUS_STEREO_48K_20MS.is_stream_audio());
    assert_eq!(AudioCodecProfile::VOICE_BUNDLE_OPUS_20MS.code(), 5);
    assert!(!AudioCodecProfile::VOICE_BUNDLE_OPUS_20MS.is_share_media());
    assert_eq!(AudioRejectReason::DECLINED.code(), 1);
    assert_eq!(AudioRejectReason::EXPIRED.code(), 5);
    assert_eq!(AudioStopReason::CANCELLED.code(), 1);
    assert_eq!(AudioStopReason::PROTOCOL_ERROR.code(), 4);
    assert_eq!(AudioStopReason::DEVICE_LOST.code(), 5);
    // Later scope, reject and stop codes decode; the scope one is critical and
    // the reasons read as their generic code.
    let future_scope: AudioScopeKind = postcard::from_bytes(&[3]).unwrap();
    assert!(!future_scope.is_known());
    let reject_reason: AudioRejectReason = postcard::from_bytes(&[6]).unwrap();
    assert!(!reject_reason.is_known());
    assert_eq!(reject_reason.effective(), AudioRejectReason::DECLINED);
    let stop_reason: AudioStopReason = postcard::from_bytes(&[6]).unwrap();
    assert!(!stop_reason.is_known());
    assert_eq!(stop_reason.effective(), AudioStopReason::CANCELLED);
    // The codec registry is open: a newer peer's codec decodes, unknown, and cannot be watched.
    assert!(
        !postcard::from_bytes::<AudioCodecProfile>(&[6])
            .unwrap()
            .is_known()
    );

    // A body naming a scope kind this build does not know is unknown, never
    // malformed.
    let mut offer = offer();
    offer.context.scope.kind = future_scope;
    assert!(matches!(
        encode_canonical_body(&offer),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
    let mut reject = reject();
    reject.reason = reject_reason;
    let encoded = encode_canonical_body(&reject).unwrap();
    assert_eq!(
        decode_canonical_body::<AudioReject>(&encoded).unwrap(),
        reject
    );
    let mut stop = stop();
    stop.reason = stop_reason;
    let encoded = encode_canonical_body(&stop).unwrap();
    assert_eq!(decode_canonical_body::<AudioStop>(&encoded).unwrap(), stop);
}

#[test]
fn admission_capability_is_audio_domain_separated_and_secret_is_redacted() {
    let audio = AudioAdmissionSecret::from_bytes([0x55; 32]);
    let stream = StreamAdmissionSecret::from_bytes([0x55; 32]);
    let general = CapabilitySecret::from_bytes([0x55; 32]);

    assert_ne!(
        derive_audio_admission_capability_id(&audio),
        derive_stream_admission_capability_id(&stream)
    );
    assert_ne!(
        derive_audio_admission_capability_id(&audio),
        derive_capability_id(&general)
    );
    assert_eq!(format!("{audio:?}"), "AudioAdmissionSecret([REDACTED])");
}

#[test]
fn content_types_and_control_body_limit_are_exact() {
    for content_type in [
        AUDIO_OFFER_CONTENT_TYPE,
        AUDIO_ACCEPT_CONTENT_TYPE,
        AUDIO_REJECT_CONTENT_TYPE,
        AUDIO_STOP_CONTENT_TYPE,
    ] {
        assert!(is_audio_control_content_type(content_type));
    }
    assert!(!is_audio_control_content_type(
        "application/vnd.hub.audio-offer.v2"
    ));
    assert_eq!(AUDIO_CONTROL_BODY_BYTES, 8_192);
    assert_eq!(<AudioOffer as CanonicalBody>::MAX_BODY_BYTES, 8_192);
    assert_eq!(<AudioAccept as CanonicalBody>::MAX_BODY_BYTES, 8_192);
    assert_eq!(<AudioReject as CanonicalBody>::MAX_BODY_BYTES, 8_192);
    assert_eq!(<AudioStop as CanonicalBody>::MAX_BODY_BYTES, 8_192);
}

#[test]
fn participant_identifiers_generations_and_accounts_fail_closed() {
    let mut value = offer();
    value.context.session_id = AudioSessionId::from_bytes([0; 16]);
    assert_eq!(
        value.validate_shape(),
        Err(AudioControlShapeError::ZeroIdentifier)
    );

    for invalid in [
        AudioParticipant {
            account_id: AccountId::from_bytes([0; 32]),
            ..offerer()
        },
        AudioParticipant {
            device_id: DeviceId::from_bytes([0; 32]),
            ..offerer()
        },
        AudioParticipant {
            device_generation: 0,
            ..offerer()
        },
        AudioParticipant {
            manifest_id: ManifestId::from_bytes([0; 32]),
            ..offerer()
        },
    ] {
        let mut value = offer();
        value.context.offerer = invalid;
        assert_eq!(
            value.validate_shape(),
            Err(AudioControlShapeError::ZeroIdentifier)
        );
    }

    let mut same_account = offer();
    same_account.context.answerer.account_id = same_account.context.offerer.account_id;
    assert_eq!(
        same_account.validate_shape(),
        Err(AudioControlShapeError::SameAccount)
    );
}

#[test]
fn scope_requires_exact_direct_shape() {
    let mut direct_with_room = offer();
    direct_with_room.context.scope.room_id = Some(RoomId::from_bytes([11; 32]));
    assert_eq!(
        direct_with_room.validate_shape(),
        Err(AudioControlShapeError::InvalidScope)
    );

    let mut direct_with_authority = offer();
    direct_with_authority.context.scope.room_authority = Some(RoomAuthorityReference {
        epoch: 12,
        governance_operation_id: Some(RoomOperationId::from_bytes([13; 32])),
    });
    assert_eq!(
        direct_with_authority.validate_shape(),
        Err(AudioControlShapeError::InvalidScope)
    );

    assert!(offer().validate_shape().is_ok());
}

#[test]
fn codec_bitrate_duration_and_ttl_limits_are_exact() {
    assert_eq!(AUDIO_CHANNELS, 1);
    assert_eq!(AUDIO_SAMPLE_RATE_HZ, 48_000);
    assert_eq!(AUDIO_FRAME_DURATION_MS, 20);
    assert_eq!(AUDIO_MIN_BITRATE_BPS, 16_000);
    assert_eq!(AUDIO_MAX_BITRATE_BPS, 48_000);
    assert_eq!(AUDIO_MAX_DURATION_MS, 86_400_000);
    assert_eq!(AUDIO_CONTROL_TTL_MS, 120_000);

    for context in [
        AudioSessionContext {
            channels: 2,
            ..context()
        },
        AudioSessionContext {
            sample_rate_hz: 44_100,
            ..context()
        },
        AudioSessionContext {
            frame_duration_ms: 10,
            ..context()
        },
    ] {
        assert_eq!(
            AudioOffer { context, ..offer() }.validate_shape(),
            Err(AudioControlShapeError::InvalidCodecProfile)
        );
    }

    for context in [
        AudioSessionContext {
            min_bitrate_bps: AUDIO_MIN_BITRATE_BPS - 1,
            ..context()
        },
        AudioSessionContext {
            max_bitrate_bps: AUDIO_MAX_BITRATE_BPS + 1,
            ..context()
        },
        AudioSessionContext {
            min_bitrate_bps: 32_000,
            max_bitrate_bps: 24_000,
            ..context()
        },
    ] {
        assert_eq!(
            AudioOffer { context, ..offer() }.validate_shape(),
            Err(AudioControlShapeError::InvalidBitrate)
        );
    }

    let mut endless = offer();
    endless.context.max_duration_ms = AUDIO_MAX_DURATION_MS + 1;
    assert_eq!(
        endless.validate_shape(),
        Err(AudioControlShapeError::InvalidDuration)
    );

    let mut long_lived = offer();
    long_lived.expires_at_ms = CREATED_AT_MS + AUDIO_CONTROL_TTL_MS + 1;
    assert_eq!(
        long_lived.validate_shape(),
        Err(AudioControlShapeError::InvalidExpiry)
    );
}

#[test]
fn accept_requires_offer_binding_selected_bitrate_and_nonzero_secret() {
    let mut zero_packet = accept();
    zero_packet.offer_packet_id = PacketId::from_bytes([0; 32]);
    assert_eq!(
        zero_packet.validate_shape(),
        Err(AudioControlShapeError::ZeroIdentifier)
    );

    let mut zero_secret = accept();
    zero_secret.admission_secret = AudioAdmissionSecret::from_bytes([0; 32]);
    assert_eq!(
        zero_secret.validate_shape(),
        Err(AudioControlShapeError::ZeroIdentifier)
    );

    for selected_bitrate_bps in [AUDIO_MIN_BITRATE_BPS - 1, AUDIO_MAX_BITRATE_BPS + 1] {
        let mut value = accept();
        value.selected_bitrate_bps = selected_bitrate_bps;
        assert_eq!(
            value.validate_shape(),
            Err(AudioControlShapeError::InvalidBitrate)
        );
    }
}

#[test]
fn reject_and_stop_enforce_exact_actors() {
    let mut invalid_reject = reject();
    invalid_reject.actor = invalid_reject.context.offerer;
    assert_eq!(
        invalid_reject.validate_shape(),
        Err(AudioControlShapeError::InvalidActor)
    );

    let outsider = AudioParticipant {
        account_id: AccountId::from_bytes([21; 32]),
        device_id: DeviceId::from_bytes([22; 32]),
        device_generation: 23,
        manifest_id: ManifestId::from_bytes([24; 32]),
    };
    let mut invalid_stop = stop();
    invalid_stop.actor = outsider;
    assert_eq!(
        invalid_stop.validate_shape(),
        Err(AudioControlShapeError::InvalidActor)
    );

    let mut answerer_stop = stop();
    answerer_stop.actor = answerer_stop.context.answerer;
    assert!(answerer_stop.validate_shape().is_ok());
}

#[test]
fn audio_control_wire_bytes_are_stable() {
    assert_eq!(
        HEXLOWER.encode(&encode_canonical_body(&offer()).unwrap()),
        OFFER_HEX
    );
    assert_eq!(
        HEXLOWER.encode(&encode_canonical_body(&accept()).unwrap()),
        ACCEPT_HEX
    );
    assert_eq!(
        HEXLOWER.encode(&encode_canonical_body(&reject()).unwrap()),
        REJECT_HEX
    );
    assert_eq!(
        HEXLOWER.encode(&encode_canonical_body(&stop()).unwrap()),
        STOP_HEX
    );
    assert_eq!(
        HEXLOWER.encode(
            derive_audio_admission_capability_id(&AudioAdmissionSecret::from_bytes([0xaa; 32]))
                .as_bytes()
        ),
        CAPABILITY_ID_HEX
    );
}

const OFFER_HEX: &str = "01010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060707070707070707070707070707070707070707070707070707070707070707080909090909090909090909090909090909090909090909090909090909090909010000010180f70214807d80f70280b89929e807a8b107";
const ACCEPT_HEX: &str = "01010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060707070707070707070707070707070707070707070707070707070707070707080909090909090909090909090909090909090909090909090909090909090909010000010180f70214807d80f70280b899290a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0ac0bb01aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaae907a8b107";
const REJECT_HEX: &str = "01010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060707070707070707070707070707070707070707070707070707070707070707080909090909090909090909090909090909090909090909090909090909090909010000010180f70214807d80f70280b899290a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0606060606060606060606060606060606060606060606060606060606060606070707070707070707070707070707070707070707070707070707070707070708090909090909090909090909090909090909090909090909090909090909090902e907a8b107";
const STOP_HEX: &str = "01010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060707070707070707070707070707070707070707070707070707070707070707080909090909090909090909090909090909090909090909090909090909090909010000010180f70214807d80f70280b899290a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050501e907a8b107";
const CAPABILITY_ID_HEX: &str = "54b5004e19fb36f986f49ceaa5c969fb41ea9825c230f8c66abec17c95376a0e";

fn round_trip<T>(value: &T)
where
    T: CanonicalBody + PartialEq + std::fmt::Debug,
{
    let encoded = encode_canonical_body(value).unwrap();
    let decoded: T = decode_canonical_body(&encoded).unwrap();
    assert_eq!(&decoded, value);
}

fn offerer() -> AudioParticipant {
    AudioParticipant {
        account_id: AccountId::from_bytes([2; 32]),
        device_id: DeviceId::from_bytes([3; 32]),
        device_generation: 4,
        manifest_id: ManifestId::from_bytes([5; 32]),
    }
}

fn answerer() -> AudioParticipant {
    AudioParticipant {
        account_id: AccountId::from_bytes([6; 32]),
        device_id: DeviceId::from_bytes([7; 32]),
        device_generation: 8,
        manifest_id: ManifestId::from_bytes([9; 32]),
    }
}

fn context() -> AudioSessionContext {
    AudioSessionContext {
        session_id: AudioSessionId::from_bytes([1; 16]),
        offerer: offerer(),
        answerer: answerer(),
        scope: AudioScope {
            kind: AudioScopeKind::DIRECT,
            room_id: None,
            room_authority: None,
        },
        codec_profile: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        channels: AUDIO_CHANNELS,
        sample_rate_hz: AUDIO_SAMPLE_RATE_HZ,
        frame_duration_ms: AUDIO_FRAME_DURATION_MS,
        min_bitrate_bps: AUDIO_MIN_BITRATE_BPS,
        max_bitrate_bps: AUDIO_MAX_BITRATE_BPS,
        max_duration_ms: AUDIO_MAX_DURATION_MS,
    }
}

fn offer() -> AudioOffer {
    AudioOffer {
        ext: Default::default(),
        version: WireVersion::new(),
        context: context(),
        created_at_ms: CREATED_AT_MS,
        expires_at_ms: CREATED_AT_MS + AUDIO_CONTROL_TTL_MS,
    }
}

fn accept() -> AudioAccept {
    AudioAccept {
        ext: Default::default(),
        version: WireVersion::new(),
        context: context(),
        offer_packet_id: PacketId::from_bytes([10; 32]),
        selected_bitrate_bps: 24_000,
        admission_secret: AudioAdmissionSecret::from_bytes([0xaa; 32]),
        created_at_ms: CREATED_AT_MS + 1,
        expires_at_ms: CREATED_AT_MS + AUDIO_CONTROL_TTL_MS,
    }
}

fn reject() -> AudioReject {
    AudioReject {
        ext: Default::default(),
        version: WireVersion::new(),
        context: context(),
        offer_packet_id: PacketId::from_bytes([10; 32]),
        actor: answerer(),
        reason: AudioRejectReason::BUSY,
        created_at_ms: CREATED_AT_MS + 1,
        expires_at_ms: CREATED_AT_MS + AUDIO_CONTROL_TTL_MS,
    }
}

fn stop() -> AudioStop {
    AudioStop {
        ext: Default::default(),
        version: WireVersion::new(),
        context: context(),
        offer_packet_id: PacketId::from_bytes([10; 32]),
        actor: offerer(),
        reason: AudioStopReason::CANCELLED,
        created_at_ms: CREATED_AT_MS + 1,
        expires_at_ms: CREATED_AT_MS + AUDIO_CONTROL_TTL_MS,
    }
}
