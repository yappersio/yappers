//! T13 (`docs/design/screen-share.md`): the screen share's control frames,
//! its signed frame origin and the `HVF1` header of one video frame stream.

#[path = "support/region_growth.rs"]
mod region_growth;
use region_growth::encode_canonical_body;

use hub_core::{
    audio_media::{
        ENCRYPTED_MEDIA_FRAME_FORMAT, ENCRYPTED_MEDIA_FRAME_HEADER_BYTES, EncryptedMediaDatagram,
        EncryptedMediaDatagramError, MediaControlMessage, MediaKeyGrantAad, MediaKeyGrantUnsigned,
        SignedMediaKeyGrant, decode_encrypted_media_datagram, encode_encrypted_media_datagram,
    },
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    ids::{AccountId, AudioSessionId, DeviceId, EncryptionKeyId, RoomChannelId, RoomId},
    limits::{
        MEDIA_KEY_GRANT_LIFETIME_MS, STREAM_CONTROL_BYTES, STREAM_MAX_UNI_STREAMS,
        VIDEO_FRAME_ENVELOPE_BYTES, VIDEO_FRAME_HEADER_BYTES, VIDEO_FRAME_MAX_BYTES,
        VIDEO_FRAME_ORIGIN_BYTES, VIDEO_FRAME_PAYLOAD_MAX_BYTES,
    },
    message::MessageType,
    video_media::*,
    wire::{
        AudioCodecProfile, ContentKeyCiphertext, Ed25519Signature, HpkeEncapsulation,
        VideoPayloadDigest, WireVersion,
    },
};

const GENERATION: u64 = 0x0102_0304_0506_0708;

fn peer(seed: u8) -> StreamPeer {
    StreamPeer {
        account_id: AccountId::from_bytes([seed; 32]),
        device_id: DeviceId::from_bytes([seed.wrapping_add(1); 32]),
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
                sender_device_generation: u32::MAX,
                receiver_account_id: AccountId::from_bytes([0x06; 32]),
                receiver_device_id: DeviceId::from_bytes([0x07; 32]),
                receiver_device_generation: u32::MAX,
                receiver_encryption_key_id: EncryptionKeyId::from_bytes([0x08; 32]),
                key_epoch: u32::MAX,
                grant_sequence: u64::MAX,
                issued_at_ms: 1 << 63,
                expires_at_ms: (1 << 63) + MEDIA_KEY_GRANT_LIFETIME_MS,
            },
            hpke_enc: HpkeEncapsulation::from_bytes([0x09; 32]),
            wrapped_key: ContentKeyCiphertext::from_bytes([0x0a; 48]),
        },
        device_signature: Ed25519Signature::from_bytes([0x0b; 64]),
    }
}

fn info() -> StreamInfo {
    StreamInfo {
        generation: GENERATION,
        codec: AudioCodecProfile::H264_ANNEXB,
        width: 1_920,
        height: 1_080,
        fps: 30,
        audio: false,
        ext: StreamInfoExtensions::default(),
    }
}

/// A DM call's camera: the source in the stream info's extension region.
fn camera_info() -> StreamInfo {
    let mut info = StreamInfo {
        width: 640,
        height: 360,
        fps: 15,
        ..info()
    };
    info.set_source(StreamSource::CAMERA);
    info
}

fn report() -> StreamReport {
    StreamReport {
        generation: GENERATION,
        interval_ms: 1_000,
        received_frames: 30,
        skipped_frames: 2,
        late_frames: 1,
        decoder_queue: 1,
        received_bytes: 300_000,
    }
}

/// One control of every kind.
fn controls() -> Vec<StreamControl> {
    vec![
        StreamControl::Watch(StreamWatch {
            video: false,
            decoders: VideoDecoders::VP8,
        }),
        StreamControl::Stop,
        StreamControl::Info(info()),
        StreamControl::Info(camera_info()),
        StreamControl::Refused(StreamRefusal::UNSUPPORTED_CODEC),
        StreamControl::Ended {
            generation: GENERATION,
        },
        StreamControl::KeyframeRequest {
            generation: GENERATION,
        },
        StreamControl::Report(report()),
        StreamControl::KeyGrant(grant()),
        StreamControl::Capacity(StreamCapacity {
            generation: GENERATION,
            children: 8,
            relayed_children: 2,
        }),
        StreamControl::Parent(StreamParent {
            generation: GENERATION,
            parent: Some(peer(0x21)),
            depth: 3,
        }),
        StreamControl::Parent(StreamParent {
            generation: GENERATION,
            parent: None,
            depth: 1,
        }),
        StreamControl::Child(StreamChild {
            generation: GENERATION,
            child: peer(0x31),
            action: ChildAction::PAUSE,
        }),
        StreamControl::Reparent(StreamReparent {
            generation: GENERATION,
            parent: peer(0x41),
            reason: ReparentReason::STALLED,
        }),
        StreamControl::CatchingUp {
            generation: GENERATION,
        },
        StreamControl::Progress(StreamProgress {
            generation: GENERATION,
            sequence: 4_000,
        }),
    ]
}

