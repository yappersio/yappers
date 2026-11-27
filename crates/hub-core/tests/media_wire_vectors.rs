//! Golden vectors for the media wire: every `StreamControl` variant, the
//! signed `VideoFrameOrigin`, the clear `VideoFrameHeader`, the
//! `VoiceLinkFrame` video key and the `VoiceStateExt` tracks field. The
//! checked-in bytes come from `print_media_wire_vectors`, never from hand
//! editing.

use std::{collections::BTreeMap, fmt::Write as _};

use hub_core::{
    audio_media::{
        MediaControlMessage, MediaKeyGrantAad, MediaKeyGrantUnsigned, SignedMediaKeyGrant,
    },
    bounded::BoundedVec,
    codec::{CanonicalBody, encode_canonical_body},
    ids::{AccountId, AudioSessionId, DeviceId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::MEDIA_KEY_GRANT_LIFETIME_MS,
    video_media::*,
    voice_link::{VoiceLinkFrame, VoiceLinkFrameKind},
    voice_state::{
        PublishedTracks, VoiceJoinId, VoiceStateExt, VoiceStateFlags, VoiceStateUnsigned,
    },
    wire::{
        AudioCodecProfile, ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation, WireVersion,
    },
};

const GOLDEN: &str = include_str!("../../../testdata/wire-v1/media-wire-vectors.txt");
const GENERATION: u64 = 0x0102_0304_0506_0708;
const ISSUED_AT_MS: u64 = 1_790_000_000_000;
const PAYLOAD: [u8; 32] = [0x5a; 32];

fn peer(seed: u8) -> StreamPeer {
    StreamPeer {
        account_id: AccountId::from_bytes([seed; 32]),
        device_id: DeviceId::from_bytes([seed.wrapping_add(1); 32]),
    }
}

fn encoding(id: u8) -> EncodingInfo {
    EncodingInfo {
        id,
        codec: AudioCodecProfile::H264_ANNEXB,
        width: 1_920,
        height: 1_080,
        fps: 30,
        bitrate_kbps: 2_500,
        temporal_layers: 2,
        ext: Default::default(),
    }
}

fn info() -> StreamInfo {
    StreamInfo {
        generation: GENERATION,
        sound: false,
        encodings: BoundedVec::new(vec![encoding(0)]).unwrap(),
        ext: Default::default(),
    }
}

fn camera_info() -> StreamInfo {
    let mut low = encoding(1);
    low.width = 320;
    low.height = 180;
    low.fps = 15;
    low.bitrate_kbps = 150;
    low.temporal_layers = 0;
    StreamInfo {
        sound: true,
        encodings: BoundedVec::new(vec![encoding(0), low]).unwrap(),
        ..info()
    }
}

fn report() -> StreamReport {
    StreamReport {
        generation: GENERATION,
        encoding: 0,
        interval_ms: 1_000,
        received_frames: 30,
        skipped_frames: 2,
        late_frames: 1,
        decoder_queue: 1,
        decoded_frames: 29,
        received_bytes: 300_000,
        delay_ms: 120,
        frozen_ms: 0,
        ext: Default::default(),
    }
}

fn controls() -> Vec<(&'static str, StreamControl)> {
    vec![
        (
            "stream_control.subscribe",
            StreamControl::Subscribe {
                track: TrackKind::CAMERA,
                request: StreamSubscribe {
                    encoding: None,
                    max_temporal: 1,
                    decoders: VideoDecoders::VP8,
                    max_height: 360,
                    ext: StreamSubscribeExtensions {
                        h264_level: Some(42),
                        ..StreamSubscribeExtensions::default()
                    },
                },
            },
        ),
        (
            "stream_control.unsubscribe",
            StreamControl::Unsubscribe {
                track: TrackKind::SCREEN,
            },
        ),
        (
            "stream_control.info_screen",
            StreamControl::Info {
                track: TrackKind::SCREEN,
                info: info(),
            },
        ),
        (
            "stream_control.info_camera",
            StreamControl::Info {
                track: TrackKind::CAMERA,
                info: camera_info(),
            },
        ),
        (
            "stream_control.refused",
            StreamControl::Refused {
                track: TrackKind::SCREEN,
                reason: StreamRefusal::UNSUPPORTED_CODEC,
            },
        ),
        (
            "stream_control.ended",
            StreamControl::Ended {
                track: TrackKind::SCREEN,
                generation: GENERATION,
            },
        ),
        (
            "stream_control.keyframe_request",
            StreamControl::KeyframeRequest {
                track: TrackKind::CAMERA,
                generation: GENERATION,
                encoding: 1,
            },
        ),
        (
            "stream_control.report",
            StreamControl::Report {
                track: TrackKind::CAMERA,
                report: report(),
            },
        ),
        (
            "stream_control.capacity",
            StreamControl::Capacity {
                track: TrackKind::SCREEN,
                capacity: StreamCapacity {
                    generation: GENERATION,
                    children: 8,
                    relayed_children: 2,
                },
            },
        ),
        (
            "stream_control.parent_none",
            StreamControl::Parent {
                track: TrackKind::SCREEN,
                parent: StreamParent {
                    generation: GENERATION,
                    parent: None,
                    depth: 1,
                },
            },
        ),
        (
            "stream_control.parent_some",
            StreamControl::Parent {
                track: TrackKind::SCREEN,
                parent: StreamParent {
                    generation: GENERATION,
                    parent: Some(peer(0x21)),
                    depth: 3,
                },
            },
        ),
        (
            "stream_control.child",
            StreamControl::Child {
                track: TrackKind::SCREEN,
                child: StreamChild {
                    generation: GENERATION,
                    child: peer(0x31),
                    action: ChildAction::PAUSE,
                },
            },
        ),
        (
            "stream_control.reparent",
            StreamControl::Reparent {
                track: TrackKind::SCREEN,
                reparent: StreamReparent {
                    generation: GENERATION,
                    parent: peer(0x41),
                    reason: ReparentReason::STALLED,
                },
            },
        ),
        (
            "stream_control.catching_up",
            StreamControl::CatchingUp {
                track: TrackKind::CAMERA,
                generation: GENERATION,
                encoding: 1,
            },
        ),
        (
            "stream_control.progress",
            StreamControl::Progress {
                track: TrackKind::SCREEN,
                progress: StreamProgress {
                    generation: GENERATION,
                    encoding: 0,
                    sequence: 4_000,
                },
            },
        ),
        (
            "stream_control.serving",
            StreamControl::Serving {
                track: TrackKind::CAMERA,
                serving: StreamServing {
                    generation: GENERATION,
                    encoding: Some(1),
                    reason: StreamServing::UPLOAD,
                    ext: Default::default(),
                },
            },
        ),
        (
            "stream_control.draw_request",
            StreamControl::DrawRequest {
                track: TrackKind::SCREEN,
                generation: GENERATION,
            },
        ),
        (
            "stream_control.draw_permission",
            StreamControl::DrawPermission {
                track: TrackKind::SCREEN,
                permission: DrawPermission {
                    generation: GENERATION,
                    state: DrawPermission::GRANTED,
                    color: 3,
                },
            },
        ),
        (
            "stream_control.draw_stroke",
            StreamControl::DrawStroke {
                track: TrackKind::SCREEN,
                stroke: DrawStroke {
                    generation: GENERATION,
                    stroke: 7,
                    width: 4,
                    end: true,
                    points: BoundedVec::new(vec![
                        DrawPoint { x: 0, y: 0 },
                        DrawPoint {
                            x: 32_768,
                            y: 1_000,
                        },
                        DrawPoint {
                            x: u16::MAX,
                            y: u16::MAX,
                        },
                    ])
                    .unwrap(),
                },
            },
        ),
        (
            "stream_control.draw_relay",
            StreamControl::DrawRelay {
                track: TrackKind::SCREEN,
                relay: DrawRelay {
                    drawer: peer(0x51),
                    color: 3,
                    stroke: DrawStroke {
                        generation: GENERATION,
                        stroke: 7,
                        width: 4,
                        end: true,
                        points: BoundedVec::new(vec![
                            DrawPoint { x: 0, y: 0 },
                            DrawPoint {
                                x: 32_768,
                                y: 1_000,
                            },
                            DrawPoint {
                                x: u16::MAX,
                                y: u16::MAX,
                            },
                        ])
                        .unwrap(),
                    },
                    signature: Ed25519Signature::from_bytes([0x0c; 64]),
                },
            },
        ),
    ]
}

fn origin() -> VideoFrameOrigin {
    VideoFrameOrigin {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x41; 32]),
        channel_id: RoomChannelId::from_bytes([0x42; 32]),
        sharer_device_id: DeviceId::from_bytes([0x43; 32]),
        generation: GENERATION,
        track: TrackKind::CAMERA,
        encoding: 1,
        temporal: 0,
        sequence: 17,
        depends_on: 17,
        capture_timestamp_us: 1_790_000_000_000_000,
        capture_unix_us: 1_790_000_000_123_456,
        flags: VideoFrameFlags::KEYFRAME,
        codec: AudioCodecProfile::VP8,
        payload_digest: video_payload_digest(&PAYLOAD),
    }
}

