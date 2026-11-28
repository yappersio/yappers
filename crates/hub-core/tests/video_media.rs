//! T13 (`docs/design/screen-share.md`): the screen share's control frames,
//! its signed frame origin and the `HVF1` header of one video frame stream.

#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::{encode_canonical_body, region};

use hub_core::{
    audio_media::{
        ENCRYPTED_MEDIA_FRAME_FORMAT, ENCRYPTED_MEDIA_FRAME_HEADER_BYTES, EncryptedMediaDatagram,
        EncryptedMediaDatagramError, MediaControlMessage, decode_encrypted_media_datagram,
        encode_encrypted_media_datagram,
    },
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, AudioSessionId, DeviceId, RoomChannelId, RoomId},
    limits::{
        DRAW_BATCH_MAX_POINTS, STREAM_CONTROL_BYTES, STREAM_MAX_UNI_STREAMS,
        VIDEO_FRAME_ENVELOPE_BYTES, VIDEO_FRAME_HEADER_BYTES, VIDEO_FRAME_MAX_BYTES,
        VIDEO_FRAME_ORIGIN_BYTES, VIDEO_FRAME_PAYLOAD_MAX_BYTES,
    },
    message::MessageType,
    video_media::*,
    wire::{AudioCodecProfile, Ed25519Signature, VideoPayloadDigest, WireVersion},
};

const GENERATION: u64 = 0x0102_0304_0506_0708;
const GRANT_ID: u64 = 0x1112_1314_1516_1718;

fn grant_ext() -> ControlPermissionExtensions {
    ControlPermissionExtensions {
        grant_id: Some(GRANT_ID),
        ..ControlPermissionExtensions::default()
    }
}

fn input_grant_ext() -> ControlInputExtensions {
    ControlInputExtensions {
        grant_id: Some(GRANT_ID),
        ..ControlInputExtensions::default()
    }
}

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

/// A camera: two encodings, main and low.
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

/// One control of every kind.
fn controls() -> Vec<StreamControl> {
    vec![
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
        StreamControl::Unsubscribe {
            track: TrackKind::SCREEN,
        },
        StreamControl::Info {
            track: TrackKind::SCREEN,
            info: info(),
        },
        StreamControl::Info {
            track: TrackKind::CAMERA,
            info: camera_info(),
        },
        StreamControl::Refused {
            track: TrackKind::SCREEN,
            reason: StreamRefusal::UNSUPPORTED_CODEC,
        },
        StreamControl::Ended {
            track: TrackKind::SCREEN,
            generation: GENERATION,
        },
        StreamControl::KeyframeRequest {
            track: TrackKind::CAMERA,
            generation: GENERATION,
            encoding: 1,
        },
        StreamControl::Report {
            track: TrackKind::CAMERA,
            report: report(),
        },
        StreamControl::Capacity {
            track: TrackKind::SCREEN,
            capacity: StreamCapacity {
                generation: GENERATION,
                children: 8,
                relayed_children: 2,
            },
        },
        StreamControl::Parent {
            track: TrackKind::SCREEN,
            parent: StreamParent {
                generation: GENERATION,
                parent: Some(peer(0x21)),
                depth: 3,
            },
        },
        StreamControl::Parent {
            track: TrackKind::SCREEN,
            parent: StreamParent {
                generation: GENERATION,
                parent: None,
                depth: 1,
            },
        },
        StreamControl::Child {
            track: TrackKind::SCREEN,
            child: StreamChild {
                generation: GENERATION,
                child: peer(0x31),
                action: ChildAction::PAUSE,
            },
        },
        StreamControl::Reparent {
            track: TrackKind::SCREEN,
            reparent: StreamReparent {
                generation: GENERATION,
                parent: peer(0x41),
                reason: ReparentReason::STALLED,
            },
        },
        StreamControl::CatchingUp {
            track: TrackKind::CAMERA,
            generation: GENERATION,
            encoding: 1,
        },
        StreamControl::Progress {
            track: TrackKind::SCREEN,
            progress: StreamProgress {
                generation: GENERATION,
                encoding: 0,
                sequence: 4_000,
            },
        },
        StreamControl::Serving {
            track: TrackKind::CAMERA,
            serving: StreamServing {
                generation: GENERATION,
                encoding: Some(1),
                reason: StreamServing::UPLOAD,
                ext: Default::default(),
            },
        },
        StreamControl::DrawRequest {
            track: TrackKind::SCREEN,
            generation: GENERATION,
        },
        StreamControl::DrawPermission {
            track: TrackKind::SCREEN,
            permission: DrawPermission {
                generation: GENERATION,
                state: DrawPermission::DECLINED,
                color: 0,
            },
        },
        StreamControl::DrawStroke {
            track: TrackKind::SCREEN,
            stroke: draw_stroke(DRAW_BATCH_MAX_POINTS),
        },
        StreamControl::DrawRelay {
            track: TrackKind::SCREEN,
            relay: DrawRelay {
                drawer: peer(0x51),
                color: 7,
                stroke: draw_stroke(DRAW_BATCH_MAX_POINTS),
                signature: Ed25519Signature::from_bytes([0x0c; 64]),
            },
        },
        StreamControl::ControlRequest {
            track: TrackKind::SCREEN,
            generation: GENERATION,
        },
        StreamControl::ControlPermission {
            track: TrackKind::SCREEN,
            permission: ControlPermission {
                generation: GENERATION,
                state: ControlPermission::GRANTED,
                allow_shortcuts: false,
                controller: Some(peer(0x61)),
                ext: grant_ext(),
            },
        },
        StreamControl::ControlInput {
            track: TrackKind::SCREEN,
            input: control_input(1),
        },
        StreamControl::ControlRelease {
            track: TrackKind::SCREEN,
            generation: GENERATION,
        },
    ]
}

/// One input batch of a move, a click, text and Enter.
fn control_input(sequence: u64) -> ControlInput {
    let text = |value: &str| BoundedString::new(value.to_owned()).unwrap();
    ControlInput {
        generation: GENERATION,
        sequence,
        events: BoundedVec::new(vec![
            ControlEvent {
                kind: ControlEvent::MOVE,
                modifiers: 0,
                x: 32_767,
                y: 32_767,
                code: 0,
                text: text(""),
            },
            ControlEvent {
                kind: ControlEvent::BUTTON_DOWN,
                modifiers: 0,
                x: 0,
                y: 0,
                code: 1,
                text: text(""),
            },
            ControlEvent {
                kind: ControlEvent::TEXT,
                modifiers: 0,
                x: 0,
                y: 0,
                code: 0,
                text: text("héllo 🖐"),
            },
            ControlEvent {
                kind: ControlEvent::KEY_DOWN,
                modifiers: 0,
                x: 0,
                y: 0,
                code: ControlKey::ENTER.0,
                text: text(""),
            },
        ])
        .unwrap(),
        ext: input_grant_ext(),
    }
}

/// A stroke batch of `points` maximal points.
fn draw_stroke(points: usize) -> DrawStroke {
    DrawStroke {
        generation: u64::MAX,
        stroke: u32::MAX,
        width: hub_core::limits::DRAW_MAX_WIDTH,
        end: false,
        points: BoundedVec::new(vec![
            DrawPoint {
                x: u16::MAX,
                y: u16::MAX,
            };
            points
        ])
        .unwrap(),
    }
}

