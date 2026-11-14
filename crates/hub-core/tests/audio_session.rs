#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use data_encoding::HEXLOWER;
use hub_core::{
    ALPN_LIVE_AUDIO,
    audio::{AudioCodecProfile, AudioParticipant, AudioScope, AudioScopeKind, AudioSessionContext},
    audio_session::{
        AUDIO_SESSION_EXPORTER_LABEL, AudioReceiverReport, AudioSessionDeny,
        AudioSessionDenyReason, AudioSessionHello, AudioSessionHelloTranscript,
        AudioSessionParameters, AudioSessionParticipantBinding, AudioSessionProof,
        AudioSessionProofUnsigned, AudioSessionReady, AudioSessionRole, AudioSessionShapeError,
        AudioSessionTranscript, derive_audio_session_transcript_id,
    },
    codec::{CanonicalBody, decode_wire_frame, encode_wire_frame},
    domains::{IdentifierDomain, SignatureDomain},
    ids::{AccountId, AudioSessionId, DeviceId, IrohEndpointId, ManifestId, PacketId},
    limits::{
        AUDIO_CHANNELS, AUDIO_FRAME_DURATION_MS, AUDIO_JITTER_BUFFER_FRAMES, AUDIO_MAX_BITRATE_BPS,
        AUDIO_MAX_DURATION_MS, AUDIO_MIN_BITRATE_BPS, AUDIO_RECEIVER_REPORT_FRAMES,
        AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS, AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS,
        AUDIO_RECEIVER_REPORT_JITTER_US, AUDIO_SAMPLE_RATE_HZ, AUDIO_SESSION_BODY_BYTES,
    },
    message::MessageType,
    wire::{
        AudioAdmissionSecret, AudioSessionExporterDigest, AudioSessionNonce,
        AudioSessionTranscriptId, Ed25519PublicKey, Ed25519Signature, WireVersion,
        derive_audio_admission_capability_id,
    },
};

const ACCEPTED_AT_MS: u64 = 10_000;

#[test]
fn video_hint_round_trips_in_the_hello_extension() {
    use hub_core::codec::{decode_canonical_body, encode_canonical_body};
    let mut hello = initiator_hello();
    hello.ext.video = Some(());
    let bytes = encode_canonical_body(&hello).unwrap();
    assert_eq!(
        decode_canonical_body::<AudioSessionHello>(&bytes).unwrap(),
        hello
    );

    // An older reader retains the even hint as opaque data and otherwise treats it as voice.
    #[derive(serde::Deserialize)]
    struct OlderHello {
        _version: WireVersion,
        _role: AudioSessionRole,
        _parameters: AudioSessionParameters,
        _connection_nonce: AudioSessionNonce,
        ext: hub_core::codec::OpaqueExtensions,
    }
    let older: OlderHello = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(
        older.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(2, [].as_slice())]
    );
}

#[test]
fn video_hello_tolerates_unknown_optional_fields() {
    use hub_core::codec::{decode_canonical_body, encode_canonical_body};
    let mut bytes = encode_canonical_body(&initiator_hello()).unwrap();
    // One region: the empty video flag 2, followed by unknown ignorable field 4.
    bytes.extend([5, 2, 0, 4, 1, 0xaa]);
    let hello = decode_canonical_body::<AudioSessionHello>(&bytes).unwrap();
    assert_eq!(hello.ext.video, Some(()));
    assert_eq!(
        hello.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(4, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&hello).unwrap(), bytes);

    // The unit flag refuses a value: the bool form `[2, 1, 1]` is not a video hint.
    let mut bool_form = encode_canonical_body(&initiator_hello()).unwrap();
    bool_form.extend([3, 2, 1, 1]);
    assert!(decode_canonical_body::<AudioSessionHello>(&bool_form).is_err());
}