fn origin(payload: &[u8]) -> VideoFrameOrigin {
    VideoFrameOrigin {
        ext: Default::default(),
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([0x41; 32]),
        channel_id: RoomChannelId::from_bytes([0x42; 32]),
        sharer_device_id: DeviceId::from_bytes([0x43; 32]),
        generation: GENERATION,
        sequence: 17,
        capture_timestamp_us: 1_790_000_000_000_000,
        flags: VideoFrameFlags::KEYFRAME,
        codec: AudioCodecProfile::VP8,
        payload_digest: video_payload_digest(payload),
    }
}

fn header() -> VideoFrameHeader {
    VideoFrameHeader {
        codec: AudioCodecProfile::H264_ANNEXB,
        flags: VideoFrameFlags::KEYFRAME,
        generation: GENERATION,
        key_epoch: 3,
        sequence: 99,
        capture_timestamp_us: 1_790_000_000_000_000,
        ciphertext_len: 4_096,
    }
}

#[test]
fn every_stream_control_round_trips_and_keeps_its_bound() {
    assert_eq!(
        STREAM_CONTROL_BYTES,
        434 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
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
    let key_grant = encode_canonical_body(&StreamControl::KeyGrant(grant())).unwrap();
    assert_eq!(
        key_grant.len(),
        STREAM_CONTROL_BYTES - hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(StreamControl::Info(info()).generation(), Some(GENERATION));
    assert_eq!(StreamControl::Stop.generation(), None);
}

#[test]
fn stream_control_tags_are_open_and_codes_closed() {
    // A tag this build does not know is unknown, never malformed.
    for tag in [0, 15, 0x7f] {
        let mut encoded = encode_canonical_body(&StreamControl::Stop).unwrap();
        encoded[0] = tag;
        assert!(
            matches!(
                decode_canonical_body::<StreamControl>(&encoded),
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == u16::from(tag)
            ),
            "tag {tag}"
        );
    }
    // Refusal, child action and reparent codes are one byte after their tag.
    for code in [0, 5, 0xff] {
        let mut refused =
            encode_canonical_body(&StreamControl::Refused(StreamRefusal::FULL)).unwrap();
        refused[1] = code;
        assert!(decode_canonical_body::<StreamControl>(&refused).is_err());
        assert!(StreamRefusal::from_code(code).is_err());
        assert!(ChildAction::from_code(code).is_err());
        assert!(ReparentReason::from_code(code).is_err());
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
    // A newer viewer's decoder bit: the watch decodes and keeps its bytes.
    let newer = VideoDecoders::from_bits(0x80 | VideoDecoders::VP8.bits());
    let watch = StreamControl::Watch(StreamWatch {
        video: true,
        decoders: newer,
    });
    let encoded = encode_canonical_body(&watch).unwrap();
    let decoded = decode_canonical_body::<StreamControl>(&encoded).unwrap();
    assert_eq!(decoded, watch);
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

#[test]
fn an_info_naming_an_unknown_codec_decodes_and_cannot_be_watched() {
    let codec = AudioCodecProfile::from_code(0x41).unwrap();
    assert!(!codec.is_known());
    let control = StreamControl::Info(StreamInfo { codec, ..info() });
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
    assert!(!VideoDecoders::from_bits(u8::MAX).decodes(codec));
}

#[test]
fn an_unknown_stream_control_is_unknown_in_every_carrier() {
    // The DM call's control message keeps its encoding: tag 2, then the
    // control.
    assert_eq!(
        encode_canonical_body(&MediaControlMessage::Stream(StreamControl::Stop)).unwrap(),
        [2, 2]
    );
    let mut voice_link_prefix = encode_canonical_body(&hub_core::voice_link::VoiceLinkFrame {
        version: WireVersion::new(),
        kind: hub_core::voice_link::VoiceLinkFrameKind::Stream(StreamControl::Stop),
    })
    .unwrap();
    // Drop the stop's tag; its unit slot is zero bytes.
    assert_eq!(voice_link_prefix.pop(), Some(2));
    // Tag 15 with no body, and with one this build cannot read.
    for body in [&[][..], &[0x2a, 0x07][..]] {
        let mut control = vec![15];
        control.extend_from_slice(body);
        let mut message = vec![2];
        message.extend_from_slice(&control);
        let mut frame = voice_link_prefix.clone();
        frame.extend_from_slice(&control);
        let unknown = |result: Result<(), CanonicalWireError>| {
            matches!(
                result,
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(15)))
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
    for message in [&[3][..], &[3, 0x2a, 0x07][..], &[0x7f][..]] {
        assert!(matches!(
            decode_canonical_body::<MediaControlMessage>(message),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(code))) if code == u16::from(message[0])
        ));
    }
    let mut critical =
        encode_canonical_body(&MediaControlMessage::Stream(StreamControl::Info(info()))).unwrap();
    critical.extend_from_slice(&[3, 5, 1, 0]);
    assert!(matches!(
        decode_canonical_body::<MediaControlMessage>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(5)))
    ));
    // A known kind cut short stays malformed.
    for truncated in [&[0][..], &[2][..], &[2, 1][..]] {
        assert!(matches!(
            decode_canonical_body::<MediaControlMessage>(truncated),
            Err(CanonicalWireError::Decode(_))
        ));
    }
}

#[test]
fn stream_controls_reject_what_is_out_of_bounds() {
    let invalid = [
        StreamControl::Ended { generation: 0 },
        StreamControl::Info(StreamInfo {
            codec: AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            ..info()
        }),
        StreamControl::Info(StreamInfo { width: 0, ..info() }),
        StreamControl::Info(StreamInfo {
            height: 5_000,
            ..info()
        }),
        StreamControl::Info(StreamInfo { fps: 61, ..info() }),
        StreamControl::Report(StreamReport {
            late_frames: 31,
            ..report()
        }),
        StreamControl::Capacity(StreamCapacity {
            generation: GENERATION,
            children: 9,
            relayed_children: 0,
        }),
        StreamControl::Capacity(StreamCapacity {
            generation: GENERATION,
            children: 2,
            relayed_children: 3,
        }),
        StreamControl::Parent(StreamParent {
            generation: GENERATION,
            parent: None,
            depth: 2,
        }),
        StreamControl::Parent(StreamParent {
            generation: GENERATION,
            parent: Some(peer(0x21)),
            depth: 5,
        }),
        StreamControl::Child(StreamChild {
            generation: GENERATION,
            child: StreamPeer {
                account_id: AccountId::from_bytes([0; 32]),
                device_id: DeviceId::from_bytes([1; 32]),
            },
            action: ChildAction::ADD,
        }),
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
        163 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        VIDEO_FRAME_ENVELOPE_BYTES,
        245 + hub_core::limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(
        VIDEO_FRAME_PAYLOAD_MAX_BYTES + VIDEO_FRAME_ENVELOPE_BYTES,
        VIDEO_FRAME_MAX_BYTES
    );
    let payload = vec![0x5a; 1_000];
    let maximal = VideoFrameOrigin {
        generation: u64::MAX,
        sequence: u64::MAX,
        capture_timestamp_us: u64::MAX,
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

    // An origin names a video codec and a share.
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
    ] {
        assert!(encode_canonical_body(&invalid).is_err());
    }
}

#[test]
fn a_video_frame_header_round_trips_and_keeps_its_bounds() {
    assert_eq!(VIDEO_FRAME_HEADER_BYTES, 41);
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
    oversize[37..41].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        VideoFrameHeader::decode(&oversize),
        Err(VideoFrameError::CiphertextSize(_))
    ));

    // A header names the ciphertext it carries.
    let frame = EncryptedVideoFrame::new(header(), vec![0x33; 10]).unwrap();
    assert_eq!(frame.header.ciphertext_len, 10);
    assert!(EncryptedVideoFrame::new(header(), Vec::new()).is_err());

    // The header repeats what the sharer signed.
    let payload = [0x77; 8];
    let signed = VideoFrameOrigin {
        codec: AudioCodecProfile::H264_ANNEXB,
        capture_timestamp_us: header().capture_timestamp_us,
        ..origin(&payload)
    };
    assert!(header().matches(&signed));
    assert!(
        !VideoFrameHeader {
            flags: VideoFrameFlags::NONE,
            ..header()
        }
        .matches(&signed)
    );
}

