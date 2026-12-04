use hub_core::domains::{
    AadDomain, IdentifierDomain, RESERVED_DOMAINS, SignatureDomain, TranscriptError,
    aad_transcript, signature_preimage,
};
use hub_core::ids::{
    AccountId, ChannelKeyEpochId, DeliveryId, DeviceId, HubCardGovernanceBootstrapAnchorId,
    HubCardGovernanceBootstrapEnvelopeDigest, HubCardGovernanceBootstrapEvidenceSetHash,
    HubCardGovernanceBootstrapPageId, HubCardGovernanceBootstrapRequestId, HubCardHash,
    ManifestAuthorityBindingId, ManifestAuthorityEnvelopeDigest, ManifestAuthorityEvidenceSetHash,
    PairingSessionId, ReceiptAuthoritySubjectId, RelationshipEventId, RoomId, RoomOperationId,
};
use hub_core::limits;
use hub_core::message::MessageType;

#[test]
fn fixed_ids_preserve_exact_bytes_and_postcard_shape() {
    let account = AccountId::from_bytes([0x5a; 32]);
    let encoded = postcard::to_allocvec(&account).expect("fixed id encodes");

    assert_eq!(AccountId::BYTE_LEN, 32);
    assert_eq!(encoded, vec![0x5a; 32]);
    assert_eq!(account.as_bytes(), &[0x5a; 32]);
    assert_eq!(account.into_bytes(), [0x5a; 32]);
    assert_eq!(DeviceId::BYTE_LEN, 32);
    assert_eq!(DeliveryId::BYTE_LEN, 16);
    assert_eq!(PairingSessionId::BYTE_LEN, 16);
    assert_eq!(RelationshipEventId::BYTE_LEN, 32);
    assert_eq!(RoomId::BYTE_LEN, 32);
    assert_eq!(RoomOperationId::BYTE_LEN, 32);
    assert_eq!(HubCardHash::BYTE_LEN, 32);
    assert_eq!(HubCardGovernanceBootstrapRequestId::BYTE_LEN, 32);
    assert_eq!(HubCardGovernanceBootstrapAnchorId::BYTE_LEN, 32);
    assert_eq!(HubCardGovernanceBootstrapPageId::BYTE_LEN, 32);
    assert_eq!(HubCardGovernanceBootstrapEvidenceSetHash::BYTE_LEN, 32);
    assert_eq!(HubCardGovernanceBootstrapEnvelopeDigest::BYTE_LEN, 32);
    assert_eq!(ManifestAuthorityBindingId::BYTE_LEN, 32);
    assert_eq!(ManifestAuthorityEvidenceSetHash::BYTE_LEN, 32);
    assert_eq!(ManifestAuthorityEnvelopeDigest::BYTE_LEN, 32);
    assert_eq!(ReceiptAuthoritySubjectId::BYTE_LEN, 32);
    assert_eq!(ChannelKeyEpochId::BYTE_LEN, 32);

    let delivery = DeliveryId::from_bytes([0xa5; 16]);
    assert_eq!(
        postcard::to_allocvec(&delivery).expect("short fixed id encodes"),
        vec![0xa5; 16]
    );
}

#[test]
fn message_codes_are_explicit_and_closed() {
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
        (MessageType::DeviceCatalog, 0x000d),
        (MessageType::PeerGovernance, 0x000e),
        (MessageType::ManifestRefresh, 0x000f),
        (MessageType::Room, 0x0010),
        (MessageType::RoomSync, 0x0013),
        (MessageType::Content, 0x0015),
        (MessageType::LiveAudio, 0x0017),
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
        (MessageType::MailboxFrame, 0x002b),
    ];

    for (message_type, code) in registered {
        assert_eq!(message_type.code(), code);
        assert_eq!(MessageType::from_code(code), Some(message_type));
    }
    assert_eq!(MessageType::from_code(0), None);
    assert_eq!(
        MessageType::from_code(0x002c),
        Some(MessageType::FriendRecoveryFrame)
    );
    assert_eq!(
        MessageType::from_code(0x002d),
        Some(MessageType::DmHistoryShare)
    );
    assert_eq!(
        MessageType::from_code(0x002e),
        Some(MessageType::DmAppRealtime)
    );
    assert_eq!(
        MessageType::from_code(0x002f),
        Some(MessageType::StickerPackRequest)
    );
    assert_eq!(
        MessageType::from_code(0x0030),
        Some(MessageType::StickerPackResponse)
    );
    assert_eq!(MessageType::from_code(0x0031), Some(MessageType::DmPoke));
    assert_eq!(
        MessageType::from_code(0x0032),
        Some(MessageType::BotAddPreviewRequest)
    );
    assert_eq!(
        MessageType::from_code(0x0033),
        Some(MessageType::BotAddPreviewResponse)
    );
    assert_eq!(
        MessageType::from_code(0x0034),
        Some(MessageType::BotAddRequest)
    );
    assert_eq!(
        MessageType::from_code(0x0035),
        Some(MessageType::BotAddResponse)
    );
    assert_eq!(
        MessageType::from_code(0x0036),
        Some(MessageType::LinkPreviewRequest)
    );
    assert_eq!(
        MessageType::from_code(0x0037),
        Some(MessageType::LinkPreviewResponse)
    );
    assert_eq!(MessageType::from_code(u16::MAX), None);

    let invalid_postcard_code = [0x38];
    assert!(postcard::from_bytes::<MessageType>(&invalid_postcard_code).is_err());

    // The retired message types' codes are reserved: no type holds one, and a frame naming one is
    // refused as invalid, never read as unknown.
    assert_eq!(
        MessageType::RESERVED_CODES,
        &[
            0x000c, 0x0011, 0x0012, 0x0014, 0x0016, 0x0018, 0x001b, 0x001c, 0x001d, 0x001e
        ]
    );
    for &code in MessageType::RESERVED_CODES {
        assert!(MessageType::is_reserved(code));
        assert_eq!(MessageType::from_code(code), None);
    }
    for code in [0x0010, 0x0013, 0x0015, 0x001a, 0x001f] {
        assert!(!MessageType::is_reserved(code));
    }
    assert_eq!(
        MessageType::TRANSCRIPT_ONLY_CODES,
        &[0x0010, 0x0013, 0x0015, 0x001f]
    );
    for code in MessageType::TRANSCRIPT_ONLY_CODES {
        assert!(MessageType::is_transcript_only(*code));
        assert!(MessageType::from_code(*code).is_some());
    }
}