#[test]
fn protocol_constants_domains_and_limits_are_exact() {
    assert_eq!(ALPN_LIVE_AUDIO, b"/hub/live-audio/1");
    assert_eq!(AUDIO_SESSION_EXPORTER_LABEL, b"EXPORTER-hub-live-audio-v1");
    assert_eq!(AUDIO_SESSION_BODY_BYTES, 8_192);
    assert_eq!(AudioSessionRole::INITIATOR.code(), 1);
    assert_eq!(AudioSessionRole::RESPONDER.code(), 2);
    assert_eq!(AudioSessionDenyReason::UNAUTHORIZED.code(), 1);
    assert_eq!(AudioSessionDenyReason::PROTOCOL.code(), 5);
    assert_eq!(
        SignatureDomain::AudioSessionProof.as_bytes(),
        b"hub.live-audio-session-proof.v1"
    );
    assert_eq!(
        SignatureDomain::AudioSessionProof.message_type(),
        MessageType::LiveAudio
    );
    assert_eq!(
        IdentifierDomain::AudioSessionTranscript.as_str(),
        "hub.live-audio-session-transcript-id.v1"
    );
    assert!(postcard::from_bytes::<AudioSessionRole>(&[3]).is_err());
    // The deny reason is open: a later code decodes and reads as PROTOCOL.
    let future: AudioSessionDenyReason = postcard::from_bytes(&[6]).unwrap();
    assert!(!future.is_known());
    assert_eq!(future.effective(), AudioSessionDenyReason::PROTOCOL);
    let mut deny = deny();
    deny.reason = future;
    let encoded = encode_canonical_body(&deny).unwrap();
    assert_eq!(
        hub_core::codec::decode_canonical_body::<AudioSessionDeny>(&encoded).unwrap(),
        deny
    );
}

#[test]
fn canonical_records_round_trip_as_live_audio_frames() {
    for frame in [
        encode_wire_frame(&initiator_hello()).unwrap(),
        encode_wire_frame(&proof(AudioSessionRole::INITIATOR)).unwrap(),
        encode_wire_frame(&ready()).unwrap(),
        encode_wire_frame(&deny()).unwrap(),
        encode_wire_frame(&report()).unwrap(),
    ] {
        assert_eq!(&frame[6..8], &MessageType::LiveAudio.code().to_be_bytes());
        assert!(frame.len() <= AUDIO_SESSION_BODY_BYTES + 16);
    }

    round_trip(&initiator_hello());
    round_trip(&proof(AudioSessionRole::INITIATOR));
    round_trip(&ready());
    round_trip(&deny());
    round_trip(&report());
}

#[test]
fn hello_transcript_binds_exact_session_and_transport() {
    let value = hello_transcript();
    assert!(value.clone().validate_exact(parameters()).is_ok());

    let mut roles = value.clone();
    roles.initiator_hello.role = AudioSessionRole::RESPONDER;
    assert_eq!(
        roles.validate_shape(),
        Err(AudioSessionShapeError::RoleMismatch)
    );

    let mut replay = value.clone();
    replay.responder_hello.connection_nonce = replay.initiator_hello.connection_nonce;
    assert_eq!(
        replay.validate_shape(),
        Err(AudioSessionShapeError::NonceReuse)
    );

    let mut split = value;
    split.responder_hello.parameters.transport_epoch += 1;
    assert_eq!(
        split.validate_shape(),
        Err(AudioSessionShapeError::ParametersMismatch)
    );
}

