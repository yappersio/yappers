//! Closed transcript-domain registries from ADR 0001.

use crate::{limits::max_body_bytes, message::MessageType};

const TRANSCRIPT_MAGIC: &[u8; 8] = b"HUBSIG\0\0";
const WIRE_VERSION: u16 = 1;

// The retired legacy room protocols keep their registry variants below. Their
// module-local domains and discriminators stay reserved as well and are never
// reused: the `hub.room-core.<name>.v1` contexts (actor, anchor-actor,
// pre-checkpoint-snapshot, pre-checkpoint-heads, accepted-effect,
// authority-binding, ban-catalog, catalog-manifest, catalog-page,
// channel-metadata, concurrent-no-effect, evidence-frontier, governance-state,
// lane-catalog, permission-no-effect and replay-floor);
// `hub.room-approval-join-secret-commitment.v1`; `hub.room-lane-smt-node.v1`;
// `hub.room-join.authority-subject.v1` and `hub.room-join.transcript.v1`;
// `hub.room-metadata-operation-set-hash.v1`; `hub.room-open-join.challenge.v1`,
// `hub.room-open-join.core-heads.v1` and `hub.room-open-join.request.v1`;
// `hub.room-retention-lane-catalog.v1`; `hub.room-session-authority-subject.v1`
// and `hub.room-session-transcript-digest.v1`;
// `hub.room-sibling-bootstrap-closure.v1`; the
// `hub.room-sibling-bootstrap.<name>.v1` and `hub.space-blob-preflight.<name>.v1`
// contexts (authority-subject, exporter-context and transcript);
// `hub.room-authority-transfer-author.v1`,
// `hub.room-authority-transfer-commitments.v1` and
// `hub.room-sync-checkpoint-heads.v1`;
// `hub.room-terminal-governance-acceptance-receipt-digest.v1` and
// `hub.room-terminal-governance-closure-set.v1`; and the `HUBSIB1\0` and
// `HUBSBP1\0` protocol discriminators.

/// Error returned when a body cannot be represented by a Hub transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TranscriptError {
    #[error("canonical body is too large for {message_type:?}: {actual} > {max}")]
    BodyTooLarge {
        message_type: MessageType,
        actual: usize,
        max: usize,
    },
    #[error("transcript capacity overflow")]
    CapacityOverflow,
}

/// Domains for records authenticated by a root or device signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignatureDomain {
    ChannelObjectKeyGrant,
    ChannelEpochKeyGrant,
    MediaAdmissionLease,
    MediaKeyGrant,
    FriendRequest,
    FriendRejection,
    FriendCancellation,
    RootGovernance,
    DeviceActivation,
    DeviceOperation,
    DeviceRoute,
    DeviceManifest,
    HubCard,
    ProfileCard,
    RoomMemberProfileCard,
    Packet,
    Receipt,
    MailboxCommand,
    PairingControl,
    PairingRecoveryRequest,
    PairingRecoveryBootstrap,
    PairingRecoveryInstalled,
    RelationshipEvent,
    RoomOperation,
    RoomScopedOperation,
    RoomOpenJoinRequest,
    RoomApprovalJoinRequest,
    RoomTargetJoinRequest,
    RoomApprovalJoinSecretProof,
    RoomApprovalJoinAdmission,
    RoomApprovalJoinDenial,
    RoomApprovalJoinStatus,
    RoomProviderHint,
    RoomDurabilityClaim,
    RoomMetadataAcceptanceReceipt,
    RoomTerminalGovernanceAcceptanceReceipt,
    RoomSessionInitiatorProof,
    RoomSessionResponderProof,
    RoomScopedSessionInitiatorProof,
    RoomScopedSessionResponderProof,
    RoomJoinRequesterSessionProof,
    RoomJoinProviderSessionProof,
    RoomJoinRequesterSubmitProof,
    RoomSiblingBootstrapInitiatorProof,
    RoomSiblingBootstrapResponderProof,
    SpaceBlobPreflightRequesterProof,
    SpaceBlobPreflightProviderProof,
    DeviceCatalogRequest,
    DeviceCatalogPage,
    PeerGovernanceRequest,
    PeerGovernancePage,
    AccountGovernanceRequest,
    AccountGovernancePage,
    ManifestRefreshRequest,
    ManifestRefreshPage,
    HubCardGovernanceBootstrapAnchor,
    HubCardGovernanceBootstrapPage,
    ContentProviderClaim,
    RoomBrandingProviderClaim,
    StreamResumeCapability,
    StreamSessionProof,
    AudioSessionProof,
    ManifestAuthorityBinding,
    CurrentCarriageProof,
    SpaceAttachmentKeyGrant,
    VoiceState,
    VoiceLinkInitiatorProof,
    VoiceLinkResponderProof,
    PresenceState,
    TypingSignal,
    DmTypingNotice,
    CheckpointAttestation,
    VideoFrame,
    VoiceFrame,
    /// 6e E1: a join link key's signature over one session's possession body.
    RoomJoinLinkPossession,
    /// TH-36: a join-link requester's device signature over its request.
    RoomJoinLinkRequest,
}

