use hub_core::room_session::RoomSessionProtocol;
use hub_core::{
    ALPN_ACCOUNT_RECOVERY, ALPN_DEVICE_CATALOG, ALPN_DEVICE_SYNC, ALPN_LIVE_AUDIO,
    ALPN_MANIFEST_REFRESH, ALPN_PEER_GOVERNANCE, ALPN_ROOM_BOOTSTRAP, ALPN_ROOM_LIVE,
    ALPN_ROOM_SIBLING_BOOTSTRAP, ALPN_ROOM_SYNC, ALPN_ROOM_TERMINAL_GOVERNANCE,
    ALPN_ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE, ALPN_SPACE_BLOB_PREFLIGHT, MVP_ALPNS,
    limits::{
        ABSOLUTE_FRAME_BODY_BYTES, ARTIFACT_AUTHORITY_PAGE_BODY_BYTES, AUDIO_SESSION_BODY_BYTES,
        DEVICE_CATALOG_BODY_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES, FRIEND_REQUEST_BODY_BYTES,
        HEADER_BYTES, MANIFEST_REFRESH_BODY_BYTES, PACKET_BODY_BYTES, PEER_GOVERNANCE_BODY_BYTES,
        RECEIPT_CARRIER_BODY_BYTES, ROOM_BOOTSTRAP_BODY_BYTES, ROOM_CONTROL_BODY_BYTES,
        ROOM_LIVE_BODY_BYTES, ROOM_SESSION_HELLO_BYTES, ROOM_SYNC_BODY_BYTES,
        SPACE_BLOB_PREFLIGHT_HELLO_BYTES, max_body_bytes,
    },
    message::MessageType,
    wire::WireVersion,
};

#[test]
fn message_registry_is_exact_and_closed() {
    let registered = [
        (MessageType::RootGovernance, 0x0001),
        (MessageType::DeviceOperation, 0x0002),
        (MessageType::DeviceRoute, 0x0003),
        (MessageType::DeviceManifest, 0x0004),
        (MessageType::HubCard, 0x0005),
        (MessageType::FriendRequest, 0x0006),
        (MessageType::FriendDecision, 0x0007),
        (MessageType::Packet, 0x0008),
        (MessageType::Receipt, 0x0009),
        (MessageType::DeviceSync, 0x000a),
        (MessageType::Pairing, 0x000b),
        (MessageType::MailboxCommand, 0x000c),
        (MessageType::DeviceCatalog, 0x000d),
        (MessageType::PeerGovernance, 0x000e),
        (MessageType::ManifestRefresh, 0x000f),
        (MessageType::Room, 0x0010),
        (MessageType::RoomSession, 0x0011),
        (MessageType::RoomLive, 0x0012),
        (MessageType::RoomSync, 0x0013),
        (MessageType::RoomBootstrap, 0x0014),
        (MessageType::Content, 0x0015),
        (MessageType::ByteStream, 0x0016),
        (MessageType::LiveAudio, 0x0017),
        (MessageType::MailboxResolverGovernance, 0x0018),
        (MessageType::ManifestAuthority, 0x0019),
        (MessageType::AccountRecovery, 0x001a),
        (MessageType::RoomSiblingSession, 0x001b),
        (MessageType::RoomSiblingBootstrap, 0x001c),
        (MessageType::RoomTerminalGovernance, 0x001d),
        (MessageType::SpaceBlobPreflight, 0x001e),
        (MessageType::RoomJoin, 0x001f),
        (MessageType::ArtifactAuthority, 0x0020),
        (MessageType::RoomScoped, 0x0021),
    ];
    for (message_type, code) in registered {
        assert_eq!(message_type.code(), code);
        assert_eq!(MessageType::from_code(code), Some(message_type));
    }
    for code in [0, 0x0022, u16::MAX] {
        assert_eq!(MessageType::from_code(code), None);
    }
}

#[test]
fn wire_version_accepts_only_one() {
    assert_eq!(WireVersion::new().code(), 1);
    assert_eq!(postcard::to_allocvec(&WireVersion::new()).unwrap(), [1]);
    assert_eq!(
        postcard::from_bytes::<WireVersion>(&[1]).unwrap(),
        WireVersion::new()
    );
    for encoded in [[0], [2], [3]] {
        assert!(postcard::from_bytes::<WireVersion>(&encoded).is_err());
    }
}