#[test]
fn a_maximal_relayed_stroke_batch_stays_small() {
    let relay = StreamControl::DrawRelay {
        track: TrackKind::SCREEN,
        relay: DrawRelay {
            drawer: peer(0x51),
            color: 7,
            stroke: draw_stroke(DRAW_BATCH_MAX_POINTS),
            signature: Ed25519Signature::from_bytes([0x0c; 64]),
        },
    };
    let encoded = encode_canonical_body(&relay).unwrap();
    assert!(encoded.len() < 540, "{}", encoded.len());
    // What the sharer signs for it fits its exact bound.
    let StreamControl::DrawRelay { relay, .. } = relay else {
        unreachable!()
    };
    let origin = relay.origin(
        RoomId::from_bytes([0x41; 32]),
        RoomChannelId::from_bytes([0x42; 32]),
        DeviceId::from_bytes([0x43; 32]),
        TrackKind::SCREEN,
    );
    assert_eq!(
        encode_canonical_body(&origin).unwrap().len(),
        hub_core::limits::DRAW_RELAY_ORIGIN_BYTES
    );
    // One point more than a batch carries does not decode.
    let mut points = vec![DrawPoint { x: 1, y: 1 }; DRAW_BATCH_MAX_POINTS + 1];
    assert!(
        BoundedVec::<DrawPoint, DRAW_BATCH_MAX_POINTS>::new(std::mem::take(&mut points)).is_err()
    );
}

/// Remote control's four tags: checked-in golden bytes, and a batch that a
/// later event kind grows into without a wire change.
#[test]
fn remote_control_controls_keep_their_golden_bytes() {
    // Tag, track, generation 1.
    assert_eq!(
        encode_canonical_body(&StreamControl::ControlRequest {
            track: TrackKind::SCREEN,
            generation: 1,
        })
        .unwrap(),
        [20, 2, 1]
    );
    assert_eq!(
        encode_canonical_body(&StreamControl::ControlRelease {
            track: TrackKind::SCREEN,
            generation: 1,
        })
        .unwrap(),
        [23, 2, 1]
    );
    // Tag, track, generation, sequence, one move event: kind, modifiers,
    // x = 1 (zigzag 2), y = 2 (zigzag 4), button 0 and empty text.
    assert_eq!(
        encode_canonical_body(&StreamControl::ControlInput {
            track: TrackKind::SCREEN,
            input: ControlInput {
                generation: 1,
                sequence: 1,
                events: BoundedVec::new(vec![ControlEvent {
                    kind: ControlEvent::MOVE,
                    modifiers: 0,
                    x: 1,
                    y: 2,
                    code: 0,
                    text: BoundedString::new(String::new()).unwrap(),
                }])
                .unwrap(),
                ext: input_grant_ext(),
            },
        })
        .unwrap(),
        [
            22, 2, 1, 1, 1, 1, 0, 2, 4, 0, 0, 11, 2, 9, 152, 174, 216, 168, 193, 226, 132, 137, 17,
        ]
    );
    // A granted permission names its controller, and only a granted one may.
    // The trailing region's even field 2 is the grant id.
    let peer = peer(1);
    let mut golden = vec![21, 2, 1, ControlPermission::GRANTED, 0, 1];
    golden.extend_from_slice(peer.account_id.as_bytes());
    golden.extend_from_slice(peer.device_id.as_bytes());
    golden.extend_from_slice(&[11, 2, 9, 152, 174, 216, 168, 193, 226, 132, 137, 17]);
    assert_eq!(
        encode_canonical_body(&StreamControl::ControlPermission {
            track: TrackKind::SCREEN,
            permission: ControlPermission {
                generation: 1,
                state: ControlPermission::GRANTED,
                allow_shortcuts: false,
                controller: Some(peer),
                ext: grant_ext(),
            },
        })
        .unwrap(),
        golden
    );
    for state in [
        ControlPermission::AVAILABLE,
        ControlPermission::DECLINED,
        ControlPermission::REVOKED,
        ControlPermission::EXPIRED,
        ControlPermission::UNAVAILABLE,
    ] {
        let permission = ControlPermission {
            generation: 1,
            state,
            allow_shortcuts: false,
            controller: None,
            ext: ControlPermissionExtensions::default(),
        };
        permission.validate_shape().unwrap();
        assert_eq!(
            decode_canonical_body::<StreamControl>(
                &encode_canonical_body(&StreamControl::ControlPermission {
                    track: TrackKind::SCREEN,
                    permission: permission.clone(),
                })
                .unwrap()
            )
            .unwrap(),
            StreamControl::ControlPermission {
                track: TrackKind::SCREEN,
                permission,
            }
        );
    }
    assert!(ControlKey::ENTER.is_known());
    assert!(ControlKey::A.is_known() && ControlKey::Z.is_known());
    assert!(!ControlKey(hub_core::video_media::ControlKey::Z.0 + 1).is_known());
    // An event kind this build does not know decodes and is ignored later.
    let mut newer = control_input(1);
    newer.events = BoundedVec::new(vec![ControlEvent {
        kind: 0x40,
        modifiers: 0,
        x: 0,
        y: 0,
        code: 0,
        text: BoundedString::new(String::new()).unwrap(),
    }])
    .unwrap();
    let encoded = encode_canonical_body(&StreamControl::ControlInput {
        track: TrackKind::SCREEN,
        input: newer.clone(),
    })
    .unwrap();
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encoded).unwrap(),
        StreamControl::ControlInput {
            track: TrackKind::SCREEN,
            input: newer,
        }
    );
    // A control batch stays under its canonical bound.
    let maximal = ControlInput {
        generation: u64::MAX,
        sequence: u64::MAX,
        events: BoundedVec::new(
            (0..hub_core::limits::CONTROL_BATCH_MAX_EVENTS)
                .map(|_| ControlEvent {
                    kind: ControlEvent::MOVE,
                    modifiers: 0xff,
                    x: i32::MIN,
                    y: i32::MAX,
                    code: u16::MAX,
                    text: BoundedString::new(String::new()).unwrap(),
                })
                .collect(),
        )
        .unwrap(),
        ext: input_grant_ext(),
    };
    let encoded = encode_canonical_body(&StreamControl::ControlInput {
        track: TrackKind::SCREEN,
        input: maximal,
    })
    .unwrap();
    assert!(encoded.len() < hub_core::limits::CONTROL_BATCH_BYTES);
}