#[test]
fn signature_preimage_matches_exact_v1_transcript() {
    let actual = signature_preimage(SignatureDomain::RootGovernance, &[0xaa, 0xbb])
        .expect("small transcript fits");
    let expected = [
        b'H', b'U', b'B', b'S', b'I', b'G', 0x00, 0x00, 0x00, 0x16, b'h', b'u', b'b', b'.', b'r',
        b'o', b'o', b't', b'-', b'g', b'o', b'v', b'e', b'r', b'n', b'a', b'n', b'c', b'e', b'.',
        b'v', b'1', 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, 0xaa, 0xbb,
    ];

    assert_eq!(actual, expected);
    assert_eq!(
        SignatureDomain::RootGovernance.message_type(),
        MessageType::RootGovernance
    );
    assert_eq!(
        SignatureDomain::RootGovernance.as_bytes(),
        b"hub.root-governance.v1"
    );
}

#[test]
fn signature_preimage_binds_catalog_domain_version_and_message() {
    let domain = SignatureDomain::DeviceCatalogRequest;
    let body = [0xaa, 0xbb];
    let actual = signature_preimage(domain, &body).unwrap();
    let domain_bytes = b"hub.device-catalog-request.v1";
    let domain_start = 10;
    let version_start = domain_start + domain_bytes.len();
    assert_eq!(&actual[..8], b"HUBSIG\0\0");
    assert_eq!(&actual[8..10], &(domain_bytes.len() as u16).to_be_bytes());
    assert_eq!(&actual[domain_start..version_start], domain_bytes);
    assert_eq!(&actual[version_start..version_start + 2], &[0, 1]);
    assert_eq!(&actual[version_start + 2..version_start + 4], &[0, 0x0d]);
    assert_eq!(&actual[version_start + 4..version_start + 8], &[0, 0, 0, 2]);
    assert_eq!(&actual[version_start + 8..], &body);
    assert_eq!(domain.message_type(), MessageType::DeviceCatalog);
}

#[test]
fn signature_preimage_binds_peer_governance_domain_and_message() {
    let body = [0xcc];
    for (domain, domain_bytes) in [
        (
            SignatureDomain::PeerGovernanceRequest,
            b"hub.peer-governance-request.v1".as_slice(),
        ),
        (
            SignatureDomain::PeerGovernancePage,
            b"hub.peer-governance-page.v1".as_slice(),
        ),
    ] {
        let actual = signature_preimage(domain, &body).unwrap();
        let domain_start = 10;
        let version_start = domain_start + domain_bytes.len();
        assert_eq!(&actual[domain_start..version_start], domain_bytes);
        assert_eq!(&actual[version_start..version_start + 2], &[0, 1]);
        assert_eq!(&actual[version_start + 2..version_start + 4], &[0, 0x0e]);
        assert_eq!(domain.message_type(), MessageType::PeerGovernance);
    }
}

#[test]
fn signature_preimage_binds_manifest_refresh_domain_and_message() {
    let body = [0xdd];
    for (domain, domain_bytes) in [
        (
            SignatureDomain::ManifestRefreshRequest,
            b"hub.manifest-refresh-request.v1".as_slice(),
        ),
        (
            SignatureDomain::ManifestRefreshPage,
            b"hub.manifest-refresh-page.v1".as_slice(),
        ),
        (
            SignatureDomain::HubCardGovernanceBootstrapAnchor,
            b"hub.hub-card-governance-bootstrap-anchor.v1".as_slice(),
        ),
        (
            SignatureDomain::HubCardGovernanceBootstrapPage,
            b"hub.hub-card-governance-bootstrap-page.v1".as_slice(),
        ),
    ] {
        let actual = signature_preimage(domain, &body).unwrap();
        let domain_start = 10;
        let version_start = domain_start + domain_bytes.len();
        assert_eq!(&actual[domain_start..version_start], domain_bytes);
        assert_eq!(&actual[version_start..version_start + 2], &[0, 1]);
        assert_eq!(&actual[version_start + 2..version_start + 4], &[0, 0x0f]);
        assert_eq!(domain.message_type(), MessageType::ManifestRefresh);
    }
}

#[test]
fn current_carriage_proof_signature_preimage_is_exact() {
    let actual = signature_preimage(SignatureDomain::CurrentCarriageProof, &[0xaa, 0xbb]).unwrap();
    let expected = [
        b'H', b'U', b'B', b'S', b'I', b'G', 0x00, 0x00, 0x00, 0x1d, b'h', b'u', b'b', b'.', b'c',
        b'u', b'r', b'r', b'e', b'n', b't', b'-', b'c', b'a', b'r', b'r', b'i', b'a', b'g', b'e',
        b'-', b'p', b'r', b'o', b'o', b'f', b'.', b'v', b'1', 0x00, 0x01, 0x00, 0x20, 0x00, 0x00,
        0x00, 0x02, 0xaa, 0xbb,
    ];
    assert_eq!(actual, expected);
    assert_eq!(
        SignatureDomain::CurrentCarriageProof.message_type(),
        MessageType::ArtifactAuthority
    );
}

/// Every variant of a domain registry: the `match` stops compiling when a variant is
/// missing from the list.
macro_rules! every_domain {
    ($enum:ident: $($variant:path),+ $(,)?) => {{
        fn exhaustive(domain: $enum) {
            match domain {
                $($variant)|+ => {}
            }
        }
        let _ = exhaustive;
        [$($variant),+]
    }};
}