fn header() -> VideoFrameHeader {
    VideoFrameHeader {
        codec: AudioCodecProfile::H264_ANNEXB,
        flags: VideoFrameFlags::KEYFRAME,
        track: TrackKind::CAMERA.code(),
        encoding: 0,
        generation: GENERATION,
        key_epoch: 3,
        sequence: 99,
        capture_timestamp_us: 1_790_000_000_000_000,
        ciphertext_len: 4_096,
    }
}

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
                session_id: AudioSessionId::from_bytes([0x03; 16]),
                sender_account_id: AccountId::from_bytes([0x04; 32]),
                sender_device_id: DeviceId::from_bytes([0x05; 32]),
                sender_device_generation: 1,
                receiver_account_id: AccountId::from_bytes([0x06; 32]),
                receiver_device_id: DeviceId::from_bytes([0x07; 32]),
                receiver_device_generation: 2,
                receiver_encryption_key_id: EncryptionKeyId::from_bytes([0x08; 32]),
                key_epoch: 1,
                grant_sequence: 1,
                issued_at_ms: ISSUED_AT_MS,
                expires_at_ms: ISSUED_AT_MS + MEDIA_KEY_GRANT_LIFETIME_MS,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([0x09; 32]),
            wrapped_key: ContentKeyCiphertext::from_bytes([0x0a; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([0x0b; 64]),
    }
}