fn origin(payload: &[u8]) -> VideoFrameOrigin {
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
        // A deliberately distinct value: the Unix stamp is its own field.
        capture_unix_us: 1_790_000_000_123_456,
        flags: VideoFrameFlags::KEYFRAME,
        codec: AudioCodecProfile::VP8,
        payload_digest: video_payload_digest(payload),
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

#[test]
fn every_stream_control_round_trips_and_keeps_its_bound() {
    assert_eq!(STREAM_CONTROL_BYTES, 1_083);
    for control in controls() {
        let encoded = encode_canonical_body(&control).unwrap();
        assert!(encoded.len() <= STREAM_CONTROL_BYTES, "{control:?}");
        assert_eq!(
            decode_canonical_body::<StreamControl>(&encoded).unwrap(),
            control
        );
        // The DM call's control stream carries the same control.
        let message = MediaControlMessage::Stream(control.clone());
        assert_eq!(
            decode_canonical_body::<MediaControlMessage>(&encode_canonical_body(&message).unwrap())
                .unwrap(),
            message
        );
    }
    // A maximal stream info is the largest body: three maximal encodings and
    // a full extension region.
    let maximal_info = StreamInfo {
        generation: u64::MAX,
        sound: true,
        encodings: BoundedVec::new(vec![
            EncodingInfo {
                id: 0,
                codec: AudioCodecProfile::from_code(0xffff).unwrap(),
                width: 4_096,
                height: 4_096,
                fps: 60,
                bitrate_kbps: u16::MAX,
                temporal_layers: 3,
                ext: Default::default(),
            },
            EncodingInfo {
                id: 1,
                codec: AudioCodecProfile::from_code(0xffff).unwrap(),
                width: 4_096,
                height: 4_096,
                fps: 60,
                bitrate_kbps: u16::MAX,
                temporal_layers: 3,
                ext: Default::default(),
            },
            EncodingInfo {
                id: 2,
                codec: AudioCodecProfile::from_code(0xffff).unwrap(),
                width: 4_096,
                height: 4_096,
                fps: 60,
                bitrate_kbps: u16::MAX,
                temporal_layers: 3,
                ext: Default::default(),
            },
        ])
        .unwrap(),
        ext: Default::default(),
    };
    assert!(
        maximal_info.validate_shape().is_ok(),
        "{:?}",
        maximal_info.validate_shape()
    );
    let encoded = encode_canonical_body(&StreamControl::Info {
        track: TrackKind::SCREEN,
        info: maximal_info,
    })
    .unwrap();
    assert_eq!(encoded.len(), 56);
    assert!(encoded.len() <= STREAM_CONTROL_BYTES);
    assert_eq!(
        StreamControl::Info {
            track: TrackKind::SCREEN,
            info: info()
        }
        .generation(),
        Some(GENERATION)
    );
    assert_eq!(
        StreamControl::Unsubscribe {
            track: TrackKind::SCREEN
        }
        .generation(),
        None
    );
}

#[test]
fn stream_control_tags_and_codes_are_open() {
    // A tag this build does not know is unknown, never malformed. Tag 8 is
    // the retired key grant; 24 is the next tag after remote control.
    for tag in [0, 8, 24, 0x7f] {
        let mut encoded = encode_canonical_body(&StreamControl::Unsubscribe {
            track: TrackKind::SCREEN,
        })
        .unwrap();
        encoded[0] = tag;
        assert!(
            matches!(
                decode_canonical_body::<StreamControl>(&encoded),
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == u16::from(tag)
            ),
            "tag {tag}"
        );
    }
    // A track code this build does not know decodes, and 0 is no track.
    let future = TrackKind::from_code(0x40).unwrap();
    let control = StreamControl::Subscribe {
        track: future,
        request: StreamSubscribe {
            encoding: Some(2),
            max_temporal: 2,
            decoders: VideoDecoders::VP8,
            ext: StreamSubscribeExtensions {
                h264_level: Some(51),
                ..StreamSubscribeExtensions::default()
            },
            max_height: 720,
        },
    };
    let encoded = encode_canonical_body(&control).unwrap();
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encoded).unwrap(),
        control
    );
    for code in [0, 1, 2, 0xff] {
        let mut zero = encoded.clone();
        zero[1] = code;
        if code == 0 {
            assert!(decode_canonical_body::<StreamControl>(&zero).is_err());
        } else {
            assert!(decode_canonical_body::<StreamControl>(&zero).is_ok());
        }
        assert_eq!(
            TrackKind::from_code(code).is_ok(),
            code != 0,
            "track {code}"
        );
    }
    assert!(!future.is_known());
    assert!(TrackKind::CAMERA.is_known());
    assert!(TrackKind::SCREEN.is_known());
    // Refusal, child action and reparent codes are one byte after tag and
    // track. A code this build does not know decodes and is read as unknown.
    for code in [0, 5, 0xff] {
        let reason = StreamRefusal::from_code(code);
        let mut refused = encode_canonical_body(&StreamControl::Refused {
            track: TrackKind::SCREEN,
            reason,
        })
        .unwrap();
        refused[2] = code;
        assert_eq!(
            decode_canonical_body::<StreamControl>(&refused).unwrap(),
            StreamControl::Refused {
                track: TrackKind::SCREEN,
                reason,
            }
        );
        assert!(!reason.is_known());
        assert_eq!(reason.effective(), StreamRefusal::UNAVAILABLE);
        assert!(!ChildAction::from_code(code).is_known());
        assert!(!ReparentReason::from_code(code).is_known());
    }
    assert_eq!(
        [1, 2, 3, 4],
        [
            StreamRefusal::FULL.code(),
            StreamRefusal::NOT_LIVE.code(),
            StreamRefusal::UNSUPPORTED_CODEC.code(),
            StreamRefusal::UNAVAILABLE.code(),
        ]
    );
    for reason in [
        StreamRefusal::FULL,
        StreamRefusal::NOT_LIVE,
        StreamRefusal::UNSUPPORTED_CODEC,
        StreamRefusal::UNAVAILABLE,
    ] {
        assert!(reason.is_known());
        assert_eq!(reason.effective(), reason);
    }
    assert_eq!(
        [1, 2, 3, 4],
        [
            ChildAction::ADD.code(),
            ChildAction::REMOVE.code(),
            ChildAction::PAUSE.code(),
            ChildAction::RESUME.code(),
        ]
    );
    assert_eq!(
        [1, 2, 3, 4],
        [
            ReparentReason::PARENT_GONE.code(),
            ReparentReason::STALLED.code(),
            ReparentReason::REFUSED.code(),
            ReparentReason::FORGED.code(),
        ]
    );
    // Decoders: two known bits.
    let both = VideoDecoders::H264_ANNEXB | VideoDecoders::VP8;
    assert_eq!(both.bits(), 3);
    assert!(both.decodes(AudioCodecProfile::H264_ANNEXB));
    assert!(both.decodes(AudioCodecProfile::VP8));
    assert!(!both.decodes(AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS));
    assert!(!VideoDecoders::VP8.decodes(AudioCodecProfile::H264_ANNEXB));
}

#[test]
fn unknown_decoder_and_flag_bits_are_kept_and_mean_nothing() {
    // A newer viewer's decoder bit: the subscription decodes and keeps its
    // bytes.
    let newer = VideoDecoders::from_bits(0x80 | VideoDecoders::VP8.bits());
    let subscribe = StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: StreamSubscribe {
            encoding: Some(0),
            max_temporal: 1,
            decoders: newer,
            ext: StreamSubscribeExtensions {
                h264_level: Some(31),
                ..StreamSubscribeExtensions::default()
            },
            max_height: 360,
        },
    };
    let encoded = encode_canonical_body(&subscribe).unwrap();
    let decoded = decode_canonical_body::<StreamControl>(&encoded).unwrap();
    assert_eq!(decoded, subscribe);
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
    assert!(newer.decodes(AudioCodecProfile::VP8));
    assert!(!newer.decodes(AudioCodecProfile::H264_ANNEXB));
    assert!(!VideoDecoders::from_bits(0xfc).decodes(AudioCodecProfile::H264_ANNEXB));
    assert!(!VideoDecoders::from_bits(0xfc).decodes(AudioCodecProfile::VP8));
    // A newer sharer's flag bit is no keyframe.
    let flags = VideoFrameFlags::from_bits(2);
    assert_eq!(flags.bits(), 2);
    assert!(!flags.is_keyframe());
}

/// WF-14: decoder bits and serving reasons grow past one byte without a wire
/// change.
#[test]
fn decoder_bits_and_serving_reasons_grow_past_a_byte() {
    let decoders = VideoDecoders::from_bits(1 << 20);
    assert_eq!(decoders.bits(), 1 << 20);
    assert!(!decoders.decodes(AudioCodecProfile::H264_ANNEXB));
    let control = StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: StreamSubscribe {
            encoding: Some(0),
            max_temporal: 0,
            decoders,
            max_height: 0,
            ext: StreamSubscribeExtensions::default(),
        },
    };
    let encoded = encode_canonical_body(&control).unwrap();
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encoded).unwrap(),
        control
    );

    let serving = StreamControl::Serving {
        track: TrackKind::SCREEN,
        serving: StreamServing {
            generation: GENERATION,
            encoding: Some(0),
            reason: 300,
            ext: Default::default(),
        },
    };
    serving.validate_shape().unwrap();
    let encoded = encode_canonical_body(&serving).unwrap();
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encoded).unwrap(),
        serving
    );
}