#[test]
fn exact_validation_rejects_replay_identity_scope_and_transport_substitution() {
    let value = transcript();
    let exporter = value.tls_exporter_digest;

    let mut expected = parameters();
    expected.context.session_id = AudioSessionId::from_bytes([0x51; 16]);
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::SessionMismatch,
    );

    let mut expected = parameters();
    expected.context.offerer.account_id = AccountId::from_bytes([0x52; 32]);
    expected.offerer.participant.account_id = expected.context.offerer.account_id;
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::AccountMismatch,
    );

    let mut expected = parameters();
    expected.context.offerer.device_id = DeviceId::from_bytes([0x53; 32]);
    expected.offerer.participant.device_id = expected.context.offerer.device_id;
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::DeviceMismatch,
    );

    let mut expected = parameters();
    expected.context.answerer.device_generation += 1;
    expected.answerer.participant.device_generation = expected.context.answerer.device_generation;
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::GenerationMismatch,
    );

    let mut expected = parameters();
    expected.context.answerer.manifest_id = ManifestId::from_bytes([0x54; 32]);
    expected.answerer.participant.manifest_id = expected.context.answerer.manifest_id;
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::ManifestMismatch,
    );

    let mut expected = parameters();
    expected.offerer.endpoint_id = IrohEndpointId::from_bytes([0x56; 32]);
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::EndpointMismatch,
    );

    let mut expected = parameters();
    expected.transport_epoch += 1;
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::TransportEpochMismatch,
    );

    let mut expected = parameters();
    expected.selected_bitrate_bps = 32_000;
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::CodecMismatch,
    );

    assert_eq!(
        value.validate_exact(
            parameters(),
            AudioSessionExporterDigest::from_bytes([0x57; 32])
        ),
        Err(AudioSessionShapeError::ExporterMismatch)
    );
}

#[test]
fn deadline_offer_and_capability_are_exact() {
    let value = transcript();
    let exporter = value.tls_exporter_digest;

    let mut expected = parameters();
    expected.offer_packet_id = PacketId::from_bytes([0x61; 32]);
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::OfferMismatch,
    );

    let mut expected = parameters();
    expected.admission_capability_id =
        derive_audio_admission_capability_id(&AudioAdmissionSecret::from_bytes([0x62; 32]));
    assert_exact_error(
        value.clone(),
        expected,
        exporter,
        AudioSessionShapeError::AdmissionCapabilityMismatch,
    );

    let mut expected = parameters();
    expected.accepted_at_ms += 1;
    expected.absolute_deadline_ms += 1;
    assert_exact_error(
        value,
        expected,
        exporter,
        AudioSessionShapeError::DeadlineMismatch,
    );

    let mut invalid = parameters();
    invalid.absolute_deadline_ms -= 1;
    assert_eq!(
        invalid.validate_shape(),
        Err(AudioSessionShapeError::InvalidLifetime)
    );
}

#[test]
fn proof_binds_transcript_role_key_and_admission_capability() {
    let transcript = transcript();
    let initiator = proof(AudioSessionRole::INITIATOR);
    assert!(
        initiator
            .validate_exact(&transcript, AudioSessionRole::INITIATOR, public_key(0x31))
            .is_ok()
    );

    let responder = proof(AudioSessionRole::RESPONDER);
    assert!(
        responder
            .validate_exact(&transcript, AudioSessionRole::RESPONDER, public_key(0x32))
            .is_ok()
    );

    assert_eq!(
        initiator.validate_exact(&transcript, AudioSessionRole::RESPONDER, public_key(0x31)),
        Err(AudioSessionShapeError::RoleMismatch)
    );
    assert_eq!(
        initiator.validate_exact(&transcript, AudioSessionRole::INITIATOR, public_key(0x33)),
        Err(AudioSessionShapeError::SigningKeyMismatch)
    );

    let mut wrong_transcript = initiator.clone();
    wrong_transcript.unsigned.transcript_id = AudioSessionTranscriptId::from_bytes([0x34; 32]);
    assert_eq!(
        wrong_transcript.validate_exact(&transcript, AudioSessionRole::INITIATOR, public_key(0x31)),
        Err(AudioSessionShapeError::TranscriptMismatch)
    );

    let mut wrong_secret = initiator.clone();
    wrong_secret.unsigned.admission_secret = Some(AudioAdmissionSecret::from_bytes([0x35; 32]));
    assert_eq!(
        wrong_secret.validate_exact(&transcript, AudioSessionRole::INITIATOR, public_key(0x31)),
        Err(AudioSessionShapeError::AdmissionCapabilityMismatch)
    );
    assert_eq!(
        format!("{:?}", initiator.unsigned.admission_secret.unwrap()),
        "AudioAdmissionSecret([REDACTED])"
    );
}

