#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    ALPN_VOICE_LINK,
    audio_media::{MediaKeyGrantAad, MediaKeyGrantUnsigned, SignedMediaKeyGrant},
    codec::{CanonicalWireError, UnknownPart, WireBody, decode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{
        AccountId, AudioSessionId, DeviceId, EncryptionKeyId, ManifestId, RoomChannelId, RoomId,
    },
    limits::{
        ALLOWED_CLOCK_SKEW_MS, MEDIA_KEY_GRANT_LIFETIME_MS, VOICE_LINK_FRAME_BYTES,
        VOICE_LINK_HELLO_BYTES, VOICE_LINK_PROOF_BYTES, VOICE_LINK_PROOF_UNSIGNED_BYTES,
        VOICE_LINK_READY_BYTES, VOICE_LINK_TRANSCRIPT_BYTES,
    },
    message::MessageType,
    video_media::{
        StreamControl, StreamRefusal, StreamServing, StreamSubscribe, StreamSubscribeExtensions,
        TrackKind, VideoDecoders,
    },
    voice_link::*,
    voice_state::VoiceJoinId,
    wire::{
        ContentKeyCiphertext, Ed25519PublicKey, Ed25519Signature, HpkeEncapsulation,
        VoiceLinkExporterBinding, VoiceLinkNonce, VoiceLinkTranscriptDigest, WireVersion,
    },
};

fn bytes(source: &str, name: &str) -> Vec<u8> {
    let hex = source
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn vector(name: &str) -> Vec<u8> {
    bytes(
        include_str!("../../../testdata/wire-v1/voice-link-vectors.txt"),
        name,
    )
}

fn array<const N: usize>(name: &str) -> [u8; N] {
    vector(name).try_into().unwrap()
}

const ISSUED_I: u64 = 1_790_000_000_000;
const ISSUED_R: u64 = 1_790_000_000_500;
const GRANT_ISSUED: u64 = 1_790_000_001_000;

// Byte offsets inside a canonical hello vector: V1 byte, four 32-byte ids,
// a one-byte generation, the 32-byte manifest id and signing key, the
// 16-byte join id and the 32-byte nonce.
const GENERATION_AT: usize = 1 + 4 * 32;
const JOIN_ID_AT: usize = GENERATION_AT + 1 + 32 + 32;

fn join_id(first: u8) -> VoiceJoinId {
    let mut bytes = [0_u8; 16];
    for (offset, byte) in bytes.iter_mut().enumerate() {
        *byte = first + offset as u8;
    }
    VoiceJoinId::from_bytes(bytes)
}

fn initiator() -> VoiceLinkHello {
    VoiceLinkHello {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x01; 32]),
        channel_id: RoomChannelId::from_bytes([0x02; 32]),
        account_id: AccountId::from_bytes([0x03; 32]),
        device_id: DeviceId::from_bytes([0x05; 32]),
        device_generation: 1,
        manifest_id: ManifestId::from_bytes([0x06; 32]),
        device_signing_public_key: Ed25519PublicKey::from_bytes([0x07; 32]),
        join_id: join_id(0x10),
        nonce: VoiceLinkNonce::from_bytes([0x08; 32]),
        issued_at_ms: ISSUED_I,
        expires_at_ms: ISSUED_I + 20_000,
    }
}

fn responder() -> VoiceLinkHello {
    VoiceLinkHello {
        account_id: AccountId::from_bytes([0x13; 32]),
        device_id: DeviceId::from_bytes([0x15; 32]),
        device_generation: 2,
        manifest_id: ManifestId::from_bytes([0x16; 32]),
        device_signing_public_key: Ed25519PublicKey::from_bytes([0x17; 32]),
        join_id: join_id(0x20),
        nonce: VoiceLinkNonce::from_bytes([0x18; 32]),
        issued_at_ms: ISSUED_R,
        expires_at_ms: ISSUED_R + 20_000,
        ..initiator()
    }
}

fn transcript() -> VoiceLinkTranscript {
    VoiceLinkTranscript {
        version: WireVersion::new(),
        initiator: initiator(),
        responder: responder(),
    }
}