#[test]
fn an_info_naming_an_unknown_codec_decodes_and_cannot_be_watched() {
    let codec = AudioCodecProfile::from_code(0x41).unwrap();
    assert!(!codec.is_known());
    let mut unknown = encoding(0);
    unknown.codec = codec;
    let control = StreamControl::Info {
        track: TrackKind::SCREEN,
        info: StreamInfo {
            encodings: BoundedVec::new(vec![unknown]).unwrap(),
            ..info()
        },
    };
    let encoded = encode_canonical_body(&control).unwrap();
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encoded).unwrap(),
        control
    );
    let message = MediaControlMessage::Stream(control);
    assert_eq!(
        decode_canonical_body::<MediaControlMessage>(&encode_canonical_body(&message).unwrap())
            .unwrap(),
        message
    );
    // No viewer of this build decodes it: the viewer cannot watch.
    let every = VideoDecoders::H264_ANNEXB | VideoDecoders::VP8;
    assert!(!every.decodes(codec));
    assert!(!VideoDecoders::from_bits(u32::MAX).decodes(codec));
}

#[test]
fn an_unknown_stream_control_is_unknown_in_every_carrier() {
    // The DM call's control message keeps its encoding: tag 2, then the
    // control.
    assert_eq!(
        encode_canonical_body(&MediaControlMessage::Stream(StreamControl::Unsubscribe {
            track: TrackKind::SCREEN,
        }))
        .unwrap(),
        [2, 2, 2]
    );
    let mut voice_link_prefix = encode_canonical_body(&hub_core::voice_link::VoiceLinkFrame {
        version: WireVersion::new(),
        kind: hub_core::voice_link::VoiceLinkFrameKind::Stream(StreamControl::Unsubscribe {
            track: TrackKind::SCREEN,
        }),
    })
    .unwrap();
    // Drop the unsubscribe's tag and track; its unit slot is zero bytes.
    assert_eq!(voice_link_prefix.pop(), Some(2));
    assert_eq!(voice_link_prefix.pop(), Some(2));
    // Tag 24 with no body, and with one this build cannot read.
    for body in [&[][..], &[0x2a, 0x07][..]] {
        let mut control = vec![24];
        control.extend_from_slice(body);
        let mut message = vec![2];
        message.extend_from_slice(&control);
        let mut frame = voice_link_prefix.clone();
        frame.extend_from_slice(&control);
        let unknown = |result: Result<(), CanonicalWireError>| {
            matches!(
                result,
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(24)))
            )
        };
        assert!(unknown(
            decode_canonical_body::<StreamControl>(&control).map(drop)
        ));
        assert!(unknown(
            decode_canonical_body::<MediaControlMessage>(&message).map(drop)
        ));
        assert!(unknown(
            decode_canonical_body::<hub_core::voice_link::VoiceLinkFrame>(&frame).map(drop)
        ));
    }
}