#[test]
fn signature_domain_registry_is_exact() {
    let every = every_domain!(SignatureDomain:
        SignatureDomain::AccountBackup,
        SignatureDomain::FriendRecoveryRead,
        SignatureDomain::DmHistoryShareGrant,
        SignatureDomain::BackupTrust,
        SignatureDomain::BackupRetrieve,
        SignatureDomain::RestoreRendezvousGrant,
        SignatureDomain::ChannelObjectKeyGrant,
        SignatureDomain::MediaAdmissionLease,
        SignatureDomain::MediaKeyGrant,
        SignatureDomain::FriendRequest,
        SignatureDomain::FriendRejection,
        SignatureDomain::FriendCancellation,
        SignatureDomain::RootGovernance,
        SignatureDomain::DeviceActivation,
        SignatureDomain::DeviceOperation,
        SignatureDomain::DeviceRoute,
        SignatureDomain::DeviceManifest,
        SignatureDomain::HubCard,
        SignatureDomain::ProfileCard,
        SignatureDomain::RoomMemberProfileCard,
        SignatureDomain::RoomScopedReactionState,
        SignatureDomain::RoomScopedPollDefinitionState,
        SignatureDomain::RoomScopedPollVoteState,
        SignatureDomain::RoomScopedPollEndState,
        SignatureDomain::SpaceTitleRecord,
        SignatureDomain::Packet,
        SignatureDomain::Receipt,
        SignatureDomain::PairingControl,
        SignatureDomain::PairingRecoveryRequest,
        SignatureDomain::PairingRecoveryBootstrap,
        SignatureDomain::PairingRecoveryInstalled,
        SignatureDomain::RelationshipEvent,
        SignatureDomain::RoomScopedOperation,
        SignatureDomain::RoomTargetJoinRequest,
        SignatureDomain::RoomScopedSessionInitiatorProof,
        SignatureDomain::RoomScopedSessionResponderProof,
        SignatureDomain::DeviceCatalogRequest,
        SignatureDomain::DeviceCatalogPage,
        SignatureDomain::PeerGovernanceRequest,
        SignatureDomain::PeerGovernancePage,
        SignatureDomain::AccountGovernanceRequest,
        SignatureDomain::AccountGovernancePage,
        SignatureDomain::ManifestRefreshRequest,
        SignatureDomain::ManifestRefreshPage,
        SignatureDomain::HubCardGovernanceBootstrapAnchor,
        SignatureDomain::HubCardGovernanceBootstrapPage,
        SignatureDomain::AudioSessionProof,
        SignatureDomain::ManifestAuthorityBinding,
        SignatureDomain::CurrentCarriageProof,
        SignatureDomain::VoiceState,
        SignatureDomain::VoiceLinkInitiatorProof,
        SignatureDomain::VoiceLinkResponderProof,
        SignatureDomain::PresenceState,
        SignatureDomain::TypingSignal,
        SignatureDomain::CheckpointAttestation,
        SignatureDomain::VideoFrame,
        SignatureDomain::DrawRelay,
        SignatureDomain::VoiceFrame,
        SignatureDomain::SoundboardPlay,
        SignatureDomain::AppRealtimeFrame,
        SignatureDomain::BotInteraction,
        SignatureDomain::RoomJoinLinkPossession,
        SignatureDomain::RoomJoinLinkRequest,
        SignatureDomain::PushWakeBatch,
        SignatureDomain::ScopedLinkDisplayHint,
        SignatureDomain::SpaceWakeRegistration,
        SignatureDomain::SpaceReport,
        SignatureDomain::SpaceReportStatus,
        SignatureDomain::StickerPackManifest,
        SignatureDomain::BotAddRequest,
    );
    let table = [
        (
            SignatureDomain::AccountBackup,
            b"hub.account-backup-signature.v1".as_slice(),
            MessageType::BackupFileChunk,
        ),
        (
            SignatureDomain::FriendRecoveryRead,
            b"hub.friend-recovery-read-signature.v1".as_slice(),
            MessageType::FriendRecoveryFrame,
        ),
        (
            SignatureDomain::DmHistoryShareGrant,
            b"hub.dm-history-share-grant.v1".as_slice(),
            MessageType::DmHistoryShare,
        ),
        (
            SignatureDomain::BackupTrust,
            b"hub.account-backup-trust-signature.v1".as_slice(),
            MessageType::BackupBuddyRequest,
        ),
        (
            SignatureDomain::BackupRetrieve,
            b"hub.account-backup-retrieve-signature.v1".as_slice(),
            MessageType::BackupBuddyRequest,
        ),
        (
            SignatureDomain::RestoreRendezvousGrant,
            b"hub.restore-rendezvous-grant-signature.v1".as_slice(),
            MessageType::Packet,
        ),
        (
            SignatureDomain::ChannelObjectKeyGrant,
            b"hub.channel-object-key-grant-signature.v1".as_slice(),
            MessageType::RoomSync,
        ),
        (
            SignatureDomain::MediaAdmissionLease,
            b"hub.media-admission-lease-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::MediaKeyGrant,
            b"hub.media-key-grant-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::FriendRequest,
            b"hub.friend-request-signature.v1".as_slice(),
            MessageType::FriendRequest,
        ),
        (
            SignatureDomain::FriendRejection,
            b"hub.friend-rejection-signature.v1".as_slice(),
            MessageType::FriendDecision,
        ),
        (
            SignatureDomain::FriendCancellation,
            b"hub.friend-cancellation-signature.v1".as_slice(),
            MessageType::FriendDecision,
        ),
        (
            SignatureDomain::RootGovernance,
            b"hub.root-governance.v1".as_slice(),
            MessageType::RootGovernance,
        ),
        (
            SignatureDomain::DeviceActivation,
            b"hub.device-activation.v1".as_slice(),
            MessageType::RootGovernance,
        ),
        (
            SignatureDomain::DeviceOperation,
            b"hub.device-operation.v1".as_slice(),
            MessageType::DeviceOperation,
        ),
        (
            SignatureDomain::DeviceRoute,
            b"hub.device-route.v1".as_slice(),
            MessageType::DeviceRoute,
        ),
        (
            SignatureDomain::DeviceManifest,
            b"hub.device-manifest.v1".as_slice(),
            MessageType::DeviceManifest,
        ),
        (
            SignatureDomain::HubCard,
            b"hub.hub-card.v1".as_slice(),
            MessageType::HubCard,
        ),
        (
            SignatureDomain::ProfileCard,
            b"hub.profile-card.v1".as_slice(),
            MessageType::DeviceOperation,
        ),
        (
            SignatureDomain::RoomMemberProfileCard,
            b"hub.room-member-profile-card.v1".as_slice(),
            MessageType::DeviceOperation,
        ),
        (
            SignatureDomain::RoomScopedReactionState,
            b"hub.room-scoped-reaction-state.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::RoomScopedPollDefinitionState,
            b"hub.room-scoped-poll-definition-state.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::RoomScopedPollVoteState,
            b"hub.room-scoped-poll-vote-state.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::RoomScopedPollEndState,
            b"hub.room-scoped-poll-end-state.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::SpaceTitleRecord,
            b"hub.space-title-record.v1".as_slice(),
            MessageType::Room,
        ),
        (
            SignatureDomain::Packet,
            b"hub.packet.v1".as_slice(),
            MessageType::Packet,
        ),
        (
            SignatureDomain::Receipt,
            b"hub.receipt.v1".as_slice(),
            MessageType::Receipt,
        ),
        (
            SignatureDomain::PairingControl,
            b"hub.pairing-control.v1".as_slice(),
            MessageType::Pairing,
        ),
        (
            SignatureDomain::PairingRecoveryRequest,
            b"hub.pairing-recovery-request-signature.v1".as_slice(),
            MessageType::Pairing,
        ),
        (
            SignatureDomain::PairingRecoveryBootstrap,
            b"hub.pairing-recovery-bootstrap-signature.v1".as_slice(),
            MessageType::Pairing,
        ),
        (
            SignatureDomain::PairingRecoveryInstalled,
            b"hub.pairing-recovery-installed-signature.v1".as_slice(),
            MessageType::Pairing,
        ),
        (
            SignatureDomain::RelationshipEvent,
            b"hub.relationship-event-signature.v1".as_slice(),
            MessageType::DeviceOperation,
        ),
        (
            SignatureDomain::RoomScopedOperation,
            b"hub.room-scoped-operation-signature.v1".as_slice(),
            MessageType::Room,
        ),
        (
            SignatureDomain::RoomTargetJoinRequest,
            b"hub.room-target-join-request-signature.v1".as_slice(),
            MessageType::RoomJoin,
        ),
        (
            SignatureDomain::RoomScopedSessionInitiatorProof,
            b"hub.room-scoped-session-initiator-proof-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::RoomScopedSessionResponderProof,
            b"hub.room-scoped-session-responder-proof-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::DeviceCatalogRequest,
            b"hub.device-catalog-request.v1".as_slice(),
            MessageType::DeviceCatalog,
        ),
        (
            SignatureDomain::DeviceCatalogPage,
            b"hub.device-catalog-page.v1".as_slice(),
            MessageType::DeviceCatalog,
        ),
        (
            SignatureDomain::PeerGovernanceRequest,
            b"hub.peer-governance-request.v1".as_slice(),
            MessageType::PeerGovernance,
        ),
        (
            SignatureDomain::PeerGovernancePage,
            b"hub.peer-governance-page.v1".as_slice(),
            MessageType::PeerGovernance,
        ),
        (
            SignatureDomain::AccountGovernanceRequest,
            b"hub.account-governance-request.v1".as_slice(),
            MessageType::Pairing,
        ),
        (
            SignatureDomain::AccountGovernancePage,
            b"hub.account-governance-page.v1".as_slice(),
            MessageType::Pairing,
        ),
        (
            SignatureDomain::ManifestRefreshRequest,
            b"hub.manifest-refresh-request.v1".as_slice(),
            MessageType::ManifestRefresh,
        ),
        (
            SignatureDomain::ManifestRefreshPage,
            b"hub.manifest-refresh-page.v1".as_slice(),
            MessageType::ManifestRefresh,
        ),
        (
            SignatureDomain::HubCardGovernanceBootstrapAnchor,
            b"hub.hub-card-governance-bootstrap-anchor.v1".as_slice(),
            MessageType::ManifestRefresh,
        ),
        (
            SignatureDomain::HubCardGovernanceBootstrapPage,
            b"hub.hub-card-governance-bootstrap-page.v1".as_slice(),
            MessageType::ManifestRefresh,
        ),
        (
            SignatureDomain::AudioSessionProof,
            b"hub.live-audio-session-proof.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::ManifestAuthorityBinding,
            b"hub.manifest-authority-binding.v1".as_slice(),
            MessageType::ManifestAuthority,
        ),
        (
            SignatureDomain::CurrentCarriageProof,
            b"hub.current-carriage-proof.v1".as_slice(),
            MessageType::ArtifactAuthority,
        ),
        (
            SignatureDomain::VoiceState,
            b"hub.voice-state-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::VoiceLinkInitiatorProof,
            b"hub.voice-link-initiator-proof-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::VoiceLinkResponderProof,
            b"hub.voice-link-responder-proof-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::PresenceState,
            b"hub.presence-state-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::TypingSignal,
            b"hub.typing-signal-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::CheckpointAttestation,
            b"hub.checkpoint-attestation-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::VideoFrame,
            b"hub.video-frame-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::DrawRelay,
            b"hub.draw-relay-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::VoiceFrame,
            b"hub.voice-frame-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::SoundboardPlay,
            b"hub.soundboard-play-signature.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            SignatureDomain::AppRealtimeFrame,
            b"hub.app-realtime-frame-signature.v1".as_slice(),
            MessageType::DmAppRealtime,
        ),
        (
            SignatureDomain::BotInteraction,
            b"hub.bot-interaction-signature.v1".as_slice(),
            MessageType::DmAppRealtime,
        ),
        (
            SignatureDomain::RoomJoinLinkPossession,
            b"hub.room-join-link-possession-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::RoomJoinLinkRequest,
            b"hub.room-join-link-request-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::PushWakeBatch,
            b"hub.push-wake-batch-signature.v1".as_slice(),
            MessageType::MailboxFrame,
        ),
        (
            SignatureDomain::ScopedLinkDisplayHint,
            b"hub.scoped-link-display-hint-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::SpaceWakeRegistration,
            b"hub.space-wake-registration-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::SpaceReport,
            b"hub.space-report-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::SpaceReportStatus,
            b"hub.space-report-status-signature.v1".as_slice(),
            MessageType::RoomScoped,
        ),
        (
            SignatureDomain::StickerPackManifest,
            b"hub.sticker-pack-manifest-signature.v1".as_slice(),
            MessageType::Content,
        ),
        (
            SignatureDomain::BotAddRequest,
            b"hub.bot-add-request-signature.v1".as_slice(),
            MessageType::BotAddRequest,
        ),
    ];
    assert_eq!(
        table.len(),
        every.len(),
        "the exact table covers every variant once"
    );
    for domain in every {
        let Some((_, bytes, message_type)) =
            table.iter().find(|(variant, _, _)| *variant == domain)
        else {
            panic!("signature domain {domain:?} has no exact table entry");
        };
        assert_eq!(domain.as_bytes(), *bytes);
        assert_eq!(domain.message_type(), *message_type);
    }
}