#[test]
fn limits_and_alpns_are_exact() {
    assert_eq!(HEADER_BYTES, 16);
    assert_eq!(ABSOLUTE_FRAME_BODY_BYTES, 1_048_576);
    assert_eq!(FRIEND_REQUEST_BODY_BYTES, 524_288);
    assert_eq!(PACKET_BODY_BYTES, 1_048_576);
    assert_eq!(RECEIPT_CARRIER_BODY_BYTES, 131_072);
    assert_eq!(DEVICE_SYNC_CONTROL_BODY_BYTES, 262_144);
    assert_eq!(DEVICE_CATALOG_BODY_BYTES, 262_144);
    assert_eq!(PEER_GOVERNANCE_BODY_BYTES, 262_144);
    assert_eq!(MANIFEST_REFRESH_BODY_BYTES, 262_144);
    assert_eq!(ROOM_CONTROL_BODY_BYTES, 262_144);
    assert_eq!(ARTIFACT_AUTHORITY_PAGE_BODY_BYTES, 262_000);
    assert_eq!(max_body_bytes(MessageType::Receipt), 131_072);
    assert_eq!(
        max_body_bytes(MessageType::ArtifactAuthority),
        ARTIFACT_AUTHORITY_PAGE_BODY_BYTES
    );
    assert_eq!(max_body_bytes(MessageType::Room), ROOM_CONTROL_BODY_BYTES);
    assert_eq!(
        max_body_bytes(MessageType::RoomSession),
        ROOM_SESSION_HELLO_BYTES
    );
    assert_eq!(max_body_bytes(MessageType::RoomLive), ROOM_LIVE_BODY_BYTES);
    assert_eq!(max_body_bytes(MessageType::RoomSync), ROOM_SYNC_BODY_BYTES);
    assert_eq!(
        max_body_bytes(MessageType::SpaceBlobPreflight),
        SPACE_BLOB_PREFLIGHT_HELLO_BYTES
    );
    assert_eq!(
        max_body_bytes(MessageType::RoomTerminalGovernance),
        hub_core::limits::ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE_RECEIPT_BYTES
    );
    assert_eq!(
        max_body_bytes(MessageType::RoomBootstrap),
        ROOM_BOOTSTRAP_BODY_BYTES
    );
    assert_eq!(
        max_body_bytes(MessageType::LiveAudio),
        AUDIO_SESSION_BODY_BYTES
    );

    assert_eq!(ALPN_DEVICE_SYNC, b"/hub/device-sync/1");
    assert_eq!(ALPN_DEVICE_CATALOG, b"/hub/device-catalog/1");
    assert_eq!(ALPN_PEER_GOVERNANCE, b"/hub/peer-governance/1");
    assert_eq!(ALPN_MANIFEST_REFRESH, b"/hub/manifest-refresh/1");
    assert_eq!(ALPN_ROOM_LIVE, b"/hub/room-live/1");
    assert_eq!(ALPN_ROOM_SYNC, b"/hub/room-sync/1");
    assert_eq!(ALPN_ROOM_BOOTSTRAP, b"/hub/room-bootstrap/1");
    assert_eq!(
        ALPN_ROOM_TERMINAL_GOVERNANCE,
        b"/hub/room-terminal-governance/1"
    );
    assert_eq!(
        RoomSessionProtocol::from_code(4).unwrap(),
        RoomSessionProtocol::TERMINAL_GOVERNANCE
    );
    assert_eq!(
        RoomSessionProtocol::TERMINAL_GOVERNANCE.alpn(),
        ALPN_ROOM_TERMINAL_GOVERNANCE
    );
    assert_eq!(
        ALPN_ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE,
        b"/hub/room-terminal-governance-acceptance/1"
    );
    assert_eq!(
        RoomSessionProtocol::from_code(5).unwrap(),
        RoomSessionProtocol::TERMINAL_GOVERNANCE_ACCEPTANCE
    );
    assert_eq!(
        RoomSessionProtocol::TERMINAL_GOVERNANCE_ACCEPTANCE.alpn(),
        ALPN_ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE
    );
    assert_eq!(
        ALPN_ROOM_SIBLING_BOOTSTRAP,
        b"/hub/room-sibling-bootstrap/1"
    );
    assert_eq!(ALPN_LIVE_AUDIO, b"/hub/live-audio/1");
    assert_eq!(ALPN_ACCOUNT_RECOVERY, b"/hub/account-recovery/1");
    assert_eq!(ALPN_SPACE_BLOB_PREFLIGHT, b"/hub/space-blob-preflight/1");
    assert_eq!(MVP_ALPNS.len(), 8);
    assert!(!MVP_ALPNS.contains(&ALPN_ROOM_SIBLING_BOOTSTRAP));
    assert!(!MVP_ALPNS.contains(&ALPN_SPACE_BLOB_PREFLIGHT));
}