#[test]
fn a_media_control_message_of_an_unknown_kind_or_critical_field_is_unknown() {
    for message in [&[5][..], &[5, 0x2a, 0x07][..], &[0x7f][..]] {
        assert!(matches!(
            decode_canonical_body::<MediaControlMessage>(message),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == u16::from(message[0])
        ));
    }
    let mut critical = encode_canonical_body(&MediaControlMessage::Stream(StreamControl::Info {
        track: TrackKind::SCREEN,
        info: info(),
    }))
    .unwrap();
    critical.extend_from_slice(&[3, 5, 1, 0]);
    assert!(matches!(
        decode_canonical_body::<MediaControlMessage>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
    // A known kind cut short stays malformed.
    for truncated in [&[0][..], &[2][..], &[2, 3][..], &[2, 3, 1][..]] {
        assert!(matches!(
            decode_canonical_body::<MediaControlMessage>(truncated),
            Err(CanonicalWireError::Decode(_))
        ));
    }
}

#[test]
fn stream_controls_reject_what_does_not_fit_the_encoding() {
    let mut no_encodings = info();
    no_encodings.encodings = BoundedVec::new(Vec::new()).unwrap();
    let mut bad_codec = encoding(0);
    bad_codec.codec = AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS;
    let mut bad_bitrate = encoding(0);
    bad_bitrate.bitrate_kbps = 0;
    let invalid = [
        StreamControl::Ended {
            track: TrackKind::SCREEN,
            generation: 0,
        },
        StreamControl::Info {
            track: TrackKind::SCREEN,
            info: StreamInfo {
                encodings: BoundedVec::new(vec![bad_codec]).unwrap(),
                ..info()
            },
        },
        StreamControl::Info {
            track: TrackKind::SCREEN,
            info: StreamInfo {
                encodings: BoundedVec::new(vec![bad_bitrate]).unwrap(),
                ..info()
            },
        },
        StreamControl::Info {
            track: TrackKind::SCREEN,
            info: no_encodings,
        },
        StreamControl::Info {
            track: TrackKind::SCREEN,
            info: StreamInfo {
                encodings: BoundedVec::new(vec![encoding(0), encoding(0)]).unwrap(),
                ..info()
            },
        },
        StreamControl::Serving {
            track: TrackKind::CAMERA,
            serving: StreamServing {
                generation: GENERATION,
                encoding: None,
                reason: 0,
                ext: Default::default(),
            },
        },
        StreamControl::Child {
            track: TrackKind::SCREEN,
            child: StreamChild {
                generation: GENERATION,
                child: StreamPeer {
                    account_id: AccountId::from_bytes([0; 32]),
                    device_id: DeviceId::from_bytes([1; 32]),
                },
                action: ChildAction::ADD,
            },
        },
        StreamControl::DrawRequest {
            track: TrackKind::SCREEN,
            generation: 0,
        },
        StreamControl::DrawPermission {
            track: TrackKind::SCREEN,
            permission: DrawPermission {
                generation: GENERATION,
                state: 0,
                color: 0,
            },
        },
        StreamControl::DrawPermission {
            track: TrackKind::SCREEN,
            permission: DrawPermission {
                generation: GENERATION,
                state: DrawPermission::GRANTED,
                color: 8,
            },
        },
        StreamControl::DrawStroke {
            track: TrackKind::SCREEN,
            stroke: draw_stroke(0),
        },
        StreamControl::DrawStroke {
            track: TrackKind::SCREEN,
            stroke: DrawStroke {
                width: 0,
                ..draw_stroke(1)
            },
        },
        StreamControl::DrawStroke {
            track: TrackKind::SCREEN,
            stroke: DrawStroke {
                width: hub_core::limits::DRAW_MAX_WIDTH + 1,
                ..draw_stroke(1)
            },
        },
        StreamControl::DrawRelay {
            track: TrackKind::SCREEN,
            relay: DrawRelay {
                drawer: peer(0x51),
                color: 8,
                stroke: draw_stroke(1),
                signature: Ed25519Signature::from_bytes([0x0c; 64]),
            },
        },
        StreamControl::ControlRequest {
            track: TrackKind::SCREEN,
            generation: 0,
        },
        StreamControl::ControlRelease {
            track: TrackKind::SCREEN,
            generation: 0,
        },
        StreamControl::ControlPermission {
            track: TrackKind::SCREEN,
            permission: ControlPermission {
                generation: GENERATION,
                state: 0,
                allow_shortcuts: false,
                controller: None,
                ext: ControlPermissionExtensions::default(),
            },
        },
        StreamControl::ControlPermission {
            track: TrackKind::SCREEN,
            permission: ControlPermission {
                generation: GENERATION,
                state: ControlPermission::GRANTED,
                allow_shortcuts: false,
                controller: None,
                ext: ControlPermissionExtensions::default(),
            },
        },
        StreamControl::ControlInput {
            track: TrackKind::SCREEN,
            input: ControlInput {
                generation: GENERATION,
                sequence: 0,
                events: control_input(1).events,
                ext: input_grant_ext(),
            },
        },
        StreamControl::ControlInput {
            track: TrackKind::SCREEN,
            input: ControlInput {
                generation: GENERATION,
                sequence: 1,
                events: BoundedVec::new(vec![ControlEvent {
                    kind: ControlEvent::TEXT,
                    modifiers: 0,
                    x: 0,
                    y: 0,
                    code: 0,
                    text: BoundedString::new(String::new()).unwrap(),
                }])
                .unwrap(),
                ext: input_grant_ext(),
            },
        },
    ];
    for control in invalid {
        assert!(control.validate_shape().is_err(), "{control:?}");
        assert!(encode_canonical_body(&control).is_err(), "{control:?}");
    }
}

#[test]
fn a_signed_frame_round_trips_and_names_its_payload() {
    assert_eq!(
        VIDEO_FRAME_ORIGIN_BYTES,
        186 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        VIDEO_FRAME_ENVELOPE_BYTES,
        268 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        VIDEO_FRAME_PAYLOAD_MAX_BYTES + VIDEO_FRAME_ENVELOPE_BYTES,
        VIDEO_FRAME_MAX_BYTES
    );
    let payload = vec![0x5a; 1_000];
    let maximal = VideoFrameOrigin {
        generation: u64::MAX,
        sequence: u64::MAX,
        depends_on: u64::MAX,
        capture_timestamp_us: u64::MAX,
        capture_unix_us: u64::MAX,
        ..origin(&payload)
    };
    assert!(encode_canonical_body(&maximal).unwrap().len() <= VIDEO_FRAME_ORIGIN_BYTES);
    // The sharer signs the origin under its own domain.
    assert_eq!(
        SignatureDomain::VideoFrame.as_bytes(),
        b"hub.video-frame-signature.v1"
    );
    assert_eq!(
        SignatureDomain::VideoFrame.message_type(),
        MessageType::LiveAudio
    );
    signature_preimage(
        SignatureDomain::VideoFrame,
        &encode_canonical_body(&maximal).unwrap(),
    )
    .unwrap();

    let frame = SignedVideoFrame {
        origin: origin(&payload),
        signature: Ed25519Signature::from_bytes([0x61; 64]),
        payload: payload.clone(),
    };
    let plaintext = frame.encode().unwrap();
    assert_eq!(SignedVideoFrame::decode(&plaintext).unwrap(), frame);
    let parts = SignedVideoFrame::parse(&plaintext).unwrap();
    assert_eq!(parts.origin, frame.origin);
    assert_eq!(&plaintext[parts.payload_offset..], payload.as_slice());

    // A payload changed after signing no longer matches its digest.
    let mut changed = plaintext.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    assert!(matches!(
        SignedVideoFrame::decode(&changed),
        Err(VideoFrameError::PayloadDigest)
    ));
    // Cut short, or with a digest of another payload, it is refused.
    assert!(SignedVideoFrame::decode(&plaintext[..40]).is_err());
    let mismatched = SignedVideoFrame {
        payload: vec![0x5b; 1_000],
        ..frame.clone()
    };
    assert!(matches!(
        mismatched.encode(),
        Err(VideoFrameError::PayloadDigest)
    ));
    let empty = SignedVideoFrame {
        origin: origin(&[]),
        payload: Vec::new(),
        ..frame
    };
    assert!(matches!(
        empty.encode(),
        Err(VideoFrameError::PayloadSize(0))
    ));
    assert_ne!(
        video_payload_digest(&payload),
        VideoPayloadDigest::from_bytes(*blake3::hash(&payload).as_bytes()),
        "the digest is domain separated"
    );

    // An origin names a video codec, a share and a decode dependency.
    for invalid in [
        VideoFrameOrigin {
            codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            ..origin(&payload)
        },
        VideoFrameOrigin {
            generation: 0,
            ..origin(&payload)
        },
        VideoFrameOrigin {
            room_id: RoomId::from_bytes([0; 32]),
            ..origin(&payload)
        },
        VideoFrameOrigin {
            depends_on: 16,
            ..origin(&payload)
        },
        VideoFrameOrigin {
            flags: VideoFrameFlags::NONE,
            depends_on: 17,
            ..origin(&payload)
        },
    ] {
        assert!(encode_canonical_body(&invalid).is_err());
    }
}

#[test]
fn a_video_frame_header_round_trips_and_keeps_its_bounds() {
    assert_eq!(VIDEO_FRAME_HEADER_BYTES, 43);
    assert_eq!(STREAM_MAX_UNI_STREAMS, 128);
    let encoded = header().encode().unwrap();
    assert_eq!(&encoded[..4], b"HVF1");
    assert_eq!(VideoFrameHeader::decode(&encoded).unwrap(), header());

    let mut magic = encoded;
    magic[0] = b'X';
    assert!(matches!(
        VideoFrameHeader::decode(&magic),
        Err(VideoFrameError::Magic)
    ));
    let mut version = encoded;
    version[4] = 2;
    assert!(matches!(
        VideoFrameHeader::decode(&version),
        Err(VideoFrameError::Version(2))
    ));
    let mut audio = encoded;
    audio[6] = 1;
    assert!(VideoFrameHeader::decode(&audio).is_err());
    let mut no_track = encoded;
    no_track[9] = 0;
    assert!(matches!(
        VideoFrameHeader::decode(&no_track),
        Err(VideoFrameError::Header(VideoShapeError::ZeroTrack))
    ));
    // A flag bit this build does not know is kept and means nothing here.
    let mut flags = encoded;
    flags[8] = 0x80;
    let decoded = VideoFrameHeader::decode(&flags).unwrap();
    assert_eq!(decoded.flags.bits(), 0x80);
    assert!(!decoded.flags.is_keyframe());

    let invalid = [
        VideoFrameHeader {
            generation: 0,
            ..header()
        },
        VideoFrameHeader {
            key_epoch: 0,
            ..header()
        },
        VideoFrameHeader {
            ciphertext_len: 0,
            ..header()
        },
        VideoFrameHeader {
            ciphertext_len: u32::try_from(VIDEO_FRAME_MAX_BYTES + 1).unwrap(),
            ..header()
        },
    ];
    for header in invalid {
        assert!(header.encode().is_err(), "{header:?}");
    }
    let mut oversize = encoded;
    oversize[39..43].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        VideoFrameHeader::decode(&oversize),
        Err(VideoFrameError::CiphertextSize(_))
    ));

    // A header names the ciphertext it carries.
    let frame = EncryptedVideoFrame::new(header(), vec![0x33; 10]).unwrap();
    assert_eq!(frame.header.ciphertext_len, 10);
    assert!(EncryptedVideoFrame::new(header(), Vec::new()).is_err());

    // The header repeats what the sharer signed: codec, flags, track,
    // encoding, generation and capture time.
    let payload = [0x77; 8];
    let signed = VideoFrameOrigin {
        codec: AudioCodecProfile::H264_ANNEXB,
        capture_timestamp_us: header().capture_timestamp_us,
        encoding: 0,
        ..origin(&payload)
    };
    assert!(header().matches(&signed));
    for changed in [
        VideoFrameHeader {
            flags: VideoFrameFlags::NONE,
            ..header()
        },
        VideoFrameHeader {
            track: TrackKind::SCREEN.code(),
            ..header()
        },
        VideoFrameHeader {
            encoding: 1,
            ..header()
        },
    ] {
        assert!(!changed.matches(&signed), "{changed:?}");
    }
}