#[test]
fn aad_domain_registry_is_exact() {
    let every = every_domain!(AadDomain:
        AadDomain::ChannelObjectKeyGrant,
        AadDomain::PacketPayload,
        AadDomain::HpkeKeySlot,
        AadDomain::ContentManifest,
        AadDomain::ContentChunk,
        AadDomain::MediaKeyGrant,
        AadDomain::MediaFrame,
        AadDomain::ChannelKeyGrant,
    );
    let table = [
        (
            AadDomain::ChannelObjectKeyGrant,
            b"hub.channel-object-key-grant-aad.v1".as_slice(),
            MessageType::RoomSync,
        ),
        (
            AadDomain::PacketPayload,
            b"hub.packet-aad.v1".as_slice(),
            MessageType::Packet,
        ),
        (
            AadDomain::HpkeKeySlot,
            b"hub.hpke-key-slot-aad.v1".as_slice(),
            MessageType::Packet,
        ),
        (
            AadDomain::ContentManifest,
            b"hub.content-manifest-aad.v1".as_slice(),
            MessageType::Content,
        ),
        (
            AadDomain::ContentChunk,
            b"hub.content-chunk-aad.v1".as_slice(),
            MessageType::Content,
        ),
        (
            AadDomain::MediaKeyGrant,
            b"hub.media-key-grant-aad.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            AadDomain::MediaFrame,
            b"hub.media-frame-aad.v1".as_slice(),
            MessageType::LiveAudio,
        ),
        (
            AadDomain::ChannelKeyGrant,
            b"hub.channel-key-grant-aad.v1".as_slice(),
            MessageType::RoomSync,
        ),
    ];
    assert_eq!(
        table.len(),
        every.len(),
        "the exact table covers every variant once"
    );
    for domain in every {
        let Some((_, bytes, message_type)) =
            table.iter().find(|(variant, _, _)| *variant == domain)
        else {
            panic!("AAD domain {domain:?} has no exact table entry");
        };
        assert_eq!(domain.as_bytes(), *bytes);
        assert_eq!(domain.message_type(), *message_type);
    }
}