#[test]
fn a_sound_frame_rides_the_video_carrier() {
    // A share's sound is a frame of the stereo codec: its origin signs, its
    // header round-trips, and the stream's own info never names it.
    let payload = [0x55; 240];
    let sound = VideoFrameOrigin {
        codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
        flags: VideoFrameFlags::NONE,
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
            codec: AudioCodecProfile::OPUS_STEREO_48K_20MS,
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

/// The stream info as v1's first builds wrote it: no extension region.
#[derive(serde::Serialize)]
struct RegionlessInfo {
    tag: u8,
    generation: u64,
    codec: AudioCodecProfile,
    width: u16,
    height: u16,
    fps: u8,
    audio: bool,
}

/// A build that knows the region but none of its fields.
#[derive(Debug, serde::Deserialize)]
struct OlderReaderInfo {
    tag: u8,
    generation: u64,
    codec: AudioCodecProfile,
    width: u16,
    height: u16,
    fps: u8,
    audio: bool,
    ext: hub_core::codec::OpaqueExtensions,
}

#[test]
fn a_stream_info_without_its_region_decodes_as_a_screen() {
    let regionless = postcard::to_allocvec(&RegionlessInfo {
        tag: 3,
        generation: GENERATION,
        codec: AudioCodecProfile::H264_ANNEXB,
        width: 1_920,
        height: 1_080,
        fps: 30,
        audio: false,
    })
    .unwrap();
    // A screen's info encodes exactly as before the region existed.
    assert_eq!(
        encode_canonical_body(&StreamControl::Info(info())).unwrap(),
        regionless
    );
    let StreamControl::Info(decoded) = decode_canonical_body::<StreamControl>(&regionless).unwrap()
    else {
        panic!("not an info");
    };
    assert_eq!(decoded, info());
    assert_eq!(decoded.source(), StreamSource::SCREEN);
}

#[test]
fn a_reader_without_the_source_field_ignores_it() {
    let encoded = encode_canonical_body(&StreamControl::Info(camera_info())).unwrap();
    let older: OlderReaderInfo = postcard::from_bytes(&encoded).unwrap();
    assert_eq!(
        (
            older.tag,
            older.generation,
            older.codec,
            older.width,
            older.height,
            older.fps,
            older.audio
        ),
        (
            3,
            GENERATION,
            AudioCodecProfile::H264_ANNEXB,
            640,
            360,
            15,
            false
        )
    );
    let unknown: Vec<_> = older.ext.unknown.iter().collect();
    assert_eq!(unknown, vec![(2, &[StreamSource::CAMERA.code()][..])]);
    assert_eq!(
        older.ext.unknown.critical(),
        None,
        "the source is ignorable"
    );
    // And this build reads the camera back.
    let StreamControl::Info(decoded) = decode_canonical_body::<StreamControl>(&encoded).unwrap()
    else {
        panic!("not an info");
    };
    assert_eq!(decoded.source(), StreamSource::CAMERA);
}

#[test]
fn a_later_ignorable_info_field_round_trips_and_an_unknown_source_is_a_screen() {
    // Field 2 holding a source code this build does not know, then field 4.
    let mut encoded = encode_canonical_body(&StreamControl::Info(info())).unwrap();
    encoded.extend_from_slice(&[6, 2, 1, 9, 4, 1, 7]);
    let control = decode_canonical_body::<StreamControl>(&encoded).unwrap();
    let StreamControl::Info(decoded) = &control else {
        panic!("not an info");
    };
    assert_eq!(decoded.source(), StreamSource::SCREEN);
    assert_eq!(encode_canonical_body(&control).unwrap(), encoded);
    // A critical (odd) field this build does not know is refused as unknown.
    let mut critical = encode_canonical_body(&StreamControl::Info(info())).unwrap();
    critical.extend_from_slice(&[3, 5, 1, 0]);
    assert!(decode_canonical_body::<StreamControl>(&critical).is_err());
}

#[test]
fn the_camera_info_rides_the_dm_and_voice_link_carriers() {
    let message = MediaControlMessage::Stream(StreamControl::Info(camera_info()));
    let encoded = encode_canonical_body(&message).unwrap();
    assert_eq!(
        decode_canonical_body::<MediaControlMessage>(&encoded).unwrap(),
        message
    );
    let regionless = MediaControlMessage::Stream(StreamControl::Info(info()));
    let decoded =
        decode_canonical_body::<MediaControlMessage>(&encode_canonical_body(&regionless).unwrap())
            .unwrap();
    assert_eq!(decoded, regionless);
    let frame = hub_core::voice_link::VoiceLinkFrame {
        version: WireVersion::new(),
        kind: hub_core::voice_link::VoiceLinkFrameKind::Stream(StreamControl::Info(camera_info())),
    };
    let encoded = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        decode_canonical_body::<hub_core::voice_link::VoiceLinkFrame>(&encoded).unwrap(),
        frame
    );
    let screen = hub_core::voice_link::VoiceLinkFrame {
        version: WireVersion::new(),
        kind: hub_core::voice_link::VoiceLinkFrameKind::Stream(StreamControl::Info(info())),
    };
    let encoded = encode_canonical_body(&screen).unwrap();
    assert_eq!(
        decode_canonical_body::<hub_core::voice_link::VoiceLinkFrame>(&encoded).unwrap(),
        screen
    );
}