#[test]
fn an_unknown_codec_frame_is_forwarded_and_a_known_non_share_codec_is_refused() {
    let payload = [0x31; 32];
    let future = AudioCodecProfile::from_code(77).unwrap();
    assert!(!future.is_known());

    // A generation-1 relay reads, checks and forwards a later codec's frame:
    // its origin decodes under the lenient dependency rule, and its header
    // encodes and decodes unchanged.
    let future_origin = VideoFrameOrigin {
        codec: future,
        flags: VideoFrameFlags::NONE,
        depends_on: 17,
        ..origin(&payload)
    };
    future_origin.validate_shape().unwrap();
    let encoded = encode_canonical_body(&future_origin).unwrap();
    assert_eq!(
        decode_canonical_body::<VideoFrameOrigin>(&encoded).unwrap(),
        future_origin
    );
    let future_header = VideoFrameHeader {
        codec: future,
        flags: VideoFrameFlags::NONE,
        encoding: future_origin.encoding,
        ..header()
    };
    let encoded = future_header.encode().unwrap();
    assert_eq!(VideoFrameHeader::decode(&encoded).unwrap(), future_header);
    assert!(future_header.matches(&future_origin));

    // The lenient rule is the sound lane's: a non-keyframe may not name a
    // later frame.
    let invalid = VideoFrameOrigin {
        depends_on: 18,
        ..future_origin
    };
    assert!(encode_canonical_body(&invalid).is_err());

    // A codec this build knows and no share carries stays malformed.
    let voice_origin = VideoFrameOrigin {
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ..origin(&payload)
    };
    assert!(encode_canonical_body(&voice_origin).is_err());
    let voice_header = VideoFrameHeader {
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ..header()
    };
    assert!(voice_header.encode().is_err());
}

#[test]
fn a_sound_frame_rides_the_video_carrier() {
    // A share's sound is a frame of the stereo codec: its origin signs, its
    // header round-trips, and the stream's own info never names it.
    let payload = [0x55; 240];
    let sound = VideoFrameOrigin {
        codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
        flags: VideoFrameFlags::NONE,
        track: TrackKind::SCREEN,
        encoding: 0,
        depends_on: 16,
        ..origin(&payload)
    };
    let encoded = encode_canonical_body(&sound).unwrap();
    assert!(encoded.len() <= VIDEO_FRAME_ORIGIN_BYTES);
    assert_eq!(
        decode_canonical_body::<VideoFrameOrigin>(&encoded).unwrap(),
        sound
    );
    let header = VideoFrameHeader {
        codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
        flags: VideoFrameFlags::NONE,
        ..header()
    };
    assert_eq!(
        VideoFrameHeader::decode(&header.encode().unwrap()).unwrap(),
        header
    );
    assert!(AudioCodecProfile::OPUS_STEREO_48K_20MS.is_stream_audio());
    assert!(AudioCodecProfile::OPUS_STEREO_48K_20MS.is_share_media());
    assert!(!AudioCodecProfile::OPUS_STEREO_48K_20MS.is_video());
    assert!(!VideoDecoders::H264_ANNEXB.decodes(AudioCodecProfile::OPUS_STEREO_48K_20MS));
    assert!(
        StreamInfo {
            encodings: BoundedVec::new(vec![EncodingInfo {
                codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
                ..encoding(0)
            }])
            .unwrap(),
            ..info()
        }
        .validate_shape()
        .is_err()
    );
}

#[test]
fn a_call_video_session_is_its_own() {
    let call = AudioSessionId::from_bytes([0x71; 16]);
    let video = derive_call_video_session_id(call);
    assert_ne!(video, call);
    assert_eq!(video, derive_call_video_session_id(call));
    assert_ne!(
        video,
        derive_call_video_session_id(AudioSessionId::from_bytes([0x72; 16]))
    );
}

#[test]
fn an_encrypted_datagram_round_trips_with_a_fifteen_byte_header() {
    let datagram = EncryptedMediaDatagram {
        key_epoch: 7,
        sequence: 0x0102_0304_0506_0708,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ciphertext: vec![0x83; 40],
    };
    let encoded = encode_encrypted_media_datagram(&datagram).unwrap();

    assert_eq!(ENCRYPTED_MEDIA_FRAME_HEADER_BYTES, 15);
    assert_eq!(encoded.len(), 15 + 40);
    assert_eq!(encoded[0], ENCRYPTED_MEDIA_FRAME_FORMAT);
    assert_eq!(&encoded[1..3], &datagram.codec.code().to_le_bytes());
    assert_eq!(&encoded[3..7], &7u32.to_le_bytes());
    assert_eq!(&encoded[7..15], &0x0102_0304_0506_0708u64.to_le_bytes());
    assert_eq!(&encoded[15..], &[0x83; 40]);
    assert_eq!(decode_encrypted_media_datagram(&encoded).unwrap(), datagram);
}

#[test]
fn a_newer_peers_datagram_is_unknown_and_a_broken_one_malformed() {
    let datagram = EncryptedMediaDatagram {
        key_epoch: 1,
        sequence: 1,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ciphertext: vec![0x83; 40],
    };
    let encoded = encode_encrypted_media_datagram(&datagram).unwrap();
    let mut codec = encoded.clone();
    codec[1..3].copy_from_slice(&0x4141_u16.to_le_bytes());
    let mut format = encoded.clone();
    format[0] = 2;
    // Another format is told apart however short it is.
    let unknown = [
        (codec, EncryptedMediaDatagramError::UnknownCodec(0x4141)),
        (format, EncryptedMediaDatagramError::Format(2)),
        (vec![2], EncryptedMediaDatagramError::Format(2)),
    ];
    for (bytes, error) in unknown {
        assert_eq!(decode_encrypted_media_datagram(&bytes), Err(error.clone()));
        assert!(error.is_unknown(), "{error:?}");
    }
    let mut share = encoded.clone();
    share[1..3].copy_from_slice(&AudioCodecProfile::VP8.code().to_le_bytes());
    let mut zero_epoch = encoded.clone();
    zero_epoch[3..7].copy_from_slice(&0_u32.to_le_bytes());
    let malformed = [
        (share, EncryptedMediaDatagramError::InvalidCodec),
        (Vec::new(), EncryptedMediaDatagramError::Truncated),
        (
            encoded[..14].to_vec(),
            EncryptedMediaDatagramError::Truncated,
        ),
        (
            encoded[..15].to_vec(),
            EncryptedMediaDatagramError::CiphertextSize(0),
        ),
        (zero_epoch, EncryptedMediaDatagramError::ZeroKeyEpoch),
    ];
    for (bytes, error) in malformed {
        assert_eq!(decode_encrypted_media_datagram(&bytes), Err(error.clone()));
        assert!(!error.is_unknown(), "{error:?}");
    }
}

#[test]
fn an_audio_datagram_never_carries_a_screen_share_codec() {
    let datagram = EncryptedMediaDatagram {
        key_epoch: 1,
        sequence: 1,
        codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
        ciphertext: vec![0x83; 40],
    };
    let mut encoded = encode_encrypted_media_datagram(&datagram).unwrap();
    for codec in [
        AudioCodecProfile::H264_ANNEXB,
        AudioCodecProfile::VP8,
        AudioCodecProfile::OPUS_STEREO_48K_20MS,
    ] {
        let video = EncryptedMediaDatagram {
            codec,
            ..datagram.clone()
        };
        assert_eq!(
            video.validate(),
            Err(EncryptedMediaDatagramError::InvalidCodec)
        );
        // The codec's two bytes follow the format byte.
        encoded[1..3].copy_from_slice(&codec.code().to_le_bytes());
        assert_eq!(
            decode_encrypted_media_datagram(&encoded),
            Err(EncryptedMediaDatagramError::InvalidCodec)
        );
    }
}