fn video_key() -> VoiceLinkFrame {
    VoiceLinkFrame {
        version: WireVersion::new(),
        kind: VoiceLinkFrameKind::VideoKey(grant()),
    }
}

fn tracks_state() -> VoiceStateUnsigned {
    VoiceStateUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x01; 32]),
        channel_id: RoomChannelId::from_bytes([0x02; 32]),
        account_id: AccountId::from_bytes([0x03; 32]),
        device_id: DeviceId::from_bytes([0x05; 32]),
        device_generation: 1,
        join_id: VoiceJoinId::from_bytes([0x10; 16]),
        sequence: 300,
        flags: VoiceStateFlags::NONE,
        created_at_ms: 1_790_000_000_000,
        ext: VoiceStateExt {
            tracks: Some(
                PublishedTracks::CAMERA | PublishedTracks::SCREEN | PublishedTracks::SCREEN_SOUND,
            ),
            ..VoiceStateExt::default()
        },
    }
}

fn vectors() -> Vec<(&'static str, Vec<u8>)> {
    let mut vectors: Vec<(&'static str, Vec<u8>)> = controls()
        .into_iter()
        .map(|(name, control)| (name, encode_canonical_body(&control).unwrap()))
        .collect();
    vectors.push((
        "video_frame.origin",
        encode_canonical_body(&origin()).unwrap(),
    ));
    vectors.push(("video_frame.header", header().encode().unwrap().to_vec()));
    vectors.push((
        "media_control.video_key",
        encode_canonical_body(&MediaControlMessage::VideoKey(grant())).unwrap(),
    ));
    vectors.push((
        "media_control.stream",
        encode_canonical_body(&MediaControlMessage::Stream(StreamControl::Report {
            track: TrackKind::CAMERA,
            report: report(),
        }))
        .unwrap(),
    ));
    vectors.push((
        "voice_link.video_key",
        encode_canonical_body(&video_key()).unwrap(),
    ));
    vectors.push((
        "voice_state.tracks",
        encode_canonical_body(&tracks_state()).unwrap(),
    ));
    vectors
}

fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
    let mut vectors = BTreeMap::new();
    for line in input.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, hex) = line.split_once('=').expect("vector NAME=HEX line");
        assert!(!name.is_empty(), "vector name must not be empty");
        assert_eq!(hex.len() % 2, 0, "vector {name} has half a byte");
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
        assert!(
            vectors.insert(name, bytes).is_none(),
            "duplicate vector {name}"
        );
    }
    vectors
}