fn digest() -> VoiceLinkTranscriptDigest {
    VoiceLinkTranscriptDigest::from_bytes(array("transcript.digest"))
}

fn media_session_id() -> AudioSessionId {
    AudioSessionId::from_bytes(array("media_session_id"))
}

fn proof_unsigned(role: VoiceLinkRole) -> VoiceLinkProofUnsigned {
    VoiceLinkProofUnsigned {
        ext: Default::default(),
        version: WireVersion::new(),
        role,
        transcript_digest: digest(),
        exporter_binding: VoiceLinkExporterBinding::from_bytes([0x44; 32]),
    }
}

/// The vector's grant: the initiator's key for its direction of the link.
fn grant() -> SignedMediaKeyGrant {
    SignedMediaKeyGrant {
        version: WireVersion::new(),
        unsigned: MediaKeyGrantUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            aad: MediaKeyGrantAad {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([0x01; 32]),
                channel_id: RoomChannelId::from_bytes([0x02; 32]),
                session_id: media_session_id(),
                sender_account_id: AccountId::from_bytes([0x03; 32]),
                sender_device_id: DeviceId::from_bytes([0x05; 32]),
                sender_device_generation: 1,
                receiver_account_id: AccountId::from_bytes([0x13; 32]),
                receiver_device_id: DeviceId::from_bytes([0x15; 32]),
                receiver_device_generation: 2,
                receiver_encryption_key_id: EncryptionKeyId::from_bytes([0x19; 32]),
                key_epoch: 1,
                grant_sequence: 1,
                issued_at_ms: GRANT_ISSUED,
                expires_at_ms: GRANT_ISSUED + MEDIA_KEY_GRANT_LIFETIME_MS,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([0x1a; 32]),
            wrapped_key: ContentKeyCiphertext::from_bytes([0x1b; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([0x1c; 64]),
    }
}

fn report() -> VoiceLinkReceiverReport {
    VoiceLinkReceiverReport {
        report_sequence: 7,
        highest_sequence: 1_000,
        interval_ms: 500,
        received_frames: 24,
        lost_frames: 1,
        late_frames: 2,
        queue_depth_frames: 3,
        jitter_us: 12_000,
        bitrate_hint_bps: 24_000,
    }
}

fn frame(kind: VoiceLinkFrameKind) -> VoiceLinkFrame {
    VoiceLinkFrame {
        version: WireVersion::new(),
        kind,
    }
}

fn frames() -> [(&'static str, VoiceLinkFrameKind); 5] {
    [
        ("grant.frame", VoiceLinkFrameKind::MediaKeyGrant(grant())),
        ("report.frame", VoiceLinkFrameKind::ReceiverReport(report())),
        (
            "heartbeat.frame",
            VoiceLinkFrameKind::Heartbeat { sequence: 42 },
        ),
        (
            "close.frame",
            VoiceLinkFrameKind::Close {
                reason: VoiceLinkCloseReason::UNAUTHORIZED,
                retry_after_ms: None,
            },
        ),
        (
            "busy.frame",
            VoiceLinkFrameKind::Close {
                reason: VoiceLinkCloseReason::BUSY,
                retry_after_ms: Some(5_000),
            },
        ),
    ]
}

#[test]
fn voice_link_handshake_matches_independent_vectors() {
    assert_eq!(VOICE_LINK_ALPN, b"/hub/voice-link/1");
    assert_eq!(ALPN_VOICE_LINK, VOICE_LINK_ALPN);
    for (name, hello) in [
        ("hello.initiator", initiator()),
        ("hello.responder", responder()),
    ] {
        assert_eq!(
            encode_canonical_body(&hello).unwrap(),
            vector(name),
            "{name}"
        );
        assert_eq!(
            decode_canonical_body::<VoiceLinkHello>(&vector(name)).unwrap(),
            hello
        );
    }
    assert_eq!(
        encode_canonical_body(&transcript()).unwrap(),
        vector("transcript")
    );
    assert_eq!(
        derive_voice_link_transcript_digest(&transcript()).unwrap(),
        digest()
    );
    assert_eq!(
        derive_voice_link_media_session_id(&digest()),
        media_session_id()
    );

    let unsigned = proof_unsigned(VoiceLinkRole::INITIATOR);
    let encoded = encode_canonical_body(&unsigned).unwrap();
    assert_eq!(encoded, vector("proof.initiator.unsigned"));
    assert_eq!(
        signature_preimage(SignatureDomain::VoiceLinkInitiatorProof, &encoded).unwrap(),
        vector("proof.initiator.preimage")
    );
    assert_eq!(
        signature_preimage(
            SignatureDomain::VoiceLinkResponderProof,
            &encode_canonical_body(&proof_unsigned(VoiceLinkRole::RESPONDER)).unwrap()
        )
        .unwrap(),
        vector("proof.responder.preimage")
    );
    let signed = SignedVoiceLinkProof {
        version: WireVersion::new(),
        unsigned,
        device_signature: Ed25519Signature::from_bytes([0x09; 64]),
    };
    assert_eq!(
        encode_canonical_body(&signed).unwrap(),
        vector("proof.initiator.signed")
    );
    assert_eq!(
        decode_canonical_body::<SignedVoiceLinkProof>(&vector("proof.initiator.signed")).unwrap(),
        signed
    );

    let ready = VoiceLinkReady {
        ext: Default::default(),
        version: WireVersion::new(),
        transcript_digest: digest(),
    };
    assert_eq!(encode_canonical_body(&ready).unwrap(), vector("ready"));
    assert_eq!(
        decode_canonical_body::<VoiceLinkReady>(&vector("ready")).unwrap(),
        ready
    );

    // Every body travels under the live-audio message type.
    assert_eq!(VoiceLinkHello::MESSAGE_TYPE, MessageType::LiveAudio);
    assert_eq!(SignedVoiceLinkProof::MESSAGE_TYPE, MessageType::LiveAudio);
    assert_eq!(VoiceLinkReady::MESSAGE_TYPE, MessageType::LiveAudio);
    assert_eq!(VoiceLinkFrame::MESSAGE_TYPE, MessageType::LiveAudio);
}

#[test]
fn voice_link_frames_match_independent_vectors() {
    for (name, kind) in frames() {
        let value = frame(kind);
        assert_eq!(
            encode_canonical_body(&value).unwrap(),
            vector(name),
            "{name}"
        );
        assert_eq!(
            decode_canonical_body::<VoiceLinkFrame>(&vector(name)).unwrap(),
            value,
            "{name}"
        );
    }
}

#[test]
fn voice_link_bodies_meet_their_exact_bounds() {
    assert_eq!(
        VOICE_LINK_HELLO_BYTES,
        266 + hub_core::limits::FRAME_EXTENSION_BYTES
    );
    assert_eq!(
        VOICE_LINK_TRANSCRIPT_BYTES,
        533 + 2 * hub_core::limits::FRAME_EXTENSION_BYTES
    );
    assert_eq!(
        VOICE_LINK_PROOF_UNSIGNED_BYTES,
        66 + hub_core::limits::FRAME_EXTENSION_BYTES
    );
    assert_eq!(
        VOICE_LINK_PROOF_BYTES,
        132 + hub_core::limits::FRAME_EXTENSION_BYTES
    );
    assert_eq!(
        VOICE_LINK_READY_BYTES,
        33 + hub_core::limits::FRAME_EXTENSION_BYTES
    );
    assert_eq!(VOICE_LINK_FRAME_BYTES, 1_085);

    let issued = 1 << 63;
    let maximal = |hello: VoiceLinkHello| VoiceLinkHello {
        device_generation: u32::MAX,
        issued_at_ms: issued,
        expires_at_ms: issued + 30_000,
        ..hello
    };
    let hello = maximal(initiator());
    assert_eq!(
        encode_canonical_body(&hello).unwrap().len(),
        VOICE_LINK_HELLO_BYTES - hub_core::limits::FRAME_EXTENSION_BYTES
    );
    let maximal_transcript = VoiceLinkTranscript {
        version: WireVersion::new(),
        initiator: hello,
        responder: maximal(responder()),
    };
    assert_eq!(
        encode_canonical_body(&maximal_transcript).unwrap().len(),
        VOICE_LINK_TRANSCRIPT_BYTES - 2 * (hub_core::limits::FRAME_EXTENSION_BYTES - 1)
    );

    let mut maximal_grant = grant();
    let aad = &mut maximal_grant.unsigned.aad;
    aad.sender_device_generation = u32::MAX;
    aad.receiver_device_generation = u32::MAX;
    aad.key_epoch = u32::MAX;
    aad.grant_sequence = u64::MAX;
    aad.issued_at_ms = issued;
    aad.expires_at_ms = issued + MEDIA_KEY_GRANT_LIFETIME_MS;
    // A maximal signed grant body: one byte of version and tag beside 433
    // bytes of grant. The link's maximum is now a stream control.
    assert_eq!(
        encode_canonical_body(&frame(VoiceLinkFrameKind::MediaKeyGrant(
            maximal_grant.clone()
        )))
        .unwrap()
        .len(),
        435
    );
    let media_key_len = encode_canonical_body(&frame(VoiceLinkFrameKind::MediaKeyGrant(
        maximal_grant.clone(),
    )))
    .unwrap()
    .len();
    // A link-level video key carries the same maximal grant body.
    let video_key_len = encode_canonical_body(&frame(VoiceLinkFrameKind::VideoKey(maximal_grant)))
        .unwrap()
        .len();
    assert_eq!(video_key_len, media_key_len);
    assert!(video_key_len <= VOICE_LINK_FRAME_BYTES);
    assert_eq!(VOICE_LINK_FRAME_BYTES, 1_085);

    // Trailing bytes, a later wire version and an oversize body do not decode.
    for name in ["grant.frame", "heartbeat.frame", "busy.frame"] {
        let mut trailing = vector(name);
        trailing.push(0);
        assert!(decode_canonical_body::<VoiceLinkFrame>(&trailing).is_err());
        let mut version = vector(name);
        version[0] = 2;
        assert!(decode_canonical_body::<VoiceLinkFrame>(&version).is_err());
    }
    let mut oversize = vector("grant.frame");
    oversize.resize(VOICE_LINK_FRAME_BYTES + 1, 0);
    assert!(decode_canonical_body::<VoiceLinkFrame>(&oversize).is_err());
    let mut oversize_hello = vector("hello.initiator");
    oversize_hello.resize(VOICE_LINK_HELLO_BYTES + 1, 0);
    assert!(decode_canonical_body::<VoiceLinkHello>(&oversize_hello).is_err());
}

#[test]
fn voice_link_frame_tags_and_close_reasons_are_open_and_roles_closed_sets() {
    // A tag this build does not know is unknown, never malformed.
    for tag in [0, 13, 0x7f] {
        let mut encoded = vector("heartbeat.frame");
        encoded[1] = tag;
        assert!(
            matches!(
                decode_canonical_body::<VoiceLinkFrame>(&encoded),
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == u16::from(tag)
            ),
            "tag {tag}"
        );
    }
    // A close reason this build does not know decodes and reads as PROTOCOL.
    for code in [0, 3, 6, 8, 10] {
        let mut encoded = vector("close.frame");
        encoded[2] = code;
        let reason = VoiceLinkCloseReason::from_code(u16::from(code)).unwrap();
        assert!(!reason.is_known());
        assert_eq!(reason.effective(), VoiceLinkCloseReason::PROTOCOL);
        assert_eq!(
            decode_canonical_body::<VoiceLinkFrame>(&encoded).unwrap(),
            frame(VoiceLinkFrameKind::Close {
                reason,
                retry_after_ms: None,
            }),
            "reason {code}"
        );
    }
    // A later reason may carry a retry hint this build cannot interpret.
    let mut busy = vector("busy.frame");
    busy[2] = 10;
    assert!(decode_canonical_body::<VoiceLinkFrame>(&busy).is_ok());
    for reason in [
        VoiceLinkCloseReason::DONE,
        VoiceLinkCloseReason::UNAUTHORIZED,
        VoiceLinkCloseReason::PROTOCOL,
        VoiceLinkCloseReason::VERSION,
        VoiceLinkCloseReason::BUSY,
        VoiceLinkCloseReason::TIMEOUT,
    ] {
        assert!(reason.is_known());
        assert_eq!(reason.effective(), reason);
        assert_eq!(VoiceLinkCloseReason::from_code(reason.code()), Some(reason));
    }
    assert_eq!(
        [1, 2, 4, 5, 7, 9],
        [
            VoiceLinkCloseReason::DONE.code(),
            VoiceLinkCloseReason::UNAUTHORIZED.code(),
            VoiceLinkCloseReason::PROTOCOL.code(),
            VoiceLinkCloseReason::VERSION.code(),
            VoiceLinkCloseReason::BUSY.code(),
            VoiceLinkCloseReason::TIMEOUT.code(),
        ]
    );

    // The proof's role byte follows its two version bytes.
    for role in [0, 3] {
        let mut encoded = vector("proof.initiator.signed");
        encoded[2] = role;
        assert!(decode_canonical_body::<SignedVoiceLinkProof>(&encoded).is_err());
    }
    assert_eq!(VoiceLinkRole::INITIATOR.peer(), VoiceLinkRole::RESPONDER);
    assert_eq!(VoiceLinkRole::RESPONDER.peer(), VoiceLinkRole::INITIATOR);
}

#[test]
fn only_a_busy_close_carries_a_bounded_retry_after() {
    let close = |reason, retry_after_ms| {
        frame(VoiceLinkFrameKind::Close {
            reason,
            retry_after_ms,
        })
        .validate_shape()
    };
    assert!(close(VoiceLinkCloseReason::BUSY, Some(250)).is_ok());
    assert!(close(VoiceLinkCloseReason::BUSY, Some(5_000)).is_ok());
    for retry_after_ms in [None, Some(249), Some(5_001)] {
        assert_eq!(
            close(VoiceLinkCloseReason::BUSY, retry_after_ms),
            Err(VoiceLinkShapeError::InvalidCloseRetryAfter)
        );
    }
    assert_eq!(
        close(VoiceLinkCloseReason::DONE, Some(1_000)),
        Err(VoiceLinkShapeError::InvalidCloseRetryAfter)
    );
    assert!(close(VoiceLinkCloseReason::TIMEOUT, None).is_ok());

    // A busy close without its retry-after does not decode.
    let mut encoded = vector("busy.frame");
    encoded.truncate(4);
    encoded[3] = 0;
    assert!(decode_canonical_body::<VoiceLinkFrame>(&encoded).is_err());
}

#[test]
fn voice_link_hello_rejects_zero_fields_and_a_bad_lifetime() {
    let cases = [
        (
            VoiceLinkHello {
                room_id: RoomId::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroRoomId,
        ),
        (
            VoiceLinkHello {
                channel_id: RoomChannelId::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroChannelId,
        ),
        (
            VoiceLinkHello {
                account_id: AccountId::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroAccountId,
        ),
        (
            VoiceLinkHello {
                device_id: DeviceId::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroDeviceId,
        ),
        (
            VoiceLinkHello {
                device_generation: 0,
                ..initiator()
            },
            VoiceLinkShapeError::ZeroDeviceGeneration,
        ),
        (
            VoiceLinkHello {
                manifest_id: ManifestId::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroManifestId,
        ),
        (
            VoiceLinkHello {
                device_signing_public_key: Ed25519PublicKey::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroSigningKey,
        ),
        (
            VoiceLinkHello {
                join_id: VoiceJoinId::from_bytes([0; 16]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroJoinId,
        ),
        (
            VoiceLinkHello {
                nonce: VoiceLinkNonce::from_bytes([0; 32]),
                ..initiator()
            },
            VoiceLinkShapeError::ZeroNonce,
        ),
        (
            VoiceLinkHello {
                expires_at_ms: ISSUED_I,
                ..initiator()
            },
            VoiceLinkShapeError::InvalidLifetime,
        ),
        (
            VoiceLinkHello {
                expires_at_ms: ISSUED_I + 30_001,
                ..initiator()
            },
            VoiceLinkShapeError::InvalidLifetime,
        ),
        (
            VoiceLinkHello {
                issued_at_ms: 0,
                expires_at_ms: 1,
                ..initiator()
            },
            VoiceLinkShapeError::InvalidLifetime,
        ),
    ];
    for (hello, error) in cases {
        assert_eq!(hello.validate_shape(), Err(error));
    }

    // Zero bytes patched into the vector do not decode either.
    let valid = vector("hello.initiator");
    for (at, len) in [(GENERATION_AT, 1), (JOIN_ID_AT, 16)] {
        let mut encoded = valid.clone();
        encoded[at..at + len].fill(0);
        assert!(decode_canonical_body::<VoiceLinkHello>(&encoded).is_err());
    }
}

#[test]
fn voice_link_hello_is_current_within_the_clock_skew() {
    let hello = initiator();
    assert!(hello.is_current_at(ISSUED_I));
    assert!(hello.is_current_at(ISSUED_I - ALLOWED_CLOCK_SKEW_MS));
    assert!(!hello.is_current_at(ISSUED_I - ALLOWED_CLOCK_SKEW_MS - 1));
    assert!(hello.is_current_at(hello.expires_at_ms + ALLOWED_CLOCK_SKEW_MS - 1));
    assert!(!hello.is_current_at(hello.expires_at_ms + ALLOWED_CLOCK_SKEW_MS));
}

#[test]
fn voice_link_transcript_needs_one_room_one_channel_and_two_accounts() {
    transcript().validate_shape().unwrap();
    let with_responder = |responder: VoiceLinkHello| VoiceLinkTranscript {
        responder,
        ..transcript()
    };
    let cases = [
        (
            with_responder(VoiceLinkHello {
                room_id: RoomId::from_bytes([0x31; 32]),
                ..responder()
            }),
            VoiceLinkShapeError::RoomMismatch,
        ),
        (
            with_responder(VoiceLinkHello {
                channel_id: RoomChannelId::from_bytes([0x32; 32]),
                ..responder()
            }),
            VoiceLinkShapeError::ChannelMismatch,
        ),
        (
            with_responder(VoiceLinkHello {
                nonce: initiator().nonce,
                ..responder()
            }),
            VoiceLinkShapeError::NonceReuse,
        ),
        (
            with_responder(VoiceLinkHello {
                account_id: initiator().account_id,
                ..responder()
            }),
            VoiceLinkShapeError::AccountReuse,
        ),
        (
            with_responder(VoiceLinkHello {
                device_generation: 0,
                ..responder()
            }),
            VoiceLinkShapeError::ZeroDeviceGeneration,
        ),
    ];
    for (value, error) in cases {
        assert_eq!(value.validate_shape(), Err(error));
        assert!(encode_canonical_body(&value).is_err());
    }
    assert_eq!(transcript().hello(VoiceLinkRole::INITIATOR), &initiator());
    assert_eq!(transcript().hello(VoiceLinkRole::RESPONDER), &responder());
}

#[test]
fn a_media_key_grant_must_key_this_link_in_its_senders_direction() {
    let link = transcript();
    let session_id = media_session_id();
    link.check_media_key_grant(session_id, VoiceLinkRole::INITIATOR, &grant())
        .unwrap();
    // The same grant cannot pass as the responder's.
    assert_eq!(
        link.check_media_key_grant(session_id, VoiceLinkRole::RESPONDER, &grant()),
        Err(VoiceLinkShapeError::MediaKeyGrantMismatch)
    );
    // Nor for another link, channel, room or receiver device.
    assert_eq!(
        link.check_media_key_grant(
            AudioSessionId::from_bytes([0x51; 16]),
            VoiceLinkRole::INITIATOR,
            &grant()
        ),
        Err(VoiceLinkShapeError::MediaKeyGrantMismatch)
    );
    let changes: [fn(&mut MediaKeyGrantAad); 4] = [
        |aad| aad.channel_id = RoomChannelId::from_bytes([0x52; 32]),
        |aad| aad.room_id = RoomId::from_bytes([0x53; 32]),
        |aad| aad.receiver_device_id = DeviceId::from_bytes([0x54; 32]),
        |aad| aad.sender_device_generation = 2,
    ];
    for change in changes {
        let mut other = grant();
        change(&mut other.unsigned.aad);
        assert_eq!(
            link.check_media_key_grant(session_id, VoiceLinkRole::INITIATOR, &other),
            Err(VoiceLinkShapeError::MediaKeyGrantMismatch)
        );
    }
    // A malformed grant is refused as such.
    let mut unsigned_grant = grant();
    unsigned_grant.device_signature = Ed25519Signature::from_bytes([0; 64]);
    assert_eq!(
        link.check_media_key_grant(session_id, VoiceLinkRole::INITIATOR, &unsigned_grant),
        Err(VoiceLinkShapeError::InvalidMediaKeyGrant)
    );
}

#[test]
fn voice_link_receiver_reports_and_heartbeats_keep_their_bounds() {
    frame(VoiceLinkFrameKind::ReceiverReport(report()))
        .validate_shape()
        .unwrap();
    let invalid = [
        VoiceLinkReceiverReport {
            report_sequence: 0,
            ..report()
        },
        VoiceLinkReceiverReport {
            highest_sequence: 0,
            ..report()
        },
        VoiceLinkReceiverReport {
            interval_ms: 499,
            ..report()
        },
        VoiceLinkReceiverReport {
            received_frames: 0,
            lost_frames: 0,
            late_frames: 0,
            ..report()
        },
        VoiceLinkReceiverReport {
            received_frames: 25,
            lost_frames: 1,
            ..report()
        },
        VoiceLinkReceiverReport {
            received_frames: u16::MAX,
            lost_frames: 1,
            ..report()
        },
        VoiceLinkReceiverReport {
            late_frames: 26,
            ..report()
        },
        VoiceLinkReceiverReport {
            queue_depth_frames: hub_core::limits::AUDIO_JITTER_BUFFER_FRAMES + 1,
            ..report()
        },
        VoiceLinkReceiverReport {
            jitter_us: 1_000_001,
            ..report()
        },
        VoiceLinkReceiverReport {
            bitrate_hint_bps: hub_core::limits::AUDIO_MIN_BITRATE_BPS - 1,
            ..report()
        },
        VoiceLinkReceiverReport {
            bitrate_hint_bps: hub_core::limits::AUDIO_MAX_BITRATE_BPS + 1,
            ..report()
        },
    ];
    for value in invalid {
        assert_eq!(
            value.validate_shape(),
            Err(VoiceLinkShapeError::InvalidReceiverReport),
            "{value:?}"
        );
        assert!(encode_canonical_body(&frame(VoiceLinkFrameKind::ReceiverReport(value))).is_err());
    }

    assert_eq!(
        frame(VoiceLinkFrameKind::Heartbeat { sequence: 0 }).validate_shape(),
        Err(VoiceLinkShapeError::ZeroHeartbeatSequence)
    );
    let mut encoded = vector("heartbeat.frame");
    encoded[2] = 0;
    assert!(decode_canonical_body::<VoiceLinkFrame>(&encoded).is_err());
}

#[test]
fn voice_link_proof_and_ready_reject_zero_digests_bindings_and_signatures() {
    let mut zero_digest = proof_unsigned(VoiceLinkRole::INITIATOR);
    zero_digest.transcript_digest = VoiceLinkTranscriptDigest::from_bytes([0; 32]);
    assert_eq!(
        zero_digest.validate_shape(),
        Err(VoiceLinkShapeError::ZeroTranscriptDigest)
    );
    let mut zero_binding = proof_unsigned(VoiceLinkRole::INITIATOR);
    zero_binding.exporter_binding = VoiceLinkExporterBinding::from_bytes([0; 32]);
    assert_eq!(
        zero_binding.validate_shape(),
        Err(VoiceLinkShapeError::ZeroExporterBinding)
    );
    let zero_signature = SignedVoiceLinkProof {
        version: WireVersion::new(),
        unsigned: proof_unsigned(VoiceLinkRole::INITIATOR),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    assert_eq!(
        zero_signature.validate_shape(),
        Err(VoiceLinkShapeError::ZeroSignature)
    );
    let zero_ready = VoiceLinkReady {
        ext: Default::default(),
        version: WireVersion::new(),
        transcript_digest: VoiceLinkTranscriptDigest::from_bytes([0; 32]),
    };
    assert_eq!(
        zero_ready.validate_shape(),
        Err(VoiceLinkShapeError::ZeroTranscriptDigest)
    );
}

/// T13: a stream control rides the link's control stream under tag 5, a
/// link-level video key under tag 11, and the link's video session id is its
/// own, apart from the audio one.
#[test]
fn stream_controls_ride_a_voice_link_under_their_own_tag() {
    let controls = [
        StreamControl::Subscribe {
            track: TrackKind::CAMERA,
            request: StreamSubscribe {
                encoding: Some(0),
                max_temporal: 1,
                decoders: VideoDecoders::H264_ANNEXB | VideoDecoders::VP8,
                max_height: 720,
                ext: StreamSubscribeExtensions {
                    h264_level: Some(42),
                    ..StreamSubscribeExtensions::default()
                },
            },
        },
        StreamControl::Unsubscribe {
            track: TrackKind::SCREEN,
        },
        StreamControl::Refused {
            track: TrackKind::SCREEN,
            reason: StreamRefusal::FULL,
        },
        StreamControl::KeyframeRequest {
            track: TrackKind::CAMERA,
            generation: 9,
            encoding: 1,
        },
        StreamControl::Serving {
            track: TrackKind::CAMERA,
            serving: StreamServing {
                generation: 9,
                encoding: Some(1),
                reason: StreamServing::UPLOAD,
                ext: Default::default(),
            },
        },
    ];
    for control in controls {
        let value = frame(VoiceLinkFrameKind::Stream(control));
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded[1], 5, "{value:?}");
        assert_eq!(
            decode_canonical_body::<VoiceLinkFrame>(&encoded).unwrap(),
            value
        );
    }
    // A link-level video key has its own tag and body.
    let value = frame(VoiceLinkFrameKind::VideoKey(grant()));
    let encoded = encode_canonical_body(&value).unwrap();
    assert_eq!(encoded[1], 11);
    assert_eq!(
        decode_canonical_body::<VoiceLinkFrame>(&encoded).unwrap(),
        value
    );
    // A malformed control inside is refused with the frame.
    assert_eq!(
        frame(VoiceLinkFrameKind::Stream(StreamControl::Ended {
            track: TrackKind::SCREEN,
            generation: 0,
        }))
        .validate_shape(),
        Err(VoiceLinkShapeError::InvalidStreamControl)
    );
    let mut unknown = encode_canonical_body(&frame(VoiceLinkFrameKind::Stream(
        StreamControl::Unsubscribe {
            track: TrackKind::SCREEN,
        },
    )))
    .unwrap();
    unknown[2] = 20;
    assert!(decode_canonical_body::<VoiceLinkFrame>(&unknown).is_err());

    let video = derive_voice_link_video_session_id(&digest());
    assert_ne!(video, media_session_id());
    assert_ne!(video, AudioSessionId::from_bytes([0; 16]));
    // A grant keying the audio session does not key the video one.
    let link = transcript();
    assert_eq!(
        link.check_media_key_grant(video, VoiceLinkRole::INITIATOR, &grant()),
        Err(VoiceLinkShapeError::MediaKeyGrantMismatch)
    );
}