#[test]
fn ready_deny_and_report_require_exact_session_epoch_and_bounds() {
    let transcript_id = transcript().transcript_id().unwrap();
    assert!(ready().validate_exact(transcript_id).is_ok());
    assert_eq!(
        ready().validate_exact(AudioSessionTranscriptId::from_bytes([0x71; 32])),
        Err(AudioSessionShapeError::TranscriptMismatch)
    );
    assert!(deny().validate_exact(parameters()).is_ok());
    assert!(report().validate_exact(parameters()).is_ok());

    let mut wrong_session = report();
    wrong_session.session_id = AudioSessionId::from_bytes([0x72; 16]);
    assert_eq!(
        wrong_session.validate_exact(parameters()),
        Err(AudioSessionShapeError::SessionMismatch)
    );
    let mut wrong_epoch = deny();
    wrong_epoch.transport_epoch += 1;
    assert_eq!(
        wrong_epoch.validate_exact(parameters()),
        Err(AudioSessionShapeError::TransportEpochMismatch)
    );

    for invalid in [
        AudioReceiverReport {
            interval_ms: AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS - 1,
            ..report()
        },
        AudioReceiverReport {
            interval_ms: AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS + 1,
            ..report()
        },
        AudioReceiverReport {
            received_frames: AUDIO_RECEIVER_REPORT_FRAMES,
            lost_frames: 1,
            ..report()
        },
        AudioReceiverReport {
            late_frames: 21,
            ..report()
        },
        AudioReceiverReport {
            queue_depth_frames: AUDIO_JITTER_BUFFER_FRAMES + 1,
            ..report()
        },
        AudioReceiverReport {
            jitter_us: AUDIO_RECEIVER_REPORT_JITTER_US + 1,
            ..report()
        },
    ] {
        assert_eq!(
            invalid.validate_shape(),
            Err(AudioSessionShapeError::InvalidReport)
        );
    }
}

#[test]
fn canonical_golden_vectors_are_stable() {
    assert_golden(&initiator_hello(), INITIATOR_HELLO_HEX);
    assert_golden(&responder_hello(), RESPONDER_HELLO_HEX);
    assert_golden(&proof(AudioSessionRole::INITIATOR), PROOF_HEX);
    assert_golden(&ready(), READY_HEX);
    assert_golden(&deny(), DENY_HEX);
    assert_golden(&report(), REPORT_HEX);
    assert_eq!(
        HEXLOWER.encode(
            derive_audio_session_transcript_id(&transcript())
                .unwrap()
                .as_bytes()
        ),
        TRANSCRIPT_ID_HEX
    );
}

/// Emits the complete current canonical-vector set after intentional schema changes.
///
/// Set `HUB_GOLDEN_OUTPUT` to write `NAME=hex` lines to a file; otherwise the
/// lines are printed to stdout. This remains ignored so ordinary test runs only
/// verify committed literals.
#[test]
#[ignore]
fn emit_current_canonical_audio_vectors() {
    let vectors = [
        ("INITIATOR_HELLO_HEX", hex_body(&initiator_hello())),
        ("RESPONDER_HELLO_HEX", hex_body(&responder_hello())),
        (
            "TRANSCRIPT_ID_HEX",
            HEXLOWER.encode(
                derive_audio_session_transcript_id(&transcript())
                    .unwrap()
                    .as_bytes(),
            ),
        ),
        ("PROOF_HEX", hex_body(&proof(AudioSessionRole::INITIATOR))),
        ("READY_HEX", hex_body(&ready())),
        ("DENY_HEX", hex_body(&deny())),
        ("REPORT_HEX", hex_body(&report())),
    ];
    let output = vectors
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("\n");

    if let Ok(path) = std::env::var("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, format!("{output}\n")).unwrap();
    } else {
        println!("{output}");
    }
}