#[test]
fn relationship_signature_domain_cannot_replay_as_device_operation() {
    let body = b"same-canonical-body";
    let relationship = signature_preimage(SignatureDomain::RelationshipEvent, body).unwrap();
    let source = signature_preimage(SignatureDomain::DeviceOperation, body).unwrap();
    assert_ne!(relationship, source);
}

#[test]
fn room_signature_domain_cannot_replay_as_other_device_domains() {
    let body = b"same-canonical-body";
    let room = signature_preimage(SignatureDomain::RoomScopedOperation, body).unwrap();

    assert_ne!(
        room,
        signature_preimage(SignatureDomain::DeviceOperation, body).unwrap()
    );
    assert_ne!(
        room,
        signature_preimage(SignatureDomain::RelationshipEvent, body).unwrap()
    );
}

#[test]
fn aad_domains_are_closed_transcripts() {
    assert_eq!(
        AadDomain::ChannelObjectKeyGrant.message_type(),
        MessageType::RoomSync
    );
    assert_eq!(
        AadDomain::ChannelObjectKeyGrant.as_bytes(),
        b"hub.channel-object-key-grant-aad.v1"
    );
    let transcript = aad_transcript(AadDomain::PacketPayload, &[]).expect("empty body fits");

    assert_eq!(AadDomain::PacketPayload.message_type(), MessageType::Packet);
    assert_eq!(AadDomain::HpkeKeySlot.message_type(), MessageType::Packet);
    assert_eq!(
        AadDomain::ContentManifest.message_type(),
        MessageType::Content
    );
    assert_eq!(AadDomain::ContentChunk.message_type(), MessageType::Content);
    assert_eq!(
        AadDomain::ContentManifest.as_bytes(),
        b"hub.content-manifest-aad.v1"
    );
    assert_eq!(
        AadDomain::ContentChunk.as_bytes(),
        b"hub.content-chunk-aad.v1"
    );
    assert_ne!(
        aad_transcript(AadDomain::ChannelKeyGrant, b"same-body").unwrap(),
        aad_transcript(AadDomain::ChannelObjectKeyGrant, b"same-body").unwrap()
    );
    assert_eq!(
        AadDomain::ChannelKeyGrant.message_type(),
        MessageType::RoomSync
    );
    assert_eq!(
        AadDomain::ChannelKeyGrant.as_bytes(),
        b"hub.channel-key-grant-aad.v1"
    );
    assert_eq!(
        AadDomain::MediaKeyGrant.message_type(),
        MessageType::LiveAudio
    );
    assert_eq!(
        AadDomain::MediaKeyGrant.as_bytes(),
        b"hub.media-key-grant-aad.v1"
    );
    assert_eq!(AadDomain::MediaFrame.message_type(), MessageType::LiveAudio);
    assert_eq!(AadDomain::MediaFrame.as_bytes(), b"hub.media-frame-aad.v1");
    assert_ne!(
        aad_transcript(AadDomain::MediaKeyGrant, b"same-body").unwrap(),
        aad_transcript(AadDomain::MediaFrame, b"same-body").unwrap()
    );
    assert!(
        transcript
            .windows(b"hub.packet-aad.v1".len())
            .any(|window| { window == b"hub.packet-aad.v1" })
    );
}