impl SignatureDomain {
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::ChannelObjectKeyGrant => b"hub.channel-object-key-grant-signature.v1",
            Self::ChannelEpochKeyGrant => b"hub.channel-epoch-key-grant-signature.v1",
            Self::MediaAdmissionLease => b"hub.media-admission-lease-signature.v1",
            Self::MediaKeyGrant => b"hub.media-key-grant-signature.v1",
            Self::FriendRequest => b"hub.friend-request-signature.v1",
            Self::FriendRejection => b"hub.friend-rejection-signature.v1",
            Self::FriendCancellation => b"hub.friend-cancellation-signature.v1",
            Self::RootGovernance => b"hub.root-governance.v1",
            Self::DeviceActivation => b"hub.device-activation.v1",
            Self::DeviceOperation => b"hub.device-operation.v1",
            Self::DeviceRoute => b"hub.device-route.v1",
            Self::DeviceManifest => b"hub.device-manifest.v1",
            Self::HubCard => b"hub.hub-card.v1",
            Self::ProfileCard => b"hub.profile-card.v1",
            Self::RoomMemberProfileCard => b"hub.room-member-profile-card.v1",
            Self::Packet => b"hub.packet.v1",
            Self::Receipt => b"hub.receipt.v1",
            Self::MailboxCommand => b"hub.mailbox-command.v1",
            Self::PairingControl => b"hub.pairing-control.v1",
            Self::PairingRecoveryRequest => {
                crate::pairing_recovery::PAIRING_RECOVERY_REQUEST_SIGNATURE_DOMAIN
            }
            Self::PairingRecoveryBootstrap => {
                crate::pairing_recovery::PAIRING_RECOVERY_BOOTSTRAP_SIGNATURE_DOMAIN
            }
            Self::PairingRecoveryInstalled => {
                crate::pairing_recovery::PAIRING_RECOVERY_INSTALLED_SIGNATURE_DOMAIN
            }
            Self::RelationshipEvent => b"hub.relationship-event-signature.v1",
            Self::RoomOperation => b"hub.room-operation-signature.v1",
            Self::RoomScopedOperation => b"hub.room-scoped-operation-signature.v1",
            Self::RoomOpenJoinRequest => b"hub.room-open-join-request-signature.v1",
            Self::RoomApprovalJoinRequest => b"hub.room-approval-join-request-signature.v1",
            Self::RoomTargetJoinRequest => b"hub.room-target-join-request-signature.v1",
            Self::RoomApprovalJoinSecretProof => {
                b"hub.room-approval-join-secret-proof-signature.v1"
            }
            Self::RoomApprovalJoinAdmission => b"hub.room-approval-join-admission-signature.v1",
            Self::RoomApprovalJoinDenial => b"hub.room-approval-join-denial-signature.v1",
            Self::RoomApprovalJoinStatus => b"hub.room-approval-join-status-signature.v1",
            Self::RoomProviderHint => b"hub.room-provider-hint-signature.v1",
            Self::RoomDurabilityClaim => b"hub.room-durability-claim-signature.v1",
            Self::RoomMetadataAcceptanceReceipt => b"hub.room-metadata-acceptance-receipt.v1",
            Self::RoomTerminalGovernanceAcceptanceReceipt => {
                b"hub.room-terminal-governance-acceptance-receipt.v1"
            }
            Self::RoomSessionInitiatorProof => b"hub.room-session-initiator-proof-signature.v1",
            Self::RoomSessionResponderProof => b"hub.room-session-responder-proof-signature.v1",
            Self::RoomScopedSessionInitiatorProof => {
                b"hub.room-scoped-session-initiator-proof-signature.v1"
            }
            Self::RoomScopedSessionResponderProof => {
                b"hub.room-scoped-session-responder-proof-signature.v1"
            }
            Self::RoomJoinRequesterSessionProof => {
                b"hub.room-join.requester-session-proof-signature.v1"
            }
            Self::RoomJoinProviderSessionProof => {
                b"hub.room-join.provider-session-proof-signature.v1"
            }
            Self::RoomJoinRequesterSubmitProof => {
                b"hub.room-join.requester-submit-proof-signature.v1"
            }
            Self::RoomSiblingBootstrapInitiatorProof => {
                b"hub.room-sibling-bootstrap.initiator-proof.v1"
            }
            Self::RoomSiblingBootstrapResponderProof => {
                b"hub.room-sibling-bootstrap.responder-proof.v1"
            }
            Self::SpaceBlobPreflightRequesterProof => {
                b"hub.space-blob-preflight.requester-proof.v1"
            }
            Self::SpaceBlobPreflightProviderProof => b"hub.space-blob-preflight.provider-proof.v1",
            Self::DeviceCatalogRequest => b"hub.device-catalog-request.v1",
            Self::DeviceCatalogPage => b"hub.device-catalog-page.v1",
            Self::PeerGovernanceRequest => b"hub.peer-governance-request.v1",
            Self::PeerGovernancePage => b"hub.peer-governance-page.v1",
            Self::AccountGovernanceRequest => b"hub.account-governance-request.v1",
            Self::AccountGovernancePage => b"hub.account-governance-page.v1",
            Self::ManifestRefreshRequest => b"hub.manifest-refresh-request.v1",
            Self::ManifestRefreshPage => b"hub.manifest-refresh-page.v1",
            Self::HubCardGovernanceBootstrapAnchor => {
                b"hub.hub-card-governance-bootstrap-anchor.v1"
            }
            Self::HubCardGovernanceBootstrapPage => b"hub.hub-card-governance-bootstrap-page.v1",
            Self::ContentProviderClaim => b"hub.content-provider-claim-signature.v1",
            Self::RoomBrandingProviderClaim => b"hub.room-branding-provider-claim-signature.v1",
            Self::StreamResumeCapability => b"hub.stream-resume-capability.v1",
            Self::StreamSessionProof => b"hub.byte-stream-session-proof.v1",
            Self::AudioSessionProof => b"hub.live-audio-session-proof.v1",
            Self::ManifestAuthorityBinding => b"hub.manifest-authority-binding.v1",
            Self::CurrentCarriageProof => b"hub.current-carriage-proof.v1",
            Self::SpaceAttachmentKeyGrant => b"hub.space-attachment-key-grant-signature.v1",
            Self::VoiceState => b"hub.voice-state-signature.v1",
            Self::VoiceLinkInitiatorProof => b"hub.voice-link-initiator-proof-signature.v1",
            Self::VoiceLinkResponderProof => b"hub.voice-link-responder-proof-signature.v1",
            Self::PresenceState => b"hub.presence-state-signature.v1",
            Self::TypingSignal => b"hub.typing-signal-signature.v1",
            Self::DmTypingNotice => b"hub.dm-typing-notice-signature.v1",
            Self::CheckpointAttestation => b"hub.checkpoint-attestation-signature.v1",
            Self::VideoFrame => b"hub.video-frame-signature.v1",
            Self::VoiceFrame => b"hub.voice-frame-signature.v1",
            Self::RoomJoinLinkPossession => b"hub.room-join-link-possession-signature.v1",
            Self::RoomJoinLinkRequest => b"hub.room-join-link-request-signature.v1",
        }
    }

    /// Message type bound into this domain's transcript.
    #[must_use]
    pub const fn message_type(self) -> MessageType {
        match self {
            Self::ChannelObjectKeyGrant => MessageType::RoomSync,
            Self::ChannelEpochKeyGrant => MessageType::RoomSync,
            Self::MediaAdmissionLease => MessageType::LiveAudio,
            Self::MediaKeyGrant => MessageType::LiveAudio,
            Self::FriendRequest => MessageType::FriendRequest,
            Self::FriendRejection | Self::FriendCancellation => MessageType::FriendDecision,
            Self::DmTypingNotice => MessageType::DmTyping,
            Self::RootGovernance => MessageType::RootGovernance,
            Self::DeviceActivation => MessageType::RootGovernance,
            Self::DeviceOperation => MessageType::DeviceOperation,
            Self::DeviceRoute => MessageType::DeviceRoute,
            Self::DeviceManifest => MessageType::DeviceManifest,
            Self::HubCard => MessageType::HubCard,
            Self::ProfileCard => MessageType::DeviceOperation,
            Self::RoomMemberProfileCard => MessageType::DeviceOperation,
            Self::Packet => MessageType::Packet,
            Self::Receipt => MessageType::Receipt,
            Self::MailboxCommand => MessageType::MailboxCommand,
            Self::PairingControl => MessageType::Pairing,
            Self::PairingRecoveryRequest
            | Self::PairingRecoveryBootstrap
            | Self::PairingRecoveryInstalled => MessageType::Pairing,
            Self::RelationshipEvent => MessageType::DeviceOperation,
            Self::RoomOperation | Self::RoomScopedOperation | Self::RoomOpenJoinRequest => {
                MessageType::Room
            }
            Self::RoomTargetJoinRequest
            | Self::RoomApprovalJoinRequest
            | Self::RoomApprovalJoinSecretProof
            | Self::RoomApprovalJoinAdmission
            | Self::RoomApprovalJoinDenial
            | Self::RoomApprovalJoinStatus => MessageType::RoomJoin,
            Self::RoomProviderHint | Self::RoomDurabilityClaim => MessageType::RoomLive,
            Self::RoomMetadataAcceptanceReceipt | Self::RoomTerminalGovernanceAcceptanceReceipt => {
                MessageType::Receipt
            }
            Self::RoomSessionInitiatorProof | Self::RoomSessionResponderProof => {
                MessageType::RoomSession
            }
            Self::RoomScopedSessionInitiatorProof
            | Self::RoomScopedSessionResponderProof
            | Self::VoiceState
            | Self::PresenceState
            | Self::TypingSignal
            | Self::CheckpointAttestation
            | Self::RoomJoinLinkPossession
            | Self::RoomJoinLinkRequest => MessageType::RoomScoped,
            Self::RoomJoinRequesterSessionProof
            | Self::RoomJoinProviderSessionProof
            | Self::RoomJoinRequesterSubmitProof => MessageType::RoomJoin,
            Self::RoomSiblingBootstrapInitiatorProof | Self::RoomSiblingBootstrapResponderProof => {
                MessageType::RoomSiblingSession
            }
            Self::SpaceBlobPreflightRequesterProof | Self::SpaceBlobPreflightProviderProof => {
                MessageType::SpaceBlobPreflight
            }
            Self::DeviceCatalogRequest | Self::DeviceCatalogPage => MessageType::DeviceCatalog,
            Self::PeerGovernanceRequest | Self::PeerGovernancePage => MessageType::PeerGovernance,
            Self::AccountGovernanceRequest | Self::AccountGovernancePage => MessageType::Pairing,
            Self::ManifestRefreshRequest
            | Self::ManifestRefreshPage
            | Self::HubCardGovernanceBootstrapAnchor
            | Self::HubCardGovernanceBootstrapPage => MessageType::ManifestRefresh,
            Self::ContentProviderClaim => MessageType::Content,
            Self::RoomBrandingProviderClaim => MessageType::RoomLive,
            Self::StreamResumeCapability | Self::StreamSessionProof => MessageType::ByteStream,
            Self::AudioSessionProof
            | Self::VoiceLinkInitiatorProof
            | Self::VoiceLinkResponderProof
            | Self::VideoFrame
            | Self::VoiceFrame => MessageType::LiveAudio,
            Self::ManifestAuthorityBinding => MessageType::ManifestAuthority,
            Self::CurrentCarriageProof => MessageType::ArtifactAuthority,
            Self::SpaceAttachmentKeyGrant => MessageType::RoomSync,
        }
    }
}

