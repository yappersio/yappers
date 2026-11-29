//! Closed transcript-domain registries from ADR 0001.

use crate::{limits::max_body_bytes, message::MessageType};

const TRANSCRIPT_MAGIC: &[u8; 8] = b"HUBSIG\0\0";
const WIRE_VERSION: u16 = 1;

/// Domain-separation strings of retired protocols. No current signature, AAD or identifier domain
/// or protocol discriminator takes one again, so nothing signed, sealed or hashed under a retired
/// protocol ever reads under a current one: the legacy room protocols' module-local contexts and
/// their `HUBSIB1` and `HUBSBP1` protocol discriminators; the signed exact-device channel epoch
/// key grant of ADR 0055 plan slice S46a (writer action `KEYS_SEALED`, retired for
/// `KEYS_SEALED`); then the signature and identifier domains of the legacy room, join, session,
/// sibling bootstrap and Space blob preflight protocols and of the content-offer provider claims;
/// then the signature, AAD and HPKE info strings of the Space attachment key grant (ADR 0045),
/// retired for the channel object key grant; then the content-offer metadata and key slot AADs;
/// then the domains deleted with the dormant byte-stream family and the never-served Space wire,
/// and the raw-concatenation push-wake-batch and link-display-hint signatures replaced by the
/// house transcript.
pub const RESERVED_DOMAINS: &[&[u8]] = &[
    b"hub.mailbox-recovery-read-signature.v1",
    b"hub.mailbox-command.v1",
    b"hub.mailbox-command-payload-hash.v1",
    b"hub.dm-typing-notice-signature.v1",
    b"hub.room-core.actor.v1",
    b"hub.room-core.anchor-actor.v1",
    b"hub.room-core.pre-checkpoint-snapshot.v1",
    b"hub.room-core.pre-checkpoint-heads.v1",
    b"hub.room-core.accepted-effect.v1",
    b"hub.room-core.authority-binding.v1",
    b"hub.room-core.ban-catalog.v1",
    b"hub.room-core.catalog-manifest.v1",
    b"hub.room-core.catalog-page.v1",
    b"hub.room-core.channel-metadata.v1",
    b"hub.room-core.concurrent-no-effect.v1",
    b"hub.room-core.evidence-frontier.v1",
    b"hub.room-core.governance-state.v1",
    b"hub.room-core.lane-catalog.v1",
    b"hub.room-core.permission-no-effect.v1",
    b"hub.room-core.replay-floor.v1",
    b"hub.room-approval-join-secret-commitment.v1",
    b"hub.room-lane-smt-node.v1",
    b"hub.room-join.authority-subject.v1",
    b"hub.room-join.transcript.v1",
    b"hub.room-metadata-operation-set-hash.v1",
    b"hub.room-open-join.challenge.v1",
    b"hub.room-open-join.core-heads.v1",
    b"hub.room-open-join.request.v1",
    b"hub.room-retention-lane-catalog.v1",
    b"hub.room-session-authority-subject.v1",
    b"hub.room-session-transcript-digest.v1",
    b"hub.room-sibling-bootstrap-closure.v1",
    b"hub.room-sibling-bootstrap.authority-subject.v1",
    b"hub.room-sibling-bootstrap.exporter-context.v1",
    b"hub.room-sibling-bootstrap.transcript.v1",
    b"hub.space-blob-preflight.authority-subject.v1",
    b"hub.space-blob-preflight.exporter-context.v1",
    b"hub.space-blob-preflight.transcript.v1",
    b"hub.room-authority-transfer-author.v1",
    b"hub.room-authority-transfer-commitments.v1",
    b"hub.room-sync-checkpoint-heads.v1",
    b"hub.room-terminal-governance-acceptance-receipt-digest.v1",
    b"hub.room-terminal-governance-closure-set.v1",
    b"HUBSIB1\0",
    b"HUBSBP1\0",
    b"hub.channel-epoch-key-grant-signature.v1",
    b"hub.channel-epoch-key-grant-aad.v1",
    b"hub.room-operation-signature.v1",
    b"hub.room-open-join-request-signature.v1",
    b"hub.room-approval-join-request-signature.v1",
    b"hub.room-approval-join-secret-proof-signature.v1",
    b"hub.room-approval-join-admission-signature.v1",
    b"hub.room-approval-join-denial-signature.v1",
    b"hub.room-approval-join-status-signature.v1",
    b"hub.room-provider-hint-signature.v1",
    b"hub.room-durability-claim-signature.v1",
    b"hub.room-metadata-acceptance-receipt.v1",
    b"hub.room-terminal-governance-acceptance-receipt.v1",
    b"hub.room-session-initiator-proof-signature.v1",
    b"hub.room-session-responder-proof-signature.v1",
    b"hub.room-join.requester-session-proof-signature.v1",
    b"hub.room-join.provider-session-proof-signature.v1",
    b"hub.room-join.requester-submit-proof-signature.v1",
    b"hub.room-sibling-bootstrap.initiator-proof.v1",
    b"hub.room-sibling-bootstrap.responder-proof.v1",
    b"hub.space-blob-preflight.requester-proof.v1",
    b"hub.space-blob-preflight.provider-proof.v1",
    b"hub.content-provider-claim-signature.v1",
    b"hub.room-branding-provider-claim-signature.v1",
    b"hub.room-id.v1",
    b"hub.room-operation-id.v1",
    b"hub.room-join-link-id.v1",
    b"hub.room-approval-join-request.v1",
    b"hub.room-approval-join-admission-id.v1",
    b"hub.room-approval-join-denial-resolution-id.v1",
    b"hub.room-approval-join-governance-frontier-digest.v1",
    b"hub.room-segment-id.v1",
    b"hub.room-checkpoint-id.v1",
    b"hub.room-document-id.v1",
    b"hub.room-message-id.v1",
    b"hub.room-attachment-id.v1",
    b"hub.space-attachment-descriptor-commitment.v1",
    b"hub.space-attachment-key-grant-context-id.v1",
    b"hub.room-lane-map-key.v1",
    b"hub.room-lane-map-value.v1",
    b"hub.room-genesis-map-key.v1",
    b"hub.room-genesis-map-value.v1",
    b"hub.space-attachment-key-grant-signature.v1",
    b"hub.space-attachment-key-grant-aad.v1",
    b"hub.space-attachment-key-grant.v1",
    b"hub.content-metadata-aad.v1",
    b"hub.content-key-slot-aad.v1",
    // Deleted with the dormant byte-stream family.
    b"hub.stream-resume-capability.v1",
    b"hub.byte-stream-session-proof.v1",
    b"hub.stream-admission-capability-id.v1",
    b"hub.stream-resume-capability-id.v1",
    b"hub.stream-resume-nonce-id.v1",
    b"hub.byte-stream-session-transcript-id.v1",
    // Deleted with the never-served Space document, support and checkpoint wire.
    b"hub.room-scoped-document-actor.v1",
    b"hub.room-scoped-writer-change-actor.v1",
    b"hub.room-scoped-checkpoint-anchor-actor.v1",
    b"hub.room-scoped-document-id.v1",
    b"hub.room-scoped-automerge-snapshot.v1",
    b"hub.room-scoped-snapshot-commitment.v1",
    b"hub.room-scoped-support-page.v1",
    b"hub.room-scoped-support-page-key.v1",
    b"hub.room-scoped-support-manifest.v1",
    // The raw-concatenation signatures replaced by the house transcript.
    b"hub.push-wake-batch.v1",
    b"hub.scoped-link-display-hint.v1",
];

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
    AccountBackup,
    /// Root signature for the independent friend-assisted history frame.
    FriendRecoveryRead,
    /// #182: a friend device's approval of one DM-history share.
    DmHistoryShareGrant,
    BackupTrust,
    BackupRetrieve,
    RestoreRendezvousGrant,

    ChannelObjectKeyGrant,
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
    /// #51: a Space reaction's latest-state record.
    RoomScopedReactionState,
    /// Polls: a Space or group poll definition's latest-state record.
    RoomScopedPollDefinitionState,
    /// Polls: a Space or group poll vote's latest-state record.
    RoomScopedPollVoteState,
    /// Polls: a Space or group poll's early end record.
    RoomScopedPollEndState,
    /// ADR 0063: an account root's signature of a Space title record, an
    /// ownership offer or acceptance.
    SpaceTitleRecord,
    Packet,
    Receipt,
    PairingControl,
    PairingRecoveryRequest,
    PairingRecoveryBootstrap,
    PairingRecoveryInstalled,
    RelationshipEvent,
    RoomScopedOperation,
    RoomTargetJoinRequest,
    RoomScopedSessionInitiatorProof,
    RoomScopedSessionResponderProof,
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
    AudioSessionProof,
    ManifestAuthorityBinding,
    CurrentCarriageProof,
    VoiceState,
    VoiceLinkInitiatorProof,
    VoiceLinkResponderProof,
    PresenceState,
    TypingSignal,
    CheckpointAttestation,
    VideoFrame,
    /// A sharer device's signature over one relayed stroke batch drawn on its
    /// screen, which a relaying viewer forwards but never changes.
    DrawRelay,
    VoiceFrame,
    /// Soundboard (2026-11-18): a device's signature over one
    /// `SoundboardPlay`, which a forwarder may relay but never change.
    SoundboardPlay,
    /// Note 33, S7r2: a device's signature over one app realtime frame,
    /// which a forwarder may relay but never change.
    AppRealtimeFrame,
    /// A member device's signature over one bot interaction: a button press, a select choice
    /// or a Yapp host call (docs/design/bot-accounts.md).
    BotInteraction,
    /// 6e E1: a join link key's signature over one session's possession body.
    RoomJoinLinkPossession,
    /// TH-36: a join-link requester's device signature over its request.
    RoomJoinLinkRequest,
    /// R5: a mailbox's signature over one push wake batch body.
    PushWakeBatch,
    /// T8: a link device's endpoint-key signature over a Space-name hint.
    ScopedLinkDisplayHint,
    /// #170: a member device's signature over one sealed Space wake registration.
    SpaceWakeRegistration,
    SpaceReport,
    SpaceReportStatus,
    /// Stickers: a device's signature over its account's public sticker
    /// pack manifest, which any peer may relay but never change.
    StickerPackManifest,
    /// Bots: the requesting admin device's signature over one add request.
    BotAddRequest,
}