#[test]
fn identifier_domain_registry_is_exact() {
    let every = every_domain!(IdentifierDomain:
        IdentifierDomain::RoomScopedWriterSegment,
        IdentifierDomain::RoomScopedMessage,
        IdentifierDomain::ChannelObject,
        IdentifierDomain::ChannelObjectCommitment,
        IdentifierDomain::ChannelKeyEpochId,
        IdentifierDomain::SpaceKeyLine,
        IdentifierDomain::KeyBundle,
        IdentifierDomain::KeyBundleChunk,
        IdentifierDomain::FriendRequestAttempt,
        IdentifierDomain::Manifest,
        IdentifierDomain::EncryptionKey,
        IdentifierDomain::Scope,
        IdentifierDomain::Document,
        IdentifierDomain::RelationshipDocument,
        IdentifierDomain::Operation,
        IdentifierDomain::GovernanceOperation,
        IdentifierDomain::AccountView,
        IdentifierDomain::AccountViewCheckpoint,
        IdentifierDomain::Packet,
        IdentifierDomain::Capability,
        IdentifierDomain::AudioAdmissionCapability,
        IdentifierDomain::AudioSessionTranscript,
        IdentifierDomain::RelationshipEvent,
        IdentifierDomain::RelationshipMailboxRequest,
        IdentifierDomain::RelationshipFreezeEvidence,
        IdentifierDomain::RelationshipLaneMapKey,
        IdentifierDomain::RelationshipLaneMapValue,
        IdentifierDomain::RoomTargetJoinRequest,
        IdentifierDomain::RoomChannel,
        IdentifierDomain::RoomCategory,
        IdentifierDomain::SpaceBlobGetIntent,
        IdentifierDomain::RoomAuthorityScope,
        IdentifierDomain::RoomScopeGeneration,
        IdentifierDomain::RoomScopedWriterLane,
        IdentifierDomain::RoomScopedChainRef,
        IdentifierDomain::RoomScopedOperation,
        IdentifierDomain::SpaceTitleRecordBody,
        IdentifierDomain::RoomScopedRoomId,
        IdentifierDomain::RoomScopedContentFingerprint,
        IdentifierDomain::RoomScopeFrontierPage,
        IdentifierDomain::RoomScopeFrontier,
        IdentifierDomain::SpaceReport,
        IdentifierDomain::SpaceReportStatus,
    );
    let table = [
        (
            IdentifierDomain::RoomScopedWriterSegment,
            "hub.room-scoped-writer-segment-id.v1",
        ),
        (
            IdentifierDomain::RoomScopedMessage,
            "hub.room-scoped-message-id.v1",
        ),
        (IdentifierDomain::ChannelObject, "hub.channel-object-id.v1"),
        (
            IdentifierDomain::ChannelObjectCommitment,
            "hub.channel-object-commitment.v1",
        ),
        (
            IdentifierDomain::ChannelKeyEpochId,
            "hub.channel-key-epoch-id.v1",
        ),
        (IdentifierDomain::SpaceKeyLine, "hub.space-key-line.v1"),
        (IdentifierDomain::KeyBundle, "hub.key-bundle.v1"),
        (IdentifierDomain::KeyBundleChunk, "hub.key-bundle-chunk.v1"),
        (
            IdentifierDomain::FriendRequestAttempt,
            "hub.friend-request-attempt-id.v1",
        ),
        (IdentifierDomain::Manifest, "hub.manifest-id.v1"),
        (IdentifierDomain::EncryptionKey, "hub.encryption-key-id.v1"),
        (IdentifierDomain::Scope, "hub.scope-id.v1"),
        (IdentifierDomain::Document, "hub.document-id.v1"),
        (
            IdentifierDomain::RelationshipDocument,
            "hub.relationship-document-id.v1",
        ),
        (IdentifierDomain::Operation, "hub.operation-id.v1"),
        (
            IdentifierDomain::GovernanceOperation,
            "hub.governance-operation-id.v1",
        ),
        (IdentifierDomain::AccountView, "hub.account-view-id.v1"),
        (
            IdentifierDomain::AccountViewCheckpoint,
            "hub.account-view-checkpoint-id.v1",
        ),
        (IdentifierDomain::Packet, "hub.packet-id.v1"),
        (IdentifierDomain::Capability, "hub.capability-id.v1"),
        (
            IdentifierDomain::AudioAdmissionCapability,
            "hub.audio-admission-capability-id.v1",
        ),
        (
            IdentifierDomain::AudioSessionTranscript,
            "hub.live-audio-session-transcript-id.v1",
        ),
        (
            IdentifierDomain::RelationshipEvent,
            "hub.relationship-event-id.v1",
        ),
        (
            IdentifierDomain::RelationshipMailboxRequest,
            "hub.relationship-mailbox-request-id.v1",
        ),
        (
            IdentifierDomain::RelationshipFreezeEvidence,
            "hub.relationship-freeze-evidence-id.v1",
        ),
        (
            IdentifierDomain::RelationshipLaneMapKey,
            "hub.relationship-lane-map-key.v1",
        ),
        (
            IdentifierDomain::RelationshipLaneMapValue,
            "hub.relationship-lane-map-value.v1",
        ),
        (
            IdentifierDomain::RoomTargetJoinRequest,
            "hub.room-target-join-request.v1",
        ),
        (IdentifierDomain::RoomChannel, "hub.room-channel-id.v1"),
        (IdentifierDomain::RoomCategory, "hub.room-category-id.v1"),
        (
            IdentifierDomain::SpaceBlobGetIntent,
            "hub.space-blob-get-intent.v1",
        ),
        (
            IdentifierDomain::RoomAuthorityScope,
            "hub.room-authority-scope-id.v1",
        ),
        (
            IdentifierDomain::RoomScopeGeneration,
            "hub.room-scope-generation-id.v1",
        ),
        (
            IdentifierDomain::RoomScopedWriterLane,
            "hub.room-scoped-writer-lane-id.v1",
        ),
        (
            IdentifierDomain::RoomScopedChainRef,
            "hub.room-scoped-chain-ref.v1",
        ),
        (
            IdentifierDomain::RoomScopedOperation,
            "hub.room-scoped-operation-id.v1",
        ),
        (
            IdentifierDomain::SpaceTitleRecordBody,
            "hub.space-title-record-body.v1",
        ),
        (
            IdentifierDomain::RoomScopedRoomId,
            "hub.room-scoped-room-id.v1",
        ),
        (
            IdentifierDomain::RoomScopedContentFingerprint,
            "hub.room-scoped-content-fingerprint.v1",
        ),
        (
            IdentifierDomain::RoomScopeFrontierPage,
            "hub.room-scope-frontier-page.v1",
        ),
        (
            IdentifierDomain::RoomScopeFrontier,
            "hub.room-scope-frontier.v1",
        ),
        (IdentifierDomain::SpaceReport, "hub.space-report-id.v1"),
        (
            IdentifierDomain::SpaceReportStatus,
            "hub.space-report-status-id.v1",
        ),
    ];
    assert_eq!(
        table.len(),
        every.len(),
        "the exact table covers every variant once"
    );
    for domain in every {
        let Some((_, expected)) = table.iter().find(|(variant, _)| *variant == domain) else {
            panic!("identifier domain {domain:?} has no exact table entry");
        };
        assert_eq!(domain.as_str(), *expected);
    }
}

#[test]
fn transcript_rejects_body_above_message_limit() {
    let body = vec![0_u8; limits::RECEIPT_CARRIER_BODY_BYTES + 1];

    assert_eq!(
        signature_preimage(SignatureDomain::Receipt, &body),
        Err(TranscriptError::BodyTooLarge {
            message_type: MessageType::Receipt,
            actual: limits::RECEIPT_CARRIER_BODY_BYTES + 1,
            max: limits::RECEIPT_CARRIER_BODY_BYTES,
        })
    );
}