/// Packet encryption domains that reuse the signed-transcript framing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AadDomain {
    ChannelObjectKeyGrant,
    ChannelEpochKeyGrant,
    PacketPayload,
    HpkeKeySlot,
    ContentManifest,
    ContentChunk,
    ContentMetadata,
    ContentKeySlot,
    SpaceAttachmentKeyGrant,
    MediaKeyGrant,
    MediaFrame,
    /// P-KEY-BUNDLE: a compact sealed channel key, inline or in a key bundle.
    ChannelKeyGrantV2,
}

/// BLAKE3 derive-key contexts for V1 protocol identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdentifierDomain {
    RoomScopedWriterSegment,
    RoomScopedDocumentActor,
    RoomScopedWriterChangeActor,
    RoomScopedCheckpointAnchorActor,
    RoomScopedDocument,
    RoomScopedAutomergeSnapshot,
    RoomScopedSnapshotCommitment,
    RoomScopedSupportPage,
    RoomScopedSupportPageKey,
    RoomScopedSupportManifest,
    RoomScopedMessage,
    ChannelObject,
    ChannelObjectCommitment,
    ChannelKeyEpochId,
    /// P-KEY-BUNDLE: the reserved line id of a Space's everyone-readable channels.
    SpaceKeyLine,
    /// P-KEY-BUNDLE: a key bundle's address, the hash of its header.
    KeyBundle,
    /// P-KEY-BUNDLE: one key bundle chunk's hash.
    KeyBundleChunk,
    FriendRequestAttempt,
    Manifest,
    EncryptionKey,
    Scope,
    Document,
    RelationshipDocument,
    Operation,
    GovernanceOperation,
    AccountView,
    AccountViewCheckpoint,
    Packet,
    Capability,
    StreamAdmissionCapability,
    AudioAdmissionCapability,
    StreamResumeCapability,
    StreamResumeNonce,
    StreamSessionTranscript,
    AudioSessionTranscript,
    RelationshipEvent,
    RelationshipFreezeEvidence,
    RelationshipLaneMapKey,
    RelationshipLaneMapValue,
    RelationshipLaneOverflowWitness,
    RelationshipSelectorOverflowWitness,
    Room,
    RoomOperation,
    RoomJoinLink,
    RoomApprovalJoinRequest,
    RoomTargetJoinRequest,
    RoomApprovalJoinAdmission,
    RoomApprovalJoinDenialResolution,
    RoomGovernanceFrontierDigest,
    RoomChannel,
    RoomCategory,
    RoomSegment,
    RoomCheckpoint,
    RoomDocument,
    RoomMessage,
    RoomAttachment,
    RoomAttachmentDescriptorCommitment,
    RoomAttachmentKeyGrantContext,
    SpaceBlobGetIntent,
    RoomLaneMapKey,
    RoomLaneMapValue,
    RoomGenesisMapKey,
    RoomGenesisMapValue,
    RoomAuthorityScope,
    RoomScopeGeneration,
    RoomScopedWriterLane,
    RoomScopedChainRef,
    RoomScopedOperation,
    RoomScopedRoomId,
    RoomScopedContentFingerprint,
    RoomScopeFrontierPage,
    RoomScopeFrontier,
}