impl SignatureDomain {
    #[must_use]
    pub const fn as_bytes(self) -> &'static [u8] {
        match self {
            Self::AccountBackup => b"hub.account-backup-signature.v1",
            Self::FriendRecoveryRead => b"hub.friend-recovery-read-signature.v1",
            Self::DmHistoryShareGrant => b"hub.dm-history-share-grant.v1",
            Self::BackupTrust => b"hub.account-backup-trust-signature.v1",
            Self::BackupRetrieve => b"hub.account-backup-retrieve-signature.v1",
            Self::RestoreRendezvousGrant => b"hub.restore-rendezvous-grant-signature.v1",
            Self::ChannelObjectKeyGrant => b"hub.channel-object-key-grant-signature.v1",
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
            Self::RoomScopedReactionState => b"hub.room-scoped-reaction-state.v1",
            Self::RoomScopedPollDefinitionState => b"hub.room-scoped-poll-definition-state.v1",
            Self::RoomScopedPollVoteState => b"hub.room-scoped-poll-vote-state.v1",
            Self::RoomScopedPollEndState => b"hub.room-scoped-poll-end-state.v1",
            Self::SpaceTitleRecord => b"hub.space-title-record.v1",
            Self::Packet => b"hub.packet.v1",
            Self::Receipt => b"hub.receipt.v1",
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
            Self::RoomScopedOperation => b"hub.room-scoped-operation-signature.v1",
            Self::RoomTargetJoinRequest => b"hub.room-target-join-request-signature.v1",
            Self::RoomScopedSessionInitiatorProof => {
                b"hub.room-scoped-session-initiator-proof-signature.v1"
            }
            Self::RoomScopedSessionResponderProof => {
                b"hub.room-scoped-session-responder-proof-signature.v1"
            }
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
            Self::AudioSessionProof => b"hub.live-audio-session-proof.v1",
            Self::ManifestAuthorityBinding => b"hub.manifest-authority-binding.v1",
            Self::CurrentCarriageProof => b"hub.current-carriage-proof.v1",
            Self::VoiceState => b"hub.voice-state-signature.v1",
            Self::VoiceLinkInitiatorProof => b"hub.voice-link-initiator-proof-signature.v1",
            Self::VoiceLinkResponderProof => b"hub.voice-link-responder-proof-signature.v1",
            Self::PresenceState => b"hub.presence-state-signature.v1",
            Self::TypingSignal => b"hub.typing-signal-signature.v1",
            Self::CheckpointAttestation => b"hub.checkpoint-attestation-signature.v1",
            Self::VideoFrame => b"hub.video-frame-signature.v1",
            Self::DrawRelay => b"hub.draw-relay-signature.v1",
            Self::VoiceFrame => b"hub.voice-frame-signature.v1",
            Self::SoundboardPlay => b"hub.soundboard-play-signature.v1",
            Self::AppRealtimeFrame => b"hub.app-realtime-frame-signature.v1",
            Self::BotInteraction => b"hub.bot-interaction-signature.v1",
            Self::RoomJoinLinkPossession => b"hub.room-join-link-possession-signature.v1",
            Self::RoomJoinLinkRequest => b"hub.room-join-link-request-signature.v1",
            Self::PushWakeBatch => b"hub.push-wake-batch-signature.v1",
            Self::ScopedLinkDisplayHint => b"hub.scoped-link-display-hint-signature.v1",
            Self::SpaceWakeRegistration => b"hub.space-wake-registration-signature.v1",
            Self::SpaceReport => b"hub.space-report-signature.v1",
            Self::SpaceReportStatus => b"hub.space-report-status-signature.v1",
            Self::StickerPackManifest => b"hub.sticker-pack-manifest-signature.v1",
            Self::BotAddRequest => b"hub.bot-add-request-signature.v1",
        }
    }

    /// Message type bound into this domain's transcript.
    #[must_use]
    pub const fn message_type(self) -> MessageType {
        match self {
            Self::AccountBackup => MessageType::BackupFileChunk,
            Self::FriendRecoveryRead => MessageType::FriendRecoveryFrame,
            Self::DmHistoryShareGrant => MessageType::DmHistoryShare,
            Self::BackupTrust => MessageType::BackupBuddyRequest,
            Self::BackupRetrieve => MessageType::BackupBuddyRequest,
            Self::RestoreRendezvousGrant => MessageType::Packet,

            Self::ChannelObjectKeyGrant => MessageType::RoomSync,
            Self::MediaAdmissionLease => MessageType::LiveAudio,
            Self::MediaKeyGrant => MessageType::LiveAudio,
            Self::FriendRequest => MessageType::FriendRequest,
            Self::FriendRejection | Self::FriendCancellation => MessageType::FriendDecision,
            Self::RootGovernance => MessageType::RootGovernance,
            Self::DeviceActivation => MessageType::RootGovernance,
            Self::DeviceOperation => MessageType::DeviceOperation,
            Self::DeviceRoute => MessageType::DeviceRoute,
            Self::DeviceManifest => MessageType::DeviceManifest,
            Self::HubCard => MessageType::HubCard,
            Self::ProfileCard => MessageType::DeviceOperation,
            Self::RoomMemberProfileCard => MessageType::DeviceOperation,
            Self::RoomScopedReactionState => MessageType::RoomScoped,
            Self::RoomScopedPollDefinitionState
            | Self::RoomScopedPollVoteState
            | Self::RoomScopedPollEndState => MessageType::RoomScoped,
            Self::SpaceTitleRecord => MessageType::Room,
            Self::Packet => MessageType::Packet,
            Self::Receipt => MessageType::Receipt,
            Self::PairingControl => MessageType::Pairing,
            Self::PairingRecoveryRequest
            | Self::PairingRecoveryBootstrap
            | Self::PairingRecoveryInstalled => MessageType::Pairing,
            Self::RelationshipEvent => MessageType::DeviceOperation,
            Self::RoomScopedOperation => MessageType::Room,
            Self::RoomTargetJoinRequest => MessageType::RoomJoin,
            Self::RoomScopedSessionInitiatorProof
            | Self::RoomScopedSessionResponderProof
            | Self::VoiceState
            | Self::PresenceState
            | Self::TypingSignal
            | Self::CheckpointAttestation
            | Self::RoomJoinLinkPossession
            | Self::RoomJoinLinkRequest
            | Self::ScopedLinkDisplayHint
            | Self::SpaceWakeRegistration
            | Self::SpaceReport
            | Self::SpaceReportStatus => MessageType::RoomScoped,
            Self::PushWakeBatch => MessageType::MailboxFrame,
            Self::DeviceCatalogRequest | Self::DeviceCatalogPage => MessageType::DeviceCatalog,
            Self::PeerGovernanceRequest | Self::PeerGovernancePage => MessageType::PeerGovernance,
            Self::AccountGovernanceRequest | Self::AccountGovernancePage => MessageType::Pairing,
            Self::ManifestRefreshRequest
            | Self::ManifestRefreshPage
            | Self::HubCardGovernanceBootstrapAnchor
            | Self::HubCardGovernanceBootstrapPage => MessageType::ManifestRefresh,
            Self::AudioSessionProof
            | Self::VoiceLinkInitiatorProof
            | Self::VoiceLinkResponderProof
            | Self::VideoFrame
            | Self::DrawRelay
            | Self::VoiceFrame
            | Self::SoundboardPlay => MessageType::LiveAudio,
            // Its transcript must hold a 128,000-byte payload, which LiveAudio's
            // body bound does not: the app realtime message type's does.
            Self::AppRealtimeFrame => MessageType::DmAppRealtime,
            // Its transcript must hold a Yapp call's 8 KiB params, which the app realtime
            // message type's body bound does.
            Self::BotInteraction => MessageType::DmAppRealtime,
            Self::ManifestAuthorityBinding => MessageType::ManifestAuthority,
            // A pack manifest is content metadata; its transcript must hold
            // up to `STICKER_PACK_MANIFEST_UNSIGNED_BYTES`.
            Self::StickerPackManifest => MessageType::Content,
            // A bot add request's transcript must hold the request body.
            Self::BotAddRequest => MessageType::BotAddRequest,
            Self::CurrentCarriageProof => MessageType::ArtifactAuthority,
        }
    }
}

