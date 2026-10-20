//! Reuse each suite's real, valid fixtures to exercise newly regional bodies.
use std::{
    collections::BTreeSet,
    sync::{Mutex, OnceLock},
};

use hub_core::codec::{CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body};

fn varint(mut value: usize, out: &mut Vec<u8>) {
    while value >= 128 {
        out.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

pub(crate) fn region(field: usize, value_bytes: usize) -> Vec<u8> {
    let mut entries = Vec::new();
    varint(field, &mut entries);
    varint(value_bytes, &mut entries);
    entries.resize(entries.len() + value_bytes, 0xa5);
    let mut bytes = Vec::new();
    varint(entries.len(), &mut bytes);
    bytes.extend(entries);
    bytes
}

pub fn encode_canonical_body<T: CanonicalBody>(value: &T) -> Result<Vec<u8>, CanonicalWireError> {
    let bytes = hub_core::codec::encode_canonical_body(value)?;
    let name = std::any::type_name::<T>().rsplit("::").next().unwrap();
    if !OWNERS.contains(&name)
        || !value.extensions().is_some_and(|ext| ext.is_empty())
        || bytes.len() + T::MAX_EXTENSION_BYTES > T::MAX_BODY_BYTES
    {
        return Ok(bytes);
    }
    static SEEN: OnceLock<Mutex<BTreeSet<&'static str>>> = OnceLock::new();
    if !SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(T::BODY_NAME)
    {
        return Ok(bytes);
    }
    // The original suite still asserts its baseline/golden bytes. This adds
    // unknown-field and full-region boundary coverage using the same fixture.
    assert!(
        decode_canonical_body::<T>(&bytes)
            .unwrap()
            .extensions()
            .unwrap()
            .is_empty()
    );
    for size in [1, T::MAX_EXTENSION_BYTES] {
        let tail = if size == 1 {
            region(2, 1)
        } else {
            (0..=size)
                .map(|n| region(2, n))
                .find(|tail| tail.len() == size)
                .unwrap()
        };
        let extended = [bytes.as_slice(), tail.as_slice()].concat();
        let read = decode_canonical_body::<T>(&extended).unwrap();
        assert_eq!(
            hub_core::codec::encode_canonical_body(&read).unwrap(),
            extended
        );
        assert!(extended.len() <= T::MAX_BODY_BYTES);
    }
    let critical = [bytes.as_slice(), region(3, 1).as_slice()].concat();
    assert!(matches!(
        decode_canonical_body::<T>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
    let too_large = [
        bytes.as_slice(),
        region(2, T::MAX_EXTENSION_BYTES).as_slice(),
    ]
    .concat();
    assert!(matches!(
        decode_canonical_body::<T>(&too_large),
        Err(CanonicalWireError::ExtensionTooLarge { .. } | CanonicalWireError::BodyTooLarge { .. })
    ));
    eprintln!("REGION_CONTRACT {}", std::any::type_name::<T>());
    Ok(bytes)
}

// Filled from the reviewed region-owner inventory; forwarding ID envelopes need
// their own re-derived-ID tests rather than mutation under a stale ID.
const OWNERS: &[&str] = &[
    "AccountBackupUnsigned",
    "AccountGovernancePageUnsigned",
    "AccountGovernanceRequestUnsigned",
    "AccountOperationPayload",
    "ArtifactAuthorityPage",
    "AudioAccept",
    "AudioOffer",
    "AudioReject",
    "AudioSessionDeny",
    "AudioSessionHello",
    "AudioSessionProofUnsigned",
    "AudioSessionReady",
    "AudioStop",
    "AutomergeSyncMessage",
    "CatalogIdBody",
    "CatalogPageUnsigned",
    "CatalogRequestUnsigned",
    "ChannelMessagePayload",
    "ChannelMessageReplyReference",
    "ChannelMessageTombstone",
    "ChannelObjectKeyGrantPage",
    "ChannelObjectKeyGrantUnsigned",
    "ChannelObjectPublication",
    "CheckpointAttestationUnsigned",
    "ContactBlocked",
    "ContactUnblocked",
    "ContentOffer",
    "ContentPrivateMetadata",
    "CurrentCarriageProofUnsigned",
    "DeviceActivatedPayload",
    "DeviceAuthorizedPayload",
    "DeviceManifestCheckpointUnsigned",
    "DeviceRevokedWithLanesPayload",
    "DeviceRouteUnsigned",
    "DeviceSyncBody",
    "DeviceSyncRecord",
    "FriendCancellationUnsigned",
    "FriendDecisionBody",
    "FriendPacketBody",
    "FriendRejectionUnsigned",
    "FriendRequestAttemptBody",
    "FriendRequestBody",
    "FriendRequestUnsigned",
    "GovernanceOpIdBody",
    "HubCardGovernanceBootstrapAnchorUnsigned",
    "HubCardGovernanceBootstrapPageUnsigned",
    "HubCardGovernanceBootstrapRequestUnsigned",
    "HubCardUnsigned",
    "MailboxAuthorizedRequest",
    "MailboxBlockIntent",
    "MailboxCommand",
    "MailboxDeleteIntent",
    "MailboxDeviceCommandUnsigned",
    "MailboxFetchComplete",
    "MailboxFetchIntent",
    "MailboxFetchItem",
    "MailboxLeaseAckIntent",
    "MailboxRecord",
    "MailboxRefreshIntent",
    "MailboxRequestPolicyIntent",
    "MailboxResolveRequest",
    "MailboxResolveResponse",
    "MailboxResolverGovernancePage",
    "MailboxResolverUpdateIntent",
    "MailboxTimeAnswer",
    "MailboxTimeRequest",
    "ManifestAuthorityBindingUnsigned",
    "ManifestAuthorityPage",
    "ManifestGovernanceProof",
    "ManifestRefreshBody",
    "ManifestRefreshPageUnsigned",
    "ManifestRefreshRequestUnsigned",
    "MediaAdmissionLeaseUnsigned",
    "MediaKeyGrantUnsigned",
    "OperationIdBody",
    "PacketAad",
    "PairingAuthorizationRequest",
    "PairingBody",
    "PairingBootstrapBundle",
    "PairingBootstrapConfirmation",
    "PairingBootstrapEnvelope",
    "PairingCompletion",
    "PairingConfirmation",
    "PairingQrPayload",
    "PairingRecoveryBootstrapUnsigned",
    "PairingRecoveryInstalledUnsigned",
    "PairingRecoveryRequestUnsigned",
    "PairingStableDeviceProofUnsigned",
    "PayloadDescriptor",
    "PeerGovernanceBody",
    "PeerGovernancePageUnsigned",
    "PeerGovernanceRequestUnsigned",
    "PrivateRelationshipPolicyPayload",
    "ReactionSetPayload",
    "RecoveryAncestryRequestBody",
    "RecoveryClaimPageBody",
    "RecoveryHolderHint",
    "RecoveryProbeBody",
    "RecoveryReadOutcomeResponse",
    "RelationshipContactAccepted",
    "RelationshipContactRemoved",
    "RelationshipContactRequested",
    "RelationshipEventIdBody",
    "RelationshipLaneOverflowed",
    "RelationshipRequestWithdrawn",
    "RelationshipSelectorOverflowed",
    "RequestExpired",
    "RequestIgnored",
    "RestoreLocatorBody",
    "RoomJoinLinkPossession",
    "RoomJoinPreviewRequest",
    "RoomJoinPreviewResponse",
    "RoomScopeFrontierManifest",
    "RoomScopeFrontierPage",
    "RoomScopedCheckpointProposalAction",
    "RoomScopedHello",
    "RoomScopedOperationIdBody",
    "RoomScopedProofUnsigned",
    "RoomScopedReady",
    "RoomScopedSnapshotCommitment",
    "RoomScopedSupportCursor",
    "RoomScopedSupportFetchRequest",
    "RoomScopedSupportFetchResponse",
    "RoomScopedSupportManifest",
    "RoomScopedSupportPage",
    "RoomScopedWriterTransitionAction",
    "RoomTargetJoinRequestUnsigned",
    "SpaceBlobGetIntentV1",
    "StreamAccept",
    "StreamOffer",
    "StreamReject",
    "StreamResumeCapabilityUnsigned",
    "StreamSessionCancel",
    "StreamSessionComplete",
    "StreamSessionControl",
    "StreamSessionError",
    "StreamSessionHello",
    "StreamSessionProgress",
    "StreamSessionProofUnsigned",
    "StreamSessionReady",
    "StreamStop",
    "SyncOpen",
    "SyncSessionClose",
    "SyncSessionError",
    "TypingSignalUnsigned",
    "VideoFrameOrigin",
    "VoiceLinkHello",
    "VoiceLinkProofUnsigned",
    "VoiceLinkReady",
];