const INITIATOR_HELLO_HEX: &str = "0101010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060707070707070707070707070707070707070707070707070707070707070707080909090909090909090909090909090909090909090909090909090909090909010000010180f70214807d80f70280b899290a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a7a611f1e879c0bce90d659dcd40b201622c7378052d76bdbd1b67a606ddfa6aa020202020202020202020202020202020202020202020202020202020202020203030303030303030303030303030303030303030303030303030303030303030405050505050505050505050505050505050505050505050505050505050505050b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b060606060606060606060606060606060606060606060606060606060606060607070707070707070707070707070707070707070707070707070707070707070809090909090909090909090909090909090909090909090909090909090909090d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0dc0bb0102904e90869a291010101010101010101010101010101010101010101010101010101010101010";
const RESPONDER_HELLO_HEX: &str = "0102010101010101010101010101010101010202020202020202020202020202020202020202020202020202020202020202030303030303030303030303030303030303030303030303030303030303030304050505050505050505050505050505050505050505050505050505050505050506060606060606060606060606060606060606060606060606060606060606060707070707070707070707070707070707070707070707070707070707070707080909090909090909090909090909090909090909090909090909090909090909010000010180f70214807d80f70280b899290a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a7a611f1e879c0bce90d659dcd40b201622c7378052d76bdbd1b67a606ddfa6aa020202020202020202020202020202020202020202020202020202020202020203030303030303030303030303030303030303030303030303030303030303030405050505050505050505050505050505050505050505050505050505050505050b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b060606060606060606060606060606060606060606060606060606060606060607070707070707070707070707070707070707070707070707070707070707070809090909090909090909090909090909090909090909090909090909090909090d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0dc0bb0102904e90869a291111111111111111111111111111111111111111111111111111111111111111";
const PROOF_HEX: &str = "0101013f4de89cfac13c6f3b569a33d6b96053e322a2842f128b9b9fb9adf31bf0a5dd010f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f00313131313131313131313131313131313131313131313131313131313131313113131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313131313";
const READY_HEX: &str = "013f4de89cfac13c6f3b569a33d6b96053e322a2842f128b9b9fb9adf31bf0a5dd";
const DENY_HEX: &str = "01010101010101010101010101010101010203";
const REPORT_HEX: &str = "0101010101010101010101010101010101020318f40312020103a01f";
const TRANSCRIPT_ID_HEX: &str = "3f4de89cfac13c6f3b569a33d6b96053e322a2842f128b9b9fb9adf31bf0a5dd";

fn assert_exact_error(
    transcript: AudioSessionTranscript,
    expected: AudioSessionParameters,
    exporter: AudioSessionExporterDigest,
    error: AudioSessionShapeError,
) {
    assert_eq!(transcript.validate_exact(expected, exporter), Err(error));
}

fn assert_golden<T: CanonicalBody>(value: &T, expected: &str) {
    assert_eq!(
        HEXLOWER.encode(&encode_canonical_body(value).unwrap()),
        expected
    );
}

fn hex_body<T: CanonicalBody>(value: &T) -> String {
    HEXLOWER.encode(&encode_canonical_body(value).unwrap())
}

fn round_trip<T>(value: &T)
where
    T: CanonicalBody + hub_core::codec::WireBody + PartialEq + std::fmt::Debug,
{
    let encoded = encode_wire_frame(value).unwrap();
    assert_eq!(decode_wire_frame::<T>(&encoded).unwrap(), *value);
}

fn participant(account: u8, device: u8, generation: u32, manifest: u8) -> AudioParticipant {
    AudioParticipant {
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: generation,
        manifest_id: ManifestId::from_bytes([manifest; 32]),
    }
}