impl IdentifierDomain {
    /// Exact lowercase ASCII context string used by BLAKE3 derive-key mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RoomScopedWriterSegment => "hub.room-scoped-writer-segment-id.v1",
            Self::RoomScopedDocumentActor => "hub.room-scoped-document-actor.v1",
            Self::RoomScopedWriterChangeActor => "hub.room-scoped-writer-change-actor.v1",
            Self::RoomScopedCheckpointAnchorActor => "hub.room-scoped-checkpoint-anchor-actor.v1",
            Self::RoomScopedDocument => "hub.room-scoped-document-id.v1",
            Self::RoomScopedAutomergeSnapshot => "hub.room-scoped-automerge-snapshot.v1",
            Self::RoomScopedSnapshotCommitment => "hub.room-scoped-snapshot-commitment.v1",
            Self::RoomScopedSupportPage => "hub.room-scoped-support-page.v1",
            Self::RoomScopedSupportPageKey => "hub.room-scoped-support-page-key.v1",
            Self::RoomScopedSupportManifest => "hub.room-scoped-support-manifest.v1",
            Self::RoomScopedMessage => "hub.room-scoped-message-id.v1",
            Self::ChannelObject => "hub.channel-object-id.v1",
            Self::ChannelObjectCommitment => "hub.channel-object-commitment.v1",
            Self::ChannelKeyEpochId => "hub.channel-key-epoch-id.v1",
            Self::SpaceKeyLine => "hub.space-key-line.v1",
            Self::KeyBundle => "hub.key-bundle.v1",
            Self::KeyBundleChunk => "hub.key-bundle-chunk.v1",
            Self::FriendRequestAttempt => "hub.friend-request-attempt-id.v1",
            Self::Manifest => "hub.manifest-id.v1",
            Self::EncryptionKey => "hub.encryption-key-id.v1",
            Self::Scope => "hub.scope-id.v1",
            Self::Document => "hub.document-id.v1",
            Self::RelationshipDocument => "hub.relationship-document-id.v1",
            Self::Operation => "hub.operation-id.v1",
            Self::GovernanceOperation => "hub.governance-operation-id.v1",
            Self::AccountView => "hub.account-view-id.v1",
            Self::AccountViewCheckpoint => "hub.account-view-checkpoint-id.v1",
            Self::Packet => "hub.packet-id.v1",
            Self::Capability => "hub.capability-id.v1",
            Self::StreamAdmissionCapability => "hub.stream-admission-capability-id.v1",
            Self::AudioAdmissionCapability => "hub.audio-admission-capability-id.v1",
            Self::StreamResumeCapability => "hub.stream-resume-capability-id.v1",
            Self::StreamResumeNonce => "hub.stream-resume-nonce-id.v1",
            Self::StreamSessionTranscript => "hub.byte-stream-session-transcript-id.v1",
            Self::AudioSessionTranscript => "hub.live-audio-session-transcript-id.v1",
            Self::RelationshipEvent => "hub.relationship-event-id.v1",
            Self::RelationshipFreezeEvidence => "hub.relationship-freeze-evidence-id.v1",
            Self::RelationshipLaneMapKey => "hub.relationship-lane-map-key.v1",
            Self::RelationshipLaneMapValue => "hub.relationship-lane-map-value.v1",
            Self::RelationshipLaneOverflowWitness => "hub.relationship-lane-overflow-witness.v1",
            Self::RelationshipSelectorOverflowWitness => {
                "hub.relationship-selector-overflow-witness.v1"
            }
            Self::Room => "hub.room-id.v1",
            Self::RoomOperation => "hub.room-operation-id.v1",
            Self::RoomJoinLink => "hub.room-join-link-id.v1",
            Self::RoomApprovalJoinRequest => "hub.room-approval-join-request.v1",
            Self::RoomTargetJoinRequest => "hub.room-target-join-request.v1",
            Self::RoomApprovalJoinAdmission => "hub.room-approval-join-admission-id.v1",
            Self::RoomApprovalJoinDenialResolution => {
                "hub.room-approval-join-denial-resolution-id.v1"
            }
            Self::RoomGovernanceFrontierDigest => {
                "hub.room-approval-join-governance-frontier-digest.v1"
            }
            Self::RoomChannel => "hub.room-channel-id.v1",
            Self::RoomCategory => "hub.room-category-id.v1",
            Self::RoomSegment => "hub.room-segment-id.v1",
            Self::RoomCheckpoint => "hub.room-checkpoint-id.v1",
            Self::RoomDocument => "hub.room-document-id.v1",
            Self::RoomMessage => "hub.room-message-id.v1",
            Self::RoomAttachment => "hub.room-attachment-id.v1",
            Self::RoomAttachmentDescriptorCommitment => {
                "hub.space-attachment-descriptor-commitment.v1"
            }
            Self::RoomAttachmentKeyGrantContext => "hub.space-attachment-key-grant-context-id.v1",
            Self::SpaceBlobGetIntent => "hub.space-blob-get-intent.v1",
            Self::RoomLaneMapKey => "hub.room-lane-map-key.v1",
            Self::RoomLaneMapValue => "hub.room-lane-map-value.v1",
            Self::RoomGenesisMapKey => "hub.room-genesis-map-key.v1",
            Self::RoomGenesisMapValue => "hub.room-genesis-map-value.v1",
            Self::RoomAuthorityScope => "hub.room-authority-scope-id.v1",
            Self::RoomScopeGeneration => "hub.room-scope-generation-id.v1",
            Self::RoomScopedWriterLane => "hub.room-scoped-writer-lane-id.v1",
            Self::RoomScopedChainRef => "hub.room-scoped-chain-ref.v1",
            Self::RoomScopedOperation => "hub.room-scoped-operation-id.v1",
            Self::RoomScopedRoomId => "hub.room-scoped-room-id.v1",
            Self::RoomScopedContentFingerprint => "hub.room-scoped-content-fingerprint.v1",
            Self::RoomScopeFrontierPage => "hub.room-scope-frontier-page.v1",
            Self::RoomScopeFrontier => "hub.room-scope-frontier.v1",
        }
    }
}