#[test]
fn key_v1_limits_and_type_profiles_are_exact() {
    assert_eq!(limits::HEADER_BYTES, 16);
    assert_eq!(limits::ABSOLUTE_FRAME_BODY_BYTES, 1_048_576);
    assert_eq!(limits::ACTIVE_DEVICES, 32);
    assert_eq!(limits::RECIPIENT_SLOTS, 32);
    assert_eq!(limits::INLINE_PLAINTEXT_PAYLOAD_BYTES, 262_144);
    assert_eq!(limits::PAYLOAD_CIPHERTEXT_BYTES, 262_160);
    assert_eq!(limits::SYNC_SESSION_TRANSFERRED_BYTES, 16_777_216);
    assert_eq!(hub_core::friend_code::PERMANENT_CODE_BINARY_BYTES, 16);
    assert_eq!(hub_core::friend_code::PERMANENT_CODE_TEXT_BYTES, 34);
    assert_eq!(limits::RELATIONSHIP_EVENT_BODY_BYTES, 512);
    assert_eq!(
        limits::SIGNED_RELATIONSHIP_EVENT_BYTES,
        2_049 + limits::SMALL_EXTENSION_BYTES
    );
    assert_eq!(limits::RELATIONSHIP_CAUSAL_PARENTS, 32);
    assert_eq!(limits::RELATIONSHIP_LANE_EVENTS, 64);
    assert_eq!(limits::RELATIONSHIP_LANE_PROOF_BYTES, 98_304);
    assert_eq!(limits::SPARSE_MERKLE_OPENING_BYTES, 20_480);
    assert_eq!(limits::RELATIONSHIP_FREEZE_OPENING_BYTES, 21_504);
    assert_eq!(limits::FROZEN_RELATIONSHIP_LANE_PROOF_BYTES, 196_608);
    assert_eq!(limits::RELATIONSHIP_LANE_MAP_HEADS, 10_000);
    assert_eq!(limits::ROOM_OPERATION_BODY_BYTES, 65_536);
    assert_eq!(limits::SIGNED_ROOM_OPERATION_BYTES, 67_584);
    assert_eq!(limits::ROOM_OPERATION_CAUSAL_PARENTS, 32);
    assert_eq!(limits::SPARSE_MERKLE_SIBLINGS, 256);
    assert_eq!(limits::RELATIONSHIP_FREEZE_OPENINGS, 3);
    assert_eq!(limits::PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES, 512);
    assert_eq!(limits::RELATIONSHIP_LANE_OVERFLOW_EVENTS, 65);
    assert_eq!(limits::RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS, 33);
    assert_eq!(limits::CHANNEL_KEY_EPOCH_ID_BODY_BYTES, 236);
    assert_eq!(limits::CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES, 238);
    assert_eq!(limits::ROOM_SCOPED_DENIAL_ACTION_BYTES, 67);
    assert_eq!(limits::ROOM_OWNERSHIP_OFFERED_ACTION_BYTES, 129);
    assert_eq!(limits::ROOM_OWNERSHIP_ACCEPTED_ACTION_BYTES, 97);
    assert_eq!(limits::ROOM_OWNERSHIP_OFFER_CLOSED_ACTION_BYTES, 97);
    assert_eq!(limits::SPACE_TITLE_RECORD_SIGNED_BYTES, 65);
    assert_eq!(limits::ROOM_WORD_FILTER_SET_ACTION_BYTES, 7);
    assert_eq!(limits::ROOM_WORD_FILTER_ENTRY_ENCODED_BYTES, 67);
    assert_eq!(limits::ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES, 6_703);
    assert_eq!(limits::ROOM_AUTOMOD_DOMAIN_ENCODED_BYTES, 255);
    assert_eq!(limits::ROOM_AUTOMOD_LINK_DOMAINS_SET_ACTION_BYTES, 6_378);
    assert_eq!(limits::ROOM_AUTOMOD_SET_ACTION_BYTES, 299);
    assert_eq!(limits::ROOM_AUTOMOD_RATE_WINDOW_MS, 10_000);
    assert_eq!(limits::ROOM_MESSAGE_APPROVED_ACTION_BYTES, 33);
    assert_eq!(limits::ROOM_OBSERVED_UNBAN_ACTION_BYTES, 4_131);
    assert_eq!(limits::GOVERNANCE_HEADER_WRITES, 3);
    assert_eq!(limits::GOVERNANCE_HEADER_READS, 4);
    assert_eq!(limits::GOVERNANCE_NAMED_IDS, 8);
    assert_eq!(limits::SUBJECT_KEY_BYTES, 98);
    assert_eq!(limits::SUBJECT_WRITE_BYTES, 355);
    assert_eq!(limits::SUBJECT_READ_BYTES, 355);
    assert_eq!(limits::ROOM_SCOPED_CONTROL_ACTION_BYTES, 8_714);
    assert_eq!(limits::GOVERNANCE_HEADER_BODY_BYTES, 3_000);
    let header_and_action =
        limits::GOVERNANCE_HEADER_BODY_BYTES + limits::ROOM_SCOPED_CONTROL_ACTION_BYTES;
    assert!(header_and_action <= limits::ROOM_OPERATION_BODY_BYTES);
    assert_eq!(limits::ROOM_SCOPED_CHAIN_REF_ID_BODY_BYTES, 230);
    assert_eq!(
        hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES,
        64 * 1024 * 1024
    );
    assert_eq!(
        hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        262_000
    );

    assert_eq!(limits::max_body_bytes(MessageType::FriendRequest), 3_738);
    assert_eq!(limits::max_body_bytes(MessageType::DeviceManifest), 262_144);
    assert_eq!(
        limits::max_body_bytes(MessageType::DeviceRoute),
        limits::DEVICE_ROUTE_ENVELOPE_BODY_BYTES
    );
    assert_eq!(limits::max_body_bytes(MessageType::FriendDecision), 524_288);
    assert_eq!(limits::max_body_bytes(MessageType::Packet), 1_048_576);
    assert_eq!(limits::max_body_bytes(MessageType::Receipt), 131_072);
}