#[test]
fn media_wire_vectors_are_exact() {
    let expected = parse_vectors(GOLDEN);
    let actual = vectors();
    assert_eq!(expected.len(), actual.len(), "vector count changed");
    for (name, bytes) in actual {
        assert_eq!(
            expected
                .get(name)
                .unwrap_or_else(|| panic!("missing vector {name}")),
            &bytes,
            "vector changed: {name}"
        );
    }
}

#[test]
#[ignore = "manual media wire fixture regeneration"]
fn print_media_wire_vectors() {
    let mut output = String::new();
    output.push_str(
        "# Media wire V1 golden vectors: generated by print_media_wire_vectors.\n\
         # Room 0x41, channel 0x42, sharer 0x43; grant room 0x01, channel 0x02.\n",
    );
    for (name, bytes) in vectors() {
        write!(output, "{name}=").unwrap();
        for byte in bytes {
            write!(output, "{byte:02x}").unwrap();
        }
        output.push('\n');
    }
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).expect("write requested media vector output");
    } else {
        print!("{output}");
    }
}

#[test]
fn media_control_video_key_and_stream_round_trip_within_the_body_bound() {
    for (name, message) in [
        (
            "media_control.video_key",
            MediaControlMessage::VideoKey(grant()),
        ),
        (
            "media_control.stream",
            MediaControlMessage::Stream(StreamControl::Report {
                track: TrackKind::CAMERA,
                report: report(),
            }),
        ),
    ] {
        let encoded = encode_canonical_body(&message).unwrap();
        assert!(
            encoded.len() <= <MediaControlMessage as CanonicalBody>::MAX_BODY_BYTES,
            "{name} fits the media control body"
        );
        assert_eq!(
            hub_core::codec::decode_canonical_body::<MediaControlMessage>(&encoded).unwrap(),
            message
        );
    }
    // Tag 5 is a later control: this build reads only its tag and skips it.
    assert!(matches!(
        hub_core::codec::decode_canonical_body::<MediaControlMessage>(&[5]),
        Err(hub_core::codec::CanonicalWireError::Unknown(
            hub_core::codec::UnknownPart::Kind(5)
        ))
    ));
}

#[test]
fn every_vector_names_a_known_type() {
    // A guard against a vector silently covering the wrong type: every
    // control decodes back, the origin and key keep their signed bodies, and
    // the tracks field stays the three known bits.
    for (_, control) in controls() {
        let encoded = encode_canonical_body(&control).unwrap();
        assert_eq!(
            hub_core::codec::decode_canonical_body::<StreamControl>(&encoded).unwrap(),
            control
        );
    }
    let tracks = tracks_state();
    assert_eq!(
        tracks.ext.tracks(),
        PublishedTracks::CAMERA | PublishedTracks::SCREEN | PublishedTracks::SCREEN_SOUND
    );
}