impl AadDomain {
    /// Exact lowercase ASCII domain bytes, without a terminator.
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::PacketPayload => b"hub.packet-aad.v1",
            Self::HpkeKeySlot => b"hub.hpke-key-slot-aad.v1",
            Self::ContentManifest => b"hub.content-manifest-aad.v1",
            Self::ContentChunk => b"hub.content-chunk-aad.v1",
            Self::ContentMetadata => b"hub.content-metadata-aad.v1",
            Self::ContentKeySlot => b"hub.content-key-slot-aad.v1",
            Self::SpaceAttachmentKeyGrant => b"hub.space-attachment-key-grant-aad.v1",
            Self::ChannelObjectKeyGrant => b"hub.channel-object-key-grant-aad.v1",
            Self::ChannelEpochKeyGrant => b"hub.channel-epoch-key-grant-aad.v1",
            Self::MediaKeyGrant => b"hub.media-key-grant-aad.v1",
            Self::MediaFrame => b"hub.media-frame-aad.v1",
            Self::ChannelKeyGrantV2 => b"hub.channel-key-grant-v2-aad.v1",
        }
    }

    /// Selects the framed message registry for each AAD sub-transcript.
    #[must_use]
    pub const fn message_type(self) -> MessageType {
        match self {
            Self::PacketPayload | Self::HpkeKeySlot => MessageType::Packet,
            Self::ContentManifest
            | Self::ContentChunk
            | Self::ContentMetadata
            | Self::ContentKeySlot => MessageType::Content,
            Self::SpaceAttachmentKeyGrant
            | Self::ChannelObjectKeyGrant
            | Self::ChannelEpochKeyGrant
            | Self::ChannelKeyGrantV2 => MessageType::RoomSync,
            Self::MediaKeyGrant | Self::MediaFrame => MessageType::LiveAudio,
        }
    }
}