/// Packet encryption domains that reuse the signed-transcript framing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AadDomain {
    ChannelObjectKeyGrant,
    PacketPayload,
    HpkeKeySlot,
    ContentManifest,
    ContentChunk,
    MediaKeyGrant,
    MediaFrame,
    /// P-KEY-BUNDLE: a compact sealed channel key, inline or in a key bundle.
    ChannelKeyGrant,
}

/// BLAKE3 derive-key contexts for V1 protocol identifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdentifierDomain {
    RoomScopedWriterSegment,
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
    AudioAdmissionCapability,
    AudioSessionTranscript,
    RelationshipEvent,
    /// Exact unsigned RequestPlain identity in the relationship document event key space.
    RelationshipMailboxRequest,
    RelationshipFreezeEvidence,
    RelationshipLaneMapKey,
    RelationshipLaneMapValue,
    RoomTargetJoinRequest,
    RoomChannel,
    RoomCategory,
    SpaceBlobGetIntent,
    RoomAuthorityScope,
    RoomScopeGeneration,
    RoomScopedWriterLane,
    RoomScopedChainRef,
    RoomScopedOperation,
    /// ADR 0063 F7: the digest a title record's account signature covers.
    SpaceTitleRecordBody,
    RoomScopedRoomId,
    RoomScopedContentFingerprint,
    RoomScopeFrontierPage,
    RoomScopeFrontier,
    SpaceReport,
    SpaceReportStatus,
}