#[test]
fn a_stream_info_keeps_an_ignorable_field_and_refuses_a_critical_one() {
    let control = StreamControl::Info {
        track: TrackKind::SCREEN,
        info: info(),
    };
    let mut encoded = encode_canonical_body(&control).unwrap();
    // An even field this build does not know, then another.
    encoded.extend_from_slice(&[6, 4, 1, 9, 6, 1, 7]);
    let decoded = decode_canonical_body::<StreamControl>(&encoded).unwrap();
    assert_eq!(encode_canonical_body(&decoded).unwrap(), encoded);
    // A critical (odd) field this build does not know is refused as unknown.
    let mut critical = encode_canonical_body(&control).unwrap();
    critical.extend_from_slice(&[3, 5, 1, 0]);
    assert!(matches!(
        decode_canonical_body::<StreamControl>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
}

#[test]
fn a_frame_of_an_unknown_track_decodes_and_its_header_matches() {
    let future = TrackKind::from_code(0x40).unwrap();
    let payload = [0x31; 16];
    let origin = VideoFrameOrigin {
        track: future,
        ..origin(&payload)
    };
    let encoded = encode_canonical_body(&origin).unwrap();
    assert_eq!(
        decode_canonical_body::<VideoFrameOrigin>(&encoded).unwrap(),
        origin
    );
    let header = VideoFrameHeader {
        track: future.code(),
        encoding: origin.encoding,
        codec: origin.codec,
        flags: origin.flags,
        generation: origin.generation,
        key_epoch: 1,
        sequence: origin.sequence,
        capture_timestamp_us: origin.capture_timestamp_us,
        ciphertext_len: 1,
    };
    assert!(header.matches(&origin));
    assert_eq!(
        VideoFrameHeader::decode(&header.encode().unwrap()).unwrap(),
        header
    );
}

#[test]
fn a_track_code_this_build_does_not_know_decodes_and_is_ignored() {
    let future = TrackKind::from_code(0x40).unwrap();
    for control in [
        StreamControl::Unsubscribe { track: future },
        StreamControl::Info {
            track: future,
            info: info(),
        },
        StreamControl::Subscribe {
            track: future,
            request: StreamSubscribe {
                encoding: Some(0),
                max_temporal: 0,
                decoders: VideoDecoders::H264_ANNEXB,
                ext: StreamSubscribeExtensions {
                    h264_level: Some(31),
                    ..StreamSubscribeExtensions::default()
                },
                max_height: 360,
            },
        },
    ] {
        let encoded = encode_canonical_body(&control).unwrap();
        let decoded = decode_canonical_body::<StreamControl>(&encoded).unwrap();
        assert_eq!(decoded, control);
        assert_eq!(decoded.track(), Some(future));
    }
}

#[test]
fn the_camera_info_rides_the_dm_and_voice_link_carriers() {
    let message = MediaControlMessage::Stream(StreamControl::Info {
        track: TrackKind::CAMERA,
        info: camera_info(),
    });
    let encoded = encode_canonical_body(&message).unwrap();
    assert_eq!(
        decode_canonical_body::<MediaControlMessage>(&encoded).unwrap(),
        message
    );
    let screen = MediaControlMessage::Stream(StreamControl::Info {
        track: TrackKind::SCREEN,
        info: info(),
    });
    let decoded =
        decode_canonical_body::<MediaControlMessage>(&encode_canonical_body(&screen).unwrap())
            .unwrap();
    assert_eq!(decoded, screen);
    let frame = hub_core::voice_link::VoiceLinkFrame {
        version: WireVersion::new(),
        kind: hub_core::voice_link::VoiceLinkFrameKind::Stream(StreamControl::Info {
            track: TrackKind::CAMERA,
            info: camera_info(),
        }),
    };
    let encoded = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        decode_canonical_body::<hub_core::voice_link::VoiceLinkFrame>(&encoded).unwrap(),
        frame
    );
}

/// MD-08: the stream bodies that gained an extension region keep an unknown
/// even field and refuse an unknown odd one, and the subscribe's per-codec
/// limit is the typed, even field 2.
#[test]
fn a_stream_info_with_full_regions_reaches_the_exact_control_bound() {
    // A maximal EncodingInfo: its 15-byte core (every integer at its widest
    // varint), then a region of 254 entry bytes framed by a two-byte length
    // = 256.
    let mut core = postcard::to_allocvec(&EncodingInfo {
        id: 0,
        codec: AudioCodecProfile::from_code(0xffff).unwrap(),
        width: u16::MAX,
        height: u16::MAX,
        fps: 255,
        bitrate_kbps: u16::MAX,
        temporal_layers: 255,
        ext: Default::default(),
    })
    .unwrap();
    assert_eq!(core.pop(), Some(0), "the empty region is one zero byte");
    assert_eq!(core.len(), 15);
    let mut one = core;
    one.extend(region(60_000, 249));
    assert_eq!(one.len(), 271);
    let maximal: EncodingInfo = postcard::from_bytes(&one).unwrap();
    assert_eq!(postcard::to_allocvec(&maximal).unwrap().len(), 271);
    let encodings = BoundedVec::new(vec![
        EncodingInfo {
            id: 0,
            ..maximal.clone()
        },
        EncodingInfo {
            id: 1,
            ..maximal.clone()
        },
        EncodingInfo { id: 2, ..maximal },
    ])
    .unwrap();
    let mut info_bytes = postcard::to_allocvec(&StreamInfo {
        generation: u64::MAX,
        sound: true,
        encodings,
        ext: Default::default(),
    })
    .unwrap();
    assert_eq!(
        info_bytes.pop(),
        Some(0),
        "the empty region is one zero byte"
    );
    info_bytes.extend(region(60_000, 249));
    assert_eq!(info_bytes.len(), 10 + 1 + 1 + 3 * 271 + 256);
    let maximal_info: StreamInfo = postcard::from_bytes(&info_bytes).unwrap();
    assert_eq!(
        postcard::to_allocvec(&maximal_info.ext).unwrap().len(),
        hub_core::limits::SMALL_EXTENSION_BYTES
    );
    let encoded = hub_core::codec::encode_canonical_body(&StreamControl::Info {
        track: TrackKind::SCREEN,
        info: maximal_info,
    })
    .unwrap();
    assert_eq!(encoded.len(), STREAM_CONTROL_BYTES);
    assert_eq!(STREAM_CONTROL_BYTES, 1_083);
}

#[test]
fn a_reader_accepts_product_values_past_its_own_limits() {
    // Size, frame rate, temporal layers, a viewer's max_temporal and a
    // node's children and depth are the author's limits. Any value that fits
    // the field decodes; the reader clamps or ignores it.
    let over = EncodingInfo {
        id: 0,
        codec: AudioCodecProfile::H264_ANNEXB,
        width: u16::MAX,
        height: u16::MAX,
        fps: 255,
        bitrate_kbps: 1,
        temporal_layers: 255,
        ext: Default::default(),
    };
    let info = StreamInfo {
        generation: GENERATION,
        sound: false,
        encodings: BoundedVec::new(vec![over]).unwrap(),
        ext: Default::default(),
    };
    let control = StreamControl::Info {
        track: TrackKind::CAMERA,
        info,
    };
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encode_canonical_body(&control).unwrap()).unwrap(),
        control
    );

    let subscribe = StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: StreamSubscribe {
            encoding: Some(1),
            max_temporal: u8::MAX,
            decoders: VideoDecoders::H264_ANNEXB,
            max_height: u16::MAX,
            ext: StreamSubscribeExtensions::default(),
        },
    };
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encode_canonical_body(&subscribe).unwrap())
            .unwrap(),
        subscribe
    );

    let capacity = StreamControl::Capacity {
        track: TrackKind::SCREEN,
        capacity: StreamCapacity {
            generation: GENERATION,
            children: u8::MAX,
            relayed_children: u8::MAX,
        },
    };
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encode_canonical_body(&capacity).unwrap()).unwrap(),
        capacity
    );

    let parent = StreamControl::Parent {
        track: TrackKind::SCREEN,
        parent: StreamParent {
            generation: GENERATION,
            parent: Some(peer(4)),
            depth: u8::MAX,
        },
    };
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encode_canonical_body(&parent).unwrap()).unwrap(),
        parent
    );
}

