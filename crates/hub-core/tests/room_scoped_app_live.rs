//! Yapps realtime in group and Space text channels: the four session frames
//! of a live session (`AppLive`, `AppLiveQuery`, `AppLivePeers`,
//! `AppLiveData`), their pinned bytes, bounds and shape checks.

use hub_core::{
    app_realtime::{AppRealtimeFrame, AppRealtimeFrameUnsigned},
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    limits::{
        ROOM_SCOPED_SESSION_APP_LIVE_DATA_FRAME_BYTES, ROOM_SCOPED_SESSION_APP_LIVE_FRAME_BYTES,
        ROOM_SCOPED_SESSION_APP_LIVE_PEERS, ROOM_SCOPED_SESSION_APP_LIVE_PEERS_FRAME_BYTES,
        ROOM_SCOPED_SESSION_APP_LIVE_QUERY_FRAME_BYTES,
    },
    room_scoped_session::{RoomScopedAppLivePeers, RoomScopedFrame, RoomScopedFrameKind},
    voice_state::VoiceJoinId,
    webxdc_realtime::WEBXDC_REALTIME_MAX_BYTES,
    wire::{Ed25519Signature, WireVersion},
};

fn frame(kind: RoomScopedFrameKind) -> RoomScopedFrame {
    RoomScopedFrame {
        version: WireVersion::new(),
        kind,
    }
}

fn channel() -> RoomChannelId {
    RoomChannelId::from_bytes([2; 32])
}

fn account(byte: u8) -> AccountId {
    AccountId::from_bytes([byte; 32])
}

fn live_kind(on: bool) -> RoomScopedFrameKind {
    RoomScopedFrameKind::AppLive {
        channel: channel(),
        instance: [3; 16],
        live_id: [4; 16],
        on,
    }
}

fn query_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AppLiveQuery {
        channel: channel(),
        instance: [3; 16],
    }
}

fn peers_kind(accounts: Vec<AccountId>) -> RoomScopedFrameKind {
    RoomScopedFrameKind::AppLivePeers {
        channel: channel(),
        instance: [3; 16],
        accounts: RoomScopedAppLivePeers::new(accounts).unwrap(),
    }
}