fn context() -> AudioSessionContext {
    AudioSessionContext {
        session_id: AudioSessionId::from_bytes([1; 16]),
        offerer: participant(2, 3, 4, 5),
        answerer: participant(6, 7, 8, 9),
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

fn parameters() -> AudioSessionParameters {
    let secret = AudioAdmissionSecret::from_bytes([15; 32]);
    let context = context();
    AudioSessionParameters {
        context,
        offer_packet_id: PacketId::from_bytes([10; 32]),
        admission_capability_id: derive_audio_admission_capability_id(&secret),
        offerer: AudioSessionParticipantBinding {
            participant: context.offerer,
            endpoint_id: IrohEndpointId::from_bytes([11; 32]),
        },
        answerer: AudioSessionParticipantBinding {
            participant: context.answerer,
            endpoint_id: IrohEndpointId::from_bytes([13; 32]),
        },
        selected_bitrate_bps: 24_000,
        transport_epoch: 2,
        accepted_at_ms: ACCEPTED_AT_MS,
        absolute_deadline_ms: ACCEPTED_AT_MS + AUDIO_MAX_DURATION_MS,
    }
}

fn initiator_hello() -> AudioSessionHello {
    AudioSessionHello {
        ext: Default::default(),
        version: WireVersion::new(),
        role: AudioSessionRole::INITIATOR,
        parameters: parameters(),
        connection_nonce: AudioSessionNonce::from_bytes([16; 32]),
    }
}

fn responder_hello() -> AudioSessionHello {
    AudioSessionHello {
        ext: Default::default(),
        version: WireVersion::new(),
        role: AudioSessionRole::RESPONDER,
        parameters: parameters(),
        connection_nonce: AudioSessionNonce::from_bytes([17; 32]),
    }
}

fn hello_transcript() -> AudioSessionHelloTranscript {
    AudioSessionHelloTranscript {
        version: WireVersion::new(),
        initiator_hello: initiator_hello(),
        responder_hello: responder_hello(),
    }
}

fn transcript() -> AudioSessionTranscript {
    AudioSessionTranscript {
        version: WireVersion::new(),
        hello_transcript: hello_transcript(),
        tls_exporter_digest: AudioSessionExporterDigest::from_bytes([18; 32]),
    }
}

fn public_key(byte: u8) -> Ed25519PublicKey {
    Ed25519PublicKey::from_bytes([byte; 32])
}

fn proof(role: AudioSessionRole) -> AudioSessionProof {
    AudioSessionProof {
        version: WireVersion::new(),
        unsigned: AudioSessionProofUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            role,
            transcript_id: transcript().transcript_id().unwrap(),
            admission_secret: if role == AudioSessionRole::INITIATOR {
                Some(AudioAdmissionSecret::from_bytes([15; 32]))
            } else {
                None
            },
        },
        signing_public_key: if role == AudioSessionRole::INITIATOR {
            public_key(0x31)
        } else {
            public_key(0x32)
        },
        device_signature: Ed25519Signature::from_bytes([19; 64]),
    }
}

fn ready() -> AudioSessionReady {
    AudioSessionReady {
        ext: Default::default(),
        version: WireVersion::new(),
        transcript_id: transcript().transcript_id().unwrap(),
    }
}

fn deny() -> AudioSessionDeny {
    AudioSessionDeny {
        ext: Default::default(),
        version: WireVersion::new(),
        session_id: context().session_id,
        transport_epoch: parameters().transport_epoch,
        reason: AudioSessionDenyReason::BUSY,
    }
}

fn report() -> AudioReceiverReport {
    AudioReceiverReport {
        version: WireVersion::new(),
        session_id: context().session_id,
        transport_epoch: parameters().transport_epoch,
        report_sequence: 3,
        highest_sequence: 24,
        interval_ms: 500,
        received_frames: 18,
        lost_frames: 2,
        late_frames: 1,
        queue_depth_frames: 3,
        jitter_us: 4_000,
    }
}