/// Builds exact bytes signed by root and device keys.
pub fn signature_preimage(
    domain: SignatureDomain,
    canonical_unsigned_body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    transcript(
        domain.as_bytes(),
        domain.message_type(),
        canonical_unsigned_body,
    )
}

/// Builds exact AAD transcript bytes for packet encryption.
pub fn aad_transcript(
    domain: AadDomain,
    canonical_aad_body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    transcript(domain.as_bytes(), domain.message_type(), canonical_aad_body)
}

fn transcript(
    domain: &'static [u8],
    message_type: MessageType,
    body: &[u8],
) -> Result<Vec<u8>, TranscriptError> {
    let max = max_body_bytes(message_type);
    if body.len() > max {
        return Err(TranscriptError::BodyTooLarge {
            message_type,
            actual: body.len(),
            max,
        });
    }

    let domain_len = u16::try_from(domain.len()).expect("closed domain fits u16");
    let body_len = u32::try_from(body.len()).expect("body limit fits u32");
    let capacity = TRANSCRIPT_MAGIC
        .len()
        .checked_add(2)
        .and_then(|value| value.checked_add(domain.len()))
        .and_then(|value| value.checked_add(2 + 2 + 4))
        .and_then(|value| value.checked_add(body.len()))
        .ok_or(TranscriptError::CapacityOverflow)?;

    let mut output = Vec::with_capacity(capacity);
    output.extend_from_slice(TRANSCRIPT_MAGIC);
    output.extend_from_slice(&domain_len.to_be_bytes());
    output.extend_from_slice(domain);
    output.extend_from_slice(&WIRE_VERSION.to_be_bytes());
    output.extend_from_slice(&message_type.code().to_be_bytes());
    output.extend_from_slice(&body_len.to_be_bytes());
    output.extend_from_slice(body);
    Ok(output)
}