fn app_frame(payload: Vec<u8>) -> AppRealtimeFrame {
    AppRealtimeFrame {
        version: WireVersion::new(),
        unsigned: AppRealtimeFrameUnsigned {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            channel_id: channel(),
            join_id: VoiceJoinId::from_bytes([4; 16]),
            sender_account_id: account(5),
            sender_device_id: DeviceId::from_bytes([6; 32]),
            sender_device_generation: 1,
            instance: [3; 16],
            sequence: 7,
            payload: BoundedBytes::new(payload).unwrap(),
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([8; 64]),
    }
}

fn data_kind() -> RoomScopedFrameKind {
    RoomScopedFrameKind::AppLiveData(app_frame(b"seek 12.5".to_vec()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The tag and BLAKE3 digest of each frame's canonical bytes.
#[rustfmt::skip]
const GOLDEN: &[(&str, u8, usize, &str)] = &[
    ("app_live_on", 72, 67, "3de8472b73b8559c0562275554dec3eea55c132651b3cc175aca65d83320c21e"),
    ("app_live_off", 72, 67, "78e535b2e2365a29c0a6c25b2e695ab7dfd989914717f00e72aade247fdf087a"),
    ("app_live_query", 73, 50, "db0916397a8605adbacd37d752ed3fdd6a4242c0232893280720552a2b25ab4f"),
    ("app_live_peers", 74, 115, "4668037a90b28e9983b4061388d380e9f439fa266a0e4daffea2dae456970b0f"),
    ("app_live_data", 75, 241, "ac9c0ceb706fb42f823eeb9efb888f9349a0bd967ad8f5018112238e8c74a62a"),
];

#[test]
fn app_live_frames_keep_their_pinned_bytes_and_round_trip() {
    let kinds = [
        ("app_live_on", live_kind(true)),
        ("app_live_off", live_kind(false)),
        ("app_live_query", query_kind()),
        ("app_live_peers", peers_kind(vec![account(9), account(10)])),
        ("app_live_data", data_kind()),
    ];
    let mut seen = Vec::new();
    for (name, kind) in kinds {
        let framed = frame(kind);
        let bytes = encode_canonical_body(&framed).unwrap();
        assert_eq!(
            decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
            framed,
            "{name}"
        );
        seen.push((
            name,
            bytes[1],
            bytes.len(),
            blake3::hash(&bytes).to_hex().to_string(),
        ));
    }
    let golden: Vec<(&str, u8, usize, String)> = GOLDEN
        .iter()
        .map(|(name, tag, len, digest)| (*name, *tag, *len, (*digest).to_owned()))
        .collect();
    assert_eq!(seen, golden);

    // Independently of the codec: version, tag, channel, instance, live id,
    // the flag.
    let expected = format!(
        "0148{}{}{}01",
        "02".repeat(32),
        "03".repeat(16),
        "04".repeat(16)
    );
    assert_eq!(
        hex(&encode_canonical_body(&frame(live_kind(true))).unwrap()),
        expected
    );
}

#[test]
fn app_live_frames_meet_their_exact_bounds() {
    let full: Vec<AccountId> = (1..=ROOM_SCOPED_SESSION_APP_LIVE_PEERS)
        .map(|byte| account(u8::try_from(byte).unwrap()))
        .collect();
    for (kind, bound) in [
        (live_kind(true), ROOM_SCOPED_SESSION_APP_LIVE_FRAME_BYTES),
        (query_kind(), ROOM_SCOPED_SESSION_APP_LIVE_QUERY_FRAME_BYTES),
        (
            peers_kind(full.clone()),
            ROOM_SCOPED_SESSION_APP_LIVE_PEERS_FRAME_BYTES,
        ),
    ] {
        assert_eq!(encode_canonical_body(&frame(kind)).unwrap().len(), bound);
    }
    let mut over = full;
    over.push(account(200));
    assert!(RoomScopedAppLivePeers::new(over).is_err());

    // The largest app frame fits one session frame, within its bound.
    let largest = frame(RoomScopedFrameKind::AppLiveData(app_frame(vec![
        0xab;
        WEBXDC_REALTIME_MAX_BYTES
    ])));
    let bytes = encode_canonical_body(&largest).unwrap();
    assert!(bytes.len() <= ROOM_SCOPED_SESSION_APP_LIVE_DATA_FRAME_BYTES);
    assert!(
        BoundedBytes::<WEBXDC_REALTIME_MAX_BYTES>::new(vec![0; WEBXDC_REALTIME_MAX_BYTES + 1])
            .is_err()
    );
}

#[test]
fn an_app_live_data_frame_is_one_signed_app_frame() {
    let inner = app_frame(b"play 0".to_vec());
    let framed = frame(RoomScopedFrameKind::AppLiveData(inner.clone()));
    let bytes = encode_canonical_body(&framed).unwrap();
    // The session frame is its version, the tag, then the app frame's own
    // canonical bytes, unchanged: what the sender's device signed is what a
    // forwarder passes on.
    let app_bytes = encode_canonical_body(&inner).unwrap();
    assert_eq!(bytes[1], 75);
    assert_eq!(&bytes[2..], app_bytes.as_slice());
    let RoomScopedFrameKind::AppLiveData(decoded) =
        decode_canonical_body::<RoomScopedFrame>(&bytes)
            .unwrap()
            .kind
    else {
        panic!("an AppLiveData frame decodes as one");
    };
    assert_eq!(decoded, inner);
    assert_eq!(decoded.unsigned.join_id, VoiceJoinId::from_bytes([4; 16]));
}

#[test]
fn app_live_frames_refuse_zero_identifiers_and_unordered_peers() {
    let zero_channel = RoomScopedFrameKind::AppLive {
        channel: RoomChannelId::from_bytes([0; 32]),
        instance: [3; 16],
        live_id: [4; 16],
        on: true,
    };
    let zero_instance = RoomScopedFrameKind::AppLiveQuery {
        channel: channel(),
        instance: [0; 16],
    };
    let zero_live = RoomScopedFrameKind::AppLive {
        channel: channel(),
        instance: [3; 16],
        live_id: [0; 16],
        on: false,
    };
    let unordered = RoomScopedFrameKind::AppLivePeers {
        channel: channel(),
        instance: [3; 16],
        accounts: RoomScopedAppLivePeers::new(vec![account(10), account(9)]).unwrap(),
    };
    let mut unsigned_data = app_frame(b"x".to_vec());
    unsigned_data.device_signature = Ed25519Signature::from_bytes([0; 64]);
    let mut zero_sequence = app_frame(b"x".to_vec());
    zero_sequence.unsigned.sequence = 0;
    for kind in [
        zero_channel,
        zero_instance,
        zero_live,
        unordered,
        RoomScopedFrameKind::AppLiveData(unsigned_data),
        RoomScopedFrameKind::AppLiveData(zero_sequence),
    ] {
        assert!(kind.validate_shape().is_err(), "{kind:?}");
        assert!(encode_canonical_body(&frame(kind)).is_err());
    }
}