/// The retired protocols' domain-separation strings are reserved: no current signature, AAD or
/// identifier domain takes one, and every current and reserved string is distinct.
#[test]
fn reserved_domains_are_never_reused() {
    let signature = every_domain!(SignatureDomain:
        SignatureDomain::AccountBackup,
        SignatureDomain::FriendRecoveryRead,
        SignatureDomain::DmHistoryShareGrant,
        SignatureDomain::BackupTrust,
        SignatureDomain::BackupRetrieve,
        SignatureDomain::RestoreRendezvousGrant,
        SignatureDomain::ChannelObjectKeyGrant,
        SignatureDomain::MediaAdmissionLease,
        SignatureDomain::MediaKeyGrant,
        SignatureDomain::FriendRequest,
        SignatureDomain::FriendRejection,
        SignatureDomain::FriendCancellation,
        SignatureDomain::RootGovernance,
        SignatureDomain::DeviceActivation,
        SignatureDomain::DeviceOperation,
        SignatureDomain::DeviceRoute,
        SignatureDomain::DeviceManifest,
        SignatureDomain::HubCard,
        SignatureDomain::ProfileCard,
        SignatureDomain::RoomMemberProfileCard,
        SignatureDomain::RoomScopedReactionState,
        SignatureDomain::RoomScopedPollDefinitionState,
        SignatureDomain::RoomScopedPollVoteState,
        SignatureDomain::RoomScopedPollEndState,
        SignatureDomain::SpaceTitleRecord,
        SignatureDomain::Packet,
        SignatureDomain::Receipt,
        SignatureDomain::PairingControl,
        SignatureDomain::PairingRecoveryRequest,
        SignatureDomain::PairingRecoveryBootstrap,
        SignatureDomain::PairingRecoveryInstalled,
        SignatureDomain::RelationshipEvent,
        SignatureDomain::RoomScopedOperation,
        SignatureDomain::RoomTargetJoinRequest,
        SignatureDomain::RoomScopedSessionInitiatorProof,
        SignatureDomain::RoomScopedSessionResponderProof,
        SignatureDomain::DeviceCatalogRequest,
        SignatureDomain::DeviceCatalogPage,
        SignatureDomain::PeerGovernanceRequest,
        SignatureDomain::PeerGovernancePage,
        SignatureDomain::AccountGovernanceRequest,
        SignatureDomain::AccountGovernancePage,
        SignatureDomain::ManifestRefreshRequest,
        SignatureDomain::ManifestRefreshPage,
        SignatureDomain::HubCardGovernanceBootstrapAnchor,
        SignatureDomain::HubCardGovernanceBootstrapPage,
        SignatureDomain::AudioSessionProof,
        SignatureDomain::ManifestAuthorityBinding,
        SignatureDomain::CurrentCarriageProof,
        SignatureDomain::VoiceState,
        SignatureDomain::VoiceLinkInitiatorProof,
        SignatureDomain::VoiceLinkResponderProof,
        SignatureDomain::PresenceState,
        SignatureDomain::TypingSignal,
        SignatureDomain::CheckpointAttestation,
        SignatureDomain::VideoFrame,
        SignatureDomain::DrawRelay,
        SignatureDomain::VoiceFrame,
        SignatureDomain::SoundboardPlay,
        SignatureDomain::AppRealtimeFrame,
        SignatureDomain::BotInteraction,
        SignatureDomain::RoomJoinLinkPossession,
        SignatureDomain::RoomJoinLinkRequest,
        SignatureDomain::PushWakeBatch,
        SignatureDomain::ScopedLinkDisplayHint,
        SignatureDomain::SpaceWakeRegistration,
        SignatureDomain::SpaceReport,
        SignatureDomain::SpaceReportStatus,
        SignatureDomain::StickerPackManifest,
        SignatureDomain::BotAddRequest,
    );
    let aad = every_domain!(AadDomain:
        AadDomain::ChannelObjectKeyGrant,
        AadDomain::PacketPayload,
        AadDomain::HpkeKeySlot,
        AadDomain::ContentManifest,
        AadDomain::ContentChunk,
        AadDomain::MediaKeyGrant,
        AadDomain::MediaFrame,
        AadDomain::ChannelKeyGrant,
    );
    let identifier = every_domain!(IdentifierDomain:
        IdentifierDomain::RoomScopedWriterSegment,
        IdentifierDomain::RoomScopedMessage,
        IdentifierDomain::ChannelObject,
        IdentifierDomain::ChannelObjectCommitment,
        IdentifierDomain::ChannelKeyEpochId,
        IdentifierDomain::SpaceKeyLine,
        IdentifierDomain::KeyBundle,
        IdentifierDomain::KeyBundleChunk,
        IdentifierDomain::FriendRequestAttempt,
        IdentifierDomain::Manifest,
        IdentifierDomain::EncryptionKey,
        IdentifierDomain::Scope,
        IdentifierDomain::Document,
        IdentifierDomain::RelationshipDocument,
        IdentifierDomain::Operation,
        IdentifierDomain::GovernanceOperation,
        IdentifierDomain::AccountView,
        IdentifierDomain::AccountViewCheckpoint,
        IdentifierDomain::Packet,
        IdentifierDomain::Capability,
        IdentifierDomain::AudioAdmissionCapability,
        IdentifierDomain::AudioSessionTranscript,
        IdentifierDomain::RelationshipEvent,
        IdentifierDomain::RelationshipMailboxRequest,
        IdentifierDomain::RelationshipFreezeEvidence,
        IdentifierDomain::RelationshipLaneMapKey,
        IdentifierDomain::RelationshipLaneMapValue,
        IdentifierDomain::RoomTargetJoinRequest,
        IdentifierDomain::RoomChannel,
        IdentifierDomain::RoomCategory,
        IdentifierDomain::SpaceBlobGetIntent,
        IdentifierDomain::RoomAuthorityScope,
        IdentifierDomain::RoomScopeGeneration,
        IdentifierDomain::RoomScopedWriterLane,
        IdentifierDomain::RoomScopedChainRef,
        IdentifierDomain::RoomScopedOperation,
        IdentifierDomain::SpaceTitleRecordBody,
        IdentifierDomain::RoomScopedRoomId,
        IdentifierDomain::RoomScopedContentFingerprint,
        IdentifierDomain::RoomScopeFrontierPage,
        IdentifierDomain::RoomScopeFrontier,
        IdentifierDomain::SpaceReport,
        IdentifierDomain::SpaceReportStatus,
    );
    let current = signature
        .into_iter()
        .map(SignatureDomain::as_bytes)
        .chain(aad.into_iter().map(AadDomain::as_bytes))
        .chain(
            identifier
                .into_iter()
                .map(|domain| domain.as_str().as_bytes()),
        );
    let mut seen = std::collections::BTreeSet::new();
    for domain in current {
        assert!(
            !RESERVED_DOMAINS.contains(&domain),
            "{} is reserved",
            String::from_utf8_lossy(domain)
        );
        assert!(
            seen.insert(domain),
            "{} is taken twice",
            String::from_utf8_lossy(domain)
        );
    }
    for &reserved in RESERVED_DOMAINS {
        assert!(
            seen.insert(reserved),
            "{} is listed twice",
            String::from_utf8_lossy(reserved)
        );
    }
    assert!(RESERVED_DOMAINS.contains(&b"hub.channel-epoch-key-grant-signature.v1".as_slice()));
    assert!(RESERVED_DOMAINS.contains(&b"hub.room-operation-signature.v1".as_slice()));
    assert!(RESERVED_DOMAINS.contains(&b"hub.room-id.v1".as_slice()));
    for retired in [
        b"hub.space-attachment-key-grant-signature.v1".as_slice(),
        b"hub.space-attachment-key-grant-aad.v1".as_slice(),
        b"hub.space-attachment-key-grant.v1".as_slice(),
    ] {
        assert!(RESERVED_DOMAINS.contains(&retired));
    }
    for retired in [
        b"hub.stream-resume-capability.v1".as_slice(),
        b"hub.byte-stream-session-proof.v1".as_slice(),
        b"hub.stream-admission-capability-id.v1".as_slice(),
        b"hub.stream-resume-capability-id.v1".as_slice(),
        b"hub.stream-resume-nonce-id.v1".as_slice(),
        b"hub.byte-stream-session-transcript-id.v1".as_slice(),
        b"hub.push-wake-batch.v1".as_slice(),
        b"hub.scoped-link-display-hint.v1".as_slice(),
    ] {
        assert!(RESERVED_DOMAINS.contains(&retired));
    }
}

#[test]
fn root_record_domains_pin_their_framed_carriers() {
    for (domain, code, label) in [
        (
            SignatureDomain::AccountBackup,
            0x002a_u16,
            b"hub.account-backup-signature.v1".as_slice(),
        ),
        (
            SignatureDomain::FriendRecoveryRead,
            0x002c_u16,
            b"hub.friend-recovery-read-signature.v1".as_slice(),
        ),
        (
            SignatureDomain::BackupTrust,
            0x0028_u16,
            b"hub.account-backup-trust-signature.v1".as_slice(),
        ),
        (
            SignatureDomain::BackupRetrieve,
            0x0028_u16,
            b"hub.account-backup-retrieve-signature.v1".as_slice(),
        ),
        (
            SignatureDomain::RestoreRendezvousGrant,
            0x0008_u16,
            b"hub.restore-rendezvous-grant-signature.v1".as_slice(),
        ),
    ] {
        assert_eq!(domain.as_bytes(), label);
        assert_eq!(domain.message_type().code(), code);
        let mut expected = b"HUBSIG\0\0".to_vec();
        expected.extend_from_slice(&(label.len() as u16).to_be_bytes());
        expected.extend_from_slice(label);
        expected.extend_from_slice(&1_u16.to_be_bytes());
        expected.extend_from_slice(&code.to_be_bytes());
        expected.extend_from_slice(&2_u32.to_be_bytes());
        expected.extend_from_slice(&[0xaa, 0xbb]);
        assert_eq!(signature_preimage(domain, &[0xaa, 0xbb]).unwrap(), expected);
    }
}