impl IdentifierDomain {
    /// Exact lowercase ASCII context string used by BLAKE3 derive-key mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RoomScopedWriterSegment => "hub.room-scoped-writer-segment-id.v1",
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
            Self::AudioAdmissionCapability => "hub.audio-admission-capability-id.v1",
            Self::AudioSessionTranscript => "hub.live-audio-session-transcript-id.v1",
            Self::RelationshipEvent => "hub.relationship-event-id.v1",
            Self::RelationshipMailboxRequest => "hub.relationship-mailbox-request-id.v1",
            Self::RelationshipFreezeEvidence => "hub.relationship-freeze-evidence-id.v1",
            Self::RelationshipLaneMapKey => "hub.relationship-lane-map-key.v1",
            Self::RelationshipLaneMapValue => "hub.relationship-lane-map-value.v1",
            Self::RoomTargetJoinRequest => "hub.room-target-join-request.v1",
            Self::RoomChannel => "hub.room-channel-id.v1",
            Self::RoomCategory => "hub.room-category-id.v1",
            Self::SpaceBlobGetIntent => "hub.space-blob-get-intent.v1",
            Self::RoomAuthorityScope => "hub.room-authority-scope-id.v1",
            Self::RoomScopeGeneration => "hub.room-scope-generation-id.v1",
            Self::RoomScopedWriterLane => "hub.room-scoped-writer-lane-id.v1",
            Self::RoomScopedChainRef => "hub.room-scoped-chain-ref.v1",
            Self::RoomScopedOperation => "hub.room-scoped-operation-id.v1",
            Self::SpaceTitleRecordBody => "hub.space-title-record-body.v1",
            Self::RoomScopedRoomId => "hub.room-scoped-room-id.v1",
            Self::RoomScopedContentFingerprint => "hub.room-scoped-content-fingerprint.v1",
            Self::RoomScopeFrontierPage => "hub.room-scope-frontier-page.v1",
            Self::RoomScopeFrontier => "hub.room-scope-frontier.v1",
            Self::SpaceReport => "hub.space-report-id.v1",
            Self::SpaceReportStatus => "hub.space-report-status-id.v1",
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
            Self::ChannelObjectKeyGrant => b"hub.channel-object-key-grant-aad.v1",
            Self::MediaKeyGrant => b"hub.media-key-grant-aad.v1",
            Self::MediaFrame => b"hub.media-frame-aad.v1",
            Self::ChannelKeyGrant => b"hub.channel-key-grant-aad.v1",
        }
    }

    /// Selects the framed message registry for each AAD sub-transcript.
    #[must_use]
    pub const fn message_type(self) -> MessageType {
        match self {
            Self::PacketPayload | Self::HpkeKeySlot => MessageType::Packet,
            Self::ContentManifest | Self::ContentChunk => MessageType::Content,
            Self::ChannelObjectKeyGrant | Self::ChannelKeyGrant => MessageType::RoomSync,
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