#[test]
fn the_new_stream_regions_are_even_and_per_codec_limits_are_typed() {
    let subscribe = StreamControl::Subscribe {
        track: TrackKind::CAMERA,
        request: StreamSubscribe {
            encoding: Some(0),
            max_temporal: 1,
            decoders: VideoDecoders::H264_ANNEXB,
            max_height: 720,
            ext: StreamSubscribeExtensions {
                h264_level: Some(42),
                ..StreamSubscribeExtensions::default()
            },
        },
    };
    let bytes = hub_core::codec::encode_canonical_body(&subscribe).unwrap();
    // Region: three bytes, field 2, a one-byte value.
    assert_eq!(&bytes[bytes.len() - 4..], &[3, 2, 1, 42]);
    let decoded = decode_canonical_body::<StreamControl>(&bytes).unwrap();
    assert_eq!(decoded, subscribe);
    let StreamControl::Subscribe { request, .. } = &decoded else {
        unreachable!()
    };
    assert_eq!(request.ext.h264_level, Some(42));
    // A later codec takes field 4: even, kept and re-encoded verbatim. The
    // region's fields sort together, so rebuild it with 2 and 4.
    let mut ignorable = bytes.clone();
    ignorable.truncate(ignorable.len() - 4);
    ignorable.extend_from_slice(&[6, 2, 1, 42, 4, 1, 9]);
    let read = decode_canonical_body::<StreamControl>(&ignorable).unwrap();
    let StreamControl::Subscribe { request, .. } = &read else {
        unreachable!()
    };
    assert_eq!(
        request.ext.unknown.iter().collect::<Vec<_>>(),
        [(4, [9_u8].as_slice())]
    );
    assert_eq!(request.ext.h264_level, Some(42));
    assert_eq!(
        hub_core::codec::encode_canonical_body(&read).unwrap(),
        ignorable
    );
    // A critical (odd) field this build does not know is unknown.
    let mut critical = bytes;
    critical.truncate(critical.len() - 4);
    critical.extend_from_slice(&[6, 2, 1, 42, 5, 1, 0]);
    assert!(matches!(
        decode_canonical_body::<StreamControl>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));

    // Report and serving carry their region as the last body of the control.
    for control in [
        StreamControl::Report {
            track: TrackKind::CAMERA,
            report: report(),
        },
        StreamControl::Serving {
            track: TrackKind::SCREEN,
            serving: StreamServing {
                generation: GENERATION,
                encoding: Some(0),
                reason: StreamServing::UPLOAD,
                ext: Default::default(),
            },
        },
    ] {
        let bytes = hub_core::codec::encode_canonical_body(&control).unwrap();
        let mut ignorable = bytes.clone();
        ignorable.extend_from_slice(&[3, 4, 1, 9]);
        let read = decode_canonical_body::<StreamControl>(&ignorable).unwrap();
        assert_eq!(
            hub_core::codec::encode_canonical_body(&read).unwrap(),
            ignorable
        );
        let mut critical = bytes;
        critical.extend_from_slice(&[3, 5, 1, 0]);
        assert!(matches!(
            decode_canonical_body::<StreamControl>(&critical),
            Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
        ));
    }
}

/// MD-08: an encoding's region is nested, so its critical field makes the
/// whole info unknown, and an even one rides through the control untouched.
#[test]
fn an_encoding_region_is_nested_even_and_critical_alike() {
    // Decode just the encoding to plant an unknown field, then carry it.
    // Postcard writes the empty region as one zero byte; replace it.
    let mut plain = postcard::to_allocvec(&encoding(0)).unwrap();
    assert_eq!(plain.pop(), Some(0));
    let mut ignorable = plain.clone();
    ignorable.extend_from_slice(&[3, 4, 1, 9]);
    let read: EncodingInfo = postcard::from_bytes(&ignorable).unwrap();
    assert_eq!(
        read.ext.unknown.iter().collect::<Vec<_>>(),
        [(4, [9_u8].as_slice())]
    );
    let control = StreamControl::Info {
        track: TrackKind::SCREEN,
        info: StreamInfo {
            encodings: BoundedVec::new(vec![read]).unwrap(),
            ..info()
        },
    };
    let encoded = hub_core::codec::encode_canonical_body(&control).unwrap();
    let decoded = decode_canonical_body::<StreamControl>(&encoded).unwrap();
    assert_eq!(decoded, control);
    let StreamControl::Info {
        info: stream_info, ..
    } = &decoded
    else {
        unreachable!()
    };
    assert_eq!(
        stream_info.encodings.as_slice()[0]
            .ext
            .unknown
            .iter()
            .collect::<Vec<_>>(),
        [(4, [9_u8].as_slice())]
    );
    // A critical field in a nested region makes the containing control
    // unknown alike.
    let mut critical = plain;
    critical.extend_from_slice(&[3, 5, 1, 0]);
    let nested: EncodingInfo = postcard::from_bytes(&critical).unwrap();
    let nested = StreamControl::Info {
        track: TrackKind::SCREEN,
        info: StreamInfo {
            encodings: BoundedVec::new(vec![nested]).unwrap(),
            ..info()
        },
    };
    assert!(matches!(
        nested.validate_nested_regions(),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
    assert!(matches!(
        hub_core::codec::encode_canonical_body(&nested),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
}

/// A draining decoder queue may decode more frames than one interval
/// received, and late frames may exceed them too; both round-trip.
#[test]
fn a_report_of_more_late_or_decoded_frames_round_trips() {
    let report = StreamReport {
        received_frames: 10,
        late_frames: 12,
        decoded_frames: 15,
        ..report()
    };
    assert_eq!(report.validate_shape(), Ok(()));
    let control = StreamControl::Report {
        track: TrackKind::SCREEN,
        report,
    };
    let encoded = encode_canonical_body(&control).unwrap();
    assert_eq!(
        decode_canonical_body::<StreamControl>(&encoded).unwrap(),
        control
    );
}

/// MD-08: delay and frozen time are carried in the report and do not change
/// its shape rules; a maximal report still fits the control bound.
#[test]
fn a_report_carries_delay_and_freeze_inside_the_control_bound() {
    let maximal = StreamReport {
        received_frames: u16::MAX,
        late_frames: u16::MAX,
        decoded_frames: u16::MAX,
        received_bytes: u32::MAX,
        delay_ms: u16::MAX,
        frozen_ms: u16::MAX,
        ..report()
    };
    let control = StreamControl::Report {
        track: TrackKind::SCREEN,
        report: maximal,
    };
    let encoded = hub_core::codec::encode_canonical_body(&control).unwrap();
    assert!(encoded.len() <= STREAM_CONTROL_BYTES);
    let decoded = decode_canonical_body::<StreamControl>(&encoded).unwrap();
    assert_eq!(decoded, control);
    let StreamControl::Report { report, .. } = decoded else {
        unreachable!()
    };
    assert_eq!(report.delay_ms, u16::MAX);
    assert_eq!(report.frozen_ms, u16::MAX);
    // Shape stays about the interval; the frame counts may exceed what one
    // interval received.
    assert!(
        StreamReport {
            interval_ms: 0,
            ..report.clone()
        }
        .validate_shape()
        .is_err()
    );
    assert!(
        StreamReport {
            delay_ms: u16::MAX,
            frozen_ms: u16::MAX,
            ..report
        }
        .validate_shape()
        .is_ok()
    );
}
