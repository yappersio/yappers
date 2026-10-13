use hub_core::{
    ALPN_ACCOUNT_BACKUP, ALPN_ACCOUNT_RECOVERY_PAGED, ALPN_BYTE_STREAM, ALPN_DEVICE_CATALOG,
    ALPN_DEVICE_SYNC, ALPN_DM_HISTORY, ALPN_FRIEND_PACKET, ALPN_FRIEND_RECOVERY,
    ALPN_FRIEND_REQUEST, ALPN_LIVE_AUDIO, ALPN_MAILBOX, ALPN_MANIFEST_REFRESH, ALPN_PAIRING,
    ALPN_PEER_GOVERNANCE, ALPN_PROFILE_PHOTO, ALPN_RESTORE_RENDEZVOUS, ALPN_ROOM_SCOPED_PREVIEW,
    ALPN_ROOM_SCOPED_SESSION, ALPN_VOICE_LINK, MVP_ALPNS, RESERVED_ALPNS,
    limits::{
        ABSOLUTE_FRAME_BODY_BYTES, ARTIFACT_AUTHORITY_PAGE_BODY_BYTES, AUDIO_SESSION_BODY_BYTES,
        DEVICE_CATALOG_BODY_BYTES, DEVICE_SYNC_CONTROL_BODY_BYTES, FRIEND_REQUEST_BODY_BYTES,
        HEADER_BYTES, MANIFEST_REFRESH_BODY_BYTES, PACKET_BODY_BYTES, PEER_GOVERNANCE_BODY_BYTES,
        RECEIPT_CARRIER_BODY_BYTES, ROOM_CONTROL_BODY_BYTES, ROOM_SYNC_BODY_BYTES, max_body_bytes,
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
        (MessageType::RoomSync, 0x0013),
        (MessageType::Content, 0x0015),
        (MessageType::ByteStream, 0x0016),
        (MessageType::LiveAudio, 0x0017),
        (MessageType::MailboxResolverGovernance, 0x0018),
        (MessageType::ManifestAuthority, 0x0019),
        (MessageType::AccountRecovery, 0x001a),
        (MessageType::RoomJoin, 0x001f),
        (MessageType::ArtifactAuthority, 0x0020),
        (MessageType::RoomScoped, 0x0021),
        (MessageType::DmHistoryHello, 0x0022),
        (MessageType::DmHistoryWant, 0x0023),
        (MessageType::DmHistoryPage, 0x0024),
        (MessageType::ProfilePhotoRequest, 0x0025),
        (MessageType::ProfilePhotoResponse, 0x0026),
        (MessageType::DmTyping, 0x0027),
        (MessageType::BackupBuddyRequest, 0x0028),
        (MessageType::BackupBuddyResponse, 0x0029),
        (MessageType::BackupFileChunk, 0x002a),
    ];
    for (message_type, code) in registered {
        assert_eq!(message_type.code(), code);
        assert_eq!(MessageType::from_code(code), Some(message_type));
    }
    for code in [0, 0x002b, u16::MAX] {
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
    assert_eq!(max_body_bytes(MessageType::RoomSync), ROOM_SYNC_BODY_BYTES);
    assert_eq!(
        max_body_bytes(MessageType::LiveAudio),
        AUDIO_SESSION_BODY_BYTES
    );

    assert_eq!(ALPN_DEVICE_SYNC, b"/hub/device-sync/1");
    assert_eq!(ALPN_DEVICE_CATALOG, b"/hub/device-catalog/1");
    assert_eq!(ALPN_PEER_GOVERNANCE, b"/hub/peer-governance/1");
    assert_eq!(ALPN_MANIFEST_REFRESH, b"/hub/manifest-refresh/1");
    assert_eq!(ALPN_LIVE_AUDIO, b"/hub/live-audio/1");
    assert_eq!(MVP_ALPNS.len(), 8);
}

/// The retired protocols' ALPNs are reserved: no current protocol takes one, and none is
/// registered twice.
#[test]
fn reserved_alpns_are_never_reused() {
    assert_eq!(RESERVED_ALPNS[0], b"/hub/account-recovery/1");
    let current = [
        ALPN_FRIEND_REQUEST,
        ALPN_FRIEND_PACKET,
        ALPN_DEVICE_SYNC,
        ALPN_PAIRING,
        ALPN_MAILBOX,
        ALPN_ACCOUNT_RECOVERY_PAGED,
        ALPN_FRIEND_RECOVERY,
        ALPN_RESTORE_RENDEZVOUS,
        ALPN_DEVICE_CATALOG,
        ALPN_PEER_GOVERNANCE,
        ALPN_MANIFEST_REFRESH,
        ALPN_BYTE_STREAM,
        ALPN_LIVE_AUDIO,
        ALPN_ROOM_SCOPED_SESSION,
        ALPN_ROOM_SCOPED_PREVIEW,
        ALPN_VOICE_LINK,
        ALPN_DM_HISTORY,
        ALPN_PROFILE_PHOTO,
        ALPN_ACCOUNT_BACKUP,
    ];
    let mut all = std::collections::BTreeSet::new();
    for alpn in current.into_iter().chain(RESERVED_ALPNS) {
        assert!(
            all.insert(alpn),
            "{} is listed twice",
            String::from_utf8_lossy(alpn)
        );
    }
    for alpn in MVP_ALPNS {
        assert!(current.contains(&alpn));
    }
}
